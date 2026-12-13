//! `--play`: start the game from a command line and report what it proved.
//!
//! The Play button needs a click, and a Wayland session cannot be driven by input
//! injection. This command starts the game through the same `engine::play` the button
//! calls, so the launcher stays the game's parent: the kernel's ptrace scope lets a
//! parent read its child, which is what the cheat backend needs. Then it reports the
//! two facts that a person would otherwise have to look at the screen to learn:
//!
//! - gameplay: the engine logged a presented frame rate (`gfx: fps N`);
//! - cheats: the cheat backend opened the game's memory and read a page of it;
//! - a cheat write: one unit's HP is set to the highest the field holds, read back, and
//!   put back, so the run proves the write path and not only the read path.
//!
//! The HP write is put back before the command reports, and nothing else is written: the
//! game keeps running exactly as it was when the command exits.

use crate::cheats::Memory;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The flag that asks for this run.
pub const ARG: &str = "--play";
/// How long to wait for the first presented frame, in seconds.
const WAIT_ARG: &str = "--play-wait";
/// Where to write the report instead of the launcher's `logs` folder.
const REPORT_ARG: &str = "--play-report";
/// How long to wait for the unit the cheat write needs, in seconds.
const CHEAT_WAIT_ARG: &str = "--play-cheat-wait";
/// The party is named when the game reaches its field or a battle, which takes longer than
/// the first frame on a cold start.
const DEFAULT_CHEAT_WAIT_SECS: u64 = 120;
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
    /// How long to wait for a unit record the cheat write can use.
    pub cheat_wait: Duration,
    /// The report file, or `None` for `logs/play-<stamp>.log`.
    pub report: Option<PathBuf>,
    /// `--game PATH`: the dump this run starts, as Game Setup would take it. Without it the
    /// saved choice stands.
    pub game: Option<String>,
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
    let cheat_wait = args
        .iter()
        .position(|a| a == CHEAT_WAIT_ARG)
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .unwrap_or(DEFAULT_CHEAT_WAIT_SECS);
    let game = args
        .iter()
        .position(|a| a == "--game")
        .and_then(|i| args.get(i + 1))
        .filter(|p| !p.trim().is_empty() && !p.starts_with("--"))
        .cloned();
    Some(Options {
        wait: Duration::from_secs(wait),
        cheat_wait: Duration::from_secs(cheat_wait),
        report,
        game,
    })
}

/// The cheat write this run proved: one unit's HP raised to the field's highest value and
/// put back. Every value is read from the game, not assumed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CheatWrite {
    /// The unit record that was written.
    pub unit: u64,
    pub before: u32,
    pub written: u32,
    /// The value read back after the write.
    pub after: u32,
    /// The value read back after the old one was written again.
    pub restored: u32,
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
    /// What the engine's host-import probe answered for this run, when its line was found.
    pub host_import: Option<crate::hostimport::HostImport>,
    /// The cheat write, when one was made.
    pub cheat: Option<CheatWrite>,
    /// Why no cheat write was proven, when it was not.
    pub cheat_error: Option<String>,
    /// Whether the game process is still there at the end.
    pub alive: bool,
    /// The engine log this run read.
    pub log: Option<PathBuf>,
    /// How long the run waited for a frame.
    pub waited: Duration,
    /// The engine's last log line, so a failed start reports its own reason.
    pub last_log_line: Option<String>,
    /// How many of this run's log lines said a draw was skipped for want of a translated
    /// shader, or that the cache has no readable `results.tsv`.
    pub shader_skips: usize,
    /// The first of those lines, as the engine wrote it.
    pub shader_note: Option<String>,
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
        // A frame at 60 fps with a black picture is not a pass: the engine says it found no
        // translated shader, so every draw was skipped and only the last clear is on screen.
        if let Some(note) = &self.shader_note {
            out.push(shader_skip_problem(self.shader_skips, note));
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
        if self.attach.is_some() || self.regions == 0 {
            // Memory that cannot be read cannot be written either; the problem above says why.
            return out;
        }
        match (&self.cheat, &self.cheat_error) {
            (Some(c), None) => {
                if c.after != c.written {
                    out.push(format!(
                        "the cheat write read back {} instead of {}",
                        c.after, c.written
                    ));
                }
                if c.restored != c.before {
                    out.push(format!(
                        "the unit was not put back: {} HP instead of {}",
                        c.restored, c.before
                    ));
                }
            }
            (Some(c), Some(error)) => out.push(format!(
                "the cheat write at {:#x} did not hold ({error}): {} -> {} -> {}",
                c.unit, c.before, c.after, c.restored
            )),
            (None, Some(error)) => out.push(format!("a cheat write was not proven: {error}")),
            (None, None) => out.push("a cheat write was not tried".to_string()),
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
                "host_import={}",
                self.host_import
                    .as_ref()
                    .map(|h| h.key())
                    .unwrap_or("unknown")
            ),
            format!(
                "host_import_note={}",
                self.host_import
                    .as_ref()
                    .map(|h| h.note())
                    .unwrap_or_default()
            ),
            format!(
                "cheat_write={}",
                if self.cheat.is_some() { "yes" } else { "no" }
            ),
            format!(
                "cheat_unit={}",
                self.cheat
                    .map(|c| format!("{:#x}", c.unit))
                    .unwrap_or_default()
            ),
            format!(
                "cheat_before={}",
                self.cheat.map(|c| c.before.to_string()).unwrap_or_default()
            ),
            format!(
                "cheat_written={}",
                self.cheat
                    .map(|c| c.written.to_string())
                    .unwrap_or_default()
            ),
            format!(
                "cheat_after={}",
                self.cheat.map(|c| c.after.to_string()).unwrap_or_default()
            ),
            format!(
                "cheat_restored={}",
                self.cheat
                    .map(|c| c.restored.to_string())
                    .unwrap_or_default()
            ),
            format!(
                "cheat_note={}",
                self.cheat_error.as_deref().unwrap_or_default()
            ),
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

/// The one sentence that says a run drew nothing because shaders are missing. `--play` prints it
/// as its `problem=` line, and the window shows the same words, so a player who never opens a
/// terminal reads the same reason.
pub fn shader_skip_problem(skips: usize, note: &str) -> String {
    format!(
        "the engine skipped draws and the picture stays black: {skips} log line(s) say a shader is missing, first: {note}"
    )
}

/// The engine lines that say the picture cannot be drawn: a cache with no readable
/// `results.tsv`, a program whose shader is not in it, or the count of blocks with no SPIR-V.
/// The first such line is returned with the number of lines that said it, so a run that logged
/// frames and skipped every draw reports the reason instead of a pass.
pub(crate) fn shader_skips(text: &str) -> (usize, Option<String>) {
    let mut count = 0;
    let mut first = None;
    for line in text.lines() {
        let said = line.contains("no readable results.tsv")
            || line.contains("no translated shader for block")
            || line.contains("have no translated shader")
            || line.contains("shader blocks with no SPIR-V")
            || line.contains("every draw is skipped")
            || line.contains("Draw they belong to is skipped");
        if said {
            count += 1;
            if first.is_none() {
                first = Some(line.trim().to_string());
            }
        }
    }
    (count, first)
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
    // The engine starts each run on a fresh log. A file shorter than the offset taken before
    // the launch was truncated, so its whole text belongs to this launch.
    let mut from = usize::try_from(from).unwrap_or(usize::MAX);
    if from > bytes.len() {
        from = 0;
    }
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
///
/// Only whole lines are read. A game killed while it writes leaves the tail of a line, and
/// half a line names nothing: it is dropped, and the whole line before it is reported.
fn last_log_line(text: &str) -> Option<String> {
    let whole = match text.rfind('\n') {
        Some(end) => &text[..end],
        None => "",
    };
    whole
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

/// Put the dump named on the command line in place of the saved game. `--play` starts the
/// game through `engine::play`, which reads the ExeFS and RomFS paths, so `--game` has to
/// reach those two the way Game Setup's detection does: a folder, a `.nup` dump and a
/// package all resolve to the same pair.
pub(crate) fn apply_game_arg(config: &mut crate::config::Config, game: &str) -> Result<(), String> {
    if !Path::new(game).exists() {
        return Err(format!("--game {game}: that path is not there"));
    }
    config.paths.game_root = game.to_string();
    // The saved ExeFS and RomFS belong to the saved game. Detection keeps an explicit path
    // over what it finds, so they have to go or the old game would still be used.
    config.paths.exefs.clear();
    config.paths.romfs.clear();
    let found = crate::gamedata::detect_with(&config.paths, &mut |_, _| {}, &|| false);
    let Some(exefs) = found.exefs else {
        return Err(format!("--game {game}: no ExeFS folder under that path"));
    };
    let Some(romfs) = found.romfs else {
        return Err(format!("--game {game}: no RomFS folder under that path"));
    };
    config.paths.exefs = exefs.display().to_string();
    config.paths.romfs = romfs.display().to_string();
    if let Some(dlc) = found.dlc {
        config.paths.dlc = dlc.display().to_string();
    }
    Ok(())
}

/// Why the game's memory cannot be read when its process could not be opened at all. The
/// report line is the first thing a reader sees, so it says the reason in plain words and
/// not that a numbered process is "gone".
fn attach_failed(game_running: bool) -> String {
    if game_running {
        "the launcher may not open it; start the game from Play so the launcher is its parent process".into()
    } else {
        "the game had exited".into()
    }
}

/// Done for the game `pid`: what the cheat backend makes of it, and whether a page of
/// its memory reads back.
fn probe_memory(report: &mut Report, pid: u32) {
    let Some(game) = crate::cheats::process::Process::open(pid) else {
        report.attach = Some(attach_failed(crate::platform::game_running()));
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

/// Ask the engine for a walk of the heap: its own scan is paced and runs beside the frame
/// loop, where a cross-process walk from here is what stalled the game's audio (issue #76).
/// The engine reads the file, removes it, scans, and publishes `units.txt`.
fn request_scan() {
    if let Some(path) = crate::cheats::shared::path() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(dir.join(SCAN_REQUEST), "scan\n");
        }
    }
}

/// The request file the engine watches for, beside `units.txt`.
const SCAN_REQUEST: &str = "units-scan.txt";

/// The first unit record the engine published for this run. It writes `cheats/units.txt`
/// when the game's own record copy names the party, so a fresh run can take a few seconds.
fn wait_for_unit(pid: u32, wait: Duration) -> Option<u64> {
    let started = Instant::now();
    let deadline = started + wait;
    let mut asked = false;
    loop {
        if let Some(path) = crate::cheats::shared::path() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                if let Some(unit) = crate::cheats::shared::parse(&text, pid).first() {
                    return Some(unit.addr);
                }
            }
        }
        // A game that sits still publishes nothing on its own: ask once, a few seconds in,
        // for the engine's own walk of the heap.
        if !asked && started.elapsed() >= Duration::from_secs(5) {
            asked = true;
            request_scan();
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// The address of one unit record. The engine names the party it knows; a game that sits
/// still (a title screen, a fresh install) names none, and then the launcher's own walk of
/// the game's memory answers: the same read the Cheats page's Find units runs.
fn find_unit(
    game: &crate::cheats::process::Process,
    pid: u32,
    wait: Duration,
) -> Result<u64, String> {
    let file_wait = wait.min(Duration::from_secs(20));
    if let Some(addr) = wait_for_unit(pid, file_wait) {
        return Ok(addr);
    }
    let config = crate::cheats::ScanUnitsConfig {
        timeout_secs: wait.saturating_sub(file_wait).as_secs_f64().max(20.0),
        ..crate::cheats::ScanUnitsConfig::default()
    };
    let (found, progress) = crate::cheats::scan_units(game, config, None, None);
    match crate::cheats::scan_outcome(found, &progress) {
        Ok(units) => match units.into_iter().next() {
            Some(addr) => Ok(addr),
            None => Err(format!(
                "no unit record was found: the engine published none in {} s, and a walk of the game's memory found none in {:.0} s; open a save or a battle and try again",
                file_wait.as_secs(),
                progress.elapsed_secs
            )),
        },
        Err(why) => Err(format!(
            "the engine published no unit record for this run in {} s, and a walk of the game's memory was not used: {why}",
            file_wait.as_secs()
        )),
    }
}

fn read_u32(mem: &dyn crate::cheats::Memory, addr: u64) -> Option<u32> {
    let mut b = [0u8; 4];
    mem.read(addr, &mut b).then(|| u32::from_le_bytes(b))
}

/// Set one unit to the highest HP the field holds, read it back, and write the old value
/// again. HP is the harmless cheat for this: the game accepts the highest value, and the
/// old one is back before the caller reports.
fn cheat_write(mem: &dyn crate::cheats::Memory, addr: u64) -> Result<CheatWrite, String> {
    let mut rec = [0u8; crate::cheats::unit::LEN];
    if !mem.read(addr, &mut rec) {
        return Err(format!("the record at {addr:#x} could not be read"));
    }
    if !crate::cheats::looks_like_unit(&rec) {
        return Err(format!(
            "the record at {addr:#x} no longer looks like a unit"
        ));
    }
    let before = u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]);
    // A record already at the top gets the value below it: writing the value that is already
    // there would prove nothing.
    let written = if before == crate::cheats::unit::MAX_HP {
        crate::cheats::unit::MAX_HP - 1
    } else {
        crate::cheats::unit::MAX_HP
    };
    if !mem.write(addr, &written.to_le_bytes()) {
        return Err(format!("the write at {addr:#x} was refused"));
    }
    let after = read_u32(mem, addr);
    // The old value goes back first, whatever the read-back said: the game must not keep the
    // test's value even if reading it failed.
    let put_back = mem.write(addr, &before.to_le_bytes());
    let restored = read_u32(mem, addr);
    let (Some(after), Some(restored)) = (after, restored) else {
        return Err(format!(
            "the value at {addr:#x} could not be read back; the old value was written again ({put_back})"
        ));
    };
    if !put_back {
        return Err(format!(
            "the write worked ({before} -> {after}) but the old value could not be written again"
        ));
    }
    Ok(CheatWrite {
        unit: addr,
        before,
        written,
        after,
        restored,
    })
}

/// Done for the game `pid` when its memory can be read: the cheat write, or why there was none.
fn probe_cheat_write(
    report: &mut Report,
    game: &crate::cheats::process::Process,
    pid: u32,
    wait: Duration,
) {
    match find_unit(game, pid, wait).and_then(|addr| cheat_write(game, addr)) {
        Ok(c) => report.cheat = Some(c),
        Err(error) => report.cheat_error = Some(error),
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
    let (mut config, _warning) = crate::config::Config::load();
    if let Some(game) = options.game.as_deref() {
        apply_game_arg(&mut config, game)?;
    }
    // A fresh install needs the uncompressed main and the shader cache before a start can draw.
    // The Play button runs this as a job; here it runs with the same stages printed, so a run
    // from the command line reaches the same state. The report lines are unchanged.
    if crate::engine::play_needs_preparation(&config) {
        let ctx = crate::jobs::console(&crate::engine::PREPARE_STAGES);
        crate::engine::prepare_play(&ctx, &config)?;
    }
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
    let (skips, note) = shader_skips(&tail);
    let mut report = Report {
        pid: Some(pid),
        fps,
        frame_lines,
        host_import: crate::hostimport::status(&tail),
        log,
        waited: started.elapsed(),
        last_log_line: last_log_line(&tail),
        shader_skips: skips,
        shader_note: note,
        ..Report::default()
    };
    probe_memory(&mut report, pid);
    if report.attach.is_none() && report.regions > 0 {
        if let Some(game) = crate::cheats::process::Process::open(pid) {
            probe_cheat_write(&mut report, &game, pid, options.cheat_wait);
        }
    }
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
    fn the_cheat_wait_defaults_and_can_be_shortened() {
        let plain = options_from(&args(&["EmblemWeave", "--play"])).unwrap();
        assert_eq!(
            plain.cheat_wait,
            Duration::from_secs(DEFAULT_CHEAT_WAIT_SECS)
        );
        let short =
            options_from(&args(&["EmblemWeave", "--play", "--play-cheat-wait", "5"])).unwrap();
        assert_eq!(short.cheat_wait, Duration::from_secs(5));
        let zero =
            options_from(&args(&["EmblemWeave", "--play", "--play-cheat-wait", "0"])).unwrap();
        assert_eq!(
            zero.cheat_wait,
            Duration::from_secs(DEFAULT_CHEAT_WAIT_SECS)
        );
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
        // A kill while the engine writes leaves the start of a line. It is not a line, so
        // the whole line before it is the reason, and with no whole line there is none.
        assert_eq!(
            last_log_line("boot: ok\n  0.848155 I t80"),
            Some("boot: ok".to_string())
        );
        assert_eq!(last_log_line("  0.848155 I t80"), None);
        assert_eq!(last_log_line("a line with no end"), None);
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

    fn a_cheat_write() -> CheatWrite {
        CheatWrite {
            unit: 0x7806_da76_3c,
            before: 44,
            written: 999,
            after: 999,
            restored: 44,
        }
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
            cheat: Some(a_cheat_write()),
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

    /// The engine's own sentences about a cache it cannot use are found, so a run that logged
    /// frames and drew nothing is not a pass.
    #[test]
    fn the_engine_lines_that_say_the_picture_is_black_are_found() {
        let no_cache = "  0.6 W t1 nvn] shader cache /x/work/shaders/spirv: no readable results.tsv, so every \
                        draw is skipped and the picture stays black (the launcher's native build writes this cache)";
        assert_eq!(
            shader_skips(no_cache),
            (1, Some(no_cache.trim().to_string()))
        );
        let block = "  0.7 W t1 nvn] nvnProgramSetShaders: no translated shader for block 3f9a; program not linked";
        assert_eq!(shader_skips(block).0, 1);
        let many = "  0.8 E t1 nvn] more programs than this log lists have no translated shader. Every draw they belong to is skipped";
        assert_eq!(shader_skips(many).0, 1);
        let presented =
            "  0.9 E t1 nvn] the first presented frame has 12 shader blocks with no SPIR-V";
        assert_eq!(shader_skips(presented).0, 1);
        // Two misses in one run are counted, and the first is the line reported.
        let both = format!("{block}\n{no_cache}\n");
        assert_eq!(shader_skips(&both).0, 2);
        assert!(shader_skips(&both)
            .1
            .unwrap()
            .contains("no translated shader"));
        // A healthy run says none of it.
        assert_eq!(
            shader_skips("nvn: shader cache /x: 12088 records\ngfx: fps 60.0\n"),
            (0, None)
        );
    }

    /// A picture that stays black while the frame counter runs is a failed run, with the
    /// engine's reason in it.
    #[test]
    fn a_black_window_is_a_problem_not_a_pass() {
        let report = Report {
            pid: Some(4242),
            fps: Some(60.0),
            frame_lines: 30,
            regions: 12,
            bytes: 3 << 30,
            read_ok: true,
            alive: true,
            cheat: Some(a_cheat_write()),
            shader_skips: 9,
            shader_note: Some(
                "nvn: shader cache /x: no readable results.tsv, so every draw is skipped and the picture stays black"
                    .into(),
            ),
            ..Report::default()
        };
        assert!(!report.ok());
        let problems = report.problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("black"), "{problems:?}");
        assert!(problems[0].contains("9 log line"), "{problems:?}");
        assert!(problems[0].contains("results.tsv"), "{problems:?}");
        assert!(report.lines().contains(&"result=fail".to_string()));
        // The window shows this same sentence, so the report and the window cannot drift apart.
        assert_eq!(
            problems[0],
            shader_skip_problem(
                9,
                "nvn: shader cache /x: no readable results.tsv, so every draw is skipped and the picture stays black"
            )
        );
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
            cheat: Some(a_cheat_write()),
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

    /// `--game PATH` reaches the two paths the start reads, and a bad path is refused with
    /// words instead of the Game Setup sentence.
    #[test]
    fn the_game_argument_names_the_exefs_and_romfs_of_that_dump() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("exefs")).unwrap();
        std::fs::create_dir_all(root.join("romfs")).unwrap();
        let mut config = crate::config::Config::default();
        config.paths.exefs = "/saved/exefs".into();
        config.paths.romfs = "/saved/romfs".into();
        apply_game_arg(&mut config, root.to_str().unwrap()).unwrap();
        assert_eq!(config.paths.game_root, root.display().to_string());
        assert_eq!(Path::new(&config.paths.exefs), root.join("exefs"));
        assert_eq!(Path::new(&config.paths.romfs), root.join("romfs"));

        let missing = root.join("not-a-dump");
        let err = apply_game_arg(&mut config, missing.to_str().unwrap()).unwrap_err();
        assert!(err.contains("is not there"), "{err}");

        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let err = apply_game_arg(&mut config, empty.to_str().unwrap()).unwrap_err();
        assert!(err.contains("no ExeFS"), "{err}");
    }

    #[test]
    fn play_reads_the_game_path_from_the_command_line() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let options = options_from(&args(&["EmblemWeave", "--play", "--game", "/d/dump"])).unwrap();
        assert_eq!(options.game.as_deref(), Some("/d/dump"));
        let none = options_from(&args(&["EmblemWeave", "--play", "--game", "--wait"])).unwrap();
        assert_eq!(none.game, None, "another option in its place is no path");
    }

    /// The report line says why the memory cannot be read, in words a player can act on.
    #[test]
    fn a_memory_that_cannot_be_read_says_why() {
        let exited = attach_failed(false);
        assert_eq!(exited, "the game had exited");
        let running = attach_failed(true);
        assert!(running.contains("start the game from Play"), "{running}");

        let report = Report {
            pid: Some(34366),
            frame_lines: 1,
            alive: false,
            attach: Some(exited),
            ..Report::default()
        };
        let text = report.lines();
        assert!(
            text.contains(&"attach=the game had exited".to_string()),
            "{text:?}"
        );
        assert!(
            !text.iter().any(|line| line.contains("is gone")),
            "the line must not say that a numbered process is gone: {text:?}"
        );
        assert!(report
            .problems()
            .iter()
            .any(|p| p == "cheat memory is not readable: the game had exited"));
    }

    #[test]
    fn no_game_is_one_problem_not_several() {
        let report = Report::default();
        assert_eq!(
            report.problems(),
            vec!["the game did not start".to_string()]
        );
    }

    /// A proven write puts the before and after values in the report.
    #[test]
    fn a_cheat_write_reports_before_and_after() {
        let report = Report {
            pid: Some(4242),
            frame_lines: 1,
            regions: 12,
            read_ok: true,
            alive: true,
            cheat: Some(a_cheat_write()),
            ..Report::default()
        };
        assert!(report.ok(), "{:?}", report.problems());
        let text = report.lines();
        for want in [
            "cheat_write=yes",
            "cheat_before=44",
            "cheat_written=999",
            "cheat_after=999",
            "cheat_restored=44",
        ] {
            assert!(
                text.contains(&want.to_string()),
                "{want} is missing: {text:?}"
            );
        }
    }

    /// A value that did not read back is a failed check, not a pass.
    #[test]
    fn a_cheat_write_that_did_not_read_back_is_a_problem() {
        let report = Report {
            pid: Some(7),
            frame_lines: 1,
            regions: 4,
            read_ok: true,
            alive: true,
            cheat: Some(CheatWrite {
                after: 44,
                ..a_cheat_write()
            }),
            ..Report::default()
        };
        assert!(
            report
                .problems()
                .iter()
                .any(|p| p.contains("read back 44 instead of 999")),
            "{:?}",
            report.problems()
        );
        assert!(report.lines().contains(&"result=fail".to_string()));
    }

    /// A unit left at the test value is a failed check too: the game must keep its own value.
    #[test]
    fn a_unit_that_was_not_put_back_is_a_problem() {
        let report = Report {
            pid: Some(7),
            frame_lines: 1,
            regions: 4,
            read_ok: true,
            alive: true,
            cheat: Some(CheatWrite {
                restored: 999,
                ..a_cheat_write()
            }),
            ..Report::default()
        };
        assert!(
            report.problems().iter().any(|p| p.contains("not put back")),
            "{:?}",
            report.problems()
        );
    }

    /// The run report carries the driver's own answer, so a reader needs no game log.
    #[test]
    fn the_report_names_what_the_driver_did_with_a_host_pointer() {
        let report = Report {
            pid: Some(7),
            frame_lines: 1,
            regions: 4,
            read_ok: true,
            alive: true,
            cheat: Some(a_cheat_write()),
            host_import: Some(crate::hostimport::HostImport {
                device: "AMD Radeon RX 7900 XT (RADV NAVI31)".into(),
                state: crate::hostimport::State::Refused {
                    code: "-1000072003".into(),
                },
            }),
            ..Report::default()
        };
        let text = report.lines();
        assert!(
            text.contains(&"host_import=refused".to_string()),
            "{text:?}"
        );
        assert!(
            text.iter()
                .any(|line| line.starts_with("host_import_note=") && line.contains("-1000072003")),
            "{text:?}"
        );
        // A refused pointer is slow, not a failed check: the run still passes.
        assert!(report.ok(), "{:?}", report.problems());
    }

    /// No unit record yet is reported as an unproven write, with the reason.
    #[test]
    fn a_run_with_no_unit_says_the_write_was_not_proven() {
        let report = Report {
            pid: Some(7),
            frame_lines: 1,
            regions: 4,
            read_ok: true,
            alive: true,
            cheat_error: Some("the engine published no unit record for this run".into()),
            ..Report::default()
        };
        let problems = report.problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].contains("a cheat write was not proven"),
            "{problems:?}"
        );
        assert!(report.lines().contains(&"cheat_write=no".to_string()));
    }
}
