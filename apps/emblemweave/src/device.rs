//! Platform and device detection for Linux desktop, SteamOS, Steam Deck and
//! other Linux handhelds.
//!
//! Detection reads ordinary, unprivileged system files and the process
//! environment. The decision itself is a pure function over collected
//! [`Signals`], so synthetic SteamOS, Gaming Mode, handheld and desktop
//! sessions can be tested without a physical Steam Deck. Missing files simply
//! leave a field unknown; detection never fails the launch.
//!
//! Nothing here writes system files, reads protected locations or requires
//! elevated rights. The launcher stays a user-space application.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long a detected snapshot is reused before system files are read again.
const CACHE_TTL: Duration = Duration::from_millis(3000);

/// The Steam Deck panel generation. Valve identifies the two publicly known
/// revisions in DMI: `Jupiter` is the LCD model (60 Hz panel) and `Galileo` is
/// the OLED model (90 Hz panel).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeckModel {
    Lcd,
    Oled,
    Unknown,
}

impl DeckModel {
    pub fn label(self) -> &'static str {
        match self {
            DeckModel::Lcd => "Steam Deck (LCD)",
            DeckModel::Oled => "Steam Deck (OLED)",
            DeckModel::Unknown => "Steam Deck",
        }
    }

    /// The panel's maximum refresh rate when the model is known. This is a
    /// hardware fact for recommendations; the launcher does not change the
    /// compositor's refresh rate.
    pub fn panel_refresh_hz(self) -> Option<u32> {
        match self {
            DeckModel::Lcd => Some(60),
            DeckModel::Oled => Some(90),
            DeckModel::Unknown => None,
        }
    }
}

/// Whether the current session looks like Steam's controller-first Gaming Mode
/// or an ordinary desktop session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionMode {
    GamingMode,
    DesktopMode,
}

impl SessionMode {
    pub fn label(self) -> &'static str {
        match self {
            SessionMode::GamingMode => "Steam Gaming Mode",
            SessionMode::DesktopMode => "Desktop Mode",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopEnv {
    KdePlasma,
    Gnome,
    Gamescope,
    Other,
    Unknown,
}

impl DesktopEnv {
    pub fn label(self) -> &'static str {
        match self {
            DesktopEnv::KdePlasma => "KDE Plasma",
            DesktopEnv::Gnome => "GNOME",
            DesktopEnv::Gamescope => "Gamescope session",
            DesktopEnv::Other => "Other desktop",
            DesktopEnv::Unknown => "Not reported",
        }
    }
}

/// Parsed `/etc/os-release`. Only the fields used for identification are kept.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OsRelease {
    pub id: String,
    pub name: String,
    pub version_id: String,
    pub pretty_name: String,
    pub id_like: Vec<String>,
}

/// The raw, unprivileged inputs used for one detection pass.
#[derive(Debug, Clone, Default)]
struct Signals {
    os_release: Option<String>,
    dmi_vendor: String,
    dmi_product: String,
    dmi_board: String,
    chassis_type: Option<u32>,
    env: BTreeMap<String, String>,
    steam_root: Option<PathBuf>,
    gamescope_path: Option<PathBuf>,
    controllers: Vec<String>,
    controllers_readable: usize,
    root_read_only: Option<bool>,
    display_resolution: Option<(u32, u32)>,
    data_root: Option<PathBuf>,
    data_writable: Option<bool>,
}

/// A detected view of the machine and session. Every field degrades to a
/// conservative value when its signal is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceProfile {
    pub os_id: String,
    pub os_name: String,
    pub os_version: String,
    pub os_like: Vec<String>,
    pub pretty_os: String,
    pub is_steamos: bool,
    pub dmi_vendor: String,
    pub dmi_product: String,
    pub dmi_board: String,
    pub device_name: String,
    pub is_steam_deck: bool,
    pub deck_model: Option<DeckModel>,
    pub is_handheld: bool,
    pub session: SessionMode,
    pub gaming_mode: bool,
    pub steam_launch: bool,
    pub desktop: DesktopEnv,
    pub session_type: String,
    pub gamescope_session: bool,
    pub gamescope_installed: bool,
    pub gamescope_path: Option<PathBuf>,
    pub steam_installed: bool,
    pub steam_root: Option<PathBuf>,
    pub controllers: Vec<String>,
    pub controllers_readable: usize,
    /// `Some(true)` only when the mount table reports `/` with the `ro` option.
    /// SteamOS uses read-only system images; the launcher never tries to
    /// change them.
    pub root_read_only: Option<bool>,
    pub display_resolution: Option<(u32, u32)>,
    pub data_root: Option<PathBuf>,
    pub data_writable: Option<bool>,
    /// Short human-readable reasons for the classification, shown on the
    /// Handheld page so the user can see which signals were used.
    pub evidence: Vec<String>,
}

impl Default for DeviceProfile {
    fn default() -> Self {
        detect_from(&Signals::default())
    }
}

impl DeviceProfile {
    /// Whether the controller-first handheld layout should be chosen when the
    /// user's saved mode is Auto. Steam Gaming Mode is controller-first even on
    /// desktop hardware, and a detected handheld is the obvious default.
    pub fn handheld_ui_default(&self) -> bool {
        self.is_handheld || self.gaming_mode
    }

    /// Maximum panel refresh for a known handheld, or the refresh target for a
    /// generic handheld. `None` means the launcher has no reliable number and
    /// the caller should not present it as a hardware fact.
    pub fn panel_refresh_hz(&self) -> Option<u32> {
        if let Some(model) = self.deck_model {
            if let Some(hz) = model.panel_refresh_hz() {
                return Some(hz);
            }
        }
        None
    }

    pub fn controller_available(&self) -> bool {
        self.controllers_readable > 0
    }

    pub fn controller_summary(&self) -> String {
        if self.controllers.is_empty() {
            return "No gamepad listed by the kernel".into();
        }
        let names = self.controllers.join(", ");
        if self.controllers_readable == 0 {
            format!("{names} — not readable by this user (check input permissions)")
        } else if self.controllers_readable < self.controllers.len() {
            format!(
                "{names} — {} of {} readable",
                self.controllers_readable,
                self.controllers.len()
            )
        } else {
            names
        }
    }

    pub fn os_label(&self) -> String {
        if !self.pretty_os.is_empty() {
            self.pretty_os.clone()
        } else if self.is_steamos {
            "SteamOS".into()
        } else if !self.os_name.is_empty() {
            self.os_name.clone()
        } else {
            "Linux (not reported)".into()
        }
    }

    pub fn session_type_label(&self) -> &str {
        if self.session_type.is_empty() {
            "unknown"
        } else {
            self.session_type.as_str()
        }
    }

    pub fn display_label(&self) -> String {
        match self.display_resolution {
            Some((w, h)) => format!("{w} × {h}"),
            None => "Not reported".into(),
        }
    }

    /// Whether a named extension capability is present. Unknown requirement
    /// names are rejected when a manifest is loaded, so callers only see these
    /// five stable names.
    pub fn satisfies(&self, requirement: &str) -> bool {
        match requirement {
            "linux" => cfg!(target_os = "linux"),
            "steam" => self.steam_installed,
            "gamescope" => self.gamescope_installed || self.gamescope_session,
            "controller" => self.controller_available(),
            "steam_deck" => self.is_steam_deck,
            _ => false,
        }
    }
}

pub const KNOWN_REQUIREMENTS: [&str; 5] =
    ["linux", "steam", "gamescope", "controller", "steam_deck"];

/// Parse the `KEY=value` format of `/etc/os-release` without running a shell.
pub fn parse_os_release(text: &str) -> OsRelease {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let mut value = value.trim().to_string();
        if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            value = value[1..value.len() - 1].to_string();
        }
        map.insert(key.to_string(), value);
    }
    let get = |k: &str| map.get(k).cloned().unwrap_or_default();
    OsRelease {
        id: get("ID").to_ascii_lowercase(),
        name: get("NAME"),
        version_id: get("VERSION_ID"),
        pretty_name: get("PRETTY_NAME"),
        id_like: get("ID_LIKE")
            .split_whitespace()
            .map(|s| s.to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect(),
    }
}

/// Parse the first mode from a DRM connector's `modes` file (`1280x800`).
pub fn parse_drm_mode(text: &str) -> Option<(u32, u32)> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let (w, h) = line.split_once('x')?;
    let w: u32 = w.parse().ok()?;
    let h: u32 = h.parse().ok()?;
    (w > 0 && h > 0).then_some((w, h))
}

/// Parse `/proc/mounts` for the root filesystem mount options. Returns `None`
/// when there is no root entry, so an unusual mount namespace is not guessed.
pub fn parse_root_read_only(mounts: &str) -> Option<bool> {
    let mut found = None;
    for line in mounts.lines() {
        let mut fields = line.split_whitespace();
        let _device = fields.next()?;
        let mount = fields.next()?;
        let _fstype = fields.next()?;
        let options = fields.next()?;
        if mount == "/" {
            found = Some(options.split(',').any(|o| o == "ro"));
        }
    }
    found
}

fn env_value<'a>(env: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    env.get(key).map(String::as_str)
}

fn is_one(env: &BTreeMap<String, String>, key: &str) -> bool {
    matches!(env_value(env, key), Some("1") | Some("true") | Some("yes"))
}

fn env_has_token(env: &BTreeMap<String, String>, key: &str, tokens: &[&str]) -> bool {
    env_value(env, key).is_some_and(|v| {
        v.split([':', ';', ',', ' '])
            .map(|s| s.trim().to_ascii_lowercase())
            .any(|part| tokens.iter().any(|t| part == *t || part.contains(t)))
    })
}

/// The pure classification step. It never reads the system itself.
fn detect_from(s: &Signals) -> DeviceProfile {
    let os = s
        .os_release
        .as_deref()
        .map(parse_os_release)
        .unwrap_or_default();
    let mut evidence = Vec::new();

    let os_steamos = os.id == "steamos"
        || os.id_like.iter().any(|l| l == "steamos")
        || is_one(&s.env, "SteamOS");
    if os.id == "steamos" || os.id_like.iter().any(|l| l == "steamos") {
        evidence.push(format!(
            "os-release identifies {}",
            if os.id.is_empty() { "SteamOS" } else { &os.id }
        ));
    }
    if is_one(&s.env, "SteamOS") {
        evidence.push("environment: SteamOS=1".into());
    }
    if !os_steamos && os.id.is_empty() && s.os_release.is_none() {
        evidence.push("os-release unavailable; OS not identified".into());
    }

    let vendor = s.dmi_vendor.trim().to_string();
    let product = s.dmi_product.trim().to_string();
    let board = s.dmi_board.trim().to_string();
    let dmi_text = format!("{vendor} {product} {board}").to_ascii_lowercase();
    let env_deck = is_one(&s.env, "SteamDeck");

    let dmi_deck = dmi_text.contains("valve")
        && (product.to_ascii_lowercase().contains("jupiter")
            || product.to_ascii_lowercase().contains("galileo")
            || product.to_ascii_lowercase().contains("steam deck")
            || board.to_ascii_lowercase().contains("jupiter")
            || board.to_ascii_lowercase().contains("galileo"));
    let is_steam_deck = dmi_deck || (env_deck && os_steamos);
    let deck_model = if is_steam_deck {
        if product.to_ascii_lowercase().contains("galileo") {
            Some(DeckModel::Oled)
        } else if product.to_ascii_lowercase().contains("jupiter") {
            Some(DeckModel::Lcd)
        } else {
            Some(DeckModel::Unknown)
        }
    } else {
        None
    };
    if dmi_deck {
        evidence.push(format!(
            "DMI: {} {}",
            if vendor.is_empty() { "Valve" } else { &vendor },
            product
        ));
    } else if env_deck && os_steamos {
        evidence.push("SteamDeck=1 with SteamOS (DMI model not reported)".into());
    } else if env_deck {
        evidence.push("SteamDeck=1 ignored as the only signal (no Valve DMI or SteamOS)".into());
    }

    // A DMI chassis type of 11 is the SMBIOS "Handheld" value. Some handhelds
    // report a generic chassis, so common vendor/product names are checked as
    // a second signal. Neither is required: unknown hardware stays a desktop.
    const HANDHELD_HINTS: &[&str] = &[
        "steam deck",
        "jupiter",
        "galileo",
        "gpd",
        "ayaneo",
        "aya neo",
        "one-netbook",
        "onexplayer",
        "rog ally",
        "rc71",
        "legion go",
        "83e1",
        "msi claw",
        "claw a1m",
        "anbernic",
        "retroid",
        "powkiddy",
        "loki",
        "odin",
        "gcloud",
    ];
    let dmi_handheld = HANDHELD_HINTS.iter().any(|h| dmi_text.contains(h));
    let chassis_handheld = s.chassis_type == Some(11);
    let is_handheld = is_steam_deck || dmi_handheld || chassis_handheld;
    if dmi_handheld && !is_steam_deck {
        evidence.push(format!("DMI matches a handheld device: {vendor} {product}"));
    }
    if chassis_handheld {
        evidence.push("SMBIOS chassis type 11 (handheld)".into());
    }
    let device_name = if is_steam_deck {
        match deck_model {
            Some(DeckModel::Lcd) => DeckModel::Lcd.label().to_string(),
            Some(DeckModel::Oled) => DeckModel::Oled.label().to_string(),
            _ => DeckModel::Unknown.label().to_string(),
        }
    } else if is_handheld {
        if !product.is_empty() && !product.eq_ignore_ascii_case("Default string") {
            if vendor.is_empty()
                || product
                    .to_ascii_lowercase()
                    .contains(&vendor.to_ascii_lowercase())
            {
                product.clone()
            } else {
                format!("{vendor} {product}")
            }
        } else {
            "Linux handheld".into()
        }
    } else {
        "Desktop Linux".into()
    };

    let desktop = if env_has_token(&s.env, "XDG_CURRENT_DESKTOP", &["kde", "plasma"])
        || env_has_token(&s.env, "DESKTOP_SESSION", &["plasma", "kde"])
        || env_has_token(&s.env, "KDE_FULL_SESSION", &["true"])
    {
        DesktopEnv::KdePlasma
    } else if env_has_token(&s.env, "XDG_CURRENT_DESKTOP", &["gnome", "ubuntu"])
        || env_has_token(&s.env, "DESKTOP_SESSION", &["gnome", "ubuntu"])
        || env_value(&s.env, "GNOME_DESKTOP_SESSION_ID").is_some_and(|v| !v.is_empty())
    {
        DesktopEnv::Gnome
    } else if env_has_token(&s.env, "XDG_CURRENT_DESKTOP", &["gamescope", "steam"])
        || env_value(&s.env, "DESKTOP_SESSION")
            .is_some_and(|v| v.to_ascii_lowercase().contains("gamescope"))
    {
        DesktopEnv::Gamescope
    } else if env_value(&s.env, "XDG_CURRENT_DESKTOP").is_some_and(|v| !v.trim().is_empty())
        || env_value(&s.env, "DESKTOP_SESSION").is_some_and(|v| !v.trim().is_empty())
    {
        DesktopEnv::Other
    } else {
        DesktopEnv::Unknown
    };

    let gamescope_session = env_value(&s.env, "GAMESCOPE_WAYLAND_DISPLAY")
        .is_some_and(|v| !v.trim().is_empty())
        || env_value(&s.env, "GAMESCOPE_FOCUSED").is_some_and(|v| !v.trim().is_empty())
        || desktop == DesktopEnv::Gamescope;
    // Steam's Gaming Mode sets SteamGamepadUI=1 (and historically
    // SteamTenfoot=1). A nested Gamescope session in KDE keeps the KDE
    // variables, so a plain Gamescope variable is not enough to call it
    // Gaming Mode.
    let explicit_gaming = is_one(&s.env, "SteamGamepadUI") || is_one(&s.env, "SteamTenfoot");
    let gaming_mode = explicit_gaming
        || (gamescope_session
            && !matches!(
                desktop,
                DesktopEnv::KdePlasma | DesktopEnv::Gnome | DesktopEnv::Other
            )
            && os_steamos);
    if explicit_gaming {
        evidence.push(format!(
            "environment: {}",
            if is_one(&s.env, "SteamGamepadUI") {
                "SteamGamepadUI=1"
            } else {
                "SteamTenfoot=1"
            }
        ));
    } else if gaming_mode {
        evidence.push("SteamOS Gamescope session without a desktop shell".into());
    }
    if gamescope_session {
        evidence.push("Gamescope session environment is present".into());
    }
    if desktop == DesktopEnv::KdePlasma {
        evidence.push("desktop session: KDE Plasma".into());
    }
    let session = if gaming_mode {
        SessionMode::GamingMode
    } else {
        SessionMode::DesktopMode
    };
    let steam_launch = is_one(&s.env, "SteamClientLaunch");
    if steam_launch {
        evidence.push("environment: SteamClientLaunch=1".into());
    }

    let steam_installed = s.steam_root.is_some();
    if let Some(root) = &s.steam_root {
        evidence.push(format!("Steam folder: {}", root.display()));
    }
    let gamescope_installed = s.gamescope_path.is_some();
    if let Some(path) = &s.gamescope_path {
        evidence.push(format!("Gamescope binary: {}", path.display()));
    }
    if s.controllers.is_empty() {
        evidence.push("No controller listed by the kernel input subsystem".into());
    } else {
        evidence.push(format!(
            "Controller(s): {} ({} readable)",
            s.controllers.join(", "),
            s.controllers_readable
        ));
    }
    if let Some(ro) = s.root_read_only {
        evidence.push(if ro {
            "Mount table reports / read-only".into()
        } else {
            "Mount table reports / writable".into()
        });
    }
    if let Some((w, h)) = s.display_resolution {
        evidence.push(format!("DRM connector mode: {w} × {h}"));
    }
    if let Some(dir) = &s.data_root {
        evidence.push(format!("User data folder: {}", dir.display()));
    }

    DeviceProfile {
        pretty_os: os.pretty_name.clone(),
        os_id: os.id,
        os_name: os.name,
        os_version: os.version_id,
        os_like: os.id_like,
        is_steamos: os_steamos,
        dmi_vendor: vendor,
        dmi_product: product,
        dmi_board: board,
        device_name,
        is_steam_deck,
        deck_model,
        is_handheld,
        session,
        gaming_mode,
        steam_launch,
        desktop,
        session_type: env_value(&s.env, "XDG_SESSION_TYPE")
            .unwrap_or("")
            .to_string(),
        gamescope_session,
        gamescope_installed,
        gamescope_path: s.gamescope_path.clone(),
        steam_installed,
        steam_root: s.steam_root.clone(),
        controllers: s.controllers.clone(),
        controllers_readable: s.controllers_readable,
        root_read_only: s.root_read_only,
        display_resolution: s.display_resolution,
        data_root: s.data_root.clone(),
        data_writable: s.data_writable,
        evidence,
    }
}

/// Read the named environment variables without requiring them to be valid
/// UTF-8; non-Unicode values are skipped rather than failing detection.
fn pick_env(keys: &[&str]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for key in keys {
        if let Ok(value) = std::env::var(key) {
            if !value.is_empty() {
                map.insert((*key).to_string(), value);
            }
        }
    }
    map
}

fn read_trim(path: &str) -> String {
    std::fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn find_steam_root(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    let home = env.get("HOME")?;
    let home = PathBuf::from(home);
    for rel in [
        ".local/share/Steam",
        ".steam/steam",
        ".steam/root",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam",
        ".var/app/com.valvesoftware.Steam/data/Steam",
    ] {
        let candidate = home.join(rel);
        if candidate.is_dir() {
            return Some(std::fs::canonicalize(&candidate).unwrap_or(candidate));
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn find_executable(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let executable = |p: &std::path::Path| {
        std::fs::metadata(p)
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(name);
            if executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    for dir in ["/usr/bin", "/usr/local/bin"] {
        let candidate = std::path::PathBuf::from(dir).join(name);
        if executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Pick the display a docked handheld or desktop is most likely presenting on:
/// an active external output wins over an active internal panel, and a
/// connected-but-disabled external output does not override the panel. Ties
/// prefer the larger mode. Each tuple is (is_internal_panel, is_enabled, mode).
#[cfg(target_os = "linux")]
fn pick_display_mode(candidates: &[(bool, bool, (u32, u32))]) -> Option<(u32, u32)> {
    candidates
        .iter()
        .max_by_key(|(panel, active, (w, h))| {
            (
                u8::from(*active) * 2 + u8::from(!*panel),
                w.saturating_mul(*h),
            )
        })
        .map(|(_, _, mode)| *mode)
}

#[cfg(target_os = "linux")]
fn read_display_resolution() -> Option<(u32, u32)> {
    let entries = std::fs::read_dir("/sys/class/drm").ok()?;
    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !name.contains('-') {
            continue; // card0 is the card itself, not a connector
        }
        if read_trim(&path.join("status").to_string_lossy()) != "connected" {
            continue;
        }
        let Ok(modes) = std::fs::read_to_string(path.join("modes")) else {
            continue;
        };
        let Some(mode) = parse_drm_mode(&modes) else {
            continue;
        };
        let is_panel = name.contains("edp") || name.contains("lvds") || name.contains("dsi");
        let enabled = read_trim(&path.join("enabled").to_string_lossy());
        let active = enabled != "disabled";
        candidates.push((is_panel, active, mode));
    }
    pick_display_mode(&candidates)
}

fn directory_writable_hint(path: &std::path::Path) -> Option<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut current = Some(path);
        while let Some(p) = current {
            if let Ok(meta) = std::fs::metadata(p) {
                return Some(meta.is_dir() && meta.permissions().mode() & 0o222 != 0);
            }
            current = p.parent();
        }
        None
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

#[cfg(target_os = "linux")]
fn gather_signals() -> Signals {
    let env = pick_env(&[
        "HOME",
        "PATH",
        "SteamOS",
        "SteamDeck",
        "SteamGamepadUI",
        "SteamTenfoot",
        "SteamClientLaunch",
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_TYPE",
        "DESKTOP_SESSION",
        "KDE_FULL_SESSION",
        "GNOME_DESKTOP_SESSION_ID",
        "GAMESCOPE_WAYLAND_DISPLAY",
        "GAMESCOPE_FOCUSED",
    ]);
    let chassis_type = read_trim("/sys/class/dmi/id/chassis_type")
        .parse::<u32>()
        .ok();
    let devices = crate::pad_linux::devices();
    let controllers_readable = devices.iter().filter(|d| d.readable).count();
    let controllers = devices.into_iter().map(|d| d.name).collect();
    let data_root = crate::platform::data_root();
    let data_writable = data_root.as_deref().and_then(directory_writable_hint);
    Signals {
        os_release: std::fs::read_to_string("/etc/os-release").ok(),
        dmi_vendor: read_trim("/sys/class/dmi/id/sys_vendor"),
        dmi_product: read_trim("/sys/class/dmi/id/product_name"),
        dmi_board: read_trim("/sys/class/dmi/id/board_name"),
        chassis_type,
        steam_root: find_steam_root(&env),
        gamescope_path: find_executable("gamescope"),
        controllers,
        controllers_readable,
        root_read_only: std::fs::read_to_string("/proc/mounts")
            .ok()
            .and_then(|text| parse_root_read_only(&text)),
        display_resolution: read_display_resolution(),
        data_root,
        data_writable,
        env,
    }
}

#[cfg(not(target_os = "linux"))]
fn gather_signals() -> Signals {
    let env = pick_env(&[
        "SteamDeck",
        "SteamOS",
        "SteamGamepadUI",
        "SteamClientLaunch",
    ]);
    Signals {
        env,
        ..Default::default()
    }
}

static CACHE: OnceLock<Mutex<Option<(Instant, DeviceProfile)>>> = OnceLock::new();

/// Detect the current device and session, reusing a three-second cache so a
/// page redraw does not read system files every frame.
pub fn detect() -> DeviceProfile {
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    let now = Instant::now();
    {
        let slot = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, profile)) = slot.as_ref() {
            if now.duration_since(*at) < CACHE_TTL {
                return profile.clone();
            }
        }
    }
    let profile = detect_from(&gather_signals());
    let mut slot = cache.lock().unwrap_or_else(|e| e.into_inner());
    *slot = Some((Instant::now(), profile.clone()));
    profile
}

/// Run a fresh detection without using or replacing the cache.
pub fn detect_fresh() -> DeviceProfile {
    detect_from(&gather_signals())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    fn steam_os() -> Option<String> {
        Some(
            "NAME=\"SteamOS\"\nID=steamos\nID_LIKE=arch\nVERSION_ID=\"3.6\"\nPRETTY_NAME=\"SteamOS 3.6\"\n"
                .into(),
        )
    }

    fn arch_os() -> Option<String> {
        Some("NAME=\"Arch Linux\"\nID=arch\nPRETTY_NAME=\"Arch Linux\"\n".into())
    }

    #[test]
    fn parses_os_release_quotes_and_id_like() {
        let os = parse_os_release(
            "ID=steamos\nID_LIKE=\"arch linux\"\nNAME=\"SteamOS\"\nPRETTY_NAME=\"SteamOS 3.6 (holo)\"\n# comment\n",
        );
        assert_eq!(os.id, "steamos");
        assert_eq!(os.id_like, vec!["arch", "linux"]);
        assert_eq!(os.name, "SteamOS");
        assert_eq!(os.pretty_name, "SteamOS 3.6 (holo)");
    }

    #[test]
    fn detects_steam_deck_lcd_in_gaming_mode_from_dmi_and_steam_env() {
        let s = Signals {
            os_release: steam_os(),
            dmi_vendor: "Valve".into(),
            dmi_product: "Jupiter".into(),
            dmi_board: "Jupiter".into(),
            env: env(&[
                ("SteamOS", "1"),
                ("SteamDeck", "1"),
                ("SteamGamepadUI", "1"),
                ("SteamClientLaunch", "1"),
                ("GAMESCOPE_WAYLAND_DISPLAY", "wayland-1"),
                ("XDG_CURRENT_DESKTOP", "gamescope"),
            ]),
            steam_root: Some(PathBuf::from("/home/deck/.local/share/Steam")),
            gamescope_path: None,
            controllers: vec!["Microsoft X-Box 360 pad".into()],
            controllers_readable: 1,
            root_read_only: Some(true),
            display_resolution: Some((1280, 800)),
            data_root: Some(PathBuf::from("/home/deck/.config/EmblemWeave")),
            data_writable: Some(true),
            ..Default::default()
        };
        let p = detect_from(&s);
        assert!(p.is_steam_deck && p.is_handheld);
        assert_eq!(p.deck_model, Some(DeckModel::Lcd));
        assert_eq!(p.device_name, "Steam Deck (LCD)");
        assert!(p.is_steamos);
        assert_eq!(p.session, SessionMode::GamingMode);
        assert!(p.gaming_mode);
        assert!(p.gamescope_session);
        assert!(p.steam_launch);
        assert!(p.handheld_ui_default());
        assert_eq!(p.panel_refresh_hz(), Some(60));
        assert!(p.controller_available());
        assert!(p.satisfies("steam_deck"));
        assert!(p.satisfies("gamescope"));
        assert!(p.satisfies("controller"));
        assert_eq!(p.display_resolution, Some((1280, 800)));
    }

    #[test]
    fn detects_oled_model_and_its_panel_ceiling() {
        let s = Signals {
            dmi_vendor: "Valve".into(),
            dmi_product: "Galileo".into(),
            os_release: steam_os(),
            ..Default::default()
        };
        let p = detect_from(&s);
        assert_eq!(p.deck_model, Some(DeckModel::Oled));
        assert_eq!(p.device_name, "Steam Deck (OLED)");
        assert_eq!(p.panel_refresh_hz(), Some(90));
    }

    #[test]
    fn steam_os_desktop_mode_is_kde_plasma_not_gaming_mode() {
        let s = Signals {
            os_release: steam_os(),
            dmi_vendor: "Valve".into(),
            dmi_product: "Galileo".into(),
            env: env(&[
                ("SteamOS", "1"),
                ("XDG_CURRENT_DESKTOP", "KDE"),
                ("KDE_FULL_SESSION", "true"),
                ("DESKTOP_SESSION", "plasma"),
                ("XDG_SESSION_TYPE", "wayland"),
            ]),
            ..Default::default()
        };
        let p = detect_from(&s);
        assert!(p.is_steam_deck && p.is_steamos);
        assert_eq!(p.session, SessionMode::DesktopMode);
        assert!(!p.gaming_mode);
        assert_eq!(p.desktop, DesktopEnv::KdePlasma);
        assert_eq!(p.session_type, "wayland");
        // The default layout still follows the detected handheld hardware.
        assert!(p.handheld_ui_default());
    }

    #[test]
    fn arch_desktop_without_handheld_signals_stays_desktop() {
        let s = Signals {
            os_release: arch_os(),
            dmi_vendor: "ASUS".into(),
            dmi_product: "System Product Name".into(),
            env: env(&[
                ("XDG_CURRENT_DESKTOP", "KDE"),
                ("XDG_SESSION_TYPE", "wayland"),
                ("KDE_FULL_SESSION", "true"),
            ]),
            controllers: vec!["Xbox Wireless Controller".into()],
            controllers_readable: 1,
            gamescope_path: None,
            ..Default::default()
        };
        let p = detect_from(&s);
        assert!(!p.is_steam_deck && !p.is_steamos && !p.is_handheld);
        assert!(!p.gaming_mode);
        assert_eq!(p.session, SessionMode::DesktopMode);
        assert_eq!(p.desktop, DesktopEnv::KdePlasma);
        assert!(!p.handheld_ui_default());
        assert_eq!(p.device_name, "Desktop Linux");
        assert_eq!(p.panel_refresh_hz(), None);
        assert!(p.controller_available());
    }

    #[test]
    fn steam_deck_env_alone_is_not_enough_without_dmi_or_steamos() {
        let s = Signals {
            os_release: arch_os(),
            env: env(&[("SteamDeck", "1")]),
            ..Default::default()
        };
        let p = detect_from(&s);
        assert!(!p.is_steam_deck);
        assert!(p.evidence.iter().any(|e| e.contains("ignored")));
    }

    #[test]
    fn steamos_env_and_gamescope_without_model_reports_unknown_deck_model() {
        let s = Signals {
            env: env(&[
                ("SteamOS", "1"),
                ("SteamDeck", "1"),
                ("SteamGamepadUI", "1"),
                ("GAMESCOPE_WAYLAND_DISPLAY", "wayland-0"),
            ]),
            ..Default::default()
        };
        let p = detect_from(&s);
        assert!(p.is_steam_deck && p.is_steamos && p.gaming_mode);
        assert_eq!(p.deck_model, Some(DeckModel::Unknown));
        assert_eq!(p.device_name, "Steam Deck");
        assert_eq!(p.panel_refresh_hz(), None);
    }

    #[test]
    fn other_linux_handheld_is_identified_from_dmi_or_chassis_type() {
        let by_dmi = detect_from(&Signals {
            dmi_vendor: "AYANEO".into(),
            dmi_product: "AYANEO 2S".into(),
            os_release: arch_os(),
            ..Default::default()
        });
        assert!(by_dmi.is_handheld && !by_dmi.is_steam_deck);
        assert_eq!(by_dmi.device_name, "AYANEO 2S");
        assert!(by_dmi.handheld_ui_default());

        let by_chassis = detect_from(&Signals {
            dmi_vendor: "Unknown Vendor".into(),
            dmi_product: "Handheld PC".into(),
            chassis_type: Some(11),
            ..Default::default()
        });
        assert!(by_chassis.is_handheld);
    }

    #[test]
    fn gnome_desktop_and_generic_gamescope_are_classified() {
        let gnome = detect_from(&Signals {
            env: env(&[("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")]),
            ..Default::default()
        });
        assert_eq!(gnome.desktop, DesktopEnv::Gnome);
        assert!(!gnome.gaming_mode);

        // Nested Gamescope inside KDE is still a desktop session, and must not
        // be mistaken for Gaming Mode or get a nested Gamescope suggestion.
        let nested = detect_from(&Signals {
            env: env(&[
                ("XDG_CURRENT_DESKTOP", "KDE"),
                ("KDE_FULL_SESSION", "true"),
                ("GAMESCOPE_WAYLAND_DISPLAY", "wayland-2"),
                ("GAMESCOPE_FOCUSED", "1"),
            ]),
            ..Default::default()
        });
        assert_eq!(nested.desktop, DesktopEnv::KdePlasma);
        assert!(nested.gamescope_session);
        assert!(!nested.gaming_mode);
        assert_eq!(nested.session, SessionMode::DesktopMode);
    }

    #[test]
    fn steam_client_launch_is_detected_in_desktop_mode() {
        let p = detect_from(&Signals {
            env: env(&[("SteamClientLaunch", "1"), ("XDG_CURRENT_DESKTOP", "KDE")]),
            ..Default::default()
        });
        assert!(p.steam_launch);
        assert!(!p.gaming_mode);
    }

    #[test]
    fn missing_os_release_and_dmi_degrades_to_unknown_desktop() {
        let p = detect_from(&Signals::default());
        assert!(!p.is_steam_deck && !p.is_steamos && !p.is_handheld);
        assert_eq!(p.session, SessionMode::DesktopMode);
        assert_eq!(p.desktop, DesktopEnv::Unknown);
        assert!(!p.steam_installed);
        assert!(!p.gamescope_installed);
        assert_eq!(p.os_label(), "Linux (not reported)");
        assert_eq!(p.display_label(), "Not reported");
        assert!(!p.controller_available());
    }

    #[test]
    fn root_mount_and_drm_mode_parsers_handle_edge_cases() {
        assert_eq!(
            parse_root_read_only(
                "/dev/root / btrfs ro,relatime 0 0\n/dev/sda1 /home ext4 rw 0 0\n"
            ),
            Some(true)
        );
        assert_eq!(
            parse_root_read_only("/dev/sda2 / ext4 rw,noatime 0 0\n"),
            Some(false)
        );
        assert_eq!(parse_root_read_only("/dev/sda1 /home ext4 rw 0 0\n"), None);
        assert_eq!(parse_drm_mode("1280x800\n1024x768\n"), Some((1280, 800)));
        assert_eq!(parse_drm_mode("\n"), None);
        assert_eq!(parse_drm_mode("bad"), None);
    }

    #[test]
    fn gamepad_list_without_read_permission_is_reported_without_claiming_ready() {
        let p = detect_from(&Signals {
            controllers: vec!["Steam Deck Controller".into()],
            controllers_readable: 0,
            ..Default::default()
        });
        assert!(!p.controller_available());
        assert!(p.controller_summary().contains("not readable"));
        assert!(!p.satisfies("controller"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn display_choice_prefers_an_active_external_output_when_docked() {
        let internal = (true, true, (1280, 800));
        let external_off = (false, false, (1920, 1080));
        let external_on = (false, true, (1920, 1080));
        // Docked Deck: the internal panel may stay connected while disabled.
        assert_eq!(
            pick_display_mode(&[internal, external_on]),
            Some((1920, 1080))
        );
        // External connector present but not driving a mode yet.
        assert_eq!(
            pick_display_mode(&[internal, external_off]),
            Some((1280, 800))
        );
        // Only a connected external display.
        assert_eq!(pick_display_mode(&[external_off]), Some((1920, 1080)));
        assert_eq!(pick_display_mode(&[]), None);
    }
}
