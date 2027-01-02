// SPDX-License-Identifier: GPL-3.0-or-later
// Shared cheat-file locking, reading and atomic replacement. Both the engine
// and the launcher use the same sidecar `<file>.lock` protocol and the same
// temp-file replacement name (`<file>.tmp`).
#include "cheat_files.h"

#include <cerrno>
#include <chrono>
#include <fstream>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#else
#include <fcntl.h>
#include <sys/file.h>
#include <unistd.h>
#endif

namespace nxrt::cheat_files {
namespace {

/// Per-path in-process mutex. A global mutex would deadlock a transaction on
/// units.txt that reads unit-config.txt while it still holds the units lock.
std::mutex* local_lock_for(const fs::path& target) {
    static std::mutex registry_mutex;
    static std::unordered_map<std::string, std::unique_ptr<std::mutex>> locks;
    const std::string key = target.string();
    std::lock_guard<std::mutex> guard(registry_mutex);
    auto& slot = locks[key];
    if (!slot) slot = std::make_unique<std::mutex>();
    return slot.get();
}

class SidecarLock {
    std::unique_lock<std::mutex> local_;
#ifdef _WIN32
    HANDLE handle_ = INVALID_HANDLE_VALUE;
#else
    int fd_ = -1;
#endif

public:
    explicit SidecarLock(const fs::path& target)
        : local_(*local_lock_for(target), std::defer_lock) {
        local_.lock();
        fs::path lock = target;
        lock += ".lock";
        std::error_code ec;
        if (!lock.parent_path().empty()) fs::create_directories(lock.parent_path(), ec);
#ifdef _WIN32
        handle_ = CreateFileW(lock.c_str(), GENERIC_READ | GENERIC_WRITE,
                              FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_ALWAYS,
                              FILE_ATTRIBUTE_NORMAL, nullptr);
        if (handle_ == INVALID_HANDLE_VALUE) return;
        OVERLAPPED ov{};
        while (!LockFileEx(handle_, LOCKFILE_EXCLUSIVE_LOCK, 0, MAXDWORD, MAXDWORD, &ov)) {
            if (GetLastError() != ERROR_LOCK_VIOLATION) {
                CloseHandle(handle_);
                handle_ = INVALID_HANDLE_VALUE;
                return;
            }
            std::this_thread::sleep_for(std::chrono::milliseconds(1));
            ov = OVERLAPPED{};
        }
#else
        fd_ = ::open(lock.c_str(), O_CREAT | O_RDWR, 0666);
        if (fd_ < 0) return;
        while (::flock(fd_, LOCK_EX) != 0) {
            if (errno != EINTR) {
                ::close(fd_);
                fd_ = -1;
                return;
            }
        }
#endif
    }

    SidecarLock(const SidecarLock&) = delete;
    SidecarLock& operator=(const SidecarLock&) = delete;

    ~SidecarLock() { release(); }

    bool acquired() const {
#ifdef _WIN32
        return handle_ != INVALID_HANDLE_VALUE;
#else
        return fd_ >= 0;
#endif
    }

    void release() {
#ifdef _WIN32
        if (handle_ != INVALID_HANDLE_VALUE) {
            OVERLAPPED ov{};
            UnlockFileEx(handle_, 0, MAXDWORD, MAXDWORD, &ov);
            CloseHandle(handle_);
            handle_ = INVALID_HANDLE_VALUE;
        }
#else
        if (fd_ >= 0) {
            ::close(fd_);
            fd_ = -1;
        }
#endif
    }
};

ReadStatus read_unlocked(const fs::path& path, std::string* out) {
    out->clear();
    std::ifstream f(path, std::ios::binary);
    if (!f) {
        std::error_code ec;
        return fs::exists(path, ec) ? ReadStatus::Error : ReadStatus::Missing;
    }
    out->assign((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
    if (f.bad()) return ReadStatus::Error;
    return ReadStatus::Ok;
}

bool write_unlocked(const fs::path& path, const std::string& text) {
    std::error_code ec;
    if (!path.parent_path().empty()) fs::create_directories(path.parent_path(), ec);
    fs::path tmp = path;
    tmp.replace_extension("tmp");
    {
        std::ofstream o(tmp, std::ios::binary | std::ios::trunc);
        if (!o) return false;
        o.write(text.data(), static_cast<std::streamsize>(text.size()));
        o.flush();
        if (!o) {
            o.close();
            fs::remove(tmp, ec);
            return false;
        }
    }
#ifdef _WIN32
    // A reader may hold the target open briefly (antivirus or another
    // process). Windows refuses to replace an open file, so retry transient
    // sharing violations for a bounded time before giving up.
    for (int attempt = 0; attempt < 20; ++attempt) {
        if (MoveFileExW(tmp.c_str(), path.c_str(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)) return true;
        const DWORD err = GetLastError();
        if (err != ERROR_SHARING_VIOLATION && err != ERROR_ACCESS_DENIED) break;
        std::this_thread::sleep_for(std::chrono::milliseconds(5));
    }
    fs::remove(tmp, ec);
    return false;
#else
    fs::rename(tmp, path, ec);
    if (ec) {
        fs::remove(tmp, ec);
        return false;
    }
#endif
    return true;
}

}  // namespace

ReadStatus read(const fs::path& path, std::string* out) {
    out->clear();
    SidecarLock lock(path);
    if (!lock.acquired()) return ReadStatus::Error;
    return read_unlocked(path, out);
}

bool write(const fs::path& path, const std::string& text) {
    SidecarLock lock(path);
    if (!lock.acquired()) return false;
    return write_unlocked(path, text);
}

bool update(const fs::path& path,
            const std::function<UpdateAction(const std::string& current, std::string* next)>& transform,
            std::string* committed) {
    SidecarLock lock(path);
    if (!lock.acquired()) return false;
    std::string current;
    const ReadStatus status = read_unlocked(path, &current);
    if (status == ReadStatus::Error) return false;
    std::string next;
    const UpdateAction action = transform(current, &next);
    if (action == UpdateAction::Error) return false;
    if (action == UpdateAction::Skip) return true;
    if (!write_unlocked(path, next)) return false;
    if (committed) *committed = next;
    return true;
}

bool remove(const fs::path& path) {
    SidecarLock lock(path);
    if (!lock.acquired()) return false;
    std::error_code ec;
    return fs::remove(path, ec) && !ec;
}

}  // namespace nxrt::cheat_files
