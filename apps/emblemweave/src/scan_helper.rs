//! Find Units, supervised (issue #76).
//!
//! `ReadProcessMemory` has no timeout, no cancellation and no asynchronous form. Measured against this game, one call
//! sat inside `ntdll!NtReadVirtualMemory` for 20 s while the scan's own 30 s deadline could only be checked between
//! reads; the worker thread and the launcher's unit list were held for that whole time, and the game dropped to 6 fps.
//!
//! The scan therefore runs in a single-use child of the launcher (`EmblemWeave.exe --scan-units-helper <pid> …`),
//! inside a Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. The launcher reads progress and the final address
//! list from the child's stdout and never calls `ReadProcessMemory` itself. Cancel, the deadline and a dropped scan
//! terminate the job: Windows then releases the child's handle and the copied pages, and a read that never returns
//! cannot hold the launcher. The child only ever reads the game (PROCESS_VM_READ/QUERY), so terminating it cannot
//! corrupt the save or the game state.
//!
//! The launcher falls back to the in-process scan when the helper cannot be started, so a locked-down machine still
//! gets a scan (with the old, uninterruptible-read behavior).

use crate::cheats::{self, ScanCancelToken, ScanProgress, ScanUnitsConfig};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// First argument of the single-use child process.
pub const HELPER_ARG: &str = "--scan-units-helper";

/// How long the launcher waits past the scan deadline before it terminates the helper. The helper enforces the same
/// deadline itself; the extra second covers starting up and the last progress write.
const KILL_GRACE: Duration = Duration::from_secs(1);

fn zero_progress(remaining: f64) -> ScanProgress {
    ScanProgress {
        total_pieces: 0,
        completed_pieces: 0,
        units_found: 0,
        elapsed_secs: 0.0,
        remaining_secs: remaining,
        canceled: false,
        timed_out: false,
        device_lost: false,
        regions_examined: 0,
        bytes_examined: 0,
        candidates_rejected: 0,
        workers: 0,
        pass: 0,
        rejects: [0; cheats::UnitReject::COUNT],
    }
}

fn publish(progress: Option<&Mutex<ScanProgress>>, next: &ScanProgress) {
    if let Some(p) = progress {
        let mut pg = p.lock().unwrap_or_else(|e| e.into_inner());
        *pg = *next;
    }
}

#[cfg(windows)]
struct HelperOutput {
    prog: ScanProgress,
    units: Option<Vec<u64>>,
}

#[cfg(windows)]
impl HelperOutput {
    fn apply(&mut self, line: &str, progress: Option<&Mutex<ScanProgress>>) {
        match win::parse(line) {
            Some(win::Event::Progress(p)) => {
                self.prog = p;
                publish(progress, &self.prog);
            }
            Some(win::Event::Done(units, p)) => {
                self.prog = p;
                self.units = Some(units);
            }
            None => {}
        }
    }
}

/// The launcher-side half of the helper: run one Find Units scan in a supervised child process.
///
/// Returns when the child finishes, when `cancel` is set, or at the deadline (plus a one-second grace). In the latter
/// two cases the child's Job Object is terminated, which is what makes the call return even if the child is inside a
/// `ReadProcessMemory` that never completes.
#[cfg(windows)]
pub fn scan_units_supervised(
    pid: u32,
    config: ScanUnitsConfig,
    cancel: Option<&ScanCancelToken>,
    progress: Option<&Mutex<ScanProgress>>,
) -> (Vec<u64>, ScanProgress) {
    scan_units_supervised_with_timeouts(pid, config, config, cancel, progress)
}

/// Supervises one helper scan with a separate helper configuration. Production passes the same config twice; a test
/// gives the helper a longer timeout so the supervisor's deadline, not the helper's own timeout, must stop it.
#[cfg(windows)]
fn scan_units_supervised_with_timeouts(
    pid: u32,
    supervisor: ScanUnitsConfig,
    helper: ScanUnitsConfig,
    cancel: Option<&ScanCancelToken>,
    progress: Option<&Mutex<ScanProgress>>,
) -> (Vec<u64>, ScanProgress) {
    let (start, deadline, prog) = begin_scan(supervisor.timeout_secs, progress);
    let Some(run) = win::spawn(pid, &helper) else {
        // No second process available: the in-process scan is the old behavior, including its uninterruptible read.
        return match cheats::process::Process::open(pid) {
            Some(p) => cheats::scan_units(&p, supervisor, cancel, progress),
            None => {
                let mut lost = prog;
                lost.device_lost = true;
                publish(progress, &lost);
                (Vec::new(), lost)
            }
        };
    };
    supervise_run(run, start, deadline, prog, cancel, progress)
}

#[cfg(windows)]
fn begin_scan(
    timeout_secs: f64,
    progress: Option<&Mutex<ScanProgress>>,
) -> (Instant, Instant, ScanProgress) {
    let start = Instant::now();
    let deadline = start + Duration::from_secs_f64(timeout_secs);
    let prog = zero_progress(timeout_secs);
    publish(progress, &prog);
    (start, deadline, prog)
}

#[cfg(windows)]
fn supervise_run(
    mut run: win::Run,
    start: Instant,
    deadline: Instant,
    prog: ScanProgress,
    cancel: Option<&ScanCancelToken>,
    progress: Option<&Mutex<ScanProgress>>,
) -> (Vec<u64>, ScanProgress) {
    let mut output = HelperOutput { prog, units: None };
    let mut canceled = false;
    let mut timed_out = false;
    let mut lost = false;

    loop {
        while let Some(line) = run.next_line() {
            output.apply(&line, progress);
        }
        if output.units.is_some() {
            break;
        }
        if cancel.is_some_and(ScanCancelToken::is_cancelled) {
            canceled = true;
            break;
        }
        if Instant::now() >= deadline + KILL_GRACE {
            timed_out = true;
            break;
        }
        if run.exited() {
            // The child can exit between its final line and this poll. Finish the job and join the
            // reader before draining: closing the job also stops any descendant that inherited the
            // stdout pipe, so the join reaches EOF even if the helper left a process behind.
            run.finish();
            while let Some(line) = run.next_line() {
                output.apply(&line, progress);
            }
            if output.units.is_none() {
                lost = true;
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    run.finish();
    let mut prog = output.prog;
    let units = output.units.unwrap_or_default();
    prog.total_pieces = prog.total_pieces.max(prog.completed_pieces);
    prog.units_found = units.len();
    prog.elapsed_secs = start.elapsed().as_secs_f64();
    prog.remaining_secs = deadline
        .saturating_duration_since(Instant::now())
        .as_secs_f64();
    // A killed helper never reports its own last state; the caller's request wins.
    prog.canceled = canceled || prog.canceled;
    prog.timed_out = prog.timed_out || (timed_out && !prog.canceled);
    prog.device_lost = prog.device_lost || lost;
    publish(progress, &prog);
    (units, prog)
}

/// Entry point of the single-use child. Reads the game, writes JSON lines to stdout and exits.
///
/// `timeout_secs`, `cap_bytes` and `threads` come from the launcher so a diagnostic run can reproduce the pre-0.1.43
/// uncapped read without changing the product default.
#[cfg(windows)]
pub fn helper_main(pid: u32, timeout_secs: f64, cap_bytes: u64, threads: usize) -> i32 {
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let Some(game) = cheats::process::Process::open(pid) else {
        return 2;
    };
    let config = ScanUnitsConfig {
        timeout_secs,
        max_fallback_bytes: cap_bytes,
        max_threads: threads,
        ..Default::default()
    };
    let progress = Arc::new(Mutex::new(zero_progress(timeout_secs)));
    let stop = Arc::new(AtomicBool::new(false));
    let printer = {
        let (p, s) = (progress.clone(), stop.clone());
        std::thread::spawn(move || {
            use std::sync::atomic::Ordering;
            while !s.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
                let pg = *p.lock().unwrap_or_else(|e| e.into_inner());
                println!("{}", win::json_progress(&pg));
                let _ = std::io::stdout().flush();
            }
        })
    };
    let (units, prog) = cheats::scan_units(&game, config, None, Some(progress.as_ref()));
    stop.store(true, Ordering::Relaxed);
    let _ = printer.join();
    println!("{}", win::json_done(&units, &prog));
    let _ = std::io::stdout().flush();
    0
}

#[cfg(not(windows))]
pub fn scan_units_supervised(
    pid: u32,
    config: ScanUnitsConfig,
    cancel: Option<&ScanCancelToken>,
    progress: Option<&Mutex<ScanProgress>>,
) -> (Vec<u64>, ScanProgress) {
    let _ = pid;
    let mut p = zero_progress(0.0);
    p.device_lost = true;
    let _ = (config, cancel, progress);
    (Vec::new(), p)
}

#[cfg(not(windows))]
pub fn helper_main(_pid: u32, _timeout_secs: f64, _cap_bytes: u64, _threads: usize) -> i32 {
    2
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
    };

    /// A helper process and the Job Object that owns it.
    pub struct Run {
        child: Child,
        job: Option<HANDLE>,
        lines: std::sync::mpsc::Receiver<String>,
        reader: Option<std::thread::JoinHandle<()>>,
        finished: bool,
    }

    pub enum Event {
        Progress(ScanProgress),
        Done(Vec<u64>, ScanProgress),
    }

    fn helper_exe() -> std::path::PathBuf {
        std::env::var_os("EW_HELPER_EXE")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::current_exe().ok())
            .unwrap_or_else(|| std::path::PathBuf::from("EmblemWeave.exe"))
    }

    unsafe fn job_with_kill_on_close() -> Option<HANDLE> {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return None;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            CloseHandle(job);
            return None;
        }
        Some(job)
    }

    unsafe fn assign(job: HANDLE, child: &Child) -> bool {
        let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, child.id());
        if process.is_null() {
            return false;
        }
        let ok = AssignProcessToJobObject(job, process) != 0;
        CloseHandle(process);
        ok
    }

    pub fn spawn(pid: u32, config: &ScanUnitsConfig) -> Option<Run> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let exe = helper_exe();
        if !exe.is_file() {
            return None;
        }
        let child = Command::new(&exe)
            .arg(HELPER_ARG)
            .arg(pid.to_string())
            .arg(format!("{:.3}", config.timeout_secs))
            .arg(config.max_fallback_bytes.to_string())
            .arg(config.max_threads.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .ok()?;
        adopt(child)
    }

    /// Put a started child into the kill-on-close job and pipe its stdout into the line channel. Tests use this with
    /// a child blocked on its own stdin so the supervisor deadline is exercised without the game.
    pub fn adopt(mut child: Child) -> Option<Run> {
        let job = unsafe {
            let job = job_with_kill_on_close();
            if let Some(j) = job {
                if !assign(j, &child) {
                    CloseHandle(j);
                    None
                } else {
                    Some(j)
                }
            } else {
                None
            }
        };
        let Some(stdout) = child.stdout.take() else {
            if let Some(j) = job {
                unsafe {
                    TerminateJobObject(j, 1);
                    CloseHandle(j);
                }
            }
            let _ = child.kill();
            let _ = child.wait();
            return None;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Some(Run {
            child,
            job,
            lines: rx,
            reader: Some(reader),
            finished: false,
        })
    }

    impl Run {
        pub fn next_line(&self) -> Option<String> {
            self.lines.try_recv().ok()
        }

        pub fn exited(&mut self) -> bool {
            matches!(self.child.try_wait(), Ok(Some(_)))
        }

        pub fn finish(&mut self) {
            if self.finished {
                return;
            }
            self.finished = true;
            if let Some(job) = self.job.take() {
                // KILL_ON_JOB_CLOSE: close the job first so a helper that still runs after its last line
                // cannot hold wait() open. The job kills the child and any descendants when it closes.
                unsafe { CloseHandle(job) };
            } else {
                let _ = self.child.kill();
            }
            let _ = self.child.wait();
            if let Some(reader) = self.reader.take() {
                let _ = reader.join();
            }
        }
    }

    impl Drop for Run {
        fn drop(&mut self) {
            self.finish();
        }
    }

    fn progress_json(p: &ScanProgress) -> serde_json::Value {
        serde_json::json!({
            "total_pieces": p.total_pieces,
            "completed_pieces": p.completed_pieces,
            "units_found": p.units_found,
            "elapsed_secs": p.elapsed_secs,
            "remaining_secs": p.remaining_secs,
            "canceled": p.canceled,
            "timed_out": p.timed_out,
            "device_lost": p.device_lost,
            "regions_examined": p.regions_examined,
            "bytes_examined": p.bytes_examined,
            "candidates_rejected": p.candidates_rejected,
            "workers": p.workers,
            "pass": p.pass,
            "rejects": p.rejects,
        })
    }

    pub fn json_progress(p: &ScanProgress) -> String {
        serde_json::json!({ "progress": progress_json(p) }).to_string()
    }

    pub fn json_done(units: &[u64], p: &ScanProgress) -> String {
        serde_json::json!({ "units": units, "progress": progress_json(p) }).to_string()
    }

    fn parse_progress(v: &serde_json::Value) -> Option<ScanProgress> {
        let p = v.as_object()?;
        let g = |k: &str| p.get(k).cloned().unwrap_or(serde_json::Value::Null);
        Some(ScanProgress {
            total_pieces: g("total_pieces").as_u64().unwrap_or(0) as usize,
            completed_pieces: g("completed_pieces").as_u64().unwrap_or(0) as usize,
            units_found: g("units_found").as_u64().unwrap_or(0) as usize,
            elapsed_secs: g("elapsed_secs").as_f64().unwrap_or(0.0),
            remaining_secs: g("remaining_secs").as_f64().unwrap_or(0.0),
            canceled: g("canceled").as_bool().unwrap_or(false),
            timed_out: g("timed_out").as_bool().unwrap_or(false),
            device_lost: g("device_lost").as_bool().unwrap_or(false),
            regions_examined: g("regions_examined").as_u64().unwrap_or(0) as usize,
            bytes_examined: g("bytes_examined").as_u64().unwrap_or(0),
            candidates_rejected: g("candidates_rejected").as_u64().unwrap_or(0) as usize,
            workers: g("workers").as_u64().unwrap_or(0) as usize,
            pass: g("pass").as_u64().unwrap_or(0).min(3) as u8,
            rejects: {
                let mut r = [0u32; cheats::UnitReject::COUNT];
                if let Some(list) = g("rejects").as_array() {
                    for (slot, v) in r.iter_mut().zip(list) {
                        *slot = v.as_u64().unwrap_or(0).min(u32::MAX as u64) as u32;
                    }
                }
                r
            },
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::time::{Duration, Instant};

        #[test]
        fn finish_kills_a_live_helper_through_its_job_before_waiting() {
            let child = Command::new("ping")
                .args(["-n", "30", "127.0.0.1"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("start a helper-shaped child");
            let job = unsafe { job_with_kill_on_close() };
            let job = job.filter(|j| unsafe { assign(*j, &child) });
            assert!(
                job.is_some(),
                "the child must belong to a kill-on-close job"
            );
            let (_tx, rx) = std::sync::mpsc::channel();
            let mut run = Run {
                child,
                job,
                lines: rx,
                reader: None,
                finished: false,
            };
            let start = Instant::now();
            run.finish();
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "finish waited for a live job child instead of closing the job"
            );
        }

        #[test]
        fn finish_keeps_the_final_line_after_the_child_exits() {
            let mut child = Command::new("cmd.exe")
                .args(["/C", "echo final-line"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("start a helper-shaped child");
            let stdout = child.stdout.take().expect("piped stdout");
            let (tx, rx) = std::sync::mpsc::channel();
            let reader = std::thread::spawn(move || {
                for line in std::io::BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            });
            let mut run = Run {
                child,
                job: None,
                lines: rx,
                reader: Some(reader),
                finished: false,
            };
            for _ in 0..200 {
                if run.exited() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(run.exited(), "the child exited");
            run.finish();
            assert_eq!(
                run.next_line().as_deref(),
                Some("final-line"),
                "finish kept the reader's final line"
            );
        }
    }

    pub fn parse(line: &str) -> Option<Event> {
        let v: serde_json::Value = serde_json::from_str(line).ok()?;
        let progress = v.get("progress").and_then(parse_progress);
        if let Some(units) = v.get("units").and_then(|u| u.as_array()) {
            let list: Vec<u64> = units.iter().filter_map(|u| u.as_u64()).collect();
            return Some(Event::Done(
                list,
                progress.unwrap_or_else(|| super::zero_progress(0.0)),
            ));
        }
        progress.map(Event::Progress)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Instant;

    fn game_pid() -> Option<u32> {
        let pid = crate::cheats::find_game()?;
        if std::env::var_os("EW_HELPER_EXE").is_none() {
            eprintln!("EW_HELPER_EXE is not set; build the launcher and point it at target/release/EmblemWeave.exe");
            return None;
        }
        Some(pid)
    }

    /// The pass and the reject tally survive the helper's JSON on the way back to the launcher; a launcher and a
    /// helper built on either side of this change must still understand each other's lines (missing keys read as zero).
    #[test]
    fn progress_json_carries_the_pass_and_the_reject_tally() {
        let mut p = zero_progress(1.0);
        p.pass = 3;
        p.rejects[cheats::UnitReject::Level.index()] = 7;
        let line = win::json_progress(&p);
        let back = match win::parse(&line) {
            Some(win::Event::Progress(q)) => q,
            _ => panic!("a progress line did not parse: {line}"),
        };
        assert_eq!(back.pass, 3);
        assert_eq!(back.rejects[cheats::UnitReject::Level.index()], 7);
        assert_eq!(back.total_pieces, p.total_pieces);

        let old = serde_json::json!({ "progress": { "units_found": 2, "elapsed_secs": 1.5 } })
            .to_string();
        let back = match win::parse(&old) {
            Some(win::Event::Progress(q)) => q,
            _ => panic!("a line without the new keys must still parse"),
        };
        assert_eq!(back.units_found, 2);
        assert_eq!(back.pass, 0);
        assert_eq!(back.rejects, [0; cheats::UnitReject::COUNT]);
    }

    #[test]
    fn done_line_keeps_its_units() {
        let mut output = HelperOutput {
            prog: zero_progress(1.0),
            units: None,
        };
        let line = win::json_done(&[0x1000u64, 0x2000], &output.prog);
        output.apply(&line, None);
        assert_eq!(output.units, Some(vec![0x1000, 0x2000]));
    }

    fn config(timeout: f64, cap: u64) -> ScanUnitsConfig {
        ScanUnitsConfig {
            timeout_secs: timeout,
            max_fallback_bytes: cap,
            ..Default::default()
        }
    }

    #[test]
    #[ignore = "needs a running weavecore.exe and EW_HELPER_EXE pointing at the built launcher"]
    fn supervised_scan_matches_the_in_process_scan_and_reaps_the_helper() {
        let Some(pid) = game_pid() else { return };
        let cfg = config(30.0, 2 << 30);
        let game = crate::cheats::process::Process::open(pid).expect("open the game");
        let (direct, direct_prog) = cheats::scan_units(&game, cfg, None, None);
        assert!(!direct_prog.device_lost && !direct_prog.timed_out);

        let progress = Mutex::new(zero_progress(30.0));
        let start = Instant::now();
        let (units, prog) = scan_units_supervised(pid, cfg, None, Some(&progress));
        let took = start.elapsed().as_secs_f64();
        eprintln!(
            "direct={} supervised={} taken={took:.2}s progress={prog:?}",
            direct.len(),
            units.len()
        );
        assert!(!prog.device_lost && !prog.timed_out && !prog.canceled);
        assert_eq!(
            units, direct,
            "the helper returns the same addresses as the in-process scan"
        );
        assert!(
            took < 20.0,
            "the capped scan finishes well inside the deadline"
        );
        // The helper is reaped inside the call; a second scan must be able to start immediately. The live game
        // changes while the tests run, so the second scan can return a different address set than the first one;
        // check that it completed a full pass and reported its result consistently.
        let (again, again_prog) = scan_units_supervised(pid, cfg, None, None);
        assert!(!again_prog.device_lost && !again_prog.timed_out && !again_prog.canceled);
        assert!(
            again_prog.total_pieces > 0 && again_prog.completed_pieces == again_prog.total_pieces,
            "the second scan completes the pass: {}/{} pieces",
            again_prog.completed_pieces,
            again_prog.total_pieces
        );
        if !direct.is_empty() {
            assert!(
                !again.is_empty(),
                "the second scan still sees the battle's units"
            );
        }
        assert_eq!(again_prog.units_found, again.len());
        assert!(
            again.windows(2).all(|pair| pair[0] < pair[1]),
            "the helper returns sorted, unique addresses"
        );
    }

    #[test]
    #[ignore = "needs a running weavecore.exe and EW_HELPER_EXE"]
    fn cancel_mid_scan_terminates_the_helper_promptly() {
        let Some(pid) = game_pid() else { return };
        // 64 GiB cap: the scan reaches the same 30 GB the 0.1.42 build read, where a single read blocks for ~20 s.
        let cancel = Arc::new(ScanCancelToken::new());
        let c = cancel.clone();
        let after: f64 = std::env::var("EW_CANCEL_AFTER")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.0);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs_f64(after));
            c.cancel();
        });
        let start = Instant::now();
        let (units, prog) = scan_units_supervised(pid, config(30.0, 64 << 30), Some(&cancel), None);
        let took = start.elapsed().as_secs_f64();
        eprintln!(
            "canceled units={} taken={took:.2}s progress={prog:?}",
            units.len()
        );
        assert!(prog.canceled, "the scan reports the cancellation");
        assert!(
            took < 6.0,
            "a cancel must not wait for a blocked read (took {took:.2}s)"
        );
    }

    #[test]
    fn the_deadline_kills_a_helper_blocked_in_a_read() {
        use std::process::{Command, Stdio};
        let mut command = Command::new("cmd.exe");
        command
            .args(["/C", "set /p waiting="])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let child = command.spawn().expect("start the blocked helper");
        let helper_pid = child.id();
        let run = win::adopt(child).expect("put the blocked helper in a job");
        // The child blocks on its stdin read because this process keeps the pipe's write end open in Run.child.
        std::thread::sleep(Duration::from_millis(100));
        let timeout = 0.3;
        let (start, deadline, prog) = begin_scan(timeout, None);
        let (units, prog) = supervise_run(run, start, deadline, prog, None, None);
        let took = start.elapsed().as_secs_f64();
        eprintln!(
            "blocked_read units={} taken={took:.2}s progress={prog:?}",
            units.len()
        );
        assert!(
            prog.timed_out,
            "the supervisor reports the deadline: {prog:?}"
        );
        assert!(
            !prog.canceled && !prog.device_lost,
            "the deadline is reported as a timeout, not a cancel or loss: {prog:?}"
        );
        assert!(
            units.is_empty(),
            "a timed-out helper returns no address list"
        );
        assert_eq!(prog.units_found, 0);
        let grace = KILL_GRACE.as_secs_f64();
        assert!(
            took >= timeout + grace - 0.2,
            "the supervisor killed the blocked helper before deadline plus grace (took {took:.2}s)"
        );
        assert!(
            took < timeout + grace + 2.0,
            "the deadline plus grace must return promptly (took {took:.2}s)"
        );
        assert!(
            !cheats::process::pids().is_some_and(|pids| pids.contains(&helper_pid)),
            "the supervisor reaped the blocked child"
        );
    }

    #[test]
    #[ignore = "needs a running weavecore.exe and EW_HELPER_EXE"]
    fn the_deadline_kills_a_live_helper_that_is_still_reading() {
        let Some(pid) = game_pid() else { return };
        // The supervisor gets a 0.3 s deadline while the helper gets 60 s, so the helper cannot end early from its
        // own timeout, startup timing, or an early heap match. The supervisor must close the job while the helper is
        // still reading the real game.
        let timeout = 0.3;
        let progress = Mutex::new(zero_progress(timeout));
        let start = Instant::now();
        let (units, prog) = scan_units_supervised_with_timeouts(
            pid,
            config(timeout, 64 << 30),
            config(60.0, 64 << 30),
            None,
            Some(&progress),
        );
        let took = start.elapsed().as_secs_f64();
        eprintln!(
            "deadline units={} taken={took:.2}s progress={prog:?}",
            units.len()
        );
        assert!(
            prog.timed_out,
            "the supervisor reports the deadline: {prog:?}"
        );
        assert!(
            !prog.device_lost && !prog.canceled,
            "the deadline is reported as a timeout, not a loss or cancel: {prog:?}"
        );
        assert!(
            prog.total_pieces > 0 && prog.completed_pieces > 0,
            "the helper was reading pieces when the deadline passed: {prog:?}"
        );
        assert!(
            prog.completed_pieces < prog.total_pieces,
            "the helper had not finished the pass before the deadline: {prog:?}"
        );
        assert!(
            units.is_empty(),
            "a timed-out helper returns no address list: {} addresses",
            units.len()
        );
        assert_eq!(prog.units_found, 0);
        let grace = KILL_GRACE.as_secs_f64();
        assert!(
            took >= timeout + grace - 0.2,
            "the supervisor killed the helper before the deadline plus grace (took {took:.2}s)"
        );
        assert!(
            took < timeout + grace + 2.0,
            "the deadline plus grace must return promptly (took {took:.2}s)"
        );
    }

    #[test]
    #[ignore = "needs a running weavecore.exe and EW_HELPER_EXE; terminates the game"]
    fn the_game_exiting_mid_scan_is_device_lost_and_reaps_the_helper() {
        let Some(pid) = game_pid() else { return };
        std::thread::spawn(move || {
            use windows_sys::Win32::Foundation::CloseHandle;
            use windows_sys::Win32::System::Threading::{
                OpenProcess, TerminateProcess, PROCESS_TERMINATE,
            };
            std::thread::sleep(Duration::from_secs(1));
            unsafe {
                let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
                if !h.is_null() {
                    TerminateProcess(h, 1);
                    CloseHandle(h);
                }
            }
        });
        let start = Instant::now();
        let (units, prog) = scan_units_supervised(pid, config(30.0, 64 << 30), None, None);
        let took = start.elapsed().as_secs_f64();
        eprintln!(
            "device_lost units={} taken={took:.2}s progress={prog:?}",
            units.len()
        );
        assert!(prog.device_lost, "the scan reports the game is gone");
        assert!(
            took < 8.0,
            "a lost game must not hold the launcher (took {took:.2}s)"
        );
    }
}
