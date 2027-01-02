// SPDX-License-Identifier: GPL-3.0-only
//! Installation migration scenarios: clean installs, historical layouts,
//! user data, partial/interrupted migrations, corruption, failure and repeat.

use std::fs;
use std::path::Path;

use tempfile::TempDir;
use weave_core::{
    apply_migration, MigrationError, MigrationOutcome, MigrationPaths, ENGINE_LAYOUT_MIGRATION_ID,
    ENGINE_LAYOUT_MIGRATION_VERSION, MIGRATION_SUCCESS_MESSAGE,
};

#[test]
fn migration_success_notice_matches_required_text() {
    assert_eq!(
        MIGRATION_SUCCESS_MESSAGE,
        "EmblemWeave now uses its own WeaveCore engine. Your installation has been updated and obsolete engine files have been cleaned up."
    );
}

const MARKERS: [&str; 3] = [
    "game-build/weavecore/CMakeLists.txt",
    "recomp/CMakeLists.txt",
    "runtime/CMakeLists.txt",
];

fn write_engine(root: &Path, version: Option<&str>) {
    for marker in MARKERS {
        let path = root.join(marker);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("marker:{marker}\n")).unwrap();
    }
    if let Some(version) = version {
        fs::write(root.join("engine-version.txt"), format!("{version}\n")).unwrap();
    }
}

fn fixture() -> (TempDir, MigrationPaths) {
    let dir = tempfile::tempdir().unwrap();
    let install = dir.path().join("EmblemWeave");
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    (dir, MigrationPaths::new(data, install))
}

fn both_engines(paths: &MigrationPaths, legacy_version: &str, target_version: &str) {
    write_engine(&paths.legacy_engine, Some(legacy_version));
    write_engine(&paths.target_engine, Some(target_version));
}

fn write_pointer(paths: &MigrationPaths, value: &str) {
    fs::create_dir_all(paths.pointer_file.parent().unwrap()).unwrap();
    fs::write(&paths.pointer_file, value).unwrap();
}

fn pointer_text(paths: &MigrationPaths) -> String {
    fs::read_to_string(&paths.pointer_file).unwrap()
}

fn canonical(path: &Path) -> String {
    fs::canonicalize(path)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn record_count(paths: &MigrationPaths) -> usize {
    let state: serde_json::Value =
        serde_json::from_slice(&fs::read(&paths.state_file).unwrap()).unwrap();
    state["records"].as_array().unwrap().len()
}

fn state_after(paths: &MigrationPaths) -> serde_json::Value {
    serde_json::from_slice(&fs::read(&paths.state_file).unwrap()).unwrap()
}

#[test]
fn legacy_install_with_user_data_migrates_and_preserves_everything() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    let old_pointer = paths.legacy_engine.display().to_string();
    write_pointer(&paths, &old_pointer);

    // Representative player data: settings, saves, mods, game path and custom content.
    let config = paths.data_root.join("config.json");
    let save = paths.data_root.join("save/slot-01.sav");
    let autosave = paths.data_root.join("save/Auto/quarantine.bin");
    let mod_file = paths.data_root.join("mods/my-mod/mod.json");
    let game_paths = paths.data_root.join("game_paths.txt");
    let custom = paths.data_root.join("custom/theme.txt");
    let legacy_user_file = paths.legacy_engine.join("game/dump/custom.bin");
    for (path, contents) in [
        (
            &config,
            b"{\"graphics\":{\"scale\":2},\"game_dir\":\"D:/Games/FE\"}".as_slice(),
        ),
        (&save, b"save-slot-one".as_slice()),
        (&autosave, b"quarantined-autosave".as_slice()),
        (&mod_file, b"{\"enabled\":true}".as_slice()),
        (&game_paths, b"D:/Games/FE".as_slice()),
        (&custom, b"custom-content".as_slice()),
        (&legacy_user_file, b"legacy-build-output".as_slice()),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    let outcome = apply_migration(&paths).unwrap();
    let MigrationOutcome::Migrated(report) = outcome else {
        panic!("expected migrated outcome, got {outcome:?}");
    };
    assert!(report.pointer_updated);
    assert!(report.state_updated);
    assert!(report.legacy_preserved);
    assert_eq!(
        report.backup_file.as_deref(),
        Some(paths.pointer_backup_file.as_path())
    );
    assert_eq!(
        pointer_text(&paths),
        paths.target_engine.display().to_string()
    );
    assert!(!paths.journal_file.exists());

    assert_eq!(
        fs::read(&config).unwrap(),
        b"{\"graphics\":{\"scale\":2},\"game_dir\":\"D:/Games/FE\"}"
    );
    assert_eq!(fs::read(&save).unwrap(), b"save-slot-one");
    assert_eq!(fs::read(&autosave).unwrap(), b"quarantined-autosave");
    assert_eq!(fs::read(&mod_file).unwrap(), b"{\"enabled\":true}");
    assert_eq!(fs::read(&game_paths).unwrap(), b"D:/Games/FE");
    assert_eq!(fs::read(&custom).unwrap(), b"custom-content");
    assert_eq!(fs::read(&legacy_user_file).unwrap(), b"legacy-build-output");
    assert_eq!(
        fs::read(&paths.pointer_backup_file).unwrap(),
        old_pointer.as_bytes()
    );

    let state: serde_json::Value =
        serde_json::from_slice(&fs::read(&paths.state_file).unwrap()).unwrap();
    assert_eq!(state["schema"], 1);
    let records = state["records"].as_array().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["id"], ENGINE_LAYOUT_MIGRATION_ID);
    assert_eq!(records[0]["version"], ENGINE_LAYOUT_MIGRATION_VERSION);
    assert_eq!(records[0]["active_engine"], "weavecore");
    assert_eq!(records[0]["legacy_engine"], "fefw-recomp");
    assert_eq!(records[0]["legacy_preserved"], true);
    assert_eq!(records[0]["install_root"], canonical(&paths.install_root));
    assert_eq!(record_count(&paths), 1);
}

#[test]
fn clean_install_records_state_and_points_at_weavecore() {
    let (_dir, paths) = fixture();
    write_engine(&paths.target_engine, Some("1.0.0"));

    let outcome = apply_migration(&paths).unwrap();
    let MigrationOutcome::Migrated(report) = outcome else {
        panic!("expected migrated outcome, got {outcome:?}");
    };
    assert!(report.pointer_updated);
    assert!(!report.legacy_detected);
    assert!(report.legacy_cleaned);
    assert!(report.cleanup_error.is_none());
    assert!(!report.legacy_preserved);
    assert!(report.backup_file.is_none());
    assert_eq!(
        pointer_text(&paths),
        paths.target_engine.display().to_string()
    );
    assert!(!paths.legacy_engine.exists());
    assert_eq!(record_count(&paths), 1);
    let state: serde_json::Value =
        serde_json::from_slice(&fs::read(&paths.state_file).unwrap()).unwrap();
    assert_eq!(state["notice_pending"], false);
    assert_eq!(state["records"][0]["cleanup_completed"], true);
    assert_eq!(state["records"][0]["legacy_installed"], false);

    assert_eq!(
        apply_migration(&paths).unwrap(),
        MigrationOutcome::AlreadyCurrent
    );
}

#[test]
fn cleanup_removes_only_obsolete_engine_files_and_preserves_everything_else() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    let old_pointer = paths.legacy_engine.display().to_string();
    write_pointer(&paths, &old_pointer);
    let legacy = &paths.legacy_engine;
    let obsolete = [
        "fefw.exe",
        "fefw_rt.dll",
        "nxrt.log",
        "README.md",
        "README-LEGACY.txt",
        "tools.lock",
        "runtime/data.bin",
        "recomp/nxrecomp/__main__.py",
        "game-build/fefw/build/release/fefw.exe",
        "work/shaders/spirv/shader.bin",
        "work/bc7_cache/block.bin",
        "work/build/out.obj",
    ];
    for path in obsolete {
        let file = legacy.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, b"legacy-engine-artifact").unwrap();
    }
    let preserved = [
        "game/dump/custom.bin",
        "LICENSE",
        "LEGAL.md",
        "fefw.ini",
        "controls.ini",
        "work/play/settings.txt",
        "custom-content/notes.txt",
        "unknown-root-file.txt",
    ];
    for path in preserved {
        let file = legacy.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, format!("keep:{path}")).unwrap();
    }

    let outcome = apply_migration(&paths).unwrap();
    let MigrationOutcome::Migrated(report) = outcome else {
        panic!("expected migrated outcome, got {outcome:?}");
    };
    assert!(report.pointer_updated);
    assert!(report.legacy_detected);
    assert!(report.legacy_cleaned);
    assert!(report.cleanup_error.is_none());
    assert!(report.legacy_preserved);
    for path in obsolete {
        assert!(!legacy.join(path).exists(), "obsolete file kept: {path}");
    }
    for path in preserved {
        assert_eq!(
            fs::read_to_string(legacy.join(path)).unwrap(),
            format!("keep:{path}"),
            "preserved file changed: {path}"
        );
    }
    let state: serde_json::Value =
        serde_json::from_slice(&fs::read(&paths.state_file).unwrap()).unwrap();
    assert_eq!(state["notice_pending"], true);
    assert_eq!(state["records"][0]["cleanup_completed"], true);
    assert_eq!(state["records"][0]["legacy_installed"], true);
    assert_eq!(state["records"][0]["legacy_preserved"], true);

    // Re-running does not delete preserved files or clear the pending notice.
    assert_eq!(
        apply_migration(&paths).unwrap(),
        MigrationOutcome::AlreadyCurrent
    );
    assert_eq!(state_after(&paths)["notice_pending"], true);
    for path in preserved {
        assert_eq!(
            fs::read_to_string(legacy.join(path)).unwrap(),
            format!("keep:{path}")
        );
    }
}

#[test]
fn legacy_only_install_is_not_touched_until_weavecore_is_present() {
    let (_dir, paths) = fixture();
    write_engine(&paths.legacy_engine, Some("0.9.0"));
    let old_pointer = paths.legacy_engine.display().to_string();
    write_pointer(&paths, &old_pointer);

    assert_eq!(
        apply_migration(&paths).unwrap(),
        MigrationOutcome::NoWeaveCoreInstalled
    );
    assert_eq!(pointer_text(&paths), old_pointer);
    assert!(paths.legacy_engine.is_dir());
    assert!(!paths.state_file.exists());
    assert!(!paths.journal_file.exists());
}

#[test]
fn missing_new_engine_dependency_stops_before_any_change() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    let old_pointer = paths.legacy_engine.display().to_string();
    write_pointer(&paths, &old_pointer);
    fs::remove_file(paths.target_engine.join("runtime/CMakeLists.txt")).unwrap();

    let error = apply_migration(&paths).unwrap_err();
    assert!(matches!(error, MigrationError::InvalidEngine { .. }));
    assert!(error.to_string().contains("runtime/CMakeLists.txt"));
    assert_eq!(pointer_text(&paths), old_pointer);
    assert!(!paths.state_file.exists());
    assert!(!paths.journal_file.exists());
    assert!(paths.legacy_engine.is_dir());
}

#[test]
fn invalid_new_engine_version_is_rejected() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    fs::write(paths.target_engine.join("engine-version.txt"), "banana").unwrap();
    let old_pointer = paths.legacy_engine.display().to_string();
    write_pointer(&paths, &old_pointer);

    let error = apply_migration(&paths).unwrap_err();
    assert!(matches!(error, MigrationError::InvalidVersion { .. }));
    assert_eq!(pointer_text(&paths), old_pointer);
    assert!(!paths.state_file.exists());
}

#[test]
fn older_weavecore_never_replaces_a_newer_legacy_engine() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "2.0.0", "1.5.0");
    let old_pointer = paths.legacy_engine.display().to_string();
    write_pointer(&paths, &old_pointer);

    let error = apply_migration(&paths).unwrap_err();
    assert!(matches!(error, MigrationError::RefuseDowngrade { .. }));
    assert_eq!(pointer_text(&paths), old_pointer);
    assert!(!paths.state_file.exists());
    assert!(!paths.journal_file.exists());
}

#[test]
fn unstamped_weavecore_does_not_replace_a_versioned_legacy_engine() {
    let (_dir, paths) = fixture();
    write_engine(&paths.legacy_engine, Some("2.0.0"));
    write_engine(&paths.target_engine, None);
    let old_pointer = paths.legacy_engine.display().to_string();
    write_pointer(&paths, &old_pointer);

    let error = apply_migration(&paths).unwrap_err();
    assert!(matches!(error, MigrationError::RefuseDowngrade { .. }));
    assert_eq!(pointer_text(&paths), old_pointer);
    assert!(!paths.state_file.exists());
}

#[test]
fn new_engine_path_that_is_a_file_is_reported() {
    let (_dir, paths) = fixture();
    write_engine(&paths.legacy_engine, Some("0.9.0"));
    fs::create_dir_all(paths.target_engine.parent().unwrap()).unwrap();
    fs::write(&paths.target_engine, b"not a directory").unwrap();
    let old_pointer = paths.legacy_engine.display().to_string();
    write_pointer(&paths, &old_pointer);

    let error = apply_migration(&paths).unwrap_err();
    assert!(matches!(error, MigrationError::InvalidEngine { .. }));
    assert_eq!(pointer_text(&paths), old_pointer);
    assert!(!paths.state_file.exists());
    assert!(!paths.journal_file.exists());
}

#[test]
fn installations_sharing_a_profile_use_distinct_journal_and_backup_paths() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("profile");
    let first = MigrationPaths::new(&data, dir.path().join("first"));
    let second = MigrationPaths::new(&data, dir.path().join("second"));
    assert_ne!(first.journal_file, second.journal_file);
    assert_ne!(first.pointer_backup_file, second.pointer_backup_file);
    assert_eq!(first.state_file, second.state_file);
}

#[test]
fn newer_or_equal_weavecore_version_is_accepted() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "1.2.0", "1.10.0");
    write_pointer(&paths, &paths.legacy_engine.display().to_string());
    assert!(matches!(
        apply_migration(&paths).unwrap(),
        MigrationOutcome::Migrated(_)
    ));

    let (_dir2, paths2) = fixture();
    both_engines(&paths2, "1.2.0", "1.2.0");
    write_pointer(&paths2, &paths2.legacy_engine.display().to_string());
    assert!(matches!(
        apply_migration(&paths2).unwrap(),
        MigrationOutcome::Migrated(_)
    ));
}

#[test]
fn engine_version_stamp_is_optional() {
    let (_dir, paths) = fixture();
    write_engine(&paths.legacy_engine, None);
    write_engine(&paths.target_engine, None);
    write_pointer(&paths, &paths.legacy_engine.display().to_string());

    assert!(matches!(
        apply_migration(&paths).unwrap(),
        MigrationOutcome::Migrated(_)
    ));
    assert_eq!(
        pointer_text(&paths),
        paths.target_engine.display().to_string()
    );
}

#[test]
fn renamed_game_build_directory_is_accepted() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    fs::rename(
        paths.target_engine.join("game-build/weavecore"),
        paths.target_engine.join("game-build/fefw"),
    )
    .unwrap();
    write_pointer(&paths, &paths.legacy_engine.display().to_string());

    assert!(matches!(
        apply_migration(&paths).unwrap(),
        MigrationOutcome::Migrated(_)
    ));
    assert_eq!(
        pointer_text(&paths),
        paths.target_engine.display().to_string()
    );
}

#[test]
fn user_selected_external_engine_pointer_is_preserved() {
    let (dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    let external = dir.path().join("my-engine");
    write_pointer(&paths, &external.display().to_string());

    let outcome = apply_migration(&paths).unwrap();
    assert_eq!(
        outcome,
        MigrationOutcome::ExternalPointerPreserved {
            pointer: Some(external.display().to_string())
        }
    );
    assert_eq!(pointer_text(&paths), external.display().to_string());
    assert!(!paths.state_file.exists());
    assert!(!paths.journal_file.exists());
    assert!(paths.legacy_engine.is_dir());
}

#[test]
fn partial_pointer_switch_without_state_is_completed() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    // A crash after the pointer rename but before the state write leaves this.
    write_pointer(&paths, &paths.target_engine.display().to_string());

    let outcome = apply_migration(&paths).unwrap();
    let MigrationOutcome::Migrated(report) = outcome else {
        panic!("expected migrated outcome, got {outcome:?}");
    };
    assert!(!report.pointer_updated);
    assert!(report.legacy_preserved);
    assert_eq!(
        pointer_text(&paths),
        paths.target_engine.display().to_string()
    );
    assert_eq!(record_count(&paths), 1);
    assert!(paths.legacy_engine.is_dir());
    assert_eq!(
        apply_migration(&paths).unwrap(),
        MigrationOutcome::AlreadyCurrent
    );
}

#[test]
fn missing_legacy_directory_updates_stale_pointer() {
    let (_dir, paths) = fixture();
    write_engine(&paths.target_engine, Some("1.0.0"));
    write_pointer(&paths, &paths.legacy_engine.display().to_string());

    let outcome = apply_migration(&paths).unwrap();
    let MigrationOutcome::Migrated(report) = outcome else {
        panic!("expected migrated outcome, got {outcome:?}");
    };
    assert!(report.pointer_updated);
    assert!(!report.legacy_preserved);
    assert_eq!(
        pointer_text(&paths),
        paths.target_engine.display().to_string()
    );
    assert_eq!(record_count(&paths), 1);
}

#[test]
fn repeated_migration_does_not_duplicate_or_rewrite_anything() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    let legacy_binary = paths.legacy_engine.join("fefw.exe");
    fs::write(&legacy_binary, b"legacy-binary").unwrap();
    write_pointer(&paths, &paths.legacy_engine.display().to_string());
    apply_migration(&paths).unwrap();

    // The first run removes allowlisted engine files; unknown files stay.
    assert!(!legacy_binary.exists());
    assert!(!paths.legacy_engine.join("runtime/CMakeLists.txt").exists());
    let preserved = paths.legacy_engine.join("engine-version.txt");
    assert!(preserved.is_file());

    let pointer_before = fs::read(&paths.pointer_file).unwrap();
    let state_before = fs::read(&paths.state_file).unwrap();
    let backup_before = fs::read(&paths.pointer_backup_file).unwrap();
    let preserved_before = fs::read(&preserved).unwrap();

    for _ in 0..3 {
        assert_eq!(
            apply_migration(&paths).unwrap(),
            MigrationOutcome::AlreadyCurrent
        );
    }
    assert_eq!(fs::read(&paths.pointer_file).unwrap(), pointer_before);
    assert_eq!(fs::read(&paths.state_file).unwrap(), state_before);
    assert_eq!(fs::read(&paths.pointer_backup_file).unwrap(), backup_before);
    assert_eq!(fs::read(&preserved).unwrap(), preserved_before);
    assert!(!legacy_binary.exists());
    assert_eq!(record_count(&paths), 1);
    assert!(!paths.journal_file.exists());
}

#[test]
fn corrupted_legacy_binary_is_removed_and_user_data_preserved() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    let legacy_binary = paths.legacy_engine.join("fefw.exe");
    fs::write(&legacy_binary, [0u8, 1, 2, 3, 0xff, 0xfe, 0x7f]).unwrap();
    let user_file = paths.legacy_engine.join("game/dump/custom.bin");
    fs::create_dir_all(user_file.parent().unwrap()).unwrap();
    fs::write(&user_file, b"custom-user-data").unwrap();
    write_pointer(&paths, &paths.legacy_engine.display().to_string());

    let outcome = apply_migration(&paths).unwrap();
    let MigrationOutcome::Migrated(report) = outcome else {
        panic!("expected migrated outcome, got {outcome:?}");
    };
    assert!(report.legacy_detected);
    assert!(report.legacy_cleaned);
    assert!(report.cleanup_error.is_none());
    assert!(report.legacy_preserved);
    assert!(!legacy_binary.exists());
    assert_eq!(fs::read(&user_file).unwrap(), b"custom-user-data");
    assert_eq!(
        pointer_text(&paths),
        paths.target_engine.display().to_string()
    );
}

#[test]
fn existing_record_with_legacy_pointer_repairs_pointer() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    let old_pointer = paths.legacy_engine.display().to_string();
    write_pointer(&paths, &old_pointer);
    fs::create_dir_all(paths.state_file.parent().unwrap()).unwrap();
    let state = serde_json::json!({
        "schema": 1,
        "records": [{
            "id": ENGINE_LAYOUT_MIGRATION_ID,
            "version": ENGINE_LAYOUT_MIGRATION_VERSION,
            "install_root": canonical(&paths.install_root),
            "active_engine": "weavecore",
            "legacy_engine": "fefw-recomp",
            "legacy_preserved": true,
            "previous_pointer": null,
            "pointer_updated": false
        }]
    });
    fs::write(
        &paths.state_file,
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();

    let outcome = apply_migration(&paths).unwrap();
    let MigrationOutcome::Migrated(report) = outcome else {
        panic!("expected migrated outcome, got {outcome:?}");
    };
    assert!(report.pointer_updated);
    assert_eq!(
        pointer_text(&paths),
        paths.target_engine.display().to_string()
    );
    assert_eq!(record_count(&paths), 1);
    assert_eq!(
        fs::read(&paths.pointer_backup_file).unwrap(),
        old_pointer.as_bytes()
    );
    let state = state_after(&paths);
    assert_eq!(state["records"][0]["cleanup_completed"], true);
    assert_eq!(state["records"][0]["legacy_installed"], true);
    assert_eq!(state["notice_pending"], true);
}

#[test]
fn pointer_path_that_is_a_directory_is_reported_without_changes() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    fs::create_dir_all(&paths.pointer_file).unwrap();

    let error = apply_migration(&paths).unwrap_err();
    assert!(matches!(error, MigrationError::InvalidPointer { .. }));
    assert!(paths.pointer_file.is_dir());
    assert!(!paths.state_file.exists());
    assert!(!paths.journal_file.exists());
    assert!(paths.legacy_engine.is_dir());
}

#[test]
fn corrupt_state_is_reported_and_pointer_is_preserved() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    let old_pointer = paths.legacy_engine.display().to_string();
    write_pointer(&paths, &old_pointer);
    fs::create_dir_all(paths.state_file.parent().unwrap()).unwrap();
    fs::write(&paths.state_file, b"{not json").unwrap();

    let error = apply_migration(&paths).unwrap_err();
    assert!(matches!(error, MigrationError::CorruptState { .. }));
    assert_eq!(fs::read(&paths.state_file).unwrap(), b"{not json");
    assert_eq!(pointer_text(&paths), old_pointer);
    assert!(!paths.journal_file.exists());
}

#[test]
fn unsupported_newer_state_schema_is_not_overwritten() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    let old_pointer = paths.legacy_engine.display().to_string();
    write_pointer(&paths, &old_pointer);
    fs::create_dir_all(paths.state_file.parent().unwrap()).unwrap();
    fs::write(&paths.state_file, b"{\"schema\":99,\"records\":[]}").unwrap();

    let error = apply_migration(&paths).unwrap_err();
    assert!(matches!(
        error,
        MigrationError::UnsupportedStateSchema { .. }
    ));
    assert_eq!(
        fs::read(&paths.state_file).unwrap(),
        b"{\"schema\":99,\"records\":[]}"
    );
    assert_eq!(pointer_text(&paths), old_pointer);
}

#[test]
fn corrupt_journal_is_reported_without_changes() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    let old_pointer = paths.legacy_engine.display().to_string();
    write_pointer(&paths, &old_pointer);
    fs::create_dir_all(paths.journal_file.parent().unwrap()).unwrap();
    fs::write(&paths.journal_file, b"not-a-journal").unwrap();

    let error = apply_migration(&paths).unwrap_err();
    assert!(matches!(error, MigrationError::CorruptJournal { .. }));
    assert_eq!(fs::read(&paths.journal_file).unwrap(), b"not-a-journal");
    assert_eq!(pointer_text(&paths), old_pointer);
    assert!(!paths.state_file.exists());
}

#[test]
fn interrupted_journal_completes_pointer_and_state() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    let old_pointer = paths.legacy_engine.display().to_string();
    write_pointer(&paths, &old_pointer);
    fs::create_dir_all(paths.journal_file.parent().unwrap()).unwrap();
    let journal = serde_json::json!({
        "schema": 1,
        "id": ENGINE_LAYOUT_MIGRATION_ID,
        "version": ENGINE_LAYOUT_MIGRATION_VERSION,
        "install_root": canonical(&paths.install_root),
        "active_engine": paths.target_engine.display().to_string(),
        "legacy_engine": paths.legacy_engine.display().to_string(),
        "pointer_path": paths.pointer_file.display().to_string(),
        "pointer_was_present": true,
        "replaces_pointer": true,
        "previous_pointer": old_pointer.as_bytes()
    });
    fs::write(
        &paths.journal_file,
        serde_json::to_vec_pretty(&journal).unwrap(),
    )
    .unwrap();

    let outcome = apply_migration(&paths).unwrap();
    assert!(matches!(outcome, MigrationOutcome::Recovered(_)));
    assert_eq!(
        pointer_text(&paths),
        paths.target_engine.display().to_string()
    );
    assert!(!paths.journal_file.exists());
    assert_eq!(record_count(&paths), 1);
    assert!(paths.legacy_engine.is_dir());
    assert_eq!(
        fs::read(&paths.pointer_backup_file).unwrap(),
        old_pointer.as_bytes()
    );
}

#[test]
fn interrupted_journal_with_invalid_target_rolls_back_pointer() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    let old_pointer = paths.legacy_engine.display().to_string();
    write_pointer(&paths, &paths.target_engine.display().to_string());
    fs::create_dir_all(paths.journal_file.parent().unwrap()).unwrap();
    let journal = serde_json::json!({
        "schema": 1,
        "id": ENGINE_LAYOUT_MIGRATION_ID,
        "version": ENGINE_LAYOUT_MIGRATION_VERSION,
        "install_root": canonical(&paths.install_root),
        "active_engine": paths.target_engine.display().to_string(),
        "legacy_engine": paths.legacy_engine.display().to_string(),
        "pointer_path": paths.pointer_file.display().to_string(),
        "pointer_was_present": true,
        "replaces_pointer": true,
        "previous_pointer": old_pointer.as_bytes()
    });
    fs::write(
        &paths.journal_file,
        serde_json::to_vec_pretty(&journal).unwrap(),
    )
    .unwrap();
    fs::remove_file(paths.target_engine.join("recomp/CMakeLists.txt")).unwrap();

    let outcome = apply_migration(&paths).unwrap();
    assert!(matches!(outcome, MigrationOutcome::RolledBack { .. }));
    assert_eq!(pointer_text(&paths), old_pointer);
    assert!(!paths.journal_file.exists());
    assert!(!paths.state_file.exists());
    assert!(paths.legacy_engine.is_dir());
}

#[test]
fn interrupted_journal_for_another_install_is_not_touched() {
    let (_dir, paths) = fixture();
    both_engines(&paths, "0.9.0", "1.0.0");
    let old_pointer = paths.legacy_engine.display().to_string();
    write_pointer(&paths, &old_pointer);
    fs::create_dir_all(paths.journal_file.parent().unwrap()).unwrap();
    let journal = serde_json::json!({
        "schema": 1,
        "id": ENGINE_LAYOUT_MIGRATION_ID,
        "version": ENGINE_LAYOUT_MIGRATION_VERSION,
        "install_root": "/some/other/install",
        "active_engine": paths.target_engine.display().to_string(),
        "legacy_engine": paths.legacy_engine.display().to_string(),
        "pointer_path": paths.pointer_file.display().to_string(),
        "pointer_was_present": true,
        "replaces_pointer": true,
        "previous_pointer": old_pointer.as_bytes()
    });
    let journal_bytes = serde_json::to_vec_pretty(&journal).unwrap();
    fs::write(&paths.journal_file, &journal_bytes).unwrap();

    let error = apply_migration(&paths).unwrap_err();
    assert!(matches!(
        error,
        MigrationError::InterruptedMigrationConflict { .. }
    ));
    assert_eq!(fs::read(&paths.journal_file).unwrap(), journal_bytes);
    assert_eq!(pointer_text(&paths), old_pointer);
    assert!(!paths.state_file.exists());
}
