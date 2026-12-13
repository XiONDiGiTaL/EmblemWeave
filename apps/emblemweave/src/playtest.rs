//! `--play`: start the game from a command line and report what it proved.
//!
//! The Play button needs a click, and a Wayland session cannot be driven by input
//! injection. This command starts the game through the same `engine::play` the button
//! calls, so the launcher stays the game's parent: the kernel's ptrace scope lets a
//! parent read its child, which is what the cheat backend needs. Then it reports the
//! two facts that a person would otherwise have to look at the screen to learn:
//!
//! - gameplay: the engine logged a presented frame rate (`gfx: fps N`);
//! - cheats: the cheat backend opened the game's memory and read a page of it.
//!
//! It writes nothing into the game's memory and switches no code on: this is a check,
//! not a change. The game keeps running when the command exits.

use crate::cheats::Memory;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The flag that asks for this run.
pub const ARG: &str = "--play";
/// How long to wait for the first presented frame, in seconds.
const WAIT_ARG: &str = "--play-wait";
/// Where to write the report instead of the launcher's `logs` folder.
const REPORT_ARG: &str = "--play-report";
/// A cold start on a slow PC takes about a minute to present its first frame.
const DEFAULT_WAIT_SECS: u64 = 180;
/// How long the game process may take to appear. It is the executable spawn itself,
/// so this only has to cover a slow disk.
const PROCESS_GRACE: Duration = Duration::from_secs(30);

/// What the command line asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// How long to wait for a presented frame.
    pub wait: Duration,
    /// The report file, or `None` for `logs/play-<stamp>.log`.
    pub report: Option<PathBuf>,
}

/// The options when `--play` is present, otherwise `None`. A missing or unusable value
/// falls back to the default instead of failing: starting the game is the useful part.
pub fn options_from(args: &[String]) -> Option<Options> {
    if !args.iter().any(|a| a == ARG) {
        return None;
    }
    let wait = args
        .iter()
        .position(|a| a == WAIT_ARG)
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .unwrap_or(DEFAULT_WAIT_SECS);
    let report = args
        .iter()
        .position(|a| a == REPORT_ARG)
        .and_then(|i| args.get(i + 1))
        .filter(|s| !s.starts_with("--"))
        .map(PathBuf::from);
    Some(Options {
        wait: Duration::from_secs(wait),
        report,
    })
}

/// What this run found. Every field is evidence: a reported fact, not a guess.
#[derive(Debug, Default)]
pub struct Report {
    pub pid: Option<u32>,
    /// The engine's newest presented frame rate.
    pub fps: Option<f32>,
    /// How many `gfx: fps` lines this launch wrote.
    pub frame_lines: usize,
    /// Why the game's memory cannot be read, when it cannot.
    pub attach: Option<String>,
    /// Writable regions of the game's memory between the guest bases.
    pub regions: usize,
    /// Their total size in bytes.
    pub bytes: u64,
    /// Whether a page of that memory could be read.
    pub read_ok: bool,
    /// Whether the game process is still there at the end.
    pub alive: bool,
    /// The engine log this run read.
    pub log: Option<PathBuf>,
    /// How long the run waited for a frame.
    pub waited: Duration,
    /// The engine's last log line, so a failed start reports its own reason.
    pub last_log_line: Option<String>,
}

impl Report {
    /// The checks that did not hold, in the order a reader needs them. Empty means the
    /// run passed.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.pid.is_none() {
            out.push("the game did not start".to_string());
            return out;
        }
        if self.frame_lines == 0 {
            let hint = match &self.last_log_line {
                Some(line) => format!(": {line}"),
                None => ": read the game log for why".to_string(),
            };
            out.push(format!(
                "the engine presented no frame in {} s{hint}",
                self.waited.as_secs()
            ));
        }
        if !self.alive {
            out.push("the game exited before this check finished".to_string());
        }
        if let Some(error) = &self.attach {
            out.push(format!("cheat memory is not readable: {error}"));
        } else if self.regions == 0 {
            out.push("the game's memory has no guest region to read yet".to_string());
        } else if !self.read_ok {
            out.push("a guest page could not be read back".to_string());
        }
        out
    }

    /// Both checks held.
    pub fn ok(&self) -> bool {
        self.problems().is_empty()
    }

    /// The report as `key=value` lines, the same shape the other task logs use.
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![
            format!(
                "pid={}",
                self.pid.map(|p| p.to_string()).unwrap_or_default()
            ),
            format!("alive={}", yes_no(self.alive)),
            format!("frames_logged={}", self.frame_lines),
            format!(
                "fps={}",
                self.fps.map(|f| format!("{f:.1}")).unwrap_or_default()
            ),
            format!("waited_seconds={}", self.waited.as_secs()),
            format!("attach={}", self.attach.as_deref().unwrap_or("ok")),
            format!("guest_regions={}", self.regions),
            format!("guest_mib={}", self.bytes >> 20),
            format!("read={}", yes_no(self.read_ok)),
            format!(
                "log={}",
                self.log
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            ),
        ];
        for problem in self.problems() {
            out.push(format!("problem={problem}"));
        }
        out.push(format!(
            "result={}",
            if self.ok() { "pass" } else { "fail" }
        ));
        out
    }
}

fn yes_no(value: bool) -> &'static str {
    if value {
        "yes"
    } else {
        "no"
    }
}

/// How many times the engine wrote its once-a-second frame-rate line.
fn frame_lines(text: &str) -> usize {
    text.matches("gfx: fps ").count()
}

/// The newest frame rate in `text`, from the engine's `gfx: fps N` line.
fn last_fps(text: &str) -> Option<f32> {
    let tail = text.rsplit("gfx: fps ").next()?;
    let number = tail
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .next()
        .unwrap_or_default();
    number.parse().ok()
}

/// The part of `path` this launch wrote: everything past `from`.
fn new_log_text(path: Option<&Path>, from: u64) -> String {
    let Some(path) = path else {
        return String::new();
    };
    let Ok(bytes) = std::fs::read(path) else {
        return String::new();
    };
    let from = usize::try_from(from).unwrap_or(usize::MAX);
    let tail = bytes.get(from..).unwrap_or_default();
    String::from_utf8_lossy(tail).into_owned()
}

/// Wait for the game process the launch started.
fn wait_for_process() -> Result<u32, String> {
    let deadline = Instant::now() + PROCESS_GRACE;
    loop {
        if let Some(pid) = crate::cheats::process::find(crate::cheats::GAME_EXE) {
            return Ok(pid);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "no {} process appeared within {} s; the launcher log and the game log say why",
                crate::cheats::GAME_EXE,
                PROCESS_GRACE.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Wait for the engine to log a presented frame, and report what it read. A game that
/// exits ends the wait at once: there is nothing left to wait for, and the reason is in
/// its own log.
fn wait_for_frames(
    log: Option<&Path>,
    from: u64,
    wait: Duration,
    alive: &dyn Fn() -> bool,
) -> (usize, Option<f32>) {
    let started = Instant::now();
    loop {
        let text = new_log_text(log, from);
        let lines = frame_lines(&text);
        if lines > 0 {
            return (lines, last_fps(&text));
        }
        if started.elapsed() >= wait || !alive() {
            return (0, None);
        }
        std::thread::sleep(Duration::from_millis(1000));
    }
}

/// The last line the engine wrote that says something, so a failed start reports the
/// engine's own reason instead of only that it failed.
fn last_log_line(text: &str) -> Option<String> {
    text.lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.trim().to_string())
}

/// Done for the game `pid`: what the cheat backend makes of it, and whether a page of
/// its memory reads back.
fn probe_memory(report: &mut Report, pid: u32) {
    let Some(game) = crate::cheats::process::Process::open(pid) else {
        report.attach = Some(format!("process {pid} is gone"));
        return;
    };
    report.alive = game.alive();
    report.attach = game.attach_error();
    if report.attach.is_some() {
        return;
    }
    let regions = game.regions(crate::cheats::GUEST_RANGE.0, crate::cheats::GUEST_RANGE.1);
    report.regions = regions.len();
    report.bytes = regions.iter().map(|(a, b)| b - a).sum();
    if let Some((at, _)) = regions.first() {
        let mut buf = [0u8; 8];
        report.read_ok = game.read(*at, &mut buf);
    }
}

/// Start the game the way Play does, then fill in the evidence.
fn start_and_probe(options: &Options) -> Result<Report, String> {
    if crate::platform::game_running() {
        return Err("the game is already running: close it, then run this again".into());
    }
    // The repair the Play button does is a launcher job with progress and a window. Say
    // so instead of refusing with the engine's own sentence about a packed file.
    if let Some(packed) = crate::engine::packed_package_without_overlay() {
        return Err(format!(
            "{} keeps some of its files packed, and the launcher writes them before a start: press Play once, then run this again",
            packed.display()
        ));
    }
    let (config, _warning) = crate::config::Config::load();
    let log = crate::engine::run_dir().map(|dir| dir.join("fefw.log"));
    let from = log
        .as_ref()
        .and_then(|path| std::fs::metadata(path).ok())
        .map_or(0, |m| m.len());
    // The same call the Play button makes: every check, the ini files, the save
    // preflight, and the spawn. `allow_empty` stays false: starting a new game is a
    // decision the player makes in the launcher, not a flag on a check.
    crate::engine::play(&config, false)?;
    let pid = wait_for_process()?;
    let started = Instant::now();
    let (frame_lines, fps) = wait_for_frames(log.as_deref(), from, options.wait, &|| {
        crate::cheats::process::Process::open(pid).is_some_and(|game| game.alive())
    });
    let tail = new_log_text(log.as_deref(), from);
    let mut report = Report {
        pid: Some(pid),
        fps,
        frame_lines,
        log,
        waited: started.elapsed(),
        last_log_line: last_log_line(&tail),
        ..Report::default()
    };
    probe_memory(&mut report, pid);
    Ok(report)
}

/// Where the report goes: the path asked for, or `logs/play-<stamp>.log`.
fn report_path(options: &Options) -> Option<PathBuf> {
    if let Some(path) = options.report.clone() {
        return Some(path);
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    crate::jobs::log_dir().map(|dir| dir.join(format!("play-{stamp}.log")))
}

/// `--play`: run the check, print it, write it, and answer with the exit code. 0 means
/// the game presented a frame and its memory read back; 1 means it did not; 2 means the
/// command could not start the game at all.
pub fn run(args: &[String]) -> i32 {
    let Some(options) = options_from(args) else {
        return 1;
    };
    let report = match start_and_probe(&options) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("--play: {error}");
            return 2;
        }
    };
    for line in report.lines() {
        println!("{line}");
    }
    if let Some(path) = report_path(&options) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text = report.lines().join("\n") + "\n";
        if let Err(error) = std::fs::write(&path, text) {
            eprintln!(
                "--play: the report could not be written to {}: {error}",
                path.display()
            );
        } else {
            println!("report={}", path.display());
        }
    }
    if report.ok() {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_flag_is_what_asks_for_this_run() {
        assert!(options_from(&args(&["EmblemWeave"])).is_none());
        assert!(options_from(&args(&["EmblemWeave", "--play"])).is_some());
    }

    #[test]
    fn the_wait_defaults_and_can_be_shortened() {
        let plain = options_from(&args(&["EmblemWeave", "--play"])).unwrap();
        assert_eq!(plain.wait, Duration::from_secs(DEFAULT_WAIT_SECS));
        let short = options_from(&args(&["EmblemWeave", "--play", "--play-wait", "5"])).unwrap();
        assert_eq!(short.wait, Duration::from_secs(5));
        // A value that cannot be a wait falls back instead of refusing to start the game.
        let broken =
            options_from(&args(&["EmblemWeave", "--play", "--play-wait", "soon"])).unwrap();
        assert_eq!(broken.wait, Duration::from_secs(DEFAULT_WAIT_SECS));
        let zero = options_from(&args(&["EmblemWeave", "--play", "--play-wait", "0"])).unwrap();
        assert_eq!(zero.wait, Duration::from_secs(DEFAULT_WAIT_SECS));
    }

    #[test]
    fn the_report_path_is_taken_when_it_is_given() {
        let o = options_from(&args(&[
            "EmblemWeave",
            "--play",
            "--play-report",
            "/tmp/play.log",
        ]))
        .unwrap();
        assert_eq!(o.report, Some(PathBuf::from("/tmp/play.log")));
        // A missing value is not a path.
        let o = options_from(&args(&["EmblemWeave", "--play", "--play-report"])).unwrap();
        assert_eq!(o.report, None);
    }

    #[test]
    fn the_newest_frame_rate_is_the_one_reported() {
        let text = "boot: ok\ngfx: fps 59.9\ngfx: fps 10.4\n";
        assert_eq!(frame_lines(text), 2);
        assert_eq!(last_fps(text), Some(10.4));
        assert_eq!(last_fps("no frame line here"), None);
        assert_eq!(last_fps("gfx: fps --"), None);
        assert_eq!(frame_lines(""), 0);
    }

    #[test]
    fn the_last_engine_line_is_the_reason_reported() {
        assert_eq!(
            last_log_line("boot: ok\nboot: main is ZBIC-compressed\n\n"),
            Some("boot: main is ZBIC-compressed".to_string())
        );
        assert_eq!(last_log_line("\n\n"), None);
    }

    #[test]
    fn a_game_that_exits_ends_the_wait() {
        let started = Instant::now();
        let (lines, fps) = wait_for_frames(None, 0, Duration::from_secs(60), &|| false);
        assert_eq!(lines, 0);
        assert_eq!(fps, None);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the wait ended only after {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn only_this_launch_s_lines_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fefw.log");
        std::fs::write(&path, "gfx: fps 59.9\n").unwrap();
        let from = std::fs::metadata(&path).unwrap().len();
        assert_eq!(new_log_text(Some(&path), from), "");
        std::fs::write(&path, "gfx: fps 59.9\ngfx: fps 30.0\n").unwrap();
        assert_eq!(new_log_text(Some(&path), from), "gfx: fps 30.0\n");
        // A log that is not there yet is no evidence, not a failure to report.
        assert_eq!(new_log_text(Some(&dir.path().join("absent.log")), 0), "");
        assert_eq!(new_log_text(None, 0), "");
    }

    #[test]
    fn a_run_that_drew_a_frame_and_reads_memory_passes() {
        let report = Report {
            pid: Some(4242),
            fps: Some(10.4),
            frame_lines: 3,
            regions: 12,
            bytes: 3 << 30,
            read_ok: true,
            alive: true,
            waited: Duration::from_secs(62),
            ..Report::default()
        };
        assert!(report.ok());
        let text = report.lines();
        assert!(text.contains(&"pid=4242".to_string()));
        assert!(text.contains(&"fps=10.4".to_string()));
        assert!(text.contains(&"guest_mib=3072".to_string()));
        assert!(text.contains(&"result=pass".to_string()));
    }

    #[test]
    fn a_run_that_drew_nothing_says_which_check_failed() {
        // A game that started and whose memory reads, but which logged no frame.
        let started = Report {
            pid: Some(4242),
            frame_lines: 0,
            regions: 9,
            read_ok: true,
            alive: true,
            waited: Duration::from_secs(30),
            ..Report::default()
        };
        let problems = started.problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("30 s"), "{problems:?}");
        assert!(started.lines().contains(&"result=fail".to_string()));

        let unreadable = Report {
            pid: Some(7),
            frame_lines: 1,
            attach: Some("could not open /proc/7/mem".into()),
            alive: true,
            ..Report::default()
        };
        assert!(!unreadable.ok());
        assert!(unreadable.problems()[0].contains("cheat memory is not readable"));

        let gone = Report {
            pid: Some(7),
            frame_lines: 1,
            attach: None,
            regions: 4,
            read_ok: true,
            alive: false,
            ..Report::default()
        };
        assert!(gone.problems().iter().any(|p| p.contains("exited")));
    }

    #[test]
    fn no_game_is_one_problem_not_several() {
        let report = Report::default();
        assert_eq!(
            report.problems(),
            vec!["the game did not start".to_string()]
        );
    }
}
