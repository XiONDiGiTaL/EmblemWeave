//! One report a player can attach to an issue: what the launcher sees, the
//! settings that change behavior, and the logs that explain a failure.
//!
//! The archive is written by the launcher itself rather than by `tar.exe`:
//! GNU tar accepts `-a` but still writes a tar archive, and a file named
//! `.zip` that is not a zip cannot be attached to an issue. If the archive
//! cannot be written, the folder is still useful and is returned.

use crate::config::Config;
use crate::widgets::Tone;
use crate::{fmt_count, fmt_size, App};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_COPY: u64 = 8 * 1024 * 1024;

/// A report bundle is a handful of files. The same 400-entry ceiling the mod
/// archive extractor uses keeps a file that is not a report from making the
/// validator walk an unbounded central directory.
const MAX_REPORT_ENTRIES: usize = 400;

/// The expected diagnostic files that should be present in a valid report.
const EXPECTED_REPORT_FILES: &[&str] = &["report.txt", "environment.txt", "config.json"];

/// Validates a generated report archive.
/// Returns (is_valid, validation_message, sha256_checksum).
pub fn validate_report(path: &Path) -> (bool, String, Option<String>) {
    // Check file exists
    if !path.exists() {
        return (false, "Report file does not exist".into(), None);
    }

    // Check file size > 0
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => return (false, format!("Cannot read file metadata: {e}"), None),
    };
    let size = meta.len();
    if size == 0 {
        return (false, "Report file is empty (0 bytes)".into(), None);
    }

    // Calculate SHA-256
    let sha256 = match calculate_sha256(path) {
        Ok(hash) => Some(hash),
        Err(e) => return (false, format!("Cannot calculate SHA-256: {e}"), None),
    };

    // Verify it's a readable ZIP archive with expected contents
    let is_zip = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    if is_zip {
        match validate_zip_contents(path) {
            Ok(files) => {
                let missing: Vec<&str> = EXPECTED_REPORT_FILES
                    .iter()
                    .filter(|expected| !files.iter().any(|f| f.ends_with(*expected)))
                    .copied()
                    .collect();
                if missing.is_empty() {
                    (
                        true,
                        format!("Valid ZIP archive ({})", fmt_size(size)),
                        sha256,
                    )
                } else {
                    (
                        false,
                        format!("ZIP missing expected files: {}", missing.join(", ")),
                        sha256,
                    )
                }
            }
            Err(e) => (false, format!("Invalid ZIP archive: {e}"), sha256),
        }
    } else {
        // It's a folder (fallback when ZIP creation failed)
        let missing: Vec<&str> = EXPECTED_REPORT_FILES
            .iter()
            .filter(|expected| !path.join(expected).exists())
            .copied()
            .collect();
        if missing.is_empty() {
            (
                true,
                format!("Valid report folder ({})", fmt_size(size)),
                sha256,
            )
        } else {
            (
                false,
                format!(
                    "Report folder missing expected files: {}",
                    missing.join(", ")
                ),
                sha256,
            )
        }
    }
}

/// Calculate SHA-256 checksum of a file.
fn calculate_sha256(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::io::{BufReader, Read};
    let file = std::fs::File::open(path).map_err(|e| format!("opening file: {e}"))?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 8192];
    loop {
        let n = reader
            .read(&mut buffer)
            .map_err(|e| format!("reading file: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(ew_format::hex(hasher.finalize()))
}

/// Validate ZIP archive contents and return list of files.
fn validate_zip_contents(path: &Path) -> Result<Vec<String>, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("opening ZIP: {e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("reading ZIP: {e}"))?;
    if archive.len() > MAX_REPORT_ENTRIES {
        return Err(format!(
            "the archive holds {} entries, more than the {MAX_REPORT_ENTRIES} a report bundle may have",
            archive.len()
        ));
    }
    let mut files = Vec::new();
    for i in 0..archive.len() {
        let file = archive
            .by_index(i)
            .map_err(|e| format!("reading ZIP entry {i}: {e}"))?;
        let name = file
            .name()
            .map(|n| n.into_owned())
            .map_err(|e| format!("reading ZIP entry {i} name: {e}"))?;
        files.push(name);
    }
    Ok(files)
}

fn stamp() -> String {
    // Milliseconds, not seconds: two reports made in the same second must not
    // share a folder and mix their files.
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{ms}")
}

fn printable_time() -> String {
    // UTC without a date crate: enough to tell two reports apart and match a
    // log's timestamps.
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let day = secs / 86_400;
    let s = secs % 86_400;
    format!(
        "day {day}, {:02}:{:02}:{:02} UTC",
        s / 3600,
        s % 3600 / 60,
        s % 60
    )
}

/// Add a folder and everything under it to a real zip archive. Names use `/`
/// as the zip format requires, and an empty folder still gets its entry.
fn add_tree(zw: &mut zip::ZipWriter<std::fs::File>, dir: &Path, rel: &Path) -> std::io::Result<()> {
    let file_opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o644);
    let dir_opts = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let child = rel.join(&name);
        let zip_name = child.to_string_lossy().replace('\\', "/");
        if path.is_dir() {
            zw.add_directory(zip_name, dir_opts)?;
            add_tree(zw, &path, &child)?;
        } else if path.is_file() {
            zw.start_file(zip_name, file_opts)?;
            let mut file = std::fs::File::open(&path)?;
            std::io::copy(&mut file, zw)?;
        }
    }
    Ok(())
}

fn write_zip(root: &Path, zip_path: &Path, top: &str) -> Result<(), String> {
    let file = std::fs::File::create(zip_path)
        .map_err(|e| format!("creating {}: {e}", zip_path.display()))?;
    let mut zw = zip::ZipWriter::new(file);
    if let Err(e) = add_tree(&mut zw, root, Path::new(top)) {
        let _ = zw.finish();
        return Err(format!("writing {}: {e}", zip_path.display()));
    }
    zw.finish()
        .map(|_| ())
        .map_err(|e| format!("finishing {}: {e}", zip_path.display()))
}

fn copy_file(src: &Path, dst: &Path) {
    let Ok(meta) = std::fs::metadata(src) else {
        return;
    };
    if !meta.is_file() {
        return;
    }
    let _ = std::fs::create_dir_all(dst.parent().unwrap_or(dst));
    if meta.len() <= MAX_LOG_COPY {
        let _ = std::fs::copy(src, dst);
        return;
    }
    // A huge log is still useful at its end. Take the last 8 MiB so the bundle
    // stays attachable instead of silently leaving the failure out.
    let Ok(mut file) = std::fs::File::open(src) else {
        return;
    };
    use std::io::{Read, Seek, SeekFrom, Write};
    if file.seek(SeekFrom::End(-(MAX_LOG_COPY as i64))).is_err() {
        return;
    }
    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return;
    }
    if let Ok(mut out) = std::fs::File::create(dst) {
        let _ =
            out.write_all(b"[report: this log was longer than 8 MiB; only its end is included]\n");
        let _ = out.write_all(&buf);
    }
}

fn newest_files(dir: &Path, ext: Option<&str>, limit: usize) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if !p.is_file() {
                return None;
            }
            if let Some(ext) = ext {
                if !p
                    .extension()
                    .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case(ext))
                {
                    return None;
                }
            }
            let t = e
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(UNIX_EPOCH);
            Some((t, p))
        })
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files.into_iter().take(limit).map(|(_, p)| p).collect()
}

fn game_summary(app: &App) -> String {
    let mut s = String::new();
    s.push_str(&format!("game data verdict: {:?}\n", app.game.worst()));
    for check in &app.game.checks {
        s.push_str(&format!(
            "  {:?} {}: {}\n",
            check.severity, check.label, check.detail
        ));
    }
    s.push_str(&format!(
        "launcher ready to play: {}\n",
        if crate::engine::ready() { "yes" } else { "no" }
    ));
    if let Some((built, now)) = crate::engine::stale_build() {
        s.push_str(&format!(
            "build folder: made by {}, launcher is {}\n",
            built.unwrap_or_else(|| "an older release".into()),
            now
        ));
    }
    s
}

fn runtime_summary(app: &App) -> String {
    let mut s = String::new();
    if let Some((r, ms)) = &app.last_boot {
        s.push_str(&format!("\n== runtime ({} ms) ==\n{}\n", ms, r.headline()));
        for t in &r.thread_states {
            s.push_str(&format!("{t}\n"));
        }
        for l in &r.host_log {
            s.push_str(&format!("host: {l}\n"));
        }
        for e in &r.recent {
            s.push_str(&format!("event {e}\n"));
        }
    } else {
        s.push_str("\n== runtime ==\nNo boot test this session.\n");
    }
    if let Some(r) = app.last_pipeline.as_ref().and_then(|p| p.report.as_ref()) {
        s.push_str(&format!(
            "\n== recompiler ==\n{} functions ({} complete), {:.2}% decode coverage, {} blocks lifted\n",
            fmt_count(r.lifted_functions as u64),
            fmt_count(r.complete_functions as u64),
            r.decode_coverage * 100.0,
            fmt_count(r.blocks_lifted as u64)
        ));
    }
    s
}

/// The audio configuration and the live or last runtime/audio snapshot. Shared by
/// the clipboard summary and the report bundle's report.txt.
fn audio_performance_summary(app: &App) -> String {
    let a = &app.config.audio;
    let mut s = format!(
        "audio config: master {:.0}% · music {:.0}% · effects {:.0}% · voice {:.0}% · buffer {} ms · device {} · EQ {}\n",
        a.master * 100.0,
        a.music * 100.0,
        a.effects * 100.0,
        a.voice * 100.0,
        a.buffer_ms,
        a.device,
        if a.eq { format!("on ({})", a.eq_preset) } else { "off".to_string() }
    );
    let live = crate::performance::runtime_status();
    let st = live
        .clone()
        .or_else(crate::performance::runtime_status_snapshot);
    if let Some(st) = st {
        let label = if live.is_some() { "live" } else { "last" };
        s.push_str(&format!(
            "{label} runtime: {:.1} fps · 1% low {:.1} · 0.1% low {:.1} · P95 {:.2} ms · P99 {:.2} ms · {} · scene {}\n",
            st.avg_fps, st.low1_fps, st.low01_fps, st.p95_ms, st.p99_ms, st.bottleneck, st.scene
        ));
        s.push_str(&st.audio_report_line(label));
    } else {
        s.push_str("runtime: no perf_status.json in the run folder (game has not run with a current runtime)\n");
    }
    s
}

/// A compact diagnostic summary for the clipboard. It carries the launcher and
/// platform versions, CPU and memory, Vulkan devices and driver, graphics
/// configuration, game build, mods, caches, the last completed game startup
/// stage, the newest crash incident and the ends of the relevant logs. Paths
/// are redacted and nothing is uploaded.
pub fn diagnostic_summary(app: &App, profiles: &[crate::gpu::Profile]) -> String {
    let mut s = String::new();
    s.push_str("EmblemWeave diagnostic summary\n");
    s.push_str("==============================\n\n");
    s.push_str(&format!("generated: {}\n", printable_time()));
    s.push_str(&format!(
        "EmblemWeave: {} ({}) · {} · {} build\n",
        env!("CARGO_PKG_VERSION"),
        env!("EW_GIT_REV"),
        crate::platform::name(),
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    ));
    if let Some(win) = crate::crash_report::windows_version() {
        s.push_str(&format!("Windows: {}\n", win.trim()));
    }
    let f = crate::cpu::probe();
    let cpu = if f.brand.trim().is_empty() {
        "(processor name unavailable)"
    } else {
        f.brand.as_str()
    };
    let build = match crate::cpu::choose(&f) {
        Ok(v) => format!("{} ({})", v.key(), v.label()),
        Err(why) => format!("cannot run the game: {why}"),
    };
    s.push_str(&format!("CPU: {cpu} · {build}\n"));
    let memory = crate::memory::snapshot();
    s.push_str(&format!(
        "RAM: installed {} · available {} · commit free {} of {}\n",
        memory
            .installed_mb
            .or(memory.total_mb)
            .map(crate::memory::gb)
            .unwrap_or_else(|| "unknown".into()),
        memory
            .available_mb
            .map(crate::memory::gb)
            .unwrap_or_else(|| "unknown".into()),
        memory
            .commit_free_mb
            .map(crate::memory::gb)
            .unwrap_or_else(|| "unknown".into()),
        memory
            .commit_limit_mb
            .map(crate::memory::gb)
            .unwrap_or_else(|| "unknown".into())
    ));

    s.push_str("\n== game and build ==\n");
    if let Some((name, version)) = &app.game.title {
        s.push_str(&format!("Game: {name} ({version})\n"));
    }
    if let Some(id) = app.game.title_id {
        s.push_str(&format!("Title ID: {id:016X}\n"));
    }
    if let Some(root) = crate::engine::root() {
        if let Some(id) = crate::sites::main_build_id(&root) {
            s.push_str(&format!("Game build ID (main): {id}\n"));
        }
    }
    s.push_str(&game_summary(app));

    s.push_str("\n== mods ==\n");
    s.push_str(&format!(
        "{}\n",
        crate::mods::mod_safe_mode_label(app.config.mod_safe_mode)
    ));
    let runtime = crate::runtime_report::latest();
    if let Some(mods_dir) = crate::mods::dir() {
        let list = crate::mods::list(&mods_dir);
        let active = list.iter().filter(|m| m.enabled).count();
        let skipped = crate::mods::safe_mode_skips(&list);
        s.push_str(&format!("installed {} · enabled {active}\n", list.len()));
        if app.config.mod_safe_mode {
            s.push_str(&format!(
                "safe mode skips {} enabled code mod(s): {}\n",
                skipped.len(),
                if skipped.is_empty() {
                    "none".to_string()
                } else {
                    skipped
                        .iter()
                        .map(|m| m.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            ));
        }
        for m in &list {
            let last = runtime
                .as_ref()
                .and_then(|(_, r)| r.row(&m.name))
                .map(|row| format!(" · last run: {}", row.state().phrase()))
                .unwrap_or_default();
            s.push_str(&format!(
                "  {}: {}{}{}{}\n",
                m.name,
                if m.enabled { "enabled" } else { "disabled" },
                if m.has_code { ", code" } else { "" },
                if m.has_patches { ", patches" } else { "" },
                last
            ));
        }
    } else {
        s.push_str("no run folder yet\n");
    }
    if let Some((_, report)) = &runtime {
        s.push_str(&format!(
            "latest engine mods report: code mods {} · {} code mod(s) reported · discovered {} ({} enabled, {} disabled)\n",
            if report.dll_mods { "on" } else { "off" },
            report.mods.len(),
            report.discovered.len(),
            report.discovered_enabled(),
            report.discovered_disabled()
        ));
    }

    s.push_str("\n");
    s.push_str(&crate::crash_report::graphics_diagnostics(
        &app.config,
        profiles,
    ));

    s.push_str("\n== audio and live performance ==\n");
    s.push_str(&audio_performance_summary(app));

    s.push_str("\n== last game launch ==\n");
    if let Some(dir) = crate::engine::run_dir() {
        let log = dir.join("fefw.log");
        match std::fs::read_to_string(&log) {
            Ok(text) => {
                s.push_str(&format!("game log: {}\n", log.display()));
                s.push_str(&format!(
                    "last completed startup stage: {}\n",
                    crate::crash_report::last_completed_stage(&text)
                        .unwrap_or("none of the logged startup stages completed")
                ));
                let lines: Vec<&str> = text.lines().collect();
                let from = lines.len().saturating_sub(30);
                s.push_str("last 30 lines of fefw.log:\n");
                s.push_str(&lines[from..].join("\n"));
                s.push('\n');
            }
            Err(_) => s.push_str("game log: no fefw.log in the run folder yet\n"),
        }
    } else {
        s.push_str("game log: no run folder yet\n");
    }
    match crate::jobs::newest_log() {
        Some(path) => s.push_str(&format!("newest launcher log: {}\n", path.display())),
        None => s.push_str("newest launcher log: none\n"),
    }
    if let Some(dir) = crate::crash_report::reports_dir() {
        if let Some(path) = crate::crash_report::reports_in(&dir).into_iter().next() {
            s.push_str(&format!("newest crash report: {}\n", path.display()));
            if let Ok(text) = std::fs::read_to_string(&path) {
                if let Some(incident) = crate::crash_report::incident_excerpt(&text) {
                    s.push_str(&incident);
                    s.push('\n');
                }
            }
        }
    }
    s.push_str("\nGenerated locally; paths are redacted and nothing was uploaded.\n");
    crate::crash_report::redact(&s)
}

/// Build the report bundle. Returns the `.zip` when the archive was written,
/// otherwise the folder beside it.
pub fn bundle(app: &App, note: &str) -> Result<PathBuf, String> {
    let root = Config::dir()
        .ok_or(crate::platform::NO_DATA_DIR)?
        .join("reports");
    std::fs::create_dir_all(&root).map_err(|e| format!("creating {}: {e}", root.display()))?;
    let stamp = stamp();
    let name = format!("emblemweave-report-{stamp}");
    let work = root.join(&name);
    std::fs::create_dir_all(&work).map_err(|e| format!("creating {}: {e}", work.display()))?;

    let mut text = String::new();
    text.push_str("EmblemWeave diagnostic report\n");
    text.push_str("============================\n\n");
    text.push_str(&format!("generated: {}\n", printable_time()));
    text.push_str(&format!(
        "version: {} ({})\n",
        env!("CARGO_PKG_VERSION"),
        env!("EW_GIT_REV")
    ));
    text.push_str(&format!(
        "platform: {} {}\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    text.push_str(&format!(
        "data folder: {}\n",
        Config::dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "(not set)".into())
    ));
    let storage = crate::platform::storage_mode();
    text.push_str(&format!(
        "storage: {}\n",
        match &storage {
            crate::platform::StorageMode::Launcher(_) => "RecompLauncher-managed".to_string(),
            crate::platform::StorageMode::Portable(_) => "portable".to_string(),
            crate::platform::StorageMode::Profile(_) => "profile".to_string(),
        }
    ));
    text.push_str(&format!(
        "portable: {}\n",
        match &storage {
            crate::platform::StorageMode::Portable(dir) => dir.display().to_string(),
            _ => "no".into(),
        }
    ));
    text.push_str(&format!(
        "logs: {}\n",
        crate::jobs::log_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "(not set)".into())
    ));
    if let Some(dir) = crate::engine::run_dir() {
        text.push_str(&format!("run folder: {}\n", dir.display()));
    }
    text.push_str("\n== what the player wrote ==\n");
    text.push_str(if note.trim().is_empty() {
        "(no note)\n"
    } else {
        note.trim()
    });
    text.push_str("\n\n== game ==\n");
    text.push_str(&game_summary(app));
    text.push_str(&runtime_summary(app));
    text.push_str("\n== audio and live performance ==\n");
    text.push_str(&audio_performance_summary(app));

    text.push_str("\n== launcher activity ==\n");
    for a in &app.activity {
        text.push_str(&format!("{} {}\n", a.at, a.text));
    }
    // Where every save on this PC is, whether the game can read it, and which one is unread. This answers the first
    // question of a save report even when the reporter never attaches the ZIP (issue #79).
    text.push_str("\n== saves (issue #79) ==\n");
    let title = app.game.title_id.unwrap_or(crate::saves::FALLBACK_TITLE_ID);
    text.push_str(&crate::saves::describe_save_state(title));
    // One verdict per slot, both from the last pre-Play guard and from the files
    // as they are at report time (issue #77). The pre-Play snapshot still names
    // an autosave the guard moved aside; the current scan covers a bundle made
    // without pressing Play in this session.
    text.push_str("\n== save check (issue #77) ==\n");
    match crate::saves::last_save_check() {
        Some(check) => {
            text.push_str("last pre-Play check this session:\n");
            text.push_str(&crate::saves::save_check_text(&check));
        }
        None => text.push_str("last pre-Play check this session: not run (Play was not pressed)\n"),
    }
    if let Some(save_dir) = Config::save_dir() {
        text.push_str("\ncurrent files (at report time):\n");
        text.push_str(&crate::saves::save_check_text(
            &crate::saves::current_save_check(&save_dir),
        ));
    } else {
        text.push_str("current files: no save folder is configured\n");
    }
    if let Some(save_dir) = Config::save_dir() {
        text.push_str("\n== save inventory (metadata only) ==\n");
        text.push_str(&crate::saves::save_inventory(&save_dir, title));
    }
    text.push_str("\n== recent settings ==\n");
    text.push_str(&format!("{:#?}\n", app.config));

    std::fs::write(work.join("report.txt"), &text).map_err(|e| format!("writing report: {e}"))?;

    // The manifest is the part that survives a report where the save tree was
    // not attached: every slot file, its size and hash, the profile/backup
    // inventory and the runtime's own mount/commit lines (issue #79).
    if let Some(save_dir) = Config::save_dir() {
        let saves = crate::saves::save_manifest(&save_dir, title);
        std::fs::write(work.join("saves.txt"), saves)
            .map_err(|e| format!("writing save manifest: {e}"))?;
    }

    if let Some(dir) = Config::dir() {
        copy_file(&dir.join("config.json"), &work.join("config.json"));
    }
    if let Some(dir) = crate::jobs::log_dir() {
        let dst = work.join("logs");
        for file in newest_files(&dir, None, 12) {
            if let Some(name) = file.file_name() {
                copy_file(&file, &dst.join(name));
            }
        }
    }
    if let Some(dir) = crate::engine::run_dir() {
        let dst = work.join("game");
        for name in [
            "fefw.log",
            "fefw.ini",
            "perf_status.json",
            "controls.ini",
            "fefw_freeze.txt",
            "fefw_fatal.txt",
            "fefw_crash.txt",
        ] {
            copy_file(&dir.join(name), &dst.join(name));
        }
    }
    // ReShade writes beside fefw.exe, not in the run folder. Its log names a
    // preset that failed to compile, which is invisible to fefw.log: the shader
    // error happens in the layer before the engine gets a frame (#121).
    if let Some(dir) = crate::engine::game_folder() {
        let dst = work.join("game");
        for name in ["ReShade.log", "ReShade.ini"] {
            copy_file(&dir.join(name), &dst.join(name));
        }
    }
    // The automatic reports are the first thing a crash issue needs; include the
    // newest few so the ZIP can be attached instead of hunting for them.
    if let Some(dir) = crate::crash_report::reports_dir() {
        let dst = work.join("crash-reports");
        for report in crate::crash_report::reports_in(&dir).into_iter().take(3) {
            if let Some(name) = report.file_name() {
                copy_file(&report, &dst.join(name));
            }
        }
    }
    if crate::crash::reports_dir().is_some() {
        let dst = work.join("crash");
        for report in crate::crash::reports().into_iter().take(3) {
            let Some(name) = report.file_name() else {
                continue;
            };
            let target = dst.join(name);
            let _ = std::fs::create_dir_all(&target);
            for entry in std::fs::read_dir(&report).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_file() {
                    if let Some(file) = path.file_name() {
                        copy_file(&path, &target.join(file));
                    }
                }
            }
        }
    }
    // `diagnostics_text` carries the environment, the build-tool state and the
    // tail of the newest logs even when the files above could not be copied.
    std::fs::write(
        work.join("environment.txt"),
        crate::crash::diagnostics_text(),
    )
    .map_err(|e| format!("writing environment: {e}"))?;

    let zip = root.join(format!("{name}.zip"));
    match write_zip(&work, &zip, &name) {
        Ok(()) if zip.is_file() => {
            let _ = std::fs::remove_dir_all(&work);
            Ok(zip)
        }
        // A folder is still a usable report, and Explorer can zip it later.
        _ => {
            let _ = std::fs::remove_file(&zip);
            Ok(work)
        }
    }
}

fn encode(input: &str) -> String {
    let mut out = String::new();
    for b in input.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            b' ' => out.push_str("%20"),
            b'\n' => out.push_str("%0A"),
            b'\r' => out.push_str("%0D"),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// A ready-to-open GitHub issue. The body names the bundle but never puts a
/// local path in the URL; the player attaches the file from the page.
pub fn issue_url(app: &App, note: &str, report: Option<&Path>) -> String {
    let first = note
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("EmblemWeave issue");
    let title: String = first.chars().take(90).collect();
    let mut body = String::new();
    body.push_str("### What happened\n\n");
    body.push_str(if note.trim().is_empty() {
        "<!-- describe what you saw, and what you expected -->"
    } else {
        note.trim()
    });
    body.push_str("\n\n### Build\n\n");
    body.push_str(&format!(
        "- EmblemWeave {} ({})\n",
        env!("CARGO_PKG_VERSION"),
        env!("EW_GIT_REV")
    ));
    body.push_str(&format!(
        "- {} {}",
        crate::platform::name(),
        std::env::consts::ARCH
    ));
    body.push_str(&format!(
        "- Game data: {:?}\n- Built game: {}\n",
        app.game.worst(),
        if crate::engine::ready() { "yes" } else { "no" }
    ));
    if let Some(path) = report {
        body.push_str(&format!(
            "- Diagnostic report: `{}` (created by Troubleshooter; attach the file to this issue)\n",
            path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "emblemweave-report".into())
        ));
    }
    body.push_str("\n### What I tried\n\n- [ ] Read Troubleshooting\n- [ ] Rebuilt the game\n- [ ] Checked the toolchain\n");
    format!(
        "https://github.com/XiONDiGiTaL/EmblemWeave/issues/new?title={}&body={}",
        encode(&format!("[Bug] {title}")),
        encode(&body)
    )
}

/// A one-line answer for the page's status area.
pub fn describe(path: &Path) -> String {
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
    {
        format!(
            "{} ({}), attach this file to the issue",
            path.display(),
            fmt_size(size)
        )
    } else {
        format!("{} (folder; zip it before attaching)", path.display())
    }
}

/// The color a report path uses: a zip is ready, a folder needs one more step.
pub fn tone(path: &Path) -> Tone {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
    {
        Tone::Ok
    } else {
        Tone::Warn
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_archive_is_a_real_zip() {
        let root =
            std::env::temp_dir().join(format!("ew-report-{}-{}", std::process::id(), stamp()));
        let work = root.join("emblemweave-report-test");
        std::fs::create_dir_all(work.join("logs")).unwrap();
        std::fs::write(work.join("report.txt"), "report\n").unwrap();
        std::fs::write(work.join("logs").join("job.log"), "log\n").unwrap();
        let zip = root.join("report.zip");
        write_zip(&work, &zip, "emblemweave-report-test").unwrap();

        let mut archive = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
        assert!(archive
            .by_name("emblemweave-report-test/report.txt")
            .is_ok());
        assert!(archive
            .by_name("emblemweave-report-test/logs/job.log")
            .is_ok());
        drop(archive);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A file the player picked is not necessarily a report: listing its names
    /// must stop at the same entry ceiling the extractors apply.
    #[test]
    fn a_zip_with_too_many_entries_is_refused() {
        use std::io::Write;
        let root =
            std::env::temp_dir().join(format!("ew-report-many-{}-{}", std::process::id(), stamp()));
        std::fs::create_dir_all(&root).unwrap();
        let zip = root.join("many.zip");
        {
            let mut zw = zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            for i in 0..=MAX_REPORT_ENTRIES {
                zw.start_file(format!("emblemweave-report-test/f{i}.txt"), opts)
                    .unwrap();
                zw.write_all(b"x").unwrap();
            }
            zw.finish().unwrap();
        }
        let err = validate_zip_contents(&zip).unwrap_err();
        assert!(err.contains("more than"), "{err}");
        assert!(err.contains(&MAX_REPORT_ENTRIES.to_string()), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
