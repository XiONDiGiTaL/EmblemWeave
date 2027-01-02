//! End-to-end RecompLauncher direct-start test.
//!
//! The startup probe checks how arguments resolve. This test drives the real
//! `EmblemWeave` executable through the direct-start branch itself with a fake
//! engine: preparation, the real run-configuration write and engine spawn, a
//! boot failure caught by the launch watcher, and the Game Setup fallback
//! selected by the launcher window. A test-only environment switch replaces
//! the window with a report of the state it would open with.

use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// An extracted game dump with a readable `main` module and a non-empty RomFS.
fn synthetic_dump(root: &Path) {
    let exefs = root.join("exefs");
    let romfs = root.join("romfs");
    std::fs::create_dir_all(&exefs).unwrap();
    std::fs::create_dir_all(&romfs).unwrap();
    let mut module = vec![0u8; 0x200];
    module[0..4].copy_from_slice(b"NSO0");
    module[0x10..0x14].copy_from_slice(&0x104u32.to_le_bytes());
    module[0x1c..0x20].copy_from_slice(&0x100u32.to_le_bytes());
    module[0x2c..0x30].copy_from_slice(&4u32.to_le_bytes());
    module[0x100..0x104].copy_from_slice(b"app\0");
    std::fs::write(exefs.join("main"), module).unwrap();
    std::fs::write(romfs.join("Fs.bin.zst"), b"index").unwrap();
}

/// Copy the fake engine binary to `dest` under the game executable's name.
fn copy_fake_engine(source: &Path, dest: &Path) {
    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
    std::fs::copy(source, dest).expect("copy the fake engine");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn report(output: &Output) -> HashMap<String, String> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

fn field<'a>(fields: &'a HashMap<String, String>, name: &str) -> &'a str {
    fields
        .get(name)
        .unwrap_or_else(|| panic!("the fallback probe did not print {name}"))
}

fn trace_field<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let prefix = format!("{name}=");
    line.split('\t')
        .find_map(|part| part.strip_prefix(prefix.as_str()))
}

#[test]
fn direct_start_prepares_launches_fake_engine_and_falls_back_to_game_setup() {
    let temp = tempfile::tempdir().expect("a temporary folder");
    let data = temp.path().join("recompdata");
    let profile = temp.path().join("profile");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(&home).unwrap();

    let local_app_data = temp.path().join("localappdata");
    std::fs::create_dir_all(&local_app_data).unwrap();
    let dump = temp.path().join("Fake Game Dump ü 日本");
    synthetic_dump(&dump);
    let dump_text = dump.to_str().unwrap();

    // A fake engine checkout with the markers the real engine resolver checks.
    let engine_root = temp.path().join("fake-engine");
    std::fs::create_dir_all(engine_root.join("game-build")).unwrap();
    std::fs::create_dir_all(engine_root.join("recomp")).unwrap();
    std::fs::create_dir_all(engine_root.join("runtime")).unwrap();
    std::fs::write(engine_root.join("recomp").join("CMakeLists.txt"), "").unwrap();
    std::fs::write(engine_root.join("runtime").join("CMakeLists.txt"), "").unwrap();
    let engine_name = if cfg!(windows) {
        "weavecore.exe"
    } else {
        "weavecore"
    };
    let fake_engine = PathBuf::from(env!("CARGO_BIN_EXE_ew_fake_engine"));
    // The real engine lookup checks the checkout layout while resolving the root,
    // then uses RecompLauncher's data-folder build path for the selected root.
    copy_fake_engine(
        &fake_engine,
        &engine_root
            .join("game-build")
            .join("weavecore")
            .join("build")
            .join("release")
            .join(engine_name),
    );
    let data_build_exe = data
        .join("build")
        .join("weavecore")
        .join("release")
        .join(engine_name);
    copy_fake_engine(&fake_engine, &data_build_exe);

    let trace = temp.path().join("fake-engine-trace.log");
    let output = Command::new(env!("CARGO_BIN_EXE_EmblemWeave"))
        .args(["--game", dump_text])
        .current_dir(temp.path())
        .env("RECOMPLAUNCHER", "1")
        .env("RECOMPLAUNCHER_DATA", &data)
        .env("EW_ENGINE", &engine_root)
        .env("EW_TEST_FAKE_ENGINE", "1")
        .env("EW_TEST_DIRECT_FALLBACK", "1")
        .env("EW_FAKE_ENGINE_TRACE", &trace)
        // Keep the profile and home folders away from the developer's data.
        .env("APPDATA", &profile)
        .env("LOCALAPPDATA", &local_app_data)
        .env("XDG_CONFIG_HOME", &profile)
        .env("HOME", &home)
        .env_remove("APPIMAGE")
        .env_remove("APPDIR")
        .output()
        .expect("start EmblemWeave");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let context = format!("stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        output.status.success(),
        "EmblemWeave exited with {:?}\n{context}",
        output.status
    );

    // The real watcher saw the engine exit with code 1, the direct start failed,
    // and the launcher window's state puts Game Setup on screen.
    let fields = report(&output);
    assert_eq!(field(&fields, "outcome"), "fallback", "{context}");
    assert_eq!(field(&fields, "page"), "Game Setup", "{context}");
    assert_eq!(field(&fields, "game_valid"), "true", "{context}");
    assert_eq!(field(&fields, "game_root"), dump_text, "{context}");
    assert_eq!(
        field(&fields, "exefs"),
        dump.join("exefs").display().to_string(),
        "{context}"
    );
    assert_eq!(
        field(&fields, "romfs"),
        dump.join("romfs").display().to_string(),
        "{context}"
    );
    assert_eq!(field(&fields, "config_saved"), "false", "{context}");
    let reason = field(&fields, "reason");
    assert!(
        reason.contains("the game did not keep running"),
        "{reason}\n{context}"
    );
    assert!(reason.contains("exited with code 1"), "{reason}\n{context}");
    assert_eq!(
        field(&fields, "notice"),
        format!("EmblemWeave could not start directly, so the launcher opened: {reason}"),
        "{context}"
    );

    // The fake engine ran once for preparation and once for the game launch.
    let trace_text = std::fs::read_to_string(&trace)
        .unwrap_or_else(|error| panic!("reading {}: {error}\n{context}", trace.display()));
    let lines: Vec<&str> = trace_text.lines().collect();
    let prepare_at = lines
        .iter()
        .position(|line| trace_field(line, "mode") == Some("prepare"))
        .unwrap_or_else(|| panic!("no preparation trace:\n{trace_text}\n{context}"));
    let launch_at = lines
        .iter()
        .position(|line| trace_field(line, "mode") == Some("launch"))
        .unwrap_or_else(|| panic!("no engine launch trace:\n{trace_text}\n{context}"));
    assert!(
        prepare_at < launch_at,
        "preparation must precede launch:\n{trace_text}"
    );
    let expected_exefs = dump.join("exefs").display().to_string();
    let expected_romfs = dump.join("romfs").display().to_string();
    let prepare = lines[prepare_at];
    assert_eq!(
        trace_field(prepare, "exefs"),
        Some(expected_exefs.as_str()),
        "{prepare}"
    );
    assert_eq!(
        trace_field(prepare, "romfs"),
        Some(expected_romfs.as_str()),
        "{prepare}"
    );
    let launch = lines[launch_at];
    assert_eq!(trace_field(launch, "ini_exists"), Some("true"), "{launch}");
    let run_folder = PathBuf::from(trace_field(launch, "cwd").unwrap_or_default());
    assert_eq!(
        std::fs::canonicalize(&run_folder).expect("launch folder"),
        std::fs::canonicalize(data.join("play")).expect("run folder"),
        "{launch}"
    );
    let ini = PathBuf::from(trace_field(launch, "ini").unwrap_or_default());
    assert_eq!(
        std::fs::canonicalize(&ini).expect("emblemweave.ini"),
        std::fs::canonicalize(data.join("play").join("emblemweave.ini"))
            .expect("run emblemweave.ini"),
        "{launch}"
    );
    // The generated run configuration must name the selected dump, not just
    // contain the words exefs and romfs.
    let ini_text = std::fs::read_to_string(&ini).expect("the launch emblemweave.ini");
    let flat_ini = ini_text.replace('\\', "/");
    // Windows launches from the prepared ExeFS copy made from the chosen dump;
    // Linux points at the chosen dump's ExeFS directly. Both use its RomFS.
    let expected_ini_exefs = if cfg!(windows) {
        engine_root.join("game").join("dump").join("exefs")
    } else {
        dump.join("exefs")
    };
    let flat_exefs = expected_ini_exefs.display().to_string().replace('\\', "/");
    let flat_romfs = expected_romfs.replace('\\', "/");
    assert!(
        flat_ini.lines().any(|line| {
            let line = line.trim();
            line.starts_with("exefs") && line.contains(&flat_exefs)
        }),
        "emblemweave.ini does not name the launch ExeFS:\n{ini_text}"
    );
    assert!(
        flat_ini.lines().any(|line| {
            let line = line.trim();
            line.starts_with("romfs") && line.contains(&flat_romfs)
        }),
        "emblemweave.ini does not name the selected RomFS:\n{ini_text}"
    );

    // Preparation completed through the normal marker and the launcher logged the failure.
    let marker_text = std::fs::read_to_string(data.join("cache").join("prepare.done"))
        .expect("the preparation marker");
    let marker: Value = serde_json::from_str(&marker_text).expect("marker JSON");
    assert_eq!(
        marker["game"],
        Value::String(dump_text.to_string()),
        "{marker_text}"
    );
    assert!(
        marker["build"]
            .as_str()
            .is_some_and(|stamp| !stamp.is_empty()),
        "marker has no build stamp: {marker_text}"
    );
    let log =
        std::fs::read_to_string(data.join("logs").join("launcher.log")).expect("launcher.log");
    assert!(log.contains("Direct launch failed"), "{log}");
    assert!(log.contains("the game did not keep running"), "{log}");
}
