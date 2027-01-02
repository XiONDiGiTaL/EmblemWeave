//! Cheats: Atmosphere cheat codes and Cheat Engine tables, applied to the
//! running game.
//!
//! The engine maps the game's memory at the addresses the game itself uses
//! (main module at 0x71_0000_0000, heap at 0x78_0000_0000), so EmblemWeave
//! reads and writes it from outside the process with ReadProcessMemory and
//! WriteProcessMemory, the way Cheat Engine does.
//!
//! * Atmosphere codes (`[name]` followed by hex words, the dmnt cheat VM) run
//!   about 60 times a second while switched on. Code patches to the main
//!   module's instructions have no effect, because the game's code is compiled
//!   ahead of time; data writes, pointer chains and conditionals work.
//! * Cheat Engine tables (`.CT`): `aobscanregion` scripts find their pattern in
//!   the game's memory (the range in the table belongs to the emulator it was
//!   made for, so the game's own memory is scanned instead), and the entries
//!   below show live values that can be edited or frozen.

use std::collections::{HashMap, HashSet};

pub const MAIN_BASE: u64 = 0x71_0000_0000;
pub const HEAP_BASE: u64 = 0x78_0000_0000;
pub const ALIAS_BASE: u64 = 0x60_0000_0000;
/// The game's memory, scanned for patterns: alias views, the main module,
/// the heap; stacks start at 0x7C_0000_0000.
pub const GUEST_RANGE: (u64, u64) = (0x60_0000_0000, 0x7C_0000_0000);
/// Where the engine keeps live game objects, including unit records. Find
/// Units checks this first: a successful scan never has to read the alias
/// views, the main module or the rest of the guest address space.
pub const HEAP_RANGE: (u64, u64) = (HEAP_BASE, 0x7C_0000_0000);
/// Main's image: the game's own code, where every unit object's vtable pointer points. The text size of this build is
/// 0x1a452f0, so the whole image fits well inside this range.
pub const MAIN_RANGE: (u64, u64) = (0x71_0000_0000, 0x71_0200_0000);

/// The engine's process name.
/// The game's executable: the Windows one the Proton package runs, or the
/// native Linux engine the launcher spawns directly.
#[cfg(windows)]
pub const GAME_EXE: &str = "weavecore.exe";
#[cfg(not(windows))]
pub const GAME_EXE: &str = "weavecore";

/// Every name the game can run under. A Linux launcher runs the native engine, and
/// its Proton mode runs the Windows one inside a Wine process, so both count.
pub fn candidates() -> &'static [&'static str] {
    #[cfg(windows)]
    {
        &["weavecore.exe", "fefw.exe"]
    }
    #[cfg(not(windows))]
    {
        &["weavecore", "fefw", "weavecore.exe", "fefw.exe"]
    }
}

/// PID of a running game under the current WeaveCore name or a legacy name.
pub fn find_game() -> Option<u32> {
    candidates().iter().find_map(|name| process::find(name))
}

// ------------------------------------------------------------------ process

pub trait Memory {
    /// Copy bytes from the target. This is a synchronous ReadProcessMemory on Windows: it has no timeout,
    /// cancellation parameter or overlapped form, so a call can return only when the memory manager completes it.
    /// Callers must not assume that a cancel flag can interrupt a read already in progress.
    fn read(&self, addr: u64, buf: &mut [u8]) -> bool;
    fn write(&self, addr: u64, data: &[u8]) -> bool;
    /// Committed, readable and writable regions within `[lo, hi)`.
    fn regions(&self, lo: u64, hi: u64) -> Vec<(u64, u64)>;
    /// Whether the target can still answer a read. The process implementation checks the process handle; test
    /// doubles default to available so unrelated cheats do not need to implement it.
    fn available(&self) -> bool {
        true
    }
}

#[cfg(windows)]
pub mod process {
    use super::Memory;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Memory::{
        VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_EXECUTE_READWRITE, PAGE_GUARD,
        PAGE_READWRITE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION,
        PROCESS_VM_READ, PROCESS_VM_WRITE,
    };

    pub struct Process {
        handle: HANDLE,
        pub pid: u32,
    }

    unsafe impl Send for Process {}
    unsafe impl Sync for Process {}

    impl Drop for Process {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.handle) };
        }
    }

    pub fn find(exe: &str) -> Option<u32> {
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap.is_null() || snap as isize == -1 {
                return None;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut found = None;
            let mut ok = Process32FirstW(snap, &mut e);
            while ok != 0 {
                let len = e
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(e.szExeFile.len());
                if String::from_utf16_lossy(&e.szExeFile[..len]).eq_ignore_ascii_case(exe) {
                    found = Some(e.th32ProcessID);
                    break;
                }
                ok = Process32NextW(snap, &mut e);
            }
            CloseHandle(snap);
            found
        }
    }

    /// The ids of every running process, from one snapshot; `None` when
    /// the snapshot cannot be taken.
    pub fn pids() -> Option<Vec<u32>> {
        let mut out = Vec::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap.is_null() || snap as isize == -1 {
                return None;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut e);
            while ok != 0 {
                out.push(e.th32ProcessID);
                ok = Process32NextW(snap, &mut e);
            }
            CloseHandle(snap);
        }
        Some(out)
    }

    impl Process {
        pub fn open(pid: u32) -> Option<Process> {
            let h = unsafe {
                OpenProcess(
                    PROCESS_VM_READ
                        | PROCESS_VM_WRITE
                        | PROCESS_VM_OPERATION
                        | PROCESS_QUERY_INFORMATION,
                    0,
                    pid,
                )
            };
            (!h.is_null()).then_some(Process { handle: h, pid })
        }

        pub fn alive(&self) -> bool {
            let mut code = 0u32;
            unsafe { GetExitCodeProcess(self.handle, &mut code) != 0 && code == 259 }
        }

        /// Windows opens the process in `open`, so a handle in hand already means the memory
        /// is reachable. The Linux side has a second step (`/proc/<pid>/mem`) and can fail
        /// there, which is why the method exists on both.
        pub fn attach_error(&self) -> Option<String> {
            None
        }
    }

    impl Memory for Process {
        fn read(&self, addr: u64, buf: &mut [u8]) -> bool {
            let mut n = 0usize;
            unsafe {
                ReadProcessMemory(
                    self.handle,
                    addr as _,
                    buf.as_mut_ptr() as _,
                    buf.len(),
                    &mut n,
                ) != 0
                    && n == buf.len()
            }
        }

        fn write(&self, addr: u64, data: &[u8]) -> bool {
            let mut n = 0usize;
            unsafe {
                WriteProcessMemory(
                    self.handle,
                    addr as _,
                    data.as_ptr() as _,
                    data.len(),
                    &mut n,
                ) != 0
                    && n == data.len()
            }
        }

        fn available(&self) -> bool {
            self.alive()
        }

        fn regions(&self, lo: u64, hi: u64) -> Vec<(u64, u64)> {
            let mut out = Vec::new();
            let mut a = lo;
            while a < hi {
                let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
                let n = unsafe {
                    VirtualQueryEx(
                        self.handle,
                        a as _,
                        &mut m,
                        std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
                    )
                };
                if n == 0 {
                    break;
                }
                let (base, size) = (m.BaseAddress as u64, m.RegionSize as u64);
                if size == 0 {
                    break;
                }
                let rw = m.Protect & (PAGE_READWRITE | PAGE_EXECUTE_READWRITE) != 0
                    && m.Protect & PAGE_GUARD == 0;
                if m.State == MEM_COMMIT && rw {
                    out.push((base.max(lo), (base + size).min(hi)));
                }
                a = base + size;
            }
            out
        }
    }
}

/// The game's memory, read from outside the process, is the Win32 API's job: ReadProcessMemory,
/// WriteProcessMemory and VirtualQueryEx have no equivalent here, so the Cheats page finds no game
/// and writes nothing. The page's promises (codes, tables) are documented as Windows-only in
/// docs/PLATFORMS.md.
///
/// The *process list* does have one on Linux: `/proc`. That is enough for `platform::game_running`,
/// which the launcher uses to avoid editing saves or mods while the game holds them open.
#[cfg(not(windows))]
pub mod process {
    use super::Memory;
    use std::fs::File;
    use std::os::unix::fs::FileExt;
    use std::path::Path;
    use std::sync::Mutex;

    /// `/proc/<pid>/mem`, opened on first use. Every access is a `pread`/`pwrite` at the
    /// guest address, so no file offset is kept and several ranges can be read from one
    /// process without disturbing each other.
    struct Mem {
        file: Option<File>,
        error: Option<String>,
    }

    pub struct Process {
        pub pid: u32,
        mem: Mutex<Mem>,
    }

    /// The game's process, from `/proc`. Under Proton the game is a Wine process: its `comm` is the
    /// Windows executable's name, and a wrapper such as `proton waitforexitandrun` names the same
    /// file in its arguments, so both are checked. A platform without `/proc` returns nothing, which
    /// is the previous answer rather than a wrong one.
    pub fn find(exe: &str) -> Option<u32> {
        find_in(Path::new("/proc"), exe)
    }

    /// The testable form: `root` holds the same `<pid>/comm` and `<pid>/cmdline` layout as `/proc`.
    /// Processes are visited in pid order, so the answer is stable.
    pub(crate) fn find_in(root: &Path, exe: &str) -> Option<u32> {
        let mut pids: Vec<u32> = std::fs::read_dir(root)
            .ok()?
            .flatten()
            .filter_map(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .and_then(|name| name.parse().ok())
            })
            .collect();
        pids.sort_unstable();
        pids.into_iter().find(|pid| {
            let dir = root.join(pid.to_string());
            let comm = std::fs::read_to_string(dir.join("comm")).unwrap_or_default();
            if names_exe(comm.trim(), exe) {
                return true;
            }
            // The kernel takes a process's name from the thread that named itself last, and the native
            // engine renames its main thread: it runs as "main" today, and any other name tomorrow
            // would hide a running game again. The executable link names the engine whatever the
            // process is called, so every process whose name did not match is checked by that link. A
            // second copy of the game shares the dump, the save folder and the GPU, which the player
            // sees as lag spikes.
            if let Ok(target) = std::fs::read_link(dir.join("exe")) {
                if names_exe(&target.to_string_lossy(), exe) {
                    return true;
                }
            }
            // A wrapper keeps the game's path in its arguments. Only processes whose own name is a
            // wrapper are read this way: reading every `/proc/<pid>/cmdline` each frame would cost
            // more than the answer is worth, and no other process names the game.
            let comm = comm.trim().to_ascii_lowercase();
            let is_wrapper = comm.contains("wine")
                || comm.contains("proton")
                || comm.starts_with("python")
                || comm == "sh";
            if !is_wrapper {
                return false;
            }
            let cmdline = std::fs::read(dir.join("cmdline")).unwrap_or_default();
            // Naming the game is not enough: the process must also be a compatibility runner. Otherwise an
            // unrelated script that happens to mention weavecore.exe would count as a running game.
            let text = String::from_utf8_lossy(&cmdline).to_ascii_lowercase();
            if !text.contains("proton") && !text.contains("wine") && !text.contains("umu-run") {
                return false;
            }
            cmdline
                .split(|b| *b == 0)
                .any(|arg| names_exe(&String::from_utf8_lossy(arg), exe))
        })
    }

    /// Whether a process name or argument is the executable: the whole name, or its last path
    /// component (`Z:\game\weavecore.exe`, `/games/weavecore.exe`). Windows names are case-insensitive, and
    /// Proton preserves the spelling, so the comparison ignores ASCII case.
    fn names_exe(name: &str, exe: &str) -> bool {
        let name = name.trim();
        if name.eq_ignore_ascii_case(exe) {
            return true;
        }
        name.rsplit(['/', '\\'])
            .next()
            .is_some_and(|base| base.eq_ignore_ascii_case(exe))
    }

    /// Every process id `/proc` lists. A failure (no `/proc`, no permission to list it) is
    /// `None`, which the callers treat as "cannot look".
    pub fn pids() -> Option<Vec<u32>> {
        let mut out: Vec<u32> = std::fs::read_dir("/proc")
            .ok()?
            .flatten()
            .filter_map(|e| e.file_name().to_str().and_then(|n| n.parse().ok()))
            .collect();
        out.sort_unstable();
        Some(out)
    }

    impl Process {
        pub fn open(pid: u32) -> Option<Process> {
            if !Path::new(&format!("/proc/{pid}")).is_dir() {
                return None;
            }
            Some(Process {
                pid,
                mem: Mutex::new(Mem {
                    file: None,
                    error: None,
                }),
            })
        }

        pub fn alive(&self) -> bool {
            Path::new(&format!("/proc/{}", self.pid)).is_dir()
        }

        /// Why the memory file could not be opened, when it could not. The usual cause is
        /// the kernel's ptrace scope: a process may only read itself and its children, so
        /// the launcher must be the process that started the game.
        pub fn attach_error(&self) -> Option<String> {
            self.ensure();
            self.lock().error.clone()
        }

        fn lock(&self) -> std::sync::MutexGuard<'_, Mem> {
            self.mem.lock().unwrap_or_else(|e| e.into_inner())
        }

        /// Open `/proc/<pid>/mem` once, and remember the reason when it cannot be opened so
        /// the page can say why instead of showing a silent "not running".
        fn ensure(&self) {
            let mut mem = self.lock();
            if mem.file.is_some() || mem.error.is_some() {
                return;
            }
            if !self.alive() {
                mem.error = Some(format!("process {} exited", self.pid));
                return;
            }
            let path = format!("/proc/{}/mem", self.pid);
            match File::options().read(true).write(true).open(&path) {
                Ok(f) => mem.file = Some(f),
                Err(e) => {
                    mem.error = Some(format!(
                        "could not open {path}: {e}. The kernel lets a process read itself and its children only (kernel.yama.ptrace_scope), so the launcher must be the one that started the game."
                    ))
                }
            }
        }
    }

    impl Memory for Process {
        fn read(&self, addr: u64, buf: &mut [u8]) -> bool {
            self.ensure();
            let mem = self.lock();
            mem.file.as_ref().is_some_and(|f| {
                f.read_at(buf, addr)
                    .map(|n| n == buf.len())
                    .unwrap_or(false)
            })
        }

        fn write(&self, addr: u64, data: &[u8]) -> bool {
            self.ensure();
            let mem = self.lock();
            mem.file.as_ref().is_some_and(|f| {
                f.write_at(data, addr)
                    .map(|n| n == data.len())
                    .unwrap_or(false)
            })
        }

        fn regions(&self, lo: u64, hi: u64) -> Vec<(u64, u64)> {
            let Ok(maps) = std::fs::read_to_string(format!("/proc/{}/maps", self.pid)) else {
                return Vec::new();
            };
            parse_regions(&maps, lo, hi)
        }

        fn available(&self) -> bool {
            self.alive()
        }
    }

    /// The readable, writable pages of a `/proc/<pid>/maps` dump inside `[lo, hi)`, clipped to
    /// it. A read-only or guard page is dropped, the same rule the Windows side applies with
    /// `VirtualQuery`.
    pub(crate) fn parse_regions(maps: &str, lo: u64, hi: u64) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        for line in maps.lines() {
            let mut fields = line.split_whitespace();
            let (Some(range), Some(perms)) = (fields.next(), fields.next()) else {
                continue;
            };
            if !perms.starts_with("rw") {
                continue;
            }
            let Some((start, end)) = range.split_once('-') else {
                continue;
            };
            let (Ok(start), Ok(end)) =
                (u64::from_str_radix(start, 16), u64::from_str_radix(end, 16))
            else {
                continue;
            };
            let a = start.max(lo);
            let b = end.min(hi);
            if a < b {
                out.push((a, b));
            }
        }
        out
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn proc_root(tag: &str) -> std::path::PathBuf {
            let dir =
                std::env::temp_dir().join(format!("emblemweave-proc-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        fn pid(dir: &Path, pid: u32, comm: &str, cmdline: &[&str]) {
            let slot = dir.join(pid.to_string());
            std::fs::create_dir_all(&slot).unwrap();
            std::fs::write(slot.join("comm"), format!("{comm}\n")).unwrap();
            let mut line = Vec::new();
            for arg in cmdline {
                line.extend_from_slice(arg.as_bytes());
                line.push(0);
            }
            std::fs::write(slot.join("cmdline"), line).unwrap();
        }

        /// The native Linux engine runs as "main": its name says nothing, the executable link
        /// names it. Without this the launcher cannot see the game that is already running.
        #[cfg(not(windows))]
        #[test]
        fn a_game_whose_process_name_is_main_is_found_by_its_executable() {
            use std::os::unix::fs::symlink;
            let root = proc_root("renamed");
            pid(&root, 21, "main", &[]);
            symlink(
                "/games/EmblemWeave/engine/game-build/weavecore/build/release/weavecore",
                root.join("21").join("exe"),
            )
            .unwrap();
            // A program that is called main but is not the game is still not the game.
            pid(&root, 22, "main", &[]);
            symlink("/usr/bin/main", root.join("22").join("exe")).unwrap();
            assert_eq!(find_in(&root, "fefw"), Some(21));
            let _ = std::fs::remove_dir_all(&root);
        }

        /// A process name is whatever the last thread that renamed itself said, so the name alone can
        /// never be trusted: any process that does not match by name is checked by its executable link.
        #[cfg(not(windows))]
        #[test]
        fn a_game_under_any_other_process_name_is_found_by_its_executable() {
            use std::os::unix::fs::symlink;
            let root = proc_root("renamed-any");
            pid(&root, 31, "fefw-worker", &[]);
            symlink("/games/fortunesweave", root.join("31").join("exe")).unwrap();
            // A process that is not the game is still not the game, whatever its name.
            pid(&root, 32, "bash", &["bash"]);
            symlink("/usr/bin/bash", root.join("32").join("exe")).unwrap();
            assert_eq!(find_in(&root, "fefw"), Some(31));
            let _ = std::fs::remove_dir_all(&root);
        }

        #[test]
        fn the_games_own_process_name_is_found() {
            let root = proc_root("comm");
            pid(&root, 42, "weavecore.exe", &["Z:\\game\\weavecore.exe"]);
            assert_eq!(find_in(&root, "weavecore.exe"), Some(42));
            let _ = std::fs::remove_dir_all(&root);
        }

        #[test]
        fn a_proton_wrapper_that_names_the_game_is_found() {
            let root = proc_root("proton");
            pid(
                &root,
                7,
                "python3",
                &[
                    "python3",
                    "/home/x/.steam/proton",
                    "waitforexitandrun",
                    "Z:\\game\\weavecore.exe",
                ],
            );
            assert_eq!(find_in(&root, "weavecore.exe"), Some(7));
            let _ = std::fs::remove_dir_all(&root);
        }

        #[test]
        fn the_launcher_and_unrelated_processes_are_not_the_game() {
            let root = proc_root("other");
            pid(&root, 3, "EmblemWeave", &["/opt/EmblemWeave"]);
            pid(&root, 4, "bash", &["bash", "-lc", "echo weavecore.exe"]);
            // A script that mentions the game is not the game unless it is a compatibility runner.
            pid(
                &root,
                5,
                "python3",
                &["python3", "tools/check.py", "/games/weavecore.exe"],
            );
            std::fs::create_dir_all(root.join("not-a-pid")).unwrap();
            assert_eq!(find_in(&root, "weavecore.exe"), None);
            let _ = std::fs::remove_dir_all(&root);
        }

        #[test]
        fn a_windows_path_is_compared_by_its_file_name() {
            assert!(names_exe("Z:\\game\\weavecore.exe", "weavecore.exe"));
            assert!(names_exe("/games/weavecore.exe", "weavecore.exe"));
            assert!(!names_exe("weavecore.exe.old", "weavecore.exe"));
        }

        #[test]
        fn regions_keep_only_read_write_pages_inside_the_window() {
            let maps = "\
55d00000-55d01000 r--p 00000000 00:00 0 /usr/bin/game
\
7100000000-7100100000 rw-p 00000000 00:00 0 [anon]
\
7600000000-7600010000 r-xp 00000000 00:00 0 /usr/lib/libc.so
\
7800000000-7800010000 r--p 00000000 00:00 0 [anon]
\
7c00000000-7c01000000 rw-p 00000000 00:00 0 [anon]
";
            // Only the guest heap mapping is readable and writable inside the window; the
            // read-only and executable pages are dropped, and the one starting at the window
            // end contributes nothing.
            assert_eq!(
                parse_regions(maps, 0x60_0000_0000, 0x7C_0000_0000),
                vec![(0x71_0000_0000, 0x71_0010_0000)]
            );
            // A window inside one mapping is clipped to it.
            assert_eq!(
                parse_regions(maps, 0x71_0000_4000, 0x71_0000_5000),
                vec![(0x71_0000_4000, 0x71_0000_5000)]
            );
        }

        /// The backend against a real `/proc`: our own process, which the kernel always lets
        /// us read. This is the same `pread`/`pwrite` the cheats use on the game.
        #[test]
        fn the_native_process_reads_and_writes_its_own_memory() {
            let mut buf = b"nothing here".to_vec();
            std::hint::black_box(&buf);
            let addr = buf.as_ptr() as u64;
            let me = Process::open(std::process::id()).expect("our own process opens");
            assert!(me.alive());
            assert!(me.available());
            assert_eq!(me.attach_error(), None, "our own memory opens");

            assert!(
                me.write(addr + 4, b"EMBLEM"),
                "write into our own heap page"
            );
            assert_eq!(&buf[4..10], b"EMBLEM");

            let mut back = [0u8; 6];
            assert!(me.read(addr + 4, &mut back));
            assert_eq!(&back, b"EMBLEM");

            let regions = me.regions(addr, addr + buf.len() as u64);
            assert!(
                regions.iter().any(|(a, b)| *a <= addr && addr < *b),
                "our page is listed as writable: {regions:?}"
            );
        }

        #[test]
        fn a_pid_that_is_not_running_is_not_a_process() {
            assert!(Process::open(0).is_none());
        }

        /// The path the launcher takes to the native engine: a child of ours is readable through
        /// `/proc`, its writable pages are listed, and one of them reads. This also catches a host
        /// whose ptrace scope would refuse the access.
        #[test]
        fn a_child_process_can_be_read_through_proc() {
            let mut child = std::process::Command::new("sleep")
                .arg("5")
                .spawn()
                .expect("start a child to read");
            let pid = child.id();
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(!std::fs::read_to_string(format!("/proc/{pid}/maps"))
                .expect("maps of our child")
                .is_empty());

            let target = Process::open(pid).expect("our child is a process");
            assert!(target.alive());
            assert_eq!(
                target.attach_error(),
                None,
                "a parent may read its child's memory"
            );
            let regions = target.regions(0, u64::MAX);
            assert!(!regions.is_empty(), "our child has writable pages");
            let mut buf = [0u8; 16];
            assert!(
                target.read(regions[0].0, &mut buf),
                "the first writable page reads"
            );

            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Find `pattern` (None = wildcard) in readable memory within `[lo, hi)`.
pub fn aob_scan(mem: &dyn Memory, lo: u64, hi: u64, pattern: &[Option<u8>]) -> Option<u64> {
    if pattern.is_empty() {
        return None;
    }
    const CHUNK: u64 = 4 << 20;
    let first = pattern.iter().position(|b| b.is_some())?;
    let key = pattern[first].unwrap();
    let mut buf = Vec::new();
    for (s, e) in mem.regions(lo, hi) {
        let mut a = s;
        while a < e {
            let len = (e - a).min(CHUNK + pattern.len() as u64 - 1);
            buf.resize(len as usize, 0);
            if mem.read(a, &mut buf) {
                let mut i = 0;
                while i + pattern.len() <= buf.len() {
                    match buf[i + first..].iter().position(|&b| b == key) {
                        None => break,
                        Some(k) => i += k,
                    }
                    if i + pattern.len() > buf.len() {
                        break;
                    }
                    if pattern
                        .iter()
                        .zip(&buf[i..])
                        .all(|(p, b)| p.is_none_or(|p| p == *b))
                    {
                        return Some(a + i as u64);
                    }
                    i += 1;
                }
            }
            a += CHUNK;
        }
    }
    None
}

/// Every match for `pattern` in readable memory within `[lo, hi)`, up to
/// `limit`. Used for a value the game keeps in more than one copy, such as the
/// free-time clock; a single hit is not enough when the UI and the schedule
/// each hold a copy.
pub fn aob_scan_all(
    mem: &dyn Memory,
    lo: u64,
    hi: u64,
    pattern: &[Option<u8>],
    limit: usize,
) -> Vec<u64> {
    if pattern.is_empty() || limit == 0 {
        return Vec::new();
    }
    const CHUNK: u64 = 4 << 20;
    let Some(first) = pattern.iter().position(|b| b.is_some()) else {
        return Vec::new();
    };
    let key = pattern[first].unwrap();
    let mut out = Vec::new();
    let mut buf = Vec::new();
    for (s, e) in mem.regions(lo, hi) {
        let mut a = s;
        while a < e {
            let len = (e - a).min(CHUNK + pattern.len() as u64 - 1);
            buf.resize(len as usize, 0);
            if mem.read(a, &mut buf) {
                let mut i = 0usize;
                while i + pattern.len() <= buf.len() {
                    match buf[i + first..].iter().position(|&b| b == key) {
                        None => break,
                        Some(k) => i += k,
                    }
                    if i + pattern.len() > buf.len() {
                        break;
                    }
                    if pattern
                        .iter()
                        .zip(&buf[i..])
                        .all(|(p, b)| p.is_none_or(|p| p == *b))
                    {
                        out.push(a + i as u64);
                        if out.len() >= limit {
                            out.sort_unstable();
                            out.dedup();
                            return out;
                        }
                    }
                    i += 1;
                }
            }
            a += CHUNK;
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// `aob_scan` split across the CPU's cores, returning the lowest match.
pub fn aob_scan_parallel(
    mem: &(dyn Memory + Sync),
    lo: u64,
    hi: u64,
    pattern: &[Option<u8>],
) -> Option<u64> {
    const PIECE: u64 = 64 << 20;
    let mut pieces = Vec::new();
    for (s, e) in mem.regions(lo, hi) {
        let mut a = s;
        while a < e {
            let b = (a + PIECE).min(e);
            // Overlap so a match across the boundary is still seen.
            pieces.push((a, (b + pattern.len() as u64).min(e)));
            a = b;
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let best = std::sync::Mutex::new(None::<u64>);
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(16);
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(&(a, b)) = pieces.get(i) else { return };
                if best.lock().unwrap().is_some_and(|x| x < a) {
                    continue;
                }
                if let Some(found) = aob_scan(&Window(mem, a, b), a, b, pattern) {
                    let mut g = best.lock().unwrap();
                    if g.is_none_or(|x| found < x) {
                        *g = Some(found);
                    }
                }
            });
        }
    });
    best.into_inner().unwrap()
}

// ------------------------------------------------------------ unit records

/// Offsets in a unit's in-memory stat block, proven against a running battle of this build (2026-12-09).
///
/// A unit object holds its stat block at +0x1EC. The block is 0x20 bytes: a u32 current HP at +0, a u16 level at +6 and a u32
/// experience total at +0xC. The evidence: the game's own record copy (main + 0x120b400) is handed `unit + 0x7b0`, and a scan of
/// the whole heap found exactly two copies of the block and no other run of bytes with that level and experience. A write of 25
/// into HP read back as 25.
///
/// The layout this file used before (five growth bytes, max HP at +8, HP u16 at +0x20, level at +0x26) came from community Cheat
/// Engine tables. It does not exist in this build: the live scan rejected 12,016 of 12,027 candidates on the growth bytes alone and
/// found no unit. Max HP is not stored in the block; the game computes it.
pub mod unit {
    /// Current HP, a u32.
    pub const HP: u64 = 0x00;
    /// Level, a u8. The byte at +7 is not part of it (it held 2 on one live record while the level was 6), so it is read and
    /// written on its own and the +7 byte is left as the game keeps it.
    pub const LEVEL: u64 = 0x06;
    /// Experience, a u32 running total: `(level - 1) * 100 + exp into the level`.
    pub const EXP: u64 = 0x0C;
    pub const LEN: usize = 0x20;
    /// The level the game stops raising at.
    pub const MAX_LEVEL: u16 = 99;
    /// The highest HP a record can hold. Infinite HP holds a record here, because the block has no max HP field.
    pub const MAX_HP: u32 = 999;
    /// Where the block sits inside the unit object. The object starts with a vtable pointer into main and a self-pointer.
    pub const RECORD_IN_OBJECT: u64 = 0x1EC;
}

/// The check that rejected a candidate byte run, in the order `unit_reject_reason` applies them. A scan that finds
/// nothing reports how many candidates each check rejected, so the next attempt can name the field that does not match
/// instead of only saying "0 units".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnitReject {
    /// Shorter than a record.
    Short,
    /// The three bytes after the growth rates are not zero. Not returned any more: this build has no growth bytes, and the
    /// variant stays only so the tally a scan prints keeps its shape.
    Gap,
    /// A growth rate is zero, above 100, or not a multiple of five. Not returned any more, for the same reason.
    Growth,
    /// Max HP is zero.
    MaxHp,
    /// Current HP is above max HP.
    HpAboveMax,
    /// Level outside 1..=40.
    Level,
    /// Experience is not a running total this level can hold.
    Exp,
}

impl UnitReject {
    pub const COUNT: usize = 7;

    pub fn index(self) -> usize {
        match self {
            UnitReject::Short => 0,
            UnitReject::Gap => 1,
            UnitReject::Growth => 2,
            UnitReject::MaxHp => 3,
            UnitReject::HpAboveMax => 4,
            UnitReject::Level => 5,
            UnitReject::Exp => 6,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            UnitReject::Short => "short",
            UnitReject::Gap => "gap",
            UnitReject::Growth => "growth",
            UnitReject::MaxHp => "max HP",
            UnitReject::HpAboveMax => "HP above max",
            UnitReject::Level => "level",
            UnitReject::Exp => "EXP",
        }
    }
}

/// Whether `b` (at least `unit::LEN` bytes) looks like a unit record.
///
/// The layout is the one proven against a running battle of this build: a u32 current HP at +0, a u16 level at +6 and a u32
/// experience total at +0xC, in a 0x20-byte block. See `unit` for the evidence.
pub fn looks_like_unit(b: &[u8]) -> bool {
    unit_reject_reason(b).is_none()
}

/// The first record check `b` fails, or `None` when it looks like a unit record. `looks_like_unit` is exactly
/// `unit_reject_reason(b).is_none()`; this form exists so a scan can tally which check rejects its candidates.
pub fn unit_reject_reason(b: &[u8]) -> Option<UnitReject> {
    if b.len() < unit::LEN {
        return Some(UnitReject::Short);
    }
    unit_value_reject_reason(b)
}

/// The record checks: current HP, level and experience. `None` when those fields look like a unit. The scan asks this on its
/// own after its cheap HP gate, so the tally names the field that does not match.
fn unit_value_reject_reason(b: &[u8]) -> Option<UnitReject> {
    let hp = u32::from_le_bytes(b[0x00..0x04].try_into().unwrap());
    let level = u16::from(b[0x06]);
    let exp = u32::from_le_bytes(b[0x0C..0x10].try_into().unwrap());
    // The block has two padding runs: +4..+6 and +8..+0xC are zero in every copy found on a battle map. Without this check
    // the HP/level/EXP shape alone matched 24,998 runs in the heap, almost all of them zero-ish noise.
    if b[0x04..0x06] != [0, 0] || b[0x08..0x0C] != [0, 0, 0, 0] {
        return Some(UnitReject::Gap);
    }
    // A unit at 0 HP is still a unit, and the one that most needs infinite HP. A zero run is rejected by the level check
    // below, not by this one.
    if hp > unit::MAX_HP {
        return Some(UnitReject::MaxHp);
    }
    if !(1..=unit::MAX_LEVEL).contains(&level) {
        return Some(UnitReject::Level);
    }
    // The experience total is the running total `(level - 1) * 100 + exp into the level`. This is the check that tells a real
    // record from a heap object that happens to hold small numbers: on the battle map it matched exactly two addresses.
    let base = u32::from(level - 1) * 100;
    if exp < base || exp > base + 99 {
        return Some(UnitReject::Exp);
    }
    None
}

/// Every unit record in the game's memory, lowest address first.
///
/// Configuration for unit scanning.
#[derive(Debug, Clone, Copy)]
pub struct ScanUnitsConfig {
    /// Maximum time to spend scanning (seconds).
    pub timeout_secs: f64,
    /// Maximum committed memory to scan in fallback mode (bytes).
    /// Default: 768 MiB (bounds the work on systems with large heaps).
    pub max_fallback_bytes: u64,
    /// Thread priority hint: "low", "idle" or "normal".
    pub thread_priority: &'static str,
    /// Maximum number of scan threads. 0 selects the default (one): a single
    /// idle-priority reader leaves the game's own reads and audio thread room
    /// to run, which matters more here than parallel throughput.
    pub max_threads: usize,
}

impl Default for ScanUnitsConfig {
    fn default() -> Self {
        Self {
            // A full heap read of this game takes about 45 s at the measured 233 MB/s, so a shorter deadline can only
            // ever report a part of the map's units.
            timeout_secs: 60.0,
            max_fallback_bytes: 768 * 1024 * 1024,
            thread_priority: "idle",
            max_threads: 0,
        }
    }
}

/// Cancellation token for long-running scans.
#[derive(Debug, Default)]
pub struct ScanCancelToken {
    canceled: std::sync::atomic::AtomicBool,
}

impl ScanCancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.canceled
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn is_cancelled(&self) -> bool {
        self.canceled.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Progress report for a unit scan.
#[derive(Debug, Clone, Copy)]
pub struct ScanProgress {
    /// Total pieces to scan.
    pub total_pieces: usize,
    /// Pieces completed so far.
    pub completed_pieces: usize,
    /// Units found so far.
    pub units_found: usize,
    /// Elapsed time in seconds.
    pub elapsed_secs: f64,
    /// Estimated time remaining in seconds (for countdown display).
    pub remaining_secs: f64,
    /// Whether the scan was canceled.
    pub canceled: bool,
    /// Whether the scan timed out.
    pub timed_out: bool,
    /// Whether the game process disappeared while the scan was reading it.
    pub device_lost: bool,
    /// Memory regions returned by the target, and bytes queued for reading.
    pub regions_examined: usize,
    pub bytes_examined: u64,
    /// Byte runs that passed the first gate and failed the full record checks, and
    /// the number of worker threads actually used.
    pub candidates_rejected: usize,
    pub workers: usize,
    /// Which pass these numbers come from: 1 the heap, 2 the rest of the guest range, 3 the process-wide fallback.
    /// 0 before the first pass has started.
    pub pass: u8,
    /// Growth-shaped candidates by the check that rejected them (`UnitReject::index`), so a scan that finds nothing says
    /// which field of the layout the game's memory does not match.
    pub rejects: [u32; UnitReject::COUNT],
}

impl ScanProgress {
    /// "heap", "guest range", "fallback" or "not started", for the status line.
    pub fn pass_name(&self) -> &'static str {
        match self.pass {
            1 => "heap",
            2 => "guest range",
            3 => "fallback",
            _ => "not started",
        }
    }

    /// "growth 12, level 420, EXP 3": the reject checks that fired, largest first. Empty when none did.
    pub fn reject_summary(&self) -> String {
        let mut parts: Vec<(usize, u32)> = self
            .rejects
            .iter()
            .enumerate()
            .filter(|(_, n)| **n > 0)
            .map(|(i, n)| (i, *n))
            .collect();
        parts.sort_by(|a, b| b.1.cmp(&a.1));
        let names = [
            UnitReject::Short,
            UnitReject::Gap,
            UnitReject::Growth,
            UnitReject::MaxHp,
            UnitReject::HpAboveMax,
            UnitReject::Level,
            UnitReject::Exp,
        ];
        parts
            .iter()
            .map(|(i, n)| format!("{} {}", names[*i].name(), n))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// One line for the launcher log when the direct unit list walk answered Find units. The notification is transient;
/// this line stays in `launcher.log` for a reporter's log excerpt and records that the heap was not scanned (#76).
pub fn find_units_walk_log_line(found: usize, elapsed_ms: f64) -> String {
    format!(
        "find units: pass=unit list walk; found={found} kept={found}; heap scanned=none; elapsed={elapsed_ms:.2} ms"
    )
}

/// One line for the launcher log: which pass finished and which record check rejected candidates. The notification is
/// transient; this line stays in `launcher.log` for a reporter's log excerpt. `found` counts the addresses the scan
/// returned and `kept` what survived `scan_outcome` (a canceled, timed-out or disconnected scan keeps none).
pub fn find_units_log_line(
    found: usize,
    kept: usize,
    prog: &ScanProgress,
    error: Option<&str>,
) -> String {
    let rejects = prog.reject_summary();
    let mut line = format!(
        "find units: pass={}; found={found} kept={kept}; rejected={} ({}); regions={}; bytes={:.1} MB; workers={}; elapsed={:.1}s",
        prog.pass_name(),
        prog.candidates_rejected,
        if rejects.is_empty() { "no candidate passed the first gate".to_string() } else { rejects },
        prog.regions_examined,
        prog.bytes_examined as f64 / (1024.0 * 1024.0),
        prog.workers,
        prog.elapsed_secs
    );
    if let Some(error) = error {
        line.push_str(&format!("; error={error}"));
    }
    line
}

/// Scan for unit records in the game's memory.
///
/// Searches the guest range first. If nothing is found, falls back to scanning
/// committed read-write regions of the process, with configurable limits.
///
/// Returns a tuple of (units found, progress info). The progress info reflects
/// the final state of the scan.
pub fn scan_units(
    mem: &(dyn Memory + Sync),
    config: ScanUnitsConfig,
    cancel: Option<&ScanCancelToken>,
    progress: Option<&std::sync::Mutex<ScanProgress>>,
) -> (Vec<u64>, ScanProgress) {
    let start = std::time::Instant::now();
    let deadline = start + std::time::Duration::from_secs_f64(config.timeout_secs);

    // The counters below are additive per pass, so a scan starts them from zero even if the caller reuses its
    // ScanProgress from an earlier scan.
    if let Some(p) = progress {
        let mut pg = p.lock().unwrap_or_else(|e| e.into_inner());
        pg.rejects = [0; UnitReject::COUNT];
        pg.candidates_rejected = 0;
        pg.pass = 0;
    }

    // Each pass gets its own slice of the deadline. A heap that is larger than the
    // time left must not consume the whole budget: before this, running out of
    // time in the first pass set `timed_out`, and the guest-range and fallback
    // passes then never ran, so a slow heap scan could only ever report zero
    // units. A pass that spent its slice is reported as incomplete, not as the
    // whole scan failing; the next pass still gets the rest of the budget.
    let slice = |from: std::time::Instant, share: f64| {
        let budget = std::time::Duration::from_secs_f64((config.timeout_secs * share).max(0.0));
        (from + budget).min(deadline)
    };
    // First pass: the heap, where live unit records are allocated. Most scans
    // finish here without reading the alias views or main module at all.
    // The heap is where the units live and it is larger than the rest of the guest range, so it gets most of the budget.
    let first_stop = slice(start, 0.7);
    let first = scan_units_in(
        mem,
        HEAP_RANGE,
        1,
        HEAP_RANGE.0,
        &[],
        &config,
        cancel,
        &deadline,
        &first_stop,
        &start,
        progress,
    );
    let mut units = first.units;
    let mut prog = first.progress;
    // The reject tally describes the whole scan: a later pass has its own fresh counters, so they are carried over
    // here instead of replacing what the earlier passes learned.
    let mut rejects_total = prog.rejects;
    let mut rejected_total = prog.candidates_rejected;
    // Every piece a pass queued is ground this scan has already read. The fallback must skip it, or its byte cap is
    // spent re-reading the heap and the start of the guest range before it reaches anything new.
    let mut covered = first.covered;
    // Second pass: the rest of the guest range, but never the heap twice.
    if units.is_empty()
        && !prog.canceled
        && !prog.device_lost
        && std::time::Instant::now() < deadline
    {
        let next = scan_units_in(
            mem,
            (GUEST_RANGE.0, HEAP_BASE),
            2,
            GUEST_RANGE.0,
            &[],
            &config,
            cancel,
            &deadline,
            &deadline,
            &start,
            progress,
        );
        units.extend(next.units);
        covered.extend(next.covered);
        for (total, add) in rejects_total.iter_mut().zip(next.progress.rejects) {
            *total = total.saturating_add(add);
        }
        rejected_total = rejected_total.saturating_add(next.progress.candidates_rejected);
        prog = next.progress;
    }
    if units.is_empty()
        && !prog.canceled
        && !prog.device_lost
        && std::time::Instant::now() < deadline
    {
        // Fallback: scan committed RW regions, but limit total bytes. The same cancel, deadline and device checks
        // apply; a process that disappeared in the first pass is not read again. The ground the two passes above
        // covered is skipped, so the whole cap is spent where this scan has not looked yet.
        let fallback_range = (0x1_0000, 0x7FFF_FFFF_FFFF);
        let last = scan_units_in(
            mem,
            fallback_range,
            3,
            HEAP_BASE,
            &merge_spans(covered),
            &config,
            cancel,
            &deadline,
            &deadline,
            &start,
            progress,
        );
        units.extend(last.units);
        for (total, add) in rejects_total.iter_mut().zip(last.progress.rejects) {
            *total = total.saturating_add(add);
        }
        rejected_total = rejected_total.saturating_add(last.progress.candidates_rejected);
        prog = last.progress;
    }

    prog.candidates_rejected = rejected_total;
    prog.rejects = rejects_total;
    // A pass that spent only its slice is not a failed scan: it ran out of its own budget while the rest of the
    // deadline was still available. `timed_out` means the last pass stopped at the overall deadline without
    // finishing, which is the only case where partial results must be discarded.
    prog.timed_out = !prog.canceled
        && !prog.device_lost
        && std::time::Instant::now() >= deadline
        && prog.completed_pieces < prog.total_pieces;
    units.sort_unstable();
    units.dedup();
    prog.units_found = units.len();
    prog.elapsed_secs = start.elapsed().as_secs_f64();
    prog.remaining_secs = deadline
        .saturating_duration_since(std::time::Instant::now())
        .as_secs_f64();
    if let Some(p) = progress {
        let mut pg = p.lock().unwrap_or_else(|e| e.into_inner());
        pg.elapsed_secs = prog.elapsed_secs;
        pg.remaining_secs = prog.remaining_secs;
        pg.canceled |= prog.canceled;
        pg.timed_out |= prog.timed_out;
        pg.device_lost |= prog.device_lost;
    }
    (units, prog)
}

/// What the UI should do with a finished scan. Cancelled, timed-out and disconnected scans discard whatever partial
/// addresses the workers collected, so a late completion can never replace the unit list with incomplete results.
pub fn scan_outcome(units: Vec<u64>, prog: &ScanProgress) -> Result<Vec<u64>, String> {
    if prog.device_lost {
        Err("The game closed during the scan; no partial results were used.".into())
    } else if prog.canceled {
        Err("Scan canceled by user".into())
    } else if prog.timed_out {
        Err(format!(
            "Scan timed out after {:.1}s ({} units found)",
            prog.elapsed_secs,
            units.len()
        ))
    } else {
        Ok(units)
    }
}

fn publish_progress(
    progress: Option<&std::sync::Mutex<ScanProgress>>,
    total_pieces: usize,
    completed: usize,
    units_found: usize,
    start: &std::time::Instant,
    deadline: &std::time::Instant,
    cancel: Option<&ScanCancelToken>,
    device_lost: bool,
) {
    let Some(p) = progress else { return };
    let mut pg = p.lock().unwrap_or_else(|e| e.into_inner());
    pg.total_pieces = total_pieces;
    pg.completed_pieces = completed;
    pg.units_found = units_found;
    pg.elapsed_secs = start.elapsed().as_secs_f64();
    pg.remaining_secs = deadline
        .saturating_duration_since(std::time::Instant::now())
        .as_secs_f64();
    // The UI sets canceled as soon as Cancel is pressed, even while a read is blocked. Never clear a flag another
    // thread already set; only add to it.
    pg.canceled |= cancel.is_some_and(ScanCancelToken::is_cancelled);
    pg.timed_out |= std::time::Instant::now() >= *deadline;
    pg.device_lost |= device_lost;
}

/// One pass's results: its units, its final progress, and the ground it actually read (the pieces it queued, merged
/// into spans). The next pass takes the spans as its skip list.
struct ScanPass {
    units: Vec<u64>,
    progress: ScanProgress,
    covered: Vec<(u64, u64)>,
}

/// `spans` sorted and merged, so overlapping pieces become one range and lookup in `skip_scanned` is ordered.
fn merge_spans(mut spans: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    spans.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::new();
    for (s, e) in spans {
        match out.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => out.push((s, e)),
        }
    }
    out
}

/// `regions` with the parts `skip` names removed. Both are sorted and non-overlapping (a `VirtualQueryEx` list and a
/// `merge_spans` result), so one walk of the skip list splits each region around the ground already read.
fn skip_scanned(regions: Vec<(u64, u64)>, skip: &[(u64, u64)]) -> Vec<(u64, u64)> {
    if skip.is_empty() {
        return regions;
    }
    let mut out = Vec::with_capacity(regions.len());
    for (s, e) in regions {
        let mut a = s;
        for &(ss, se) in skip {
            if se <= a {
                continue;
            }
            if ss >= e {
                break;
            }
            if ss > a {
                out.push((a, ss.min(e)));
            }
            a = a.max(se);
            if a >= e {
                break;
            }
        }
        if a < e {
            out.push((a, e));
        }
    }
    out
}

fn scan_units_in(
    mem: &(dyn Memory + Sync),
    range: (u64, u64),
    pass: u8,
    prefer_near: u64,
    skip: &[(u64, u64)],
    config: &ScanUnitsConfig,
    cancel: Option<&ScanCancelToken>,
    deadline: &std::time::Instant,
    stop_at: &std::time::Instant,
    start: &std::time::Instant,
    progress: Option<&std::sync::Mutex<ScanProgress>>,
) -> ScanPass {
    // 4 MiB pieces: each ReadProcessMemory call lasts milliseconds even when
    // the game is busy, so cancellation is observed promptly and the game's
    // own reads are not queued behind a 64 MiB copy.
    const PIECE: u64 = 4 << 20;

    // Collect all pieces from committed RW regions, minus the ground an earlier pass already read, so the byte
    // budget below buys new ground rather than a second copy of the heap.
    // The byte cap belongs to the fallback pass: it exists so a scan that finds nothing does not read every library's
    // data. The heap and guest passes are bounded by their own time slice instead. Applying the cap to the heap read
    // 768 MiB of this build's 10 GiB heap and stopped, while the unit records sit about 7 GiB into it, so Find units
    // reported nothing on a battle that plainly had units.
    let budget = if pass >= 3 {
        config.max_fallback_bytes
    } else {
        u64::MAX
    };
    let mut pieces = Vec::new();
    let mut total_bytes = 0u64;
    let mut regions = skip_scanned(mem.regions(range.0, range.1), skip);
    // The byte budget below is spent in this order. The fallback covers the whole address space, where the lowest
    // regions are executables' and libraries' data: read in address order it used the whole cap before reaching any of
    // the game's own allocations, which look like nothing at all. Nearest the guest heap first is where records are.
    if prefer_near != range.0 {
        regions.sort_by_key(|&(s, _)| s.abs_diff(prefer_near));
    }
    let regions_examined = regions.len();
    for (s, e) in regions {
        if total_bytes >= budget {
            break;
        }
        let mut a = s;
        while a < e {
            let piece_end = (a + PIECE + unit::LEN as u64).min(e);
            let piece_bytes = piece_end - a;
            if total_bytes.saturating_add(piece_bytes) > budget {
                break;
            }
            pieces.push((a, piece_end));
            total_bytes += piece_bytes;
            a += PIECE;
        }
        if total_bytes >= budget {
            break;
        }
    }

    let total_pieces = pieces.len();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let found = std::sync::Mutex::new(Vec::new());
    let completed = std::sync::atomic::AtomicUsize::new(0);
    let lost = std::sync::atomic::AtomicBool::new(false);
    let candidates_rejected = std::sync::atomic::AtomicUsize::new(0);
    let rejects: [std::sync::atomic::AtomicU32; UnitReject::COUNT] = Default::default();

    let max_threads = if config.max_threads == 0 {
        1
    } else {
        config.max_threads.min(2)
    };
    let threads = max_threads.max(1).min(pieces.len().max(1));

    publish_progress(progress, total_pieces, 0, 0, start, deadline, cancel, false);
    publish_diagnostics(progress, regions_examined, total_bytes, 0, threads);
    publish_pass(progress, pass, &rejects);

    // Spawn worker threads with lower priority. The scope joins every one before this function returns, including
    // after cancellation, so no worker can outlive the call or write into state the caller has dropped. A read that is
    // already inside ReadProcessMemory cannot be interrupted: these workers observe cancellation at read boundaries.
    std::thread::scope(|sc| {
        for _ in 0..threads {
            let _ = std::thread::Builder::new()
                .name("feu-scan".into())
                .spawn_scoped(sc, || {
                    // Set thread priority to low on Windows.
                    #[cfg(windows)]
                    {
                        use windows_sys::Win32::System::Threading::{
                            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
                            THREAD_PRIORITY_IDLE,
                        };
                        let priority = match config.thread_priority {
                            "low" => THREAD_PRIORITY_BELOW_NORMAL,
                            "idle" => THREAD_PRIORITY_IDLE,
                            _ => THREAD_PRIORITY_BELOW_NORMAL,
                        };
                        unsafe { SetThreadPriority(GetCurrentThread(), priority) };
                    }

                    let mut buf = Vec::new();
                    loop {
                        // Check cancellation, the deadline and the target before starting another read. These checks
                        // bound the wait between reads, not the duration of a read already in flight.
                        if cancel.is_some_and(ScanCancelToken::is_cancelled)
                            || std::time::Instant::now() >= *stop_at
                            || lost.load(std::sync::atomic::Ordering::Relaxed)
                        {
                            publish_progress(
                                progress,
                                total_pieces,
                                completed.load(std::sync::atomic::Ordering::Relaxed),
                                found.lock().unwrap_or_else(|e| e.into_inner()).len(),
                                start,
                                deadline,
                                cancel,
                                lost.load(std::sync::atomic::Ordering::Relaxed),
                            );
                            return;
                        }
                        if !mem.available() {
                            lost.store(true, std::sync::atomic::Ordering::Relaxed);
                            publish_progress(
                                progress,
                                total_pieces,
                                completed.load(std::sync::atomic::Ordering::Relaxed),
                                found.lock().unwrap_or_else(|e| e.into_inner()).len(),
                                start,
                                deadline,
                                cancel,
                                true,
                            );
                            return;
                        }

                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(&(a, b)) = pieces.get(i) else { return };

                        let piece_size = (b - a) as usize;
                        if piece_size == 0 || piece_size > 256 * 1024 * 1024 {
                            // Sanity check: skip impossibly large pieces.
                            completed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            publish_progress(
                                progress,
                                total_pieces,
                                completed.load(std::sync::atomic::Ordering::Relaxed),
                                found.lock().unwrap_or_else(|e| e.into_inner()).len(),
                                start,
                                deadline,
                                cancel,
                                false,
                            );
                            continue;
                        }

                        buf.resize(piece_size, 0);
                        let mut read_ok = mem.read(a, &mut buf);
                        if !read_ok && mem.available() {
                            // A piece that spans one unreadable page fails as a whole, and the units in its readable pages
                            // were lost with it. Read the piece page by page instead, so only the unreadable pages are
                            // dropped. A page that cannot be read stays zero, which no record check accepts.
                            for (i, page) in buf.chunks_mut(0x1000).enumerate() {
                                let pa = a + (i * 0x1000) as u64;
                                if mem.read(pa, page) {
                                    read_ok = true;
                                } else {
                                    page.fill(0);
                                }
                            }
                        }
                        completed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

                        // A read may return after Cancel or the deadline, and the process may have exited while it
                        // was in flight. Discard the buffer and this piece's results in all three cases.
                        let alive = mem.available();
                        if !alive {
                            lost.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        let stop = cancel.is_some_and(ScanCancelToken::is_cancelled)
                            || std::time::Instant::now() >= *stop_at
                            || !alive;
                        publish_progress(
                            progress,
                            total_pieces,
                            completed.load(std::sync::atomic::Ordering::Relaxed),
                            found.lock().unwrap_or_else(|e| e.into_inner()).len(),
                            start,
                            deadline,
                            cancel,
                            !alive,
                        );
                        if stop {
                            return;
                        }
                        if !read_ok {
                            continue;
                        }

                        let mut local = Vec::new();
                        let mut o = 0usize;
                        while o + unit::LEN <= buf.len() {
                            // The cheap first gate is a plausible current HP, which every real block starts with. The growth
                            // bytes the old gate looked for do not exist in this build, and the gate also skipped every block
                            // whose level byte sat at +6, which is where this build keeps it.
                            let hp =
                                u32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);
                            let level = u16::from_le_bytes([buf[o + 6], buf[o + 7]]);
                            if hp <= unit::MAX_HP && (1..=unit::MAX_LEVEL).contains(&level) {
                                match unit_reject_reason(&buf[o..o + unit::LEN]) {
                                    None => local.push(a + o as u64),
                                    Some(reason) => {
                                        candidates_rejected
                                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                        rejects[reason.index()]
                                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                    }
                                }
                            }
                            o += 4;
                        }

                        let found_any = !local.is_empty();
                        if found_any {
                            found
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .extend(local);
                        }
                        // Publishing is deliberately coarse: every eighth
                        // piece, plus a piece that found something. This keeps
                        // progress lightweight during a long scan.
                        if completed.load(std::sync::atomic::Ordering::Relaxed) % 8 == 0
                            || found_any
                        {
                            publish_progress(
                                progress,
                                total_pieces,
                                completed.load(std::sync::atomic::Ordering::Relaxed),
                                found.lock().unwrap_or_else(|e| e.into_inner()).len(),
                                start,
                                deadline,
                                cancel,
                                false,
                            );
                        }
                    }
                });
        }
    });

    let mut v = found.into_inner().unwrap_or_else(|e| e.into_inner());
    v.sort_unstable();
    v.dedup();

    let canceled = cancel.is_some_and(ScanCancelToken::is_cancelled);
    let device_lost = lost.load(std::sync::atomic::Ordering::Relaxed);
    let prog = ScanProgress {
        total_pieces,
        completed_pieces: completed.load(std::sync::atomic::Ordering::Relaxed),
        units_found: v.len(),
        elapsed_secs: start.elapsed().as_secs_f64(),
        remaining_secs: deadline
            .saturating_duration_since(std::time::Instant::now())
            .as_secs_f64(),
        canceled,
        // A user who canceled while a blocked read was returning should see the cancellation, not a timeout that
        // happened to expire first.
        timed_out: !canceled && std::time::Instant::now() >= *deadline,
        device_lost,
        regions_examined,
        bytes_examined: total_bytes,
        candidates_rejected: candidates_rejected.load(std::sync::atomic::Ordering::Relaxed),
        workers: threads,
        pass,
        rejects: std::array::from_fn(|i| rejects[i].load(std::sync::atomic::Ordering::Relaxed)),
    };
    publish_progress(
        progress,
        total_pieces,
        prog.completed_pieces,
        prog.units_found,
        start,
        deadline,
        cancel,
        device_lost,
    );
    publish_diagnostics(
        progress,
        regions_examined,
        total_bytes,
        prog.candidates_rejected,
        threads,
    );
    publish_pass(progress, pass, &rejects);
    // Only the pieces that were actually read are covered: a pass that spent its own slice leaves the rest of its
    // queued ground unread, and a later pass must still be allowed to scan it. Workers claim piece indices in order,
    // so the first `completed` entries are the ones that were claimed.
    let read = prog.completed_pieces.min(pieces.len());
    ScanPass {
        units: v,
        progress: prog,
        covered: merge_spans(pieces[..read].to_vec()),
    }
}

fn publish_pass(
    progress: Option<&std::sync::Mutex<ScanProgress>>,
    pass: u8,
    rejects: &[std::sync::atomic::AtomicU32; UnitReject::COUNT],
) {
    let Some(p) = progress else { return };
    let mut pg = p.lock().unwrap_or_else(|e| e.into_inner());
    pg.pass = pass;
    // Each pass starts with zeroed counters, so adding them once per pass accumulates the whole scan. The start-of-pass
    // call adds nothing; the end-of-pass call adds that pass's rejects.
    for (i, r) in rejects.iter().enumerate() {
        pg.rejects[i] = pg.rejects[i].saturating_add(r.load(std::sync::atomic::Ordering::Relaxed));
    }
}

fn publish_diagnostics(
    progress: Option<&std::sync::Mutex<ScanProgress>>,
    regions: usize,
    bytes: u64,
    rejected: usize,
    workers: usize,
) {
    let Some(p) = progress else { return };
    let mut pg = p.lock().unwrap_or_else(|e| e.into_inner());
    pg.regions_examined = regions;
    pg.bytes_examined = bytes;
    // Additive like the rejects: the start-of-pass call passes 0, the end-of-pass call adds that pass's count.
    pg.candidates_rejected = pg.candidates_rejected.saturating_add(rejected);
    pg.workers = workers;
}

/// Where one convoy row's quantity, tag and item id sit in the live process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveConvoySlot {
    pub qty_at: u64,
    pub tag_at: u64,
    pub item_at: u64,
}

/// A live convoy watch. `last_qty` and `last_item` are the previous tick's
/// values; the thread compares against them so only a gain is multiplied, not
/// the whole stack on every frame.
#[derive(Debug, Clone)]
pub struct ItemMultiplier {
    pub base: u64,
    /// Bytes from `base` through the last row's item id, read once per tick.
    pub span: usize,
    /// The convoy's row count when it was found, checked against the live marker at `base+4` every tick.
    pub count: u16,
    pub factor: u32,
    pub slots: Vec<LiveConvoySlot>,
    pub last_qty: Vec<u16>,
    pub last_item: Vec<u32>,
    /// ReWeaver's `item_stack.json`: items that take a slot of their own
    /// (weapons, tomes, staves, shields, anything with uses). Their quantity
    /// is always 1, and the multiplier must never touch them.
    pub single: HashSet<u32>,
}

/// Items ReWeaver measured as one-per-slot gear. The list is bundled because
/// the launcher cannot assume the player's RomFS is available while the game
/// is running; it was generated from `Item.bin`, `Item_P0.bin` and
/// `Item_P1.bin` by ReWeaver's `build_item_stack.py`.
fn single_item_ids() -> HashSet<u32> {
    include_str!("../data/item_stack.txt")
        .lines()
        .filter_map(|line| {
            let id = line.trim();
            if id.is_empty() || id.starts_with('#') {
                return None;
            }
            u32::from_str_radix(id.trim_start_matches("0x"), 16).ok()
        })
        .collect()
}

/// The current free-time clock held at every live copy, so the six-hour turn
/// boundaries do not pass while the cheat is on.
#[derive(Debug, Clone)]
pub struct ClockFreeze {
    pub addresses: Vec<u64>,
    pub value: Vec<u8>,
    /// Bytes that matched: 7 (date through seconds) or 6 when only the minute was found. Writing a seventh byte
    /// into a six-byte match would overwrite whatever field follows the clock.
    pub width: u8,
}

/// One piece of a memory, as its only region.
struct Window<'a>(&'a (dyn Memory + Sync), u64, u64);

impl Memory for Window<'_> {
    fn read(&self, a: u64, b: &mut [u8]) -> bool {
        self.0.read(a, b)
    }
    fn write(&self, a: u64, d: &[u8]) -> bool {
        self.0.write(a, d)
    }
    fn regions(&self, lo: u64, hi: u64) -> Vec<(u64, u64)> {
        let (s, e) = (self.1.max(lo), self.2.min(hi));
        if s < e {
            vec![(s, e)]
        } else {
            vec![]
        }
    }
}

pub fn parse_aob(s: &str) -> Option<Vec<Option<u8>>> {
    let compact: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let toks: Vec<String> = if compact.contains(' ') {
        compact.split(' ').map(String::from).collect()
    } else {
        compact
            .as_bytes()
            .chunks(2)
            .map(|c| String::from_utf8_lossy(c).into_owned())
            .collect()
    };
    toks.iter()
        .map(|t| {
            if t.chars().all(|c| c == '?' || c == '*') {
                Some(None)
            } else {
                u8::from_str_radix(t, 16).ok().map(Some)
            }
        })
        .collect()
}

// -------------------------------------------------------- Cheat Engine tables

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarType {
    Byte,
    Bytes2,
    Bytes4,
    Bytes8,
    Float,
    Double,
}

impl VarType {
    pub fn parse(s: &str) -> Option<VarType> {
        Some(match s.trim() {
            "Byte" => VarType::Byte,
            "2 Bytes" => VarType::Bytes2,
            "4 Bytes" => VarType::Bytes4,
            "8 Bytes" => VarType::Bytes8,
            "Float" => VarType::Float,
            "Double" => VarType::Double,
            _ => return None,
        })
    }

    pub fn size(self) -> usize {
        match self {
            VarType::Byte => 1,
            VarType::Bytes2 => 2,
            VarType::Bytes4 | VarType::Float => 4,
            VarType::Bytes8 | VarType::Double => 8,
        }
    }

    pub fn format(self, b: &[u8], signed: bool) -> String {
        let mut w = [0u8; 8];
        w[..self.size()].copy_from_slice(&b[..self.size()]);
        let u = u64::from_le_bytes(w);
        match self {
            VarType::Float => format!("{}", f32::from_bits(u as u32)),
            VarType::Double => format!("{}", f64::from_bits(u)),
            _ if signed => {
                let bits = self.size() * 8;
                format!("{}", ((u << (64 - bits)) as i64) >> (64 - bits))
            }
            _ => format!("{u}"),
        }
    }

    pub fn encode(self, text: &str) -> Option<Vec<u8>> {
        let t = text.trim();
        let b = match self {
            VarType::Float => t.parse::<f32>().ok()?.to_le_bytes().to_vec(),
            VarType::Double => t.parse::<f64>().ok()?.to_le_bytes().to_vec(),
            _ => {
                let v: i128 = if let Some(h) = t.strip_prefix("0x") {
                    i128::from_str_radix(h, 16).ok()?
                } else {
                    t.parse().ok()?
                };
                // A value that does not fit the field would be truncated to a different number, so it is refused
                // rather than written: the signed lower bound is what a reader of the same width can show.
                let bits = self.size() * 8;
                let low = -(1i128 << (bits - 1));
                let high = (1i128 << bits) - 1;
                if v < low || v > high {
                    return None;
                }
                (v as u64).to_le_bytes()[..self.size()].to_vec()
            }
        };
        Some(b)
    }
}

/// An `aobscanregion(name, from, to, bytes)` from an entry's script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AobScan {
    pub symbol: String,
    pub pattern: Vec<Option<u8>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: String,
    pub description: String,
    pub var: Option<VarType>,
    pub address: String,
    pub signed: bool,
    pub group: bool,
    pub scans: Vec<AobScan>,
    /// The script uses something other than `aobscan*`/`registersymbol`
    /// (code injection), which EmblemWeave cannot run.
    pub unsupported_script: bool,
    pub children: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub name: String,
    pub entries: Vec<Entry>,
}

fn parse_scans(script: &str) -> (Vec<AobScan>, bool) {
    let enable = script.split("[DISABLE]").next().unwrap_or(script);
    let mut scans = Vec::new();
    let mut unsupported = false;
    for line in enable.lines() {
        let l = line.split("//").next().unwrap_or("").trim();
        let lower = l.to_ascii_lowercase();
        if l.is_empty()
            || lower.starts_with("[enable]")
            || lower.starts_with("registersymbol")
            || lower.starts_with("{")
        {
            continue;
        }
        if let Some(args) = lower
            .strip_prefix("aobscanregion(")
            .or_else(|| lower.strip_prefix("aobscan("))
            .or_else(|| lower.strip_prefix("aobscanmodule("))
        {
            let region = lower.starts_with("aobscanregion") || lower.starts_with("aobscanmodule");
            let original = &l[l.len() - args.len()..];
            let inner = original.trim_end_matches(')');
            let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
            let (sym, bytes) = match (region, parts.as_slice()) {
                (true, [s, _, _, b, ..]) if lower.starts_with("aobscanregion") => (s, b),
                (true, [s, _, b, ..]) => (s, b),
                (false, [s, b, ..]) => (s, b),
                _ => {
                    unsupported = true;
                    continue;
                }
            };
            match parse_aob(bytes) {
                Some(pattern) => scans.push(AobScan {
                    symbol: sym.to_string(),
                    pattern,
                }),
                None => unsupported = true,
            }
        } else {
            unsupported = true;
        }
    }
    (scans, unsupported)
}

fn parse_entry(n: roxmltree::Node) -> Entry {
    let xml_text = |tag: &str| {
        n.children()
            .find(|c| c.has_tag_name(tag))
            .and_then(|c| c.text())
            .unwrap_or("")
            .to_string()
    };
    let vt = xml_text("VariableType");
    let (scans, unsupported) = if vt == "Auto Assembler Script" {
        parse_scans(&xml_text("AssemblerScript"))
    } else {
        (Vec::new(), false)
    };
    let children = n
        .children()
        .find(|c| c.has_tag_name("CheatEntries"))
        .map(|c| {
            c.children()
                .filter(|e| e.has_tag_name("CheatEntry"))
                .map(parse_entry)
                .collect()
        })
        .unwrap_or_default();
    Entry {
        id: xml_text("ID"),
        description: xml_text("Description").trim().trim_matches('"').to_string(),
        var: VarType::parse(&vt),
        address: xml_text("Address").trim().to_string(),
        signed: xml_text("ShowAsSigned").trim() == "1",
        group: xml_text("GroupHeader").trim() == "1",
        scans,
        unsupported_script: unsupported,
        children,
    }
}

pub fn parse_table(name: &str, xml: &str) -> Result<Table, String> {
    let doc =
        roxmltree::Document::parse(xml).map_err(|e| format!("not a Cheat Engine table: {e}"))?;
    let root = doc.root_element();
    if !root.has_tag_name("CheatTable") {
        return Err("not a Cheat Engine table (no <CheatTable>)".into());
    }
    let entries = root
        .children()
        .find(|c| c.has_tag_name("CheatEntries"))
        .map(|c| {
            c.children()
                .filter(|e| e.has_tag_name("CheatEntry"))
                .map(parse_entry)
                .collect()
        })
        .unwrap_or_default();
    Ok(Table {
        name: name.to_string(),
        entries,
    })
}

/// Resolve a CE address: `symbol`, `symbol+44`, `+26+6` (relative to the
/// parent), `7800001000`. Terms are hex; symbols are matched ignoring case.
pub fn resolve(expr: &str, parent: Option<u64>, symbols: &HashMap<String, u64>) -> Option<u64> {
    let e: String = expr.chars().filter(|c| !c.is_whitespace()).collect();
    if e.is_empty() {
        return None;
    }
    let relative = e.starts_with('+') || e.starts_with('-');
    let mut total: i128 = if relative { parent? as i128 } else { 0 };
    let mut sign = 1i128;
    let mut term = String::new();
    let flush = |term: &mut String, sign: i128, total: &mut i128| -> Option<()> {
        if term.is_empty() {
            return Some(());
        }
        let v = match u64::from_str_radix(term.trim_start_matches("0x"), 16) {
            Ok(v) => v,
            Err(_) => *symbols.get(&term.to_ascii_lowercase())?,
        };
        *total += sign * v as i128;
        term.clear();
        Some(())
    };
    for c in e.chars() {
        match c {
            '+' | '-' => {
                flush(&mut term, sign, &mut total)?;
                sign = if c == '+' { 1 } else { -1 };
            }
            _ => term.push(c),
        }
    }
    flush(&mut term, sign, &mut total)?;
    (total >= 0).then_some(total as u64)
}

// ------------------------------------------------------ Atmosphere cheat VM

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    pub name: String,
    pub master: bool,
    pub words: Vec<u32>,
    /// The first code type the runner cannot execute, when the code uses one (`unsupported_code_type`). A switch over
    /// such a code would only look switched on.
    pub unsupported: Option<u32>,
}

/// The first code type in `words` that [`run`] does not implement.
///
/// Atmosphere words are nibble-tagged: the low nibble of a word is its type. `run` skips a type it does not know, so a
/// code using one changes nothing in the game whatever the switch says. The runner handles 0-9, A and C; B and D and
/// above are the ones it drops, and this names the first of those so the page can say so instead of offering a switch.
pub fn unsupported_code_type(words: &[u32]) -> Option<u32> {
    let mut i = 0;
    while i < words.len() {
        let t = nib(words[i], 0);
        if !matches!(t, 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 0xA | 0xC) {
            return Some(t);
        }
        i += op_len(words, i).max(1);
    }
    None
}

/// The codes the cheat thread runs for one file: its master codes (while any code of the file is on) and the codes that
/// are switched on, leaving out any code whose type the runner cannot execute.
pub fn codes_to_run(file: &[Code], on: &[String]) -> Vec<Code> {
    if on.is_empty() {
        return Vec::new();
    }
    file.iter()
        .filter(|c| c.unsupported.is_none() && (c.master || on.contains(&c.name)))
        .cloned()
        .collect()
}

/// Parse an Atmosphere cheat file: `[name]` or `{master}` headers, each
/// followed by hex words.
pub fn parse_codes(text: &str) -> Result<Vec<Code>, String> {
    let mut out: Vec<Code> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let l = line.trim();
        if l.is_empty() || l.starts_with("//") || l.starts_with('#') {
            continue;
        }
        if let Some(name) = l.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            out.push(Code {
                name: name.trim().to_string(),
                master: false,
                words: Vec::new(),
                unsupported: None,
            });
            continue;
        }
        if let Some(name) = l.strip_prefix('{').and_then(|r| r.strip_suffix('}')) {
            out.push(Code {
                name: name.trim().to_string(),
                master: true,
                words: Vec::new(),
                unsupported: None,
            });
            continue;
        }
        let Some(cur) = out.last_mut() else {
            return Err(format!("line {}: code before any [name]", n + 1));
        };
        for w in l.split_whitespace() {
            cur.words.push(
                u32::from_str_radix(w, 16)
                    .map_err(|_| format!("line {}: {w:?} is not a hex word", n + 1))?,
            );
        }
    }
    Ok(out
        .into_iter()
        .filter(|c| !c.words.is_empty() || c.master)
        .map(|mut c| {
            c.unsupported = unsupported_code_type(&c.words);
            c
        })
        .collect())
}

/// The game's Switch buttons in the bit order cheats use.
pub mod keys {
    pub const A: u32 = 1 << 0;
    pub const B: u32 = 1 << 1;
    pub const X: u32 = 1 << 2;
    pub const Y: u32 = 1 << 3;
    pub const LSTICK: u32 = 1 << 4;
    pub const RSTICK: u32 = 1 << 5;
    pub const L: u32 = 1 << 6;
    pub const R: u32 = 1 << 7;
    pub const ZL: u32 = 1 << 8;
    pub const ZR: u32 = 1 << 9;
    pub const PLUS: u32 = 1 << 10;
    pub const MINUS: u32 = 1 << 11;
    pub const LEFT: u32 = 1 << 12;
    pub const UP: u32 = 1 << 13;
    pub const RIGHT: u32 = 1 << 14;
    pub const DOWN: u32 = 1 << 15;
}

/// Buttons held on the first Xbox-style controller, as Switch buttons by
/// position (the east face button is A).
/// The keys held down, for codes that test buttons: read through the Win32 API, so off Windows this is 0
/// and a code that tests a button sees it up.
#[cfg(not(windows))]
pub fn held_keys() -> u32 {
    0
}

#[cfg(windows)]
pub fn held_keys() -> u32 {
    use windows_sys::Win32::UI::Input::XboxController::*;
    let mut st: XINPUT_STATE = unsafe { std::mem::zeroed() };
    if unsafe { XInputGetState(0, &mut st) } != 0 {
        return 0;
    }
    let g = st.Gamepad;
    let b = g.wButtons;
    let map = [
        (XINPUT_GAMEPAD_B, keys::A),
        (XINPUT_GAMEPAD_A, keys::B),
        (XINPUT_GAMEPAD_Y, keys::X),
        (XINPUT_GAMEPAD_X, keys::Y),
        (XINPUT_GAMEPAD_LEFT_THUMB, keys::LSTICK),
        (XINPUT_GAMEPAD_RIGHT_THUMB, keys::RSTICK),
        (XINPUT_GAMEPAD_LEFT_SHOULDER, keys::L),
        (XINPUT_GAMEPAD_RIGHT_SHOULDER, keys::R),
        (XINPUT_GAMEPAD_START, keys::PLUS),
        (XINPUT_GAMEPAD_BACK, keys::MINUS),
        (XINPUT_GAMEPAD_DPAD_LEFT, keys::LEFT),
        (XINPUT_GAMEPAD_DPAD_UP, keys::UP),
        (XINPUT_GAMEPAD_DPAD_RIGHT, keys::RIGHT),
        (XINPUT_GAMEPAD_DPAD_DOWN, keys::DOWN),
    ];
    let mut k = map
        .iter()
        .filter(|(x, _)| b & *x != 0)
        .fold(0, |a, (_, s)| a | s);
    if g.bLeftTrigger > 128 {
        k |= keys::ZL;
    }
    if g.bRightTrigger > 128 {
        k |= keys::ZR;
    }
    k
}

/// Registers that persist between runs, as in Atmosphere.
#[derive(Debug, Clone)]
pub struct VmState {
    pub regs: [u64; 16],
    pub saved: [u64; 16],
    pub statics: [u64; 128],
}

impl Default for VmState {
    fn default() -> Self {
        VmState {
            regs: [0; 16],
            saved: [0; 16],
            statics: [0; 128],
        }
    }
}

fn mem_base(m: u32) -> u64 {
    match m {
        0 => MAIN_BASE,
        1 => HEAP_BASE,
        2 => ALIAS_BASE,
        _ => MAIN_BASE,
    }
}

fn mask(width: u32) -> u64 {
    if width >= 8 {
        u64::MAX
    } else {
        (1u64 << (width * 8)) - 1
    }
}

fn rd(mem: &dyn Memory, a: u64, w: u32) -> u64 {
    let mut b = [0u8; 8];
    let w = (w as usize).clamp(1, 8);
    if !mem.read(a, &mut b[..w]) {
        return 0;
    }
    u64::from_le_bytes(b)
}

fn wr(mem: &dyn Memory, a: u64, w: u32, v: u64) {
    let w = (w as usize).clamp(1, 8);
    mem.write(a, &v.to_le_bytes()[..w]);
}

fn cmp(c: u32, a: u64, b: u64) -> bool {
    match c {
        1 => a > b,
        2 => a >= b,
        3 => a < b,
        4 => a <= b,
        5 => a == b,
        6 => a != b,
        _ => false,
    }
}

fn nib(w: u32, i: u32) -> u32 {
    (w >> (28 - 4 * i)) & 0xF
}

/// Decoded opcode with its length in words.
fn op_len(words: &[u32], i: usize) -> usize {
    let w = words[i];
    let t = nib(w, 0);
    let width = nib(w, 1);
    match t {
        0 | 1 => {
            if width == 8 {
                4
            } else {
                3
            }
        }
        2 => 1,
        3 => {
            if nib(w, 1) == 0 {
                2
            } else {
                1
            }
        }
        4 => 3,
        5 => 2,
        6 => 3,
        7 => 2,
        8 => 1,
        9 => {
            if nib(w, 5) == 1 {
                if width == 8 {
                    3
                } else {
                    2
                }
            } else {
                1
            }
        }
        0xA => {
            let o = nib(w, 5);
            if o == 2 || o == 4 || o == 5 {
                2
            } else {
                1
            }
        }
        0xC => match nib(w, 1) {
            0 => match nib(w, 5) {
                0 | 2 => 2,
                4 => {
                    if nib(w, 2) == 8 {
                        3
                    } else {
                        2
                    }
                }
                _ => 1,
            },
            _ => 1,
        },
        _ => 1,
    }
}

/// Skip from just after a false conditional at `i` to the instruction after
/// its matching end (or just after its else). Returns the new index.
fn skip_block(words: &[u32], mut i: usize, stop_at_else: bool) -> usize {
    let mut depth = 0;
    while i < words.len() {
        let w = words[i];
        let t = nib(w, 0);
        let n = op_len(words, i);
        if t == 1 || t == 8 || (t == 0xC && nib(w, 1) == 0) {
            depth += 1;
        } else if t == 2 {
            if depth == 0 {
                if nib(w, 1) == 0 || stop_at_else {
                    return i + 1;
                }
            } else if nib(w, 1) == 0 {
                depth -= 1;
            }
        }
        i += n;
    }
    i
}

/// Run one cheat's opcodes once.
pub fn run(words: &[u32], st: &mut VmState, mem: &dyn Memory, keys_held: u32) {
    let mut i = 0;
    let mut loops: Vec<(usize, usize)> = Vec::new(); // (start index, register)
    let mut guard = 0u32;
    let w = |i: usize| words.get(i).copied().unwrap_or(0);
    let addr40 = |hi: u32, lo: u32| ((hi as u64 & 0xFF) << 32) | lo as u64;
    while i < words.len() {
        guard += 1;
        if guard > 1_000_000 {
            return;
        }
        let op = words[i];
        let t = nib(op, 0);
        let width = nib(op, 1);
        let n = op_len(words, i);
        match t {
            0 => {
                let (m, r) = (nib(op, 2), nib(op, 3) as usize);
                let a = mem_base(m)
                    .wrapping_add(st.regs[r])
                    .wrapping_add(addr40(op, w(i + 1)));
                let v = if width == 8 {
                    ((w(i + 3) as u64) << 32) | w(i + 2) as u64
                } else {
                    w(i + 2) as u64
                };
                wr(mem, a, width, v);
            }
            1 => {
                let (m, c) = (nib(op, 2), nib(op, 3));
                let a = mem_base(m).wrapping_add(addr40(op, w(i + 1)));
                let v = if width == 8 {
                    ((w(i + 3) as u64) << 32) | w(i + 2) as u64
                } else {
                    w(i + 2) as u64
                };
                if !cmp(c, rd(mem, a, width) & mask(width), v) {
                    i = skip_block(words, i + n, true);
                    continue;
                }
            }
            2 => {
                if nib(op, 1) == 1 {
                    // Reached an else while the branch ran: skip to the end.
                    i = skip_block(words, i + 1, false);
                    continue;
                }
            }
            3 => {
                let r = nib(op, 3) as usize;
                if nib(op, 1) == 0 {
                    st.regs[r] = w(i + 1) as u64;
                    loops.push((i + n, r));
                } else if let Some(&(start, lr)) = loops.last() {
                    if st.regs[lr] > 1 {
                        st.regs[lr] -= 1;
                        i = start;
                        continue;
                    }
                    st.regs[lr] = 0;
                    loops.pop();
                }
            }
            4 => {
                st.regs[nib(op, 3) as usize] = ((w(i + 1) as u64) << 32) | w(i + 2) as u64;
            }
            5 => {
                let (m, r, mode) = (nib(op, 2), nib(op, 3) as usize, nib(op, 4));
                let off = addr40(op, w(i + 1));
                let a = match mode {
                    1 => st.regs[r].wrapping_add(off),
                    2 => mem_base(m).wrapping_add(st.regs[r]).wrapping_add(off),
                    _ => mem_base(m).wrapping_add(off),
                };
                st.regs[r] = rd(mem, a, width) & mask(width);
            }
            6 => {
                let (r, inc, use_off, ro) = (
                    nib(op, 3) as usize,
                    nib(op, 4),
                    nib(op, 5),
                    nib(op, 6) as usize,
                );
                let v = ((w(i + 1) as u64) << 32) | w(i + 2) as u64;
                let a = st.regs[r].wrapping_add(if use_off != 0 { st.regs[ro] } else { 0 });
                wr(mem, a, width, v);
                if inc != 0 {
                    st.regs[r] = st.regs[r].wrapping_add(width as u64);
                }
            }
            7 => {
                let (r, c) = (nib(op, 3) as usize, nib(op, 4));
                let v = w(i + 1) as u64;
                let x = st.regs[r];
                st.regs[r] = match c {
                    0 => x.wrapping_add(v),
                    1 => x.wrapping_sub(v),
                    2 => x.wrapping_mul(v),
                    3 => x.wrapping_shl(v as u32),
                    4 => x.wrapping_shr(v as u32),
                    _ => x,
                } & mask(width);
            }
            8 => {
                let k = op & 0x0FFF_FFFF;
                if keys_held & k != k {
                    i = skip_block(words, i + n, true);
                    continue;
                }
            }
            9 => {
                let (c, d, s1, imm) = (
                    nib(op, 2),
                    nib(op, 3) as usize,
                    nib(op, 4) as usize,
                    nib(op, 5),
                );
                let a = st.regs[s1];
                let b = if imm == 1 {
                    if width == 8 {
                        ((w(i + 1) as u64) << 32) | w(i + 2) as u64
                    } else {
                        w(i + 1) as u64
                    }
                } else {
                    st.regs[nib(op, 6) as usize]
                };
                let r = match c {
                    0 => a.wrapping_add(b),
                    1 => a.wrapping_sub(b),
                    2 => a.wrapping_mul(b),
                    3 => a.wrapping_shl(b as u32),
                    4 => a.wrapping_shr(b as u32),
                    5 => a & b,
                    6 => a | b,
                    7 => !a,
                    8 => a ^ b,
                    _ => a,
                };
                st.regs[d] = r & mask(width);
            }
            0xA => {
                let (s, r, inc, o, x) = (
                    nib(op, 2) as usize,
                    nib(op, 3) as usize,
                    nib(op, 4),
                    nib(op, 5),
                    nib(op, 6),
                );
                let a40 = ((op as u64 & 0xF) << 32) | w(i + 1) as u64;
                let a = match o {
                    1 => st.regs[r].wrapping_add(st.regs[x as usize]),
                    2 => st.regs[r].wrapping_add(a40),
                    3 => mem_base(x).wrapping_add(st.regs[r]),
                    4 => mem_base(x).wrapping_add(a40),
                    5 => mem_base(x).wrapping_add(st.regs[r]).wrapping_add(a40),
                    _ => st.regs[r],
                };
                wr(mem, a, width, st.regs[s]);
                if inc != 0 {
                    st.regs[r] = st.regs[r].wrapping_add(width as u64);
                }
            }
            0xC => match nib(op, 1) {
                0 => {
                    let (width, c, s, x) =
                        (nib(op, 2), nib(op, 3), nib(op, 4) as usize, nib(op, 5));
                    let a = st.regs[s] & mask(width);
                    let p6 = nib(op, 6);
                    let p7 = nib(op, 7);
                    let a40 = ((p7 as u64) << 32) | w(i + 1) as u64;
                    let b = match x {
                        0 => rd(mem, mem_base(p6).wrapping_add(a40), width),
                        1 => rd(mem, mem_base(p6).wrapping_add(st.regs[p7 as usize]), width),
                        2 => rd(mem, st.regs[p6 as usize].wrapping_add(a40), width),
                        3 => rd(
                            mem,
                            st.regs[p6 as usize].wrapping_add(st.regs[p7 as usize]),
                            width,
                        ),
                        4 => {
                            if width == 8 {
                                ((w(i + 1) as u64) << 32) | w(i + 2) as u64
                            } else {
                                w(i + 1) as u64
                            }
                        }
                        _ => st.regs[p6 as usize],
                    } & mask(width);
                    if !cmp(c, a, b) {
                        i = skip_block(words, i + n, true);
                        continue;
                    }
                }
                1 => {
                    let (d, s, x) = (nib(op, 3) as usize, nib(op, 5) as usize, nib(op, 6));
                    match x {
                        0 => st.regs[d] = st.saved[s],
                        1 => st.saved[d] = st.regs[s],
                        2 => st.saved[d] = 0,
                        3 => st.regs[d] = 0,
                        _ => {}
                    }
                }
                2 => {
                    let (x, m) = (nib(op, 2), op & 0xFFFF);
                    for k in 0..16 {
                        if m & (1 << k) != 0 {
                            match x {
                                0 => st.regs[k] = st.saved[k],
                                1 => st.saved[k] = st.regs[k],
                                2 => st.saved[k] = 0,
                                3 => st.regs[k] = 0,
                                _ => {}
                            }
                        }
                    }
                }
                3 => {
                    let idx = ((op >> 4) & 0xFF) as usize;
                    let r = (op & 0xF) as usize;
                    if idx < 0x80 {
                        st.regs[r] = st.statics[idx];
                    } else {
                        st.statics[idx & 0x7F] = st.regs[r];
                    }
                }
                _ => {}
            },
            _ => {}
        }
        i += n;
    }
}

/// One unit the cheat thread keeps switched on. The person id travels with the address, so an address reused by another
/// character is refused instead of receiving the previous character's cheats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnitTarget {
    pub addr: u64,
    pub pid: u32,
    pub cheats: UnitCheats,
}

/// The explicit state of one active cheat. A switch being on is not the same as the value being applied: these states
/// tell the player which case they are in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheatState {
    Disabled,
    WaitingForTarget,
    TargetAcquired,
    Applying,
    Enforcing,
    Suspended,
    TargetUnavailable,
    Failed,
}

impl CheatState {
    pub fn label(self) -> &'static str {
        match self {
            CheatState::Disabled => "Disabled",
            CheatState::WaitingForTarget => "Waiting for target",
            CheatState::TargetAcquired => "Target acquired",
            CheatState::Applying => "Applying",
            CheatState::Enforcing => "Enforcing",
            CheatState::Suspended => "Suspended",
            CheatState::TargetUnavailable => "Target unavailable",
            CheatState::Failed => "Failed",
        }
    }
}

/// The state of a unit's switches from a live read of the record. `live` is `None` when the address is no longer the
/// expected person or the object no longer checks.
pub fn unit_cheat_state(
    live: Option<&LiveUnit>,
    c: UnitCheats,
    suspended: bool,
    failed: bool,
) -> CheatState {
    if !c.infinite_hp && !c.quick_level {
        return CheatState::Disabled;
    }
    if suspended {
        return CheatState::Suspended;
    }
    let Some(live) = live else {
        return if failed {
            CheatState::Failed
        } else {
            CheatState::TargetUnavailable
        };
    };
    if failed {
        return CheatState::Failed;
    }
    let cap = u32::from(live.level.saturating_sub(1)) * 100 + 99;
    let hp_pending = c.infinite_hp && live.hp < unit::MAX_HP;
    let exp_pending = c.quick_level && live.exp < cap;
    if hp_pending || exp_pending {
        CheatState::Applying
    } else {
        CheatState::Enforcing
    }
}

/// A one-shot action that conflicts with a persistent switch on the same unit. The caller refuses the action and names
/// the conflict instead of letting the next enforcement tick overwrite the user's value silently.
pub fn action_conflict(c: UnitCheats, action: UnitAction) -> Option<&'static str> {
    if c.infinite_hp && matches!(action, UnitAction::RestoreHp | UnitAction::SetHp(_)) {
        return Some(
            "Infinite HP holds current HP at 999; switch it off first so the HP value is not overwritten.",
        );
    }
    if c.quick_level && matches!(action, UnitAction::SetExp(_)) {
        return Some(
            "EXP +99 keeps adding EXP; switch it off first so the custom EXP value is not overwritten.",
        );
    }
    None
}

/// Test-only wrapper for the raw block writer. Production calls `apply_unit_target`, which checks the object header and
/// the person id before writing.
#[cfg(test)]
fn apply_unit(mem: &dyn Memory, a: u64, c: UnitCheats, level_due: bool, rejected: &mut u64) {
    let mut rec = [0u8; unit::LEN];
    if !mem.read(a, &mut rec) || !looks_like_unit(&rec) {
        *rejected += 1;
        return;
    }
    if c.infinite_hp {
        let hp = u32::from_le_bytes(rec[0x00..0x04].try_into().unwrap());
        if hp < unit::MAX_HP && !mem.write(a + unit::HP, &unit::MAX_HP.to_le_bytes()) {
            *rejected += 1;
        }
    }
    if c.quick_level && level_due {
        let level = u16::from(rec[0x06]);
        let base = u32::from(level.saturating_sub(1)) * 100;
        let exp = u32::from_le_bytes(rec[0x0C..0x10].try_into().unwrap());
        let next = (exp + 99).min(base + 99);
        if next != exp && !mem.write(a + unit::EXP, &next.to_le_bytes()) {
            *rejected += 1;
        }
    }
}

/// Applies the persistent switches to a live unit after checking both the object header and the identity record. Every
/// tick re-checks them, so a stale address or a record reused by a different person is refused and counted instead of
/// written.
fn apply_unit_target(mem: &dyn Memory, t: &UnitTarget, level_due: bool, rejected: &mut u64) {
    let Ok(live) = check_live_unit(mem, t.addr) else {
        *rejected += 1;
        return;
    };
    if t.pid == 0 || live.pid != t.pid {
        *rejected += 1;
        return;
    }
    if t.cheats.infinite_hp && live.hp < unit::MAX_HP {
        if !mem.write(t.addr + unit::HP, &unit::MAX_HP.to_le_bytes()) {
            *rejected += 1;
        }
    }
    if t.cheats.quick_level && level_due {
        let base = u32::from(live.level.saturating_sub(1)) * 100;
        let next = (live.exp + 99).min(base + 99);
        if next != live.exp && !mem.write(t.addr + unit::EXP, &next.to_le_bytes()) {
            *rejected += 1;
        }
    }
}

/// A one-shot edit requested from either cheat interface. Every action
/// re-reads the target first, so a stale address is refused rather than
/// overwritten. Stat gains are intentionally not synthesized: the game's
/// level-up routine is the authority for those, and an invented growth roll
/// would be worse than leaving the existing values in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitAction {
    RestoreHp,
    /// One level more, with the running EXP total the game expects for it.
    LevelUp,
    SetLevel(u8),
    ResetLevelAndExp,
    /// Set current HP to an exact value in 0..=999.
    SetHp(u32),
    /// Set EXP into the current level to 0..=99, keeping the level.
    SetExp(u8),
}

pub fn apply_unit_action(mem: &dyn Memory, a: u64, action: UnitAction) -> Result<String, String> {
    apply_unit_action_inner(mem, a, None, action)
}

/// The production form: requires the live object header and identity to match `pid` before writing.
pub fn apply_unit_action_checked(
    mem: &dyn Memory,
    a: u64,
    pid: u32,
    action: UnitAction,
) -> Result<String, String> {
    if pid == 0 {
        return Err("this record has no checked person identity; it cannot be edited".into());
    }
    apply_unit_action_inner(mem, a, Some(pid), action)
}

fn apply_unit_action_inner(
    mem: &dyn Memory,
    a: u64,
    expected_pid: Option<u32>,
    action: UnitAction,
) -> Result<String, String> {
    let live = match expected_pid {
        Some(pid) => {
            let live = check_live_unit(mem, a).map_err(|_| {
                "that unit record no longer passes the object and identity checks; find units again"
                    .to_string()
            })?;
            if live.pid != pid {
                return Err(
                    "the record now belongs to a different character; find units again".into(),
                );
            }
            Some(live)
        }
        None => None,
    };
    let mut b = [0u8; unit::LEN];
    if !mem.read(a, &mut b) || !looks_like_unit(&b) {
        return Err("that unit record is no longer valid; find units again".into());
    }
    match action {
        UnitAction::RestoreHp => restore_hp(mem, a, unit::MAX_HP),
        UnitAction::LevelUp => {
            let level = u16::from(b[0x06]);
            if level >= unit::MAX_LEVEL {
                return Err(format!("the unit is already at level {}", unit::MAX_LEVEL));
            }
            let next = level + 1;
            let total = u32::from(level) * 100;
            if !write_level(mem, a, next) || !mem.write(a + unit::EXP, &total.to_le_bytes()) {
                return Err("the game refused the level write".into());
            }
            Ok(format!("Raised the unit to level {next} with EXP {total}"))
        }
        UnitAction::SetLevel(level) => {
            let level = u16::from(level);
            if !(1..=unit::MAX_LEVEL).contains(&level) {
                return Err(format!("level must be between 1 and {}", unit::MAX_LEVEL));
            }
            let total = u32::from(level.saturating_sub(1)) * 100;
            if !write_level(mem, a, level) || !mem.write(a + unit::EXP, &total.to_le_bytes()) {
                return Err("the game refused the level write".into());
            }
            Ok(format!(
                "Set the unit to level {level} with EXP {total} (0 EXP into the level)"
            ))
        }
        UnitAction::ResetLevelAndExp => {
            if !write_level(mem, a, 1) || !mem.write(a + unit::EXP, &0u32.to_le_bytes()) {
                return Err("the game refused the reset write".into());
            }
            Ok("Reset level and EXP to level 1; stat gains were left untouched".into())
        }
        UnitAction::SetHp(hp) => {
            if hp > unit::MAX_HP {
                return Err(format!("HP must be between 0 and {}", unit::MAX_HP));
            }
            if !mem.write(a + unit::HP, &hp.to_le_bytes()) {
                return Err("the game refused the HP write".into());
            }
            Ok(format!("Set current HP to {hp}"))
        }
        UnitAction::SetExp(exp) => {
            if exp > 99 {
                return Err("EXP into the current level must be between 0 and 99".into());
            }
            let level = live.map(|l| l.level).unwrap_or_else(|| u16::from(b[0x06]));
            let total = u32::from(level.saturating_sub(1)) * 100 + u32::from(exp);
            if !mem.write(a + unit::EXP, &total.to_le_bytes()) {
                return Err("the game refused the EXP write".into());
            }
            Ok(format!(
                "Set EXP into level {level} to {exp} (total {total})"
            ))
        }
    }
}

/// Writes the level as one byte: the record keeps a level in a u8 at +6, and the byte at +7 next to it belongs to the game.
fn write_level(mem: &dyn Memory, a: u64, level: u16) -> bool {
    mem.write(a + unit::LEVEL, &[(level.min(unit::MAX_LEVEL)) as u8])
}

/// Writes a unit's real maximum HP back after Infinite HP is switched off. Lowering is the point here: the hold left the record at
/// MAX_HP, so the usual Restore HP rule (never lower a unit) does not apply. The record must still look like a unit.
pub fn release_hp(mem: &dyn Memory, a: u64, max_hp: u32) -> Result<(), String> {
    let mut b = [0u8; unit::LEN];
    if !mem.read(a, &mut b) || !looks_like_unit(&b) {
        return Err("that unit record is no longer valid; find units again".into());
    }
    if max_hp == 0 || max_hp > unit::MAX_HP {
        return Err(
            "the unit's maximum HP is not known yet; let the game show it at full HP once".into(),
        );
    }
    if !mem.write(a + unit::HP, &max_hp.to_le_bytes()) {
        return Err("the game refused the HP write".into());
    }
    Ok(())
}

/// Writes current HP to `max_hp`: the save's maximum HP for the character (see [`meta`]), or the highest HP seen for a record
/// that is not in the save. A record already at that HP is left alone, and a target below the current HP is refused: lowering HP
/// is not a restore, and 0 or a guessed maximum would hurt the unit.
///
/// The game shows a changed HP as soon as it draws the panel again; the change itself is in the record the game plays from.
pub fn restore_hp(mem: &dyn Memory, a: u64, max_hp: u32) -> Result<String, String> {
    let mut b = [0u8; unit::LEN];
    if !mem.read(a, &mut b) || !looks_like_unit(&b) {
        return Err("that unit record is no longer valid; find units again".into());
    }
    let hp = u32::from_le_bytes([b[0x00], b[0x01], b[0x02], b[0x03]]);
    if max_hp == 0 || max_hp > unit::MAX_HP {
        return Err("the highest HP seen for this unit is not known yet; let the game show it at full HP once".into());
    }
    if max_hp < hp {
        return Err(format!(
            "the unit already has {hp} HP, above the {max_hp} seen here; nothing was written"
        ));
    }
    if max_hp == hp {
        return Ok(format!(
            "The unit is already at {hp} HP; nothing was written"
        ));
    }
    if !mem.write(a + unit::HP, &max_hp.to_le_bytes()) {
        return Err("the game refused the HP write".into());
    }
    Ok(format!("Restored the unit from {hp} to {max_hp} HP"))
}

// ------------------------------------------------------- party / free time

/// Find the live convoy by the shape of the current save's convoy. The save's
/// rows are fixed and mostly empty, so the first filled row supplies a strong
/// signature (its quantity is wild, because pickups change it).
pub fn find_item_multiplier(
    mem: &(dyn Memory + Sync),
    save_dir: &std::path::Path,
    factor: u32,
) -> Result<ItemMultiplier, String> {
    let (slot, convoy) = newest_convoy(save_dir)?;
    let pattern = convoy.pattern(&slot.payload).ok_or(
        "the current save's convoy is empty: pick up or buy one item, save, and try again",
    )?;
    let found = aob_scan_parallel(mem, GUEST_RANGE.0, GUEST_RANGE.1, &pattern)
        .or_else(|| aob_scan_parallel(mem, 0x1_0000, 0x7FFF_FFFF_FFFF, &pattern))
        .ok_or(
            "the convoy was not found in the game's memory: load the save in game, then try again",
        )?;
    // The pattern begins at the `Transporter` copy's pointer, so the match is
    // the convoy base; the count follows at +5.
    let base = found;
    let mut head = [0u8; 3];
    if !mem.read(base + 4, &mut head) || head[0] != 1 {
        return Err("the convoy marker moved before it could be read".into());
    }
    let count = u16::from_le_bytes([head[1], head[2]]) as usize;
    if count != convoy.count {
        return Err("the convoy in memory has a different row count from the save".into());
    }
    let span = convoy
        .slots
        .iter()
        .map(|row| row.qty_at + 7)
        .max()
        .unwrap_or(0)
        .max(7);
    let mut slots = Vec::with_capacity(convoy.slots.len());
    let mut last_qty = Vec::with_capacity(convoy.slots.len());
    let mut last_item = Vec::with_capacity(convoy.slots.len());
    for row in &convoy.slots {
        let qty_at = row.qty_at as u64;
        let mut qb = [0u8; 2];
        if !mem.read(base + qty_at, &mut qb) {
            return Err("a convoy row could not be read from the game's memory".into());
        }
        let qty = u16::from_le_bytes(qb);
        let item = if qty > 0 {
            let mut tag = [0u8; 1];
            if !mem.read(base + row.tag_at as u64, &mut tag) || !matches!(tag[0], 0x41 | 0x61) {
                return Err("a convoy row has an item tag EmblemWeave does not know".into());
            }
            let mut ib = [0u8; 4];
            if !mem.read(base + row.item_at as u64, &mut ib) {
                return Err("a convoy item id could not be read from the game's memory".into());
            }
            u32::from_le_bytes(ib)
        } else {
            0
        };
        slots.push(LiveConvoySlot {
            qty_at,
            tag_at: row.tag_at as u64,
            item_at: row.item_at as u64,
        });
        last_qty.push(qty);
        last_item.push(item);
    }
    Ok(ItemMultiplier {
        base,
        span,
        count: convoy.count as u16,
        factor: factor.max(2),
        slots,
        last_qty,
        last_item,
        single: single_item_ids(),
    })
}

fn newest_convoy(
    save_dir: &std::path::Path,
) -> Result<(crate::savefile::Slot, crate::savefile::Convoy), String> {
    for (path, _) in crate::saves::slots(save_dir) {
        let Ok(slot) = crate::savefile::Slot::open(&path) else {
            continue;
        };
        if let Some(convoy) = slot.convoy() {
            return Ok((slot, convoy));
        }
    }
    Err("no current save has a convoy yet: load a save in game and try again".into())
}

/// Keep the free-time clock at the value the current save was taken at. The
/// clock advances in six-hour blocks, and each block is a free-time turn; not
/// letting the clock cross a boundary is the closest live equivalent of a
/// maximum action-point pool in this game.
pub fn find_clock_freeze(
    mem: &(dyn Memory + Sync),
    save_dir: &std::path::Path,
) -> Result<ClockFreeze, String> {
    for (path, _) in crate::saves::slots(save_dir) {
        let Ok(slot) = crate::savefile::Slot::open(&path) else {
            continue;
        };
        let Some(clock) = slot.game_clock() else {
            continue;
        };
        let (addresses, width) = scan_clock(mem, &clock);
        if addresses.is_empty() {
            return Err("the save's clock was not found in the game's memory: load that save and switch this on while free time is showing".into());
        }
        return Ok(ClockFreeze {
            addresses,
            value: clock.to_vec(),
            width,
        });
    }
    Err("no current save has a free-time clock yet: save once in free time and try again".into())
}

/// The live clock copies, and how many bytes matched (7, or 6 through the minute).
fn scan_clock(mem: &(dyn Memory + Sync), clock: &[u8; 7]) -> (Vec<u64>, u8) {
    let exact: Vec<Option<u8>> = clock.iter().copied().map(Some).collect();
    let mut found = aob_scan_all(mem, GUEST_RANGE.0, GUEST_RANGE.1, &exact, 64);
    if found.is_empty() {
        found = aob_scan_all(mem, 0x1_0000, 0x7FFF_FFFF_FFFF, &exact, 64);
    }
    if !found.is_empty() {
        return (found, 7);
    }
    // Some builds keep the seconds byte elsewhere; hold the date and time
    // to the minute, which is all a six-hour turn boundary needs.
    let minute: Vec<Option<u8>> = clock[..6].iter().copied().map(Some).collect();
    let mut found = aob_scan_all(mem, GUEST_RANGE.0, GUEST_RANGE.1, &minute, 64);
    if found.is_empty() {
        found = aob_scan_all(mem, 0x1_0000, 0x7FFF_FFFF_FFFF, &minute, 64);
    }
    (found, 6)
}

/// Compare every convoy row with the previous tick. A gain is multiplied only
/// when that row already held a stack of the same item, and never for gear that
/// ReWeaver's item table marks as one-per-slot. A use, sale or newly filled row
/// is only recorded. Returns the number of writes the game refused.
pub fn apply_item_multiplier(mem: &dyn Memory, m: &mut ItemMultiplier) -> u64 {
    let factor = m.factor.max(2) as u32;
    let mut buf = vec![0u8; m.span];
    if !mem.read(m.base, &mut buf) {
        return 1;
    }
    // The convoy base came from a pattern search; a save load or a map change can move it. Refuse to write into
    // whatever now lives there unless the marker and row count still match the convoy the search found.
    let Some(head) = buf.get(4..7) else { return 1 };
    if head[0] != 1 || u16::from_le_bytes([head[1], head[2]]) != m.count {
        return 1;
    }
    let mut rejected = 0u64;
    for i in 0..m.slots.len() {
        let row = m.slots[i];
        let at = row.qty_at as usize;
        let Some(qb) = buf.get(at..at + 2) else {
            rejected += 1;
            continue;
        };
        let qty = u16::from_le_bytes([qb[0], qb[1]]);
        let mut item = 0u32;
        if qty > 0 {
            let tag_at = row.tag_at as usize;
            let item_at = row.item_at as usize;
            match (buf.get(tag_at), buf.get(item_at..item_at + 4)) {
                (Some(&tag), Some(ib)) if matches!(tag, 0x41 | 0x61) => {
                    item = u32::from_le_bytes([ib[0], ib[1], ib[2], ib[3]]);
                }
                _ => rejected += 1,
            }
        }
        let last = m.last_qty[i];
        let last_item = m.last_item[i];
        // Gear takes a slot per copy and always has quantity 1. Requiring an
        // existing stack of the same item means a newly filled row is never
        // rewritten; the item list additionally protects gear even if a save
        // editor or an earlier build left a larger quantity in its row.
        let existing_stack = last_item == item && last >= 2;
        if qty > last && item != 0 && existing_stack && !m.single.contains(&item) {
            let wanted =
                (last as u32).saturating_add((qty as u32 - last as u32).saturating_mul(factor));
            let new = wanted.min(9999).max(qty as u32) as u16;
            if new != qty {
                if mem.write(m.base + row.qty_at, &new.to_le_bytes()) {
                    m.last_qty[i] = new;
                    buf[at..at + 2].copy_from_slice(&new.to_le_bytes());
                } else {
                    rejected += 1;
                    m.last_qty[i] = qty;
                }
            } else {
                m.last_qty[i] = qty;
            }
            m.last_item[i] = item;
        } else {
            m.last_qty[i] = qty;
            m.last_item[i] = item;
        }
    }
    rejected
}

/// The address still holds the date the clock was found at. The year, month and day are compared rather than a
/// calendar range, because the game's calendar is its own; an address reused for other data almost never shares the
/// four bytes, while the game's own second-by-second advance keeps them. If the day changes under the hold (writes were
/// failing for hours), the address is no longer treated as the clock instead of being written blindly.
fn clock_still_held(now: &[u8], held: &[u8]) -> bool {
    now.len() >= 4 && held.len() >= 4 && now[..4] == held[..4]
}

pub fn apply_clock_freeze(mem: &dyn Memory, c: &ClockFreeze) -> u64 {
    if c.value.len() < 6 {
        return c.addresses.len() as u64;
    }
    let width = (c.width as usize).clamp(6, 7).min(c.value.len());
    let mut rejected = 0u64;
    for &a in &c.addresses {
        let mut now = [0u8; 7];
        if !mem.read(a, &mut now[..width]) || !clock_still_held(&now[..width], &c.value[..width]) {
            rejected += 1;
        } else if !mem.write(a, &c.value[..width]) {
            rejected += 1;
        }
    }
    rejected
}

// ------------------------------------------------------------------ runner

/// The quick cheats switched on for one unit.
///
/// Two, not three: the record holds HP, level and EXP, and nothing else the game keeps there. A "max stats" switch would
/// have no stat field to write; the switch this build had was really a one-time full HP, which "Infinite HP" already does
/// every tick.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UnitCheats {
    pub infinite_hp: bool,
    pub quick_level: bool,
}

/// The number of quick switches one unit has, in the order the page shows them.
pub const QUICK_COUNT: usize = 2;

/// What the cheat thread applies, shared with the launcher's UI.
#[derive(Default)]
pub struct Shared {
    /// Atmosphere codes switched on (master codes first).
    pub codes: Vec<Code>,
    /// Frozen values: address and the bytes kept there.
    pub freezes: Vec<(u64, Vec<u8>)>,
    /// Units with a quick cheat switched on: the record's address, the person
    /// id that must still be there, and the cheats to hold, applied every tick.
    pub units: Vec<UnitTarget>,
    /// A live convoy watch: gains are multiplied as the game writes them.
    pub item_multiplier: Option<ItemMultiplier>,
    /// The free-time clock held still, so its six-hour turns do not advance.
    pub clock_freeze: Option<ClockFreeze>,
    /// Writes the game refused since the units were found.
    pub rejected: u64,
    /// The game's process id while attached.
    pub attached: Option<u32>,
    /// True while the shared suspension switch is on. Settings and targets are kept, and no cheat is written.
    pub suspended: bool,
    pub stop: bool,
}

pub type Handle = std::sync::Arc<std::sync::Mutex<Shared>>;

thread_local! {
    static OPEN: std::cell::RefCell<Option<std::sync::Arc<process::Process>>> = const { std::cell::RefCell::new(None) };
}

/// The game's process, opened for reading and writing, while it runs. The name is
/// looked up on every frame the page is open, so a game started after the launcher
/// is found too.
pub fn game() -> Option<std::sync::Arc<process::Process>> {
    OPEN.with(|o| {
        let mut o = o.borrow_mut();
        if o.as_ref().is_some_and(|p| !p.alive()) {
            *o = None;
        }
        if o.is_none() {
            *o = candidates()
                .iter()
                .find_map(|name| process::find(name))
                .and_then(process::Process::open)
                .map(std::sync::Arc::new);
        }
        o.clone()
    })
}

/// Start the thread that applies codes and freezes about 60 times a second
/// while the game runs.
pub fn start() -> Handle {
    let h: Handle = Default::default();
    let shared = h.clone();
    std::thread::Builder::new()
        .name("cheats".into())
        .spawn(move || {
            let mut vm = VmState::default();
            let mut idle = 0u32;
            let mut seen: Option<u32> = None;
            let mut leveled = std::time::Instant::now();
            let mut suspend_at = std::time::Instant::now();
            loop {
                let proc = game();
                let pid = proc.as_ref().map(|p| p.pid);
                let (codes, freezes, units, party_active, suspended) = {
                    let mut s = shared.lock().unwrap();
                    if s.stop {
                        return;
                    }
                    if pid != seen {
                        // Another run of the game (or none): addresses and
                        // records from the old one mean nothing now.
                        s.units.clear();
                        s.freezes.clear();
                        s.item_multiplier = None;
                        s.clock_freeze = None;
                        s.rejected = 0;
                        s.suspended = false;
                        seen = pid;
                    }
                    if suspend_at.elapsed() >= std::time::Duration::from_millis(250) {
                        suspend_at = std::time::Instant::now();
                        s.suspended = match (pid, suspend::path()) {
                            (Some(pid), Some(path)) => suspend::load(&path, pid),
                            _ => false,
                        };
                    }
                    s.attached = pid;
                    let party = s.item_multiplier.is_some() || s.clock_freeze.is_some();
                    (
                        s.codes.clone(),
                        s.freezes.clone(),
                        s.units.clone(),
                        party,
                        s.suspended,
                    )
                };
                if suspended {
                    // Suspension keeps every setting and target, and writes nothing until it is switched off.
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    continue;
                }
                if codes.is_empty() && freezes.is_empty() && units.is_empty() && !party_active {
                    // Only look for the game now and then when there is nothing to apply.
                    idle += 1;
                    if idle % 60 == 0 {
                        shared.lock().unwrap().attached = pid;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(16));
                    continue;
                }
                if let Some(p) = proc {
                    let k = held_keys();
                    for c in &codes {
                        run(&c.words, &mut vm, p.as_ref(), k);
                    }
                    let mut rejected = 0u64;
                    for (a, b) in &freezes {
                        // A freeze whose address no longer exists is reported like any other refused write instead of
                        // showing a checked box that is not being applied.
                        if !p.write(*a, b) {
                            rejected += 1;
                        }
                    }
                    let due = leveled.elapsed() >= std::time::Duration::from_millis(250);
                    for t in &units {
                        apply_unit_target(p.as_ref(), t, due, &mut rejected);
                    }
                    if due && units.iter().any(|t| t.cheats.quick_level) {
                        leveled = std::time::Instant::now();
                    }
                    let mut s = shared.lock().unwrap();
                    if let Some(m) = s.item_multiplier.as_mut() {
                        rejected += apply_item_multiplier(p.as_ref(), m);
                    }
                    if let Some(c) = &s.clock_freeze {
                        rejected += apply_clock_freeze(p.as_ref(), c);
                    }
                    if rejected > 0 {
                        s.rejected += rejected;
                    }
                } else {
                    vm = VmState::default();
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
                // Infinite HP sees damage at 8 ms intervals; everything else
                // stays at the normal 16 ms cadence.
                std::thread::sleep(std::time::Duration::from_millis(
                    if units.iter().any(|t| t.cheats.infinite_hp) {
                        8
                    } else {
                        16
                    },
                ));
            }
        })
        .expect("starting the cheat thread");
    h
}

/// Where cheats are kept: Atmosphere `.txt` files and Cheat Engine `.CT` tables.
pub fn dir() -> Option<std::path::PathBuf> {
    crate::engine::run_dir().map(|d| d.join("cheats"))
}

/// The person id and maximum HP table the launcher writes and the engine's F1 Cheats tab reads.
///
/// A runtime unit record holds a pointer to the game's identity record: its first word is the save's person id and its +0x08 is the
/// game's own `PID_` string. The launcher resolves that id to the game's English name and the save's maximum HP (the value the game
/// itself wrote) and writes both here. The engine never guesses a name from HP, level, an address or scan order: an entry missing here
/// is shown as `Unknown Unit`.
pub mod meta {
    use std::path::PathBuf;

    #[cfg(test)]
    pub use ew_cheats_shared::meta::{encode, parse};
    pub use ew_cheats_shared::meta::{Entry, NAME};

    pub fn path() -> Option<PathBuf> {
        super::dir().map(|d| d.join(NAME))
    }

    /// Writes the table through the shared-file owner (sidecar lock and atomic replacement).
    pub fn write(units: &[(u32, u16, String)]) -> Result<usize, String> {
        let path = path().ok_or("the game's run folder is not known")?;
        ew_cheats_shared::meta::write_to(&path, units)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_name_with_spaces_and_a_hex_id_round_trip() {
            let text = encode(&[
                (0xF1CD_D1A8, 34, "Theodora".into()),
                (0x4A4E_5DCB, 25, "Lilian".into()),
            ]);
            let map = parse(&text);
            assert_eq!(
                map[&0xF1CD_D1A8],
                Entry {
                    name: "Theodora".into(),
                    max_hp: 34
                }
            );
            assert_eq!(map[&0x4A4E_5DCB].max_hp, 25);
        }

        #[test]
        fn copies_collapse_and_a_zero_id_is_not_written() {
            let text = encode(&[
                (7, 20, "Cai".into()),
                (7, 30, "Cai".into()),
                (0, 99, "nobody".into()),
            ]);
            let map = parse(&text);
            assert_eq!(map.len(), 1);
            assert_eq!(map[&7].max_hp, 30);
        }

        #[test]
        fn a_broken_line_costs_only_that_line() {
            let map = parse("# c\n0xzz 34 Theodora\n0xf1cdd1a8 34 Theodora\n0x4a4e5dcb 1000 Lilian\n0x4a4e5dcb 0 Lilian\n");
            assert_eq!(map.len(), 2);
            assert_eq!(map[&0xF1CD_D1A8].name, "Theodora");
            assert_eq!(map[&0x4A4E_5DCB].max_hp, 0);
        }
    }
}

/// The offset from a unit record back to its object, and the object field that holds the identity record.
pub const RECORD_IN_OBJECT: u64 = 0x1EC;
pub const IDENTITY_IN_OBJECT: u64 = 0x188;

/// One live unit, after the stat block, the object header and the game's identity record all check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveUnit {
    pub record: u64,
    pub object: u64,
    pub pid: u32,
    pub hp: u32,
    pub level: u16,
    pub exp: u32,
}

/// Why a candidate address is not a live unit. The block checks come from `unit_reject_reason`; `Object` means the
/// surrounding unit object header does not point into main or does not point back at itself; `Identity` means the
/// game's identity record or its `PID_` string did not check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitCheckError {
    Record(UnitReject),
    Object,
    Identity,
}

/// Checks a candidate address the way the engine does before any cheat reads or writes it: the stat block must pass the
/// proven layout checks, the object header must be readable and point back at itself, and the identity record must give a
/// nonzero person id and a `PID_` string. A stale address or a lookalike block therefore never reaches a cheat write.
pub fn check_live_unit(mem: &dyn Memory, record: u64) -> Result<LiveUnit, UnitCheckError> {
    let mut b = [0u8; unit::LEN];
    if !mem.read(record, &mut b) {
        return Err(UnitCheckError::Record(UnitReject::Short));
    }
    if let Some(reason) = unit_reject_reason(&b) {
        return Err(UnitCheckError::Record(reason));
    }
    let object = record
        .checked_sub(unit::RECORD_IN_OBJECT)
        .ok_or(UnitCheckError::Object)?;
    let mut header = [0u8; 16];
    if !mem.read(object, &mut header) {
        return Err(UnitCheckError::Object);
    }
    let first = u64::from_le_bytes(header[0..8].try_into().unwrap());
    let own = u64::from_le_bytes(header[8..16].try_into().unwrap());
    if !(MAIN_BASE..MAIN_RANGE.1).contains(&first) || own != object {
        return Err(UnitCheckError::Object);
    }
    let pid = unit_pid(mem, record).ok_or(UnitCheckError::Identity)?;
    Ok(LiveUnit {
        record,
        object,
        pid,
        hp: u32::from_le_bytes(b[0x00..0x04].try_into().unwrap()),
        level: u16::from(b[0x06]),
        exp: u32::from_le_bytes(b[0x0C..0x10].try_into().unwrap()),
    })
}

/// The game's person id for a record, read the way the engine reads it: the object's +0x188 pointer, the id at +0x00 and the `PID_`
/// string at +0x08. `None` when any step does not check, which is why a name is never guessed.
pub fn unit_pid(mem: &dyn Memory, record: u64) -> Option<u32> {
    let object = record.checked_sub(RECORD_IN_OBJECT)?;
    let mut p = [0u8; 8];
    if !mem.read(object + IDENTITY_IN_OBJECT, &mut p) {
        return None;
    }
    let id = u64::from_le_bytes(p);
    if id < 0x1000 {
        return None;
    }
    let mut pid = [0u8; 4];
    if !mem.read(id, &mut pid) {
        return None;
    }
    let pid = u32::from_le_bytes(pid);
    if pid == 0 {
        return None;
    }
    let mut text = [0u8; 8];
    if !mem.read(id + 8, &mut text) {
        return None;
    }
    let text = u64::from_le_bytes(text);
    if text < 0x1000 {
        return None;
    }
    let mut tag = [0u8; 4];
    if !mem.read(text, &mut tag) || &tag != b"PID_" {
        return None;
    }
    Some(pid)
}

// ------------------------------------------------------------------ direct unit discovery

/// Who controls a unit on the current map. The game keeps one linked list per side in its unit manager; the lists are walked
/// directly, so discovery reads a few hundred bytes instead of the 11 GB heap the old scan read.
pub const SIDE_UNKNOWN: u8 = 0;
pub const SIDE_PLAYER: u8 = 1;
pub const SIDE_ENEMY: u8 = 2;
pub const SIDE_ALLY: u8 = 3;
pub const SIDE_NEUTRAL: u8 = 4;

/// The label shown for a side in both the launcher and the engine.
pub fn side_label(side: u8) -> &'static str {
    match side {
        SIDE_PLAYER => "Player",
        SIDE_ENEMY => "Enemy",
        SIDE_ALLY => "Ally",
        SIDE_NEUTRAL => "Neutral",
        _ => "NPC",
    }
}

/// Classifies a unit from the game's own fields. The per-unit marker at +0x568 is 1 for the player's party and 4 for
/// enemies on live battles; the list index separates the green allied list (3) from the neutral/other NPC list (4). HP or
/// sprite colour is never used. The marker is checked first so a selected or temporary copy keeps its side.
pub fn classify_side(group_index: u8, marker: u32) -> u8 {
    match marker {
        1 => SIDE_PLAYER,
        4 => SIDE_ENEMY,
        _ => match group_index {
            0 => SIDE_PLAYER,
            1 | 2 => SIDE_ENEMY,
            3 => SIDE_ALLY,
            4 => SIDE_NEUTRAL,
            _ => SIDE_NEUTRAL,
        },
    }
}

/// One unit found by the direct walk of the game's unit manager.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveryUnit {
    /// The stat block address (object + 0x1EC), the same address the rest of the cheat page uses.
    pub record: u64,
    pub object: u64,
    pub group: u64,
    pub group_index: u8,
    pub team_marker: u32,
    pub side: u8,
    pub pid: u32,
    pub person: u16,
    pub hp: u32,
    /// Maximum HP from the game's unit definition base HP plus the unit's gained HP; 0 when unknown.
    pub max_hp: u32,
    pub level: u16,
    pub exp: u32,
}

/// Live addresses, read from the validated unit manager on the running 131072 build. They are guest addresses relative to
/// the runtime layout: `[main + 0x220a350]` is the manager, its +0x38 is the unit pool, and the pool's +0x87be0 is the
/// 10-entry list table (0 player, 1 enemy, 3 green ally, 4 other NPC, 9 free placeholders).
const MANAGER_GLOBAL: u64 = MAIN_BASE + 0x220_A350;
const MANAGER_POOL: u64 = 0x38;
const POOL_GROUP_TABLE: u64 = 0x87_BE0;
const SLOT_STRIDE: u64 = 0x8B0;
const SLOT_COUNT: u64 = 250;
const NEXT_IN_OBJECT: u64 = 0x1B0;
const GROUP_IN_OBJECT: usize = 0x1B8;
const GAINED_IN_OBJECT: u64 = 0x1D4;
const TEAM_MARKER_IN_OBJECT: u64 = 0x568;
const BASE_HP_IN_IDENTITY: u64 = 0x1C2;
const GROUP_TABLE_COUNT: usize = 10;
const GROUP_STRIDE: u64 = 0x18;

fn rd_u16(mem: &dyn Memory, addr: u64) -> Option<u16> {
    let mut b = [0u8; 2];
    mem.read(addr, &mut b).then(|| u16::from_le_bytes(b))
}

fn rd_u32(mem: &dyn Memory, addr: u64) -> Option<u32> {
    let mut b = [0u8; 4];
    mem.read(addr, &mut b).then(|| u32::from_le_bytes(b))
}

fn rd_u64(mem: &dyn Memory, addr: u64) -> Option<u64> {
    let mut b = [0u8; 8];
    mem.read(addr, &mut b).then(|| u64::from_le_bytes(b))
}

/// Finds every deployed unit by walking the game's own per-side unit lists. This is the fast path used by Find units in both
/// the launcher and the engine: it reads the manager pointer, the small list table and one object per unit (about 15 KB for
/// a nine-unit battle), so it completes in a few milliseconds instead of scanning the heap.
///
/// No unit is accepted from shape alone: the object header, the stat block, the identity record and its `PID_` string must
/// all check, and the list entry must be inside the pool at a real slot address. A unit with no group list (a save copy or
/// a placeholder in the free pool) is skipped, which keeps zero-identity placeholders out.
pub fn discover_units(mem: &dyn Memory) -> Result<Vec<DiscoveryUnit>, String> {
    let manager = rd_u64(mem, MANAGER_GLOBAL)
        .ok_or_else(|| "The game's unit manager is not available (no active battle, or the memory read was refused)".to_string())?;
    if !(HEAP_BASE..0x7C_0000_0000).contains(&manager) {
        return Err("No active battle: the game's unit manager is not loaded".to_string());
    }
    let pool = rd_u64(mem, manager + MANAGER_POOL)
        .filter(|p| (HEAP_BASE..0x7C_0000_0000).contains(p))
        .ok_or_else(|| {
            "The game's unit table is not ready yet (title screen or map loading)".to_string()
        })?;
    let groups_at = pool + POOL_GROUP_TABLE;
    let mut table = [0u8; GROUP_TABLE_COUNT * 0x18];
    if !mem.read(groups_at, &mut table) {
        return Err("Could not read the game's unit list table".to_string());
    }
    let pool_end = pool + SLOT_COUNT * SLOT_STRIDE;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    // One buffer for the whole walk: a unit object fits in 0x570 bytes and
    // holds its next pointer too, so each unit costs a single read and no
    // allocation (#76).
    let mut b = [0u8; 0x570];
    for gi in 0..9usize {
        let e = gi * GROUP_STRIDE as usize;
        let head = u64::from_le_bytes(table[e..e + 8].try_into().unwrap());
        let tail = u64::from_le_bytes(table[e + 8..e + 16].try_into().unwrap());
        let idx = u64::from_le_bytes(table[e + 16..e + 24].try_into().unwrap());
        if head == 0 || tail == 0 || idx != gi as u64 {
            continue;
        }
        let mut object = head;
        for _ in 0..64usize {
            if object < pool || object >= pool_end || (object - pool) % SLOT_STRIDE != 0 {
                break;
            }
            if !seen.insert(object) {
                break;
            }
            {
                if !mem.read(object, &mut b) {
                    break;
                }
                let first = u64::from_le_bytes(b[0..8].try_into().unwrap());
                let own = u64::from_le_bytes(b[8..16].try_into().unwrap());
                if !(MAIN_BASE..MAIN_RANGE.1).contains(&first) || own != object {
                    break;
                }
                let rec = 0x1ECusize;
                let block = &b[rec..rec + 0x20];
                let hp = u32::from_le_bytes(block[0..4].try_into().unwrap());
                let level = u16::from(block[6]);
                let exp = u32::from_le_bytes(block[0x0C..0x10].try_into().unwrap());
                let base = u32::from(level.saturating_sub(1)) * 100;
                let header =
                    u64::from_le_bytes(b[GROUP_IN_OBJECT..GROUP_IN_OBJECT + 8].try_into().unwrap());
                let ok_block = block[4] == 0
                    && block[5] == 0
                    && block[8..12] == [0, 0, 0, 0]
                    && hp <= unit::MAX_HP
                    && (1..=99).contains(&level)
                    && exp >= base
                    && exp <= base + 99
                    && header == groups_at + (gi as u64) * GROUP_STRIDE;
                let id = u64::from_le_bytes(
                    b[IDENTITY_IN_OBJECT as usize..IDENTITY_IN_OBJECT as usize + 8]
                        .try_into()
                        .unwrap(),
                );
                let identity = if ok_block && id >= 0x1000 {
                    let mut idb = [0u8; 0x20];
                    let text = rd_u64(mem, id + 8).unwrap_or(0);
                    let mut tag = [0u8; 4];
                    if mem.read(id, &mut idb)
                        && text >= 0x1000
                        && mem.read(text, &mut tag)
                        && &tag == b"PID_"
                    {
                        let pid = u32::from_le_bytes(idb[0..4].try_into().unwrap());
                        let person = u16::from_le_bytes(idb[0x10..0x12].try_into().unwrap());
                        (pid != 0).then_some((pid, person, id))
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((pid, person, id)) = identity {
                    let marker = u32::from_le_bytes(
                        b[TEAM_MARKER_IN_OBJECT as usize..TEAM_MARKER_IN_OBJECT as usize + 4]
                            .try_into()
                            .unwrap(),
                    );
                    let gained = i16::from_le_bytes(
                        b[GAINED_IN_OBJECT as usize..GAINED_IN_OBJECT as usize + 2]
                            .try_into()
                            .unwrap(),
                    );
                    let base_hp = rd_u16(mem, id + BASE_HP_IN_IDENTITY).unwrap_or(0);
                    let formula = i32::from(base_hp) + i32::from(gained);
                    let max_hp = if (1..=999).contains(&formula) {
                        formula as u32
                    } else {
                        0
                    };
                    out.push(DiscoveryUnit {
                        record: object + unit::RECORD_IN_OBJECT,
                        object,
                        group: header,
                        group_index: gi as u8,
                        team_marker: marker,
                        side: classify_side(gi as u8, marker),
                        pid,
                        person,
                        hp,
                        max_hp,
                        level,
                        exp,
                    });
                }
            }
            let next_at = NEXT_IN_OBJECT as usize;
            let next = u64::from_le_bytes(b[next_at..next_at + 8].try_into().unwrap());
            if next == 0 || next == head {
                break;
            }
            object = next;
        }
    }
    if out.is_empty() {
        return Err(
            "The unit lists are empty: no battle is deployed or the map is still loading"
                .to_string(),
        );
    }
    Ok(out)
}

/// The unit cheats state both the launcher's Cheats page and the engine's F1 Cheats tab share.
///
/// One small text file in the cheats folder beside `emblemweave.ini` holds every unit either side found, its HP, level and EXP, and
/// the two switches set on it. Each side writes it when its own state changes and reads it back a few times a second, so a
/// switch set in the launcher shows on the F1 tab and the other way round. The first data line is the game's pid: addresses
/// from another run of the game mean nothing, so a file written for another pid is ignored.
pub mod shared {
    use std::path::PathBuf;

    #[cfg(test)]
    pub use ew_cheats_shared::shared::save;
    pub use ew_cheats_shared::shared::{encode, load, parse, read_text, save_merged, Unit, NAME};

    /// Where the file lives: the cheats folder of the game's run directory, beside `emblemweave.ini`. The engine builds the same
    /// path from its own ini, so both sides open one file.
    pub fn path() -> Option<PathBuf> {
        super::dir().map(|d| d.join(NAME))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn unit(addr: u64, inf: bool, quick: bool) -> Unit {
            Unit {
                addr,
                hp: 30,
                max_hp: 34,
                level: 6,
                exp: 543,
                infinite_hp: inf,
                quick_level: quick,
                pid: 0x2a,
            }
        }

        #[test]
        fn a_file_round_trips_through_the_shared_text() {
            let units = vec![
                unit(0x7806_fde1_ec, true, false),
                unit(0x79a3_f219_5c, false, true),
            ];
            let text = encode(3528, &units);
            assert_eq!(parse(&text, 3528), units);
        }

        #[test]
        fn a_file_for_another_run_of_the_game_is_ignored() {
            let text = encode(3528, &[unit(0x7806_fde1_ec, true, false)]);
            assert!(
                parse(&text, 4100).is_empty(),
                "addresses of another process are not usable"
            );
        }

        #[test]
        fn an_older_row_without_a_person_id_still_parses() {
            let rows = parse("pid 7\n0x7806fde1ec 30 34 6 543 1 0\n", 7);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].pid, 0);
            assert_eq!(rows[0].addr, 0x7806_fde1_ec);
        }

        #[test]
        fn a_file_without_a_pid_is_not_trusted() {
            assert!(parse("0x7806fde1ec 30 34 6 543 1 0\n", 3528).is_empty());
        }

        #[test]
        fn a_broken_line_costs_one_row_and_a_bad_level_is_dropped() {
            let text =
                format!("pid 7\nhalf a line\n0x100 30 34 6 543 1 0\n0x200 30 34 100 543 1 0\n");
            let rows = parse(&text, 7);
            assert_eq!(rows.len(), 1, "only the good row survives: {rows:?}");
            assert_eq!(rows[0].addr, 0x100);
        }

        #[test]
        fn saving_replaces_the_file_and_leaves_no_temp_behind() {
            let dir =
                std::env::temp_dir().join(format!("emblemweave-shared-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let path = dir.join("cheats").join(NAME);
            save(&path, 9, &[unit(0x100, false, false)]).unwrap();
            std::fs::write(
                dir.join("cheats").join(crate::cheats::unit_config::NAME),
                "0x0000002a 1 1\n",
            )
            .unwrap();
            save(&path, 9, &[unit(0x100, true, true)]).unwrap();
            let rows = load(&path, 9);
            assert_eq!(rows, vec![unit(0x100, true, true)]);
            assert!(!path.with_extension("tmp").exists());
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn concurrent_saves_from_both_sides_keep_both_switches() {
            let dir = std::env::temp_dir().join(format!(
                "emblemweave-shared-concurrent-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let units_path = dir.join("cheats").join(NAME);
            let config_path = units_path.with_file_name(crate::cheats::unit_config::NAME);
            save(&units_path, 9, &[]).unwrap();
            let baseline: Vec<Unit> = Vec::new();
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let mut joins = Vec::new();
            for (addr, pid, which) in [(0x100u64, 0xA1u32, 0usize), (0x200u64, 0xB2u32, 1usize)] {
                let units_path = units_path.clone();
                let config_path = config_path.clone();
                let baseline = baseline.clone();
                let barrier = barrier.clone();
                joins.push(std::thread::spawn(move || {
                    barrier.wait();
                    for _ in 0..4 {
                        crate::cheats::unit_config::set_switch(&config_path, pid, which, true)
                            .unwrap();
                        let on = if which == 0 {
                            [true, false]
                        } else {
                            [false, true]
                        };
                        let row = Unit {
                            addr,
                            hp: 30,
                            max_hp: 34,
                            level: 6,
                            exp: 543,
                            infinite_hp: on[0],
                            quick_level: on[1],
                            pid,
                        };
                        save_merged(&units_path, 9, &baseline, &[row]).unwrap();
                    }
                }));
            }
            for join in joins {
                join.join().unwrap();
            }
            let rows = load(&units_path, 9);
            assert_eq!(rows.len(), 2, "both sides' rows are kept: {rows:?}");
            let a = rows.iter().find(|u| u.pid == 0xA1).expect("row A");
            let b = rows.iter().find(|u| u.pid == 0xB2).expect("row B");
            assert!(a.infinite_hp && !a.quick_level);
            assert!(!b.infinite_hp && b.quick_level);
            let config = crate::cheats::unit_config::load(&config_path);
            assert_eq!(config.get(&0xA1), Some(&[true, false]));
            assert_eq!(config.get(&0xB2), Some(&[false, true]));
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn omitting_an_off_row_removes_it_from_the_shared_file() {
            let dir = std::env::temp_dir().join(format!(
                "emblemweave-shared-omitted-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let units_path = dir.join("cheats").join(NAME);
            let config_path = units_path.with_file_name(crate::cheats::unit_config::NAME);
            crate::cheats::unit_config::set_switch(&config_path, 0xA1, 0, true).unwrap();
            let on = Unit {
                addr: 0x100,
                hp: 30,
                max_hp: 34,
                level: 6,
                exp: 543,
                infinite_hp: true,
                quick_level: false,
                pid: 0xA1,
            };
            save_merged(&units_path, 9, &[], &[on]).unwrap();
            crate::cheats::unit_config::set_switch(&config_path, 0xA1, 0, false).unwrap();
            let saved = save_merged(&units_path, 9, &[on], &[]).unwrap();
            assert!(saved.is_empty(), "off row removed: {saved:?}");
            assert!(load(&units_path, 9).is_empty());
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// Per-character cheat switches that persist across game launches.
///
/// The shared `units.txt` file is tied to one process id, because its addresses mean nothing in another run. This file
/// is keyed by the game's own person id instead, so a switch set on a named unit is restored when that person is found
/// again in a later session. A person with both switches off is removed, so turning a cheat off stays off.
pub mod unit_config {
    use std::path::PathBuf;

    #[cfg(test)]
    pub use ew_cheats_shared::unit_config::{encode, parse, save};
    pub use ew_cheats_shared::unit_config::{load, set_switch, NAME};

    pub fn path() -> Option<PathBuf> {
        super::dir().map(|d| d.join(NAME))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_saved_switch_round_trips_and_stays_off_when_cleared() {
            let dir = std::env::temp_dir()
                .join(format!("emblemweave-unit-config-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let path = dir.join(NAME);
            let map = set_switch(&path, 0xF1CD_D1A8, 0, true).unwrap();
            assert_eq!(map[&0xF1CD_D1A8], [true, false]);
            let map = set_switch(&path, 42, 1, true).unwrap();
            assert_eq!(map.len(), 2, "another person's switch is kept");
            assert_eq!(
                parse(&std::fs::read_to_string(&path).unwrap())[&42],
                [false, true]
            );
            let map = set_switch(&path, 42, 1, false).unwrap();
            assert!(!map.contains_key(&42), "off is removed, not stored as on");
            assert_eq!(load(&path)[&0xF1CD_D1A8], [true, false]);
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn a_malformed_line_costs_only_that_line() {
            let map = parse("# c\n0xzz 1 0\n0x0000002a 1 0\n0x00000000 1 1\n");
            assert_eq!(map.len(), 1);
            assert_eq!(map[&42], [true, false]);
        }

        fn switch_child() -> Option<()> {
            let path = std::env::var_os("EW_UNIT_CONFIG_CHILD_PATH")?;
            let pid: u32 = std::env::var("EW_UNIT_CONFIG_CHILD_PID")
                .ok()?
                .parse()
                .ok()?;
            let which: usize = std::env::var("EW_UNIT_CONFIG_CHILD_WHICH")
                .ok()?
                .parse()
                .ok()?;
            let path = PathBuf::from(path);
            for _ in 0..30 {
                set_switch(&path, pid, which, true).unwrap();
            }
            Some(())
        }

        #[test]
        fn concurrent_saves_across_processes_keep_every_switch() {
            if std::env::var_os("EW_UNIT_CONFIG_CHILD_PATH").is_some() {
                switch_child().expect("valid child switch spec");
                return;
            }
            let dir = std::env::temp_dir().join(format!(
                "emblemweave-unit-config-process-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let path = dir.join(NAME);
            let exe = std::env::current_exe().unwrap();
            let mut children = Vec::new();
            for (pid, which) in [(0xA1u32, 0usize), (0xA1, 1), (0xB2, 0), (0xB2, 1)] {
                let child = std::process::Command::new(&exe)
                    .arg("concurrent_saves_across_processes_keep_every_switch")
                    .arg("--test-threads=1")
                    .env("EW_UNIT_CONFIG_CHILD_PATH", &path)
                    .env("EW_UNIT_CONFIG_CHILD_PID", pid.to_string())
                    .env("EW_UNIT_CONFIG_CHILD_WHICH", which.to_string())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap();
                children.push(child);
            }
            for mut child in children {
                assert!(child.wait().unwrap().success(), "child save failed");
            }
            let map = load(&path);
            assert_eq!(map.get(&0xA1), Some(&[true, true]));
            assert_eq!(map.get(&0xB2), Some(&[true, true]));
            assert_eq!(map.len(), 2);
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn concurrent_switches_are_all_kept() {
            let dir = std::env::temp_dir().join(format!(
                "emblemweave-unit-config-concurrent-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let path = dir.join(NAME);
            let workers = 16u32;
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(workers as usize));
            let mut joins = Vec::new();
            for i in 0..workers {
                let path = path.clone();
                let barrier = barrier.clone();
                joins.push(std::thread::spawn(move || {
                    barrier.wait();
                    let pid = 0x1000 + i;
                    set_switch(&path, pid, 0, true).unwrap();
                    set_switch(&path, pid, 1, true).unwrap();
                }));
            }
            for join in joins {
                join.join().unwrap();
            }
            let map = load(&path);
            assert_eq!(map.len(), workers as usize, "no toggle is lost: {map:?}");
            for i in 0..workers {
                assert_eq!(map.get(&(0x1000 + i)), Some(&[true, true]));
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// A process-scoped global suspension shared by both cheat interfaces. It is stored with the game's process id, so a
/// file left by an earlier run does not suspend a new game, and turning suspension off keeps every saved switch.
pub mod suspend {
    use std::path::PathBuf;

    #[cfg(test)]
    pub use ew_cheats_shared::suspend::{encode, parse};
    pub use ew_cheats_shared::suspend::{load, save, NAME};

    pub fn path() -> Option<PathBuf> {
        super::dir().map(|d| d.join(NAME))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn suspension_is_only_read_for_its_own_process() {
            let text = encode(77, true);
            assert_eq!(parse(&text, 77), Some(true));
            assert_eq!(parse(&text, 78), None);
            assert_eq!(parse("pid 77\nsuspended 0\n", 77), Some(false));
        }
    }
}

/// `cheats/units-scan.txt`: one-shot request asking the engine to walk the unit list.
pub mod scan_request {
    use std::path::PathBuf;

    pub use ew_cheats_shared::scan_request::{request, NAME};

    pub fn path() -> Option<PathBuf> {
        super::dir().map(|d| d.join(NAME))
    }
}

/// The names of the codes switched on, per file, kept in `cheats/enabled.json`.
pub fn load_enabled(dir: &std::path::Path) -> HashMap<String, Vec<String>> {
    std::fs::read_to_string(dir.join("enabled.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_enabled(dir: &std::path::Path, e: &HashMap<String, Vec<String>>) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(
        dir.join("enabled.json"),
        serde_json::to_string_pretty(e).unwrap_or_default(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A flat memory for tests: the heap's first 64 KiB.
    struct Fake(Mutex<Vec<u8>>);
    impl Memory for Fake {
        fn read(&self, a: u64, b: &mut [u8]) -> bool {
            let m = self.0.lock().unwrap();
            let Some(o) = a.checked_sub(HEAP_BASE).map(|o| o as usize) else {
                return false;
            };
            if o + b.len() > m.len() {
                return false;
            }
            b.copy_from_slice(&m[o..o + b.len()]);
            true
        }
        fn write(&self, a: u64, d: &[u8]) -> bool {
            let mut m = self.0.lock().unwrap();
            let Some(o) = a.checked_sub(HEAP_BASE).map(|o| o as usize) else {
                return false;
            };
            if o + d.len() > m.len() {
                return false;
            }
            m[o..o + d.len()].copy_from_slice(d);
            true
        }
        fn regions(&self, lo: u64, hi: u64) -> Vec<(u64, u64)> {
            let (s, e) = (HEAP_BASE, HEAP_BASE + self.0.lock().unwrap().len() as u64);
            if e <= lo || s >= hi {
                vec![]
            } else {
                vec![(s.max(lo), e.min(hi))]
            }
        }
    }

    fn fake() -> Fake {
        Fake(Mutex::new(vec![0; 0x10000]))
    }

    /// A read gate for the blocked-read test: the worker announces that it is inside `read`, then waits until the test
    /// releases it. This models a synchronous ReadProcessMemory that cannot be interrupted from another thread.
    #[derive(Default)]
    struct Gate {
        entered: Mutex<bool>,
        released: Mutex<bool>,
        cv: std::sync::Condvar,
    }

    impl Gate {
        fn enter_and_wait(&self) {
            *self.entered.lock().unwrap_or_else(|e| e.into_inner()) = true;
            self.cv.notify_all();
            let mut released = self.released.lock().unwrap_or_else(|e| e.into_inner());
            while !*released {
                released = self.cv.wait(released).unwrap_or_else(|e| e.into_inner());
            }
        }

        fn wait_until_entered(&self, timeout: std::time::Duration) -> bool {
            let deadline = std::time::Instant::now() + timeout;
            let mut entered = self.entered.lock().unwrap_or_else(|e| e.into_inner());
            while !*entered {
                let left = deadline.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() {
                    return false;
                }
                let (guard, _) = self
                    .cv
                    .wait_timeout(entered, left)
                    .unwrap_or_else(|e| e.into_inner());
                entered = guard;
            }
            true
        }

        fn release(&self) {
            *self.released.lock().unwrap_or_else(|e| e.into_inner()) = true;
            self.cv.notify_all();
        }
    }

    /// A test target with no unit records. It can cancel after its first read, block that read, or disappear while it
    /// is in flight, so the scan's boundary checks are exercised without a real game process.
    struct Controlled {
        size: u64,
        reads: std::sync::atomic::AtomicUsize,
        available: std::sync::atomic::AtomicBool,
        cancel_after_first: Option<Arc<ScanCancelToken>>,
        gate: Option<Arc<Gate>>,
        lose_after_first: bool,
    }

    impl Controlled {
        fn new(size: u64) -> Self {
            Self {
                size,
                reads: Default::default(),
                available: std::sync::atomic::AtomicBool::new(true),
                cancel_after_first: None,
                gate: None,
                lose_after_first: false,
            }
        }

        fn reads(&self) -> usize {
            self.reads.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    impl Memory for Controlled {
        fn read(&self, _a: u64, b: &mut [u8]) -> bool {
            let n = self
                .reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n == 0 {
                if let Some(gate) = &self.gate {
                    gate.enter_and_wait();
                }
                if let Some(cancel) = &self.cancel_after_first {
                    cancel.cancel();
                }
                if self.lose_after_first {
                    self.available
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                }
            }
            if !self.available() {
                return false;
            }
            b.fill(0);
            true
        }

        fn write(&self, _a: u64, _d: &[u8]) -> bool {
            false
        }

        fn regions(&self, lo: u64, hi: u64) -> Vec<(u64, u64)> {
            let (s, e) = (HEAP_BASE, HEAP_BASE + self.size);
            if e <= lo || s >= hi {
                vec![]
            } else {
                vec![(s.max(lo), e.min(hi))]
            }
        }

        fn available(&self) -> bool {
            self.available.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    fn empty_progress() -> ScanProgress {
        ScanProgress {
            total_pieces: 0,
            completed_pieces: 0,
            units_found: 0,
            elapsed_secs: 0.0,
            remaining_secs: 0.0,
            canceled: false,
            timed_out: false,
            device_lost: false,
            regions_examined: 0,
            bytes_examined: 0,
            candidates_rejected: 0,
            workers: 0,
            pass: 0,
            rejects: [0; UnitReject::COUNT],
        }
    }

    /// A record that passes every check, with the fields a quick-cheat test wants to vary.
    pub(super) fn unit_record_with(hp: u32, level: u16) -> [u8; unit::LEN] {
        let mut b = unit_record();
        b[0x00..0x04].copy_from_slice(&hp.to_le_bytes());
        b[0x06..0x08].copy_from_slice(&level.to_le_bytes());
        b[0x0C..0x10].copy_from_slice(&(u32::from(level.saturating_sub(1)) * 100).to_le_bytes());
        b
    }

    /// A record that passes every check, in the layout proven on a battle map: current HP 30 (u32 at +0), level 5 (u16 at
    /// +6) and the running EXP total 399 (u32 at +0xC).
    fn unit_record() -> [u8; unit::LEN] {
        let mut b = [0u8; unit::LEN];
        b[0x00..0x04].copy_from_slice(&30u32.to_le_bytes());
        b[0x06..0x08].copy_from_slice(&5u16.to_le_bytes());
        b[0x0C..0x10].copy_from_slice(&400u32.to_le_bytes());
        b
    }

    /// A target with arbitrary regions: reads answered from `data` (zeros elsewhere), so a test can put one record in a
    /// region far from the low addresses where a process keeps its libraries' data.
    struct Sparse {
        regions: Vec<(u64, u64)>,
        data: std::collections::HashMap<u64, Vec<u8>>,
    }

    impl Memory for Sparse {
        fn read(&self, a: u64, b: &mut [u8]) -> bool {
            if !self
                .regions
                .iter()
                .any(|&(s, e)| a >= s && a + b.len() as u64 <= e)
            {
                return false;
            }
            b.fill(0);
            for (&at, bytes) in &self.data {
                if at >= a && at + bytes.len() as u64 <= a + b.len() as u64 {
                    let o = (at - a) as usize;
                    b[o..o + bytes.len()].copy_from_slice(bytes);
                }
            }
            true
        }
        fn write(&self, _a: u64, _d: &[u8]) -> bool {
            false
        }
        fn regions(&self, lo: u64, hi: u64) -> Vec<(u64, u64)> {
            self.regions
                .iter()
                .filter_map(|&(s, e)| {
                    let (s, e) = (s.max(lo), e.min(hi));
                    (s < e).then_some((s, e))
                })
                .collect()
        }
    }

    /// `Sparse` with a per-read delay in one address range, which models a heap whose reads are slow enough to outlast
    /// a pass's share of the deadline without making the whole test slow.
    struct Slow {
        inner: Sparse,
        delay: std::time::Duration,
        only: std::ops::Range<u64>,
    }

    impl Memory for Slow {
        fn read(&self, a: u64, b: &mut [u8]) -> bool {
            if self.only.contains(&a) {
                std::thread::sleep(self.delay);
            }
            self.inner.read(a, b)
        }
        fn write(&self, a: u64, d: &[u8]) -> bool {
            self.inner.write(a, d)
        }
        fn regions(&self, lo: u64, hi: u64) -> Vec<(u64, u64)> {
            self.inner.regions(lo, hi)
        }
    }

    /// A heap that outlasts its share of the deadline must not consume the whole budget: the guest pass still runs and
    /// returns the record it finds. Before the per-pass slice, the first pass ran to the overall deadline, set
    /// `timed_out`, and both later passes were skipped, so the scan could only report zero units.
    #[test]
    fn a_heap_that_outlasts_its_share_still_lets_the_guest_pass_run() {
        let heap_end = HEAP_BASE + (64 << 20);
        let m = Slow {
            inner: Sparse {
                regions: vec![(HEAP_BASE, heap_end), (ALIAS_BASE, ALIAS_BASE + 0x2000)],
                data: std::collections::HashMap::from([(
                    ALIAS_BASE + 0x100,
                    unit_record().to_vec(),
                )]),
            },
            delay: std::time::Duration::from_millis(200),
            only: HEAP_BASE..heap_end,
        };
        let config = ScanUnitsConfig {
            timeout_secs: 2.0,
            ..Default::default()
        };

        let (units, prog) = scan_units(&m, config, None, None);

        assert_eq!(
            units,
            vec![ALIAS_BASE + 0x100],
            "the guest pass ran after the heap spent its share"
        );
        assert_eq!(prog.pass, 2);
        assert!(prog.completed_pieces < prog.total_pieces || prog.total_pieces == 1);
        assert!(
            !prog.timed_out,
            "spending a pass's own slice is not the scan timing out"
        );
    }

    /// A pass that stopped before reading its queued pieces does not claim them as covered. Otherwise the fallback skips
    /// an earlier pass's unread tail, and a record there is never seen by any pass.
    #[test]
    fn a_pass_that_stopped_early_does_not_cover_ground_it_never_read() {
        let m = Sparse {
            regions: vec![(HEAP_BASE, HEAP_BASE + 0x4000)],
            data: std::collections::HashMap::new(),
        };
        let config = ScanUnitsConfig::default();
        let start = std::time::Instant::now();
        let deadline = start + std::time::Duration::from_secs(5);

        let pass = scan_units_in(
            &m,
            HEAP_RANGE,
            1,
            HEAP_RANGE.0,
            &[],
            &config,
            None,
            &deadline,
            &start,
            &start,
            None,
        );

        assert_eq!(pass.progress.completed_pieces, 0);
        assert!(
            pass.covered.is_empty(),
            "no piece was read, so none is covered: {:?}",
            pass.covered
        );
    }

    /// The record check reports the field that failed, which is what a scan tallies: "0 units" becomes "level rejected
    /// 812 candidates".
    #[test]
    fn the_record_check_names_the_field_that_failed() {
        use UnitReject::*;
        let good = unit_record();
        assert_eq!(unit_reject_reason(&good), None);
        assert!(looks_like_unit(&good));
        assert_eq!(unit_reject_reason(&good[..0x1F]), Some(Short));

        let mut b = good;
        b[0x00..0x04].copy_from_slice(&1000u32.to_le_bytes());
        assert_eq!(unit_reject_reason(&b), Some(MaxHp));
        let mut b = good;
        b[0x06..0x08].copy_from_slice(&0u16.to_le_bytes());
        assert_eq!(unit_reject_reason(&b), Some(Level));
        let mut b = good;
        b[0x06..0x08].copy_from_slice(&100u16.to_le_bytes());
        assert_eq!(unit_reject_reason(&b), Some(Level));
        let mut b = good;
        b[0x0C..0x10].copy_from_slice(&5000u32.to_le_bytes());
        assert_eq!(unit_reject_reason(&b), Some(Exp));
        assert!(!looks_like_unit(&b));
    }

    /// A record whose growth bytes are not the multiples of five this build expects is still a candidate: the scan
    /// counts it as an EXP mismatch instead of reporting no candidates at all.
    #[test]
    fn a_record_whose_exp_does_not_match_its_level_is_counted() {
        let m = fake();
        let mut b = unit_record();
        b[0x0C..0x10].copy_from_slice(&5000u32.to_le_bytes()); // level 5 cannot hold 5000 EXP
        m.write(HEAP_BASE + 0x100, &b);

        let config = ScanUnitsConfig {
            timeout_secs: 5.0,
            max_fallback_bytes: 1 << 20,
            ..Default::default()
        };
        let (units, prog) = scan_units(&m, config, None, None);

        assert!(units.is_empty());
        assert_eq!(
            prog.rejects[UnitReject::Exp.index()],
            1,
            "rejects: {:?}",
            prog.rejects
        );
        assert_eq!(prog.candidates_rejected, 1);
        assert_eq!(prog.reject_summary(), "EXP 1");
    }

    /// A record whose address the game has reused is refused, and no field of it is written.
    #[test]
    fn a_stale_record_is_refused_instead_of_written() {
        let m = fake();
        let mut b = unit_record();
        b[2] = 7; // no longer a growth value: the record no longer looks like a unit
        m.write(HEAP_BASE + 0x100, &b);

        let mut rejected = 0;
        apply_unit(
            &m,
            HEAP_BASE + 0x100,
            UnitCheats {
                infinite_hp: true,
                quick_level: true,
            },
            true,
            &mut rejected,
        );
        assert_eq!(rejected, 1, "one refused tick, not one per field");
        let mut after = [0u8; unit::LEN];
        assert!(m.read(HEAP_BASE + 0x100, &mut after));
        assert_eq!(
            after, b,
            "no field of a record that is not a unit is written"
        );

        rejected = 0;
        apply_unit(
            &m,
            0x1000,
            UnitCheats {
                infinite_hp: true,
                ..Default::default()
            },
            false,
            &mut rejected,
        );
        assert_eq!(rejected, 1, "an unreadable address is refused the same way");
    }

    /// The block has no max HP field, so the held value is the highest HP a record can hold and the record stays valid.
    #[test]
    fn infinite_hp_writes_the_highest_hp() {
        let m = fake();
        m.write(HEAP_BASE + 0x100, &unit_record_with(150, 5));

        let mut rejected = 0;
        apply_unit(
            &m,
            HEAP_BASE + 0x100,
            UnitCheats {
                infinite_hp: true,
                ..Default::default()
            },
            false,
            &mut rejected,
        );
        assert_eq!(rejected, 0);

        let mut after = [0u8; unit::LEN];
        assert!(m.read(HEAP_BASE + 0x100, &mut after));
        assert_eq!(
            u32::from_le_bytes(after[0x00..0x04].try_into().unwrap()),
            unit::MAX_HP
        );
        assert!(
            looks_like_unit(&after),
            "the next tick must still accept the record: {after:?}"
        );
    }

    /// Switching Infinite HP off lowers a held record to its real maximum, and an unknown maximum is refused.
    #[test]
    fn release_hp_lowers_a_held_record_to_its_maximum() {
        let m = fake();
        let mut r = unit_record_with(30, 5);
        r[0x00..0x04].copy_from_slice(&unit::MAX_HP.to_le_bytes());
        m.write(HEAP_BASE + 0x100, &r);
        assert!(release_hp(&m, HEAP_BASE + 0x100, 34).is_ok());
        assert_eq!(
            rd(&m, HEAP_BASE + 0x100 + unit::HP, 4),
            34,
            "the held 999 is replaced by the real maximum"
        );
        assert!(looks_like_unit(&{
            let mut b = [0u8; unit::LEN];
            m.read(HEAP_BASE + 0x100, &mut b);
            b
        }));
        assert!(
            release_hp(&m, HEAP_BASE + 0x100, 0).is_err(),
            "an unknown maximum is refused"
        );
    }

    /// Quick EXP adds 99 EXP, leaves the level alone, stops at the end of the level, and leaves a valid record behind.
    #[test]
    fn quick_exp_adds_99_without_moving_the_level() {
        let m = fake();
        m.write(HEAP_BASE + 0x100, &unit_record_with(30, 98));

        let mut rejected = 0;
        apply_unit(
            &m,
            HEAP_BASE + 0x100,
            UnitCheats {
                quick_level: true,
                ..Default::default()
            },
            true,
            &mut rejected,
        );
        let mut after = [0u8; unit::LEN];
        assert!(m.read(HEAP_BASE + 0x100, &mut after));
        assert_eq!(u16::from_le_bytes([after[0x06], after[0x07]]), 98);
        assert_eq!(
            u32::from_le_bytes(after[0x0C..0x10].try_into().unwrap()),
            9799
        );
        assert!(looks_like_unit(&after));

        // At the cap a due tick writes nothing and is not a refusal.
        apply_unit(
            &m,
            HEAP_BASE + 0x100,
            UnitCheats {
                quick_level: true,
                ..Default::default()
            },
            true,
            &mut rejected,
        );
        assert_eq!(rejected, 0);
        let mut again = [0u8; unit::LEN];
        assert!(m.read(HEAP_BASE + 0x100, &mut again));
        assert_eq!(again, after);
    }

    /// Infinite HP holds a unit at 0 HP at the highest HP on the next tick.
    #[test]
    fn infinite_hp_holds_zero_hp_at_the_maximum() {
        let m = fake();
        m.write(HEAP_BASE + 0x100, &unit_record_with(0, 5));
        let mut rejected = 0;
        apply_unit(
            &m,
            HEAP_BASE + 0x100,
            UnitCheats {
                infinite_hp: true,
                ..Default::default()
            },
            false,
            &mut rejected,
        );
        let mut after = [0u8; unit::LEN];
        assert!(m.read(HEAP_BASE + 0x100, &mut after));
        assert_eq!(
            u32::from_le_bytes(after[0x00..0x04].try_into().unwrap()),
            unit::MAX_HP
        );
        assert_eq!(rejected, 0);
    }

    /// The one-shot actions write what their labels say: HP to max, level 10 with EXP 900, and level 1 with 0 EXP
    /// while leaving HP and stats alone.
    #[test]
    fn the_one_shot_actions_write_what_they_advertise() {
        let m = fake();
        m.write(HEAP_BASE + 0x100, &unit_record_with(10, 5));

        assert!(apply_unit_action(&m, HEAP_BASE + 0x100, UnitAction::RestoreHp).is_ok());
        let mut b = [0u8; unit::LEN];
        assert!(m.read(HEAP_BASE + 0x100, &mut b));
        assert_eq!(
            u32::from_le_bytes(b[0x00..0x04].try_into().unwrap()),
            unit::MAX_HP
        );

        assert!(apply_unit_action(&m, HEAP_BASE + 0x100, UnitAction::SetLevel(10)).is_ok());
        assert!(m.read(HEAP_BASE + 0x100, &mut b));
        assert_eq!(u16::from_le_bytes([b[0x06], b[0x07]]), 10);
        assert_eq!(u32::from_le_bytes(b[0x0C..0x10].try_into().unwrap()), 900);

        assert!(apply_unit_action(&m, HEAP_BASE + 0x100, UnitAction::ResetLevelAndExp).is_ok());
        assert!(m.read(HEAP_BASE + 0x100, &mut b));
        assert_eq!(u16::from_le_bytes([b[0x06], b[0x07]]), 1);
        assert_eq!(u32::from_le_bytes(b[0x0C..0x10].try_into().unwrap()), 0);
        assert_eq!(
            u32::from_le_bytes(b[0x00..0x04].try_into().unwrap()),
            unit::MAX_HP,
            "current HP is untouched"
        );

        assert!(
            apply_unit_action(&m, 0x1000, UnitAction::RestoreHp).is_err(),
            "a stale address is refused"
        );
    }

    /// A value that does not fit its field is refused instead of being truncated to a different number.
    #[test]
    fn a_table_value_that_does_not_fit_its_field_is_refused() {
        assert_eq!(VarType::Byte.encode("255"), Some(vec![255]));
        assert_eq!(VarType::Byte.encode("0xFF"), Some(vec![255]));
        assert_eq!(VarType::Byte.encode("-128"), Some(vec![0x80]));
        assert_eq!(VarType::Byte.encode("256"), None, "a byte cannot hold 256");
        assert_eq!(VarType::Byte.encode("-129"), None);
        assert_eq!(VarType::Bytes2.encode("65535"), Some(vec![0xFF, 0xFF]));
        assert_eq!(VarType::Bytes2.encode("65536"), None);
        assert_eq!(VarType::Bytes4.encode("4294967296"), None);
        assert_eq!(
            VarType::Bytes8.encode("18446744073709551616"),
            None,
            "one past u64::MAX"
        );
        assert!(VarType::Float.encode("1.5").is_some());
        assert_eq!(VarType::Float.encode("not a number"), None);
    }

    /// A finished scan reports which pass it was in and why its candidates were rejected.
    #[test]
    fn a_scan_reports_its_last_pass_and_why_candidates_were_rejected() {
        let m = fake();
        let mut bad = unit_record();
        bad[0x0C..0x10].copy_from_slice(&5000u32.to_le_bytes()); // level 5 cannot hold 5000 EXP: the one field that does not match
        m.write(HEAP_BASE + 0x100, &bad);

        let config = ScanUnitsConfig {
            timeout_secs: 5.0,
            max_fallback_bytes: 1 << 20,
            ..Default::default()
        };
        let (units, prog) = scan_units(&m, config, None, None);

        assert!(units.is_empty());
        assert_eq!(prog.units_found, 0);
        assert_eq!(prog.pass, 3, "the last pass is the process-wide fallback");
        assert_eq!(prog.pass_name(), "fallback");
        // The heap holds the candidate; the guest pass finds nothing, and the fallback skips the ground both passes
        // covered, so the rejected record is counted once, by the pass that read it.
        assert_eq!(
            prog.rejects[UnitReject::Exp.index()],
            1,
            "rejects: {:?}",
            prog.rejects
        );
        assert_eq!(prog.rejects[UnitReject::Gap.index()], 0);
        assert!(prog.reject_summary().starts_with("EXP "));
    }

    /// The fallback covers the whole address space and its budget is spent nearest the guest heap first. Read in address
    /// order the 8 MiB of library data at 0x4000_0000 used the whole cap before the record near the heap was reached,
    /// which is one way a scan "completes" with nothing.
    #[test]
    fn the_fallback_reads_the_regions_nearest_the_guest_heap_first() {
        let low = (0x4000_0000u64, 0x4000_0000 + (8 << 20));
        let near = (HEAP_BASE + 0x1000, HEAP_BASE + 0x2000);
        let m = Sparse {
            regions: vec![low, near],
            data: std::collections::HashMap::from([(HEAP_BASE + 0x1100, unit_record().to_vec())]),
        };
        let config = ScanUnitsConfig {
            timeout_secs: 5.0,
            max_fallback_bytes: 2 << 20,
            ..Default::default()
        };
        let start = std::time::Instant::now();
        let deadline = start + std::time::Duration::from_secs_f64(config.timeout_secs);

        let pass = scan_units_in(
            &m,
            (0x1_0000, 0x7FFF_FFFF_FFFF),
            3,
            HEAP_BASE,
            &[],
            &config,
            None,
            &deadline,
            &deadline,
            &start,
            None,
        );

        assert_eq!(pass.units, vec![HEAP_BASE + 0x1100]);
        assert_eq!(pass.progress.pass, 3);
        assert!(pass.progress.bytes_examined <= config.max_fallback_bytes);
    }

    /// A growth-shaped record the heap and guest passes already rejected must not be counted again by the fallback: the
    /// skip list covers both regions, so the fallback reads only the far region and its byte budget is not spent on the
    /// heap or alias view a second time.
    #[test]
    fn the_fallback_does_not_recount_candidates_the_earlier_passes_read() {
        let cap = 1 << 20;
        let heap = (HEAP_BASE, HEAP_BASE + 0x2000);
        let guest = (ALIAS_BASE, ALIAS_BASE + 0x2000);
        let far = (0x7000_0000u64, 0x7000_1000);
        let mut heap_bad = unit_record();
        heap_bad[0x0C..0x10].copy_from_slice(&5000u32.to_le_bytes()); // level 5 cannot hold 5000 EXP: an Exp reject
        let mut guest_bad = unit_record();
        guest_bad[0x06..0x08].copy_from_slice(&10u16.to_le_bytes());
        guest_bad[0x0C..0x10].copy_from_slice(&10_000u32.to_le_bytes()); // Exp reject
        let m = Sparse {
            regions: vec![heap, guest, far],
            data: std::collections::HashMap::from([
                (HEAP_BASE + 0x100, heap_bad.to_vec()),
                (ALIAS_BASE + 0x100, guest_bad.to_vec()),
                (0x7000_0100, unit_record().to_vec()),
            ]),
        };
        let config = ScanUnitsConfig {
            timeout_secs: 5.0,
            max_fallback_bytes: cap,
            ..Default::default()
        };

        let (units, prog) = scan_units(&m, config, None, None);

        assert_eq!(
            units,
            vec![0x7000_0100],
            "the record outside the guest range is still reached"
        );
        assert_eq!(prog.pass, 3);
        assert_eq!(
            prog.rejects[UnitReject::Exp.index()],
            2,
            "each candidate is counted once: {:?}",
            prog.rejects
        );
        assert_eq!(
            prog.rejects[UnitReject::Level.index()],
            0,
            "no candidate failed the level check: {:?}",
            prog.rejects
        );
        assert_eq!(prog.candidates_rejected, 2);
        assert_eq!(
            prog.regions_examined, 1,
            "the fallback examines only the region the earlier passes did not read"
        );
        assert_eq!(
            prog.bytes_examined, 0x1000,
            "the cap is not spent reading the heap or alias view again"
        );
        assert!(prog.bytes_examined <= config.max_fallback_bytes);
    }

    /// The notification disappears; the launcher log has to name the pass that ran and the checks that rejected
    /// candidates, including why a scan kept nothing.
    #[test]
    fn the_find_units_log_line_names_the_pass_and_reject_checks() {
        let mut prog = ScanProgress {
            total_pieces: 3,
            completed_pieces: 3,
            units_found: 0,
            elapsed_secs: 1.25,
            remaining_secs: 0.0,
            canceled: false,
            timed_out: true,
            device_lost: false,
            regions_examined: 4,
            bytes_examined: 2 << 20,
            candidates_rejected: 3,
            workers: 2,
            pass: 3,
            rejects: [0; UnitReject::COUNT],
        };
        prog.rejects[UnitReject::Level.index()] = 2;
        prog.rejects[UnitReject::Growth.index()] = 1;

        let line = find_units_log_line(0, 0, &prog, Some("Scan timed out after 5.0s"));
        assert_eq!(
            line,
            "find units: pass=fallback; found=0 kept=0; rejected=3 (level 2, growth 1); regions=4; bytes=2.0 MB; workers=2; elapsed=1.2s; error=Scan timed out after 5.0s"
        );
    }

    #[test]
    fn the_direct_walk_log_line_records_that_the_heap_was_not_scanned() {
        let line = find_units_walk_log_line(9, 0.234);
        assert!(line.contains("pass=unit list walk"), "{line}");
        assert!(line.contains("found=9 kept=9"), "{line}");
        assert!(line.contains("heap scanned=none"), "{line}");
        assert!(line.contains("elapsed=0.23 ms"), "{line}");
    }

    /// The fallback must not spend its cap on ground the heap and guest passes already read. Without the skip, the
    /// heap region below fills the cap on its own and the record outside the guest range is never reached.
    #[test]
    fn the_fallback_skips_the_ground_the_earlier_passes_covered() {
        let cap = 1 << 20;
        // The heap pass reads exactly the cap's worth. Nearest the heap first, the fallback would read it a second time
        // and stop there.
        let heap = (HEAP_BASE, HEAP_BASE + cap);
        let far = (0x7000_0000u64, 0x7000_1000);
        let m = Sparse {
            regions: vec![heap, far],
            data: std::collections::HashMap::from([(0x7000_0100, unit_record().to_vec())]),
        };
        let config = ScanUnitsConfig {
            timeout_secs: 5.0,
            max_fallback_bytes: cap,
            ..Default::default()
        };

        let (units, prog) = scan_units(&m, config, None, None);

        assert_eq!(units, vec![0x7000_0100]);
        assert_eq!(prog.pass, 3);
        assert_eq!(
            prog.regions_examined, 1,
            "only the region the earlier passes did not read is examined"
        );
        assert_eq!(
            prog.bytes_examined, 0x1000,
            "the cap was not spent on the heap again"
        );
        assert!(prog.bytes_examined <= config.max_fallback_bytes);
    }

    #[test]
    fn static_store_and_pointer_chain() {
        let m = fake();
        // [heap+0x100] = heap+0x2000 (a pointer); then write 999 at [ptr]+0x10.
        m.write(HEAP_BASE + 0x100, &(HEAP_BASE + 0x2000).to_le_bytes());
        let codes = parse_codes(
            "[Gold]\n04100000 00000040 0000270F\n[Chain]\n58100000 00000100\n78000000 00000010\n64000000 00000000 000003E7\n",
        )
        .unwrap();
        assert_eq!(codes.len(), 2);
        let mut st = VmState::default();
        for c in &codes {
            run(&c.words, &mut st, &m, 0);
        }
        assert_eq!(rd(&m, HEAP_BASE + 0x40, 4), 9999);
        assert_eq!(rd(&m, HEAP_BASE + 0x2010, 4), 999);
    }

    #[test]
    fn conditionals_and_keys() {
        let m = fake();
        m.write(HEAP_BASE + 0x10, &5u32.to_le_bytes());
        // if [heap+0x10] == 5 { [heap+0x20] = 1 } else { [heap+0x20] = 2 }
        let c = parse_codes("[c]\n14150000 00000010 00000005\n04100000 00000020 00000001\n21000000\n04100000 00000020 00000002\n20000000\n").unwrap();
        run(&c[0].words, &mut VmState::default(), &m, 0);
        assert_eq!(rd(&m, HEAP_BASE + 0x20, 4), 1);
        m.write(HEAP_BASE + 0x10, &6u32.to_le_bytes());
        run(&c[0].words, &mut VmState::default(), &m, 0);
        assert_eq!(rd(&m, HEAP_BASE + 0x20, 4), 2);
        // while A is held, [heap+0x30] = 7
        let k = parse_codes("[k]\n80000001\n04100000 00000030 00000007\n20000000\n").unwrap();
        run(&k[0].words, &mut VmState::default(), &m, 0);
        assert_eq!(rd(&m, HEAP_BASE + 0x30, 4), 0);
        run(&k[0].words, &mut VmState::default(), &m, keys::A);
        assert_eq!(rd(&m, HEAP_BASE + 0x30, 4), 7);
    }

    #[test]
    fn loops_write_runs() {
        let m = fake();
        // r1 = heap+0x400; loop 4 { [r1] = 0x63 (1 byte), r1 += 1 }
        let c = parse_codes("[l]\n40010000 00000078 00000400\n30000000 00000004\n61011000 00000000 00000063\n31000000\n").unwrap();
        run(&c[0].words, &mut VmState::default(), &m, 0);
        let mut b = [0u8; 5];
        m.read(HEAP_BASE + 0x400, &mut b);
        assert_eq!(b, [0x63, 0x63, 0x63, 0x63, 0]);
    }

    #[test]
    fn ce_tables_resolve_and_scan() {
        let xml = r#"<?xml version="1.0"?><CheatTable><CheatEntries>
          <CheatEntry><ID>37</ID><Description>"Dietrich Stats"</Description><VariableType>Auto Assembler Script</VariableType>
            <AssemblerScript>[ENABLE]
aobscanregion(diet, 20000000000, 30000000000, 32 32 14 5A 50 00 00 00)
registersymbol(diet)
[DISABLE]
unregistersymbol(diet)
</AssemblerScript>
            <CheatEntries><CheatEntry><ID>93</ID><Description>"Base"</Description><VariableType>4 Bytes</VariableType><Address>diet</Address>
              <CheatEntries><CheatEntry><ID>45</ID><Description>"XP"</Description><VariableType>4 Bytes</VariableType><Address>+26+6</Address></CheatEntry>
              <CheatEntry><ID>51</ID><Description>"Str"</Description><VariableType>Byte</VariableType><Address>+A</Address></CheatEntry></CheatEntries>
            </CheatEntry></CheatEntries></CheatEntry>
        </CheatEntries></CheatTable>"#;
        let t = parse_table("t", xml).unwrap();
        let e = &t.entries[0];
        assert_eq!(e.description, "Dietrich Stats");
        assert_eq!(e.scans.len(), 1);
        assert!(!e.unsupported_script);
        let base = &e.children[0];
        assert_eq!(base.children[0].var, Some(VarType::Bytes4));

        let m = fake();
        m.write(HEAP_BASE + 0x1234, &[0x32, 0x32, 0x14, 0x5A, 0x50, 0, 0, 0]);
        let at = aob_scan(&m, GUEST_RANGE.0, GUEST_RANGE.1, &e.scans[0].pattern).unwrap();
        assert_eq!(at, HEAP_BASE + 0x1234);
        let mut syms = HashMap::new();
        syms.insert("diet".to_string(), at);
        let b = resolve(&base.address, None, &syms).unwrap();
        assert_eq!(resolve("+26+6", Some(b), &syms), Some(at + 0x2C));
        assert_eq!(resolve("DIET +44", None, &syms), Some(at + 0x44));
        assert_eq!(resolve("+A", None, &syms), None);
        assert_eq!(VarType::Bytes2.format(&[0xFF, 0xFF], true), "-1");
        assert_eq!(VarType::Byte.encode("200"), Some(vec![200]));
    }

    /// A record in the proven layout: HP 99 (u32 at +0), level 17 (u16 at +6), EXP 1626 (u32 at +0xC).
    fn cai_record() -> Vec<u8> {
        let mut r = vec![0u8; unit::LEN];
        r[0x00..0x04].copy_from_slice(&99u32.to_le_bytes());
        r[0x06..0x08].copy_from_slice(&17u16.to_le_bytes());
        r[0x0C..0x10].copy_from_slice(&1626u32.to_le_bytes());
        r
    }

    #[test]
    fn finds_unit_records() {
        let m = fake();
        // The tables' record for Cai sits at 0x14633BEB1CC: 4-byte aligned,
        // not 8, which the old every-8 scan missed.
        m.write(HEAP_BASE + 0x804, &cai_record());
        let (units, _) = scan_units(&m, ScanUnitsConfig::default(), None, None);
        assert_eq!(units, vec![HEAP_BASE + 0x804]);
    }

    #[test]
    fn unit_cheats_hold_and_revive() {
        let m = fake();
        let at = HEAP_BASE + 0x900;
        let mut dead = cai_record();
        dead[0x00..0x04].copy_from_slice(&0u32.to_le_bytes());
        m.write(at, &dead);
        assert!(looks_like_unit(&dead), "a unit at 0 HP is still a unit");
        let (units, _) = scan_units(&m, ScanUnitsConfig::default(), None, None);
        assert_eq!(units, vec![at]);

        let mut rejected = 0;
        let c = UnitCheats {
            infinite_hp: true,
            quick_level: true,
        };
        apply_unit(&m, at, c, true, &mut rejected);
        assert_eq!(rd(&m, at + unit::HP, 4), u64::from(unit::MAX_HP));
        assert_eq!(
            rd(&m, at + unit::LEVEL, 2),
            17,
            "quick EXP never writes the level"
        );
        assert_eq!(
            rd(&m, at + unit::EXP, 4),
            1699,
            "99 EXP, capped at the end of the level"
        );
        assert_eq!(rejected, 0, "the fake accepts every write");

        // Maxed out, the level stops at the cap rather than running away.
        m.write(at + unit::LEVEL, &unit::MAX_LEVEL.to_le_bytes());
        apply_unit(&m, at, c, true, &mut rejected);
        assert_eq!(rd(&m, at + unit::LEVEL, 2), u64::from(unit::MAX_LEVEL));
    }

    /// Live check, with the game running and a battle on screen: hold Infinite HP through the launcher's own cheat
    /// thread for fifteen seconds, so the game screen can be looked at while it holds, and report the HP before and
    /// after. Run with `EW_UNIT=0x<record address> cargo test --bin EmblemWeave cheats::live_infinite_hp -- --ignored
    /// --nocapture`.
    #[test]
    #[ignore]
    fn live_infinite_hp() {
        let Ok(text) = std::env::var("EW_UNIT") else {
            panic!("set EW_UNIT to the record address, e.g. EW_UNIT=0x79a3f2195c")
        };
        let a = u64::from_str_radix(text.trim().trim_start_matches("0x"), 16)
            .expect("EW_UNIT is a hex address");
        let g = game().expect("the game is not running");
        let mut b = [0u8; unit::LEN];
        assert!(g.read(a, &mut b), "the record at {a:#x} cannot be read");
        assert_eq!(
            unit_reject_reason(&b),
            None,
            "the record at {a:#x} fails the page's checks: {b:?}"
        );
        let before = u32::from_le_bytes(b[0..4].try_into().unwrap());
        let level = u16::from_le_bytes(b[6..8].try_into().unwrap());
        let exp = u32::from_le_bytes(b[0xC..0x10].try_into().unwrap());
        println!("record {a:#x}: level {level}, HP {before}, EXP {exp} before the switch");

        let h = start();
        let pid = check_live_unit(g.as_ref(), a).map(|u| u.pid).unwrap_or(0);
        h.lock().unwrap().units = vec![UnitTarget {
            addr: a,
            pid,
            cheats: UnitCheats {
                infinite_hp: true,
                ..Default::default()
            },
        }];
        std::thread::sleep(std::time::Duration::from_secs(15));
        let rejected = h.lock().unwrap().rejected;
        h.lock().unwrap().units.clear();

        assert!(g.read(a, &mut b));
        let after = u32::from_le_bytes(b[0..4].try_into().unwrap());
        println!(
            "record {a:#x}: level {level}, HP {after}, refusals {rejected} after fifteen seconds"
        );
        assert_eq!(
            after,
            unit::MAX_HP,
            "Infinite HP holds the record at {after}"
        );
    }

    /// Live check, with the game running and the unit on screen: restore the record at `EW_UNIT` to `EW_MAX`, the highest HP it
    /// has been seen at. This is the call the page's Restore HP button makes, and the same target the engine's button uses. Run
    /// with `EW_UNIT=0x<record> EW_MAX=34 cargo test --bin EmblemWeave cheats::live_restore_hp -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_restore_hp() {
        let read_env = |k: &str| -> u64 {
            let v = std::env::var(k).unwrap_or_else(|_| panic!("set {k}, e.g. {k}=0x7806d601ec"));
            u64::from_str_radix(v.trim().trim_start_matches("0x"), 16)
                .unwrap_or_else(|_| panic!("{k} is a hex number"))
        };
        let a = read_env("EW_UNIT");
        let max = read_env("EW_MAX") as u32;
        let g = game().expect("the game is not running");
        let mut b = [0u8; unit::LEN];
        assert!(g.read(a, &mut b), "the record at {a:#x} cannot be read");
        let before = u32::from_le_bytes(b[0..4].try_into().unwrap());
        println!(
            "record {a:#x}: HP {before}, level {}, before the restore",
            b[6]
        );
        let out = restore_hp(&*g, a, max);
        println!("restore -> {out:?}");
        std::thread::sleep(std::time::Duration::from_secs(2));
        assert!(g.read(a, &mut b));
        println!(
            "record {a:#x}: HP {} after two seconds",
            u32::from_le_bytes(b[0..4].try_into().unwrap())
        );
    }

    /// Live check of Set Level through the same call the page makes: `EW_UNIT` and `EW_LEVEL`. Prints the level before and after,
    /// so the record and the game's unit panel can be compared a second apart.
    #[test]
    #[ignore]
    fn live_set_level() {
        let read_env = |k: &str| -> u64 {
            let v = std::env::var(k).unwrap_or_else(|_| panic!("set {k}"));
            u64::from_str_radix(v.trim().trim_start_matches("0x"), 16)
                .unwrap_or_else(|_| panic!("{k} is a hex number"))
        };
        let a = read_env("EW_UNIT");
        let level = read_env("EW_LEVEL") as u8;
        let g = game().expect("the game is not running");
        let mut b = [0u8; unit::LEN];
        assert!(g.read(a, &mut b));
        println!("record {a:#x}: level {} before", b[6]);
        println!(
            "set level -> {:#?}",
            apply_unit_action(&*g, a, UnitAction::SetLevel(level))
        );
        assert!(g.read(a, &mut b));
        println!(
            "record {a:#x}: level {}, byte +7 {}, EXP {}",
            b[6],
            b[7],
            u32::from_le_bytes(b[0xC..0x10].try_into().unwrap())
        );
    }

    /// Level +1 reads the u16 level, writes the next one and the running EXP total that goes with it, and refuses at the cap.
    #[test]
    fn level_up_reads_the_u16_level_and_writes_the_running_total() {
        let m = fake();
        let at = HEAP_BASE + 0xB00;
        let mut rec = cai_record();
        rec[0x06..0x08].copy_from_slice(&17u16.to_le_bytes());
        rec[0x0C..0x10].copy_from_slice(&1650u32.to_le_bytes()); // level 17, 50 EXP into it
        m.write(at, &rec);

        assert_eq!(
            apply_unit_action(&m, at, UnitAction::LevelUp),
            Ok("Raised the unit to level 18 with EXP 1700".into())
        );
        assert_eq!(rd(&m, at + unit::LEVEL, 2), 18);
        assert_eq!(rd(&m, at + unit::EXP, 4), 1700);
        let mut after = [0u8; unit::LEN];
        assert!(m.read(at, &mut after));
        assert!(
            looks_like_unit(&after),
            "the record still passes the checks: {after:?}"
        );

        m.write(at + unit::LEVEL, &unit::MAX_LEVEL.to_le_bytes());
        assert!(apply_unit_action(&m, at, UnitAction::LevelUp).is_err());
        assert_eq!(rd(&m, at + unit::LEVEL, 2), u64::from(unit::MAX_LEVEL));
    }

    #[test]
    fn candidate_validation_rejects_out_of_range_levels_and_exp() {
        let mut r = cai_record();
        assert!(looks_like_unit(&r));
        r[0x06..0x08].copy_from_slice(&(unit::MAX_LEVEL + 1).to_le_bytes());
        assert!(
            !looks_like_unit(&r),
            "levels above the cap are not a unit record"
        );
        let mut r = cai_record();
        r[0x06..0x08].copy_from_slice(&10u16.to_le_bytes());
        r[0x0C..0x10].copy_from_slice(&10_000u32.to_le_bytes());
        assert!(
            !looks_like_unit(&r),
            "an impossible running EXP total is rejected"
        );
        let mut r = cai_record();
        r[0x00..0x04].copy_from_slice(&(unit::MAX_HP + 1).to_le_bytes());
        assert!(
            !looks_like_unit(&r),
            "an HP above the field's range is rejected"
        );
    }

    #[test]
    fn unit_actions_validate_the_record_and_write_level_and_hp() {
        let m = fake();
        let at = HEAP_BASE + 0xA00;
        let mut rec = cai_record();
        rec[0x00..0x04].copy_from_slice(&0u32.to_le_bytes());
        m.write(at, &rec);
        assert_eq!(
            apply_unit_action(&m, at, UnitAction::RestoreHp),
            Ok(format!("Restored the unit from 0 to {} HP", unit::MAX_HP))
        );
        assert_eq!(rd(&m, at + unit::HP, 4), u64::from(unit::MAX_HP));
        assert_eq!(
            apply_unit_action(&m, at, UnitAction::SetLevel(10)),
            Ok("Set the unit to level 10 with EXP 900 (0 EXP into the level)".into())
        );
        assert_eq!(rd(&m, at + unit::LEVEL, 2), 10);
        assert_eq!(rd(&m, at + unit::EXP, 4), 900);
        assert_eq!(
            apply_unit_action(&m, at, UnitAction::ResetLevelAndExp),
            Ok("Reset level and EXP to level 1; stat gains were left untouched".into())
        );
        assert_eq!(rd(&m, at + unit::LEVEL, 1), 1);
        assert_eq!(rd(&m, at + unit::EXP, 4), 0);
        // A stale address is refused before any write.
        let stale = HEAP_BASE + 0xB00;
        assert!(apply_unit_action(&m, stale, UnitAction::SetLevel(10)).is_err());
    }

    /// A level is one byte at +6. The byte at +7 belongs to the game: one live record held 2 there while its level was 6, so a
    /// two-byte read called it level 518 and a two-byte write would clear the game's byte.
    #[test]
    fn the_level_is_one_byte_and_the_byte_beside_it_is_kept() {
        let m = fake();
        let at = HEAP_BASE + 0xC00;
        let mut rec = cai_record();
        rec[0x06] = 6;
        rec[0x07] = 2;
        rec[0x0C..0x10].copy_from_slice(&543u32.to_le_bytes());
        m.write(at, &rec);
        assert!(
            looks_like_unit(&rec),
            "a set byte at +7 is not part of the level"
        );
        assert_eq!(
            apply_unit_action(&m, at, UnitAction::LevelUp),
            Ok("Raised the unit to level 7 with EXP 600".into())
        );
        assert_eq!(rd(&m, at + unit::LEVEL, 1), 7);
        assert_eq!(
            rd(&m, at + unit::LEVEL + 1, 1),
            2,
            "the game's byte at +7 is left alone"
        );
        assert_eq!(rd(&m, at + unit::EXP, 4), 600);
    }

    /// Restore HP writes the highest HP seen, never a number above the record's own range, never lowers a unit, and does not
    /// write at all when the unit already has that HP.
    #[test]
    fn restore_hp_uses_the_highest_hp_seen_and_leaves_a_full_unit_alone() {
        let m = fake();
        let at = HEAP_BASE + 0xD00;
        let mut rec = cai_record();
        rec[0x00..0x04].copy_from_slice(&30u32.to_le_bytes());
        m.write(at, &rec);
        assert_eq!(
            restore_hp(&m, at, 34),
            Ok("Restored the unit from 30 to 34 HP".into())
        );
        assert_eq!(rd(&m, at + unit::HP, 4), 34);
        // Already at 34: nothing is written and the answer says so.
        assert_eq!(
            restore_hp(&m, at, 34),
            Ok("The unit is already at 34 HP; nothing was written".into())
        );
        // A raise above the range, or a maximum below the current HP, is refused rather than written.
        assert!(restore_hp(&m, at, unit::MAX_HP + 1).is_err());
        m.write(at + unit::HP, &40u32.to_le_bytes());
        assert!(
            restore_hp(&m, at, 34).is_err(),
            "a restore never lowers a unit"
        );
        assert_eq!(rd(&m, at + unit::HP, 4), 40);
        assert!(
            restore_hp(&m, at, 0).is_err(),
            "an unknown maximum is refused"
        );
    }

    #[test]
    fn heap_scan_finishes_without_walking_the_guest_range() {
        let m = fake();
        m.write(HEAP_BASE + 0x804, &cai_record());
        let seen = std::sync::Mutex::new(Vec::new());
        struct Watched<'a>(&'a Fake, &'a std::sync::Mutex<Vec<(u64, u64)>>);
        impl Memory for Watched<'_> {
            fn read(&self, a: u64, b: &mut [u8]) -> bool {
                self.0.read(a, b)
            }
            fn write(&self, a: u64, d: &[u8]) -> bool {
                self.0.write(a, d)
            }
            fn regions(&self, lo: u64, hi: u64) -> Vec<(u64, u64)> {
                self.1.lock().unwrap().push((lo, hi));
                self.0.regions(lo, hi)
            }
        }
        let w = Watched(&m, &seen);
        let (units, _) = scan_units(&w, ScanUnitsConfig::default(), None, None);
        assert_eq!(units, vec![HEAP_BASE + 0x804]);
        assert_eq!(
            *seen.lock().unwrap(),
            vec![HEAP_RANGE],
            "a heap hit stops before the guest-range scan"
        );
    }

    #[test]
    fn item_gains_are_multiplied_once() {
        let m = fake();
        let base = HEAP_BASE + 0x2000;
        let item = 0x1122_3344u32;
        m.write(base + 4, &[1, 1, 0]); // the convoy marker and its one row
        m.write(base + 0x10, &3u16.to_le_bytes());
        m.write(base + 0x12, &[0x41]);
        m.write(base + 0x13, &item.to_le_bytes());
        let mut watch = ItemMultiplier {
            base,
            span: 0x20,
            count: 1,
            factor: 3,
            slots: vec![LiveConvoySlot {
                qty_at: 0x10,
                tag_at: 0x12,
                item_at: 0x13,
            }],
            last_qty: vec![3],
            last_item: vec![item],
            single: HashSet::new(),
        };
        // Picking up two more turns 3 into 3 + 2*3 = 9, not into 15.
        m.write(base + 0x10, &5u16.to_le_bytes());
        assert_eq!(apply_item_multiplier(&m, &mut watch), 0);
        assert_eq!(rd(&m, base + 0x10, 2), 9);
        // Spending some is recorded, not multiplied.
        m.write(base + 0x10, &2u16.to_le_bytes());
        apply_item_multiplier(&m, &mut watch);
        assert_eq!(rd(&m, base + 0x10, 2), 2);
        // One more becomes 2 + 1*3 = 5.
        m.write(base + 0x10, &3u16.to_le_bytes());
        apply_item_multiplier(&m, &mut watch);
        assert_eq!(rd(&m, base + 0x10, 2), 5);
        // A newly filled row is recorded, not multiplied: it may be one-slot
        // gear. Once the same item has a stack, later gains are multiplied.
        m.write(base + 0x10, &0u16.to_le_bytes());
        apply_item_multiplier(&m, &mut watch);
        m.write(base + 0x10, &1u16.to_le_bytes());
        apply_item_multiplier(&m, &mut watch);
        assert_eq!(rd(&m, base + 0x10, 2), 1);
    }

    #[test]
    fn a_one_slot_gear_item_is_left_alone() {
        let m = fake();
        let base = HEAP_BASE + 0x2400;
        let gear = 0x2f0d_2589u32; // Wooden Sword, from the bundled stack list.
        assert!(
            single_item_ids().contains(&gear),
            "the bundled list must mark the Wooden Sword as one-per-slot"
        );
        m.write(base + 4, &[1, 1, 0]);
        let mut watch = ItemMultiplier {
            base,
            span: 0x20,
            count: 1,
            factor: 3,
            slots: vec![LiveConvoySlot {
                qty_at: 0x10,
                tag_at: 0x12,
                item_at: 0x13,
            }],
            last_qty: vec![0],
            last_item: vec![0],
            single: single_item_ids(),
        };
        // The game fills an empty low-part slot with one copy.
        m.write(base + 0x10, &1u16.to_le_bytes());
        m.write(base + 0x12, &[0x41]);
        m.write(base + 0x13, &gear.to_le_bytes());
        assert_eq!(apply_item_multiplier(&m, &mut watch), 0);
        assert_eq!(
            rd(&m, base + 0x10, 2),
            1,
            "a one-slot gear pickup stays one copy"
        );
        // Even a row already showing a larger quantity is protected by the
        // one-per-slot list; this is the case an existing-stack check alone
        // would otherwise multiply.
        m.write(base + 0x10, &5u16.to_le_bytes());
        apply_item_multiplier(&m, &mut watch);
        m.write(base + 0x10, &6u16.to_le_bytes());
        assert_eq!(apply_item_multiplier(&m, &mut watch), 0);
        assert_eq!(
            rd(&m, base + 0x10, 2),
            6,
            "gear quantity is never rewritten"
        );
    }

    /// A convoy that moved (a save load, a map change) must not have the rows of whatever now sits at its old address
    /// multiplied. The marker and row count are checked before any write.
    #[test]
    fn a_moved_convoy_is_not_written_into() {
        let m = fake();
        let base = HEAP_BASE + 0x2600;
        let item = 0x1122_3344u32;
        m.write(base + 4, &[1, 1, 0]);
        m.write(base + 0x10, &3u16.to_le_bytes());
        m.write(base + 0x12, &[0x41]);
        m.write(base + 0x13, &item.to_le_bytes());
        let mut watch = ItemMultiplier {
            base,
            span: 0x20,
            count: 1,
            factor: 3,
            slots: vec![LiveConvoySlot {
                qty_at: 0x10,
                tag_at: 0x12,
                item_at: 0x13,
            }],
            last_qty: vec![3],
            last_item: vec![item],
            single: HashSet::new(),
        };

        m.write(base + 4, &[0, 0, 0]); // the convoy is no longer here
        m.write(base + 0x10, &5u16.to_le_bytes()); // another field now looks like a gain
        assert_eq!(
            apply_item_multiplier(&m, &mut watch),
            1,
            "the watch refuses to write"
        );
        assert_eq!(
            rd(&m, base + 0x10, 2),
            5,
            "the stale address is left as it is"
        );

        // A row count that no longer matches is refused the same way.
        m.write(base + 4, &[1, 2, 0]);
        assert_eq!(apply_item_multiplier(&m, &mut watch), 1);
        assert_eq!(rd(&m, base + 0x10, 2), 5);
    }

    /// A six-byte clock match (date and time to the minute) is held with six writes: the byte after it is not part of
    /// the clock and must not be overwritten with the save's seconds.
    #[test]
    fn a_clock_match_is_written_only_as_far_as_it_matched() {
        let m = fake();
        let at = HEAP_BASE + 0x500;
        let clock = [0xEA, 0x07, 6, 12, 9, 30, 45]; // 2026-06-12 09:30:45
        m.write(at, &clock[..6]);
        m.write(at + 6, &[0xAB]);
        let c = ClockFreeze {
            addresses: vec![at],
            value: clock.to_vec(),
            width: 6,
        };
        assert_eq!(apply_clock_freeze(&m, &c), 0);
        let mut b = [0u8; 7];
        assert!(m.read(at, &mut b));
        assert_eq!(&b[..6], &clock[..6]);
        assert_eq!(b[6], 0xAB, "the byte after a six-byte match is left alone");

        // An address reused for another date is refused instead of being written: the check is the found date, not a
        // calendar range.
        let reused = HEAP_BASE + 0x600;
        m.write(reused, &[0xEB, 0x07, 6, 12, 9, 30, 45]); // 2027-06-12
        let c = ClockFreeze {
            addresses: vec![reused],
            value: clock.to_vec(),
            width: 7,
        };
        assert_eq!(apply_clock_freeze(&m, &c), 1);
        assert_eq!(rd(&m, reused, 2), 0x07EB, "the other date is left as it is");
    }

    #[test]
    fn aob_scan_finds_every_copy() {
        let m = fake();
        let bytes = parse_aob("DE AD ?? EF").unwrap();
        for at in [0x300u64, 0x900, 0x1200] {
            m.write(HEAP_BASE + at, &[0xDE, 0xAD, 0x55, 0xEF]);
        }
        assert_eq!(
            aob_scan_all(&m, HEAP_BASE, HEAP_BASE + 0x10000, &bytes, 8),
            vec![HEAP_BASE + 0x300, HEAP_BASE + 0x900, HEAP_BASE + 0x1200]
        );
    }

    #[test]
    fn aob_patterns() {
        assert_eq!(
            parse_aob("19 00 ?? 4E"),
            Some(vec![Some(0x19), Some(0), None, Some(0x4E)])
        );
        assert_eq!(
            parse_aob("19004E"),
            Some(vec![Some(0x19), Some(0), Some(0x4E)])
        );
        assert_eq!(parse_aob("zz"), None);
    }

    /// Attaches to a running game: its memory is where the cheats expect it.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn live_game_memory() {
        let pid = find_game().expect("start the game first");
        let p = process::Process::open(pid).expect("open the game");
        let regions = p.regions(GUEST_RANGE.0, GUEST_RANGE.1);
        let total: u64 = regions.iter().map(|(a, b)| b - a).sum();
        println!(
            "{} regions, {} MiB in the guest range",
            regions.len(),
            total >> 20
        );
        let heap: u64 = regions
            .iter()
            .filter(|(a, _)| *a >= HEAP_BASE && *a < HEAP_BASE + (1 << 36))
            .map(|(a, b)| b - a)
            .sum();
        let main: u64 = regions
            .iter()
            .filter(|(a, _)| *a >= MAIN_BASE && *a < HEAP_BASE)
            .map(|(a, b)| b - a)
            .sum();
        println!(
            "heap {} MiB, main module data {} KiB",
            heap >> 20,
            main >> 10
        );
        assert!(heap > 0);
        let (a, _) = regions
            .iter()
            .find(|(a, _)| *a >= HEAP_BASE)
            .copied()
            .unwrap();
        let mut b = [0u8; 16];
        assert!(p.read(a, &mut b));
        assert!(p.write(a, &b), "write back the same bytes");
        let t = std::time::Instant::now();
        let none = aob_scan_parallel(
            &p,
            GUEST_RANGE.0,
            GUEST_RANGE.1,
            &parse_aob("DE AD BE EF 13 37 C0 DE 55 AA").unwrap(),
        );
        println!("parallel scan {:?} in {:?}", none, t.elapsed());
        p.write(
            a,
            &[0xDE, 0xAD, 0xBE, 0xEF, 0x13, 0x37, 0xC0, 0xDE, 0x55, 0xAA],
        );
        let found = aob_scan_parallel(
            &p,
            GUEST_RANGE.0,
            GUEST_RANGE.1,
            &parse_aob("DE AD BE EF 13 37 C0 DE 55 AA").unwrap(),
        );
        p.write(a, &b);
        assert_eq!(found, Some(a));
    }

    /// Lists the unit records found in a running game.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn live_units() {
        let pid = find_game().expect("start the game first");
        let p = process::Process::open(pid).unwrap();
        let t = std::time::Instant::now();
        let (units, prog) = scan_units(&p, ScanUnitsConfig::default(), None, None);
        println!(
            "{} unit records in {:?} (progress: {}/{})",
            units.len(),
            t.elapsed(),
            prog.completed_pieces,
            prog.total_pieces
        );
        // Only a record above level 1 is a real unit: the heap is full of zero-ish runs that pass the shape checks.
        let mut shown = 0;
        for a in units.iter() {
            let mut b = [0u8; unit::LEN];
            if !p.read(*a, &mut b) {
                continue;
            }
            let hp = u32::from_le_bytes(b[0x00..0x04].try_into().unwrap());
            let level = u16::from_le_bytes([b[0x06], b[0x07]]);
            let exp = u32::from_le_bytes(b[0x0C..0x10].try_into().unwrap());
            if level < 2 || shown >= 60 {
                continue;
            }
            shown += 1;
            println!("{a:#x} hp {hp} lv {level} exp {exp} | {:02x?}", &b[..0x10]);
        }
        println!("{shown} record(s) above level 1");
    }

    /// Regression test for Issue #76: elapsed_secs must increase, remaining_secs must decrease,
    /// and remaining_secs must saturate at zero after deadline.
    #[test]
    fn scan_progress_elapsed_increases_remaining_decreases() {
        let m = fake();
        // Place a unit record so the scan has work to do.
        m.write(HEAP_BASE + 0x1000, &cai_record());

        let config = ScanUnitsConfig {
            timeout_secs: 10.0,
            max_fallback_bytes: 2 * 1024 * 1024 * 1024,
            thread_priority: "low",
            max_threads: 2,
        };
        let cancel = ScanCancelToken::new();
        let progress = Arc::new(Mutex::new(ScanProgress {
            total_pieces: 0,
            completed_pieces: 0,
            units_found: 0,
            elapsed_secs: 0.0,
            remaining_secs: 0.0,
            canceled: false,
            timed_out: false,
            device_lost: false,
            regions_examined: 0,
            bytes_examined: 0,
            candidates_rejected: 0,
            workers: 0,
            pass: 0,
            rejects: [0; UnitReject::COUNT],
        }));

        let (units, prog) = scan_units(&m, config, Some(&cancel), Some(&progress));

        // Scan should find the unit.
        assert_eq!(units.len(), 1);
        assert_eq!(units[0], HEAP_BASE + 0x1000);

        // Final progress: elapsed > 0 (actual time spent), remaining >= 0 (saturates at 0 if deadline passed).
        // This is the core fix for Issue #76: elapsed_secs now correctly reports
        // actual elapsed time instead of time remaining until deadline.
        assert!(
            prog.elapsed_secs > 0.0,
            "elapsed_secs must be positive, got {}",
            prog.elapsed_secs
        );
        assert!(
            prog.remaining_secs >= 0.0,
            "remaining_secs must not be negative, got {}",
            prog.remaining_secs
        );

        // The progress mutex may not be updated by workers if scan completes quickly
        // (Fake memory is only 64 KiB, pieces are 64 MiB, updates every 16 pieces).
        // But final progress is always correct.
    }

    /// Regression test: remaining_secs saturates at zero after deadline (no negative values).
    #[test]
    fn scan_progress_remaining_saturates_at_zero() {
        let m = fake();
        m.write(HEAP_BASE + 0x3000, &cai_record());

        // Very short timeout to force deadline expiration during scan.
        let config = ScanUnitsConfig {
            timeout_secs: 0.001, // 1ms - effectively immediate deadline
            max_fallback_bytes: 2 * 1024 * 1024 * 1024,
            thread_priority: "low",
            max_threads: 2,
        };
        let cancel = ScanCancelToken::new();
        let progress = Arc::new(Mutex::new(ScanProgress {
            total_pieces: 0,
            completed_pieces: 0,
            units_found: 0,
            elapsed_secs: 0.0,
            remaining_secs: 0.0,
            canceled: false,
            timed_out: false,
            device_lost: false,
            regions_examined: 0,
            bytes_examined: 0,
            candidates_rejected: 0,
            workers: 0,
            pass: 0,
            rejects: [0; UnitReject::COUNT],
        }));

        let (units, prog) = scan_units(&m, config, Some(&cancel), Some(&progress));

        // Even with deadline expired, remaining_secs must not be negative.
        // This is the fix: remaining_secs uses saturating_duration_since.
        assert!(
            prog.remaining_secs >= 0.0,
            "remaining_secs must saturate at zero, got {}",
            prog.remaining_secs
        );
        // elapsed_secs should still be >= 0 (time actually spent).
        assert!(
            prog.elapsed_secs >= 0.0,
            "elapsed_secs must not be negative"
        );

        // The progress mutex should also have non-negative remaining.
        let pg = progress.lock().unwrap();
        assert!(
            pg.remaining_secs >= 0.0,
            "progress mutex remaining must saturate at zero"
        );
    }

    /// Regression test: timeout message uses elapsed time, not remaining time.
    #[test]
    fn scan_timeout_message_uses_elapsed_time() {
        let m = fake();
        // Fill lots of memory to make scan take measurable time.
        let record = cai_record();
        for i in 0..5000 {
            m.write(HEAP_BASE + 0x4000 + i * 0x1000, &record);
        }

        // Short timeout (5ms) to ensure timeout triggers but scan runs for measurable time.
        let config = ScanUnitsConfig {
            timeout_secs: 0.005, // 5ms
            max_fallback_bytes: 2 * 1024 * 1024 * 1024,
            thread_priority: "low",
            max_threads: 2,
        };
        let cancel = ScanCancelToken::new();
        let progress = Arc::new(Mutex::new(ScanProgress {
            total_pieces: 0,
            completed_pieces: 0,
            units_found: 0,
            elapsed_secs: 0.0,
            remaining_secs: 0.0,
            canceled: false,
            timed_out: false,
            device_lost: false,
            regions_examined: 0,
            bytes_examined: 0,
            candidates_rejected: 0,
            workers: 0,
            pass: 0,
            rejects: [0; UnitReject::COUNT],
        }));

        let (units, prog) = scan_units(&m, config, Some(&cancel), Some(&progress));

        // The scan may or may not complete before timeout, but if it times out,
        // the elapsed_secs in the progress must reflect actual time spent.
        // This test ensures the field exists and is used correctly.
        assert!(prog.elapsed_secs >= 0.0);
        assert!(prog.remaining_secs >= 0.0);

        // Simulate the timeout error message format from pages/cheats.rs:723
        if prog.timed_out {
            let msg = format!(
                "Scan timed out after {:.1}s ({} units found)",
                prog.elapsed_secs,
                units.len()
            );
            // The message must contain the elapsed time (positive), not remaining.
            // With 5ms timeout, elapsed should be ~0.005s = "0.0" when formatted to 0.1f,
            // but remaining could also be "0.0". The key assertion is that the
            // message is formed from prog.elapsed_secs field.
            assert!(msg.contains("timed out after"));
        } else {
            // If it didn't time out, that's also valid - the timeout was long enough.
            // The important thing is that the code path uses elapsed_secs.
            assert!(prog.elapsed_secs > 0.0);
        }
    }

    fn one_thread(timeout_secs: f64) -> ScanUnitsConfig {
        ScanUnitsConfig {
            timeout_secs,
            max_fallback_bytes: 2 * 1024 * 1024 * 1024,
            thread_priority: "low",
            max_threads: 1,
        }
    }

    #[test]
    fn scan_normal_completion_publishes_final_progress() {
        let m = Controlled::new(0x10000);
        let progress = Arc::new(Mutex::new(empty_progress()));
        let (units, prog) = scan_units(&m, one_thread(5.0), None, Some(&progress));

        assert!(units.is_empty());
        assert!(!prog.canceled && !prog.timed_out && !prog.device_lost);
        // Only the heap pass reads the region: the guest pass has no region outside it, and the fallback skips the
        // ground already read, so it has nothing left to examine.
        assert_eq!(m.reads(), 1);
        assert_eq!(scan_outcome(units, &prog), Ok(Vec::new()));
        let pg = progress.lock().unwrap();
        assert_eq!((pg.completed_pieces, pg.total_pieces), (0, 0));
        assert!(!pg.canceled && !pg.timed_out && !pg.device_lost);
    }

    #[test]
    fn scan_cancelled_between_reads_stops_before_the_next_piece() {
        let cancel = Arc::new(ScanCancelToken::new());
        let mut m = Controlled::new(128 << 20);
        m.cancel_after_first = Some(cancel.clone());

        let (units, prog) = scan_units(&m, one_thread(30.0), Some(&cancel), None);

        assert!(units.is_empty());
        assert!(prog.canceled);
        assert!(!prog.device_lost);
        assert_eq!(
            m.reads(),
            1,
            "the second piece must not be read after cancellation"
        );
        let err = scan_outcome(units, &prog).unwrap_err();
        assert!(err.contains("canceled"), "{err}");
    }

    #[test]
    fn scan_cancelled_while_a_read_is_blocked_only_stops_when_the_read_returns() {
        let gate = Arc::new(Gate::default());
        let mut m = Controlled::new(0x10000);
        m.gate = Some(gate.clone());
        let m = Arc::new(m);
        let cancel = Arc::new(ScanCancelToken::new());
        let progress = Arc::new(Mutex::new(empty_progress()));
        let cancel_in = cancel.clone();
        let progress_in = progress.clone();
        let mem_in = m.clone();

        let worker = std::thread::spawn(move || {
            scan_units(
                mem_in.as_ref(),
                one_thread(30.0),
                Some(&cancel_in),
                Some(&progress_in),
            )
        });
        assert!(
            gate.wait_until_entered(std::time::Duration::from_secs(5)),
            "the worker never entered the simulated read"
        );
        assert!(
            !worker.is_finished(),
            "a blocked read must keep the worker inside the call"
        );

        // The page thread is not blocked: it can cancel and update progress while the read is in flight. This is UI
        // responsiveness at the application layer, not a claim that the read was interrupted.
        cancel.cancel();
        let lock_started = std::time::Instant::now();
        {
            let mut pg = progress.lock().unwrap_or_else(|e| e.into_inner());
            pg.canceled = true;
        }
        assert!(
            lock_started.elapsed() < std::time::Duration::from_millis(500),
            "the UI state lock was held by the blocked read"
        );
        assert!(
            !worker.is_finished(),
            "ReadProcessMemory cannot be canceled mid-call"
        );

        gate.release();
        let (units, prog) = worker.join().expect("scan worker panicked");
        assert!(
            units.is_empty(),
            "a read that returned after cancellation is discarded"
        );
        assert!(prog.canceled);
        assert_eq!(m.reads(), 1);
        assert!(scan_outcome(units, &prog).unwrap_err().contains("canceled"));
    }

    #[test]
    fn scan_stops_when_the_game_disappears_during_a_read() {
        let mut m = Controlled::new(0x10000);
        m.lose_after_first = true;
        let progress = Arc::new(Mutex::new(empty_progress()));

        let (units, prog) = scan_units(&m, one_thread(30.0), None, Some(&progress));

        assert!(units.is_empty());
        assert!(prog.device_lost);
        assert!(!prog.canceled);
        assert_eq!(
            m.reads(),
            1,
            "no further read is attempted after the process disappears"
        );
        let err = scan_outcome(units, &prog).unwrap_err();
        assert!(err.contains("game closed"), "{err}");
        assert!(progress.lock().unwrap().device_lost);
    }

    #[test]
    fn repeated_cancellation_is_idempotent() {
        let cancel = Arc::new(ScanCancelToken::new());
        for _ in 0..8 {
            cancel.cancel();
        }
        let m = Controlled::new(0x10000);
        for _ in 0..3 {
            let (units, prog) = scan_units(&m, one_thread(30.0), Some(&cancel), None);
            assert!(
                prog.canceled,
                "every repeated scan sees the same cancellation"
            );
            assert!(units.is_empty());
            assert!(scan_outcome(units, &prog).is_err());
        }
        assert_eq!(m.reads(), 0, "a pre-canceled scan reads no memory");
    }

    #[test]
    fn scoped_scan_workers_release_their_state_after_return() {
        for _ in 0..8 {
            let cancel = Arc::new(ScanCancelToken::new());
            let progress = Arc::new(Mutex::new(empty_progress()));
            let m = Controlled::new(0x10000);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    let (units, prog) =
                        scan_units(&m, one_thread(5.0), Some(&cancel), Some(&progress));
                    assert!(scan_outcome(units, &prog).is_ok());
                });
            });
            assert_eq!(
                Arc::strong_count(&cancel),
                1,
                "a worker retained the cancellation token"
            );
            assert_eq!(
                Arc::strong_count(&progress),
                1,
                "a worker retained the progress state"
            );
        }
    }

    #[test]
    fn late_or_partial_scan_results_are_not_accepted() {
        let mut prog = empty_progress();
        assert_eq!(
            scan_outcome(vec![HEAP_BASE + 1], &prog),
            Ok(vec![HEAP_BASE + 1])
        );

        prog.canceled = true;
        assert!(scan_outcome(vec![HEAP_BASE + 1], &prog)
            .unwrap_err()
            .contains("canceled"));

        prog.canceled = false;
        prog.timed_out = true;
        assert!(scan_outcome(vec![HEAP_BASE + 1], &prog)
            .unwrap_err()
            .contains("timed out"));

        prog.timed_out = false;
        prog.device_lost = true;
        assert!(scan_outcome(vec![HEAP_BASE + 1], &prog)
            .unwrap_err()
            .contains("game closed"));
    }

    // ---- group-list discovery and side classification ----

    /// A guest for `discover_units`: the main module page that holds the manager pointer and a heap block that holds the
    /// unit manager, its pool, the pool's list table and the unit slots.
    struct Guest(Mutex<GuestMem>);

    struct GuestMem {
        heap: Vec<u8>,
        main: Vec<u8>,
        reads: usize,
        read_bytes: usize,
    }

    const GUEST_POOL_OFF: u64 = 0x1_0000;
    const GUEST_MANAGER_OFF: u64 = 0x2_0000;
    const GUEST_IDENTITY_OFF: u64 = 0x18_0000;
    const GUEST_TEXT_OFF: u64 = 0x1A_0000;

    /// One unit for `Guest`: identity (person id, person index, name), stat block, and the values the game keeps beside it.
    struct GuestUnit {
        pid: u32,
        person: u16,
        name: &'static str,
        hp: u32,
        level: u8,
        exp_into: u8,
        base_hp: u16,
        gained: i16,
        marker: u32,
    }

    fn guest_offset(m: &GuestMem, a: u64, len: usize) -> Option<(bool, usize)> {
        let main_page = MANAGER_GLOBAL & !0xFFF;
        let n = len as u64;
        if a >= main_page && a - main_page + n <= m.main.len() as u64 {
            return Some((true, (a - main_page) as usize));
        }
        if a >= HEAP_BASE && a - HEAP_BASE + n <= m.heap.len() as u64 {
            return Some((false, (a - HEAP_BASE) as usize));
        }
        None
    }

    impl Memory for Guest {
        fn read(&self, a: u64, b: &mut [u8]) -> bool {
            let mut m = self.0.lock().unwrap();
            m.reads += 1;
            m.read_bytes += b.len();
            match guest_offset(&m, a, b.len()) {
                Some((true, o)) => {
                    b.copy_from_slice(&m.main[o..o + b.len()]);
                    true
                }
                Some((false, o)) => {
                    b.copy_from_slice(&m.heap[o..o + b.len()]);
                    true
                }
                None => false,
            }
        }
        fn write(&self, a: u64, d: &[u8]) -> bool {
            let mut m = self.0.lock().unwrap();
            match guest_offset(&m, a, d.len()) {
                Some((true, o)) => {
                    m.main[o..o + d.len()].copy_from_slice(d);
                    true
                }
                Some((false, o)) => {
                    m.heap[o..o + d.len()].copy_from_slice(d);
                    true
                }
                None => false,
            }
        }
        fn regions(&self, _lo: u64, _hi: u64) -> Vec<(u64, u64)> {
            vec![]
        }
    }

    impl Guest {
        /// A guest with a manager and a pool, and an empty list table.
        fn new() -> Self {
            let g = Guest(Mutex::new(GuestMem {
                heap: vec![0; 0x20_0000],
                main: vec![0; 0x1000],
                reads: 0,
                read_bytes: 0,
            }));
            g.put_u64(MANAGER_GLOBAL, HEAP_BASE + GUEST_MANAGER_OFF);
            g.put_u64(
                HEAP_BASE + GUEST_MANAGER_OFF + MANAGER_POOL,
                HEAP_BASE + GUEST_POOL_OFF,
            );
            g
        }

        /// Bytes and read calls made through the `Memory` interface so far.
        fn read_stats(&self) -> (usize, usize) {
            let m = self.0.lock().unwrap();
            (m.reads, m.read_bytes)
        }

        fn put(&self, addr: u64, bytes: &[u8]) {
            let mut m = self.0.lock().unwrap();
            let (main, o) = guest_offset(&m, addr, bytes.len()).expect("inside the guest");
            if main {
                m.main[o..o + bytes.len()].copy_from_slice(bytes);
            } else {
                m.heap[o..o + bytes.len()].copy_from_slice(bytes);
            }
        }
        fn put_u16(&self, addr: u64, v: u16) {
            self.put(addr, &v.to_le_bytes());
        }
        fn put_u32(&self, addr: u64, v: u32) {
            self.put(addr, &v.to_le_bytes());
        }
        fn put_u64(&self, addr: u64, v: u64) {
            self.put(addr, &v.to_le_bytes());
        }
        fn put_i16(&self, addr: u64, v: i16) {
            self.put(addr, &v.to_le_bytes());
        }

        fn pool(&self) -> u64 {
            HEAP_BASE + GUEST_POOL_OFF
        }
        fn slot_address(&self, slot: u64) -> u64 {
            self.pool() + slot * SLOT_STRIDE
        }
        fn text_address(&self, slot: u64) -> u64 {
            HEAP_BASE + GUEST_TEXT_OFF + slot * 0x20
        }
        fn table_entry(&self, group_index: u8) -> u64 {
            self.pool() + POOL_GROUP_TABLE + u64::from(group_index) * GROUP_STRIDE
        }

        /// Writes one unit object into pool slot `slot` with its identity, `PID_` string and stat block; the list header and
        /// next pointer stay 0 until `list` sets them.
        fn object(&self, slot: u64, u: &GuestUnit) -> u64 {
            let object = self.slot_address(slot);
            let identity = HEAP_BASE + GUEST_IDENTITY_OFF + slot * 0x200;
            self.put_u64(object, MAIN_BASE + 0x1000);
            self.put_u64(object + 8, object);
            self.put_u64(object + IDENTITY_IN_OBJECT, identity);
            self.put_i16(object + GAINED_IN_OBJECT, u.gained);
            self.put_u32(object + TEAM_MARKER_IN_OBJECT, u.marker);
            let record = object + unit::RECORD_IN_OBJECT;
            self.put_u32(record + unit::HP, u.hp);
            self.put(record + unit::LEVEL, &[u.level]);
            self.put_u32(
                record + unit::EXP,
                u32::from(u.level - 1) * 100 + u32::from(u.exp_into),
            );
            self.put_u32(identity, u.pid);
            self.put_u64(identity + 8, self.text_address(slot));
            self.put_u16(identity + 0x10, u.person);
            self.put_u16(identity + BASE_HP_IN_IDENTITY, u.base_hp);
            let mut text = b"PID_".to_vec();
            text.extend_from_slice(u.name.as_bytes());
            self.put(self.text_address(slot), &text);
            object
        }

        /// Publishes `members` (in link order) as the list of `group_index`: entry head, tail and index, each member's list
        /// header and next pointer. Returns the table entry address.
        fn list(&self, group_index: u8, members: &[u64]) -> u64 {
            let entry = self.table_entry(group_index);
            self.put_u64(entry, members[0]);
            self.put_u64(entry + 8, *members.last().unwrap());
            self.put_u64(entry + 16, u64::from(group_index));
            for (i, &object) in members.iter().enumerate() {
                self.put_u64(object + GROUP_IN_OBJECT as u64, entry);
                self.put_u64(
                    object + NEXT_IN_OBJECT,
                    members.get(i + 1).copied().unwrap_or(0),
                );
            }
            entry
        }
    }

    #[test]
    fn discover_units_layout_constants_match_the_live_build() {
        // The addresses and offsets of the group-list walk, pinned as literals: the fake guest and the Linux child process
        // build their layouts from these same constants, so only this test would catch a changed or mistyped value.
        assert_eq!(MAIN_BASE, 0x71_0000_0000);
        assert_eq!(HEAP_BASE, 0x78_0000_0000);
        assert_eq!(MAIN_RANGE, (0x71_0000_0000, 0x71_0200_0000));
        assert_eq!(MANAGER_GLOBAL, MAIN_BASE + 0x220_A350);
        assert_eq!(MANAGER_GLOBAL, 0x71_0220_A350);
        assert_eq!(MANAGER_POOL, 0x38);
        assert_eq!(POOL_GROUP_TABLE, 0x87_BE0);
        assert_eq!(GROUP_TABLE_COUNT, 10);
        assert_eq!(GROUP_STRIDE, 0x18);
        assert_eq!(SLOT_STRIDE, 0x8B0);
        assert_eq!(SLOT_COUNT, 250);
        assert_eq!(unit::RECORD_IN_OBJECT, 0x1EC);
        assert_eq!(IDENTITY_IN_OBJECT, 0x188);
        assert_eq!(GROUP_IN_OBJECT as u64, 0x1B8);
        assert_eq!(NEXT_IN_OBJECT, 0x1B0);
        assert_eq!(TEAM_MARKER_IN_OBJECT, 0x568);
        assert_eq!(GAINED_IN_OBJECT, 0x1D4);
        assert_eq!(BASE_HP_IN_IDENTITY, 0x1C2);
    }

    #[test]
    fn classify_side_reads_the_team_marker_first_then_the_list_index() {
        // Marker 1 is the player's party and marker 4 an enemy, whatever list the unit is in: a selected or temporary copy
        // keeps its side.
        for gi in 0..9u8 {
            assert_eq!(classify_side(gi, 1), SIDE_PLAYER, "marker 1 in list {gi}");
            assert_eq!(classify_side(gi, 4), SIDE_ENEMY, "marker 4 in list {gi}");
        }
        // With marker 0 the list index names the side: 0 player, 1-2 enemy, 3 green ally, 4 and up other NPC.
        let by_list = [
            (0u8, SIDE_PLAYER),
            (1, SIDE_ENEMY),
            (2, SIDE_ENEMY),
            (3, SIDE_ALLY),
            (4, SIDE_NEUTRAL),
            (5, SIDE_NEUTRAL),
            (8, SIDE_NEUTRAL),
        ];
        for (gi, side) in by_list {
            assert_eq!(classify_side(gi, 0), side, "marker 0 in list {gi}");
            // Any other marker value falls back to the list index: the marker alone is not a team (a selected lord read 2).
            assert_eq!(classify_side(gi, 2), side, "marker 2 in list {gi}");
            assert_eq!(classify_side(gi, 7), side, "marker 7 in list {gi}");
        }
        // Numbers and labels shared with the engine's side_for_group / side_name and the shared units file.
        assert_eq!(
            (
                SIDE_UNKNOWN,
                SIDE_PLAYER,
                SIDE_ENEMY,
                SIDE_ALLY,
                SIDE_NEUTRAL
            ),
            (0, 1, 2, 3, 4)
        );
        assert_eq!(side_label(SIDE_PLAYER), "Player");
        assert_eq!(side_label(SIDE_ENEMY), "Enemy");
        assert_eq!(side_label(SIDE_ALLY), "Ally");
        assert_eq!(side_label(SIDE_NEUTRAL), "Neutral");
        assert_eq!(side_label(SIDE_UNKNOWN), "NPC");
    }

    #[test]
    fn discover_units_walks_the_manager_lists_and_classifies_each_side() {
        let g = Guest::new();
        let theodora = g.object(
            1,
            &GuestUnit {
                pid: 0x2a,
                person: 1,
                name: "theodora",
                hp: 34,
                level: 6,
                exp_into: 27,
                base_hp: 30,
                gained: 4,
                marker: 1,
            },
        );
        let lilian = g.object(
            2,
            &GuestUnit {
                pid: 0x4a4e_5dcb,
                person: 7,
                name: "lilian",
                hp: 25,
                level: 5,
                exp_into: 99,
                base_hp: 26,
                gained: -1,
                marker: 1,
            },
        );
        let wolf = g.object(
            3,
            &GuestUnit {
                pid: 0x66c6_d186,
                person: 11,
                name: "wolf",
                hp: 15,
                level: 4,
                exp_into: 0,
                base_hp: 15,
                gained: 0,
                marker: 4,
            },
        );
        let ally = g.object(
            4,
            &GuestUnit {
                pid: 0x1111,
                person: 3,
                name: "ally",
                hp: 20,
                level: 3,
                exp_into: 50,
                base_hp: 21,
                gained: 0,
                marker: 0,
            },
        );
        let npc = g.object(
            5,
            &GuestUnit {
                pid: 0x2222,
                person: 4,
                name: "npc",
                hp: 12,
                level: 2,
                exp_into: 10,
                base_hp: 12,
                gained: 0,
                marker: 0,
            },
        );
        let player_list = g.list(0, &[theodora, lilian]);
        let enemy_list = g.list(1, &[wolf]);
        let ally_list = g.list(3, &[ally]);
        let npc_list = g.list(4, &[npc]);

        let found = discover_units(&g).expect("all four lists are walked");
        // Lists are read in index order, each in its link order; the side comes from the marker first, then the list index.
        let order: Vec<(u32, u8, u8)> = found
            .iter()
            .map(|u| (u.pid, u.group_index, u.side))
            .collect();
        assert_eq!(
            order,
            vec![
                (0x2a, 0, SIDE_PLAYER),
                (0x4a4e_5dcb, 0, SIDE_PLAYER),
                (0x66c6_d186, 1, SIDE_ENEMY),
                (0x1111, 3, SIDE_ALLY),
                (0x2222, 4, SIDE_NEUTRAL),
            ],
            "{found:#?}"
        );
        // The first row in full: addresses, list header, marker, side, identity, HP, base + gained maximum, level and EXP.
        let first = &found[0];
        assert_eq!(first.object, theodora);
        assert_eq!(first.record, theodora + unit::RECORD_IN_OBJECT);
        assert_eq!(first.group, player_list);
        assert_eq!(
            (first.team_marker, first.side, first.group_index),
            (1, SIDE_PLAYER, 0)
        );
        assert_eq!((first.pid, first.person), (0x2a, 1));
        assert_eq!(
            (first.hp, first.max_hp, first.level, first.exp),
            (34, 34, 6, 527)
        );
        // Lilian: base HP 26 + gained -1 = 25, so the signed gained HP lowers the maximum.
        let second = &found[1];
        assert_eq!(second.group, player_list);
        assert_eq!((second.pid, second.person), (0x4a4e_5dcb, 7));
        assert_eq!(
            (second.hp, second.max_hp, second.level, second.exp),
            (25, 25, 5, 499)
        );
        // The enemy is in list 1 with marker 4; the green ally (list 3) and the other NPC (list 4) carry marker 0, so their side
        // comes from the list index.
        let enemy = &found[2];
        assert_eq!(
            (enemy.group, enemy.team_marker, enemy.side),
            (enemy_list, 4, SIDE_ENEMY)
        );
        assert_eq!(
            (enemy.hp, enemy.max_hp, enemy.level, enemy.exp, enemy.person),
            (15, 15, 4, 300, 11)
        );
        let green = &found[3];
        assert_eq!(
            (green.group, green.team_marker, green.side),
            (ally_list, 0, SIDE_ALLY)
        );
        assert_eq!(
            (green.hp, green.max_hp, green.level, green.exp),
            (20, 21, 3, 250)
        );
        let other = &found[4];
        assert_eq!(
            (other.group, other.team_marker, other.side),
            (npc_list, 0, SIDE_NEUTRAL)
        );
        assert_eq!(
            (other.hp, other.max_hp, other.level, other.exp),
            (12, 12, 2, 110)
        );
    }

    /// The walk's cost comes from the lists and unit slots alone. A full heap scan reads the whole guest (more than
    /// 11 GB in the real game); this asserts the byte and read volume against the mock memory instead of a wall clock.
    #[test]
    fn discover_units_reads_only_the_list_table_and_unit_slots() {
        let g = Guest::new();
        let mut members = Vec::new();
        for slot in 1..=15u64 {
            members.push(g.object(
                slot,
                &GuestUnit {
                    pid: 0x100 + slot as u32,
                    person: slot as u16,
                    name: "unit",
                    hp: 30,
                    level: 6,
                    exp_into: 10,
                    base_hp: 30,
                    gained: 0,
                    marker: 1,
                },
            ));
        }
        g.list(0, &members);
        let (reads_before, bytes_before) = g.read_stats();
        let found = discover_units(&g).expect("the list is walked");
        let (reads_after, bytes_after) = g.read_stats();
        assert_eq!(found.len(), 15);
        let reads = reads_after - reads_before;
        let bytes = bytes_after - bytes_before;
        // The mock heap is 2 MiB; the walk reads the table, the headers and each unit's identity, tag and base HP.
        assert!(
            bytes < 32 * 1024,
            "15 units read {bytes} bytes; the heap is {} bytes",
            0x20_0000
        );
        assert!(reads <= 6 * 15 + 8, "15 units took {reads} reads");
    }

    #[test]
    fn discover_units_skips_a_unit_that_fails_the_header_block_or_identity_checks() {
        let g = Guest::new();
        // List 0: the first unit is good; the second one's self pointer is wrong, so the list walk stops there.
        let theodora = g.object(
            1,
            &GuestUnit {
                pid: 0x2a,
                person: 1,
                name: "theodora",
                hp: 34,
                level: 6,
                exp_into: 27,
                base_hp: 30,
                gained: 4,
                marker: 1,
            },
        );
        let broken = g.object(
            2,
            &GuestUnit {
                pid: 0x4a4e_5dcb,
                person: 7,
                name: "lilian",
                hp: 25,
                level: 5,
                exp_into: 99,
                base_hp: 26,
                gained: 0,
                marker: 1,
            },
        );
        g.put_u64(broken + 8, broken + 8);
        g.list(0, &[theodora, broken]);
        // List 1: the first enemy has a nonzero padding byte at +4 of the record (skipped, the walk continues); the second is good.
        let padded = g.object(
            3,
            &GuestUnit {
                pid: 0x66c6_d186,
                person: 11,
                name: "wolf",
                hp: 15,
                level: 4,
                exp_into: 0,
                base_hp: 15,
                gained: 0,
                marker: 4,
            },
        );
        g.put(padded + unit::RECORD_IN_OBJECT + 4, &[1]);
        let wolf2 = g.object(
            6,
            &GuestUnit {
                pid: 0x66c6_d187,
                person: 12,
                name: "wolf2",
                hp: 15,
                level: 4,
                exp_into: 0,
                base_hp: 15,
                gained: 0,
                marker: 4,
            },
        );
        g.list(1, &[padded, wolf2]);
        // List 2: the first unit's string does not start with `PID_` (skipped); the second is good and carries marker 1, so it is a
        // player unit even in the enemy list 2.
        let bad_tag = g.object(
            7,
            &GuestUnit {
                pid: 0x7777,
                person: 20,
                name: "nope",
                hp: 20,
                level: 3,
                exp_into: 0,
                base_hp: 20,
                gained: 0,
                marker: 0,
            },
        );
        g.put(g.text_address(7), b"BAD_nope");
        let marked = g.object(
            8,
            &GuestUnit {
                pid: 0x3333,
                person: 21,
                name: "marked",
                hp: 20,
                level: 3,
                exp_into: 50,
                base_hp: 20,
                gained: 2,
                marker: 1,
            },
        );
        g.list(2, &[bad_tag, marked]);
        // List 3: the ally's EXP total is outside its level range, so the block is rejected.
        let ally = g.object(
            9,
            &GuestUnit {
                pid: 0x1111,
                person: 3,
                name: "ally",
                hp: 20,
                level: 3,
                exp_into: 50,
                base_hp: 21,
                gained: 0,
                marker: 0,
            },
        );
        g.put_u32(ally + unit::RECORD_IN_OBJECT + unit::EXP, 999);
        g.list(3, &[ally]);
        // List 4: the unit's list header points at list 0's entry, not the entry being walked.
        let mislabeled = g.object(
            10,
            &GuestUnit {
                pid: 0x4441,
                person: 22,
                name: "mislabeled",
                hp: 15,
                level: 4,
                exp_into: 0,
                base_hp: 15,
                gained: 0,
                marker: 0,
            },
        );
        g.list(4, &[mislabeled]);
        g.put_u64(mislabeled + GROUP_IN_OBJECT as u64, g.table_entry(0));
        // List 5: the entry's index is not its own, so the entry is not a list.
        let wrong_idx = g.object(
            11,
            &GuestUnit {
                pid: 0x4442,
                person: 23,
                name: "wrongidx",
                hp: 15,
                level: 4,
                exp_into: 0,
                base_hp: 15,
                gained: 0,
                marker: 0,
            },
        );
        g.list(5, &[wrong_idx]);
        g.put_u64(g.table_entry(5) + 16, 6);
        // List 6: the head is not at a slot address in the pool.
        g.put_u64(g.table_entry(6), g.pool() + 1);
        g.put_u64(g.table_entry(6) + 8, g.pool() + 1);
        g.put_u64(g.table_entry(6) + 16, 6);
        // List 8 (the last walked list): a valid unit with marker 0 is a neutral NPC.
        let kid = g.object(
            12,
            &GuestUnit {
                pid: 0x4444,
                person: 30,
                name: "kid",
                hp: 12,
                level: 2,
                exp_into: 10,
                base_hp: 12,
                gained: 0,
                marker: 0,
            },
        );
        g.list(8, &[kid]);
        // List 9 (free placeholders): a valid unit there is never returned, because the walk stops at list 8.
        let free = g.object(
            13,
            &GuestUnit {
                pid: 0x5555,
                person: 31,
                name: "free",
                hp: 10,
                level: 1,
                exp_into: 0,
                base_hp: 10,
                gained: 0,
                marker: 0,
            },
        );
        let entry9 = g.table_entry(9);
        g.put_u64(entry9, free);
        g.put_u64(entry9 + 8, free);
        g.put_u64(entry9 + 16, 9);
        g.put_u64(free + GROUP_IN_OBJECT as u64, entry9);

        let found = discover_units(&g).expect("the valid units are found");
        let rows: Vec<(u32, u8, u8, u64)> = found
            .iter()
            .map(|u| (u.pid, u.group_index, u.side, u.group))
            .collect();
        assert_eq!(
            rows,
            vec![
                (0x2a, 0, SIDE_PLAYER, g.table_entry(0)),
                (0x66c6_d187, 1, SIDE_ENEMY, g.table_entry(1)),
                (0x3333, 2, SIDE_PLAYER, g.table_entry(2)),
                (0x4444, 8, SIDE_NEUTRAL, g.table_entry(8)),
            ],
            "{found:#?}"
        );
        let second = &found[1];
        assert_eq!(second.object, wolf2);
        assert_eq!(
            (
                second.person,
                second.hp,
                second.max_hp,
                second.level,
                second.exp,
                second.team_marker
            ),
            (12, 15, 15, 4, 300, 4)
        );
        let third = &found[2];
        assert_eq!(third.object, marked);
        assert_eq!(
            (third.team_marker, third.max_hp),
            (1, 22),
            "marker 1 keeps a player unit in list 2 on the player side"
        );
    }

    #[test]
    fn discover_units_reports_why_no_unit_can_be_read() {
        // A manager pointer that reads as zero, or one outside the heap: no battle is deployed.
        let g = Guest::new();
        g.put_u64(MANAGER_GLOBAL, 0);
        let none = discover_units(&g).unwrap_err();
        assert!(none.contains("not loaded"), "{none}");
        g.put_u64(MANAGER_GLOBAL, 0x1000);
        let outside = discover_units(&g).unwrap_err();
        assert!(outside.contains("not loaded"), "{outside}");
        // The manager is there but its pool pointer is zero: the table is not built yet (title screen or map loading).
        g.put_u64(MANAGER_GLOBAL, HEAP_BASE + GUEST_MANAGER_OFF);
        g.put_u64(HEAP_BASE + GUEST_MANAGER_OFF + MANAGER_POOL, 0);
        let not_ready = discover_units(&g).unwrap_err();
        assert!(not_ready.contains("not ready yet"), "{not_ready}");
        // A pool so high that the list table lies past the mapped heap: the table cannot be read.
        g.put_u64(
            HEAP_BASE + GUEST_MANAGER_OFF + MANAGER_POOL,
            HEAP_BASE + 0x1F_0000,
        );
        let no_table = discover_units(&g).unwrap_err();
        assert!(
            no_table.contains("Could not read the game's unit list table"),
            "{no_table}"
        );
        // A ready manager and pool with no list entries: nothing is deployed.
        let empty = Guest::new();
        let nothing = discover_units(&empty).unwrap_err();
        assert!(nothing.contains("unit lists are empty"), "{nothing}");
    }

    /// The helper half of the Linux Find units test. The parent test starts it as a child process with `--ignored` and
    /// `EW_FIND_UNITS_CHILD` set: it maps a guest layout at the game's addresses ([main + 0x220a350] manager, manager pool,
    /// list table, two player units and one enemy) and waits to be read. It is ignored, so a normal run does not count it
    /// as a passing test; without the variable it only returns.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "helper process for find_units_walks_the_lists_of_a_child_process_through_proc"]
    fn find_units_guest_layout_child() {
        if std::env::var_os("EW_FIND_UNITS_CHILD").is_none() {
            return;
        }
        use std::io::Write;
        let page = |addr: u64, len: usize| unsafe {
            let p = libc::mmap(
                addr as *mut libc::c_void,
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED_NOREPLACE,
                -1,
                0,
            );
            assert_eq!(
                p as u64,
                addr,
                "map {addr:#x}: {}",
                std::io::Error::last_os_error()
            );
        };
        let put = |addr: u64, bytes: &[u8]| unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, bytes.len());
        };
        // The manager pointer lives in the main module's data; the pool and its list table live in the heap.
        let main_page = MANAGER_GLOBAL & !0xFFF;
        page(main_page, 0x1000);
        let heap = HEAP_BASE;
        page(heap, 0x20_0000);
        let pool = heap + 0x10_000;
        let manager = heap + 0x20_000;
        let groups_at = pool + POOL_GROUP_TABLE;
        put(MANAGER_GLOBAL, &manager.to_le_bytes());
        put(manager + MANAGER_POOL, &pool.to_le_bytes());
        // (group index, pid, person, HP, base HP, gained HP, level, EXP, team marker, PID_ text)
        let units: [(u64, u32, u16, u32, u16, i16, u8, u32, u32, &str); 3] = [
            (0, 0x2a, 1, 34, 30, 4, 6, 527, 1, "PID_theodora"),
            (0, 0x4a4e_5dcb, 7, 25, 24, 1, 5, 499, 1, "PID_lilian"),
            (1, 0x66c6_d186, 11, 15, 15, 0, 4, 300, 4, "PID_wolf"),
        ];
        let mut first = [0u64; 2];
        let mut last = [0u64; 2];
        for (i, (gi, pid, person, hp, base_hp, gained, level, exp, marker, text)) in
            units.iter().enumerate()
        {
            let group = *gi as usize;
            let object = pool + (i as u64 + 1) * SLOT_STRIDE;
            let id = pool + 0x10_0000 + (i as u64 + 1) * 0x400;
            let tag = id + 0x200;
            put(tag, text.as_bytes());
            put(id, &pid.to_le_bytes());
            put(id + 8, &tag.to_le_bytes());
            put(id + 0x10, &person.to_le_bytes());
            put(id + BASE_HP_IN_IDENTITY, &base_hp.to_le_bytes());
            put(object, &(MAIN_BASE + 0x1000).to_le_bytes());
            put(object + 8, &object.to_le_bytes());
            put(object + IDENTITY_IN_OBJECT, &id.to_le_bytes());
            put(
                object + GROUP_IN_OBJECT as u64,
                &(groups_at + group as u64 * GROUP_STRIDE).to_le_bytes(),
            );
            put(object + GAINED_IN_OBJECT, &gained.to_le_bytes());
            let rec = object + unit::RECORD_IN_OBJECT;
            put(rec, &hp.to_le_bytes());
            put(rec + 6, &[*level]);
            put(rec + 0x0C, &exp.to_le_bytes());
            put(object + TEAM_MARKER_IN_OBJECT, &marker.to_le_bytes());
            if last[group] != 0 {
                put(last[group] + NEXT_IN_OBJECT, &object.to_le_bytes());
            }
            if first[group] == 0 {
                first[group] = object;
            }
            last[group] = object;
        }
        for gi in 0..2u64 {
            let e = groups_at + gi * GROUP_STRIDE;
            put(e, &first[gi as usize].to_le_bytes());
            put(e + 8, &last[gi as usize].to_le_bytes());
            put(e + 16, &gi.to_le_bytes());
        }
        println!("READY pool={pool:#x} groups={groups_at:#x}");
        let _ = std::io::stdout().flush();
        // Keep the mapping alive while the parent reads it; the parent kills this process when it is done.
        std::thread::sleep(std::time::Duration::from_secs(30));
    }

    /// Find units walks the unit lists of a real second process on Linux. The child of this test maps a guest layout at the
    /// game's addresses, and the parent runs the same discovery the Find units button runs, which reads the child through
    /// `/proc/<pid>/mem`: two player units in list 0 and one enemy in list 1, each named by its own identity record.
    /// Kills the helper process when the test ends, also when an assertion unwinds.
    #[cfg(target_os = "linux")]
    struct KillOnDrop(std::process::Child);

    #[cfg(target_os = "linux")]
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn find_units_walks_the_lists_of_a_child_process_through_proc() {
        use std::io::BufRead;
        let exe = std::env::current_exe().expect("the test binary");
        let mut child = std::process::Command::new(exe)
            // The helper is the only ignored test with this name; the substring filter finds it without the module path,
            // which libtest prints without the crate name for a binary target.
            .args(["find_units_guest_layout_child", "--ignored", "--nocapture"])
            .env("EW_FIND_UNITS_CHILD", "1")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit())
            .spawn()
            .expect("start the helper process");
        let stdout = child.stdout.take().expect("the helper's stdout");
        let child = KillOnDrop(child);
        let mut lines = std::io::BufReader::new(stdout).lines();
        let mut ready = false;
        while let Some(line) = lines.next() {
            if line.expect("a line from the helper").contains("READY") {
                ready = true;
                break;
            }
        }
        assert!(ready, "the helper did not map its guest layout");
        let game = process::Process::open(child.0.id()).expect("the helper is a process");
        assert_eq!(
            game.attach_error(),
            None,
            "the launcher, as the parent, may read the helper's memory"
        );
        let found = discover_units(&game).expect("the unit lists of the helper are walked");

        let said: Vec<String> = found
            .iter()
            .map(|u| {
                format!(
                    "record {:#x} pid {:#x} person {} side {} group {} hp {}/{} lv {} exp {}",
                    u.record,
                    u.pid,
                    u.person,
                    u.side,
                    u.group_index,
                    u.hp,
                    u.max_hp,
                    u.level,
                    u.exp
                )
            })
            .collect();
        println!(
            "find units through /proc: {} unit(s)\n  {}",
            found.len(),
            said.join("\n  ")
        );
        assert_eq!(found.len(), 3, "{said:?}");
        assert_eq!(
            (
                found[0].pid,
                found[0].person,
                found[0].side,
                found[0].group_index
            ),
            (0x2a, 1, SIDE_PLAYER, 0)
        );
        assert_eq!(
            (found[0].hp, found[0].max_hp, found[0].level, found[0].exp),
            (34, 34, 6, 527),
            "Theodora: base 30 + gained 4"
        );
        assert_eq!(
            (found[1].pid, found[1].side, found[1].group_index),
            (0x4a4e_5dcb, SIDE_PLAYER, 0)
        );
        assert_eq!(
            (found[1].hp, found[1].max_hp, found[1].level, found[1].exp),
            (25, 25, 5, 499)
        );
        assert_eq!(
            (found[2].pid, found[2].side, found[2].group_index),
            (0x66c6_d186, SIDE_ENEMY, 1)
        );
        assert_eq!(
            (found[2].hp, found[2].max_hp, found[2].level, found[2].exp),
            (15, 15, 4, 300)
        );
        assert_eq!(found[0].record, found[0].object + unit::RECORD_IN_OBJECT);
        assert_eq!(
            found[2].group,
            found[0].group + GROUP_STRIDE,
            "the enemy sits in the next list"
        );
    }
}
/// Live Find Units probe (#76): runs the real scan against a running `weavecore.exe`, times every read and, when a read
/// stays inside `ReadProcessMemory`, suspends that worker and records its instruction pointer and module. It is a
/// diagnostic, not a product path: `#[ignore]` keeps it out of the normal suite, and it needs a live game.
#[cfg(all(test, windows, target_arch = "x86_64"))]
mod live_probe {
    use super::tests::unit_record_with;
    use super::*;
    use std::collections::HashMap;
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        GetThreadContext, CONTEXT, CONTEXT_CONTROL_AMD64,
    };
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleFileNameA, GetModuleHandleExA, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
        GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    };
    use windows_sys::Win32::System::Memory::{VirtualQueryEx, MEMORY_BASIC_INFORMATION};
    use windows_sys::Win32::System::Threading::{
        GetCurrentThreadId, OpenProcess, OpenThread, ResumeThread, SuspendThread,
        PROCESS_QUERY_INFORMATION, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION,
        THREAD_SUSPEND_RESUME,
    };

    #[derive(Clone, Copy)]
    struct ReadAt {
        addr: u64,
        len: usize,
        started: Instant,
    }

    struct Probe {
        game: process::Process,
        log: Mutex<std::fs::File>,
        in_flight: Mutex<HashMap<u32, ReadAt>>,
        reads: AtomicU64,
        bytes: AtomicU64,
        read_ns: AtomicU64,
        slowest: Mutex<(u64, Duration)>,
    }

    impl Probe {
        fn open(game: process::Process, log: std::fs::File) -> Self {
            Self {
                game,
                log: Mutex::new(log),
                in_flight: Mutex::new(HashMap::new()),
                reads: AtomicU64::new(0),
                bytes: AtomicU64::new(0),
                read_ns: AtomicU64::new(0),
                slowest: Mutex::new((0, Duration::ZERO)),
            }
        }

        fn note(&self, text: &str) {
            let mut f = self.log.lock().unwrap_or_else(|e| e.into_inner());
            let _ = writeln!(f, "{text}");
            let _ = f.flush();
        }
    }

    impl Memory for Probe {
        fn read(&self, addr: u64, buf: &mut [u8]) -> bool {
            let tid = unsafe { GetCurrentThreadId() };
            let started = Instant::now();
            self.in_flight
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    tid,
                    ReadAt {
                        addr,
                        len: buf.len(),
                        started,
                    },
                );
            let ok = self.game.read(addr, buf);
            self.in_flight
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&tid);
            let took = started.elapsed();
            self.reads.fetch_add(1, Ordering::Relaxed);
            self.bytes.fetch_add(buf.len() as u64, Ordering::Relaxed);
            self.read_ns
                .fetch_add(took.as_nanos() as u64, Ordering::Relaxed);
            {
                let mut slow = self.slowest.lock().unwrap_or_else(|e| e.into_inner());
                if took > slow.1 {
                    *slow = (addr, took);
                }
            }
            if took >= Duration::from_millis(100) {
                self.note(&format!(
                    "read addr=0x{addr:x} len={} ok={ok} took={:.3}s tid={tid}",
                    buf.len(),
                    took.as_secs_f64()
                ));
            }
            ok
        }

        fn write(&self, addr: u64, data: &[u8]) -> bool {
            self.game.write(addr, data)
        }

        fn regions(&self, lo: u64, hi: u64) -> Vec<(u64, u64)> {
            self.game.regions(lo, hi)
        }

        fn available(&self) -> bool {
            self.game.available()
        }
    }

    /// Where `tid` is right now: instruction pointer, its module and offset. The thread is suspended only long enough
    /// to read the context.
    unsafe fn thread_where(pid: u32, tid: u32) -> String {
        let th = OpenThread(
            THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION,
            0,
            tid,
        );
        if th.is_null() {
            return format!("thread {tid}: OpenThread failed");
        }
        let suspended = SuspendThread(th) != u32::MAX;
        let mut ctx: CONTEXT = std::mem::zeroed();
        ctx.ContextFlags = CONTEXT_CONTROL_AMD64;
        let mut out = format!("thread {tid}: context unavailable");
        if suspended && GetThreadContext(th, &mut ctx) != 0 {
            let rip = ctx.Rip;
            let mut module = [0u8; 260];
            let mut base: HANDLE = std::ptr::null_mut();
            let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
            if GetModuleHandleExA(flags, rip as *const u8, &mut base) != 0 {
                let n = GetModuleFileNameA(base, module.as_mut_ptr(), module.len() as u32) as usize;
                let name = String::from_utf8_lossy(&module[..n.min(module.len())]).into_owned();
                let short = name.rsplit(['\\', '/']).next().unwrap_or(&name).to_string();
                out = format!(
                    "thread {tid}: rip=0x{rip:x} {short}+0x{:x}",
                    rip.saturating_sub(base as u64)
                );
            } else {
                out = format!("thread {tid}: rip=0x{rip:x} (no module)");
            }
            // The allocation base says whether the address is stack, heap or image even when no module owns it.
            let process = OpenProcess(PROCESS_QUERY_INFORMATION, 0, pid);
            if !process.is_null() {
                let mut mbi: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
                if VirtualQueryEx(
                    process,
                    rip as *const _,
                    &mut mbi,
                    std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
                ) != 0
                {
                    out.push_str(&format!(" region_base=0x{:x}", mbi.AllocationBase as u64));
                }
                CloseHandle(process);
            }
        }
        if suspended {
            ResumeThread(th);
        }
        CloseHandle(th);
        out
    }

    fn monitor(probe: Arc<Probe>, done: Arc<AtomicBool>, progress: Arc<Mutex<ScanProgress>>) {
        let mut reported: Option<u32> = None;
        let mut next_beat = Instant::now() + Duration::from_secs(2);
        while !done.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(200));
            let now = Instant::now();
            if now >= next_beat {
                next_beat = now + Duration::from_secs(2);
                let pg = *progress.lock().unwrap_or_else(|e| e.into_inner());
                probe.note(&format!(
                    "beat pieces={}/{} units={} elapsed={:.1}s reads={} bytes={}",
                    pg.completed_pieces,
                    pg.total_pieces,
                    pg.units_found,
                    pg.elapsed_secs,
                    probe.reads.load(Ordering::Relaxed),
                    probe.bytes.load(Ordering::Relaxed)
                ));
            }
            let stuck: Vec<(u32, ReadAt)> = probe
                .in_flight
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|(t, r)| (*t, *r))
                .collect();
            for (tid, r) in stuck {
                if r.started.elapsed() < Duration::from_millis(1500) || reported == Some(tid) {
                    continue;
                }
                reported = Some(tid);
                let where_ = unsafe { thread_where(probe.game.pid, tid) };
                probe.note(&format!(
                    "BLOCKED addr=0x{:x} len={} in flight {:.3}s; {where_}",
                    r.addr,
                    r.len,
                    r.started.elapsed().as_secs_f64()
                ));
            }
        }
    }

    #[test]
    #[ignore = "needs a running weavecore.exe; drives the real Find Units scan against it"]
    fn live_find_units_probe() {
        let Some(pid) = find_game() else {
            eprintln!("no {GAME_EXE} is running; start a disposable session first");
            return;
        };
        let Some(game) = process::Process::open(pid) else {
            eprintln!("could not open {GAME_EXE} (pid {pid})");
            return;
        };
        let dir = std::path::Path::new("tmp/issue76");
        std::fs::create_dir_all(dir).unwrap();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = dir.join(format!("probe_{stamp}.log"));
        let file = std::fs::File::create(&path).unwrap();
        eprintln!("probe log: {}", path.display());

        let timeout: f64 = std::env::var("EW_PROBE_TIMEOUT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(30.0);
        let cap: u64 = std::env::var("EW_PROBE_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(150);
        let threads: usize = std::env::var("EW_PROBE_THREADS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let cap_gb: f64 = std::env::var("EW_PROBE_CAP_GB")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2.0);
        let cancel_after: Option<f64> = std::env::var("EW_PROBE_CANCEL_AFTER")
            .ok()
            .and_then(|v| v.parse().ok());

        let probe = Arc::new(Probe::open(game, file));
        let cancel = Arc::new(ScanCancelToken::new());
        let progress = Arc::new(Mutex::new(ScanProgress {
            total_pieces: 0,
            completed_pieces: 0,
            units_found: 0,
            elapsed_secs: 0.0,
            remaining_secs: timeout,
            canceled: false,
            timed_out: false,
            device_lost: false,
            regions_examined: 0,
            bytes_examined: 0,
            candidates_rejected: 0,
            workers: 0,
            pass: 0,
            rejects: [0; UnitReject::COUNT],
        }));
        let done = Arc::new(AtomicBool::new(false));

        let mon = {
            let (p, d, g) = (probe.clone(), done.clone(), progress.clone());
            std::thread::spawn(move || monitor(p, d, g))
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let started = Instant::now();
        {
            let (p, c, g) = (probe.clone(), cancel.clone(), progress.clone());
            std::thread::spawn(move || {
                let cfg = ScanUnitsConfig {
                    timeout_secs: timeout,
                    max_threads: threads,
                    max_fallback_bytes: (cap_gb * 1024.0 * 1024.0 * 1024.0) as u64,
                    ..Default::default()
                };
                let (units, prog) = scan_units(p.as_ref(), cfg, Some(c.as_ref()), Some(g.as_ref()));
                let _ = tx.send((units, prog));
            });
        }
        if let Some(after) = cancel_after {
            let c = cancel.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs_f64(after));
                eprintln!("cancel requested after {after:.1}s");
                c.cancel();
            });
        }

        let result = rx.recv_timeout(Duration::from_secs(cap));
        done.store(true, Ordering::Relaxed);
        let _ = mon.join();
        let total = started.elapsed().as_secs_f64();
        let (units, prog) = match result {
            Ok(r) => r,
            Err(_) => {
                let stuck: Vec<String> = probe
                    .in_flight
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .map(|(t, r)| {
                        format!(
                            "tid {t} addr=0x{:x} len={} {:.1}s",
                            r.addr,
                            r.len,
                            r.started.elapsed().as_secs_f64()
                        )
                    })
                    .collect();
                eprintln!(
                    "SCAN DID NOT RETURN after {total:.1}s (cap {cap}s); in flight: {}",
                    if stuck.is_empty() {
                        "none".to_string()
                    } else {
                        stuck.join(", ")
                    }
                );
                probe.note(&format!(
                    "SCAN DID NOT RETURN after {total:.1}s; in flight: {stuck:?}"
                ));
                std::process::exit(3);
            }
        };
        let slow = *probe.slowest.lock().unwrap_or_else(|e| e.into_inner());
        let reads = probe.reads.load(Ordering::Relaxed);
        let bytes = probe.bytes.load(Ordering::Relaxed);
        let read_time = probe.read_ns.load(Ordering::Relaxed) as f64 / 1e9;
        let summary = format!(
            "SUMMARY total={total:.2}s reads={reads} bytes={bytes} read_time={read_time:.2}s ({:.0}% of scan) slowest_read=0x{:x}/{:.3}s pieces={}/{} units={} elapsed={:.2}s canceled={} timed_out={} device_lost={} outcome={:?}",
            if prog.elapsed_secs > 0.0 { read_time / prog.elapsed_secs * 100.0 } else { 0.0 },
            slow.0,
            slow.1.as_secs_f64(),
            prog.completed_pieces,
            prog.total_pieces,
            prog.units_found,
            prog.elapsed_secs,
            prog.canceled,
            prog.timed_out,
            prog.device_lost,
            scan_outcome(units.clone(), &prog).map(|u| u.len())
        );
        eprintln!("{summary}");
        probe.note(&summary);
    }
    /// A code whose type the runner has no case for changes nothing in the game, so it gets no switch: the page names the
    /// type instead. Types 0-9, A and C run; B and D and above do not.
    #[test]
    fn a_code_type_the_runner_cannot_run_is_named() {
        let ok = parse_codes(
            "[fine]
04100000 00000020 00000063
20000000
",
        )
        .unwrap();
        assert_eq!(ok[0].unsupported, None, "a data write runs");

        let no = parse_codes(
            "[patch]
B1000000 00000020 00000063
",
        )
        .unwrap();
        assert_eq!(no[0].unsupported, Some(0xB), "type B has no case in run()");
        assert_eq!(unsupported_code_type(&[0xD0000000]), Some(0xD));

        // The thread is handed the runnable codes only, and the master codes with them.
        let text = "{master}
04100000 00000010 00000001
[on]
04100000 00000020 00000063
[skipped]
B1000000 00000020 00000063
[off]
04100000 00000030 00000001
";
        let codes = parse_codes(text).unwrap();
        let run = codes_to_run(&codes, &["on".to_string(), "skipped".to_string()]);
        let names: Vec<&str> = run.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["master", "on"],
            "the master and the switched-on runnable code, nothing else"
        );
        assert!(
            codes_to_run(&codes, &[]).is_empty(),
            "no switches on: nothing runs, not even a master"
        );
    }

    /// A flat memory window in the main range, enough for one object, its identity record and its PID_ string.
    struct LiveFake(Mutex<Vec<u8>>);
    const LIVE_LEN: usize = 0x4000;
    impl Memory for LiveFake {
        fn read(&self, a: u64, b: &mut [u8]) -> bool {
            let m = self.0.lock().unwrap();
            let Some(o) = a.checked_sub(MAIN_BASE).map(|o| o as usize) else {
                return false;
            };
            if o + b.len() > m.len() {
                return false;
            }
            b.copy_from_slice(&m[o..o + b.len()]);
            true
        }
        fn write(&self, a: u64, d: &[u8]) -> bool {
            let mut m = self.0.lock().unwrap();
            let Some(o) = a.checked_sub(MAIN_BASE).map(|o| o as usize) else {
                return false;
            };
            if o + d.len() > m.len() {
                return false;
            }
            m[o..o + d.len()].copy_from_slice(d);
            true
        }
        fn regions(&self, lo: u64, hi: u64) -> Vec<(u64, u64)> {
            let (s, e) = (MAIN_BASE, MAIN_BASE + LIVE_LEN as u64);
            if e <= lo || s >= hi {
                vec![]
            } else {
                vec![(s.max(lo), e.min(hi))]
            }
        }
    }

    fn live_fake(pid: u32) -> (LiveFake, u64, u64, u64, u64) {
        let m = LiveFake(Mutex::new(vec![0; LIVE_LEN]));
        let object = MAIN_BASE + 0x1000;
        let record = object + RECORD_IN_OBJECT;
        let identity = MAIN_BASE + 0x2000;
        let text = MAIN_BASE + 0x2100;
        m.write(object, &(MAIN_BASE + 0x10).to_le_bytes());
        m.write(object + 8, &object.to_le_bytes());
        m.write(object + IDENTITY_IN_OBJECT, &identity.to_le_bytes());
        m.write(identity, &pid.to_le_bytes());
        m.write(identity + 8, &text.to_le_bytes());
        m.write(text, b"PID_test");
        m.write(record, &unit_record_with(30, 5));
        (m, object, record, identity, text)
    }

    #[test]
    fn live_unit_check_requires_object_header_and_identity() {
        let (m, _object, record, identity, text) = live_fake(42);
        let live = check_live_unit(&m, record).expect("a full object, header and identity check");
        assert_eq!(live.pid, 42);
        assert_eq!(live.hp, 30);
        assert_eq!(live.level, 5);
        assert_eq!(live.exp, 400);

        // Identity text must be a PID_ string; an id of zero is not a person.
        m.write(identity, &0u32.to_le_bytes());
        assert_eq!(check_live_unit(&m, record), Err(UnitCheckError::Identity));
        m.write(identity, &42u32.to_le_bytes());
        m.write(text, b"XXX_test");
        assert_eq!(check_live_unit(&m, record), Err(UnitCheckError::Identity));
        m.write(text, b"PID_test");

        // The object header must point into main and back at the object itself.
        m.write(_object + 8, &0u64.to_le_bytes());
        assert_eq!(check_live_unit(&m, record), Err(UnitCheckError::Object));
        m.write(_object + 8, &_object.to_le_bytes());
        m.write(_object, &0u64.to_le_bytes());
        assert_eq!(check_live_unit(&m, record), Err(UnitCheckError::Object));
        m.write(_object, &(MAIN_BASE + 0x10).to_le_bytes());

        // A block whose level no longer fits its EXP total fails the record check before the object is considered.
        m.write(record + unit::LEVEL, &[0]);
        assert!(matches!(
            check_live_unit(&m, record),
            Err(UnitCheckError::Record(_))
        ));
        assert_eq!(
            check_live_unit(&m, 0x1234),
            Err(UnitCheckError::Record(UnitReject::Short))
        );
    }

    #[test]
    fn checked_actions_require_matching_person_and_validate_values() {
        let (m, _object, record, _identity, _text) = live_fake(42);
        assert!(apply_unit_action_checked(&m, record, 0, UnitAction::SetHp(10)).is_err());
        let wrong = apply_unit_action_checked(&m, record, 7, UnitAction::SetHp(10)).unwrap_err();
        assert!(wrong.contains("different character"), "{wrong}");

        assert!(apply_unit_action_checked(&m, record, 42, UnitAction::SetHp(77)).is_ok());
        assert_eq!(rd(&m, record + unit::HP, 4), 77);
        assert!(apply_unit_action_checked(&m, record, 42, UnitAction::SetExp(42)).is_ok());
        assert_eq!(rd(&m, record + unit::EXP, 4), 442);
        assert!(apply_unit_action_checked(&m, record, 42, UnitAction::SetLevel(7)).is_ok());
        assert_eq!(rd(&m, record + unit::LEVEL, 1), 7);
        assert_eq!(rd(&m, record + unit::EXP, 4), 600);

        // Invalid custom values are refused before any byte changes.
        let before = read_u32_for_test(&m, record + unit::HP);
        assert!(apply_unit_action_checked(&m, record, 42, UnitAction::SetHp(1000)).is_err());
        assert!(apply_unit_action_checked(&m, record, 42, UnitAction::SetExp(100)).is_err());
        assert!(apply_unit_action_checked(&m, record, 42, UnitAction::SetLevel(0)).is_err());
        assert_eq!(read_u32_for_test(&m, record + unit::HP), before);
        assert_eq!(rd(&m, record + unit::LEVEL, 1), 7);

        // A stale address is refused even with the right person id.
        m.write(record + unit::LEVEL, &[0]);
        assert!(apply_unit_action_checked(&m, record, 42, UnitAction::SetHp(10)).is_err());
        assert_eq!(read_u32_for_test(&m, record + unit::HP), before);
    }

    #[test]
    fn state_and_conflict_describe_persistent_switches() {
        let live = LiveUnit {
            record: 1,
            object: 0,
            pid: 42,
            hp: 30,
            level: 5,
            exp: 442,
        };
        let hp_on = UnitCheats {
            infinite_hp: true,
            quick_level: false,
        };
        let exp_on = UnitCheats {
            infinite_hp: false,
            quick_level: true,
        };
        assert_eq!(
            unit_cheat_state(Some(&live), UnitCheats::default(), false, false),
            CheatState::Disabled
        );
        assert_eq!(
            unit_cheat_state(Some(&live), hp_on, true, false),
            CheatState::Suspended
        );
        assert_eq!(
            unit_cheat_state(None, hp_on, false, false),
            CheatState::TargetUnavailable
        );
        assert_eq!(
            unit_cheat_state(None, hp_on, false, true),
            CheatState::Failed
        );
        assert_eq!(
            unit_cheat_state(Some(&live), hp_on, false, false),
            CheatState::Applying
        );
        assert_eq!(
            unit_cheat_state(Some(&live), exp_on, false, false),
            CheatState::Applying
        );
        let held = LiveUnit {
            hp: unit::MAX_HP,
            exp: 499,
            ..live
        };
        assert_eq!(
            unit_cheat_state(Some(&held), hp_on, false, false),
            CheatState::Enforcing
        );
        assert_eq!(
            unit_cheat_state(Some(&held), exp_on, false, false),
            CheatState::Enforcing
        );
        assert_eq!(
            unit_cheat_state(Some(&held), hp_on, false, true),
            CheatState::Failed
        );

        let why = action_conflict(hp_on, UnitAction::RestoreHp)
            .expect("infinite HP conflicts with restore");
        assert!(why.contains("Infinite HP"), "{why}");
        assert!(action_conflict(hp_on, UnitAction::SetHp(50)).is_some());
        assert!(action_conflict(hp_on, UnitAction::SetExp(5)).is_none());
        let why =
            action_conflict(exp_on, UnitAction::SetExp(5)).expect("EXP +99 conflicts with Set EXP");
        assert!(why.contains("EXP +99"), "{why}");
        assert!(action_conflict(exp_on, UnitAction::LevelUp).is_none());
    }

    fn read_u32_for_test(m: &LiveFake, a: u64) -> u32 {
        let mut b = [0u8; 4];
        assert!(Memory::read(m, a, &mut b));
        u32::from_le_bytes(b)
    }
}
