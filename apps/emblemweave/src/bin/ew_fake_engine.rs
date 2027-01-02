//! Test-support fake game engine for the RecompLauncher direct-start test.
//!
//! The launcher copies this executable into a fake engine tree under the game
//! executable's name. `recomplaunch::prepare_work` runs it for preparation when
//! `EW_TEST_FAKE_ENGINE` is set, then the real direct-start path launches it.
//! A launch records its arguments and the generated `emblemweave.ini` in the trace
//! file named by `EW_FAKE_ENGINE_TRACE`, writes a boot error to `weavecore.log` in
//! the run folder, and exits with code 1 so the real watcher reports a boot
//! failure and the launcher falls back to Game Setup.
//!
//! Do not include the real engine's file name in this source: `exe_defect`
//! scans a player executable for it and would demand a runtime beside the fake.

use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let prepare = args.iter().any(|arg| arg == "--emblemweave-test-prepare");
    let mode = if prepare { "prepare" } else { "launch" };
    let mut fields = vec![format!("mode={mode}")];
    if let Ok(cwd) = std::env::current_dir() {
        fields.push(format!("cwd={}", cwd.display()));
    }
    let quoted: Vec<String> = args
        .iter()
        .map(|arg| {
            if arg.contains(' ') {
                format!("{arg:?}")
            } else {
                arg.clone()
            }
        })
        .collect();
    fields.push(format!("args={}", quoted.join(" ")));
    if let Some(exefs) = arg_value(&args, "--exefs") {
        fields.push(format!("exefs={exefs}"));
    }
    if let Some(romfs) = arg_value(&args, "--romfs") {
        fields.push(format!("romfs={romfs}"));
    }
    if let Some(ini) = arg_value(&args, "--ini") {
        let path = std::path::Path::new(&ini);
        fields.push(format!("ini={ini}"));
        fields.push(format!("ini_exists={}", path.is_file()));
    }
    if let Ok(trace) = std::env::var("EW_FAKE_ENGINE_TRACE") {
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(trace)
        {
            let _ = writeln!(file, "{}", fields.join("\t"));
        }
    }
    if prepare {
        if arg_value(&args, "--exefs").is_none() || arg_value(&args, "--romfs").is_none() {
            eprintln!("fake engine prepare: missing --exefs or --romfs");
            std::process::exit(2);
        }
        println!("fake engine prepared the game");
        return;
    }
    // A launch exits before its first frame and leaves an error line in the
    // engine log, so the launch watcher records a real boot failure.
    let cwd = std::env::current_dir().unwrap_or_default();
    if let Ok(mut log) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(cwd.join("weavecore.log"))
    {
        let _ = writeln!(log, "error: fake engine could not initialize (test seam)");
    }
    eprintln!("fake engine: simulated boot failure");
    std::process::exit(1);
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == flag)
        .and_then(|at| args.get(at + 1))
        .cloned()
}
