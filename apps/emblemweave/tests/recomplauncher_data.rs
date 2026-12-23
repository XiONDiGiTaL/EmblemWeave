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
        Command::new(env!("CARGO_BIN_EXE_EmblemWeave"))
            .arg(arg)
            .env("RECOMPLAUNCHER_DATA", &self.data)
            .env("RECOMPLAUNCHER", "1")
            // If the launcher ignores RECOMPLAUNCHER_DATA, these make it resolve
            // an isolated profile instead of the developer's real one. The
            // assertions below then fail on the paths, not by touching real data.
            .env("APPDATA", &self.profile)
            .env("XDG_CONFIG_HOME", &self.profile)
            .env("HOME", &self.home)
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

/// The generated engine folders a build, a play and the shader caches use stay under `{data}` when RecompLauncher
/// started an install; the shipped engine checkout stays read only. The executable is copied into a fake install
/// so the engine checkout beside it is the one the launcher resolves.
#[test]
fn recomplauncher_data_owns_the_generated_engine_folders() {
    let temp = tempfile::tempdir().expect("a temporary folder");
    let install = temp.path().join("install");
    let root = install.join("engine").join("fefw-recomp");
    std::fs::create_dir_all(root.join("game-build")).unwrap();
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
