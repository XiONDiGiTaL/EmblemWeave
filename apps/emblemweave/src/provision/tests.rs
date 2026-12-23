use super::*;
use std::io::Write as _;

const ZBIC_MODULE: &str = "def compress(data, level=3):\n    return b\"EWZ\" + bytes(data)\n\n\ndef decompress(data):\n    data = bytes(data)\n    if not data.startswith(b\"EWZ\"):\n        raise ValueError(\"bad ZBIC stream\")\n    return data[3:]\n";
const EMPTY_MODULE: &str = "";

fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    ew_format::hex(hasher.finalize())
}

fn b64_nopad(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        }
    }
    out
}

fn make_wheel(dir: &Path, dist: &str, version: &str, files: &[(&str, &str)]) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join(format!("{dist}-{version}-py3-none-any.whl"));
    let mut entries: Vec<(String, Vec<u8>)> = files
        .iter()
        .map(|(rel, content)| (rel.to_string(), content.as_bytes().to_vec()))
        .collect();
    let dist_info = format!("{dist}-{version}.dist-info");
    entries.push((
        format!("{dist_info}/METADATA"),
        format!("Metadata-Version: 2.1\nName: {dist}\nVersion: {version}\n").into_bytes(),
    ));
    entries.push((
        format!("{dist_info}/WHEEL"),
        b"Wheel-Version: 1.0\nGenerator: EmblemWeave test\nRoot-Is-Purelib: true\nTag: py3-none-any\n"
            .to_vec(),
    ));
    let mut record = String::new();
    for (rel, content) in &entries {
        let digest = Sha256::digest(content);
        record.push_str(&format!(
            "{rel},sha256={},{}\n",
            b64_nopad(&digest),
            content.len()
        ));
    }
    record.push_str(&format!("{dist_info}/RECORD,,\n"));
    entries.push((format!("{dist_info}/RECORD"), record.into_bytes()));
    let file = fs::File::create(&path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (rel, content) in &entries {
        zip.start_file(rel.as_str(), opts).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap();
    path
}

fn write_sums(wheels: &Path) {
    let mut names: Vec<String> = fs::read_dir(wheels)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".whl"))
        .collect();
    names.sort();
    let mut sums = String::new();
    for name in names {
        let hash = sha256_file(&wheels.join(&name)).unwrap();
        sums.push_str(&format!("{hash}  {name}\n"));
    }
    fs::write(wheels.join("SHA256SUMS"), sums).unwrap();
}

/// Write the synthetic wheels a package would carry, with a matching SHA256SUMS.
fn write_bundled_wheels(engine_root: &Path, player: bool, zbic_version: &str) -> PathBuf {
    let wheels = engine_root.join("wheels");
    remove_path(&wheels);
    fs::create_dir_all(&wheels).unwrap();
    make_wheel(
        &wheels,
        "zbic",
        zbic_version,
        &[("zbic/__init__.py", ZBIC_MODULE)],
    );
    if player {
        make_wheel(
            &wheels,
            "lz4",
            "4.4.5",
            &[
                ("lz4/__init__.py", EMPTY_MODULE),
                ("lz4/block.py", EMPTY_MODULE),
            ],
        );
        make_wheel(
            &wheels,
            "zstandard",
            "0.26.0",
            &[("zstandard/__init__.py", EMPTY_MODULE)],
        );
        make_wheel(
            &wheels,
            "capstone",
            "5.0.9",
            &[("capstone/__init__.py", EMPTY_MODULE)],
        );
    }
    write_sums(&wheels);
    wheels
}

/// A host Python that passes the same base probe production uses; `None` lets the wheel-based tests skip on a
/// machine without one.
fn host_base() -> Option<PathBuf> {
    for cmd in system_candidates() {
        if let Ok(info) = probe_base(&cmd) {
            if validate_base(&info, &cmd).is_ok() {
                return Some(cmd.program);
            }
        }
    }
    None
}

fn create_venv(base: &Path, venv: &Path, wheels: &Path, requirement: &str) {
    fs::create_dir_all(venv.parent().unwrap()).unwrap();
    let mut cmd = Command::new(base);
    cmd.args(["-m", "venv"]).arg(venv);
    prepare_python_env(&mut cmd, false);
    let out = run_cmd(&mut cmd, Duration::from_secs(180), &|| false);
    assert!(out.success, "creating a test venv failed: {}", out.tail(8));
    let python = venv_python(venv);
    let args: Vec<String> = [
        "-m",
        "pip",
        "install",
        "--no-index",
        "--find-links",
        &wheels.display().to_string(),
        requirement,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let out = run_pip_args(&python, &args, &|| false);
    assert!(
        out.success,
        "installing the test wheel failed: {}",
        out.tail(8)
    );
}

fn ensure_logged(m: &Manager, packages: &[Package]) -> (Result<PathBuf, String>, String) {
    let mut log = String::new();
    let result = m.ensure(packages, &mut |_, _| {}, &mut |line| {
        log.push_str(line);
        log.push('\n');
    });
    (result, log)
}

#[test]
fn version_compatibility_accepts_post_releases_and_rejects_older_versions() {
    assert!(version_compatible("1.0.1.post1", "1.0.1"));
    assert!(version_compatible("1.0.1.post1", "1.0.1.post1"));
    assert!(version_compatible("1.0.2", "1.0.1"));
    assert!(version_compatible("5.0.9", "5.0.9"));
    assert!(version_compatible("4.4.10", "4.4.5"));
    assert!(!version_compatible("1.0.0", "1.0.1"));
    assert!(!version_compatible("0.9.9", "1.0.1"));
    assert!(!version_compatible("not-a-version", "1.0.1"));
    assert_eq!(release_tuple("1.0.1.post1"), Some(vec![1, 0, 1]));
}

#[test]
fn wheel_pins_match_every_shipping_python_and_platform() {
    for cp in ["cp310", "cp311", "cp312", "cp313", "cp314"] {
        let minor: u32 = cp[3..].parse().unwrap();
        let version = format!("3.{minor}.7");
        for platform in ["win_amd64", "manylinux2014_x86_64", "manylinux2014_aarch64"] {
            let pin = wheel_pin(&version, platform).unwrap_or_else(|| panic!("{cp} {platform}"));
            assert_eq!(pin.cp, cp);
            assert_eq!(pin.platform, platform);
            assert!(
                pin.url.starts_with("https://files.pythonhosted.org/"),
                "{}",
                pin.url
            );
            assert!(pin.url.ends_with(pin.file), "{} {}", pin.url, pin.file);
            assert_eq!(pin.sha256.len(), 64);
            assert!(pin.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(pin.bytes > 100_000);
            assert!(pin.file.ends_with(".whl"));
        }
    }
    // Python 3.9 and 3.15 are not in the pinned table; they still work through the index fallback, but the wheel
    // lookup returns None instead of guessing a hash.
    assert!(wheel_pin("3.9.18", "win_amd64").is_none());
    assert!(wheel_pin("3.15.0", "win_amd64").is_none());
    assert!(wheel_pin("2.7.18", "win_amd64").is_none());
}

#[test]
fn base_probe_parser_rejects_old_and_incomplete_interpreters() {
    let cmd = PythonCmd {
        program: PathBuf::from("python-test"),
        leading: Vec::new(),
        origin: "test".into(),
    };
    // The version check runs before the platform check, so this linux probe fails on every host.
    let old = r#"EW_BASE {"version":"3.9.18","major":3,"minor":9,"executable":"/usr/bin/python3.9","platform":"linux","machine":"x86_64","caps":{"venv":"","ensurepip":"","ssl":""}}"#;
    let info = parse_base_output(old, "").unwrap();
    let why = validate_base(&info, &cmd).unwrap_err();
    assert!(why.contains("older than 3.10"), "{why}");

    // validate_base checks the platform against the host first, so the probe uses the host's own platform and
    // only ensurepip is missing; a fixed win32 probe failed on Linux CI before it reached the ensurepip check.
    let (platform, executable, machine) = if cfg!(windows) {
        ("win32", r"C:\\tools\\python.exe", "AMD64")
    } else {
        ("linux", "/usr/bin/python3.12", "x86_64")
    };
    let incomplete = format!(
        r#"EW_BASE {{"version":"3.12.8","major":3,"minor":12,"executable":"{executable}","platform":"{platform}","machine":"{machine}","caps":{{"venv":"","ensurepip":"ModuleNotFoundError: No module named 'ensurepip'","ssl":""}}}}"#
    );
    let info = parse_base_output(&incomplete, "").unwrap();
    let why = validate_base(&info, &cmd).unwrap_err();
    assert!(why.contains("ensurepip"), "{why}");

    let good = r#"EW_BASE {"version":"3.12.8","major":3,"minor":12,"executable":"/usr/bin/python3.12","platform":"linux","machine":"x86_64","caps":{"venv":"","ensurepip":"","ssl":""}}"#;
    let info = parse_base_output(good, "").unwrap();
    // Platform validation follows the host running the tests, so only check the parser's fields here.
    assert_eq!(info.version_text, "3.12.8");
    assert!(info.problems.is_empty());

    let err = parse_base_output("hello", "python: command not found").unwrap_err();
    assert!(err.contains("command not found"), "{err}");
}

#[test]
fn env_probe_parser_detects_missing_and_outdated_packages() {
    let python = Path::new("/tmp/env/bin/python");
    let missing = r#"EW_ENV {"version":"3.12.8","executable":"/tmp/env/bin/python","is_venv":true,"missing":["zbic: ModuleNotFoundError: No module named 'zbic'"],"versions":{}}"#;
    let report = parse_env_output(missing, "", DECODE_PACKAGES, python);
    assert_eq!(report.state, EnvState::Incomplete);
    assert!(report.detail.contains("zbic"), "{}", report.detail);
    assert!(report.missing.iter().any(|m| m.contains("zbic")));

    let outdated = r#"EW_ENV {"version":"3.12.8","executable":"/tmp/env/bin/python","is_venv":true,"missing":[],"versions":{"zbic":"1.0.0"}}"#;
    let report = parse_env_output(outdated, "", DECODE_PACKAGES, python);
    assert_eq!(report.state, EnvState::Outdated);
    assert!(
        report.detail.contains("1.0.0") && report.detail.contains("1.0.1.post1"),
        "{}",
        report.detail
    );

    let ready = r#"EW_ENV {"version":"3.12.8","executable":"/tmp/env/bin/python","is_venv":true,"missing":[],"versions":{"zbic":"1.0.1.post1"}}"#;
    let report = parse_env_output(ready, "", DECODE_PACKAGES, python);
    assert_eq!(report.state, EnvState::Ready);
    assert!(report
        .versions
        .get("zbic")
        .is_some_and(|v| v == "1.0.1.post1"));
    assert!(report.is_venv);

    let garbage = parse_env_output("no marker", "Traceback: broken", DECODE_PACKAGES, python);
    assert_eq!(garbage.state, EnvState::Incomplete);
    assert!(garbage.detail.contains("broken"), "{}", garbage.detail);
}

#[test]
fn bundled_wheels_require_a_matching_sha256sums_entry_for_every_wheel() {
    let dir = tempfile::tempdir().unwrap();
    let wheels = dir.path().join("wheels");
    fs::create_dir_all(&wheels).unwrap();
    fs::write(wheels.join("zbic-1.0.0-py3-none-any.whl"), b"first").unwrap();
    fs::write(wheels.join("lz4-4.4.5-py3-none-any.whl"), b"second").unwrap();
    let first = sha256_file(&wheels.join("zbic-1.0.0-py3-none-any.whl")).unwrap();
    let second = sha256_file(&wheels.join("lz4-4.4.5-py3-none-any.whl")).unwrap();
    fs::write(
        wheels.join("SHA256SUMS"),
        format!("{first}  zbic-1.0.0-py3-none-any.whl\n{second} *lz4-4.4.5-py3-none-any.whl\n"),
    )
    .unwrap();
    assert_eq!(verify_wheels_dir(&wheels).unwrap(), 2);

    // A tampered wheel fails.
    fs::write(wheels.join("lz4-4.4.5-py3-none-any.whl"), b"tampered").unwrap();
    let why = verify_wheels_dir(&wheels).unwrap_err();
    assert!(why.contains("lz4-4.4.5"), "{why}");
    assert!(why.contains("SHA-256"), "{why}");

    // An unlisted wheel fails instead of being installed unchecked.
    fs::write(wheels.join("lz4-4.4.5-py3-none-any.whl"), b"second").unwrap();
    fs::write(wheels.join("extra-1.0-py3-none-any.whl"), b"extra").unwrap();
    let why = verify_wheels_dir(&wheels).unwrap_err();
    assert!(why.contains("not listed in SHA256SUMS"), "{why}");
    fs::remove_file(wheels.join("extra-1.0-py3-none-any.whl")).unwrap();

    // A missing SHA256SUMS refuses the whole folder.
    fs::remove_file(wheels.join("SHA256SUMS")).unwrap();
    let why = verify_wheels_dir(&wheels).unwrap_err();
    assert!(why.contains("SHA256SUMS"), "{why}");

    // A path in SHA256SUMS is refused, not treated as a file name.
    fs::write(
        wheels.join("SHA256SUMS"),
        format!("{first}  ../zbic-1.0.0-py3-none-any.whl\n{second}  lz4-4.4.5-py3-none-any.whl\n"),
    )
    .unwrap();
    let why = verify_wheels_dir(&wheels).unwrap_err();
    assert!(why.contains("unsafe"), "{why}");
}

fn test_artifact(dir: &Path, bytes: &[u8]) -> Artifact {
    Artifact {
        file: "sample.bin".into(),
        url: "https://example.invalid/sample.bin".into(),
        sha256: sha256_bytes(bytes),
        bytes: bytes.len() as u64,
        cache_path: dir.join("cache").join("sample.bin"),
    }
}

#[test]
fn download_verified_recovers_from_an_interrupted_download_and_then_uses_the_cache() {
    let dir = tempfile::tempdir().unwrap();
    let payload = b"EmblemWeave verified artifact payload";
    let artifact = test_artifact(dir.path(), payload);
    let calls = std::cell::Cell::new(0usize);
    let mut fetch = |part: &Path,
                     _url: &str,
                     _bytes: u64,
                     on: &mut dyn FnMut(u64, Option<u64>),
                     _cancel: &dyn Fn() -> bool| {
        calls.set(calls.get() + 1);
        if calls.get() == 1 {
            fs::write(part, &payload[..8]).unwrap();
            on(8, Some(payload.len() as u64));
            Err("connection reset by peer".into())
        } else {
            fs::write(part, payload).unwrap();
            on(payload.len() as u64, Some(payload.len() as u64));
            Ok(())
        }
    };
    let mut log = String::new();
    let mut progress = |_: f32, _: String| {};
    let first = download_verified(
        &artifact,
        &mut progress,
        &mut |l| {
            log.push_str(l);
            log.push('\n');
        },
        &|| false,
        &mut fetch,
    );
    assert!(first.is_err());
    assert!(log.contains("connection reset"), "{log}");
    assert!(
        !artifact.cache_path.exists(),
        "an interrupted download must not enter the cache as verified"
    );

    let mut log = String::new();
    let second = download_verified(
        &artifact,
        &mut progress,
        &mut |l| {
            log.push_str(l);
            log.push('\n');
        },
        &|| false,
        &mut fetch,
    )
    .unwrap();
    assert_eq!(second, artifact.cache_path);
    assert_eq!(fs::read(&second).unwrap(), payload);
    assert_eq!(calls.get(), 2);
    assert!(log.contains("SHA-256"), "{log}");

    // The verified cache serves later repairs without a network call.
    let third = download_verified(
        &artifact,
        &mut progress,
        &mut |l| {
            log.push_str(l);
            log.push('\n');
        },
        &|| false,
        &mut fetch,
    )
    .unwrap();
    assert_eq!(third, artifact.cache_path);
    assert_eq!(
        calls.get(),
        2,
        "the verified cache must avoid a third fetch"
    );
    assert!(log.contains("cache hit"), "{log}");
}

#[test]
fn download_verified_rejects_a_checksum_or_size_mismatch_without_caching_it() {
    let dir = tempfile::tempdir().unwrap();
    let payload = b"expected bytes";
    let artifact = test_artifact(dir.path(), payload);

    // Same length, wrong bytes: the SHA-256 check is what catches it.
    let wrong = vec![b'x'; payload.len()];
    let mut fetch = |part: &Path,
                     _url: &str,
                     _bytes: u64,
                     _on: &mut dyn FnMut(u64, Option<u64>),
                     _cancel: &dyn Fn() -> bool| {
        fs::write(part, &wrong).unwrap();
        Ok(())
    };
    let err = download_verified(
        &artifact,
        &mut |_, _| {},
        &mut |_| {},
        &|| false,
        &mut fetch,
    )
    .unwrap_err();
    assert!(err.contains("SHA-256"), "{err}");
    assert!(!artifact.cache_path.exists());
    let part = artifact.cache_path.with_file_name("sample.bin.part");
    assert!(
        !part.exists(),
        "a failed verification must remove the partial file"
    );

    // Truncated download: the size check stops it before pip can see it.
    let mut fetch = |part: &Path,
                     _url: &str,
                     _bytes: u64,
                     _on: &mut dyn FnMut(u64, Option<u64>),
                     _cancel: &dyn Fn() -> bool| {
        fs::write(part, &payload[..4]).unwrap();
        Ok(())
    };
    let err = download_verified(
        &artifact,
        &mut |_, _| {},
        &mut |_| {},
        &|| false,
        &mut fetch,
    )
    .unwrap_err();
    assert!(err.contains("size"), "{err}");
    assert!(!artifact.cache_path.exists());

    // A cached file whose bytes were changed is rejected and removed, then a good fetch replaces it.
    fs::create_dir_all(artifact.cache_path.parent().unwrap()).unwrap();
    fs::write(&artifact.cache_path, b"corrupted in the cache").unwrap();
    let mut fetch = |part: &Path,
                     _url: &str,
                     _bytes: u64,
                     _on: &mut dyn FnMut(u64, Option<u64>),
                     _cancel: &dyn Fn() -> bool| {
        fs::write(part, payload).unwrap();
        Ok(())
    };
    let mut log = String::new();
    let path = download_verified(
        &artifact,
        &mut |_, _| {},
        &mut |l| log.push_str(l),
        &|| false,
        &mut fetch,
    )
    .unwrap();
    assert_eq!(fs::read(path).unwrap(), payload);
    assert!(log.contains("failed verification"), "{log}");
}

fn tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (path, data) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o755);
        header.set_entry_type(tar::EntryType::Regular);
        builder.append_data(&mut header, *path, *data).unwrap();
    }
    let tar_bytes = builder.into_inner().unwrap();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&tar_bytes).unwrap();
    encoder.finish().unwrap()
}

#[test]
fn unpack_standalone_extracts_the_runtime_folder_and_rejects_path_traversal() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("runtime.tar.gz");
    fs::write(
        &archive,
        tar_gz(&[
            ("python/bin/python3", b"#!/bin/sh\necho python\n"),
            ("python/lib/python3.12/os.py", b"# stdlib\n"),
        ]),
    )
    .unwrap();
    let src = unpack_standalone(&archive, &dir.path().join("unpack")).unwrap();
    assert!(src.join("bin/python3").is_file());
    assert!(src.join("lib/python3.12/os.py").is_file());

    // An archive whose runtime folder has no interpreter is refused.
    let no_python = dir.path().join("empty.tar.gz");
    fs::write(&no_python, tar_gz(&[("python/README.txt", b"no runtime")])).unwrap();
    let err = unpack_standalone(&no_python, &dir.path().join("unpack-empty")).unwrap_err();
    assert!(err.contains("python/bin/python3"), "{err}");

    // A traversal entry must not create a file outside the unpack folder. Build the header by hand so the tar
    // crate's writer does not sanitize the path before the reader sees it.
    let mut raw_tar = Vec::new();
    let mut header = tar::Header::new_gnu();
    header.set_size(6);
    header.set_mode(0o644);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_cksum();
    let gnu = header.as_gnu_mut().unwrap();
    let evil = b"../evil.txt";
    gnu.name[..evil.len()].copy_from_slice(evil);
    raw_tar.extend_from_slice(header.as_bytes());
    raw_tar.extend_from_slice(b"escape");
    raw_tar.resize(raw_tar.len().div_ceil(512) * 512, 0);
    raw_tar.extend_from_slice(&[0u8; 1024]);
    let evil_archive = dir.path().join("evil.tar.gz");
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&raw_tar).unwrap();
    fs::write(&evil_archive, encoder.finish().unwrap()).unwrap();
    let unpack = dir.path().join("unpack-evil");
    let result = unpack_standalone(&evil_archive, &unpack);
    assert!(result.is_err(), "a traversal archive must be refused");
    assert!(!dir.path().join("evil.txt").exists());
    assert!(!unpack.parent().unwrap().join("evil.txt").exists());
}

fn staging_leftovers(manager: &Manager) -> Vec<String> {
    fs::read_dir(manager.tools_dir())
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|name| {
                    name.starts_with(".pyenv-staging-") || name.starts_with(".python-staging-")
                })
                .collect()
        })
        .unwrap_or_default()
}

fn pinned_wheel_for(base: &Path) -> bool {
    let Some(platform) = host_wheel_platform() else {
        return false;
    };
    let cmd = PythonCmd {
        program: base.to_path_buf(),
        leading: Vec::new(),
        origin: "test".into(),
    };
    probe_base(&cmd)
        .ok()
        .and_then(|info| wheel_pin(&info.version_text, platform).map(|_| ()))
        .is_some()
}

#[test]
fn missing_python_runtime_reports_an_actionable_error_and_leaves_no_environment() {
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::new(dir.path().join("data"), Some(dir.path().join("engine")))
        .with_forced_base(None)
        .with_runtime_download(false);
    let (result, log) = ensure_logged(&manager, DECODE_PACKAGES);
    let err = result.unwrap_err();
    assert!(err.contains("no usable Python runtime"), "{err}");
    assert!(err.contains("dependencies.log"), "{err}");
    assert!(log.contains("provisioning failed"), "{log}");
    assert!(!manager.env_dir().exists());
    assert!(manager.log_file().is_file());
    assert!(staging_leftovers(&manager).is_empty());
}

#[test]
fn tampered_bundled_wheels_are_refused_instead_of_falling_back_to_the_network() {
    let Some(base) = host_base() else {
        eprintln!("skipping: no capable host Python");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let engine = dir.path().join("engine");
    let wheels = write_bundled_wheels(&engine, false, "1.0.1.post1");
    fs::write(
        wheels.join("zbic-1.0.1.post1-py3-none-any.whl"),
        b"tampered",
    )
    .unwrap();
    let manager = Manager::new(&data, Some(engine))
        .with_forced_base(Some(base))
        .with_runtime_download(false);
    let (result, log) = ensure_logged(&manager, DECODE_PACKAGES);
    let err = result.unwrap_err();
    assert!(
        err.contains("failed integrity verification") && err.contains("SHA-256"),
        "{err}"
    );
    assert!(!log.contains("PyPI over HTTPS"), "{log}");
    assert!(!manager.env_dir().exists());
    assert!(staging_leftovers(&manager).is_empty());
}

#[test]
fn fresh_install_from_verified_bundled_wheels_is_reused_on_repeated_startup() {
    let Some(base) = host_base() else {
        eprintln!("skipping: no capable host Python");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let engine = dir.path().join("engine");
    write_bundled_wheels(&engine, false, "1.0.1.post1");
    let manager = Manager::new(&data, Some(engine.clone())).with_forced_base(Some(base));
    let (result, log) = ensure_logged(&manager, DECODE_PACKAGES);
    let python = result.unwrap_or_else(|e| panic!("fresh install failed: {e}\n{log}"));
    assert_eq!(python, manager.env_python());
    assert!(log.contains("verified against SHA256SUMS"), "{log}");
    let report = manager.managed_report(DECODE_PACKAGES);
    assert_eq!(report.state, EnvState::Ready, "{}", report.detail);
    assert!(report.is_venv);
    assert_eq!(
        report.versions.get("zbic").map(String::as_str),
        Some("1.0.1.post1")
    );
    let record: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(manager.record_path()).unwrap()).unwrap();
    let env_record = record.get("python-env").expect("python-env record");
    assert!(env_record["source"]
        .as_str()
        .unwrap()
        .contains("bundled wheels"));
    assert!(env_record["packages"]["zbic"]
        .as_str()
        .unwrap()
        .contains("1.0.1"));
    assert!(manager.log_file().is_file());
    assert!(
        staging_leftovers(&manager).is_empty(),
        "{:?}",
        staging_leftovers(&manager)
    );

    // Repeated startup: remove the wheels and refuse network access; the verified environment is reused.
    remove_path(&engine.join("wheels"));
    let (again, log2) = ensure_logged(&manager, DECODE_PACKAGES);
    let python2 = again.unwrap_or_else(|e| panic!("reuse failed: {e}\n{log2}"));
    assert_eq!(python2, python);
    assert!(log2.contains("reusing verified environment"), "{log2}");
}

#[test]
fn existing_valid_engine_environment_is_reused_without_creating_a_managed_one() {
    let Some(base) = host_base() else {
        eprintln!("skipping: no capable host Python");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let engine = dir.path().join("engine");
    let wheels = dir.path().join("wheels");
    fs::create_dir_all(&wheels).unwrap();
    make_wheel(
        &wheels,
        "zbic",
        "1.0.1.post1",
        &[("zbic/__init__.py", ZBIC_MODULE)],
    );
    let engine_venv = engine.join(if cfg!(windows) {
        "tools/.venv"
    } else {
        "tools/.venv"
    });
    create_venv(&base, &engine_venv, &wheels, "zbic");
    let manager = Manager::new(dir.path().join("data"), Some(engine)).with_forced_base(Some(base));
    let existing = manager
        .locate(DECODE_PACKAGES)
        .expect("engine venv must be found");
    assert_eq!(existing.0, venv_python(&engine_venv));
    let (result, log) = ensure_logged(&manager, DECODE_PACKAGES);
    assert_eq!(result.unwrap(), venv_python(&engine_venv), "{log}");
    assert!(
        !manager.env_dir().exists(),
        "no managed environment is needed when a valid one exists"
    );
}

#[test]
fn outdated_zbic_environment_is_updated_in_staging_and_verified() {
    let Some(base) = host_base() else {
        eprintln!("skipping: no capable host Python");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let engine = dir.path().join("engine");
    let old_wheels = dir.path().join("old-wheels");
    fs::create_dir_all(&old_wheels).unwrap();
    make_wheel(
        &old_wheels,
        "zbic",
        "1.0.0",
        &[("zbic/__init__.py", ZBIC_MODULE)],
    );
    create_venv(&base, &data.join("tools/pyenv"), &old_wheels, "zbic==1.0.0");
    let manager = Manager::new(&data, Some(engine.clone())).with_forced_base(Some(base));
    let before = manager.managed_report(DECODE_PACKAGES);
    assert_eq!(before.state, EnvState::Outdated, "{}", before.detail);
    write_bundled_wheels(&engine, false, "1.0.1.post1");
    let (result, log) = ensure_logged(&manager, DECODE_PACKAGES);
    let python = result.unwrap_or_else(|e| panic!("update failed: {e}\n{log}"));
    assert!(
        log.contains("updating the launcher-managed environment"),
        "{log}"
    );
    let after = manager.managed_report(DECODE_PACKAGES);
    assert_eq!(after.state, EnvState::Ready, "{}", after.detail);
    assert_eq!(
        after.versions.get("zbic").map(String::as_str),
        Some("1.0.1.post1")
    );
    assert_eq!(python, manager.env_python());
    assert!(staging_leftovers(&manager).is_empty());
}

#[test]
fn corrupt_environment_is_repaired_and_a_failed_repair_keeps_the_previous_copy() {
    let Some(base) = host_base() else {
        eprintln!("skipping: no capable host Python");
        return;
    };
    if !pinned_wheel_for(&base) {
        eprintln!("skipping: host Python has no pinned wheel entry for this offline-repair test");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let engine = dir.path().join("engine");
    write_bundled_wheels(&engine, false, "1.0.1.post1");
    let manager = Manager::new(&data, Some(engine.clone())).with_forced_base(Some(base));
    let (first, log) = ensure_logged(&manager, DECODE_PACKAGES);
    first.unwrap_or_else(|e| panic!("initial install failed: {e}\n{log}"));

    // Remove the installed package so the environment exists but fails the health probe.
    let mut cmd = Command::new(manager.env_python());
    cmd.args(["-I", "-c", "import zbic; print(zbic.__file__)"]);
    prepare_python_env(&mut cmd, false);
    let out = run_cmd(&mut cmd, Duration::from_secs(30), &|| false);
    assert!(out.success, "{}", out.tail(4));
    let zbic_file = PathBuf::from(out.stdout.trim());
    remove_path(zbic_file.parent().unwrap());
    let broken = manager.managed_report(DECODE_PACKAGES);
    assert_eq!(broken.state, EnvState::Incomplete, "{}", broken.detail);
    let marker = manager.env_dir().join("previous-copy-marker.txt");
    fs::write(&marker, "keep me until the replacement verifies").unwrap();

    // Repair with no wheels and no network: it must fail, keep the old copy and leave no staging folder.
    remove_path(&engine.join("wheels"));
    let mut offline =
        |_part: &Path,
         _url: &str,
         _bytes: u64,
         _on: &mut dyn FnMut(u64, Option<u64>),
         _cancel: &dyn Fn() -> bool|
         -> Result<(), String> { Err("offline test: network unavailable".into()) };
    let mut failure_log = String::new();
    let err = manager
        .ensure_impl(
            DECODE_PACKAGES,
            &mut |_, _| {},
            &mut |l| {
                failure_log.push_str(l);
                failure_log.push('\n');
            },
            &|| false,
            &mut offline,
        )
        .unwrap_err();
    assert!(
        err.contains("offline test") || err.contains("network unavailable"),
        "{err}\n{failure_log}"
    );
    assert!(
        marker.is_file(),
        "a failed repair must keep the previous copy"
    );
    assert!(manager.env_python().is_file());
    assert!(
        staging_leftovers(&manager).is_empty(),
        "{:?}",
        staging_leftovers(&manager)
    );

    // Restore the wheels: the next ensure repairs the environment and the old copy is replaced.
    write_bundled_wheels(&engine, false, "1.0.1.post1");
    let (repaired, log) = ensure_logged(&manager, DECODE_PACKAGES);
    let python = repaired.unwrap_or_else(|e| panic!("repair failed: {e}\n{log}"));
    assert!(
        log.contains("repairing the launcher-managed environment"),
        "{log}"
    );
    assert_eq!(
        manager.managed_report(DECODE_PACKAGES).state,
        EnvState::Ready
    );
    assert_eq!(python, manager.env_python());
    assert!(
        !marker.exists(),
        "the verified replacement replaces the old copy"
    );
    assert!(staging_leftovers(&manager).is_empty());
}

#[test]
fn player_packages_install_from_verified_wheels_and_pass_the_health_probe() {
    let Some(base) = host_base() else {
        eprintln!("skipping: no capable host Python");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let engine = dir.path().join("engine");
    write_bundled_wheels(&engine, true, "1.0.1.post1");
    let manager = Manager::new(&data, Some(engine)).with_forced_base(Some(base));
    let (result, log) = ensure_logged(&manager, PLAYER_PACKAGES);
    let python = result.unwrap_or_else(|e| panic!("player install failed: {e}\n{log}"));
    let report = manager.managed_report(PLAYER_PACKAGES);
    assert_eq!(report.state, EnvState::Ready, "{}", report.detail);
    for name in ["capstone", "lz4", "zbic", "zstandard"] {
        assert!(
            report.versions.contains_key(name),
            "missing {name}: {:?}",
            report.versions
        );
    }
    assert_eq!(python, manager.env_python());
    assert!(manager.locate(PLAYER_PACKAGES).is_some());
}

#[cfg(unix)]
#[test]
fn incompatible_python_is_rejected_before_any_environment_is_created() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("python-old");
    let script = r#"#!/bin/sh
printf '%s\n' 'EW_BASE {"version":"3.9.1","major":3,"minor":9,"executable":"/fake/python","platform":"linux","machine":"x86_64","caps":{"venv":"","ensurepip":"","ssl":""}}'
"#;
    fs::write(&fake, script).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let manager = Manager::new(dir.path().join("data"), Some(dir.path().join("engine")))
        .with_forced_base(Some(fake));
    let (result, log) = ensure_logged(&manager, DECODE_PACKAGES);
    let err = result.unwrap_err();
    assert!(err.contains("older than 3.10"), "{err}");
    assert!(log.contains("older than 3.10"), "{log}");
    assert!(!manager.env_dir().exists());
}

#[test]
#[ignore = "requires network access and EW_TEST_LIVE_ZBIC=1"]
fn live_pinned_wheel_install_from_pypi_verifies_and_runs_the_zbic_roundtrip() {
    assert_eq!(
        std::env::var("EW_TEST_LIVE_ZBIC").as_deref(),
        Ok("1"),
        "set EW_TEST_LIVE_ZBIC=1 to run the live download test"
    );
    let Some(base) = host_base() else {
        panic!("EW_TEST_LIVE_ZBIC=1 needs a capable host Python");
    };
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::new(dir.path().join("data"), Some(dir.path().join("engine")))
        .with_forced_base(Some(base));
    let mut last = String::new();
    let mut lines: Vec<String> = Vec::new();
    let result = manager.ensure(
        DECODE_PACKAGES,
        &mut |f, line| last = format!("{:>3.0}% {line}", f * 100.0),
        &mut |line| lines.push(line.to_string()),
    );
    let python = result.unwrap_or_else(|e| {
        panic!(
            "live install failed: {e}\nlast: {last}\nlog:\n{}",
            lines.join("\n")
        )
    });
    let report = manager.managed_report(DECODE_PACKAGES);
    assert_eq!(report.state, EnvState::Ready, "{}", report.detail);
    assert!(
        report
            .versions
            .get("zbic")
            .is_some_and(|v| version_compatible(v, "1.0.1")),
        "{:?}",
        report.versions
    );
    let log_text = lines.join("\n");
    assert!(log_text.contains("SHA-256"), "{log_text}");
    assert!(
        log_text.contains("files.pythonhosted.org") || log_text.contains("verified zbic wheel"),
        "{log_text}"
    );
    let cached = fs::read_dir(manager.cache_dir().join("wheels"))
        .unwrap()
        .flatten()
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("zbic-1.0.1.post1-")
        });
    assert!(
        cached,
        "the verified wheel must stay cached for offline repair"
    );
    eprintln!("live zbic provisioned at {}", python.display());
}

#[test]
fn run_cmd_drains_large_output_and_times_out_cleanly() {
    let Some(base) = host_base() else {
        eprintln!("skipping: no capable host Python");
        return;
    };
    let mut cmd = Command::new(&base);
    cmd.args([
        "-I",
        "-c",
        "import sys; sys.stdout.write('x' * 200000); sys.stderr.write('y' * 100000)",
    ]);
    prepare_python_env(&mut cmd, false);
    let out = run_cmd(&mut cmd, Duration::from_secs(30), &|| false);
    assert!(out.success, "{}", out.tail(4));
    assert_eq!(out.stdout.len(), 200_000);
    assert_eq!(out.stderr.len(), 100_000);

    let mut slow = Command::new(&base);
    slow.args(["-I", "-c", "import time; time.sleep(30)"]);
    prepare_python_env(&mut slow, false);
    let start = Instant::now();
    let out = run_cmd(&mut slow, Duration::from_millis(300), &|| false);
    assert!(out.timed_out, "a child past its deadline must be stopped");
    assert!(!out.success);
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "the timeout must stop the child promptly"
    );
}
