//! End-to-end checks that the real launcher uses RecompLauncher storage.
//!
//! The unit tests exercise the resolver with a fake environment. These tests
//! start the actual `EmblemWeave` executable with `RECOMPLAUNCHER_DATA` set and
//! check two things: the folders it resolves, and the files it writes when asked
//! for a settings file, save profile, switched-off mod and log.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Output};

/// An isolated environment: this test's own `recompdata`, an empty profile
/// folder where the launcher would otherwise write, and a home folder.
struct Sandbox {
    _temp: tempfile::TempDir,
    data: PathBuf,
    profile: PathBuf,
    home: PathBuf,
}

impl Sandbox {
    fn new() -> Sandbox {
        let temp = tempfile::tempdir().expect("a temporary folder");
        let data = temp.path().join("recompdata");
        let profile = temp.path().join("profile");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        Sandbox {
            _temp: temp,
            data,
            profile,
            home,
        }
    }

    fn run(&self, arg: &str) -> Output {
        self.run_args(&[arg])
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_EmblemWeave"));
        command
            .args(args)
            .env("RECOMPLAUNCHER_DATA", &self.data)
            // If the launcher ignores RECOMPLAUNCHER_DATA, these make it resolve
            // an isolated profile instead of the developer's real one. The
            // assertions below then fail on the paths, not by touching real data.
            .env("APPDATA", &self.profile)
            .env("XDG_CONFIG_HOME", &self.profile)
            .env("HOME", &self.home)
            .env_remove("EW_ENGINE")
            .env_remove("APPIMAGE")
            .env_remove("APPDIR");
        command
    }

    fn run_args(&self, args: &[&str]) -> Output {
        self.command(args)
            .env("RECOMPLAUNCHER", "1")
            .output()
            .expect("start EmblemWeave")
    }

    fn run_args_standalone(&self, args: &[&str]) -> Output {
        self.command(args)
            .env_remove("RECOMPLAUNCHER")
            .output()
            .expect("start EmblemWeave")
    }
}

fn succeeded(output: &Output) {
    assert!(
        output.status.success(),
        "EmblemWeave exited with {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn report(output: &Output) -> (String, HashMap<String, String>) {
    let stdout = String::from_utf8(output.stdout.clone()).expect("the report is UTF-8");
    let fields = stdout
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    (stdout, fields)
}

fn field<'a>(fields: &'a HashMap<String, String>, name: &str) -> &'a str {
    fields
        .get(name)
        .unwrap_or_else(|| panic!("the launcher did not print {name}"))
}

fn path(fields: &HashMap<String, String>, name: &str) -> PathBuf {
    PathBuf::from(field(fields, name))
}

#[test]
fn recomplauncher_data_owns_settings_saves_mods_and_logs() {
    let sandbox = Sandbox::new();
    let output = sandbox.run("--print-storage-paths");
    succeeded(&output);
    let (stdout, fields) = report(&output);

    assert_eq!(field(&fields, "mode"), "launcher", "{stdout}");
    assert_eq!(path(&fields, "data"), sandbox.data, "{stdout}");
    assert_eq!(path(&fields, "settings"), sandbox.data.join("config.json"));
    assert_eq!(path(&fields, "saves"), sandbox.data.join("save"));
    assert_eq!(
        path(&fields, "mods"),
        sandbox.data.join("play").join("mods")
    );
    assert_eq!(path(&fields, "logs"), sandbox.data.join("logs"));

    for name in ["settings", "saves", "mods", "logs"] {
        let resolved = path(&fields, name);
        assert!(
            resolved.starts_with(&sandbox.data),
            "{name} resolved to {} outside {}",
            resolved.display(),
            sandbox.data.display()
        );
        assert!(
            !resolved.starts_with(&sandbox.profile),
            "{name} fell back to the profile: {}",
            resolved.display()
        );
    }
}

#[test]
fn recomplauncher_data_receives_written_settings_saves_mods_and_logs() {
    let sandbox = Sandbox::new();
    let output = sandbox.run("--write-storage-probe");
    succeeded(&output);
    let (stdout, fields) = report(&output);

    // The settings file, written through `Config::save` with the settings as
    // they load: saving it must not change a preference. The update check is on
    // by default and has to stay on.
    let settings = path(&fields, "settings_file");
    assert_eq!(settings, sandbox.data.join("config.json"), "{stdout}");
    let written: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&settings).expect("the written settings file"),
    )
    .expect("settings JSON");
    assert_eq!(
        written["updates"]["check"],
        serde_json::Value::Bool(true),
        "the probe changed a preference: {stdout}"
    );

    // A save profile created through the Saves page's own writer.
    let save = path(&fields, "save_file");
    assert_eq!(
        std::fs::read_to_string(&save).expect("the written save marker"),
        "EmblemWeave empty profile\n",
        "{stdout}"
    );

    // A mod folder with the manifest the Mods page reads. Its `_` prefix is how
    // a mod is switched off: the engine skips the folder and the Mods page
    // lists it disabled, so the probe never adds a live mod.
    let mod_file = path(&fields, "mod_file");
    assert_eq!(
        mod_file,
        sandbox
            .data
            .join("play")
            .join("mods")
            .join("_RecompLauncher probe")
            .join("emblemweave.json"),
        "{stdout}"
    );
    let mod_folder = mod_file.parent().expect("the mod folder");
    assert!(
        mod_folder
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('_')),
        "the probe mod is not switched off: {}",
        mod_folder.display()
    );
    for payload in ["romfs", "exefs"] {
        assert!(
            !mod_folder.join(payload).exists(),
            "the probe mod carries loadable {payload} content: {}",
            mod_folder.display()
        );
    }
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&mod_file).expect("the written mod manifest"),
    )
    .expect("mod manifest JSON");
    assert_eq!(manifest["title"], "RecompLauncher probe", "{stdout}");

    // A job log, opened the way a build or check opens one.
    let log = path(&fields, "log_file");
    let text = std::fs::read_to_string(&log).expect("the written log");
    assert!(
        text.contains("EmblemWeave "),
        "the log header is missing: {text}"
    );
    assert!(
        text.contains("storage probe"),
        "the probe line is missing: {text}"
    );

    for (name, file) in [
        ("settings", settings),
        ("save", save),
        ("mod", mod_file),
        ("log", log),
    ] {
        assert!(
            file.starts_with(&sandbox.data),
            "{name} was written to {} outside {}",
            file.display(),
            sandbox.data.display()
        );
        assert!(
            !file.starts_with(&sandbox.profile),
            "{name} was written to the profile: {}",
            file.display()
        );
        assert!(file.is_file(), "{name} is missing: {}", file.display());
    }
}

/// An extracted game dump with a readable `main` module and a non-empty RomFS.
fn synthetic_dump(root: &std::path::Path) {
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

/// RecompLauncher's setup step reports a bad game pick as `wrong-input` and leaves no completion
/// marker behind, so Easy Setup can reopen the row and retry.
#[test]
fn prepare_reports_a_missing_game_as_wrong_input() {
    let sandbox = Sandbox::new();
    let marker = sandbox.data.join("cache").join("prepare.done");
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    std::fs::write(&marker, "old marker").unwrap();
    let missing = sandbox.profile.join("not-a-game.nup");
    let output = sandbox.run_args(&["--prepare", "--game", missing.to_str().unwrap()]);
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout
            .lines()
            .any(|line| line == "wrong-input game that path is not there"),
        "stdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !marker.exists(),
        "a failed prepare must clear an old completion marker"
    );
}

/// A game input that exists but is not a complete dump is refused with a useful reason, is logged,
/// and leaves no prepare marker. The path has spaces and non-ASCII characters.
#[test]
fn prepare_rejects_a_dump_missing_required_content_and_logs_it() {
    let sandbox = Sandbox::new();
    let temp = tempfile::tempdir().unwrap();
    let dump = temp.path().join("My Dump ü 日本");
    std::fs::create_dir_all(dump.join("exefs")).unwrap();
    std::fs::create_dir_all(dump.join("romfs")).unwrap();
    std::fs::write(dump.join("romfs").join("Fs.bin.zst"), b"index").unwrap();
    let marker = sandbox.data.join("cache").join("prepare.done");
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    std::fs::write(&marker, "old marker").unwrap();
    let path = dump.to_str().unwrap();
    let output = sandbox.run_args(&["--prepare", "--game", path]);
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout
            .lines()
            .any(|line| { line.starts_with("wrong-input game ExeFS: ") && line.contains("main") }),
        "stdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !marker.exists(),
        "a failed prepare must clear an old completion marker"
    );
    let log = std::fs::read_to_string(sandbox.data.join("logs").join("launcher.log"))
        .expect("launcher.log");
    assert!(
        log.contains("RecompLauncher setup rejected the game input"),
        "{log}"
    );
}

#[test]
fn startup_without_arguments_keeps_the_normal_launcher() {
    let sandbox = Sandbox::new();
    for output in [
        sandbox.run_args(&["--print-startup-intent"]),
        sandbox.run_args_standalone(&["--print-startup-intent"]),
    ] {
        succeeded(&output);
        let (stdout, fields) = report(&output);
        assert_eq!(field(&fields, "intent"), "launcher", "{stdout}");
    }
}

/// A standalone `--game` selects the dump for the launcher; it does not auto-start the game.
#[test]
fn standalone_game_argument_keeps_the_launcher_and_selects_the_dump() {
    let sandbox = Sandbox::new();
    let temp = tempfile::tempdir().unwrap();
    let dump = temp.path().join("My Game Dump ü");
    synthetic_dump(&dump);
    let path = dump.to_str().unwrap();
    let output = sandbox.run_args_standalone(&["--print-startup-intent", "--game", path]);
    succeeded(&output);
    let (stdout, fields) = report(&output);
    assert_eq!(field(&fields, "intent"), "launcher", "{stdout}");
    assert_eq!(field(&fields, "game"), path, "{stdout}");
}

/// RecompLauncher passes `--game {input:game}` with `RECOMPLAUNCHER=1`; a valid dump resolves to a
/// direct start for paths with spaces and non-ASCII characters, in both argument forms.
#[test]
fn recomplauncher_valid_game_input_resolves_a_direct_launch() {
    let sandbox = Sandbox::new();
    let temp = tempfile::tempdir().unwrap();
    let dump = temp.path().join("My Game Dump ü 日本");
    synthetic_dump(&dump);
    let path = dump.to_str().unwrap();
    let equals = format!("--game={path}");
    for extra in [vec!["--game", path], vec![equals.as_str()]] {
        let mut args = vec!["--print-startup-intent"];
        args.extend(extra);
        let output = sandbox.run_args(&args);
        succeeded(&output);
        let (stdout, fields) = report(&output);
        assert_eq!(field(&fields, "intent"), "direct", "{stdout}");
        assert_eq!(field(&fields, "game_root"), path, "{stdout}");
        assert_eq!(path_at(&fields, "exefs"), dump.join("exefs"), "{stdout}");
        assert_eq!(path_at(&fields, "romfs"), dump.join("romfs"), "{stdout}");
        assert_eq!(field(&fields, "dlc"), "", "{stdout}");
    }
}

fn path_at(fields: &HashMap<String, String>, name: &str) -> PathBuf {
    PathBuf::from(field(fields, name))
}

#[test]
fn recomplauncher_invalid_and_nonexistent_game_paths_report_useful_errors() {
    let sandbox = Sandbox::new();
    let temp = tempfile::tempdir().unwrap();
    let not_a_dump = temp.path().join("not a game dump");
    std::fs::create_dir_all(&not_a_dump).unwrap();
    let output = sandbox.run_args(&[
        "--print-startup-intent",
        "--game",
        not_a_dump.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no ExeFS"), "{stderr}");

    let missing = temp.path().join("missing dump.nup");
    let output = sandbox.run_args(&[
        "--print-startup-intent",
        "--game",
        missing.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("is not there"), "{stderr}");
}

#[test]
fn recomplauncher_missing_required_content_is_reported() {
    let sandbox = Sandbox::new();
    let temp = tempfile::tempdir().unwrap();
    let dump = temp.path().join("empty exefs");
    std::fs::create_dir_all(dump.join("exefs")).unwrap();
    std::fs::create_dir_all(dump.join("romfs")).unwrap();
    std::fs::write(dump.join("romfs").join("Fs.bin.zst"), b"index").unwrap();
    let output = sandbox.run_args(&["--print-startup-intent", "--game", dump.to_str().unwrap()]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ExeFS") && stderr.contains("main"),
        "{stderr}"
    );

    let empty_romfs = temp.path().join("empty romfs");
    synthetic_dump(&empty_romfs);
    std::fs::remove_dir_all(empty_romfs.join("romfs")).unwrap();
    std::fs::create_dir_all(empty_romfs.join("romfs")).unwrap();
    let output = sandbox.run_args(&[
        "--print-startup-intent",
        "--game",
        empty_romfs.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("RomFS") && stderr.contains("empty"),
        "{stderr}"
    );
}

/// An already registered dump resolves to the same paths on repeated launches without rewriting the
/// saved configuration. A bare `--direct` keeps using the saved selection.
#[test]
fn recomplauncher_registered_dump_and_repeated_launches_keep_saved_state() {
    let sandbox = Sandbox::new();
    let temp = tempfile::tempdir().unwrap();
    let dump = temp.path().join("Registered Dump");
    synthetic_dump(&dump);
    let path = dump.to_str().unwrap();
    let saved = serde_json::json!({
        "paths": {
            "game_root": path,
            "exefs": dump.join("exefs").display().to_string(),
            "romfs": dump.join("romfs").display().to_string()
        }
    });
    std::fs::create_dir_all(&sandbox.data).unwrap();
    let config_path = sandbox.data.join("config.json");
    let saved_text = serde_json::to_string_pretty(&saved).unwrap();
    std::fs::write(&config_path, &saved_text).unwrap();

    let mut previous = None;
    for _ in 0..2 {
        let output = sandbox.run_args(&["--print-startup-intent", "--game", path]);
        succeeded(&output);
        let (stdout, fields) = report(&output);
        assert_eq!(field(&fields, "intent"), "direct", "{stdout}");
        assert_eq!(field(&fields, "game_root"), path, "{stdout}");
        assert_eq!(path_at(&fields, "exefs"), dump.join("exefs"), "{stdout}");
        assert_eq!(path_at(&fields, "romfs"), dump.join("romfs"), "{stdout}");
        if let Some(previous) = previous.as_deref() {
            assert_eq!(previous, stdout);
        }
        previous = Some(stdout);
        assert_eq!(
            std::fs::read_to_string(&config_path).unwrap(),
            saved_text,
            "resolving a direct launch must not rewrite the saved selection"
        );
    }

    let output = sandbox.run_args(&["--print-startup-intent", "--direct"]);
    succeeded(&output);
    let (stdout, fields) = report(&output);
    assert_eq!(field(&fields, "intent"), "direct", "{stdout}");
    assert_eq!(field(&fields, "game_root"), path, "{stdout}");
    assert_eq!(path_at(&fields, "exefs"), dump.join("exefs"), "{stdout}");
}

/// The generated engine folders a build, a play and the shader caches use stay under `{data}` when RecompLauncher
/// started an install; the shipped engine checkout stays read only. The executable is copied into a fake install
/// so the engine checkout beside it is the one the launcher resolves.
#[test]
fn recomplauncher_data_owns_the_generated_engine_folders() {
    let temp = tempfile::tempdir().expect("a temporary folder");
    let install = temp.path().join("install");
    let root = install.join("engine").join("weavecore");
    std::fs::create_dir_all(root.join("game-build")).unwrap();
    std::fs::create_dir_all(root.join("recomp")).unwrap();
    std::fs::create_dir_all(root.join("runtime")).unwrap();
    std::fs::write(root.join("recomp").join("CMakeLists.txt"), "").unwrap();
    std::fs::write(root.join("runtime").join("CMakeLists.txt"), "").unwrap();
    let exe = install.join(if cfg!(windows) {
        "EmblemWeave.exe"
    } else {
        "EmblemWeave"
    });
    std::fs::copy(env!("CARGO_BIN_EXE_EmblemWeave"), &exe)
        .expect("copy the launcher into the fake install");
    let data = temp.path().join("recompdata");
    let profile = temp.path().join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let output = Command::new(&exe)
        .current_dir(temp.path())
        .arg("--print-storage-paths")
        .env("RECOMPLAUNCHER_DATA", &data)
        .env("RECOMPLAUNCHER", "1")
        .env("APPDATA", &profile)
        .env("XDG_CONFIG_HOME", &profile)
        .env("HOME", &profile)
        .env_remove("EW_ENGINE")
        .env_remove("APPIMAGE")
        .env_remove("APPDIR")
        .output()
        .expect("start EmblemWeave");
    succeeded(&output);
    let (stdout, fields) = report(&output);
    assert_eq!(field(&fields, "mode"), "launcher", "{stdout}");
    assert_eq!(path(&fields, "engine"), root, "{stdout}");
    for (name, expected) in [
        ("engine_output", data.join("cache").join("engine")),
        (
            "carried_tools",
            data.join("cache").join("engine").join("tools"),
        ),
        (
            "shader_corpus",
            data.join("cache").join("shaders").join("corpus"),
        ),
        (
            "shader_cache",
            data.join("cache").join("shaders").join("spirv"),
        ),
        ("bc7_cache", data.join("cache").join("bc7")),
    ] {
        let resolved = path(&fields, name);
        assert_eq!(resolved, expected, "{stdout}");
        assert!(
            resolved.starts_with(&data),
            "{name} resolved to {} outside {}",
            resolved.display(),
            data.display()
        );
        assert!(
            !resolved.starts_with(&install),
            "{name} stayed in the install: {}",
            resolved.display()
        );
    }
    assert!(
        !root.join("work").exists(),
        "a generated folder appeared in the engine checkout: {}",
        root.display()
    );
}
