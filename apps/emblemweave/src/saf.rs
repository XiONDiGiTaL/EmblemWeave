//! Platform-neutral rules for Android Storage Access Framework import.
//!
//! The Android-only JNI bridge lives in `android_saf.rs` and the Java side in
//! `android/app/src/main/java/com/emblemweave/android/SafBridge.java`. This
//! module holds the decisions that need no Activity: source kinds, storage
//! preflight arithmetic and safe file names. The desktop test build covers
//! them too.

/// Free space kept beyond the bytes a folder staging needs. Validation and
/// the first working files also write beside the staged copy.
pub const PREFLIGHT_MARGIN: u64 = 512 * 1024 * 1024;

/// The two game-data sources the Android import accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Nup,
    Folder,
}

impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SourceKind::Nup => "nup",
            SourceKind::Folder => "folder",
        }
    }

    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "nup" => Some(SourceKind::Nup),
            "folder" => Some(SourceKind::Folder),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SourceKind::Nup => "Package (.nup)",
            SourceKind::Folder => "Extracted folder",
        }
    }

    /// Argument for `MainActivity.embSafPick(int)`.
    pub fn pick_code(self) -> i32 {
        match self {
            SourceKind::Nup => 0,
            SourceKind::Folder => 1,
        }
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let value = bytes as f64;
    if value >= GIB {
        format!("{:.2} GiB", value / GIB)
    } else if value >= MIB {
        format!("{:.1} MiB", value / MIB)
    } else if value >= KIB {
        format!("{:.1} KiB", value / KIB)
    } else {
        format!("{bytes} B")
    }
}

/// Result of a storage preflight check. `ok` is true only when the check can
/// confirm enough free space for the operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preflight {
    pub ok: bool,
    /// Free space the operation requires, including the safety margin.
    pub needed_bytes: u64,
    pub margin_bytes: u64,
    pub free_bytes: Option<u64>,
    /// Bytes the provider reported (staging only; zero for in-place reads).
    pub known_total_bytes: u64,
    /// Files the provider did not give a size for (staging only).
    pub unknown_files: u64,
    pub headline: String,
    pub detail: String,
}

/// Preflight for copying an extracted folder into app-private storage.
///
/// `known_total_bytes` is the sum of the sizes the document provider reported.
/// Files without a reported size count in `unknown_files`; staging still runs
/// when the known bytes fit, because the copy checks disk space as it writes,
/// and the detail text says the real size may be larger.
pub fn preflight_staging(
    free_bytes: Option<u64>,
    known_total_bytes: u64,
    unknown_files: u64,
) -> Preflight {
    let needed = known_total_bytes.saturating_add(PREFLIGHT_MARGIN);
    let base = Preflight {
        ok: false,
        needed_bytes: needed,
        margin_bytes: PREFLIGHT_MARGIN,
        free_bytes,
        known_total_bytes,
        unknown_files,
        headline: String::new(),
        detail: String::new(),
    };
    let Some(free) = free_bytes else {
        return Preflight {
            headline: "Free space is unknown".into(),
            detail: "The app could not read the free space of its private storage, so it did not start a copy.".into(),
            ..base
        };
    };
    let unknown_note = if unknown_files > 0 {
        format!(
            " {unknown_files} file(s) do not report a size, so the copy may be larger; staging stops with an error if storage runs out."
        )
    } else {
        String::new()
    };
    let Some(needed) = known_total_bytes.checked_add(PREFLIGHT_MARGIN) else {
        return Preflight {
            headline: "Folder size is too large to stage".into(),
            detail: format!(
                "The provider reports {}, which overflows the space check. This folder cannot be staged.{unknown_note}",
                format_bytes(known_total_bytes),
            ),
            ..base
        };
    };
    let base = Preflight {
        needed_bytes: needed,
        ..base
    };
    if free < needed {
        return Preflight {
            headline: "Not enough free space to stage this folder".into(),
            detail: format!(
                "The folder reports {}, and staging keeps {} free as working margin. App storage has {} free. Free space, or choose a .nup package to read in place.{unknown_note}",
                format_bytes(known_total_bytes),
                format_bytes(PREFLIGHT_MARGIN),
                format_bytes(free),
            ),
            ..base
        };
    }
    Preflight {
        ok: true,
        headline: "This folder fits in app storage".into(),
        detail: format!(
            "Staging copies {} into app storage and keeps {} free as working margin. App storage has {} free.{unknown_note}",
            format_bytes(known_total_bytes),
            format_bytes(PREFLIGHT_MARGIN),
            format_bytes(free),
        ),
        ..base
    }
}

/// Preflight for validating a `.nup` package. The package is read in place
/// through a seekable file descriptor; validation writes the program ExeFS and
/// any add-on packs for this title into the app work folder (`working_bytes`),
/// and the working margin must stay free beside them.
pub fn preflight_validation(free_bytes: Option<u64>, working_bytes: u64) -> Preflight {
    let base = Preflight {
        ok: false,
        needed_bytes: working_bytes.saturating_add(PREFLIGHT_MARGIN),
        margin_bytes: PREFLIGHT_MARGIN,
        free_bytes,
        known_total_bytes: working_bytes,
        unknown_files: 0,
        headline: String::new(),
        detail: String::new(),
    };
    let Some(free) = free_bytes else {
        return Preflight {
            headline: "Free space is unknown".into(),
            detail: "The app could not read the free space of its private storage, so validation cannot check room for its working files.".into(),
            ..base
        };
    };
    let Some(needed) = working_bytes.checked_add(PREFLIGHT_MARGIN) else {
        return Preflight {
            headline: "Working files are too large to validate".into(),
            detail: format!(
                "The package needs {} of validation working files, which overflows the space check.",
                format_bytes(working_bytes),
            ),
            ..base
        };
    };
    let base = Preflight {
        needed_bytes: needed,
        ..base
    };
    if free < needed {
        return Preflight {
            headline: "Not enough free space to validate this package".into(),
            detail: format!(
                "The .nup package is read in place, but validation copies the ExeFS and unpacks add-on packs into app storage: about {} of working files plus {} kept free as margin. App storage has {} free.",
                format_bytes(working_bytes),
                format_bytes(PREFLIGHT_MARGIN),
                format_bytes(free),
            ),
            ..base
        };
    }
    Preflight {
        ok: true,
        headline: "There is room to validate this package".into(),
        detail: format!(
            "The .nup package is not copied. Validation copies the ExeFS and unpacks add-on packs in app storage: about {} of working files plus {} kept free as margin; app storage has {} free.",
            format_bytes(working_bytes),
            format_bytes(PREFLIGHT_MARGIN),
            format_bytes(free),
        ),
        ..base
    }
}

/// Safe link name for a selected `.nup` document. The launcher opens the
/// document through a file descriptor and gives the existing path-based
/// readers a stable app-private symlink that ends in `.nup`.
pub fn link_name(display_name: &str) -> String {
    let leaf = display_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim();
    let mut cleaned = String::new();
    for ch in leaf.chars() {
        if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '\0') {
            cleaned.push('_');
        } else {
            cleaned.push(ch);
        }
    }
    let mut name = cleaned
        .trim_matches(|c: char| c == '.' || c.is_whitespace())
        .to_string();
    if name.is_empty() {
        name = "selected.nup".into();
    }
    if !name.to_ascii_lowercase().ends_with(".nup") {
        name.push_str(".nup");
    }
    if name.chars().count() > 96 {
        let stem: String = name.chars().take(92).collect();
        let stem = stem.trim_end_matches('.').trim_end();
        name = format!("{stem}.nup");
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_kind_round_trips_through_settings_and_poll_text() {
        for kind in [SourceKind::Nup, SourceKind::Folder] {
            assert_eq!(SourceKind::from_str(kind.as_str()), Some(kind));
        }
        assert_eq!(SourceKind::from_str(""), None);
        assert_eq!(SourceKind::from_str("disc"), None);
        assert_eq!(SourceKind::Nup.pick_code(), 0);
        assert_eq!(SourceKind::Folder.pick_code(), 1);
    }

    #[test]
    fn staging_preflight_accepts_when_free_space_covers_known_bytes_and_margin() {
        let known = 27 * 1024 * 1024 * 1024u64;
        let free = known + PREFLIGHT_MARGIN + 1024;
        let check = preflight_staging(Some(free), known, 0);
        assert!(check.ok);
        assert_eq!(check.needed_bytes, known + PREFLIGHT_MARGIN);
        assert!(check.headline.contains("fits"));
        assert!(check.detail.contains("27.00 GiB"));
        assert!(!check.detail.contains("do not report a size"));
    }

    #[test]
    fn staging_preflight_warns_when_provider_hides_some_file_sizes() {
        let check = preflight_staging(Some(10 * 1024 * 1024 * 1024), 2 * 1024 * 1024 * 1024, 17);
        assert!(check.ok);
        assert_eq!(check.unknown_files, 17);
        assert!(check.detail.contains("17 file(s) do not report a size"));
    }

    #[test]
    fn staging_preflight_refuses_low_space_and_names_both_numbers() {
        let known = 30 * 1024 * 1024 * 1024u64;
        let free = 10 * 1024 * 1024 * 1024u64;
        let check = preflight_staging(Some(free), known, 0);
        assert!(!check.ok);
        assert!(check.headline.contains("Not enough free space"));
        assert!(check.detail.contains("30.00 GiB"));
        assert!(check.detail.contains("10.00 GiB"));
        assert!(check.detail.contains("512.0 MiB"));
    }

    #[test]
    fn staging_preflight_refuses_when_free_space_is_unknown() {
        let check = preflight_staging(None, 1024, 0);
        assert!(!check.ok);
        assert!(check.headline.contains("unknown"));
    }

    #[test]
    fn staging_preflight_refuses_just_under_the_margin() {
        let check = preflight_staging(Some(PREFLIGHT_MARGIN - 1), 0, 0);
        assert!(!check.ok);
        let exact = preflight_staging(Some(PREFLIGHT_MARGIN), 0, 0);
        assert!(exact.ok);
        // A huge reported size must not wrap around into a passing check.
        let huge = preflight_staging(Some(u64::MAX), u64::MAX, 0);
        assert!(!huge.ok);
    }

    #[test]
    fn validation_preflight_adds_the_working_files_to_the_margin() {
        let working = 2 * 1024 * 1024 * 1024u64;
        let exact = preflight_validation(Some(working + PREFLIGHT_MARGIN), working);
        assert!(exact.ok);
        assert_eq!(exact.needed_bytes, working + PREFLIGHT_MARGIN);
        assert!(exact.detail.contains("not copied"));
        assert!(exact.detail.contains("2.00 GiB"));
        let low = preflight_validation(Some(working + PREFLIGHT_MARGIN - 1), working);
        assert!(!low.ok);
        assert!(low.headline.contains("Not enough free space"));
        assert!(low.detail.contains("2.00 GiB"));
        assert!(low.detail.contains("512.0 MiB"));
        let unknown = preflight_validation(None, working);
        assert!(!unknown.ok);
        assert!(unknown.headline.contains("unknown"));
        // A huge add-on tree must not wrap around into a passing check.
        let huge = preflight_validation(Some(u64::MAX), u64::MAX);
        assert!(!huge.ok);
        let zero = preflight_validation(Some(PREFLIGHT_MARGIN), 0);
        assert!(zero.ok);
    }

    #[test]
    fn link_name_strips_paths_controls_and_always_ends_in_nup() {
        assert_eq!(link_name("My Game (v1).nup"), "My Game (v1).nup");
        assert_eq!(link_name("GAME.NUP"), "GAME.NUP");
        assert_eq!(link_name("../../etc/passwd"), "passwd.nup");
        assert_eq!(link_name("folder\\dump.nup"), "dump.nup");
        assert_eq!(link_name(""), "selected.nup");
        assert_eq!(link_name(".."), "selected.nup");
        assert_eq!(link_name("game"), "game.nup");
        assert_eq!(link_name("bad\u{0007}name.nup"), "bad_name.nup");
        assert_eq!(link_name("colon:name"), "colon_name.nup");
        let long = format!("{}.nup", "a".repeat(200));
        let short = link_name(&long);
        assert!(short.chars().count() <= 96);
        assert!(short.ends_with(".nup"));
        assert!(!short.contains('/'));
    }

    #[test]
    fn bytes_are_formatted_in_readable_units() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MiB");
        assert_eq!(format_bytes(27 * 1024 * 1024 * 1024), "27.00 GiB");
    }
}
