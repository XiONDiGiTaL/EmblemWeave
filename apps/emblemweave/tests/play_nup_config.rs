//! Launcher-to-runtime integration for normal Play configuration.
//!
//! The real EmblemWeave executable writes `emblemweave.ini` through the normal Play
//! configuration path for a packed .nup, mods and add-on content. The runtime
//! test executable then loads that file through its real ini parser and serves
//! the package, the mod layer and the active add-on pack, with the disabled
//! pack excluded and no `work/romfs-overlay` created.

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const ACTIVE_DLC: &str = "04007EF01F8AF001";
const EXCLUDED_DLC: &str = "04007EF01F8AF002";
const BASE_TITLE: u64 = 0x0400_7EF0_1F8A_F000;
const MOD_OVERRIDE: &str = "mod-override";
const MOD_EXTRA: &str = "mod-extra";
const NUP_FILE_B: &str = "packed-from-nup";

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("repository root")
        .to_path_buf()
}

/// The runtime test executable: `EW_NXRT_TESTS_BIN` when set, otherwise the
/// usual local build folders. A missing runtime build skips this test unless
/// `EW_REQUIRE_NXRT_TESTS` is set.
fn runtime_test_binary() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("EW_NXRT_TESTS_BIN") {
        let path = PathBuf::from(path);
        assert!(
            path.is_file(),
            "EW_NXRT_TESTS_BIN points to {}, which is not a file",
            path.display()
        );
        return Some(path);
    }
    let exe = if cfg!(windows) {
        "nxrt_tests.exe"
    } else {
        "nxrt_tests"
    };
    let root = repo_root();
    let roots = [
        root.join("engine/weavecore/runtime/build-linux"),
        root.join("engine/weavecore/runtime/build/linux-native"),
        root.join("engine/weavecore/runtime/build/linux-native-dav1d"),
        root.join("engine/weavecore/runtime/build/release"),
        root.join("engine/weavecore/runtime/build/debug"),
        root.join("engine/weavecore/runtime/build/engine-ci"),
        root.join("engine/weavecore/runtime/build/engine-units-ci"),
        root.join("engine/weavecore/runtime/build"),
        root.join("build/engine-units-ci"),
        root.join("build/linux-native"),
        root.join("target/engine-build/runtime/release"),
    ];
    roots
        .into_iter()
        .map(|dir| dir.join(exe))
        .find(|p| p.is_file())
}

fn put(v: &mut [u8], off: usize, x: u64, n: usize) {
    for i in 0..n {
        v[off + i] = (x >> (8 * i)) as u8;
    }
}

/// A minimal `.nup` whose RomFS holds `/a.bin` and `/d/b.bin` as zstd frames.
fn packed_nup(a: &[u8], b: &[u8]) -> Vec<u8> {
    let sa = zstd::bulk::compress(a, 3).expect("compress a.bin");
    let sb = zstd::bulk::compress(b, 3).expect("compress b.bin");
    let a_name = "a.bin";
    let b_name = "b.bin";
    let pool = format!("romfsd{a_name}{b_name}");
    let a_off = 6usize;
    let b_off = a_off + a_name.len();
    let dirs = 3usize;
    let files = 2usize;
    let slots = 4usize;
    let dir_at = 0x30 + 0x40;
    let file_at = dir_at + 0x18 * dirs;
    let child_at = file_at + 0x50 * files;
    let pool_at = child_at + 4 * slots;
    let toc_size = pool_at + pool.len();
    let blob = (0x80 + toc_size + 15) & !15;
    let a_at = blob;
    let b_at = (a_at + sa.len() + 15) & !15;
    let total = b_at + sb.len();
    let mut v = vec![0u8; total];
    v[..4].copy_from_slice(b"NUP\x01");
    put(&mut v, 0x04, 0x80, 2);
    put(&mut v, 0x06, 1, 2);
    put(&mut v, 0x08, 0x80, 8);
    put(&mut v, 0x10, toc_size as u64, 8);
    put(&mut v, 0x38, blob as u64, 8);
    put(&mut v, 0x40, total as u64, 8);
    put(&mut v, 0x48, 1, 4);
    let t = 0x80;
    v[t..t + 4].copy_from_slice(b"TOC\x01");
    put(&mut v, t + 4, 1, 4);
    put(&mut v, t + 8, dirs as u64, 8);
    put(&mut v, t + 0x10, files as u64, 8);
    put(&mut v, t + 0x18, pool_at as u64, 8);
    put(&mut v, t + 0x20, pool.len() as u64, 8);
    put(&mut v, t + 0x38, 0, 4);
    put(&mut v, t + 0x3c, 0xFFFF_FFFF, 4);
    put(&mut v, t + 0x40, 1, 4);
    put(&mut v, t + 0x44, 655360, 4);
    v[t + 0x48] = 1;
    let dirs_rec = [[0u64, 0, 0, 1], [0, 5, 1, 2], [5, 1, 3, 1]];
    for (i, rec) in dirs_rec.iter().enumerate() {
        for (k, value) in rec.iter().enumerate() {
            put(&mut v, t + dir_at + 0x18 * i + 4 * k, *value, 4);
        }
    }
    let fr = [
        [
            a_off as u64,
            a_name.len() as u64,
            a.len() as u64,
            a_at as u64,
            sa.len() as u64,
        ],
        [
            b_off as u64,
            b_name.len() as u64,
            b.len() as u64,
            b_at as u64,
            sb.len() as u64,
        ],
    ];
    for (i, rec) in fr.iter().enumerate() {
        let r = t + file_at + 0x50 * i;
        put(&mut v, r, rec[0], 4);
        put(&mut v, r + 4, rec[1], 4);
        put(&mut v, r + 8, rec[2], 8);
        put(&mut v, r + 0x10, rec[3], 8);
        put(&mut v, r + 0x18, rec[4], 8);
        v[r + 0x40] = 1;
    }
    for (i, kid) in [1u64, 3, 2, 4].into_iter().enumerate() {
        put(&mut v, t + child_at + 4 * i, kid, 4);
    }
    v[t + pool_at..t + pool_at + pool.len()].copy_from_slice(pool.as_bytes());
    v[a_at..a_at + sa.len()].copy_from_slice(&sa);
    v[b_at..b_at + sb.len()].copy_from_slice(&sb);
    let digest = Sha256::digest(&v[t..t + toc_size]);
    v[24..56].copy_from_slice(&digest);
    v
}

fn parse_ini(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut section = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
        } else if let Some((key, value)) = line.split_once('=') {
            out.insert(
                format!("{section}.{}", key.trim().to_ascii_lowercase()),
                value.trim().to_string(),
            );
        }
    }
    out
}

fn normalized(p: &Path) -> String {
    p.display().to_string().replace('\\', "/")
}

fn assert_no_overlay(root: &Path, run: &Path, data: &Path) {
    for path in [
        root.join("work/romfs-overlay"),
        run.join("work/romfs-overlay"),
        data.join("work/romfs-overlay"),
        data.join("cache/engine/work/romfs-overlay"),
    ] {
        assert!(
            !path.exists(),
            "the normal Play path created {}",
            path.display()
        );
    }
}

fn assert_success(output: &Output, what: &str) {
    assert!(
        output.status.success(),
        "{what} failed with {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn clear_nxrt_env(cmd: &mut Command) {
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("NXRT_")
        {
            cmd.env_remove(key);
        }
    }
}

fn wait_for_output(mut child: Child, what: &str) -> Output {
    const TIMEOUT: Duration = Duration::from_secs(120);
    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .unwrap_or_else(|e| panic!("wait for {what}: {e}"))
        {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let status = child.wait().ok();
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            if let Some(mut pipe) = child.stdout.take() {
                let _ = pipe.read_to_end(&mut stdout);
            }
            if let Some(mut pipe) = child.stderr.take() {
                let _ = pipe.read_to_end(&mut stderr);
            }
            panic!(
                "{what} timed out after {}s with {status:?}\nstdout:\n{}\nstderr:\n{}",
                TIMEOUT.as_secs(),
                String::from_utf8_lossy(&stdout),
                String::from_utf8_lossy(&stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    if let Some(mut pipe) = child.stdout.take() {
        let _ = pipe.read_to_end(&mut stdout);
    }
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_end(&mut stderr);
    }
    Output {
        status,
        stdout,
        stderr,
    }
}

fn run_probe(mut cmd: Command, what: &str) -> Output {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = cmd.spawn().unwrap_or_else(|e| panic!("start {what}: {e}"));
    wait_for_output(child, what)
}

fn runtime_command(runtime: &Path, args: &[&str], run: &Path) -> Command {
    let mut cmd = Command::new(runtime);
    cmd.args(args).current_dir(run);
    clear_nxrt_env(&mut cmd);
    cmd
}

#[test]
fn normal_play_config_streams_packed_nup_with_mods_and_dlc_without_overlay() {
    let Some(runtime) = runtime_test_binary() else {
        assert!(
            std::env::var_os("EW_REQUIRE_NXRT_TESTS").is_none(),
            "EW_REQUIRE_NXRT_TESTS is set, but no nxrt_tests binary was found; build nxrt_tests or set EW_NXRT_TESTS_BIN"
        );
        eprintln!(
            "skipping launcher-to-runtime Play configuration test: build nxrt_tests or set EW_NXRT_TESTS_BIN"
        );
        return;
    };

    let temp = tempfile::tempdir().expect("a temporary folder");
    let data = temp.path().join("data");
    let profile = temp.path().join("profile");
    let root = temp.path().join("engine");
    let dump = temp.path().join("dump");
    let exefs = root.join("game/dump/exefs");
    for dir in [&data, &profile, &dump, &exefs, &root.join("game-build")] {
        std::fs::create_dir_all(dir).expect("create fixture folder");
    }
    std::fs::write(exefs.join("rtld"), b"rtld").expect("write exefs fixture");

    // A built executable in the launcher data layout the real launcher resolves.
    #[cfg(windows)]
    let exe = data.join("build/weavecore/release/weavecore.exe");
    #[cfg(not(windows))]
    let exe = data.join("build/native-weavecore/game/weavecore");
    std::fs::create_dir_all(exe.parent().unwrap()).expect("create exe folder");
    #[cfg(windows)]
    std::fs::write(&exe, b"MZ").expect("write exe fixture");
    #[cfg(not(windows))]
    std::fs::write(&exe, b"\x7fELF").expect("write exe fixture");

    let nup = dump.join("game.nup");
    std::fs::write(&nup, packed_nup(b"nup-a", NUP_FILE_B.as_bytes())).expect("write fixture NUP");

    let dlc = dump.join("dlc");
    for (id, file, content) in [
        (ACTIVE_DLC, "dlc_active.txt", "active-dlc"),
        (EXCLUDED_DLC, "dlc_excluded.txt", "excluded-dlc"),
    ] {
        let romfs = dlc.join(id).join("0").join("romfs");
        std::fs::create_dir_all(&romfs).expect("create DLC fixture");
        std::fs::write(romfs.join(file), content).expect("write DLC fixture file");
    }
    let registry = serde_json::json!({
        "schema": 1,
        "packages": [
            {"id": ACTIVE_DLC, "slot": "0", "enabled": true, "base_title": format!("{BASE_TITLE:016X}")},
            {"id": EXCLUDED_DLC, "slot": "0", "enabled": false, "base_title": format!("{BASE_TITLE:016X}")},
        ]
    });
    std::fs::write(
        dlc.join(".emblemweave-dlc.json"),
        serde_json::to_string_pretty(&registry).unwrap(),
    )
    .expect("write DLC registry");

    let run = data.join("play");
    let modrom = run.join("mods/TestMod/romfs");
    std::fs::create_dir_all(modrom.join("d")).expect("create mod fixture");
    std::fs::write(modrom.join("a.bin"), MOD_OVERRIDE).expect("write mod override");
    std::fs::write(modrom.join("d/extra.bin"), MOD_EXTRA).expect("write mod addition");

    let config = serde_json::json!({
        "paths": {
            "game_root": dump.display().to_string(),
            "exefs": exefs.display().to_string(),
            "romfs": nup.display().to_string(),
            "dlc": dlc.display().to_string(),
        }
    });
    std::fs::write(
        data.join("config.json"),
        serde_json::to_string_pretty(&config).unwrap(),
    )
    .expect("write launcher config");
    assert_no_overlay(&root, &run, &data);

    let mut launcher_cmd = Command::new(env!("CARGO_BIN_EXE_EmblemWeave"));
    launcher_cmd
        .arg("--write-play-config-probe")
        .current_dir(temp.path())
        .env("RECOMPLAUNCHER_DATA", &data)
        .env("RECOMPLAUNCHER", "1")
        .env("EW_ENGINE", &root)
        .env("APPDATA", &profile)
        .env("XDG_CONFIG_HOME", &profile)
        .env("HOME", &profile)
        .env_remove("APPIMAGE")
        .env_remove("APPDIR");
    clear_nxrt_env(&mut launcher_cmd);
    let launcher = run_probe(launcher_cmd, "launcher play-config probe");
    assert_success(&launcher, "launcher play-config probe");

    let ini = run.join("emblemweave.ini");
    let text = std::fs::read_to_string(&ini).expect("read launcher-written emblemweave.ini");
    let fields = parse_ini(&text);
    assert_eq!(
        fields.get("engine.packed_nup").map(String::as_str),
        Some("1"),
        "{text}"
    );
    assert_eq!(
        fields.get("engine.packed_stream").map(String::as_str),
        Some("1"),
        "{text}"
    );
    assert!(
        !fields.contains_key("fs.romfs_overlay")
            && !text.to_ascii_lowercase().contains("romfs_overlay"),
        "the normal Play configuration names an overlay:\n{text}"
    );
    assert_eq!(
        fields.get("fs.romfs").map(String::as_str),
        Some(normalized(&nup).as_str()),
        "{text}"
    );
    assert_eq!(
        fields.get("fs.mods").map(String::as_str),
        Some(normalized(&run.join("mods")).as_str()),
        "{text}"
    );
    assert_eq!(
        fields.get("aoc.dir").map(String::as_str),
        Some(normalized(&dlc).as_str()),
        "{text}"
    );
    assert_eq!(
        fields.get("aoc.exclude").map(String::as_str),
        Some(EXCLUDED_DLC),
        "{text}"
    );
    assert_no_overlay(&root, &run, &data);

    let runtime_out = run_probe(
        runtime_command(
            &runtime,
            &[
                "--child",
                "play_config_probe",
                ini.to_str().expect("UTF-8 ini path"),
                ACTIVE_DLC,
                EXCLUDED_DLC,
            ],
            &run,
        ),
        "runtime play-config probe",
    );
    assert_success(&runtime_out, "runtime play-config probe");
    assert_no_overlay(&root, &run, &data);
    for file in [
        dlc.join(ACTIVE_DLC).join("0/romfs/dlc_active.txt"),
        dlc.join(EXCLUDED_DLC).join("0/romfs/dlc_excluded.txt"),
    ] {
        assert!(file.is_file(), "DLC file disappeared: {}", file.display());
    }
}
