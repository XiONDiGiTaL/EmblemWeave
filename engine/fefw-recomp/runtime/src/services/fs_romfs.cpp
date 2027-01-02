// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted from yuzu src/core/file_sys/fsmitm_romfsbuild.cpp (GPL-2.0-or-later; the table layout, entry sizes, the name hash and the
// bucket count rule) and ScarletNX src/nx/hle/filesystem/fs.c (GPL-3.0-or-later; the same rules, with unsigned name bytes).
// The image is laid out in memory: the header, the four tables and a map of segments. File data is read from the host files on demand.
#include "fs_romfs.h"
#include "packed_cache.h"
#include "packed_spill_cache.h"

#include <nxrt/config.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <cctype>
#include <chrono>
#include <condition_variable>
#include <cstring>
#include <deque>
#include <filesystem>
#include <fstream>
#include <map>
#include <memory>
#include <mutex>
#include <string>
#include <system_error>
#include <thread>
#include <vector>

#include "nxrt/diag.h"
#include "nxrt/log.h"
#include "nxrt/nup.h"
#include "nxrt/nx.h"
#include "nxrt/platform.h"
#include "nxrt/write_watch.h"
#ifdef _WIN32
#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <winioctl.h>
#endif

namespace nxrt::services::fs {
namespace {

constexpr uint32_t kNone = 0xFFFFFFFFu;     // "no entry" in every link field
constexpr uint64_t kHeaderSize = 0x50;      // ten u64 fields
constexpr uint64_t kPartitionOfs = 0x200;   // file data starts here; the header is padded to it
constexpr uint64_t kDataAlign = 0x10;       // each file starts at a multiple of this, counted from the partition start
constexpr uint64_t kDirFixed = 0x18;        // directory entry without its name
constexpr uint64_t kFileFixed = 0x20;       // file entry without its name
constexpr size_t kMaxName = 255;            // bytes of UTF-8 in one name
constexpr size_t kMaxPath = 0x300;          // SDK FS_MAX_PATH (0x301 with the terminator); the path counts its leading '/'
constexpr size_t kOpenFiles = 16;           // host files kept open by the cache

uint64_t align_up(uint64_t v, uint64_t a) { return (v + a - 1) / a * a; }
uint64_t pad4(size_t n) { return align_up(n, 4); }

void put32(uint8_t* p, uint32_t v) {
    for (int i = 0; i < 4; i++) p[i] = static_cast<uint8_t>(v >> (8 * i));
}
void put64(uint8_t* p, uint64_t v) {
    for (int i = 0; i < 8; i++) p[i] = static_cast<uint8_t>(v >> (8 * i));
}
uint32_t get32(const uint8_t* p) {
    uint32_t v = 0;
    for (int i = 0; i < 4; i++) v |= static_cast<uint32_t>(p[i]) << (8 * i);
    return v;
}
uint64_t get64(const uint8_t* p) {
    uint64_t v = 0;
    for (int i = 0; i < 8; i++) v |= static_cast<uint64_t>(p[i]) << (8 * i);
    return v;
}

// Bucket hash of an entry named `name` under the directory entry at table offset `parent`. The name bytes count unsigned, as the
// console's char does (yuzu's signed char on x86 differs for non-ASCII names only).
uint32_t name_hash(uint32_t parent, const std::string& name) {
    uint32_t h = parent ^ 123456789u;
    for (unsigned char c : name) {
        h = (h >> 5) | (h << 27);
        h ^= c;
    }
    return h;
}

// Bucket count for n entries: 3 for fewer than 3, n|1 below 19, else the first number from n that no prime up to 17 divides.
uint64_t bucket_count(uint64_t n) {
    if (n < 3) return 3;
    if (n < 19) return n | 1;
    uint64_t c = n;
    while (c % 2 == 0 || c % 3 == 0 || c % 5 == 0 || c % 7 == 0 || c % 11 == 0 || c % 13 == 0 || c % 17 == 0) c++;
    return c;
}

// A host path as std::filesystem sees it: UTF-8 in, with this platform's long-path form applied (platform::host_path).
std::filesystem::path fs_path(const std::string& utf8) {
    const std::string p = nxrt::platform::host_path(utf8.c_str());
    return std::filesystem::path(std::u8string(reinterpret_cast<const char8_t*>(p.data()), p.size()));
}

// The UTF-8 form of a host path (a file name, a folder entry).
std::string u8_of(const std::filesystem::path& p) {
    const std::u8string s = p.u8string();
    return std::string(reinterpret_cast<const char*>(s.data()), s.size());
}

// One folder or file of the host tree. Layout fields are filled in once the tree is complete.
struct Node {
    std::string name;            // UTF-8; empty for the root
    std::string path;            // image path: "" for the root, "/a/b" otherwise
    std::string host;            // host path to open (UTF-8)
    bool is_dir = false;
    uint64_t size = 0;           // files only
    uint64_t src = 0;            // files: offset of the data in the host file (0, or the extent in a .nup)
    std::vector<Node> kids;      // sorted by name bytes
    uint32_t entry = 0;          // offset of this entry in its table
    uint32_t parent = 0;         // entry offset of the parent directory (the root's is 0)
    uint32_t sibling = kNone;    // next entry in the parent's chain of the same kind
    uint32_t first_child = kNone;  // directories: first subdirectory entry
    uint32_t first_file = kNone;   // directories: first file entry
    uint64_t data = 0;           // files: offset of the data from the partition start
    bool archived = false;       // files: read from the blocks of an .nx archive
    nx::File nx_src;             // files: the archive record (path, size, block range)
    bool packed = false;         // files: a zstd entry of a .nup, decompressed on first read
    nup::File pkg;               // files: the package record, when packed
    int overlay = -1;            // index in the build's overlays, or -1 for the base RomFS
    std::shared_ptr<const std::vector<uint8_t>> mem;   // files: the content after an edit (RomfsEdits), served instead of the host file
};

std::string shown(const Node& n) { return n.path.empty() ? std::string("/") : n.path; }

// The folder-listing helper: lists one host folder. Fills dir.kids with the immediate entries of the host folder dir.host, sorted by
// name (no descent). False with msg set at the first entry that cannot be described. Every 256 entries the watchdog gets a progress
// heartbeat: a folder listing over a slow or network disk is work in progress, not a frozen process (diag_progress).
// list_tree() below is the one caller, for the serial and the pooled traversal alike.
bool list_folder(Node& dir, std::string& msg) {
    std::error_code ec;
    std::filesystem::directory_iterator it(fs_path(dir.host), ec);
    if (ec) {
        msg = "cannot read folder " + shown(dir);
        return false;
    }
    const std::filesystem::directory_iterator end;
    size_t seen = 0;
    for (;;) {
        if (ec) {
            msg = "cannot read folder " + shown(dir);
            return false;
        }
        if (it == end) break;
        if ((++seen & 255) == 0) diag_progress();
        const std::filesystem::directory_entry& e = *it;
        const std::string name = u8_of(e.path().filename());
        if (name.empty() || name.size() > kMaxName) {
            msg = "name cannot be stored in a RomFS (1 to 255 bytes of UTF-8): " + shown(dir) + "/" + name;
            return false;
        }
        Node k;
        k.name = name;
        k.path = dir.path + "/" + name;
        if (k.path.size() > kMaxPath) {
            msg = "path too long for a RomFS (0x300 bytes): " + k.path;
            return false;
        }
        k.host = u8_of(e.path());
        std::error_code sec;
        const std::filesystem::file_status st = e.symlink_status(sec);
        if (sec) {
            msg = "cannot stat " + k.path;
            return false;
        }
        if (std::filesystem::is_symlink(st)) {
            msg = "symbolic link cannot be described: " + k.path;
            return false;
        }
        if (std::filesystem::is_directory(st)) {
            k.is_dir = true;
        } else if (std::filesystem::is_regular_file(st)) {
            k.size = e.file_size(sec);
            if (sec) {
                msg = "cannot read the size of " + k.path;
                return false;
            }
        } else {
            msg = "not a file or folder: " + k.path;
            return false;
        }
        dir.kids.push_back(std::move(k));
        it.increment(ec);
    }
    // std::string's operator< compares unsigned char values, which is the byte order the RomFS hash tables expect.
    std::sort(dir.kids.begin(), dir.kids.end(), [](const Node& a, const Node& b) { return a.name < b.name; });
    return true;
}

// The folder tree on several threads at once: every folder is listed on its own, so the tens of thousands of folder opens of a
// full game dump overlap instead of adding up (on a drive with no seek penalty; see scan_workers). The tree is the same whatever
// the worker count: same checks, same names, same byte order. The first error stops the scan and is reported (with several
// workers: the first one a worker meets). Nodes are stable while the pool runs: a folder's kids are complete before pointers to
// its subfolders are handed out.
class ScanPool {
public:
    explicit ScanPool(unsigned workers) : workers_(workers ? workers : 1) {}
    bool run(Node& root, std::string& msg) {
        {
            std::lock_guard<std::mutex> lk(mu_);
            queue_.push_back(&root);
        }
        std::vector<std::thread> threads;
        {
            // Joins the workers on every way out of this scope: a joinable std::thread that is destroyed ends the process.
            struct Join {
                std::vector<std::thread>& v;
                ~Join() {
                    for (std::thread& t : v)
                        if (t.joinable()) t.join();
                }
            } join{threads};
            try {
                for (unsigned i = 1; i < workers_; i++) threads.emplace_back([this] { work(); });
            } catch (...) {
                // No thread could be started: the calling thread finishes the tree on its own (already queued folders included).
            }
            work();
        }
        if (failed_) {
            msg = error_;
            return false;
        }
        return true;
    }

private:
    bool pop(Node*& d) {
        std::unique_lock<std::mutex> lk(mu_);
        for (;;) {
            if (failed_) return false;
            if (!queue_.empty()) {
                d = queue_.front();
                queue_.pop_front();
                ++active_;
                return true;
            }
            if (active_ == 0) return false;   // nothing queued and nothing running that could queue more
            cv_.wait(lk);
        }
    }
    void done(bool ok, const std::string& msg) {
        std::lock_guard<std::mutex> lk(mu_);
        if (!ok && !failed_) {
            failed_ = true;
            error_ = msg;
        }
        --active_;
        cv_.notify_all();   // a new folder, the end of the tree or an error: waiters re-check the state
    }
    void work() {
        Node* d = nullptr;
        while (pop(d)) {
            std::string msg;
            bool ok = false;
            // Nothing may leave this block: done() has to run for every folder taken, or the other workers wait for it forever.
            try {
                ok = list_folder(*d, msg);
                if (ok) {
                    std::lock_guard<std::mutex> lk(mu_);
                    if (!failed_) {
                        for (Node& k : d->kids)
                            if (k.is_dir) queue_.push_back(&k);
                        if (!queue_.empty()) cv_.notify_all();
                    }
                }
            } catch (const std::exception& e) {
                ok = false;
                msg = std::string("cannot scan the RomFS folder tree: ") + e.what();
            } catch (...) {
                ok = false;
                msg = "cannot scan the RomFS folder tree";
            }
            diag_progress();   // one folder described: the scan is moving, whatever the disk takes
            done(ok, msg);
        }
    }
    unsigned workers_;
    std::mutex mu_;
    std::condition_variable cv_;
    std::deque<Node*> queue_;
    unsigned active_ = 0;
    bool failed_ = false;
    std::string error_;
};

// Lists the folder tree of root: root's entries and those of every folder below it, each with list_folder(). This is the one
// traversal of the RomFS tree; the base tree and the overlays both come through here. workers > 1 lists folders on that many
// threads; 1 (or 0) lists them on the calling thread alone, no other thread started, one folder after another in queue order.
bool list_tree(Node& root, unsigned workers, std::string& msg) {
    ScanPool pool(workers);
    return pool.run(root, msg);
}

// Folder listings the tree scan runs at once. A disk that seeks (a hard disk, a network share) lists folders one after another:
// overlapping them there only makes the head jump between folders (measured on a 252k-file dump on a hard disk: 74 s with eight
// threads against 65 s with one). An SSD or NVMe drive, with no seek penalty, overlaps the waits and lists up to eight at once.
// [fs] romfs_threads (NXRT_FS_ROMFS_THREADS) fixes the count instead: 1 to 64 threads on any volume and CPU, so tests compare the
// 1-worker and 8-worker images on any machine; 0 or unset picks the count from the volume and the CPU cores (this function).
#ifdef _WIN32
// True when the volume that holds host_dir reports a seek penalty, or cannot be asked.
bool host_seeks(const std::string& host_dir) {
    std::string p = host_dir;
    if (p.rfind("\\\\?\\", 0) == 0) p.erase(0, 4);
    if (p.size() < 2 || p[1] != ':') return true;   // a share or a device path: assume the slow case
    const std::wstring vol = L"\\\\.\\" + std::wstring(1, static_cast<wchar_t>(p[0])) + L":";
    HANDLE h = CreateFileW(vol.c_str(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, nullptr, OPEN_EXISTING, 0, nullptr);
    if (h == INVALID_HANDLE_VALUE) return true;
    STORAGE_PROPERTY_QUERY q = {};
    q.PropertyId = StorageDeviceSeekPenaltyProperty;
    q.QueryType = PropertyStandardQuery;
    DEVICE_SEEK_PENALTY_DESCRIPTOR d = {};
    DWORD got = 0;
    const bool ok = DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, &q, sizeof q, &d, sizeof d, &got, nullptr) && got >= sizeof d;
    CloseHandle(h);
    return !ok || d.IncursSeekPenalty != FALSE;
}
#endif

unsigned scan_workers(const std::string& host_dir) {
    constexpr unsigned kMaxWorkers = 64;
    const int64_t forced = config_get_int("fs", "romfs_threads", 0);
    if (forced > 0) return static_cast<unsigned>(std::min<int64_t>(forced, kMaxWorkers));
    unsigned n = std::thread::hardware_concurrency();
    if (n == 0) n = 1;
#ifdef _WIN32
    if (host_seeks(host_dir)) return 1;
    return std::min<unsigned>(n, 8);
#else
    (void)host_dir;
    return std::min<unsigned>(n, 4);
#endif
}

void sort_tree(Node& d) {
    std::sort(d.kids.begin(), d.kids.end(), [](const Node& a, const Node& b) { return a.name < b.name; });
    for (Node& k : d.kids)
        if (k.is_dir) sort_tree(k);
}

// Fills root from the RomFS of a .nup package: every file is a range of the package file.
bool scan_nup(const std::string& nup_path, Node& root, std::string& msg) {
    nup::Content c;
    if (!nup::open(nup_path, c, &msg)) return false;
    if (c.romfs.empty()) {
        msg = nup_path + " has no RomFS";
        return false;
    }
    size_t packed = 0;
    for (const nup::File& f : c.romfs) {
        // A zstd entry is decoded on demand, only as far as its reads reach (Impl::packed_stream), so a package that packed its files
        // is served as it is and an [fs] romfs_overlay holding the same files is not needed.
        if (f.compressed) ++packed;
        Node* d = &root;
        size_t at = 0;
        for (size_t slash; (slash = f.path.find('/', at)) != std::string::npos; at = slash + 1) {
            const std::string name = f.path.substr(at, slash - at);
            auto it = std::find_if(d->kids.begin(), d->kids.end(), [&](const Node& k) { return k.is_dir && k.name == name; });
            if (it == d->kids.end()) {
                Node k;
                k.is_dir = true;
                k.name = name;
                k.path = d->path + "/" + name;
                d->kids.push_back(std::move(k));
                it = d->kids.end() - 1;
            }
            d = &*it;
        }
        Node k;
        k.name = f.path.substr(at);
        k.path = "/" + f.path;
        k.host = root.host;
        k.size = f.size;
        k.src = f.offset;
        k.packed = f.compressed;
        if (k.packed) k.pkg = f;
        if (k.name.size() > kMaxName || k.path.size() > kMaxPath) {
            msg = "name or path too long for a RomFS: " + k.path;
            return false;
        }
        d->kids.push_back(std::move(k));
    }
    if (packed)
        NXLOG_I("fs", "RomFS: %zu of %zu files are packed with zstd and are decoded on demand (an [fs] romfs_overlay holding them is not needed)", packed,
                c.romfs.size());
    sort_tree(root);
    return true;
}

// Fills root from the RomFS of an .nx archive. The archive is read through its own reader: a file is a range of blocks, decoded
// and integrity checked on demand, so nothing is copied out before the game asks for it.
bool scan_nx(const std::string& path, Node& root, std::string& msg, std::shared_ptr<nx::Reader>& out) {
    auto reader = std::make_shared<nx::Reader>(path);
    if (!reader->ok()) {
        msg = reader->error();
        return false;
    }
    const nx::Content& c = reader->content();
    if (c.romfs.empty()) {
        msg = path + " has no RomFS";
        return false;
    }
    for (const nx::File& f : c.romfs) {
        Node* d = &root;
        size_t at = 0;
        for (size_t slash; (slash = f.path.find('/', at)) != std::string::npos; at = slash + 1) {
            const std::string name = f.path.substr(at, slash - at);
            auto it = std::find_if(d->kids.begin(), d->kids.end(), [&](const Node& k) { return k.is_dir && k.name == name; });
            if (it == d->kids.end()) {
                Node k;
                k.is_dir = true;
                k.name = name;
                k.path = d->path + "/" + name;
                d->kids.push_back(std::move(k));
                it = d->kids.end() - 1;
            }
            d = &*it;
        }
        Node k;
        k.name = f.path.substr(at);
        k.path = "/" + f.path;
        k.host = root.host;
        k.size = f.size;
        k.archived = true;
        k.nx_src = f;
        if (k.name.size() > kMaxName || k.path.size() > kMaxPath) {
            msg = "name or path too long for a RomFS: " + k.path;
            return false;
        }
        d->kids.push_back(std::move(k));
    }
    sort_tree(root);
    out = std::move(reader);
    return true;
}

// ---- overlays (RomFS mods) --------------------------------------------------------------------------------------------------------
bool same_name_nocase(const std::string& a, const std::string& b) {
    if (a.size() != b.size()) return false;
    for (size_t i = 0; i < a.size(); i++) {
        unsigned char x = static_cast<unsigned char>(a[i]), y = static_cast<unsigned char>(b[i]);
        if (x >= 'A' && x <= 'Z') x = static_cast<unsigned char>(x + 32);
        if (y >= 'A' && y <= 'Z') y = static_cast<unsigned char>(y + 32);
        if (x != y) return false;
    }
    return true;
}

uint32_t count_files(const Node& n) {
    if (!n.is_dir) return 1;
    uint32_t c = 0;
    for (const Node& k : n.kids) c += count_files(k);
    return c;
}

// Gives n (and everything under it) its image path under the directory `parent`. False when a path gets too long.
bool repath(Node& n, const std::string& parent, std::string& msg) {
    n.path = parent + "/" + n.name;
    if (n.path.size() > kMaxPath) {
        msg = "path too long for a RomFS (0x300 bytes): " + n.path;
        return false;
    }
    for (Node& k : n.kids)
        if (!repath(k, n.path, msg)) return false;
    return true;
}

struct ShadowInfo {
    uint32_t files = 0;
    std::string first;
};

void set_overlay(Node& n, size_t overlay) {
    n.overlay = static_cast<int>(overlay);
    for (Node& k : n.kids) set_overlay(k, overlay);
}

// Records the files a later layer replaces that came from an installed mod. The count is per earlier mod, and `first` is the
// lexicographically smallest path (byte order) so the warning names the same file whatever order the tree was walked in. A later mod
// layer also counts: when two mods touch the same file, the later one wins.
void note_shadows(const Node& n, size_t layer, const std::vector<RomfsOverlay>& overlays, std::map<size_t, ShadowInfo>& shadows) {
    if (!n.is_dir) {
        if (n.overlay >= 0 && static_cast<size_t>(n.overlay) < overlays.size() &&
            overlays[static_cast<size_t>(n.overlay)].installed_mod && static_cast<size_t>(n.overlay) != layer) {
            ShadowInfo& s = shadows[static_cast<size_t>(n.overlay)];
            s.files++;
            if (s.first.empty() || n.path < s.first) s.first = n.path;
        }
        return;
    }
    for (const Node& k : n.kids) note_shadows(k, layer, overlays, shadows);
}

std::string ascii_lower(std::string s) {
    for (char& c : s) {
        unsigned char u = static_cast<unsigned char>(c);
        if (u >= 'A' && u <= 'Z') c = static_cast<char>(u + 32);
    }
    return s;
}

// An overlay can carry two names in one folder that differ only by ASCII case (a case-sensitive file system allows it; the game's
// file system cannot tell them apart). merge() takes names in byte order, so the later name wins: report every such group, so the
// result is visible and never depends on the order the folder was listed in.
size_t report_case_clashes(const Node& dir, const char* tag, const std::string& layer, size_t& files) {
    std::map<std::string, std::vector<std::string>> groups;
    for (const Node& k : dir.kids) groups[ascii_lower(k.name)].push_back(k.name);
    for (const auto& [key, names] : groups) {
        if (names.size() < 2) continue;
        std::string list;
        for (const std::string& n : names) list += (list.empty() ? "'" : ", '") + n + "'";
        NXLOG_W(tag, "%s: folder '%s' has %zu entries that differ only by letter case: %s; they are merged in byte order, so '%s' wins",
                layer.c_str(), dir.path.empty() ? "/" : dir.path.c_str(), names.size(), list.c_str(), names.back().c_str());
        files += names.size() - 1;
    }
    for (const Node& k : dir.kids)
        if (k.is_dir) files = report_case_clashes(k, tag, layer, files);
    return files;
}

// Lays the overlay directory `add` over `base`. `taken` counts the files taken from the overlay; `added` counts the files whose paths
// the overlay introduced, as opposed to replacing a file the base already had.
bool merge(Node& base, Node& add, size_t layer, const std::vector<RomfsOverlay>& overlays, std::map<size_t, ShadowInfo>& shadows,
           uint32_t& taken, uint32_t& added, std::string& msg) {
    for (Node& k : add.kids) {
        auto it = std::find_if(base.kids.begin(), base.kids.end(), [&](const Node& b) { return b.name == k.name; });
        if (it == base.kids.end())
            it = std::find_if(base.kids.begin(), base.kids.end(), [&](const Node& b) { return same_name_nocase(b.name, k.name); });
        if (it == base.kids.end()) {
            if (!repath(k, base.path, msg)) return false;
            set_overlay(k, layer);
            const uint32_t n = count_files(k);
            taken += n;
            added += n;
            base.kids.push_back(std::move(k));
        } else if (it->is_dir && k.is_dir) {
            if (!merge(*it, k, layer, overlays, shadows, taken, added, msg)) return false;
        } else if (!it->is_dir && !k.is_dir) {
            // The overlay's file becomes a host file. Clear every source marker the base may have carried: an
            // archived (.nx) or packed (.nup) file would otherwise still be read from its archive/package.
            note_shadows(*it, layer, overlays, shadows);
            it->host = k.host;
            it->size = k.size;
            it->src = 0;
            it->archived = false;
            it->nx_src = nx::File{};
            it->packed = false;
            it->pkg = nup::File{};
            it->overlay = static_cast<int>(layer);
            it->mem.reset();
            taken++;
        } else {
            // a file where the game has a folder, or the other way round: the overlay's entry replaces the game's
            note_shadows(*it, layer, overlays, shadows);
            const std::string name = it->name;
            *it = std::move(k);
            it->name = name;
            if (!repath(*it, base.path, msg)) return false;
            set_overlay(*it, layer);
            const uint32_t n = count_files(*it);
            taken += n;
            if (n > 1) added += n - 1;   // the base had one file here; a folder with several replaces it
        }
    }
    return true;
}

void flatten(Node& n, std::vector<Node*>& dirs, std::vector<Node*>& files) {
    for (Node& k : n.kids) {
        if (k.is_dir) {
            dirs.push_back(&k);
            flatten(k, dirs, files);
        } else {
            files.push_back(&k);
        }
    }
}

struct Segment {
    enum class Kind : uint8_t { kHeader, kTables, kZero, kFile, kMem };
    uint64_t off = 0;            // image offset
    uint64_t len = 0;
    Kind kind = Kind::kZero;
    uint64_t src = 0;            // kHeader/kTables: offset in that buffer; kFile: offset in the host file
    uint32_t file = 0;           // kFile, kMem: index into Layout::files
};

struct FileRec {
    std::string host;
    bool archived = false;       // read from the .nx archive rather than the host
    nx::File nx_src;             // the archive record, when archived
    uint64_t size = 0;
    uint64_t image_off = 0;
    uint64_t src = 0;            // offset of the data in the host file
    std::string path;            // path inside the image ("/a/b.bin"), for the first-read note
    std::shared_ptr<const std::vector<uint8_t>> mem;   // set: the content is here (an edited file), the host file is not read
    bool packed = false;         // a zstd entry of the package: decompressed on first read
    nup::File pkg;               // the package record, when packed
};

// The whole of a file of the tree (a host file, or its range of a package). False when it cannot be read.
bool read_whole(const Node& f, std::vector<uint8_t>& out) {
    nxrt::platform::File* h = nxrt::platform::file_open(f.host.c_str(), false);
    if (!h) return false;
    out.resize(static_cast<size_t>(f.size));
    std::size_t got = 0;
    const bool ok = nxrt::platform::file_read_at(h, static_cast<int64_t>(f.src), out.data(), out.size(), &got) && got == out.size();
    nxrt::platform::file_close(h);
    return ok;
}

// The launcher writes `.source` before unpacking the package overlay and `.written` after the last packed file is in place
// (OVERLAY_SOURCE / OVERLAY_WRITTEN in apps/emblemweave/src/gamedata.rs). A folder whose `.written` is missing or does not match
// `.source` holds an interrupted or older write: serving it can mix stale files with the package. Folders with no `.source`
// (installed mods, manual overlays, older launchers) are left alone.
bool read_overlay_marker(const std::filesystem::path& p, std::string& out) {
    std::ifstream f(p, std::ios::binary);
    if (!f) return false;
    char buf[4096];
    f.read(buf, sizeof buf - 1);
    if (f.bad()) return false;
    const size_t n = static_cast<size_t>(f.gcount());
    if (n == sizeof buf - 1 && f.peek() != std::char_traits<char>::eof()) return false;
    out.assign(buf, n);
    size_t first = 0, last = out.size();
    while (first < last && std::isspace(static_cast<unsigned char>(out[first]))) ++first;
    while (last > first && std::isspace(static_cast<unsigned char>(out[last - 1]))) --last;
    out = out.substr(first, last - first);
    return true;
}

bool package_overlay_complete(const std::filesystem::path& dir, std::string& why) {
    std::error_code ec;
    const std::filesystem::path source = dir / ".source";
    if (!std::filesystem::exists(source, ec)) {
        if (ec) {
            why = "cannot inspect .source: " + ec.message();
            return false;
        }
        return true;
    }
    std::string a, b;
    if (!read_overlay_marker(source, a) || a.empty()) {
        why = ".source is empty or unreadable";
        return false;
    }
    if (!read_overlay_marker(dir / ".written", b)) {
        why = ".written is missing or unreadable";
        return false;
    }
    if (a != b) {
        why = ".written does not match .source";
        return false;
    }
    return true;
}

// Everything build() produces. Replaced as a whole.
struct Layout {
    bool built = false;
    uint64_t size = 0;
    RomfsImage::Stats stats;
    std::array<uint8_t, kHeaderSize> header{};
    std::vector<uint8_t> tables;        // dir hash, dir table, file hash, file table, in that order from dir_hash_table_ofs
    std::vector<Segment> segs;          // contiguous, covering [0, size)
    std::vector<FileRec> files;         // in data order
    std::map<std::string, uint32_t> by_path;
    std::string package;                // the .nup or .nx, when the files come from one
    std::shared_ptr<nx::Reader> archive;  // the .nx reader the files are read through
};

#if defined(__EMSCRIPTEN__)
// Web build: the dump folder lives outside the browser. The PC build step lists it into /romfs_manifest.bin
// (web/c1/make_romfs_manifest.py); this builds the same RomFS tables as make_layout() from that manifest and points
// each file at /__romfs/<relative path>, which platform_web serves from the local agent with Range requests.
bool make_layout_web(const std::string& host_dir, Layout& L, std::string* err) {
    (void)host_dir;
    auto fail = [&](const std::string& m) { if (err) *err = m; return false; };
    nxrt::platform::File* mf = nxrt::platform::file_open("/romfs_manifest.bin", false);
    if (!mf) return fail("web build: /romfs_manifest.bin is missing (run web/c1/make_romfs_manifest.py and relink)");
    const int64_t msize = nxrt::platform::file_size(mf);
    if (msize <= 0) { nxrt::platform::file_close(mf); return fail("web build: /romfs_manifest.bin is empty or unreadable"); }
    std::vector<uint8_t> buf(static_cast<size_t>(msize));
    std::size_t got = 0;
    const bool rok = nxrt::platform::file_read_at(mf, 0, buf.data(), buf.size(), &got) && got == buf.size();
    nxrt::platform::file_close(mf);
    if (!rok) return fail("web build: cannot read /romfs_manifest.bin");
    std::size_t pos = 0;
    auto need = [&](size_t n) { return n <= buf.size() - pos; };
    auto rd32 = [&]() -> uint32_t { uint32_t v = 0; if (!need(4)) return 0; std::memcpy(&v, buf.data() + pos, 4); pos += 4; return v; };
    auto rd64 = [&]() -> uint64_t { uint64_t v = 0; if (!need(8)) return 0; std::memcpy(&v, buf.data() + pos, 8); pos += 8; return v; };
    if (buf.size() < 16 || std::memcmp(buf.data(), "NXRM", 4) != 0) return fail("web build: bad romfs manifest magic");
    pos = 4;
    const uint32_t version = rd32(), ndirs = rd32(), nfiles = rd32();
    if (version != 1) return fail("web build: unsupported romfs manifest version");
    struct WDir {
        std::string name, path;
        uint32_t parent = 0, entry = 0, sibling = kNone, first_child = kNone, first_file = kNone;
        std::vector<uint32_t> subdirs, kids_files;
    };
    struct WFile {
        std::string name, path, host;
        uint64_t size = 0, data = 0;
        uint32_t parent = 0, entry = 0, sibling = kNone;
    };
    std::vector<WDir> dirs(ndirs);
    std::vector<WFile> files(nfiles);
    for (uint32_t i = 0; i < ndirs; i++) {
        const uint32_t pi = rd32(), plen = rd32();
        if (!need(plen)) return fail("web build: truncated romfs manifest (dirs)");
        const std::string rel(reinterpret_cast<const char*>(buf.data() + pos), plen);
        pos += plen;
        WDir& d = dirs[i];
        if (i == 0) { d.path.clear(); d.name.clear(); d.parent = 0; continue; }
        const std::size_t slash = rel.rfind('/');
        d.name = slash == std::string::npos ? rel : rel.substr(slash + 1);
        d.path = "/" + rel;
        if (pi == kNone || pi >= i) return fail("web build: romfs manifest has a bad parent directory index");
        d.parent = pi;
        dirs[pi].subdirs.push_back(i);
    }
    for (uint32_t i = 0; i < nfiles; i++) {
        const uint32_t pi = rd32();
        const uint64_t sz = rd64();
        const uint32_t plen = rd32();
        if (!need(plen) || pi >= ndirs) return fail("web build: bad romfs manifest (files)");
        const std::string rel(reinterpret_cast<const char*>(buf.data() + pos), plen);
        pos += plen;
        WFile& f = files[i];
        const std::size_t slash = rel.rfind('/');
        f.name = slash == std::string::npos ? rel : rel.substr(slash + 1);
        f.path = "/" + rel;
        f.host = "/__romfs/" + rel;
        f.size = sz;
        f.parent = pi;
        dirs[pi].kids_files.push_back(i);
    }
    uint64_t dir_bytes = 0, file_bytes = 0;
    for (auto& d : dirs) { d.entry = static_cast<uint32_t>(dir_bytes); dir_bytes += kDirFixed + pad4(d.name.size()); }
    for (auto& f : files) { f.entry = static_cast<uint32_t>(file_bytes); file_bytes += kFileFixed + pad4(f.name.size()); }
    if (dir_bytes >= 0xFFFFFFF0ull || file_bytes >= 0xFFFFFFF0ull) return fail("web build: too many entries for a RomFS");
    uint64_t part = 0;
    for (auto& f : files) { part = align_up(part, kDataAlign); f.data = part; part += f.size; }
    for (auto& d : dirs) {
        d.first_child = d.subdirs.empty() ? kNone : dirs[d.subdirs.front()].entry;
        d.first_file = d.kids_files.empty() ? kNone : files[d.kids_files.front()].entry;
        for (std::size_t i = 0; i < d.subdirs.size(); i++) {
            WDir& c = dirs[d.subdirs[i]];
            c.parent = d.entry;
            c.sibling = i + 1 < d.subdirs.size() ? dirs[d.subdirs[i + 1]].entry : kNone;
        }
        for (std::size_t i = 0; i < d.kids_files.size(); i++) {
            WFile& c = files[d.kids_files[i]];
            c.parent = d.entry;
            c.sibling = i + 1 < d.kids_files.size() ? files[d.kids_files[i + 1]].entry : kNone;
        }
    }
    const uint64_t dbuckets = bucket_count(dirs.size());
    const uint64_t fbuckets = bucket_count(files.size());
    const uint64_t dhash_size = 4 * dbuckets, fhash_size = 4 * fbuckets;
    const uint64_t dhash_ofs = align_up(kPartitionOfs + part, 4);
    const uint64_t dtab_ofs = dhash_ofs + dhash_size;
    const uint64_t fhash_ofs = dtab_ofs + dir_bytes;
    const uint64_t ftab_ofs = fhash_ofs + fhash_size;
    const uint64_t image_size = ftab_ofs + file_bytes;
    L.tables.assign(static_cast<size_t>(dhash_size + dir_bytes + fhash_size + file_bytes), 0);
    uint8_t* dh = L.tables.data();
    uint8_t* dt = dh + dhash_size;
    uint8_t* fh = dt + dir_bytes;
    uint8_t* ft = fh + fhash_size;
    std::vector<uint32_t> dhead(dbuckets, kNone), fhead(fbuckets, kNone);
    for (const auto& d : dirs) {
        const uint32_t b = static_cast<uint32_t>(name_hash(d.parent, d.name) % dbuckets);
        uint8_t* e = dt + d.entry;
        put32(e + 0, d.parent);
        put32(e + 4, d.sibling);
        put32(e + 8, d.first_child);
        put32(e + 12, d.first_file);
        put32(e + 16, dhead[b]);
        put32(e + 20, static_cast<uint32_t>(d.name.size()));
        std::memcpy(e + kDirFixed, d.name.data(), d.name.size());
        dhead[b] = d.entry;
    }
    for (const auto& f : files) {
        const uint32_t b = static_cast<uint32_t>(name_hash(f.parent, f.name) % fbuckets);
        uint8_t* e = ft + f.entry;
        put32(e + 0, f.parent);
        put32(e + 4, f.sibling);
        put64(e + 8, f.data);
        put64(e + 16, f.size);
        put32(e + 24, fhead[b]);
        put32(e + 28, static_cast<uint32_t>(f.name.size()));
        std::memcpy(e + kFileFixed, f.name.data(), f.name.size());
        fhead[b] = f.entry;
    }
    for (std::size_t i = 0; i < dhead.size(); i++) put32(dh + 4 * i, dhead[i]);
    for (std::size_t i = 0; i < fhead.size(); i++) put32(fh + 4 * i, fhead[i]);
    std::memset(L.header.data(), 0, L.header.size());
    put64(L.header.data() + 0, kHeaderSize);
    put64(L.header.data() + 8, dhash_ofs);
    put64(L.header.data() + 16, dhash_size);
    put64(L.header.data() + 24, dtab_ofs);
    put64(L.header.data() + 32, dir_bytes);
    put64(L.header.data() + 40, fhash_ofs);
    put64(L.header.data() + 48, fhash_size);
    put64(L.header.data() + 56, ftab_ofs);
    put64(L.header.data() + 64, file_bytes);
    put64(L.header.data() + 72, kPartitionOfs);
    L.segs.clear();
    L.files.clear();
    L.by_path.clear();
    L.segs.push_back({0, kHeaderSize, Segment::Kind::kHeader, 0, 0});
    L.segs.push_back({kHeaderSize, kPartitionOfs - kHeaderSize, Segment::Kind::kZero, 0, 0});
    uint64_t cursor = kPartitionOfs, data_bytes = 0;
    for (const auto& f : files) {
        const uint64_t img = kPartitionOfs + f.data;
        if (img > cursor) L.segs.push_back({cursor, img - cursor, Segment::Kind::kZero, 0, 0});
        const uint32_t idx = static_cast<uint32_t>(L.files.size());
        FileRec rec;
        rec.host = f.host;
        rec.size = f.size;
        rec.image_off = img;
        rec.path = f.path;
        L.files.push_back(std::move(rec));
        L.by_path[f.path] = idx;
        if (f.size > 0) L.segs.push_back({img, f.size, Segment::Kind::kFile, 0, idx});
        cursor = img + f.size;
        data_bytes += f.size;
    }
    if (dhash_ofs > cursor) L.segs.push_back({cursor, dhash_ofs - cursor, Segment::Kind::kZero, 0, 0});
    L.segs.push_back({dhash_ofs, image_size - dhash_ofs, Segment::Kind::kTables, 0, 0});
    L.size = image_size;
    L.stats.files = ndirs ? nfiles : 0;
    L.stats.dirs = ndirs;
    L.stats.data_bytes = data_bytes;
    L.stats.data_offset = kPartitionOfs;
    L.built = true;
    return true;
}
#endif

// Lays out the host folder: entries sorted by full path in each table, file data in that order, 16-byte aligned.
bool make_layout(const std::string& host_dir, const std::vector<RomfsOverlay>& overlays, const RomfsEdits* edits, Layout& L,
                 std::string* err) {
#if defined(__EMSCRIPTEN__)
    if (!overlays.empty()) NXLOG_W("fs", "web build: %zu RomFS overlay(s) are not supported yet and are left out", overlays.size());
    (void)edits;
    return make_layout_web(host_dir, L, err);
#endif
    std::string msg;
    const bool packaged = nup::is_nup(host_dir);
    const bool archived = !packaged && nx::is_nx(host_dir);
    if (host_dir.empty()) {
        if (err) *err = "host folder name is empty";
        return false;
    }
    std::error_code ec;
    const std::filesystem::path abs = std::filesystem::absolute(fs_path(host_dir), ec);
    // A package is a single file and is served through its own reader, so only a path that is neither a package nor a folder is rejected here.
    if (ec || (!packaged && !archived && !std::filesystem::is_directory(abs, ec))) {
        if (err) *err = "not a folder: " + host_dir;
        return false;
    }
    Node root;
    root.is_dir = true;
    root.host = u8_of(abs);
    if (packaged || archived) L.package = host_dir;
    std::shared_ptr<nx::Reader> archive;
    bool scanned = false;
    if (archived)
        scanned = scan_nx(host_dir, root, msg, archive);
    else if (packaged)
        scanned = scan_nup(host_dir, root, msg);
    else {
        const unsigned workers = scan_workers(host_dir);
        NXLOG_I("fs", "RomFS: listing the folders of %s on %u thread(s)", host_dir.c_str(), workers);
        scanned = list_tree(root, workers, msg);
    }
    if (!scanned) {
        if (err) *err = msg;
        return false;
    }
    if (archived) {
        L.archive = std::move(archive);
        NXLOG_I("fs", "nx: %s, %zu top-level RomFS entries", host_dir.c_str(), root.kids.size());
    }
    uint32_t taken = 0, installed_mod_files = 0, installed_mod_added_files = 0, package_overlay_files = 0, shadowed_mod_files = 0;
    size_t case_clash_files = 0;
    for (size_t i = 0; i < overlays.size(); i++) {
        const RomfsOverlay& o = overlays[i];
        std::error_code oec;
        const std::filesystem::path oabs = o.path.empty() ? std::filesystem::path() : std::filesystem::absolute(fs_path(o.path), oec);
        if (oabs.empty() || oec || !std::filesystem::is_directory(oabs, oec)) {
            NXLOG_W("fs", "romfs overlay '%s' is not a folder: left out", o.path.c_str());
            continue;
        }
        if (!o.installed_mod) {
            std::string why;
            if (!package_overlay_complete(oabs, why)) {
                NXLOG_W("fs", "romfs overlay '%s' left out: the launcher's write did not finish (%s); the package is served without it until it is rewritten",
                        o.path.c_str(), why.c_str());
                continue;
            }
        }
        Node ov;
        ov.is_dir = true;
        ov.host = u8_of(oabs);
        std::string omsg;
        if (!list_tree(ov, 1, omsg)) {
            NXLOG_W("fs", "romfs overlay '%s' left out: %s", o.path.c_str(), omsg.c_str());
            continue;
        }
        // The launcher keeps its own bookkeeping in the root of the package overlay it writes: ".source" (the package the folder came from)
        // and ".written" (the id it was built from), OVERLAY_SOURCE / OVERLAY_WRITTEN in apps/emblemweave/src/gamedata.rs. They are not game
        // files, but the overlay is served whole, so a complete install counted two files more than the complete RomFS and warned that the
        // game data was incomplete on every start (#94). Only a package overlay is filtered: a mod may ship a file of that name on purpose.
        if (!o.installed_mod) {
            const auto marker = [](const Node& k) { return !k.is_dir && (k.name == ".source" || k.name == ".written"); };
            ov.kids.erase(std::remove_if(ov.kids.begin(), ov.kids.end(), marker), ov.kids.end());
        }
        const std::string layer_label = o.installed_mod ? ("mod '" + o.name + "'") : ("package overlay '" + o.path + "'");
        report_case_clashes(ov, o.installed_mod ? "mods" : "fs", layer_label, case_clash_files);
        // merge into a copy, so an overlay that fails halfway (a path too long) leaves the tree as it was
        Node merged = root;
        uint32_t n = 0, added = 0;
        std::map<size_t, ShadowInfo> shadows;
        if (!merge(merged, ov, i, overlays, shadows, n, added, omsg)) {
            NXLOG_W("fs", "romfs overlay '%s' left out: %s", o.path.c_str(), omsg.c_str());
            continue;
        }
        root = std::move(merged);
        taken += n;
        if (o.installed_mod) {
            installed_mod_files += n;
            installed_mod_added_files += added;
        } else
            package_overlay_files += n;
        if (o.installed_mod)
            NXLOG_I("mods", "mod '%s': %u file(s) from RomFS", o.name.c_str(), n);
        else
            NXLOG_I("fs", "package overlay '%s': %u file(s)", o.path.c_str(), n);
        for (const auto& [victim, shadow] : shadows) {
            const RomfsOverlay& from = overlays[victim];
            shadowed_mod_files += shadow.files;
            if (o.installed_mod) {
                NXLOG_W("mods", "mod '%s' shadows %u file(s) from installed mod '%s' (first: %s); the later mod wins", o.name.c_str(),
                        shadow.files, from.name.c_str(), shadow.first.c_str());
            } else {
                NXLOG_W("mods", "package overlay '%s' shadows %u file(s) from installed mod '%s' (first: %s); package data must stay "
                                 "below mods, so the mod's files are not used",
                        o.path.c_str(), shadow.files, from.name.c_str(), shadow.first.c_str());
            }
        }
    }
    // One summary line for the startup log: every per-layer warning above names a mod and its first file, this says how many files
    // were decided by layer order (or by byte order inside one layer) in the whole image.
    if (shadowed_mod_files > 0 || case_clash_files > 0) {
        std::string line = "RomFS overlay collisions: ";
        if (shadowed_mod_files) line += std::to_string(shadowed_mod_files) + " file(s) from earlier installed mods replaced by a later layer";
        if (shadowed_mod_files && case_clash_files) line += "; ";
        if (case_clash_files) line += std::to_string(case_clash_files) + " file(s) differing only by letter case inside one layer merged in byte order";
        line += "; the warnings above name each layer, file and winner";
        NXLOG_W("mods", "%s", line.c_str());
    }
    if (!overlays.empty()) sort_tree(root);

    std::vector<Node*> dirs{&root}, files;
    flatten(root, dirs, files);
    auto by_path = [](const Node* a, const Node* b) { return a->path < b->path; };
    std::sort(dirs.begin(), dirs.end(), by_path);
    std::sort(files.begin(), files.end(), by_path);

    // Edits by code mods: the file as it stands after the overlays, changed in memory. Its size is the edited one from here on.
    uint32_t edited = 0;
    if (edits && edits->wants && edits->edit) {
        for (Node* f : files) {
            if (!edits->wants(f->path)) continue;
            if (f->packed) {
                NXLOG_W("fs", "romfs: %s is packed with zstd in the package: a mod's edit to it is left out", f->path.c_str());
                continue;
            }
            if (f->size > edits->max_size) {
                NXLOG_W("fs", "romfs: %s is too large to be edited by a mod (%llu bytes): served as it is", f->path.c_str(),
                        static_cast<unsigned long long>(f->size));
                continue;
            }
            std::vector<uint8_t> data;
            if (!read_whole(*f, data)) {
                NXLOG_W("fs", "romfs: %s cannot be read for a mod's edit: served as it is", f->path.c_str());
                continue;
            }
            const uint64_t before = f->size;
            if (!edits->edit(f->path, data)) continue;
            f->size = data.size();
            f->mem = std::make_shared<const std::vector<uint8_t>>(std::move(data));
            edited++;
            NXLOG_I("fs", "romfs: %s edited by a code mod: %llu -> %llu bytes", f->path.c_str(), static_cast<unsigned long long>(before),
                    static_cast<unsigned long long>(f->size));
        }
    }

    // Entry offsets in the two tables (root first: its path is empty).
    uint64_t dir_bytes = 0, file_bytes = 0;
    for (Node* d : dirs) {
        d->entry = static_cast<uint32_t>(dir_bytes);
        dir_bytes += kDirFixed + pad4(d->name.size());
    }
    for (Node* f : files) {
        f->entry = static_cast<uint32_t>(file_bytes);
        file_bytes += kFileFixed + pad4(f->name.size());
    }
    if (dir_bytes >= 0xFFFFFFF0ull || file_bytes >= 0xFFFFFFF0ull) {
        if (err) *err = "too many entries for a RomFS";
        return false;
    }

    // File data: each file at a multiple of 16 from the partition start.
    uint64_t part = 0;
    for (Node* f : files) {
        part = align_up(part, kDataAlign);
        f->data = part;
        part += f->size;
    }

    // Links: each directory's children in name order, as chains of sibling entries.
    for (Node* d : dirs) {
        std::vector<Node*> sub, fil;
        for (Node& k : d->kids) (k.is_dir ? sub : fil).push_back(&k);
        d->first_child = sub.empty() ? kNone : sub.front()->entry;
        d->first_file = fil.empty() ? kNone : fil.front()->entry;
        for (size_t i = 0; i < sub.size(); i++) {
            sub[i]->parent = d->entry;
            sub[i]->sibling = i + 1 < sub.size() ? sub[i + 1]->entry : kNone;
        }
        for (size_t i = 0; i < fil.size(); i++) {
            fil[i]->parent = d->entry;
            fil[i]->sibling = i + 1 < fil.size() ? fil[i + 1]->entry : kNone;
        }
    }

    // Table placement: the header is 0x50 bytes, the partition starts at 0x200, then the four tables, each 4-byte aligned.
    const uint64_t dbuckets = bucket_count(dirs.size());
    const uint64_t fbuckets = bucket_count(files.size());
    const uint64_t dhash_size = 4 * dbuckets, fhash_size = 4 * fbuckets;
    const uint64_t dhash_ofs = align_up(kPartitionOfs + part, 4);
    const uint64_t dtab_ofs = dhash_ofs + dhash_size;
    const uint64_t fhash_ofs = dtab_ofs + dir_bytes;
    const uint64_t ftab_ofs = fhash_ofs + fhash_size;
    const uint64_t image_size = ftab_ofs + file_bytes;

    L.tables.assign(dhash_size + dir_bytes + fhash_size + file_bytes, 0);
    uint8_t* dh = L.tables.data();
    uint8_t* dt = dh + dhash_size;
    uint8_t* fh = dt + dir_bytes;
    uint8_t* ft = fh + fhash_size;
    std::vector<uint32_t> dhead(dbuckets, kNone), fhead(fbuckets, kNone);

    for (Node* d : dirs) {
        const uint32_t b = static_cast<uint32_t>(name_hash(d->parent, d->name) % dbuckets);
        uint8_t* e = dt + d->entry;
        put32(e + 0, d->parent);
        put32(e + 4, d->sibling);
        put32(e + 8, d->first_child);
        put32(e + 12, d->first_file);
        put32(e + 16, dhead[b]);
        put32(e + 20, static_cast<uint32_t>(d->name.size()));
        std::memcpy(e + kDirFixed, d->name.data(), d->name.size());
        dhead[b] = d->entry;
    }
    for (Node* f : files) {
        const uint32_t b = static_cast<uint32_t>(name_hash(f->parent, f->name) % fbuckets);
        uint8_t* e = ft + f->entry;
        put32(e + 0, f->parent);
        put32(e + 4, f->sibling);
        put64(e + 8, f->data);
        put64(e + 16, f->size);
        put32(e + 24, fhead[b]);
        put32(e + 28, static_cast<uint32_t>(f->name.size()));
        std::memcpy(e + kFileFixed, f->name.data(), f->name.size());
        fhead[b] = f->entry;
    }
    for (size_t i = 0; i < dhead.size(); i++) put32(dh + 4 * i, dhead[i]);
    for (size_t i = 0; i < fhead.size(); i++) put32(fh + 4 * i, fhead[i]);

    std::memset(L.header.data(), 0, L.header.size());
    put64(L.header.data() + 0, kHeaderSize);
    put64(L.header.data() + 8, dhash_ofs);
    put64(L.header.data() + 16, dhash_size);
    put64(L.header.data() + 24, dtab_ofs);
    put64(L.header.data() + 32, dir_bytes);
    put64(L.header.data() + 40, fhash_ofs);
    put64(L.header.data() + 48, fhash_size);
    put64(L.header.data() + 56, ftab_ofs);
    put64(L.header.data() + 64, file_bytes);
    put64(L.header.data() + 72, kPartitionOfs);

    // Segments: header, padding, then each file's data with the zero gaps between, the zero gap up to the tables, the tables.
    L.segs.clear();
    L.files.clear();
    L.by_path.clear();
    L.segs.push_back({0, kHeaderSize, Segment::Kind::kHeader, 0, 0});
    L.segs.push_back({kHeaderSize, kPartitionOfs - kHeaderSize, Segment::Kind::kZero, 0, 0});
    uint64_t cursor = kPartitionOfs;
    uint64_t data_bytes = 0;
    for (Node* f : files) {
        const uint64_t img = kPartitionOfs + f->data;
        if (img > cursor) L.segs.push_back({cursor, img - cursor, Segment::Kind::kZero, 0, 0});
        const uint32_t idx = static_cast<uint32_t>(L.files.size());
        L.files.push_back({f->host, f->archived, f->nx_src, f->size, img, f->src, f->path, f->mem, f->packed, f->pkg});
        if (f->size > 0) L.segs.push_back({img, f->size, f->mem ? Segment::Kind::kMem : Segment::Kind::kFile, f->mem ? 0 : f->src, idx});
        L.by_path[f->path] = idx;
        cursor = img + f->size;
        data_bytes += f->size;
    }
    if (dhash_ofs > cursor) L.segs.push_back({cursor, dhash_ofs - cursor, Segment::Kind::kZero, 0, 0});
    L.segs.push_back({dhash_ofs, image_size - dhash_ofs, Segment::Kind::kTables, 0, 0});

    L.size = image_size;
    L.stats.files = static_cast<uint32_t>(files.size());
    L.stats.dirs = static_cast<uint32_t>(dirs.size());
    L.stats.data_bytes = data_bytes;
    L.stats.data_offset = kPartitionOfs;
    L.stats.overlay_files = taken;
    L.stats.installed_mod_files = installed_mod_files;
    L.stats.mod_added_files = installed_mod_added_files;
    L.stats.package_overlay_files = package_overlay_files;
    L.stats.shadowed_mod_files = shadowed_mod_files;
    L.stats.edited_files = edited;
    L.built = true;
    return true;
}

// One host file kept open. The box closes its handle when the last reader and the cache have let go of it.
struct HandleBox {
    nxrt::platform::File* f = nullptr;
    HandleBox() = default;
    HandleBox(const HandleBox&) = delete;
    HandleBox& operator=(const HandleBox&) = delete;
    ~HandleBox() { nxrt::platform::file_close(f); }
};

struct OpenSlot {
    std::string host;
    uint64_t used = 0;
    std::shared_ptr<HandleBox> box;
};

}  // namespace

struct RomfsImage::Impl {
    Layout l;
    mutable std::mutex mu;                  // guards cache, tick, read_seen and unretained_warned
    mutable std::vector<uint8_t> read_seen; // per file: read at least once (the game's loads, in the log and the crash report)
    mutable std::vector<uint8_t> unretained_warned;   // per file: the oversize warning was logged
    void note_read(uint32_t idx) const {
        {
            std::lock_guard<std::mutex> lk(mu);
            if (idx >= read_seen.size() || read_seen[idx]) return;
            read_seen[idx] = 1;
        }
        const std::string& path = l.files[idx].path;
        NXLOG_D("fs", "romfs: first read of %s", path.c_str());
        diag_note_file("rom", path.c_str());
    }
    // A packed entry over the per-entry cap is not kept in memory: it decodes into a temporary file. Say it once per file when that
    // happens (the temporary file needs disk space, and a folder build serves such a file without decoding).
    void note_unretained(uint32_t idx) const {
        {
            std::lock_guard<std::mutex> lk(mu);
            if (idx >= unretained_warned.size() || unretained_warned[idx]) return;
            unretained_warned[idx] = 1;
        }
        NXLOG_I("fs", "romfs: %s is %llu MiB decoded, over the packed cache's per-file cap: it is decoded on demand into a temporary "
                       "file and is not kept in memory",
                l.files[idx].path.c_str(), static_cast<unsigned long long>(l.files[idx].size >> 20));
    }
    mutable std::vector<OpenSlot> cache;    // at most kOpenFiles entries
    mutable uint64_t tick = 0;

    // Zstd entries of the package, by file index: each Stream decodes only the prefix a read needs (nup.h). Entries within the
    // per-file cap are retained in the LRU cache, charged the memory they actually hold (it grows as reads decode more of them); a
    // larger entry is kept in packed_spills and decodes into a temporary file. That spill map is a bounded LRU of its own, charged
    // the temporary-file bytes written and the number of open entries, so a long session cannot accumulate spill files or handles
    // without bound.
    static constexpr uint64_t kPackedBudget = 1536ull << 20;
    static constexpr uint64_t kPackedEntryCap = 256ull << 20;
    static constexpr uint64_t kPackedSpillBudget = 2ull << 30;
    static constexpr size_t kMaxPackedSpills = 16;
    mutable PackedCache packed_cache{kPackedBudget, kPackedEntryCap};
    mutable PackedSpillCache packed_spills{kPackedSpillBudget, kMaxPackedSpills};

    // Periodic line on the packed cache in the normal log while a packed image is in use (at most once every 60 s, only when the
    // figures changed since the last line). The same numbers are gauges (fs.romfs_packed_*) in the soak CSV and the freeze report.
    mutable std::mutex packed_log_mu;
    mutable std::atomic<int64_t> packed_log_next_s{0};
    mutable uint64_t packed_log_bytes = 0, packed_log_evictions = 0, packed_log_skipped = 0;
    mutable uint64_t packed_log_spill_files = 0, packed_log_spill_bytes = 0, packed_log_spill_evictions = 0;
    void maybe_log_packed() const {
        const int64_t now_s = std::chrono::duration_cast<std::chrono::seconds>(std::chrono::steady_clock::now().time_since_epoch()).count();
        if (now_s < packed_log_next_s.load(std::memory_order_relaxed)) return;
        std::lock_guard<std::mutex> lk(packed_log_mu);
        if (now_s < packed_log_next_s.load(std::memory_order_relaxed)) return;
        packed_log_next_s.store(now_s + 60, std::memory_order_relaxed);
        const PackedCache::Stats st = packed_cache.stats();
        uint64_t spill_files = 0, spill_bytes = 0, spill_evictions = 0;
        {
            std::lock_guard<std::mutex> lk(mu);
            const PackedSpillCache::Stats sp = packed_spills.stats();
            spill_files = sp.files;
            spill_bytes = sp.bytes;
            spill_evictions = sp.evictions;
        }
        if (st.bytes == packed_log_bytes && st.evictions == packed_log_evictions && st.skipped == packed_log_skipped &&
            spill_files == packed_log_spill_files && spill_bytes == packed_log_spill_bytes &&
            spill_evictions == packed_log_spill_evictions)
            return;
        packed_log_bytes = st.bytes;
        packed_log_evictions = st.evictions;
        packed_log_skipped = st.skipped;
        packed_log_spill_files = spill_files;
        packed_log_spill_bytes = spill_bytes;
        packed_log_spill_evictions = spill_evictions;
        NXLOG_I("fs", "packed cache: %.1f MiB in %llu file(s) (peak %.1f MiB), %llu eviction(s), %llu file(s) over the per-file cap (streamed from a temporary file), "
                       "%.1f MiB in %llu spill file(s), %llu spill eviction(s), %llu large decode wait(s)",
                static_cast<double>(st.bytes) / (1024.0 * 1024.0), static_cast<unsigned long long>(st.entries), static_cast<double>(st.peak) / (1024.0 * 1024.0),
                static_cast<unsigned long long>(st.evictions), static_cast<unsigned long long>(st.skipped),
                static_cast<double>(spill_bytes) / (1024.0 * 1024.0), static_cast<unsigned long long>(spill_files),
                static_cast<unsigned long long>(spill_evictions), static_cast<unsigned long long>(st.large_decode_waits));
    }

    // A pinned stream for a packed file idx, opened on first use. Creating it does no I/O; the first read decodes only the prefix it
    // needs. A lease releases the pin and refreshes the cache's byte accounting (or drops a failed entry) when the read ends.
    struct PackedLease {
        const Impl* owner = nullptr;
        uint32_t idx = 0;
        std::shared_ptr<nup::Stream> stream;
        bool spilled = false;
        bool ok = true;
        PackedLease() = default;
        PackedLease(const Impl* o, uint32_t i, std::shared_ptr<nup::Stream> s, bool sp)
            : owner(o), idx(i), stream(std::move(s)), spilled(sp) {}
        PackedLease(const PackedLease&) = delete;
        PackedLease& operator=(const PackedLease&) = delete;
        PackedLease(PackedLease&& other) noexcept
            : owner(other.owner), idx(other.idx), stream(std::move(other.stream)), spilled(other.spilled), ok(other.ok) {
            other.owner = nullptr;
        }
        PackedLease& operator=(PackedLease&& other) noexcept {
            if (this != &other) {
                finish();
                owner = other.owner;
                idx = other.idx;
                stream = std::move(other.stream);
                spilled = other.spilled;
                ok = other.ok;
                other.owner = nullptr;
            }
            return *this;
        }
        ~PackedLease() { finish(); }
        void finish() {
            if (!owner) return;
            const Impl* o = owner;
            owner = nullptr;
            o->release_packed(idx, stream.get(), spilled, ok, stream->memory(), stream->spilled());
        }
    };

    PackedLease packed_lease(uint32_t idx) const {
        PackedLease lease;
        bool unretained = false;
        PackedSpillCache::Streams evicted;
        {
            std::lock_guard<std::mutex> lk(mu);
            if (auto hit = packed_cache.pin(idx)) return PackedLease(this, idx, std::move(hit), false);
            if (auto hit = packed_spills.pin(idx)) return PackedLease(this, idx, std::move(hit), true);
            const nup::File& f = l.files[idx].pkg;
            nup::Stream::Options options;
            options.spill_above = kPackedEntryCap;
            auto stream = std::make_shared<nup::Stream>(l.package, f, options);
            if (f.size > kPackedEntryCap) {
                packed_spills.insert_pinned(idx, stream, evicted);
                packed_cache.note_skipped();
                lease = PackedLease(this, idx, std::move(stream), true);
                unretained = true;
            } else {
                packed_cache.insert_pinned(idx, stream, 0);
                lease = PackedLease(this, idx, std::move(stream), false);
            }
        }
        // Close evicted spill handles and delete their temporary files without holding the image lock.
        evicted.clear();
        if (unretained) note_unretained(idx);
        maybe_log_packed();
        return lease;
    }

    void release_packed(uint32_t idx, nup::Stream* which, bool spilled, bool ok, uint64_t memory, uint64_t spill_bytes) const {
        PackedSpillCache::Streams evicted;
        {
            std::lock_guard<std::mutex> lk(mu);
            if (spilled) {
                packed_spills.release(idx, which, ok, spill_bytes, evicted);
            } else if (!ok) {
                packed_cache.remove(idx, which);
            } else {
                packed_cache.release(idx, which, memory);
            }
        }
        // Close evicted spill handles and delete their temporary files without holding the image lock.
        evicted.clear();
        maybe_log_packed();
    }

    // The handle for a host file, opened if it is not cached. One handle serves every packed/stored entry of the same package, and
    // the least recently used host file is dropped when the cache is full.
    std::shared_ptr<HandleBox> acquire(const std::string& host) const {
        std::lock_guard<std::mutex> lk(mu);
        for (OpenSlot& s : cache) {
            if (s.host == host) {
                s.used = ++tick;
                return s.box;
            }
        }
        nxrt::platform::File* opened = nxrt::platform::file_open(host.c_str(), false);
        if (!opened) return nullptr;
        auto box = std::make_shared<HandleBox>();
        box->f = opened;
        if (cache.size() < kOpenFiles) {
            cache.push_back(OpenSlot{host, ++tick, box});
        } else {
            auto victim = std::min_element(cache.begin(), cache.end(),
                                           [](const OpenSlot& a, const OpenSlot& b) { return a.used < b.used; });
            *victim = OpenSlot{host, ++tick, box};
        }
        return box;
    }

    // Positioned reads (OVERLAPPED offset), so concurrent readers of one handle need no seek lock.
    bool read_host(uint32_t idx, uint64_t ofs, uint8_t* out, uint64_t n) const {
        const FileRec& rec = l.files[idx];
        if (rec.packed) {
            // The caller's offset is absolute in the package file (the segment carries the compressed extent's start), and the decoded
            // content starts at that extent: read from the file's own offset.
            const uint64_t in = ofs >= rec.src ? ofs - rec.src : 0;
            auto lease = packed_lease(idx);
            const auto& stream = lease.stream;
            const bool in_range = in <= stream->size() && n <= stream->size() - in;
            const bool large_decode = rec.pkg.size > (kPackedEntryCap / 2) && n > 0 && in_range && stream->decoded() < in + n;
            if (large_decode) packed_cache.acquire_large_decode();
            std::string err;
            const bool ok = stream->read(in, out, n, &err);
            if (large_decode) packed_cache.release_large_decode();
            lease.ok = ok;
            if (!ok) {
                NXLOG_E("fs", "nup: %s", err.c_str());
                return false;
            }
            return true;
        }
        if (rec.archived) {
            const mem::ww::OsWriteScope ws(out, n);
            if (!l.archive || !l.archive->read(rec.nx_src, ofs, out, n)) {
                NXLOG_E("fs", "nx: cannot read %s at %llu", rec.path.c_str(), static_cast<unsigned long long>(ofs));
                return false;
            }
            return true;
        }
        std::shared_ptr<HandleBox> box = acquire(rec.host);
        if (!box) return false;
        const mem::ww::OsWriteScope ws(out, n);   // reading into a page the write tracker made read-only
        std::size_t got = 0;
        // A short read means the file shrank since build(): an error, not zeros.
        if (!nxrt::platform::file_read_at(box->f, static_cast<int64_t>(ofs), out, static_cast<std::size_t>(n), &got) || got != n) return false;
        return true;
    }

    bool read_image(uint64_t offset, void* dst, uint64_t len) const {
        const Layout& L = l;
        if (!L.built || offset > L.size || len > L.size - offset) return false;
        if (len == 0) return true;
        uint8_t* out = static_cast<uint8_t*>(dst);
        auto it = std::upper_bound(L.segs.begin(), L.segs.end(), offset,
                                   [](uint64_t v, const Segment& g) { return v < g.off; });
        std::size_t i = static_cast<std::size_t>(it - L.segs.begin()) - 1;
        while (len > 0) {
            const Segment& g = L.segs[i];
            const uint64_t within = offset - g.off;
            const uint64_t n = std::min(len, g.len - within);
            switch (g.kind) {
                case Segment::Kind::kHeader: std::memcpy(out, L.header.data() + g.src + within, n); break;
                case Segment::Kind::kTables: std::memcpy(out, L.tables.data() + g.src + within, n); break;
                case Segment::Kind::kZero: std::memset(out, 0, n); break;
                case Segment::Kind::kFile:
                    note_read(g.file);
                    if (!read_host(g.file, g.src + within, out, n)) return false;
                    break;
                case Segment::Kind::kMem:
                    note_read(g.file);
                    std::memcpy(out, L.files[g.file].mem->data() + within, n);
                    break;
            }
            out += n;
            offset += n;
            len -= n;
            i++;
        }
        return true;
    }

    // ---- table lookups over the built image (directory/file hash-table entries) ------------------------------------------
    uint64_t hdr64(size_t field) const { return get64(l.header.data() + 8 * field); }
    bool table_layout_ok() const {
        if (!l.built || l.header.size() < kHeaderSize) return false;
        const uint64_t dh = hdr64(1), dt = hdr64(3), ft = hdr64(7);
        if (dh > dt || dh > ft) return false;
        if (dt - dh > l.tables.size() || ft - dh > l.tables.size()) return false;
        return true;
    }
    bool dir_entry_valid(uint32_t e) const {
        const uint64_t base = hdr64(3) - hdr64(1) + e;
        if (base + kDirFixed > l.tables.size()) return false;
        const uint32_t n = get32(l.tables.data() + base + 20);
        return n <= l.tables.size() - base - kDirFixed;
    }
    bool file_entry_valid(uint32_t e) const {
        const uint64_t base = hdr64(7) - hdr64(1) + e;
        if (base + kFileFixed > l.tables.size()) return false;
        const uint32_t n = get32(l.tables.data() + base + 28);
        return n <= l.tables.size() - base - kFileFixed;
    }
    bool dir_name_eq(uint32_t e, const std::string& name) const {
        const uint64_t base = hdr64(3) - hdr64(1) + e;
        const uint32_t n = get32(l.tables.data() + base + 20);
        return n == name.size() && std::memcmp(l.tables.data() + base + kDirFixed, name.data(), n) == 0;
    }
    bool file_name_eq(uint32_t e, const std::string& name) const {
        const uint64_t base = hdr64(7) - hdr64(1) + e;
        const uint32_t n = get32(l.tables.data() + base + 28);
        return n == name.size() && std::memcmp(l.tables.data() + base + kFileFixed, name.data(), n) == 0;
    }
    bool lookup_path(const std::string& path, uint32_t* out_entry, bool* out_dir, uint64_t* out_size) const {
        if (!table_layout_ok() || path.empty() || path[0] != '/') return false;
        const uint64_t dt = hdr64(3) - hdr64(1), ft = hdr64(7) - hdr64(1);
        uint32_t e = 0;
        bool is_dir = true;
        uint64_t size = 0;
        if (path.size() == 1) {
            if (out_entry) *out_entry = 0;
            if (out_dir) *out_dir = true;
            if (out_size) *out_size = 0;
            return true;
        }
        std::size_t i = 1;
        while (i <= path.size()) {
            std::size_t j = path.find('/', i);
            if (j == std::string::npos) j = path.size();
            if (j == i) return false;
            const std::string comp = path.substr(i, j - i);
            if (!is_dir || !dir_entry_valid(e)) return false;
            bool found = false;
            for (uint32_t c = get32(l.tables.data() + dt + e + 8); c != kNone;) {
                if (!dir_entry_valid(c)) return false;
                if (dir_name_eq(c, comp)) { e = c; is_dir = true; found = true; break; }
                c = get32(l.tables.data() + dt + c + 4);
            }
            if (!found) {
                for (uint32_t f = get32(l.tables.data() + dt + e + 12); f != kNone;) {
                    if (!file_entry_valid(f)) return false;
                    if (file_name_eq(f, comp)) {
                        if (j != path.size()) return false;
                        e = f; is_dir = false; size = get64(l.tables.data() + ft + f + 16); found = true; break;
                    }
                    f = get32(l.tables.data() + ft + f + 4);
                }
            }
            if (!found) return false;
            if (j == path.size()) break;
            i = j + 1;
        }
        if (out_entry) *out_entry = e;
        if (out_dir) *out_dir = is_dir;
        if (out_size) *out_size = size;
        return true;
    }
    bool stat_path(const std::string& path, bool* is_dir, uint64_t* size) const {
        uint32_t e = 0; bool d = false; uint64_t s = 0;
        if (!lookup_path(path, &e, &d, &s)) return false;
        if (is_dir) *is_dir = d;
        if (size) *size = s;
        return true;
    }
    bool list_path(const std::string& path, std::vector<RomfsImage::DirEntry>* out) const {
        uint32_t e = 0; bool d = false;
        if (!lookup_path(path, &e, &d, nullptr) || !d) return false;
        const uint64_t dt = hdr64(3) - hdr64(1), ft = hdr64(7) - hdr64(1);
        out->clear();
        for (uint32_t c = get32(l.tables.data() + dt + e + 8); c != kNone;) {
            if (!dir_entry_valid(c)) return false;
            const uint64_t base = dt + c;
            const uint32_t n = get32(l.tables.data() + base + 20);
            out->push_back({std::string(reinterpret_cast<const char*>(l.tables.data() + base + kDirFixed), n), true, 0});
            c = get32(l.tables.data() + base + 4);
        }
        for (uint32_t f = get32(l.tables.data() + dt + e + 12); f != kNone;) {
            if (!file_entry_valid(f)) return false;
            const uint64_t base = ft + f;
            const uint32_t n = get32(l.tables.data() + base + 28);
            out->push_back({std::string(reinterpret_cast<const char*>(l.tables.data() + base + kFileFixed), n), false, get64(l.tables.data() + base + 16)});
            f = get32(l.tables.data() + base + 4);
        }
        std::sort(out->begin(), out->end(), [](const RomfsImage::DirEntry& a, const RomfsImage::DirEntry& b) { return a.name < b.name; });
        return true;
    }
    bool read_path(const std::string& path, uint64_t offset, void* dst, uint64_t len, uint64_t* got) const {
        *got = 0;
        uint32_t e = 0; bool d = false; uint64_t size = 0;
        if (!lookup_path(path, &e, &d, &size) || d) return false;
        if (offset >= size || len == 0) return true;
        const uint64_t n = len < size - offset ? len : size - offset;
        const uint64_t data = get64(l.tables.data() + hdr64(7) - hdr64(1) + e + 8);
        if (!read_image(hdr64(9) + data + offset, dst, n)) return false;
        *got = n;
        return true;
    }
};

RomfsImage::RomfsImage() : p_(std::make_unique<Impl>()) {}
RomfsImage::~RomfsImage() = default;

bool RomfsImage::build(const std::string& host_dir, std::string* err, const std::vector<std::string>& overlays, const RomfsEdits* edits) {
    std::vector<RomfsOverlay> layers;
    layers.reserve(overlays.size());
    for (const std::string& path : overlays) layers.emplace_back(path, std::string(), false);
    return build(host_dir, err, layers, edits);
}

bool RomfsImage::build(const std::string& host_dir, std::string* err, const std::vector<RomfsOverlay>& overlays, const RomfsEdits* edits) {
    Layout fresh;
    const bool ok = make_layout(host_dir, overlays, edits, fresh, err);
    PackedSpillCache::Streams evicted;
    {
        std::lock_guard<std::mutex> lk(p_->mu);
        p_->cache.clear();
        p_->packed_cache.clear();
        p_->packed_spills.clear(evicted);
        p_->l = ok ? std::move(fresh) : Layout{};
        p_->read_seen.assign(p_->l.files.size(), 0);
        p_->unretained_warned.assign(p_->l.files.size(), 0);
    }
    evicted.clear();
    return ok;
}

bool RomfsImage::built() const { return p_->l.built; }
uint64_t RomfsImage::size() const { return p_->l.size; }
RomfsImage::Stats RomfsImage::stats() const {
    Stats s;
    uint32_t spill_files = 0;
    uint64_t spill_bytes = 0, spill_evictions = 0;
    {
        std::lock_guard<std::mutex> lk(p_->mu);
        s = p_->l.stats;
        const PackedSpillCache::Stats sp = p_->packed_spills.stats();
        spill_files = static_cast<uint32_t>(sp.files);
        spill_bytes = sp.bytes;
        spill_evictions = sp.evictions;
    }
    const PackedCache::Stats packed = p_->packed_cache.stats();
    s.packed_cache_bytes = packed.bytes;
    s.packed_cache_peak = packed.peak;
    s.packed_cache_files = static_cast<uint32_t>(packed.entries);
    s.packed_cache_evictions = packed.evictions;
    s.packed_cache_skipped = packed.skipped;
    s.packed_spill_files = spill_files;
    s.packed_spill_bytes = spill_bytes;
    s.packed_spill_evictions = spill_evictions;
    return s;
}

bool RomfsImage::read(uint64_t offset, void* dst, uint64_t len) const {
    return p_->read_image(offset, dst, len);
}

bool RomfsImage::file_extent(const std::string& path, uint64_t* offset, uint64_t* size) const {
    const Layout& L = p_->l;
    auto it = L.by_path.find(path);
    if (it == L.by_path.end()) return false;
    const FileRec& f = L.files[it->second];
    if (offset) *offset = f.image_off;
    if (size) *size = f.size;
    return true;
}

bool RomfsImage::stat(const std::string& path, bool* is_dir, uint64_t* size) const {
    return p_->stat_path(path, is_dir, size);
}

bool RomfsImage::list_dir(const std::string& path, std::vector<DirEntry>* out) const {
    return out && p_->list_path(path, out);
}

bool RomfsImage::read_file(const std::string& path, uint64_t offset, void* dst, uint64_t len, uint64_t* got) const {
    uint64_t tmp = 0;
    if (!p_->read_path(path, offset, dst, len, got ? got : &tmp)) return false;
    if (!got) { /* caller ignored count */ }
    return true;
}

}  // namespace nxrt::services::fs
