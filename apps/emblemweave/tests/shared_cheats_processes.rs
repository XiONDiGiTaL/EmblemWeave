//! Cross-process contention for the unit cheat state files.
//!
//! These tests start the test-support `ew_shared_cheats_probe` executable and
//! the test-support native `weavecore_shared_cheats_probe` executable. Both use the
//! production shared-file modules (`ew-cheats-shared` and `cheat_files.cpp`)
//! against one sandboxed run folder, so the Rust/C++ sidecar-lock handoff,
//! read-merge-write steps and atomic replacements are exercised together.
//!
//! Every round adds fresh person ids and rows on both sides. A lost update
//! therefore stays missing instead of being healed by the last writer.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// Keep in sync with apps/emblemweave/src/bin/ew_shared_cheats_probe.rs and
/// engine/weavecore/game-build/weavecore/tests/shared_cheats_probe.cpp.
const ROUNDS: usize = 101;
const ENGINE_PERSON_BASE: u32 = 0x1000;
const LAUNCHER_PERSON_BASE: u32 = 0x2000;
const ENGINE_OBJECT_BASE: u64 = 0x78_0000_1000;
const ENGINE_OBJECT_STRIDE: u64 = 0x300;
const ENGINE_RECORD_OFFSET: u64 = 0x1EC;
const LAUNCHER_RECORD_BASE: u64 = 0x78_0008_0000;
const LAUNCHER_RECORD_STRIDE: u64 = 0x10;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("repository root")
        .to_path_buf()
}

/// The test-support engine probe executable: `EW_WEAVECORE_PROBE_BIN` when set,
/// otherwise the usual local build folders. The launcher test suite can run
/// without an engine build, so a missing probe skips this test unless
/// `EW_REQUIRE_WEAVECORE_PROBE` is set.
fn engine_probe_binary() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("EW_WEAVECORE_PROBE_BIN") {
        let path = PathBuf::from(path);
        assert!(
            path.is_file(),
            "EW_WEAVECORE_PROBE_BIN points to {}, which is not a file",
            path.display()
        );
        return Some(path);
    }
    let exe = if cfg!(windows) {
        "weavecore_shared_cheats_probe.exe"
    } else {
        "weavecore_shared_cheats_probe"
    };
    let root = repo_root();
    let roots = [
        root.join("target/engine-build/game"),
        root.join("engine/weavecore/game-build/weavecore/build"),
        root.join("engine/weavecore/game-build/weavecore/build/release"),
        root.join("engine/weavecore/game-build/weavecore/build/engine-ci"),
        root.join("engine/weavecore/game-build/weavecore/build/debug"),
    ];
    roots
        .into_iter()
        .map(|dir| dir.join(exe))
        .find(|p| p.is_file())
}

/// Kills a child that is still running when the test panics or returns early,
/// so a failed spawn or assertion cannot leave the other probe polling.
struct ChildGuard {
    child: Option<Child>,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child: Some(child) }
    }

    fn as_mut(&mut self) -> &mut Child {
        self.child.as_mut().expect("child is still owned")
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

struct Sandbox {
    _temp: tempfile::TempDir,
    data: PathBuf,
    profile: PathBuf,
    home: PathBuf,
    gate: PathBuf,
}

impl Sandbox {
    fn new() -> Sandbox {
        let temp = tempfile::tempdir().expect("a temporary folder");
        let data = temp.path().join("recompdata");
        let profile = temp.path().join("profile");
        let home = temp.path().join("home");
        let play = data.join("play");
        std::fs::create_dir_all(play.join("cheats")).unwrap();
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(play.join("emblemweave.ini"), "[fortunesweave]\n").unwrap();
        Sandbox {
            gate: temp.path().join("go"),
            _temp: temp,
            data,
            profile,
            home,
        }
    }

    fn play_dir(&self) -> PathBuf {
        self.data.join("play")
    }

    fn cheats_dir(&self) -> PathBuf {
        self.play_dir().join("cheats")
    }

    fn launcher(&self, engine_pid: u32) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ew_shared_cheats_probe"));
        cmd.arg("--cheats-dir")
            .arg(self.cheats_dir())
            .arg("--engine-pid")
            .arg(engine_pid.to_string())
            .arg("--rounds")
            .arg(ROUNDS.to_string())
            .arg("--gate")
            .arg(&self.gate)
            .current_dir(self.play_dir().parent().unwrap())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    fn engine(&self, probe: &Path) -> Command {
        let mut cmd = Command::new(probe);
        cmd.arg("--ini")
            .arg(self.play_dir().join("emblemweave.ini"))
            .arg("--rounds")
            .arg(ROUNDS.to_string())
            .arg("--gate")
            .arg(&self.gate)
            .current_dir(self.play_dir())
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.profile)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }
}

fn gate_marker(gate: &Path, suffix: &str) -> PathBuf {
    let mut name = gate.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn read_pipes(child: &mut Child) -> (String, String) {
    let mut out = Vec::new();
    let mut err = Vec::new();
    if let Some(mut pipe) = child.stdout.take() {
        let _ = pipe.read_to_end(&mut out);
    }
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_end(&mut err);
    }
    (
        String::from_utf8_lossy(&out).into_owned(),
        String::from_utf8_lossy(&err).into_owned(),
    )
}

fn kill_and_wait(child: &mut Child, status: &mut Option<ExitStatus>) {
    if status.is_none() {
        let _ = child.kill();
        *status = child.wait().ok();
    }
}

fn wait_for_both(
    launcher: &mut Child,
    engine: &mut Child,
    gate: &Path,
) -> (ExitStatus, ExitStatus, String, String, String, String) {
    let launcher_ready = gate_marker(gate, ".launcher.ready");
    let engine_ready = gate_marker(gate, ".engine.ready");
    let mut launcher_status = None;
    let mut engine_status = None;

    let ready_deadline = Instant::now() + Duration::from_secs(30);
    while !(launcher_ready.exists() && engine_ready.exists()) {
        if launcher_status.is_none() {
            launcher_status = launcher.try_wait().expect("poll launcher probe");
        }
        if engine_status.is_none() {
            engine_status = engine.try_wait().expect("poll engine probe");
        }
        if launcher_status.is_some() || engine_status.is_some() {
            kill_and_wait(launcher, &mut launcher_status);
            kill_and_wait(engine, &mut engine_status);
            let (lo, le) = read_pipes(launcher);
            let (eo, ee) = read_pipes(engine);
            panic!(
                "a process exited before the start gate\nlauncher probe status: {:?}\nstdout:\n{lo}\nstderr:\n{le}\n\
                 engine probe status: {:?}\nstdout:\n{eo}\nstderr:\n{ee}",
                launcher_status, engine_status
            );
        }
        if Instant::now() >= ready_deadline {
            kill_and_wait(launcher, &mut launcher_status);
            kill_and_wait(engine, &mut engine_status);
            let (lo, le) = read_pipes(launcher);
            let (eo, ee) = read_pipes(engine);
            panic!(
                "timed out waiting for both processes to become ready\nlauncher probe stdout:\n{lo}\nstderr:\n{le}\n\
                 engine probe stdout:\n{eo}\nstderr:\n{ee}"
            );
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    // Release both waiters together so their writes overlap.
    std::fs::write(gate, b"go\n").expect("write the start gate");

    let run_deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if launcher_status.is_none() {
            launcher_status = launcher.try_wait().expect("poll launcher probe");
        }
        if engine_status.is_none() {
            engine_status = engine.try_wait().expect("poll engine probe");
        }
        if launcher_status.is_some() && engine_status.is_some() {
            break;
        }
        if Instant::now() >= run_deadline {
            kill_and_wait(launcher, &mut launcher_status);
            kill_and_wait(engine, &mut engine_status);
            let (lo, le) = read_pipes(launcher);
            let (eo, ee) = read_pipes(engine);
            panic!(
                "timed out after the start gate\nlauncher probe stdout:\n{lo}\nstderr:\n{le}\n\
                 engine probe stdout:\n{eo}\nstderr:\n{ee}"
            );
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    let (lo, le) = read_pipes(launcher);
    let (eo, ee) = read_pipes(engine);
    (
        launcher_status.expect("launcher status"),
        engine_status.expect("engine status"),
        lo,
        le,
        eo,
        ee,
    )
}

#[derive(Debug, PartialEq, Eq)]
struct SharedRow {
    addr: u64,
    hp: u32,
    max_hp: u32,
    level: u32,
    exp: u32,
    infinite_hp: bool,
    quick_level: bool,
    pid: u32,
}

fn parse_shared(text: &str) -> (u32, Vec<SharedRow>) {
    let mut pid = None;
    let mut rows = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.first() == Some(&"pid") {
            assert_eq!(fields.len(), 2, "line {}: {line}", number + 1);
            pid = Some(fields[1].parse().expect("pid number"));
            continue;
        }
        assert_eq!(
            fields.len(),
            8,
            "line {} is not a complete shared row: {line}",
            number + 1
        );
        let addr = u64::from_str_radix(fields[0].trim_start_matches("0x"), 16)
            .unwrap_or_else(|_| panic!("line {} has a bad address: {line}", number + 1));
        let parse = |i: usize| {
            fields[i]
                .parse::<u32>()
                .unwrap_or_else(|_| panic!("line {} has a bad number: {line}", number + 1))
        };
        rows.push(SharedRow {
            addr,
            hp: parse(1),
            max_hp: parse(2),
            level: parse(3),
            exp: parse(4),
            infinite_hp: parse(5) != 0,
            quick_level: parse(6) != 0,
            pid: parse(7),
        });
    }
    (pid.expect("a pid line"), rows)
}

fn parse_config(text: &str) -> BTreeMap<u32, [bool; 2]> {
    let mut map = BTreeMap::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(
            fields.len(),
            3,
            "line {} is not a saved switch row: {line}",
            number + 1
        );
        let pid = u32::from_str_radix(fields[0].trim_start_matches("0x"), 16)
            .unwrap_or_else(|_| panic!("line {} has a bad person id: {line}", number + 1));
        let parse = |text: &str| match text {
            "0" => false,
            "1" => true,
            _ => panic!("line {} has a bad switch value: {line}", number + 1),
        };
        map.insert(pid, [parse(fields[1]), parse(fields[2])]);
    }
    map
}

#[test]
fn real_launcher_and_engine_contend_on_shared_cheats() {
    let Some(probe) = engine_probe_binary() else {
        assert!(
            std::env::var_os("EW_REQUIRE_WEAVECORE_PROBE").is_none(),
            "EW_REQUIRE_WEAVECORE_PROBE is set, but no weavecore_shared_cheats_probe binary was found; build the probe or set EW_WEAVECORE_PROBE_BIN"
        );
        eprintln!(
            "skipping real launcher/engine shared-cheats test: build weavecore_shared_cheats_probe or set EW_WEAVECORE_PROBE_BIN"
        );
        return;
    };
    let sandbox = Sandbox::new();

    let mut engine = ChildGuard::new(
        sandbox
            .engine(&probe)
            .spawn()
            .unwrap_or_else(|e| panic!("start {}: {e}", probe.display())),
    );
    let engine_pid = u32::try_from(engine.as_mut().id()).expect("engine pid fits u32");
    let mut launcher = ChildGuard::new(
        sandbox
            .launcher(engine_pid)
            .spawn()
            .expect("start launcher probe"),
    );

    let (launcher_status, engine_status, lo, le, eo, ee) =
        wait_for_both(launcher.as_mut(), engine.as_mut(), &sandbox.gate);
    assert!(
        launcher_status.success(),
        "launcher probe failed with {launcher_status}\nstdout:\n{lo}\nstderr:\n{le}"
    );
    assert!(
        engine_status.success(),
        "engine probe failed with {engine_status}\nstdout:\n{eo}\nstderr:\n{ee}"
    );

    for marker in [
        ".launcher.ready",
        ".engine.ready",
        ".launcher.mid",
        ".engine.mid",
    ] {
        assert!(
            gate_marker(&sandbox.gate, marker).is_file(),
            "the {marker} handshake was not reached"
        );
    }

    let cheats = sandbox.cheats_dir();
    for tmp in ["units.tmp", "unit-config.tmp", "suspend.tmp"] {
        assert!(
            !cheats.join(tmp).exists(),
            "{tmp} was left behind by an interrupted replacement"
        );
    }
    for lock in ["units.txt.lock", "unit-config.txt.lock", "suspend.txt.lock"] {
        assert!(
            cheats.join(lock).is_file(),
            "the sidecar lock {lock} is missing"
        );
    }

    let units_path = cheats.join("units.txt");
    let units_text = std::fs::read_to_string(&units_path).expect("read units.txt");
    let (pid, mut rows) = parse_shared(&units_text);
    assert_eq!(pid, engine_pid, "units.txt pid line:\n{units_text}");
    let mut expected_rows = Vec::with_capacity(ROUNDS * 2);
    for round in 0..ROUNDS as u64 {
        expected_rows.push(SharedRow {
            addr: ENGINE_OBJECT_BASE + round * ENGINE_OBJECT_STRIDE + ENGINE_RECORD_OFFSET,
            hp: 30,
            max_hp: 30,
            level: 6,
            exp: 527,
            infinite_hp: true,
            quick_level: true,
            pid: ENGINE_PERSON_BASE + round as u32,
        });
        expected_rows.push(SharedRow {
            addr: LAUNCHER_RECORD_BASE + round * LAUNCHER_RECORD_STRIDE,
            hp: 25,
            max_hp: 30,
            level: 5,
            exp: 415,
            infinite_hp: true,
            quick_level: false,
            pid: LAUNCHER_PERSON_BASE + round as u32,
        });
    }
    rows.sort_by_key(|r| r.addr);
    expected_rows.sort_by_key(|r| r.addr);
    assert_eq!(
        rows, expected_rows,
        "units.txt lost a row from one of the writers:\n{units_text}"
    );

    let config_text =
        std::fs::read_to_string(cheats.join("unit-config.txt")).expect("read unit-config.txt");
    let mut expected_config = BTreeMap::new();
    for round in 0..ROUNDS as u32 {
        expected_config.insert(ENGINE_PERSON_BASE + round, [true, true]);
        expected_config.insert(LAUNCHER_PERSON_BASE + round, [true, false]);
    }
    assert_eq!(
        parse_config(&config_text),
        expected_config,
        "unit-config.txt lost a switch from one of the writers:\n{config_text}"
    );

    let suspend_text =
        std::fs::read_to_string(cheats.join("suspend.txt")).expect("read suspend.txt");
    assert_eq!(
        suspend_text,
        format!("pid {engine_pid}\nsuspended 0\n"),
        "suspend.txt was left half-written or for another pid"
    );
}
