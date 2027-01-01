// SPDX-License-Identifier: GPL-3.0-or-later
// Host-folder volumes (fs_volume.h): plain file operations, the journalled save semantics (copy on write, tombstones, two-phase commit,
// recovery after a crash between the phases) and path hygiene.
#define _SILENCE_CXX20_U8PATH_DEPRECATION_WARNING
#include "test_win32.h"

#include <cstring>
#include <filesystem>
#include <fstream>
#include <map>

#ifndef _WIN32
#include <signal.h>
#include <sys/wait.h>
#endif

#include "../src/services/fs_volume.h"
#include "nxrt/platform.h"
#include "test_framework.h"

NXTEST_GROUP(svc_fs_volume)

namespace stdfs = std::filesystem;
using namespace nxrt::services::fs;

namespace {

struct TempDir {
    stdfs::path p;
    explicit TempDir(const char* tag) {
        p = stdfs::temp_directory_path() / (std::string("nxrt_fsv_") + tag + "_" + std::to_string(GetCurrentProcessId()));
        std::error_code ec;
        stdfs::remove_all(p, ec);
        stdfs::create_directories(p, ec);
    }
    ~TempDir() {
        std::error_code ec;
        stdfs::remove_all(p, ec);
    }
    std::string root(const char* leaf) const { return (p / leaf).string(); }
};

std::string read_all(Volume& v, const std::string& path) {
    std::shared_ptr<VFile> f;
    if (v.open_file(path, kModeRead, &f)) return "<open failed>";
    int64_t sz = 0;
    f->get_size(&sz);
    std::string s(static_cast<size_t>(sz), '\0');
    uint64_t got = 0;
    f->read(0, s.data(), s.size(), &got);
    s.resize(static_cast<size_t>(got));
    return s;
}

bool put(Volume& v, const std::string& path, const std::string& data, bool create = true) {
    if (create && v.create_file(path, 0) != 0) return false;
    std::shared_ptr<VFile> f;
    if (v.open_file(path, kModeWrite | kModeAppend, &f)) return false;
    return f->write(0, data.data(), data.size()) == 0 && f->set_size(static_cast<int64_t>(data.size())) == 0;
}

bool names_are(Volume& v, const std::string& dir, std::initializer_list<const char*> want) {
    std::vector<DirItem> items;
    if (v.list_dir(dir, &items)) return false;
    if (items.size() != want.size()) return false;
    size_t i = 0;
    for (const char* w : want)
        if (items[i++].name != w) return false;
    return true;
}

}  // namespace

// Runs as `nxrt_tests --child save_folder_lock_probe <root> <marker>`: wait for the save folder's lock, then leave the
// marker. Started by save_folder_lock_waits_for_another_process below.
NXTEST_CHILD(save_folder_lock_probe) {
    // The framework drops "<exe> --child <name>": argv[0] is the save root, argv[1] the marker file.
    if (argc < 2) return 2;
    nxrt::services::fs::SaveFolderLock held(argv[0]);
    if (!held.held()) return 3;
    std::ofstream marker(argv[1], std::ios::binary | std::ios::trunc);
    marker << "locked";
    marker.close();
    return 0;
}

// Two processes opening one save folder must not commit or recover at the same time (#79). The lock is a named mutex:
// creating it only makes the name exist, so the holder has to wait on it. The 0.1.43 platform port created the mutex and
// dropped that wait; this starts a second copy of this executable and proves it blocks until the lock is released.
NXTEST(save_folder_lock_waits_for_another_process) {
    TempDir t("lock");
    const stdfs::path marker = t.p / "child-took-the-lock";
    const std::string root = t.root("save");

    char exe[MAX_PATH] = {};
    REQUIRE(GetModuleFileNameA(nullptr, exe, MAX_PATH) != 0);
#ifdef _WIN32
    std::string cmd = std::string("\"") + exe + "\" --child save_folder_lock_probe \"" + root + "\" \"" + marker.string() + "\"";
    STARTUPINFOA si{};
    si.cb = sizeof si;
    PROCESS_INFORMATION pi{};
    DWORD waited = WAIT_FAILED;
    DWORD code = 1;
    {
        nxrt::services::fs::SaveFolderLock held(root);
        REQUIRE(held.held());
        REQUIRE(CreateProcessA(nullptr, cmd.data(), nullptr, nullptr, FALSE, CREATE_NO_WINDOW, nullptr, nullptr, &si, &pi) != 0);
        Sleep(600);
        CHECK_MSG(!stdfs::exists(marker), "the second process must wait while this one holds the save folder");
    }   // the lock is released here; the waiting child must now get in
    waited = WaitForSingleObject(pi.hProcess, 10000);
    GetExitCodeProcess(pi.hProcess, &code);
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    CHECK_EQ(waited, WAIT_OBJECT_0);
    CHECK_EQ(code, 0u);
#else
    pid_t child = -1;
    {
        nxrt::services::fs::SaveFolderLock held(root);
        REQUIRE(held.held());
        child = fork();
        REQUIRE(child >= 0);
        if (child == 0) {
            execl(exe, exe, "--child", "save_folder_lock_probe", root.c_str(), marker.string().c_str(), (char*)nullptr);
            _exit(127);
        }
        Sleep(600);
        CHECK_MSG(!stdfs::exists(marker), "the second process must wait while this one holds the save folder");
    }
    int status = 0;
    bool exited = false;
    for (int waited_ms = 0; waited_ms < 10000; waited_ms += 100) {
        const pid_t done = waitpid(child, &status, WNOHANG);
        if (done == child) {
            exited = true;
            break;
        }
        Sleep(100);
    }
    if (!exited) {
        kill(child, SIGKILL);
        waitpid(child, &status, 0);
    }
    CHECK(exited);
    CHECK(exited && WIFEXITED(status) && WEXITSTATUS(status) == 0);
#endif
    CHECK(stdfs::exists(marker));
}

NXTEST(normalize_paths) {
    std::string out;
    uint32_t err = 0;
    CHECK(normalize_path("/a/b", 0x301, &out, &err));
    CHECK_EQ(out, std::string("/a/b"));
    CHECK(normalize_path("//a///b//", 0x301, &out, &err));
    CHECK_EQ(out, std::string("/a/b"));
    CHECK(normalize_path("/", 0x301, &out, &err));
    CHECK_EQ(out, std::string("/"));
    CHECK(!normalize_path("a/b", 0x301, &out, &err));            // not rooted
    CHECK(!normalize_path("/a/../b", 0x301, &out, &err));
    CHECK(!normalize_path("/a/./b", 0x301, &out, &err));
    CHECK(!normalize_path("/a\\b", 0x301, &out, &err));
    CHECK(!normalize_path("/a:b", 0x301, &out, &err));
    CHECK_EQ(err, nxrt::services::fs::rc::kInvalidArgument);
    std::string longp = "/" + std::string(0x310, 'x');
    CHECK(!normalize_path(longp.c_str(), 0x301, &out, &err));
    CHECK_EQ(err, nxrt::services::fs::rc::kTooLongPath);
    char unterminated[4] = {'/', 'a', 'b', 'c'};
    CHECK(!normalize_path(unterminated, 4, &out, &err));
}

NXTEST(direct_volume_basic_operations) {
    TempDir t("direct");
    Volume v(t.root("d"), false, false, 0);
    REQUIRE(v.ok());
    CHECK_EQ(v.create_dir("/sub"), 0u);
    CHECK_EQ(v.create_dir("/sub"), rc::kPathAlreadyExists);
    CHECK_EQ(v.create_dir("/x/y"), rc::kPathNotFound);          // parent missing
    CHECK(put(v, "/sub/a.txt", "hello"));
    CHECK_EQ(v.create_file("/sub/a.txt", 0), rc::kPathAlreadyExists);
    CHECK_EQ(read_all(v, "/sub/a.txt"), std::string("hello"));
    uint32_t type = 9;
    CHECK_EQ(v.entry_type("/sub", &type), 0u);
    CHECK_EQ(type, 0u);
    CHECK_EQ(v.entry_type("/sub/a.txt", &type), 0u);
    CHECK_EQ(type, 1u);
    CHECK_EQ(v.entry_type("/nope", &type), rc::kPathNotFound);
    CHECK_EQ(v.delete_dir("/sub"), rc::kDirectoryNotEmpty);
    CHECK_EQ(v.rename_file("/sub/a.txt", "/sub/b.txt"), 0u);
    CHECK(names_are(v, "/sub", {"b.txt"}));
    CHECK_EQ(v.rename_dir("/sub", "/moved"), 0u);
    CHECK_EQ(read_all(v, "/moved/b.txt"), std::string("hello"));
    CHECK_EQ(v.delete_file("/moved/b.txt"), 0u);
    CHECK_EQ(v.delete_dir("/moved"), 0u);
    CHECK(names_are(v, "/", {}));
    // size, sparse growth
    CHECK_EQ(v.create_file("/big", 4096), 0u);
    std::shared_ptr<VFile> f;
    REQUIRE(v.open_file("/big", kModeRead, &f) == 0);
    int64_t sz = 0;
    f->get_size(&sz);
    CHECK_EQ(sz, 4096);
    // commit on a direct volume is a no-op
    CHECK_EQ(v.commit(), 0u);
}

NXTEST(file_open_modes) {
    TempDir t("modes");
    Volume v(t.root("d"), false, false, 0);
    REQUIRE(put(v, "/f", "abcd"));
    std::shared_ptr<VFile> f;
    REQUIRE(v.open_file("/f", kModeRead, &f) == 0);
    CHECK_EQ(f->write(0, "x", 1), rc::kWriteNotPermitted);
    uint64_t got = 99;
    char buf[8] = {};
    CHECK_EQ(f->read(2, buf, 8, &got), 0u);                   // short read at the end
    CHECK_EQ(got, 2u);
    CHECK_EQ(f->read(10, buf, 8, &got), 0u);                  // past the end: nothing, not an error
    CHECK_EQ(got, 0u);
    REQUIRE(v.open_file("/f", kModeWrite, &f) == 0);
    CHECK_EQ(f->write(2, "xyz", 3), rc::kNoAppend);           // would extend the file without the append mode
    CHECK_EQ(f->write(1, "XY", 2), 0u);
    CHECK_EQ(read_all(v, "/f"), std::string("aXYd"));
    REQUIRE(v.open_file("/f", kModeWrite | kModeAppend, &f) == 0);
    CHECK_EQ(f->write(4, "!!", 2), 0u);
    CHECK_EQ(read_all(v, "/f"), std::string("aXYd!!"));
    CHECK_EQ(v.open_file("/missing", kModeRead, &f), rc::kPathNotFound);
}

NXTEST(read_only_volume_refuses_writes) {
    TempDir t("ro");
    {
        Volume w(t.root("d"), false, false, 0);
        REQUIRE(put(w, "/f", "data"));
    }
    Volume v(t.root("d"), false, true, 0);
    REQUIRE(v.ok());
    CHECK_EQ(read_all(v, "/f"), std::string("data"));
    CHECK_EQ(v.create_file("/g", 0), rc::kReadOnlyFileSystem);
    CHECK_EQ(v.delete_file("/f"), rc::kReadOnlyFileSystem);
    CHECK_EQ(v.create_dir("/d"), rc::kReadOnlyFileSystem);
    std::shared_ptr<VFile> f;
    CHECK_EQ(v.open_file("/f", kModeWrite, &f), rc::kReadOnlyFileSystem);
}

NXTEST(journal_uncommitted_changes_are_dropped) {
    TempDir t("drop");
    {
        Volume v(t.root("save"), true, false, 0);
        REQUIRE(v.ok());
        CHECK(put(v, "/kept", "one"));
        CHECK_EQ(v.commit(), 0u);
        CHECK(put(v, "/lost", "two"));
        CHECK_EQ(read_all(v, "/lost"), std::string("two"));    // visible inside the session
        CHECK(put(v, "/kept", "changed", false));
        CHECK_EQ(read_all(v, "/kept"), std::string("changed"));
    }
    Volume v(t.root("save"), true, false, 0);
    CHECK_EQ(read_all(v, "/kept"), std::string("one"));         // the committed content
    uint32_t type;
    CHECK_EQ(v.entry_type("/lost", &type), rc::kPathNotFound);
    // The committed folder was never written outside commit: the file there still holds the old bytes.
    std::ifstream in(t.p / "save" / "kept", std::ios::binary);
    std::string s((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
    CHECK_EQ(s, std::string("one"));
}

NXTEST(journal_commit_applies_changes_and_deletions) {
    TempDir t("commit");
    Volume v(t.root("save"), true, false, 0);
    REQUIRE(v.ok());
    CHECK_EQ(v.create_dir("/d"), 0u);
    CHECK(put(v, "/d/a", "A"));
    CHECK(put(v, "/d/b", "B"));
    CHECK(put(v, "/top", "T"));
    CHECK_EQ(v.commit(), 0u);
    CHECK(stdfs::exists(t.p / "save" / "d" / "a"));
    // modify, delete, create, rename, all in one commit
    CHECK(put(v, "/d/a", "A2", false));
    CHECK_EQ(v.delete_file("/d/b"), 0u);
    CHECK(put(v, "/d/c", "C"));
    CHECK_EQ(v.rename_file("/top", "/d/top2"), 0u);
    CHECK(names_are(v, "/d", {"a", "c", "top2"}));              // the union view before the commit
    CHECK(names_are(v, "/", {"d"}));
    CHECK(stdfs::exists(t.p / "save" / "d" / "b"));             // still committed on disk
    CHECK_EQ(v.commit(), 0u);
    CHECK(!stdfs::exists(t.p / "save" / "d" / "b"));
    CHECK(!stdfs::exists(t.p / "save" / "top"));
    CHECK(stdfs::exists(t.p / "save" / "d" / "top2"));
    CHECK_EQ(read_all(v, "/d/a"), std::string("A2"));
    CHECK(names_are(v, "/d", {"a", "c", "top2"}));
    CHECK(!stdfs::exists(t.p / "save.commit"));                 // marker removed
    // delete a directory tree that is committed, re-create it empty, commit: children are gone
    CHECK_EQ(v.delete_dir_recursive("/d"), 0u);
    CHECK_EQ(v.create_dir("/d"), 0u);
    CHECK(names_are(v, "/d", {}));
    CHECK(put(v, "/d/new", "N"));
    CHECK_EQ(v.commit(), 0u);
    CHECK(!stdfs::exists(t.p / "save" / "d" / "a"));
    CHECK_EQ(read_all(v, "/d/new"), std::string("N"));
    CHECK(names_are(v, "/d", {"new"}));
}

NXTEST(journal_delete_then_recreate_same_path) {
    TempDir t("recreate");
    Volume v(t.root("save"), true, false, 0);
    CHECK(put(v, "/f", "old"));
    CHECK_EQ(v.commit(), 0u);
    CHECK_EQ(v.delete_file("/f"), 0u);
    uint32_t type;
    CHECK_EQ(v.entry_type("/f", &type), rc::kPathNotFound);
    CHECK(put(v, "/f", "new"));
    CHECK_EQ(read_all(v, "/f"), std::string("new"));
    CHECK_EQ(v.commit(), 0u);
    CHECK_EQ(read_all(v, "/f"), std::string("new"));
    std::ifstream in(t.p / "save" / "f", std::ios::binary);
    std::string s((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
    CHECK_EQ(s, std::string("new"));
}

// A commit stopped after moving a recreated file into place must keep that new file when the marker is replayed: the D line
// runs again before the F line, and must not delete the file the first run already moved in.
NXTEST(journal_crash_after_recreate_moved_keeps_new_file) {
    TempDir t("crash_recreate");
    {
        Volume v(t.root("save"), true, false, 0);
        CHECK(put(v, "/f", "old"));
        CHECK_EQ(v.commit(), 0u);
        CHECK(put(v, "/tmp", "new"));
        CHECK_EQ(v.delete_file("/f"), 0u);
        CHECK_EQ(v.rename_file("/tmp", "/f"), 0u);     // a rename onto a deleted path keeps its tombstone: D f and F f
        Volume::set_crash_point_for_tests(3);       // stop after two steps: D f, F f
        CHECK(v.commit() != 0);
        Volume::set_crash_point_for_tests(0);
        CHECK(stdfs::exists(t.p / "save.commit"));  // stopped before the end
    }
    Volume v(t.root("save"), true, false, 0);
    CHECK_EQ(read_all(v, "/f"), std::string("new"));
    CHECK(!stdfs::exists(t.p / "save.commit"));
}

// The same for a folder deleted whole and made again with new files: the replay keeps what was moved and still removes the rest.
NXTEST(journal_crash_after_folder_recreate_keeps_new_files) {
    TempDir t("crash_redir");
    {
        Volume v(t.root("save"), true, false, 0);
        CHECK_EQ(v.create_dir("/d"), 0u);
        CHECK(put(v, "/d/a", "A1"));
        CHECK(put(v, "/d/b", "B1"));
        CHECK_EQ(v.commit(), 0u);
        CHECK_EQ(v.delete_dir_recursive("/d"), 0u);
        CHECK_EQ(v.create_dir("/d"), 0u);
        CHECK(put(v, "/d/a", "A2"));
        Volume::set_crash_point_for_tests(4);       // stop after three steps: D d, M d, F d/a
        CHECK(v.commit() != 0);
        Volume::set_crash_point_for_tests(0);
    }
    Volume v(t.root("save"), true, false, 0);
    CHECK_EQ(read_all(v, "/d/a"), std::string("A2"));
    uint32_t type;
    CHECK_EQ(v.entry_type("/d/b", &type), rc::kPathNotFound);
}

// A read-only mount of a save that is also mounted writable reads the committed state and leaves the writable mount's
// uncommitted writes alone (they shared the work folder's name, and the read-only mount removed it).
NXTEST(journal_read_only_mount_keeps_pending_writes) {
    TempDir t("romount");
    Volume w(t.root("save"), true, false, 0);
    CHECK(put(w, "/f", "base"));
    CHECK_EQ(w.commit(), 0u);
    CHECK(put(w, "/f", "pending", false));
    {
        Volume r(t.root("save"), true, true, 0);
        CHECK(r.ok());
        CHECK_EQ(read_all(r, "/f"), std::string("base"));
    }
    CHECK_EQ(read_all(w, "/f"), std::string("pending"));
    CHECK_EQ(w.commit(), 0u);
    std::ifstream in(t.p / "save" / "f", std::ios::binary);
    std::string s((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
    CHECK_EQ(s, std::string("pending"));
}

// A decided commit that cannot be applied must keep the work folder its marker names, or the cleanup of dead process
// leftovers would remove the only copy of the changed save.
NXTEST(journal_failed_apply_keeps_marker_work_folder) {
    TempDir t("keepwork");
    stdfs::create_directories(t.p / "save");
    stdfs::create_directories(t.p / "save.work.4000000000");
    std::ofstream(t.p / "save.work.4000000000" / "newfile", std::ios::binary) << "pending";
    {
        std::ofstream marker(t.p / "save.commit", std::ios::binary);
        // Generic separators: the marker's work folder must still be recognized as the same folder on Windows.
        marker << "W " << (t.p / "save.work.4000000000").generic_string() << "\n";
        marker << "R " << (t.p / "save").string() << "\n";
        marker << "F newfile\n";
    }
    // Block the rename with a non-empty directory at the destination.
    stdfs::create_directories(t.p / "save" / "newfile" / "blocker");
    CHECK(!Volume::recover(t.root("save")));
    CHECK(stdfs::exists(t.p / "save.commit"));
    CHECK(stdfs::exists(t.p / "save.work.4000000000" / "newfile"));
    stdfs::remove_all(t.p / "save" / "newfile");
    CHECK(Volume::recover(t.root("save")));
    CHECK(!stdfs::exists(t.p / "save.commit"));
    CHECK(!stdfs::exists(t.p / "save.work.4000000000"));
    std::ifstream in(t.p / "save" / "newfile", std::ios::binary);
    std::string s((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
    CHECK_EQ(s, std::string("pending"));
}

// Retrying commit() on the same mount after a failed apply must not replay the old tombstones over the files that apply
// already moved in. The marker's deletions are finished; the retry carries only the remaining staged work.
NXTEST(journal_retry_after_failed_apply_keeps_recreated_file_and_folder) {
    TempDir t("retry_recreate");
    Volume v(t.root("save"), true, false, 0);
    REQUIRE(v.ok());
    CHECK(put(v, "/f", "old"));
    CHECK_EQ(v.create_dir("/d"), 0u);
    CHECK(put(v, "/d/a", "A1"));
    CHECK_EQ(v.commit(), 0u);

    CHECK(put(v, "/tmp", "new"));
    CHECK_EQ(v.delete_file("/f"), 0u);
    CHECK_EQ(v.rename_file("/tmp", "/f"), 0u);
    CHECK_EQ(v.delete_dir_recursive("/d"), 0u);
    CHECK_EQ(v.create_dir("/d"), 0u);
    CHECK(put(v, "/d/a", "A2"));
    Volume::set_crash_point_for_tests(6);   // apply all five steps (D d, D f, M d, F d/a, F f), then stop before removing the marker
    CHECK(v.commit() != 0);
    Volume::set_crash_point_for_tests(0);
    CHECK(stdfs::exists(t.p / "save.commit"));
    {
        std::ifstream in(t.p / "save" / "f", std::ios::binary);
        std::string s((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
        CHECK_EQ(s, std::string("new"));
    }

    CHECK_EQ(v.commit(), 0u);
    CHECK(!stdfs::exists(t.p / "save.commit"));
    CHECK_EQ(read_all(v, "/f"), std::string("new"));
    CHECK_EQ(read_all(v, "/d/a"), std::string("A2"));
    {
        std::ifstream in(t.p / "save" / "f", std::ios::binary);
        std::string s((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
        CHECK_EQ(s, std::string("new"));
    }
    std::ifstream dir_file(t.p / "save" / "d" / "a", std::ios::binary);
    std::string a((std::istreambuf_iterator<char>(dir_file)), std::istreambuf_iterator<char>());
    CHECK_EQ(a, std::string("A2"));
}

// A malformed or truncated marker is not an empty commit: recovery keeps it and every work folder for inspection rather
// than removing the marker and exposing a partly applied slot.
NXTEST(journal_malformed_marker_fails_closed) {
    TempDir t("badmarker");
    stdfs::create_directories(t.p / "save");
    stdfs::create_directories(t.p / "save.work.4000000000");
    std::ofstream(t.p / "save.work.4000000000" / "newfile", std::ios::binary) << "pending";
    {
        std::ofstream marker(t.p / "save.commit", std::ios::binary);
        marker << "W " << (t.p / "save.work.4000000000").generic_string() << "\n";
        marker << "R " << (t.p / "save").string() << "\n";
        marker << "X not-a-step\n";
    }
    CHECK_MSG(!Volume::recover(t.root("save")), "a malformed marker must fail recovery");
    CHECK(stdfs::exists(t.p / "save.commit"));
    CHECK(stdfs::exists(t.p / "save.work.4000000000" / "newfile"));

    {
        std::ofstream marker(t.p / "save.commit", std::ios::binary | std::ios::trunc);
        marker << "W " << (t.p / "save.work.4000000000").generic_string() << "\n";
    }
    Volume v(t.root("save"), true, false, 0);
    CHECK_MSG(!v.ok(), "a mount with a malformed marker must refuse to open");
    CHECK(stdfs::exists(t.p / "save.commit"));
    CHECK(stdfs::exists(t.p / "save.work.4000000000" / "newfile"));
}

// A marker that names a file present in neither the work folder nor the committed folder cannot be replayed; it must stay
// decided instead of removing the marker and leaving the save missing a file.
NXTEST(journal_marker_with_missing_file_fails_closed) {
    TempDir t("missingf");
    stdfs::create_directories(t.p / "save");
    stdfs::create_directories(t.p / "save.work.4000000000");
    {
        std::ofstream marker(t.p / "save.commit", std::ios::binary);
        marker << "W " << (t.p / "save.work.4000000000").generic_string() << "\n";
        marker << "R " << (t.p / "save").string() << "\n";
        marker << "F missing\n";
    }
    CHECK(!Volume::recover(t.root("save")));
    CHECK(stdfs::exists(t.p / "save.commit"));
    CHECK(stdfs::exists(t.p / "save.work.4000000000"));
    CHECK(!stdfs::exists(t.p / "save" / "missing"));
    Volume v(t.root("save"), true, false, 0);
    CHECK_MSG(!v.ok(), "a marker naming a missing file must refuse to open");
    CHECK(stdfs::exists(t.p / "save.commit"));
    CHECK(stdfs::exists(t.p / "save.work.4000000000"));
}

NXTEST(save_folder_lock_name_matches_path_spellings) {
    TempDir t("lockname");
    stdfs::create_directories(t.p / "save");
    const std::string a = t.root("save");
    CHECK_EQ(save_folder_lock_name(a), save_folder_lock_name(a + "/"));
    CHECK_EQ(save_folder_lock_name(a), save_folder_lock_name(a + "/./"));
}

// A decided commit whose folder step fails must stay decided. The old applier ignored the error, counted the step and
// removed the marker, so recovery reported success while the folder the save expected was never created.
NXTEST(journal_commit_that_cannot_make_a_folder_stays_decided) {
    TempDir t("blockeddir");
    stdfs::create_directories(t.p / "save");
    std::ofstream(t.p / "save" / "blocked") << "a file where the folder must go";
    {
        std::ofstream marker(t.p / "save.commit", std::ios::binary);
        marker << "W " << (t.p / "save.work.4000000000").string() << "\n";
        marker << "R " << (t.p / "save").string() << "\n";
        marker << "M blocked\n";
    }

    CHECK(!Volume::recover(t.root("save")));
    CHECK_MSG(stdfs::exists(t.p / "save.commit"), "a marker whose folder step failed must stay decided");
    CHECK(stdfs::is_regular_file(t.p / "save" / "blocked"));

    stdfs::remove(t.p / "save" / "blocked");
    CHECK(Volume::recover(t.root("save")));
    CHECK(!stdfs::exists(t.p / "save.commit"));
    CHECK(stdfs::is_directory(t.p / "save" / "blocked"));
}

// The delete step has the same contract. An open handle without FILE_SHARE_DELETE makes DeleteFileW fail; the marker
// must survive that attempt and roll forward once the handle is closed.
NXTEST(journal_commit_that_cannot_delete_stays_decided) {
    TempDir t("blockeddel");
    stdfs::create_directories(t.p / "save");
#ifdef _WIN32
    const stdfs::path file = t.p / "save" / "held";
    std::ofstream(file) << "held open";
    {
        std::ofstream marker(t.p / "save.commit", std::ios::binary);
        marker << "W " << (t.p / "save.work.4000000000").string() << "\n";
        marker << "R " << (t.p / "save").string() << "\n";
        marker << "D held\n";
    }

    HANDLE held = CreateFileW(file.c_str(), GENERIC_READ, 0, nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
    REQUIRE(held != INVALID_HANDLE_VALUE);
    CHECK(!Volume::recover(t.root("save")));
    CHECK_MSG(stdfs::exists(t.p / "save.commit"), "a marker whose delete step failed must stay decided");
    CHECK(stdfs::is_regular_file(file));

    CloseHandle(held);
    CHECK(Volume::recover(t.root("save")));
    CHECK(!stdfs::exists(t.p / "save.commit"));
    CHECK(!stdfs::exists(file));
#else
    // A path below a regular file cannot be removed on POSIX either; the marker must survive the failed step.
    const stdfs::path blocker = t.p / "save" / "blocker";
    std::ofstream(blocker) << "not a directory";
    {
        std::ofstream marker(t.p / "save.commit", std::ios::binary);
        marker << "W " << (t.p / "save.work.4000000000").generic_string() << "\n";
        marker << "R " << (t.p / "save").string() << "\n";
        marker << "D blocker/held\n";
    }
    CHECK(!Volume::recover(t.root("save")));
    CHECK_MSG(stdfs::exists(t.p / "save.commit"), "a marker whose delete step failed must stay decided");
    CHECK(stdfs::is_regular_file(blocker));

    stdfs::remove(blocker);
    CHECK(Volume::recover(t.root("save")));
    CHECK(!stdfs::exists(t.p / "save.commit"));
#endif
}

// A new save must not replace a decided marker that the mount could not apply. The pending commit is the only copy of
// those changes; a fresh journal renamed over it would lose them silently.
NXTEST(journal_commit_refuses_to_replace_a_pending_decided_marker) {
    TempDir t("pendingmarker");
    stdfs::create_directories(t.p / "save");
    std::ofstream(t.p / "save" / "blocked") << "a file where the folder must go";
    {
        std::ofstream marker(t.p / "save.commit", std::ios::binary);
        marker << "W " << (t.p / "save.work.4000000000").string() << "\n";
        marker << "R " << (t.p / "save").string() << "\n";
        marker << "M blocked\n";
    }

    Volume v(t.root("save"), true, false, 0);
    CHECK_MSG(!v.ok(), "a mount with a pending decided marker must refuse to open");
    CHECK(stdfs::exists(t.p / "save.commit"));
    CHECK(put(v, "/new", "N"));
    CHECK(v.commit() != 0);
    CHECK_MSG(stdfs::exists(t.p / "save.commit"), "the pending decided commit must survive a refused new commit");

    stdfs::remove(t.p / "save" / "blocked");
    CHECK_EQ(v.commit(), 0u);
    CHECK(!stdfs::exists(t.p / "save.commit"));
    CHECK(stdfs::is_directory(t.p / "save" / "blocked"));
    CHECK_EQ(read_all(v, "/new"), std::string("N"));
}

NXTEST(journal_rename_directory_with_committed_children) {
    TempDir t("rendir");
    Volume v(t.root("save"), true, false, 0);
    CHECK_EQ(v.create_dir("/a"), 0u);
    CHECK_EQ(v.create_dir("/a/sub"), 0u);
    CHECK(put(v, "/a/x", "X"));
    CHECK(put(v, "/a/sub/y", "Y"));
    CHECK_EQ(v.commit(), 0u);
    CHECK_EQ(v.rename_dir("/a", "/b"), 0u);
    CHECK(names_are(v, "/", {"b"}));
    CHECK_EQ(read_all(v, "/b/sub/y"), std::string("Y"));
    CHECK_EQ(v.commit(), 0u);
    CHECK(!stdfs::exists(t.p / "save" / "a"));
    CHECK_EQ(read_all(v, "/b/x"), std::string("X"));
    CHECK_EQ(read_all(v, "/b/sub/y"), std::string("Y"));
}

NXTEST(journal_crash_after_decision_rolls_forward) {
    TempDir t("crash1");
    {
        Volume v(t.root("save"), true, false, 0);
        CHECK(put(v, "/f", "before"));
        CHECK_EQ(v.commit(), 0u);
        CHECK(put(v, "/f", "after", false));
        CHECK(put(v, "/g", "G"));
        Volume::set_crash_point_for_tests(1);       // decided (marker renamed), nothing applied
        CHECK(v.commit() != 0);
        Volume::set_crash_point_for_tests(0);
        CHECK(stdfs::exists(t.p / "save.commit"));
        // the committed folder is still the old state
        std::ifstream in(t.p / "save" / "f", std::ios::binary);
        std::string s((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
        CHECK_EQ(s, std::string("before"));
    }   // the "crashed" process goes away: work folder kept because the marker exists
    Volume v(t.root("save"), true, false, 0);       // next mount recovers
    CHECK_EQ(read_all(v, "/f"), std::string("after"));
    CHECK_EQ(read_all(v, "/g"), std::string("G"));
    CHECK(!stdfs::exists(t.p / "save.commit"));
}

NXTEST(journal_crash_inside_apply_rolls_forward) {
    TempDir t("crash2");
    {
        Volume v(t.root("save"), true, false, 0);
        CHECK(put(v, "/a", "1"));
        CHECK(put(v, "/b", "2"));
        CHECK(put(v, "/c", "3"));
        Volume::set_crash_point_for_tests(2);       // stop after the first applied step
        CHECK(v.commit() != 0);
        Volume::set_crash_point_for_tests(0);
    }
    Volume v(t.root("save"), true, false, 0);
    CHECK_EQ(read_all(v, "/a"), std::string("1"));
    CHECK_EQ(read_all(v, "/b"), std::string("2"));
    CHECK_EQ(read_all(v, "/c"), std::string("3"));
}

NXTEST(journal_crash_before_decision_changes_nothing) {
    TempDir t("crash0");
    {
        Volume v(t.root("save"), true, false, 0);
        CHECK(put(v, "/f", "base"));
        CHECK_EQ(v.commit(), 0u);
        CHECK(put(v, "/f", "wip", false));
        // process killed with only a half written journal and no marker
        std::ofstream(t.p / ("save.journal." + std::to_string(GetCurrentProcessId()))) << "W x\nR y\nD f\n";
    }
    stdfs::remove(t.p / ("save.journal." + std::to_string(GetCurrentProcessId())));
    Volume v(t.root("save"), true, false, 0);
    CHECK_EQ(read_all(v, "/f"), std::string("base"));
}

NXTEST(journal_dead_process_leftovers_are_discarded) {
    TempDir t("dead");
    stdfs::create_directories(t.p / "save");
    stdfs::create_directories(t.p / "save.work.4000000000");   // a pid that does not run
    std::ofstream(t.p / "save.journal.4000000000") << "junk";
    Volume v(t.root("save"), true, false, 0);
    CHECK(!stdfs::exists(t.p / "save.work.4000000000"));
    CHECK(!stdfs::exists(t.p / "save.journal.4000000000"));
}

NXTEST(journal_space_accounting) {
    TempDir t("space");
    Volume v(t.root("save"), true, false, 1000);
    CHECK_EQ(v.capacity(), 1000u);
    CHECK(put(v, "/f", std::string(300, 'x')));
    CHECK_EQ(v.used_bytes(), 300u);
    CHECK_EQ(v.commit(), 0u);
    CHECK_EQ(v.used_bytes(), 300u);
    CHECK_EQ(v.delete_file("/f"), 0u);
    CHECK_EQ(v.used_bytes(), 0u);
}

// ---- write failures per journal phase ---------------------------------------------------------------------------------------
// Each phase of commit() can fail at its write. The contract is the same for all of them: the committed slot is either exactly the
// old save or exactly the new one, never a mixture, and the volume stays usable once the failure is gone.

namespace {

using Snap = std::map<std::string, std::string>;   // committed file (relative, '/') -> exact contents

Snap snapshot(const stdfs::path& root) {
    Snap s;
    std::error_code ec;
    for (stdfs::recursive_directory_iterator it(root, ec), end; !ec && it != end; it.increment(ec)) {
        if (it->is_directory(ec)) continue;
        std::ifstream in(it->path(), std::ios::binary);
        s[stdfs::relative(it->path(), root, ec).generic_string()] = std::string((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
    }
    return s;
}

Snap want_new_state() { return Snap{{"added", "added"}, {"save0", "new0"}, {"save1", "old1"}}; }

stdfs::path current_journal_path(const TempDir& t) { return t.p / ("save.journal." + std::to_string(GetCurrentProcessId())); }

// The old save ("old0", "old1", "doomed") committed; three pending changes (rewrite save0, delete doomed, add "added").
void write_new_state(Volume& v) {
    CHECK(put(v, "/save0", "new0", false));
    CHECK_EQ(v.delete_file("/doomed"), 0u);
    CHECK(put(v, "/added", "added"));
}

void write_old_state(Volume& v) {
    CHECK(put(v, "/save0", "old0"));
    CHECK(put(v, "/save1", "old1"));
    CHECK(put(v, "/doomed", "gone"));
    CHECK_EQ(v.commit(), 0u);
}

}  // namespace

NXTEST(journal_phase_write_failure_keeps_the_old_slot) {
    const int phases[] = {Volume::kFaultFlush, Volume::kFaultJournalWrite, Volume::kFaultJournalSync, Volume::kFaultDecideRename};
    for (int phase : phases) {
        TempDir t("phasefault");
        Volume v(t.root("save"), true, false, 0);
        REQUIRE(v.ok());
        write_old_state(v);
        const Snap before = snapshot(t.p / "save");
        REQUIRE(before.size() == 3);

        write_new_state(v);
        Volume::set_commit_fault_for_tests(phase);
        CHECK_MSG(v.commit() != 0, "a write failure in a journal phase must fail the commit");
        CHECK_MSG(snapshot(t.p / "save") == before, "the committed slot changed although the commit failed");
        CHECK_MSG(!stdfs::exists(t.p / "save.commit"), "nothing was decided, so no marker may be left");
        CHECK_MSG(!stdfs::exists(current_journal_path(t)), "a journal that was never decided must not be left behind");

        // The slot is still usable, and the retried commit lands the complete new state in one go.
        CHECK_EQ(v.commit(), 0u);
        CHECK_MSG(snapshot(t.p / "save") == want_new_state(), "the retried commit did not write the complete new slot");
        CHECK_EQ(read_all(v, "/save0"), std::string("new0"));
        CHECK_EQ(read_all(v, "/added"), std::string("added"));
        CHECK(!stdfs::exists(t.p / "save.commit"));
        std::error_code ec;
        stdfs::remove_all(t.p / ("save.work." + std::to_string(GetCurrentProcessId())), ec);
    }
}

NXTEST(journal_apply_write_failure_rolls_forward_whole) {
    TempDir t("applyfault");
    {
        Volume v(t.root("save"), true, false, 0);
        REQUIRE(v.ok());
        write_old_state(v);
        const Snap before = snapshot(t.p / "save");
        write_new_state(v);
        Volume::set_commit_fault_for_tests(Volume::kFaultApply);
        CHECK_MSG(v.commit() != 0, "a write failure in the apply phase must fail the commit");
        CHECK_MSG(stdfs::exists(t.p / "save.commit"), "the decided marker is the only copy of the new save: it must stay");
        CHECK_MSG(snapshot(t.p / "save") == before, "the failed apply step must leave the old slot untouched");
    }
    // The next mount finishes the decided commit before the save is read.
    Volume v(t.root("save"), true, false, 0);
    CHECK(!stdfs::exists(t.p / "save.commit"));
    CHECK_MSG(snapshot(t.p / "save") == want_new_state(), "the rolled-forward slot is not exactly the new save");
    CHECK_EQ(read_all(v, "/save0"), std::string("new0"));
    CHECK_EQ(read_all(v, "/save1"), std::string("old1"));
    CHECK_EQ(read_all(v, "/added"), std::string("added"));
    uint32_t type = 0;
    CHECK_EQ(v.entry_type("/doomed", &type), rc::kPathNotFound);
    CHECK(!stdfs::exists(t.p / ("save.journal." + std::to_string(GetCurrentProcessId()))));

    // And the slot keeps committing after the repair.
    CHECK(put(v, "/save1", "later", false));
    CHECK_EQ(v.commit(), 0u);
    CHECK_EQ(read_all(v, "/save1"), std::string("later"));
}

// A failure in the middle of the apply, not at its first step: the deletions ahead of it have already landed, so the committed folder
// holds a mix of the old and the new save while the marker is there. Recovery must finish the marker and leave exactly the new save.
NXTEST(journal_later_apply_step_failure_rolls_forward_whole) {
    TempDir t("applyfault2");
    {
        Volume v(t.root("save"), true, false, 0);
        REQUIRE(v.ok());
        CHECK(put(v, "/save0", "old0"));
        CHECK(put(v, "/save1", "old1"));
        CHECK(put(v, "/doomed", "gone"));
        CHECK(put(v, "/stale", "stale"));
        CHECK_EQ(v.commit(), 0u);
        const Snap before = snapshot(t.p / "save");
        REQUIRE(before.size() == 4);

        CHECK(put(v, "/save0", "new0", false));
        CHECK_EQ(v.delete_file("/doomed"), 0u);
        CHECK_EQ(v.delete_file("/stale"), 0u);
        CHECK(put(v, "/added", "added"));

        // Tombstones are the marker's first steps and are listed sorted (/doomed, /stale), so failing step 3 leaves two steps applied.
        Volume::set_commit_fault_for_tests(Volume::kFaultApply, 3);
        CHECK_MSG(v.commit() != 0, "a write failure in a later apply step must fail the commit");
        CHECK_MSG(stdfs::exists(t.p / "save.commit"), "the decided marker is the only copy of the new save: it must stay");

        // A real partial apply: the deletions landed, the rewrite and the new file did not.
        const Snap mixed = snapshot(t.p / "save");
        CHECK_MSG(mixed != before, "the test did not reach a partly applied slot");
        CHECK(mixed.count("doomed") == 0);
        CHECK(mixed.count("stale") == 0);
        CHECK(mixed.count("added") == 0);
        CHECK(mixed.count("save0") == 1);
        if (mixed.count("save0")) CHECK_EQ(mixed.at("save0"), std::string("old0"));
        CHECK(mixed.count("save1") == 1);
        if (mixed.count("save1")) CHECK_EQ(mixed.at("save1"), std::string("old1"));
    }
    // The next mount finishes the decided commit; the slot it exposes is the complete new save, never the mix above.
    Volume v(t.root("save"), true, false, 0);
    CHECK(!stdfs::exists(t.p / "save.commit"));
    CHECK_MSG(snapshot(t.p / "save") == want_new_state(), "the rolled-forward slot is not exactly the complete new save");
    CHECK_EQ(read_all(v, "/save0"), std::string("new0"));
    CHECK_EQ(read_all(v, "/save1"), std::string("old1"));
    CHECK_EQ(read_all(v, "/added"), std::string("added"));
    for (const char* gone : {"/doomed", "/stale"}) {
        uint32_t type = 0;
        CHECK_EQ(v.entry_type(gone, &type), rc::kPathNotFound);
    }
    CHECK(!stdfs::exists(current_journal_path(t)));
    CHECK(put(v, "/save0", "later", false));
    CHECK_EQ(v.commit(), 0u);
    CHECK_EQ(read_all(v, "/save0"), std::string("later"));
}
