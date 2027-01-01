// SPDX-License-Identifier: GPL-3.0-or-later
// Host-folder volumes for fsp-srv; see fs_volume.h for the model. The journal idea (committed folder, copy-on-write work folder,
// tombstones, commit decided by one rename) is from smo-recomp runtime/fs/nnfs.c (GPL-3.0); the code is new.
#define _SILENCE_CXX20_U8PATH_DEPRECATION_WARNING
#include "fs_volume.h"
#include "fs_romfs.h"

#include <algorithm>
#include <atomic>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <map>
#include <sstream>

#ifndef _WIN32
#include <fcntl.h>
#include <unistd.h>
#endif

#include "nxrt/log.h"
#include "nxrt/platform.h"
#include "nxrt/write_watch.h"

namespace stdfs = std::filesystem;

namespace nxrt::services::fs {

namespace {

std::atomic<int> g_crash_point{0};
std::atomic<int> g_commit_fault{0};
std::atomic<int> g_commit_fault_step{1};   // kFaultApply: which apply step fails

stdfs::path u8(const std::string& s) { return stdfs::u8path(s); }
std::string to_u8(const stdfs::path& p) {
    auto s = p.u8string();
    return std::string(s.begin(), s.end());
}

std::string rel_of(const std::string& path) { return path.size() > 1 ? path.substr(1) : std::string(); }

std::string parent_of(const std::string& path) {
    const size_t i = path.rfind('/');
    return i == 0 || i == std::string::npos ? std::string("/") : path.substr(0, i);
}

// Flushes directory entries after creates/moves/deletes so a power loss cannot lose a committed step. Windows relies on
// MoveFileExW's MOVEFILE_WRITE_THROUGH in file_rename for the entry changes it performs.
bool sync_directory(const stdfs::path& dir) {
#ifdef _WIN32
    (void)dir;
    return true;
#else
    const std::string d = dir.empty() ? "." : to_u8(dir);
    int flags = O_RDONLY | O_CLOEXEC;
#ifdef O_DIRECTORY
    flags |= O_DIRECTORY;
#endif
    const int fd = ::open(d.c_str(), flags);
    if (fd < 0) return false;
    const bool ok = ::fsync(fd) == 0;
    ::close(fd);
    return ok;
#endif
}

// Positioned I/O on a platform file (several threads may call it at once: no shared file position is moved).
class HostFile final : public VFile {
public:
    HostFile(nxrt::platform::File* f, uint32_t mode) : f_(f), mode_(mode) {}
    ~HostFile() override { nxrt::platform::file_close(f_); }
    uint32_t read(int64_t offset, void* dst, uint64_t size, uint64_t* got) override {
        *got = 0;
        if (offset < 0) return rc::kOutOfRange;
        if (!(mode_ & kModeRead)) return rc::kReadNotPermitted;
        uint8_t* d = static_cast<uint8_t*>(dst);
        const mem::ww::OsWriteScope ws(d, size);   // reading into a page the write tracker made read-only
        uint64_t at = 0;
        while (at < size) {
            std::size_t n = 0;
            if (!nxrt::platform::file_read_at(f_, offset + static_cast<int64_t>(at), d + at, static_cast<std::size_t>(size - at), &n))
                return rc::kGenericFailure;
            if (n == 0) break;   // the end of the file
            *got += n;
            at += n;
        }
        return 0;
    }
    uint32_t write(int64_t offset, const void* src, uint64_t size) override {
        if (offset < 0) return rc::kOutOfRange;
        if (!(mode_ & kModeWrite)) return rc::kWriteNotPermitted;
        int64_t cur = 0;
        get_size(&cur);
        if (static_cast<uint64_t>(offset) + size > static_cast<uint64_t>(cur) && !(mode_ & kModeAppend)) return rc::kNoAppend;
        const auto* s = static_cast<const uint8_t*>(src);
        const mem::ww::OsReadScope rs(s, size);   // writing from a page the write tracker guarded (a deferred GPU result)
        return nxrt::platform::file_write_at(f_, offset, s, static_cast<std::size_t>(size)) ? 0 : rc::kGenericFailure;
    }
    uint32_t flush() override { return (mode_ & kModeWrite) ? (nxrt::platform::file_flush(f_) ? 0 : rc::kGenericFailure) : 0; }
    uint32_t set_size(int64_t size) override {
        if (!(mode_ & kModeWrite)) return rc::kWriteNotPermitted;
        if (size < 0) return rc::kOutOfRange;
        std::lock_guard<std::mutex> lk(size_mu_);
        return nxrt::platform::file_truncate(f_, size) ? 0 : rc::kGenericFailure;
    }
    uint32_t get_size(int64_t* size) override {
        const int64_t n = nxrt::platform::file_size(f_);
        if (n < 0) return rc::kGenericFailure;
        *size = n;
        return 0;
    }

private:
    nxrt::platform::File* f_;
    uint32_t mode_;
    std::mutex size_mu_;
};

struct Marker {
    std::vector<std::string> lines;
    stdfs::path work, root;
};

bool valid_rel_arg(const std::string& arg) {
    if (arg.empty() || arg.front() == '/' || arg.front() == '\\') return false;
    size_t at = 0;
    while (at <= arg.size()) {
        const size_t slash = arg.find('/', at);
        const std::string part = arg.substr(at, slash == std::string::npos ? std::string::npos : slash - at);
        if (part.empty() || part == "." || part == "..") return false;
        for (unsigned char c : part)
            if (c < 0x20 || c == '\\' || c == ':') return false;
        if (slash == std::string::npos) break;
        at = slash + 1;
    }
    return true;
}

// A marker is the single decision point of a commit: a truncated, unreadable or malformed marker must not be treated as
// an empty commit, because the steps already applied may have left the committed folder in a mixed state.
bool read_marker(const stdfs::path& marker, Marker& m) {
    std::ifstream in(marker, std::ios::binary);
    if (!in) return false;
    m = Marker{};
    std::string line;
    bool saw_w = false, saw_r = false;
    while (std::getline(in, line)) {
        if (!line.empty() && line.back() == '\r') line.pop_back();
        if (line.size() < 3 || line[1] != ' ') return false;
        const std::string arg = line.substr(2);
        if (line[0] == 'W') {
            if (saw_w || saw_r || arg.empty()) return false;
            m.work = u8(arg);
            saw_w = true;
        } else if (line[0] == 'R') {
            if (!saw_w || saw_r || arg.empty()) return false;
            m.root = u8(arg);
            saw_r = true;
        } else if (line[0] == 'D' || line[0] == 'M' || line[0] == 'F') {
            if (!saw_r || !valid_rel_arg(arg)) return false;
        } else {
            return false;
        }
        m.lines.push_back(line);
    }
    if (in.bad() || (!in.eof() && in.fail())) return false;
    return saw_w && saw_r;
}

// The work folder a marker names (its W line), even when another line is damaged: cleanup must not delete the only copy of
// a decided commit just because its marker needs repair.
stdfs::path marker_work(const stdfs::path& marker) {
    std::ifstream in(marker, std::ios::binary);
    if (!in) return stdfs::path{};
    std::string line;
    while (std::getline(in, line)) {
        while (!line.empty() && (line.back() == '\r' || line.back() == '\n')) line.pop_back();
        if (line.size() >= 3 && line[0] == 'W' && line[1] == ' ') return u8(line.substr(2));
    }
    return stdfs::path{};
}

// Two spellings of the same path (separators, case on Windows, extended prefix) name one folder when both exist.
bool same_file(const stdfs::path& a, const stdfs::path& b) {
    if (a.empty() || b.empty()) return false;
    std::error_code ec;
    if (stdfs::equivalent(a, b, ec)) return true;
    if (!ec) return false;
    return a.lexically_normal() == b.lexically_normal();
}

// Deletes `at` (the committed copy of `rel`) except the kept paths at or below it; true when something was kept.
bool remove_all_but(const stdfs::path& at, const std::string& rel, const std::set<std::string>& kept, std::error_code& ec) {
    bool inside = false;
    for (const std::string& k : kept)
        if (k == rel || (k.size() > rel.size() && k.compare(0, rel.size(), rel) == 0 && k[rel.size()] == '/')) {
            if (k == rel) return true;
            inside = true;
        }
    if (!inside) {
        stdfs::remove_all(at, ec);
        return false;
    }
    std::error_code iec;
    if (!stdfs::is_directory(at, iec)) return true;
    std::vector<std::pair<stdfs::path, std::string>> children;
    for (stdfs::directory_iterator it(at, ec), end; !ec && it != end; it.increment(ec))
        children.emplace_back(it->path(), rel + "/" + to_u8(it->path().filename()));
    for (const auto& [p, r] : children) {
        if (ec) break;
        remove_all_but(p, r, kept, ec);
    }
    return true;
}

// Read-only file view over a RomfsImage file (web volume): positioned reads go straight to the image's file data.
class RomfsVFile final : public VFile {
public:
    RomfsVFile(std::shared_ptr<RomfsImage> img, std::string path, uint32_t mode, uint64_t size)
        : img_(std::move(img)), path_(std::move(path)), mode_(mode), size_(size) {}
    uint32_t read(int64_t offset, void* dst, uint64_t size, uint64_t* got) override {
        *got = 0;
        if (offset < 0) return rc::kOutOfRange;
        if (!(mode_ & kModeRead)) return rc::kReadNotPermitted;
        if (size == 0) return 0;
        uint64_t n = 0;
        if (!img_->read_file(path_, static_cast<uint64_t>(offset), dst, size, &n)) return rc::kGenericFailure;
        *got = n;
        return 0;
    }
    uint32_t write(int64_t, const void*, uint64_t) override { return rc::kReadOnlyFileSystem; }
    uint32_t flush() override { return 0; }
    uint32_t set_size(int64_t) override { return rc::kReadOnlyFileSystem; }
    uint32_t get_size(int64_t* size) override { *size = static_cast<int64_t>(size_); return 0; }

private:
    std::shared_ptr<RomfsImage> img_;
    std::string path_;
    uint32_t mode_;
    uint64_t size_;
};

// Applies a decided commit. Marker lines: "W <work folder>", "R <committed folder>", then "D rel" (delete), "M rel" (make folder),
// "F rel" (move file work -> committed). Every step can be repeated, so a commit interrupted here is finished by running it again.
// Returns the number of steps, -1 when the marker cannot be read or a move fails (the marker then stays, to be run again).
// `stop_after` (> 0) stops after that many steps (crash simulation).
//
// A run again must not undo what the first run did. The D lines come first, and a path deleted and then written again before the commit
// (delete X, write X; or a folder deleted and made again with new files) has both a D and an F line: a second run would delete the X the
// first run moved in, and its F would find no work file left to move, so X was lost. An F whose work file is gone and whose committed
// file is there was already moved; a D keeps it (and the folders on its way), deleting everything else under the D's path.
int apply_marker(const stdfs::path& marker, int stop_after = 0, int fail_step = 0) {
    Marker m;
    if (!read_marker(marker, m)) return -1;
    const std::vector<std::string>& lines = m.lines;
    const stdfs::path& work = m.work;
    const stdfs::path& root = m.root;
    std::set<std::string> moved;   // F lines a run before this one already applied
    bool has_files = false;
    for (const std::string& line : lines)
        if (line[0] == 'F') has_files = true;
    if (has_files) {
        std::error_code wec;
        if (work.empty() || root.empty() || !stdfs::is_directory(work, wec) || wec) {
            NXLOG_E("fs", "commit: the marker names a work folder that is missing; keeping the marker for inspection");
            return -1;
        }
        for (const std::string& line : lines) {
            if (line[0] != 'F') continue;
            const std::string arg = line.substr(2);
            std::error_code fec;
            const bool in_work = stdfs::exists(work / u8(arg), fec);
            if (fec) {
                NXLOG_E("fs", "commit: checking %s in the work folder failed: %s", arg.c_str(), fec.message().c_str());
                return -1;
            }
            if (in_work) continue;
            fec.clear();
            const bool in_root = stdfs::exists(root / u8(arg), fec);
            if (fec) {
                NXLOG_E("fs", "commit: checking %s in the committed folder failed: %s", arg.c_str(), fec.message().c_str());
                return -1;
            }
            if (in_root) {
                moved.insert(arg);
            } else {
                NXLOG_E("fs", "commit: %s is missing from both the work folder and the committed folder", arg.c_str());
                return -1;
            }
        }
    }
    int n = 0;
    for (const std::string& line : lines) {
        if (line[0] == 'W' || line[0] == 'R' || work.empty() || root.empty()) continue;
        const std::string arg = line.substr(2);
        // A step that cannot be written (a locked file, a full disk) fails like a crash inside the apply: the marker stays decided
        // and the next recover() runs it again, so the slot is finished before it is read.
        if (fail_step > 0 && n + 1 == fail_step) {
            NXLOG_E("fs", "commit: applying step %d (%s %s) failed: simulated write failure", fail_step, std::string(1, line[0]).c_str(), arg.c_str());
            return -1;
        }
        if (line[0] == 'D') {
            std::error_code step_ec;
            if (moved.empty()) stdfs::remove_all(root / u8(arg), step_ec);
            else remove_all_but(root / u8(arg), arg, moved, step_ec);
            if (step_ec) {
                NXLOG_E("fs", "commit: deleting %s failed: %s", arg.c_str(), step_ec.message().c_str());
                return -1;
            }
            n++;
        } else if (line[0] == 'M') {
            std::error_code step_ec;
            stdfs::create_directories(root / u8(arg), step_ec);
            if (step_ec) {
                NXLOG_E("fs", "commit: creating folder %s failed: %s", arg.c_str(), step_ec.message().c_str());
                return -1;
            }
            n++;
        } else if (line[0] == 'F') {
            const stdfs::path a = work / u8(arg), b = root / u8(arg);
            std::error_code step_ec;
            const bool in_work = stdfs::exists(a, step_ec);
            if (step_ec) {
                NXLOG_E("fs", "commit: checking %s in the work folder failed: %s", arg.c_str(), step_ec.message().c_str());
                return -1;
            }
            if (in_work) {
                stdfs::create_directories(b.parent_path(), step_ec);
                if (!step_ec && !nxrt::platform::file_rename(to_u8(a).c_str(), to_u8(b).c_str(), true))
                    step_ec = std::make_error_code(std::errc::io_error);
                if (step_ec) {
                    NXLOG_E("fs", "commit: moving %s failed: %s", arg.c_str(), step_ec.message().c_str());
                    return -1;
                }
            } else if (moved.count(arg) == 0) {
                std::error_code rec;
                if (!stdfs::exists(b, rec) || rec) {
                    NXLOG_E("fs", "commit: %s is no longer in the work folder or the committed folder", arg.c_str());
                    return -1;
                }
            }
            n++;
        } else {
            continue;
        }
        if (stop_after > 0 && n >= stop_after) return n;
    }
    // Make the applied directory entries durable before the marker is removed: children first, then their parents.
    std::set<stdfs::path> sync_set;
    sync_set.insert(root);
    sync_set.insert(root.parent_path());
    if (has_files) {
        sync_set.insert(work);
        sync_set.insert(work.parent_path());
    }
    for (const std::string& line : lines) {
        if (line[0] != 'D' && line[0] != 'M' && line[0] != 'F') continue;
        const std::string arg = line.substr(2);
        const size_t slash = arg.rfind('/');
        const std::string parent = slash == std::string::npos ? std::string() : arg.substr(0, slash);
        sync_set.insert(root / u8(parent));
        if (line[0] == 'F') sync_set.insert(work / u8(parent));
    }
    std::vector<stdfs::path> sync_dirs(sync_set.begin(), sync_set.end());
    std::sort(sync_dirs.begin(), sync_dirs.end(), [](const stdfs::path& a, const stdfs::path& b) {
        return to_u8(a).size() > to_u8(b).size();
    });
    for (const stdfs::path& dir : sync_dirs) {
        std::error_code sec;
        if (!stdfs::is_directory(dir, sec)) continue;
        if (!sync_directory(dir)) {
            NXLOG_E("fs", "commit: syncing the folder %s failed", to_u8(dir).c_str());
            return -1;
        }
    }
    std::error_code ec;
    stdfs::remove(marker, ec);
    if (ec) {
        NXLOG_E("fs", "commit: the applied marker could not be removed: %s", ec.message().c_str());
        return -1;
    }
    if (!sync_directory(marker.parent_path())) {
        NXLOG_E("fs", "commit: syncing the folder after removing the marker failed");
        return -1;
    }
    return n;
}

}  // namespace

std::string save_folder_lock_name(const std::string& root) {
    // One folder must map to one mutex name however it is spelled (trailing slash, separators, case on Windows). Canonicalize
    // when the folder exists, and hash deterministically so builds with different standard libraries lock the same name.
    stdfs::path p = u8(root);
    std::error_code ec;
    const stdfs::path canon = stdfs::weakly_canonical(p, ec);
    if (!ec && !canon.empty()) p = canon;
    else p = p.lexically_normal();
    std::string key = to_u8(p);
#ifdef _WIN32
    for (char& c : key) {
        if (c == '\\') c = '/';
        if (c >= 'A' && c <= 'Z') c = static_cast<char>(c - 'A' + 'a');
    }
#endif
    while (key.size() > 1 && (key.back() == '/' || key.back() == '\\')) key.pop_back();
    uint64_t h = 0xcbf29ce484222325ull;
    for (unsigned char c : key) {
        h ^= c;
        h *= 0x100000001b3ull;
    }
    char name[64];
    std::snprintf(name, sizeof name, "nxrt_save_%016llx", static_cast<unsigned long long>(h));
    return name;
}

SaveFolderLock::SaveFolderLock(const std::string& root) {
    const std::string name = save_folder_lock_name(root);
    handle_ = nxrt::platform::named_mutex_create(name.c_str(), nullptr);
    if (handle_ && !nxrt::platform::named_mutex_lock(handle_)) {
        nxrt::platform::named_mutex_destroy(handle_);
        handle_ = nullptr;
    }
    if (!handle_) NXLOG_W("fs", "could not lock the save folder %s: commit and recovery will refuse", root.c_str());
}

SaveFolderLock::~SaveFolderLock() {
    if (!handle_) return;
    nxrt::platform::named_mutex_unlock(handle_);
    nxrt::platform::named_mutex_destroy(handle_);
}

// ---- path hygiene ----------------------------------------------------------------------------------------------------------------

bool normalize_path(const char* raw, size_t max_len, std::string* out, uint32_t* err) {
    out->clear();
    if (!raw) {
        *err = rc::kInvalidArgument;
        return false;
    }
    size_t n = 0;
    while (n < max_len && raw[n]) n++;
    if (n == max_len) {   // no terminator inside the buffer
        *err = rc::kTooLongPath;
        return false;
    }
    if (n > 0x300) {
        *err = rc::kTooLongPath;
        return false;
    }
    if (n == 0 || raw[0] != '/') {
        *err = rc::kInvalidArgument;
        return false;
    }
    std::string cur;
    std::vector<std::string> parts;
    for (size_t i = 0; i <= n; ++i) {
        const char c = i < n ? raw[i] : '/';
        if (c == '/') {
            if (cur == "." || cur == "..") {
                *err = rc::kInvalidArgument;
                return false;
            }
            if (!cur.empty()) parts.push_back(cur);
            cur.clear();
        } else if (c == '\\' || static_cast<unsigned char>(c) < 0x20 || c == ':' || c == '*' || c == '?' || c == '"' || c == '<' || c == '>' || c == '|') {
            *err = rc::kInvalidArgument;
            return false;
        } else {
            cur += c;
        }
    }
    for (const std::string& p : parts) {
        *out += "/";
        *out += p;
    }
    if (out->empty()) *out = "/";
    return true;
}

// ---- Volume ----------------------------------------------------------------------------------------------------------------------

struct Volume::Impl {
    stdfs::path root, work, marker, journal_file;
    std::mutex mu;
    std::set<std::string> tomb;   // committed paths deleted since the last commit (journalled volumes)
    bool journal = false, ro = false, ok = false;
    std::shared_ptr<RomfsImage> rom;   // set: read-only image-table volume (web build), no host folder behind it

    bool direct() const { return !journal; }
    stdfs::path cpath(const std::string& path) const { return root / u8(rel_of(path)); }
    stdfs::path wpath(const std::string& path) const { return (journal ? work : root) / u8(rel_of(path)); }

    // The committed layer shows `path` unless it or one of its parents was deleted since the last commit.
    bool committed_visible(const std::string& path) const {
        if (!journal) return false;   // direct volumes have one layer (wpath == cpath)
        for (size_t i = 1; i <= path.size(); ++i)
            if (i == path.size() || path[i] == '/')
                if (tomb.count(path.substr(0, i))) return false;
        std::error_code ec;
        return stdfs::exists(cpath(path), ec);
    }

    struct Found {
        bool exists = false, is_dir = false, in_work = false;
        stdfs::path host;
    };
    Found lookup(const std::string& path) const {
        Found f;
        std::error_code ec;
        if (path == "/") {
            f.exists = f.is_dir = f.in_work = true;
            f.host = wpath(path);
            return f;
        }
        const stdfs::path w = wpath(path);
        if (stdfs::exists(w, ec)) {
            f.exists = f.in_work = true;
            f.is_dir = stdfs::is_directory(w, ec);
            f.host = w;
            return f;
        }
        if (committed_visible(path)) {
            const stdfs::path c = cpath(path);
            f.exists = true;
            f.is_dir = stdfs::is_directory(c, ec);
            f.host = c;
        }
        return f;
    }

    // The parents of `path` exist as directories (in some layer); creates them in the work layer.
    uint32_t ensure_parents(const std::string& path) {
        const std::string par = parent_of(path);
        const Found f = lookup(par);
        if (!f.exists || !f.is_dir) return rc::kPathNotFound;
        std::error_code ec;
        stdfs::create_directories(wpath(par), ec);
        return ec ? rc::kGenericFailure : 0;
    }

    // Makes sure a committed file also exists in the work layer (copy on write).
    uint32_t materialize_file(const std::string& path) {
        std::error_code ec;
        if (!journal || stdfs::exists(wpath(path), ec)) return 0;
        if (!committed_visible(path)) return rc::kPathNotFound;
        if (const uint32_t r = ensure_parents(path)) return r;
        stdfs::copy_file(cpath(path), wpath(path), stdfs::copy_options::overwrite_existing, ec);
        return ec ? rc::kGenericFailure : 0;
    }

    // Copies the visible committed subtree under `path` into the work layer (before a directory rename).
    uint32_t materialize_tree(const std::string& path) {
        std::vector<DirItem> items;
        if (const uint32_t r = list(path, &items)) return r;
        std::error_code ec;
        stdfs::create_directories(wpath(path), ec);
        for (const DirItem& it : items) {
            const std::string child = (path == "/" ? "" : path) + "/" + it.name;
            if (it.is_dir) {
                if (const uint32_t r = materialize_tree(child)) return r;
            } else if (const uint32_t r = materialize_file(child)) {
                return r;
            }
        }
        return 0;
    }

    uint32_t list(const std::string& path, std::vector<DirItem>* out) {
        const Found f = lookup(path);
        if (!f.exists || !f.is_dir) return rc::kPathNotFound;
        std::map<std::string, DirItem> m;
        std::error_code ec;
        auto scan = [&](const stdfs::path& dir, bool committed) {
            for (stdfs::directory_iterator it(dir, ec), end; !ec && it != end; it.increment(ec)) {
                DirItem d;
                d.name = to_u8(it->path().filename());
                const std::string child = (path == "/" ? "" : path) + "/" + d.name;
                if (committed && tomb.count(child)) continue;
                std::error_code e2;
                d.is_dir = it->is_directory(e2);
                d.size = d.is_dir ? 0 : static_cast<int64_t>(it->file_size(e2));
                if (committed && m.count(d.name)) continue;
                m[d.name] = d;
            }
        };
        if (stdfs::exists(wpath(path), ec)) scan(wpath(path), false);
        if (journal && committed_visible(path)) scan(cpath(path), true);
        out->clear();
        for (auto& kv : m) out->push_back(kv.second);
        std::sort(out->begin(), out->end(), [](const DirItem& a, const DirItem& b) { return a.name < b.name; });
        return 0;
    }

    uint64_t used(const std::string& path) {
        std::vector<DirItem> items;
        if (list(path, &items)) return 0;
        uint64_t total = 0;
        for (const DirItem& it : items) {
            const std::string child = (path == "/" ? "" : path) + "/" + it.name;
            total += it.is_dir ? used(child) : static_cast<uint64_t>(it.size);
        }
        return total;
    }
};

Volume::Volume(std::shared_ptr<RomfsImage> romfs)
    : p_(std::make_unique<Impl>()), capacity_(0), journal_(false), read_only_(true) {
    p_->rom = std::move(romfs);
    p_->ok = p_->rom && p_->rom->built();
}

Volume::Volume(const std::string& root, bool journal, bool read_only, uint64_t capacity)
    : p_(std::make_unique<Impl>()), capacity_(capacity), journal_(journal), read_only_(read_only) {
    Impl& s = *p_;
    s.root = u8(root);
    s.journal = journal;
    s.ro = read_only;
    std::error_code ec;
    if (journal && read_only) {
        // A read-only mount sees the committed save only. It shares this process's work folder name with a writable mount of the
        // same save, so it must not touch that folder: it reads the committed folder as a direct volume, after finishing a decided
        // commit like any mount.
        s.journal = false;
        stdfs::create_directories(s.root, ec);
        const bool recovered = recover(root);
        s.ok = recovered && stdfs::is_directory(s.root, ec);
    } else if (journal) {
        stdfs::create_directories(s.root, ec);
        const bool recovered = recover(root);
        s.marker = stdfs::path(s.root.string() + ".commit");
        s.work = stdfs::path(s.root.string() + ".work." + std::to_string(nxrt::platform::process_id()));
        s.journal_file = stdfs::path(s.root.string() + ".journal." + std::to_string(nxrt::platform::process_id()));
        // A second open in this process starts from the committed state, unless a decided commit that could not be finished still needs
        // this work folder: its files then stay and go into this mount's next commit. A failed recovery also keeps it.
        bool keep_work = !recovered;
        const bool marker_present = stdfs::exists(s.marker, ec);
        if (ec) keep_work = true;   // cannot rule out a pending commit: keep its files
        else if (marker_present) {
            Marker pending;
            // A malformed marker cannot say which work folder holds the only copy of a decided commit: keep this one too.
            keep_work = !read_marker(s.marker, pending) || same_file(pending.work, s.work);
        }
        if (!keep_work) stdfs::remove_all(s.work, ec);
        ec.clear();
        stdfs::create_directories(s.work, ec);
        s.ok = recovered && stdfs::is_directory(s.root, ec) && stdfs::is_directory(s.work, ec);
    } else {
        s.ok = stdfs::is_directory(s.root, ec);
        if (!s.ok && !read_only) {
            stdfs::create_directories(s.root, ec);
            s.ok = stdfs::is_directory(s.root, ec);
        }
    }
}

Volume::~Volume() {
    if (!p_ || !p_->journal) return;
    std::error_code ec;
    // A decided commit that was not finished keeps its work folder: the next open rolls it forward. Otherwise the uncommitted
    // changes are dropped, as they are when a save is unmounted on the console without Commit.
    if (!stdfs::exists(p_->marker, ec)) stdfs::remove_all(p_->work, ec);
}

bool Volume::ok() const { return p_->ok; }

void Volume::set_crash_point_for_tests(int point) { g_crash_point = point; }
void Volume::set_commit_fault_for_tests(int fault, int step) {
    g_commit_fault_step = step > 0 ? step : 1;
    g_commit_fault = fault;
}

bool Volume::recover(const std::string& root_s) {
    const stdfs::path root = u8(root_s);
    SaveFolderLock lock(root_s);
    if (!lock.held()) {
        NXLOG_E("fs", "could not lock the save folder %s: recovery deferred", root_s.c_str());
        return false;
    }
    bool recovered = true;
    std::error_code ec;
    const stdfs::path marker(root.string() + ".commit");
    const bool marker_at_start = stdfs::exists(marker, ec);
    if (ec) {
        NXLOG_E("fs", "could not check the marker of %s: recovery failed", root_s.c_str());
        recovered = false;
    } else if (marker_at_start) {
        const int n = apply_marker(marker);
        if (n < 0) {
            // The rest of the decided commit is in the work folder its marker names: that folder is kept for the next attempt.
            NXLOG_E("fs", "a commit of %s was interrupted after it was decided and could not be applied; it stays decided for the next attempt", root_s.c_str());
            recovered = false;
        } else {
            NXLOG_W("fs", "a commit of %s was interrupted after it was decided: finished now (%d changes)", root_s.c_str(), n);
        }
    }
    // Work folders and journals of processes that no longer run. While a marker cannot be applied (or is malformed), keep
    // every work folder: the marker may name one that holds the only copy of a decided save.
    stdfs::path kept_work;
    bool marker_pending = false;
    {
        std::error_code mec;
        marker_pending = stdfs::exists(marker, mec) || mec;
        if (marker_pending && !mec) kept_work = marker_work(marker);
    }
    const stdfs::path dir = root.parent_path();
    const std::string stem = root.filename().string();
    for (stdfs::directory_iterator it(dir, ec), end; !ec && it != end; it.increment(ec)) {
        const std::string name = it->path().filename().string();
        if (name.compare(0, stem.size(), stem) != 0) continue;
        const std::string tail = name.substr(stem.size());
        const bool is_work = tail.rfind(".work.", 0) == 0, is_journal = tail.rfind(".journal.", 0) == 0;
        if (!is_work && !is_journal) continue;
        const uint32_t pid = static_cast<uint32_t>(std::strtoul(tail.c_str() + (is_work ? 6 : 9), nullptr, 10));
        if (!pid || pid == nxrt::platform::process_id() || nxrt::platform::process_alive(pid)) continue;
        if (is_work && marker_pending) continue;   // a pending marker may name this work folder as the only copy
        if (is_work && same_file(kept_work, it->path())) continue;   // a kept commit's files
        std::error_code e2;
        stdfs::remove_all(it->path(), e2);
        if (e2) {
            NXLOG_W("fs", "could not discard uncommitted %s of process %lu (%s): %s", is_work ? "work folder" : "journal",
                    static_cast<unsigned long>(pid), name.c_str(), e2.message().c_str());
        } else {
            NXLOG_I("fs", "uncommitted %s of process %lu discarded (%s)", is_work ? "work folder" : "journal", static_cast<unsigned long>(pid), name.c_str());
        }
    }
    std::error_code final_ec;
    const bool marker_still_there = stdfs::exists(marker, final_ec);
    if (final_ec || marker_still_there) recovered = false;
    return recovered;
}

uint32_t Volume::create_file(const std::string& path, int64_t size) {
    if (read_only_) return rc::kReadOnlyFileSystem;
    if (size < 0) return rc::kOutOfRange;
    std::lock_guard<std::mutex> lk(p_->mu);
    if (path == "/") return rc::kPathAlreadyExists;
    if (p_->lookup(path).exists) return rc::kPathAlreadyExists;
    if (const uint32_t r = p_->ensure_parents(path)) return r;
    nxrt::platform::File* f = nxrt::platform::file_create_new(to_u8(p_->wpath(path)).c_str());
    if (!f) return rc::kGenericFailure;
    uint32_t r = 0;
    if (size && !nxrt::platform::file_truncate(f, size)) r = rc::kGenericFailure;
    nxrt::platform::file_close(f);
    p_->tomb.erase(path);   // harmless when absent; a re-created path is served from the work layer
    return r;
}

uint32_t Volume::delete_file(const std::string& path) {
    if (read_only_) return rc::kReadOnlyFileSystem;
    std::lock_guard<std::mutex> lk(p_->mu);
    const Impl::Found f = p_->lookup(path);
    if (!f.exists || f.is_dir) return rc::kPathNotFound;
    std::error_code ec;
    stdfs::remove(p_->wpath(path), ec);
    if (p_->committed_visible(path)) p_->tomb.insert(path);
    return 0;
}

uint32_t Volume::create_dir(const std::string& path) {
    if (read_only_) return rc::kReadOnlyFileSystem;
    std::lock_guard<std::mutex> lk(p_->mu);
    if (path == "/" || p_->lookup(path).exists) return rc::kPathAlreadyExists;
    if (const uint32_t r = p_->ensure_parents(path)) return r;
    std::error_code ec;
    stdfs::create_directory(p_->wpath(path), ec);
    return ec ? rc::kGenericFailure : 0;
}

uint32_t Volume::delete_dir(const std::string& path) {
    if (read_only_) return rc::kReadOnlyFileSystem;
    std::lock_guard<std::mutex> lk(p_->mu);
    const Impl::Found f = p_->lookup(path);
    if (path == "/" || !f.exists || !f.is_dir) return rc::kPathNotFound;
    std::vector<DirItem> items;
    p_->list(path, &items);
    if (!items.empty()) return rc::kDirectoryNotEmpty;
    std::error_code ec;
    stdfs::remove(p_->wpath(path), ec);
    if (p_->committed_visible(path)) p_->tomb.insert(path);
    return 0;
}

uint32_t Volume::delete_dir_recursive(const std::string& path) {
    if (read_only_) return rc::kReadOnlyFileSystem;
    std::lock_guard<std::mutex> lk(p_->mu);
    const Impl::Found f = p_->lookup(path);
    if (path == "/" || !f.exists || !f.is_dir) return rc::kPathNotFound;
    std::error_code ec;
    stdfs::remove_all(p_->wpath(path), ec);
    if (p_->committed_visible(path)) p_->tomb.insert(path);
    // work-layer tombstones below a re-created directory no longer apply
    for (auto it = p_->tomb.begin(); it != p_->tomb.end();)
        it = (it->size() > path.size() && it->compare(0, path.size(), path) == 0 && (*it)[path.size()] == '/') ? p_->tomb.erase(it) : std::next(it);
    return 0;
}

uint32_t Volume::clean_dir_recursive(const std::string& path) {
    if (read_only_) return rc::kReadOnlyFileSystem;
    std::vector<DirItem> items;
    {
        std::lock_guard<std::mutex> lk(p_->mu);
        if (const uint32_t r = p_->list(path, &items)) return r;
    }
    for (const DirItem& it : items) {
        const std::string child = (path == "/" ? "" : path) + "/" + it.name;
        const uint32_t r = it.is_dir ? delete_dir_recursive(child) : delete_file(child);
        if (r) return r;
    }
    return 0;
}

uint32_t Volume::rename_file(const std::string& from, const std::string& to) {
    if (read_only_) return rc::kReadOnlyFileSystem;
    std::lock_guard<std::mutex> lk(p_->mu);
    const Impl::Found a = p_->lookup(from);
    if (!a.exists || a.is_dir) return rc::kPathNotFound;
    if (from == to) return 0;
    if (p_->lookup(to).exists) return rc::kPathAlreadyExists;
    if (const uint32_t r = p_->ensure_parents(to)) return r;
    if (const uint32_t r = p_->materialize_file(from)) return r;
    std::error_code ec;
    stdfs::rename(p_->wpath(from), p_->wpath(to), ec);
    if (ec) return rc::kGenericFailure;
    if (p_->committed_visible(from)) p_->tomb.insert(from);
    return 0;
}

uint32_t Volume::rename_dir(const std::string& from, const std::string& to) {
    if (read_only_) return rc::kReadOnlyFileSystem;
    std::lock_guard<std::mutex> lk(p_->mu);
    const Impl::Found a = p_->lookup(from);
    if (from == "/" || !a.exists || !a.is_dir) return rc::kPathNotFound;
    if (from == to) return 0;
    if (to.size() > from.size() && to.compare(0, from.size(), from) == 0 && to[from.size()] == '/') return rc::kInvalidArgument;   // into itself
    if (p_->lookup(to).exists) return rc::kPathAlreadyExists;
    if (const uint32_t r = p_->ensure_parents(to)) return r;
    if (const uint32_t r = p_->materialize_tree(from)) return r;
    std::error_code ec;
    stdfs::rename(p_->wpath(from), p_->wpath(to), ec);
    if (ec) return rc::kGenericFailure;
    if (p_->committed_visible(from)) p_->tomb.insert(from);
    return 0;
}

uint32_t Volume::entry_type(const std::string& path, uint32_t* type) {
    if (p_->rom) {
        bool is_dir = false;
        if (!p_->rom->stat(path, &is_dir, nullptr)) return rc::kPathNotFound;
        *type = is_dir ? 0 : 1;
        return 0;
    }
    std::lock_guard<std::mutex> lk(p_->mu);
    const Impl::Found f = p_->lookup(path);
    if (!f.exists) return rc::kPathNotFound;
    *type = f.is_dir ? 0 : 1;
    return 0;
}

uint32_t Volume::open_file(const std::string& path, uint32_t mode, std::shared_ptr<VFile>* out) {
    if (p_->rom) {
        bool is_dir = false;
        uint64_t size = 0;
        if (!p_->rom->stat(path, &is_dir, &size) || is_dir) return rc::kPathNotFound;
        if (mode & (kModeWrite | kModeAppend)) return rc::kReadOnlyFileSystem;
        *out = std::make_shared<RomfsVFile>(p_->rom, path, mode, size);
        return 0;
    }
    std::lock_guard<std::mutex> lk(p_->mu);
    const Impl::Found f = p_->lookup(path);
    if (!f.exists || f.is_dir) return rc::kPathNotFound;
    const bool write = (mode & (kModeWrite | kModeAppend)) != 0;
    if (write && read_only_) return rc::kReadOnlyFileSystem;
    stdfs::path host = f.host;
    if (write) {
        if (const uint32_t r = p_->materialize_file(path)) return r;
        host = p_->wpath(path);
    }
    nxrt::platform::File* opened = write ? nxrt::platform::file_open_update(to_u8(host).c_str()) : nxrt::platform::file_open(to_u8(host).c_str(), false);
    if (!opened) return rc::kPathNotFound;
    *out = std::make_shared<HostFile>(opened, mode);
    return 0;
}

uint32_t Volume::list_dir(const std::string& path, std::vector<DirItem>* out) {
    if (p_->rom) {
        std::vector<RomfsImage::DirEntry> es;
        if (!p_->rom->list_dir(path, &es)) return rc::kPathNotFound;
        out->clear();
        out->reserve(es.size());
        for (const RomfsImage::DirEntry& e : es) out->push_back(DirItem{e.name, e.is_dir, static_cast<int64_t>(e.size)});
        return 0;
    }
    std::lock_guard<std::mutex> lk(p_->mu);
    return p_->list(path, out);
}

uint32_t Volume::file_times(const std::string& path, FileTimes* out) {
    if (p_->rom) {
        if (!p_->rom->stat(path, nullptr, nullptr)) return rc::kPathNotFound;
        out->created = out->modified = out->accessed = 0;
        out->valid = true;
        return 0;
    }
    std::lock_guard<std::mutex> lk(p_->mu);
    const Impl::Found f = p_->lookup(path);
    if (!f.exists) return rc::kPathNotFound;
    nxrt::platform::FileTimes t;
    if (!nxrt::platform::file_times(to_u8(f.host).c_str(), &t)) return rc::kGenericFailure;
    out->created = t.created > 0 ? t.created : t.modified;   // POSIX keeps no creation time: the write time stands in
    out->modified = t.modified;
    out->accessed = t.accessed;
    out->valid = true;
    return 0;
}

uint64_t Volume::used_bytes() {
    if (p_->rom) return 0;
    std::lock_guard<std::mutex> lk(p_->mu);
    return p_->used("/");
}

uint32_t Volume::commit() {
    if (!p_->journal) return 0;
    if (read_only_) return 0;
    const int fault = g_commit_fault.exchange(kFaultNone);   // one shot: the next commit is unaffected
    Impl& s = *p_;
    std::lock_guard<std::mutex> lk(s.mu);
    SaveFolderLock lock(to_u8(s.root));
    if (!lock.held()) {
        NXLOG_E("fs", "save commit %s: could not lock the save folder; nothing committed", to_u8(s.root).c_str());
        return rc::kGenericFailure;
    }
    std::error_code ec;
    // A marker left by a failed roll-forward is the only copy of a decided save. Never replace it with a newer journal:
    // finish it first, or refuse the new commit and keep it for the next mount.
    ec.clear();
    const bool marker_present = stdfs::exists(s.marker, ec);
    if (ec) {
        NXLOG_E("fs", "save commit %s: the pending marker could not be checked (%s): not committed", to_u8(s.root).c_str(), ec.message().c_str());
        return rc::kGenericFailure;
    }
    if (marker_present) {
        Marker pending_marker;
        if (!read_marker(s.marker, pending_marker)) {
            NXLOG_E("fs", "save commit %s: the pending marker is malformed; refusing to replace it", to_u8(s.root).c_str());
            return rc::kGenericFailure;
        }
        const int pending = apply_marker(s.marker);
        if (pending < 0) {
            NXLOG_E("fs", "save commit %s: a decided commit is still pending; refusing to replace it", to_u8(s.root).c_str());
            return rc::kGenericFailure;
        }
        // The pending marker's deletions are now applied. Drop their tombstones so this mount's next marker does not delete a
        // file the pending commit just moved in under the same path (delete X, recreate X) on its replay.
        for (const std::string& line : pending_marker.lines)
            if (line.size() > 2 && line[0] == 'D') s.tomb.erase("/" + line.substr(2));
        NXLOG_W("fs", "save commit %s: finished the pending decided commit (%d changes)", to_u8(s.root).c_str(), pending);
    }
    if (s.tomb.empty()) {
        ec.clear();
        const bool work_present = stdfs::exists(s.work, ec);
        if (ec) {
            NXLOG_E("fs", "save commit %s: the work folder could not be read (%s): not committed", to_u8(s.root).c_str(), ec.message().c_str());
            return rc::kGenericFailure;
        }
        if (!work_present) return 0;
    }

    // Phase 1: flush the changed files, write the change list, make it the decided marker with one rename.
    std::string body = "W " + to_u8(s.work) + "\nR " + to_u8(s.root) + "\n";
    for (const std::string& t : s.tomb) body += "D " + rel_of(t) + "\n";
    int changes = static_cast<int>(s.tomb.size());
    std::vector<std::string> files, dirs;
    std::vector<stdfs::path> work_dirs;
    work_dirs.push_back(s.work);
    work_dirs.push_back(s.work.parent_path());
    bool flushed = true;
    ec.clear();
    const bool have_work = stdfs::exists(s.work, ec);
    if (ec) {
        NXLOG_E("fs", "save commit %s: the work folder could not be read (%s): not committed", to_u8(s.root).c_str(), ec.message().c_str());
        return rc::kGenericFailure;
    }
    for (stdfs::recursive_directory_iterator it = have_work ? stdfs::recursive_directory_iterator(s.work, ec) : stdfs::recursive_directory_iterator(), end;
         !ec && it != end; it.increment(ec)) {
        std::error_code e2;
        const std::string rel = to_u8(stdfs::relative(it->path(), s.work, e2));
        if (e2 || rel.empty()) {
            ec = e2 ? e2 : std::make_error_code(std::errc::invalid_argument);
            break;
        }
        std::string g = rel;
        std::replace(g.begin(), g.end(), '\\', '/');
        const bool is_dir = it->is_directory(e2);
        if (e2) {
            ec = e2;
            break;
        }
        if (is_dir) {
            dirs.push_back(g);
            work_dirs.push_back(it->path());
        } else {
            files.push_back(g);
            if (!nxrt::platform::file_sync(to_u8(it->path()).c_str())) flushed = false;
            if (fault == kFaultFlush) flushed = false;   // simulated: the changed file did not reach the disk
        }
    }
    // A scan that stopped early (a path too long, a folder that can't be read) would leave files out of the commit, and the work
    // folder is removed after it: nothing is decided then, and the changes stay for the next commit.
    if (ec) {
        NXLOG_E("fs", "save commit %s: the changed files could not all be listed (%s): not committed", to_u8(s.root).c_str(), ec.message().c_str());
        return rc::kGenericFailure;
    }
    std::sort(dirs.begin(), dirs.end());
    std::sort(files.begin(), files.end());
    if (flushed) {
        std::sort(work_dirs.begin(), work_dirs.end(), [](const stdfs::path& a, const stdfs::path& b) {
            return to_u8(a).size() > to_u8(b).size();
        });
        for (const stdfs::path& d : work_dirs) {
            std::error_code sec;
            if (!stdfs::is_directory(d, sec)) continue;
            if (!sync_directory(d)) {
                NXLOG_E("fs", "save commit %s: syncing the work folder %s failed", to_u8(s.root).c_str(), to_u8(d).c_str());
                flushed = false;
                break;
            }
        }
    }
    // The changes are not on the disk yet, so nothing may be decided: the committed slot stays as it was and the work folder keeps
    // the new data for the next commit.
    if (!flushed) {
        NXLOG_E("fs", "save commit %s: flushing a changed file failed; nothing was committed", to_u8(s.root).c_str());
        return rc::kGenericFailure;
    }
    for (const std::string& d : dirs) body += "M " + d + "\n";
    for (const std::string& f : files) body += "F " + f + "\n";
    changes += static_cast<int>(dirs.size() + files.size());
    bool journal_written = false;
    {
        std::ofstream j(s.journal_file, std::ios::binary | std::ios::trunc);
        j << body;
        j.flush();
        if (fault == kFaultJournalWrite) j.setstate(std::ios::failbit);   // simulated: the body did not make it
        journal_written = static_cast<bool>(j);
    }
    if (!journal_written) {
        NXLOG_E("fs", "save commit %s: writing the journal failed", to_u8(s.root).c_str());
        stdfs::remove(s.journal_file, ec);   // nothing was decided: leave no journal behind to be mistaken for one
        return rc::kGenericFailure;
    }
    if (fault == kFaultJournalSync || !nxrt::platform::file_sync(to_u8(s.journal_file).c_str())) {
        NXLOG_E("fs", "save commit %s: the journal did not reach the disk, so it is not made the marker", to_u8(s.root).c_str());
        stdfs::remove(s.journal_file, ec);
        return rc::kGenericFailure;
    }
    if (fault == kFaultDecideRename || !nxrt::platform::file_rename(to_u8(s.journal_file).c_str(), to_u8(s.marker).c_str(), true)) {
        NXLOG_E("fs", "save commit %s: making the decided marker failed", to_u8(s.root).c_str());
        stdfs::remove(s.journal_file, ec);
        return rc::kGenericFailure;
    }
    if (g_crash_point == 1) return rc::kGenericFailure;   // decided, nothing applied

    // Phase 2: apply. A crash in here is repaired by the next recover().
    const int applied = apply_marker(s.marker, g_crash_point > 1 ? g_crash_point - 1 : 0, fault == kFaultApply ? g_commit_fault_step.load() : 0);
    if (g_crash_point > 1) return rc::kGenericFailure;
    if (applied < 0) {
        NXLOG_E("fs", "save commit %s: applying the decided marker failed", to_u8(s.root).c_str());
        return rc::kGenericFailure;
    }
    s.tomb.clear();
    stdfs::remove_all(s.work, ec);
    stdfs::create_directories(s.work, ec);
    // The names, not just the count: a save that rewrites Auto, Global and the route data is what a chapter or route
    // completion writes, and a report with those names can tell that apart from a commit of one file. Names only; no
    // save contents are logged.
    std::string names;
    for (const std::string& f : files) {
        if (names.size() + f.size() > 240) {
            names += ", ...";
            break;
        }
        if (!names.empty()) names += ", ";
        names += f;
    }
    NXLOG_I("fs", "save commit %s: %d changes applied%s%s", to_u8(s.root).c_str(), changes, names.empty() ? "" : ": ",
            names.c_str());
    return 0;
}

}  // namespace nxrt::services::fs
