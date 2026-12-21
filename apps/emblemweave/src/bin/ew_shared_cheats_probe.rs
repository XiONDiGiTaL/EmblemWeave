//! `ew_shared_cheats_probe`: test-support executable for
//! `tests/shared_cheats_processes.rs`.
//!
//! The launcher and the native engine both own the shared cheat files through
//! their production read/write modules. This small helper uses the launcher's
//! `ew-cheats-shared` module directly, waits for the test's gate file, and
//! writes fresh rows and switches in parallel with the engine's own probe
//! executable. It is not part of the EmblemWeave product binary.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Keep in sync with the engine probe and `tests/shared_cheats_processes.rs`.
const ROUNDS_MAX: usize = 128;
const ENGINE_PERSON_BASE: u32 = 0x1000;
const LAUNCHER_PERSON_BASE: u32 = 0x2000;
const LAUNCHER_RECORD_BASE: u64 = 0x78_0008_0000;
const LAUNCHER_RECORD_STRIDE: u64 = 0x10;

fn arg_value(args: &[String], name: &str) -> Result<String, String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
        .ok_or_else(|| format!("missing {name}"))
}

fn marker(gate: &Path, suffix: &str) -> PathBuf {
    let mut name = gate.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn wait_for(path: &Path, what: &str) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !path.exists() {
        if Instant::now() >= deadline {
            return Err(format!("timed out waiting for {what} {}", path.display()));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

fn run(args: &[String]) -> Result<(), String> {
    let cheats_dir = PathBuf::from(arg_value(args, "--cheats-dir")?);
    let engine_pid: u32 = arg_value(args, "--engine-pid")?
        .parse()
        .map_err(|e| format!("engine pid: {e}"))?;
    let rounds: usize = arg_value(args, "--rounds")?
        .parse()
        .map_err(|e| format!("round count: {e}"))?;
    if rounds == 0 || rounds > ROUNDS_MAX {
        return Err(format!("round count must be 1..={ROUNDS_MAX}"));
    }
    let gate = PathBuf::from(arg_value(args, "--gate")?);

    std::fs::create_dir_all(&cheats_dir)
        .map_err(|e| format!("creating {}: {e}", cheats_dir.display()))?;
    let units_path = cheats_dir.join(ew_cheats_shared::shared::NAME);
    let config_path = cheats_dir.join(ew_cheats_shared::unit_config::NAME);
    let suspend_path = cheats_dir.join(ew_cheats_shared::suspend::NAME);

    // The page loads the current shared rows before applying its local changes.
    let baseline = ew_cheats_shared::shared::load(&units_path, engine_pid);
    std::fs::write(marker(&gate, ".launcher.ready"), b"ready\n").map_err(|e| {
        format!(
            "writing {}: {e}",
            marker(&gate, ".launcher.ready").display()
        )
    })?;
    wait_for(&gate, "start gate")?;
    let mid_path = marker(&gate, ".launcher.mid");
    let other_mid = marker(&gate, ".engine.mid");
    for round in 0..rounds {
        let engine_person = ENGINE_PERSON_BASE + round as u32;
        let launcher_person = LAUNCHER_PERSON_BASE + round as u32;
        let launcher_row = ew_cheats_shared::shared::Unit {
            addr: LAUNCHER_RECORD_BASE + round as u64 * LAUNCHER_RECORD_STRIDE,
            hp: 25,
            max_hp: 30,
            level: 5,
            exp: 415,
            infinite_hp: true,
            quick_level: false,
            pid: launcher_person,
        };
        // Fresh person ids each round: a lost read-merge-write can never be
        // repaired by a later launcher save, because old ids are not rewritten.
        ew_cheats_shared::unit_config::set_switch(&config_path, launcher_person, 0, true)?;
        ew_cheats_shared::unit_config::set_switch(&config_path, engine_person, 0, true)?;
        ew_cheats_shared::shared::save_merged(
            &units_path,
            engine_pid,
            &baseline,
            std::slice::from_ref(&launcher_row),
        )
        .map_err(|e| format!("saving {}: {e}", units_path.display()))?;
        ew_cheats_shared::suspend::save(&suspend_path, engine_pid, round % 2 == 1)?;
        // Meet the engine halfway so the second half starts together and the
        // test can prove both write loops were active concurrently.
        if round + 1 == rounds / 2 {
            std::fs::write(&mid_path, b"mid\n")
                .map_err(|e| format!("writing {}: {e}", mid_path.display()))?;
            wait_for(&other_mid, "engine midpoint")?;
        }
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(error) = run(&args) {
        eprintln!("shared-cheats-probe: {error}");
        std::process::exit(1);
    }
}
