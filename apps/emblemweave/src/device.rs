//! Platform and device detection for Windows, Linux desktop, SteamOS, Steam
//! Deck and other handhelds. Windows reads `RtlGetVersion`, SMBIOS firmware
//! tables, the power status and XInput; Linux reads os-release, DMI, sysfs and
//! the environment.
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
    /// Windows has no XDG desktop variable; a normal windowed session is the
    /// desktop, so the page says so instead of "Not reported".
    Windows,
}

impl DesktopEnv {
    pub fn label(self) -> &'static str {
        match self {
            DesktopEnv::KdePlasma => "KDE Plasma",
            DesktopEnv::Gnome => "GNOME",
            DesktopEnv::Gamescope => "Gamescope session",
            DesktopEnv::Other => "Other desktop",
            DesktopEnv::Unknown => "Not reported",
            DesktopEnv::Windows => "Windows desktop",
        }
    }
}

/// The operating system family the launcher is running on. Device detection
/// started on Linux; on Windows the same profile must say "Windows" and must
/// not report a Linux desktop, a kernel gamepad list or `/proc/mounts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Windows,
    Other,
}

impl Default for Platform {
    fn default() -> Self {
        Platform::Linux
    }
}

impl Platform {
    pub fn label(self) -> &'static str {
        match self {
            Platform::Linux => "Linux",
            Platform::Windows => "Windows",
            Platform::Other => "Unknown system",
        }
    }
}

/// The version `RtlGetVersion` reports. `GetVersionEx` lies without a manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowsVersion {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
}

impl WindowsVersion {
    pub fn name(self) -> &'static str {
        match (self.major, self.minor) {
            (10, _) if self.build >= 22000 => "Windows 11",
            (10, _) => "Windows 10",
            (6, 3) => "Windows 8.1",
            (6, 2) => "Windows 8",
            (6, 1) => "Windows 7",
            _ => "Windows",
        }
    }
}

/// The fields read from the SMBIOS structure table (system, baseboard and
/// enclosure). Windows has no `/sys/class/dmi/id`, so the launcher reads the
/// same table through `GetSystemFirmwareTable('RSMB', 0)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SmbiosInfo {
    pub vendor: String,
    pub product: String,
    pub board: String,
    pub chassis_type: Option<u32>,
}

/// Parse the raw SMBIOS table: an 8-byte header whose last four bytes are the
/// table length, then structures of `[type u8][length u8][handle u16]` with
/// their formatted area and a NUL-terminated string set that ends with an
/// empty string. Type 1 is the system, type 2 the baseboard, type 3 the
/// enclosure whose chassis type is the low 7 bits of byte 5. Bad input stops
/// the walk and returns what was read so far.
pub fn parse_smbios(raw: &[u8]) -> SmbiosInfo {
    let mut out = SmbiosInfo::default();
    if raw.len() < 8 {
        return out;
    }
    let length = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
    let table = &raw[8..raw.len().min(8 + length)];
    let string_at = |strings: &[u8], index: u8| -> String {
        if index == 0 {
            return String::new();
        }
        let mut n = 1u8;
        let mut start = 0usize;
        while start < strings.len() {
            let end = strings[start..]
                .iter()
                .position(|&b| b == 0)
                .map(|p| start + p)
                .unwrap_or(strings.len());
            if n == index {
                return String::from_utf8_lossy(&strings[start..end])
                    .trim()
                    .to_string();
            }
            n += 1;
            start = end + 1;
        }
        String::new()
    };
    let mut at = 0usize;
    while at + 4 <= table.len() {
        let kind = table[at];
        let len = table[at + 1] as usize;
        if len < 4 || at + len > table.len() {
            break;
        }
        let body = &table[at..at + len];
        let mut end = at + len;
        while end + 1 < table.len() && !(table[end] == 0 && table[end + 1] == 0) {
            end += 1;
        }
        let strings = table.get(at + len..end).unwrap_or(&[]);
        match kind {
            1 if len >= 6 => {
                out.vendor = string_at(strings, body[4]);
                out.product = string_at(strings, body[5]);
            }
            2 if len >= 6 => {
                if out.board.is_empty() {
                    out.board = string_at(strings, body[5]);
                }
            }
            3 if len >= 6 => {
                out.chassis_type = Some((body[5] & 0x7F) as u32);
            }
            127 => break,
            _ => {}
        }
        at = (end + 2).min(table.len());
    }
    out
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
    platform: Platform,
    windows: Option<WindowsVersion>,
    battery_percent: Option<u8>,
    /// `true` when the machine runs on external power, `false` on battery.
    battery_external_power: Option<bool>,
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
    /// The OS family the profile was read on.
    pub platform: Platform,
    /// A laptop: a mobile chassis (SMBIOS 8/9/10/14/30/31/32) or a battery.
    /// Handhelds are reported through `is_handheld` instead.
    pub is_laptop: bool,
    /// The SMBIOS enclosure type, when one was reported.
    pub chassis_type: Option<u32>,
    pub battery_percent: Option<u8>,
    /// `true` on external power, `false` on battery, `None` when not reported.
    pub battery_external_power: Option<bool>,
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

    /// A laptop or a handheld: hardware where battery-aware settings apply.
    pub fn is_portable(&self) -> bool {
        self.is_handheld || self.is_laptop
    }

    /// One pill for the Handheld page: what this machine was detected as.
    pub fn mobility_label(&self) -> String {
        if self.is_steam_deck {
            "Steam Deck detected".into()
        } else if self.platform == Platform::Other {
            if self.is_handheld {
                "Handheld detected".into()
            } else if self.is_laptop {
                "Laptop".into()
            } else {
                "Desktop".into()
            }
        } else if self.is_handheld {
            format!("{} handheld detected", self.platform.label())
        } else if self.is_laptop {
            format!("{} laptop", self.platform.label())
        } else {
            format!("{} desktop", self.platform.label())
        }
    }

    /// The battery line shown on laptops and handhelds, when the machine
    /// reported one. `None` on a desktop with no battery.
    pub fn battery_label(&self) -> Option<String> {
        match (self.battery_percent, self.battery_external_power) {
            (Some(p), Some(true)) => Some(format!("Battery {p}% · plugged in")),
            (Some(p), Some(false)) => Some(format!("Battery {p}% · on battery")),
            (Some(p), None) => Some(format!("Battery {p}%")),
            (None, Some(true)) => Some("Plugged in · battery level not reported".into()),
            (None, Some(false)) => Some("Running on battery · level not reported".into()),
            (None, None) => None,
        }
    }

    /// The SMBIOS chassis name for a reported enclosure type.
    pub fn chassis_label(&self) -> Option<&'static str> {
        let kind = self.chassis_type?;
        Some(match kind {
            3 | 4 | 5 | 6 | 7 | 15 | 16 => "Desktop",
            8 => "Portable",
            9 => "Laptop",
            10 => "Notebook",
            11 => "Handheld",
            14 => "Sub notebook",
            30 => "Tablet",
            31 => "Convertible",
            32 => "Detachable",
            13 => "All in one",
            17 => "Server",
            _ => "Other",
        })
    }

    pub fn controller_summary(&self) -> String {
        if self.controllers.is_empty() {
            return match self.platform {
                Platform::Windows => "No XInput controller detected".into(),
                Platform::Linux => "No gamepad listed by the kernel".into(),
                Platform::Other => "No controller detected".into(),
            };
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
            match self.platform {
                Platform::Windows => "Windows".into(),
                Platform::Other => "Unknown system".into(),
                Platform::Linux => "Linux (not reported)".into(),
            }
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
    let platform = s.platform;
    let is_windows = platform == Platform::Windows;
    let os = s
        .os_release
        .as_deref()
        .map(parse_os_release)
        .unwrap_or_default();
    let mut evidence = Vec::new();

    let os_steamos = platform == Platform::Linux
        && (os.id == "steamos"
            || os.id_like.iter().any(|l| l == "steamos")
            || is_one(&s.env, "SteamOS"));
    if os.id == "steamos" || os.id_like.iter().any(|l| l == "steamos") {
        evidence.push(format!(
            "os-release identifies {}",
            if os.id.is_empty() { "SteamOS" } else { &os.id }
        ));
    }
    if is_one(&s.env, "SteamOS") && platform == Platform::Linux {
        evidence.push("environment: SteamOS=1".into());
    }
    if platform == Platform::Linux && !os_steamos && os.id.is_empty() && s.os_release.is_none() {
        evidence.push("os-release unavailable; OS not identified".into());
    }
    // Windows keeps no os-release: the name comes from `RtlGetVersion`. Other
    // systems say so instead of borrowing Linux wording.
    let (pretty_os, os_id, os_name, os_version) = match (platform, s.windows) {
        (Platform::Windows, Some(w)) => {
            evidence.push(format!(
                "{} (build {}) reported by Windows",
                w.name(),
                w.build
            ));
            (
                w.name().to_string(),
                "windows".to_string(),
                "Windows".to_string(),
                format!("Build {}", w.build),
            )
        }
        (Platform::Windows, None) => (
            "Windows".to_string(),
            "windows".to_string(),
            "Windows".to_string(),
            String::new(),
        ),
        (Platform::Other, _) => (String::new(), String::new(), String::new(), String::new()),
        _ => (
            os.pretty_name.clone(),
            os.id.clone(),
            os.name.clone(),
            os.version_id.clone(),
        ),
    };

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
    // SMBIOS enclosure types 8 (portable), 9 (laptop), 10 (notebook),
    // 14 (sub notebook), 30 (tablet), 31 (convertible) and 32 (detachable)
    // are mobile machines. A battery is a second, independent signal: some
    // laptops report a generic chassis, and a desktop tower never has one.
    let chassis_mobile = matches!(s.chassis_type, Some(8 | 9 | 10 | 14 | 30 | 31 | 32));
    let battery_known = s.battery_percent.is_some() || s.battery_external_power.is_some();
    let is_laptop = !is_handheld && (chassis_mobile || battery_known);
    if chassis_mobile && !is_handheld {
        let name = match s.chassis_type {
            Some(9) => "Laptop",
            Some(10) => "Notebook",
            Some(14) => "Sub notebook",
            Some(30) => "Tablet",
            Some(31) => "Convertible",
            Some(32) => "Detachable",
            _ => "Portable",
        };
        evidence.push(format!(
            "SMBIOS chassis type {} ({name})",
            s.chassis_type.unwrap_or(0)
        ));
    } else if !is_handheld && !is_windows && s.chassis_type.is_some() && !chassis_handheld {
        let kind = s.chassis_type.unwrap_or(0);
        let name = match kind {
            3 | 4 | 5 | 6 | 7 | 15 | 16 => "Desktop",
            13 => "All in one",
            17 => "Server",
            _ => "Other",
        };
        evidence.push(format!("SMBIOS chassis type {kind} ({name})"));
    }
    if let Some(p) = s.battery_percent {
        // `None` means the power source is unknown: do not call it battery
        // power when only the level was reported.
        evidence.push(format!(
            "Battery {p}% · {}",
            match s.battery_external_power {
                Some(true) => "on external power",
                Some(false) => "running on battery",
                None => "power source not reported",
            }
        ));
    } else if let Some(ac) = s.battery_external_power {
        evidence.push(if ac {
            "On external power · battery level not reported".into()
        } else {
            "Running on battery · level not reported".into()
        });
    }
    if is_windows && !battery_known && !chassis_mobile && !is_handheld {
        evidence.push("No battery reported; SMBIOS chassis is not a laptop".into());
    }
    let generic_product = product.is_empty()
        || [
            "default string",
            "system product name",
            "system manufacturer",
            "to be filled by o.e.m.",
            "not applicable",
            "none",
            "oem",
        ]
        .iter()
        .any(|g| product.eq_ignore_ascii_case(g));
    let hardware_name = if generic_product {
        None
    } else if vendor.is_empty()
        || product
            .to_ascii_lowercase()
            .contains(&vendor.to_ascii_lowercase())
    {
        Some(product.clone())
    } else {
        Some(format!("{vendor} {product}"))
    };
    let device_name = if is_steam_deck {
        match deck_model {
            Some(DeckModel::Lcd) => DeckModel::Lcd.label().to_string(),
            Some(DeckModel::Oled) => DeckModel::Oled.label().to_string(),
            _ => DeckModel::Unknown.label().to_string(),
        }
    } else if is_handheld {
        hardware_name.unwrap_or_else(|| format!("{} handheld", platform.label()))
    } else if is_windows {
        // A Windows desktop or laptop shows its real SMBIOS name when there is
        // one; otherwise it says what kind of machine it is, never "Linux".
        hardware_name.unwrap_or_else(|| {
            if is_laptop {
                "Windows laptop".into()
            } else {
                "Windows desktop".into()
            }
        })
    } else {
        match platform {
            Platform::Linux if is_laptop => "Linux laptop".into(),
            Platform::Linux => "Desktop Linux".into(),
            Platform::Windows if is_laptop => "Windows laptop".into(),
            Platform::Windows => "Windows desktop".into(),
            _ if is_laptop => "Laptop".into(),
            _ => "Desktop".into(),
        }
    };

    let desktop = if is_windows {
        DesktopEnv::Windows
    } else if env_has_token(&s.env, "XDG_CURRENT_DESKTOP", &["kde", "plasma"])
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
        evidence.push(match platform {
            Platform::Windows => "No XInput controller detected".into(),
            Platform::Linux => "No controller listed by the kernel input subsystem".into(),
            Platform::Other => "No controller detected".into(),
        });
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
        evidence.push(if is_windows {
            format!("Primary display: {w} × {h}")
        } else if platform == Platform::Linux {
            format!("DRM connector mode: {w} × {h}")
        } else {
            format!("Primary display: {w} × {h}")
        });
    }
    if let Some(dir) = &s.data_root {
        evidence.push(format!("User data folder: {}", dir.display()));
    }

    DeviceProfile {
        pretty_os,
        os_id,
        os_name,
        os_version,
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
        platform,
        is_laptop,
        chassis_type: s.chassis_type,
        battery_percent: s.battery_percent,
        battery_external_power: s.battery_external_power,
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
    #[cfg(windows)]
    {
        // A directory (or the nearest parent that exists) is writable unless
        // Windows marks it read-only. The check never creates a file.
        let mut current = Some(path);
        while let Some(p) = current {
            if let Ok(meta) = std::fs::metadata(p) {
                return Some(meta.is_dir() && !meta.permissions().readonly());
            }
            current = p.parent();
        }
        None
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

/// The SMBIOS table through `GetSystemFirmwareTable('RSMB', 0)`.
#[cfg(target_os = "windows")]
fn windows_smbios() -> SmbiosInfo {
    use windows_sys::Win32::System::SystemInformation::GetSystemFirmwareTable;
    const RSMB: u32 = 0x5253_4D42; // 'R' 'S' 'M' 'B'
    let needed = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
    if needed == 0 {
        return SmbiosInfo::default();
    }
    let mut raw = vec![0u8; needed as usize];
    let written = unsafe { GetSystemFirmwareTable(RSMB, 0, raw.as_mut_ptr(), needed) };
    if written == 0 {
        return SmbiosInfo::default();
    }
    raw.truncate(written as usize);
    parse_smbios(&raw)
}

/// The real Windows version from `RtlGetVersion` in ntdll. `GetVersionEx`
/// reports Windows 8 for an unmanifested process; this call does not lie.
#[cfg(target_os = "windows")]
fn windows_version() -> Option<WindowsVersion> {
    #[repr(C)]
    struct OsVersionInfoW {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform_id: u32,
        csd_version: [u16; 128],
    }
    #[link(name = "ntdll")]
    extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfoW) -> i32;
    }
    let mut info = OsVersionInfoW {
        size: std::mem::size_of::<OsVersionInfoW>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform_id: 0,
        csd_version: [0; 128],
    };
    // STATUS_SUCCESS is 0. A negative status or a zero major version means the
    // call failed and the page says "Windows" without a version.
    let status = unsafe { RtlGetVersion(&mut info) };
    (status == 0 && info.major > 0).then_some(WindowsVersion {
        major: info.major,
        minor: info.minor,
        build: info.build,
    })
}

/// Battery level and external-power state. A machine with no system battery
/// (BatteryFlag 128) or an unknown state (255) returns `(None, None)`, which
/// keeps a desktop tower from looking like a laptop.
#[cfg(target_os = "windows")]
fn windows_battery() -> (Option<u8>, Option<bool>) {
    use windows_sys::Win32::System::Power::GetSystemPowerStatus;
    let mut status: windows_sys::Win32::System::Power::SYSTEM_POWER_STATUS =
        unsafe { std::mem::zeroed() };
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return (None, None);
    }
    if status.BatteryFlag == 255 || status.BatteryFlag & 128 != 0 {
        return (None, None);
    }
    let percent = (status.BatteryLifePercent <= 100).then_some(status.BatteryLifePercent);
    let external = match status.ACLineStatus {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    };
    (percent, external)
}

/// XInput slots 0 to 3: a connected controller answers `ERROR_SUCCESS` (0).
#[cfg(target_os = "windows")]
fn xinput_controllers() -> Vec<String> {
    use windows_sys::Win32::UI::Input::XboxController::{XInputGetState, XINPUT_STATE};
    let mut names = Vec::new();
    for slot in 0..4u32 {
        let mut state: XINPUT_STATE = unsafe { std::mem::zeroed() };
        if unsafe { XInputGetState(slot, &mut state) } == 0 {
            names.push(format!("XInput controller {}", slot + 1));
        }
    }
    names
}

#[cfg(target_os = "windows")]
fn find_steam_root_windows() -> Option<PathBuf> {
    // The registry is not read; the usual install folders and Steam's own
    // SteamPath variable cover a default install and a moved library.
    if let Ok(path) = std::env::var("SteamPath") {
        let candidate = PathBuf::from(path.replace('/', "\\"));
        if candidate.join("steam.exe").is_file() {
            return Some(candidate);
        }
    }
    for key in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(base) = std::env::var_os(key) {
            let candidate = PathBuf::from(base).join("Steam");
            if candidate.join("steam.exe").is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn read_display_resolution() -> Option<(u32, u32)> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    (w > 0 && h > 0).then_some((w as u32, h as u32))
}

/// Whether a `/sys/class/power_supply` entry is a system battery. Laptops and
/// handhelds name it `bat*` (`cmb*` for a combined battery). A peripheral
/// battery such as a wireless mouse (`hidpp_battery_0`), a keyboard or a UPS
/// must not turn a Linux desktop into a laptop.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn is_system_battery(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("bat") || name.starts_with("cmb")
}

/// Battery level and external-power state from `/sys/class/power_supply/BAT*`.
#[cfg(target_os = "linux")]
fn linux_battery() -> (Option<u8>, Option<bool>) {
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else {
        return (None, None);
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_system_battery(&name) {
            continue;
        }
        let dir = entry.path();
        let percent = std::fs::read_to_string(dir.join("capacity"))
            .ok()
            .and_then(|s| s.trim().parse::<u8>().ok())
            .filter(|p| *p <= 100);
        let status = read_trim(&dir.join("status").to_string_lossy()).to_ascii_lowercase();
        let external = match status.as_str() {
            "charging" | "full" => Some(true),
            "discharging" => Some(false),
            _ => None,
        };
        if percent.is_some() || external.is_some() {
            return (percent, external);
        }
    }
    (None, None)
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
    let (battery_percent, battery_external_power) = linux_battery();
    Signals {
        platform: Platform::Linux,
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
        battery_percent,
        battery_external_power,
        env,
        ..Default::default()
    }
}

/// Windows: the version comes from ntdll, SMBIOS from the firmware table,
/// battery and external power from `GetSystemPowerStatus`, controllers from
/// XInput and Steam from its usual folders. Nothing here reads `/etc`, `/sys`,
/// `/proc` or the kernel input list, so Windows is never described as Linux.
#[cfg(target_os = "windows")]
fn gather_signals() -> Signals {
    let env = pick_env(&[
        "SteamDeck",
        "SteamOS",
        "SteamGamepadUI",
        "SteamTenfoot",
        "SteamClientLaunch",
    ]);
    let smbios = windows_smbios();
    let (battery_percent, battery_external_power) = windows_battery();
    let controllers = xinput_controllers();
    let controllers_readable = controllers.len();
    let data_root = crate::platform::data_root();
    let data_writable = data_root.as_deref().and_then(directory_writable_hint);
    Signals {
        platform: Platform::Windows,
        windows: windows_version(),
        dmi_vendor: smbios.vendor,
        dmi_product: smbios.product,
        dmi_board: smbios.board,
        chassis_type: smbios.chassis_type,
        battery_percent,
        battery_external_power,
        steam_root: find_steam_root_windows(),
        controllers,
        controllers_readable,
        display_resolution: read_display_resolution(),
        data_root,
        data_writable,
        env,
        ..Default::default()
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn gather_signals() -> Signals {
    Signals {
        platform: Platform::Other,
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

    fn windows_signals() -> Signals {
        Signals {
            platform: Platform::Windows,
            windows: Some(WindowsVersion {
                major: 10,
                minor: 0,
                build: 26100,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn windows_version_names_eleven_and_ten_by_build() {
        let eleven = WindowsVersion {
            major: 10,
            minor: 0,
            build: 26100,
        };
        let ten = WindowsVersion {
            major: 10,
            minor: 0,
            build: 19045,
        };
        assert_eq!(eleven.name(), "Windows 11");
        assert_eq!(ten.name(), "Windows 10");
    }

    #[test]
    fn windows_desktop_is_never_reported_as_linux() {
        let p = detect_from(&Signals {
            env: env(&[
                ("SteamOS", "1"),
                ("SteamDeck", "1"),
                ("SteamClientLaunch", "1"),
            ]),
            dmi_vendor: "ASUS".into(),
            dmi_product: "System Product Name".into(),
            chassis_type: Some(3),
            ..windows_signals()
        });
        assert_eq!(p.platform, Platform::Windows);
        assert!(!p.is_steamos && !p.is_handheld && !p.is_laptop);
        assert!(!p.handheld_ui_default());
        assert_eq!(p.device_name, "Windows desktop");
        assert_eq!(p.os_label(), "Windows 11");
        assert_eq!(p.os_version, "Build 26100");
        assert_eq!(p.desktop, DesktopEnv::Windows);
        assert_eq!(p.mobility_label(), "Windows desktop");
        assert!(p.battery_label().is_none());
        assert!(p.controller_summary().contains("XInput"));
        assert!(
            !p.evidence
                .iter()
                .any(|e| e.contains("os-release") || e.contains("kernel")),
            "no Linux signals on Windows: {:?}",
            p.evidence
        );
        assert!(p
            .evidence
            .iter()
            .any(|e| e.contains("Windows 11 (build 26100)")));
    }

    #[test]
    fn windows_laptop_is_detected_from_a_notebook_chassis_or_a_battery() {
        let by_chassis = detect_from(&Signals {
            chassis_type: Some(10),
            ..windows_signals()
        });
        assert!(by_chassis.is_laptop && !by_chassis.is_handheld);
        assert_eq!(by_chassis.device_name, "Windows laptop");
        assert_eq!(by_chassis.mobility_label(), "Windows laptop");
        assert_eq!(by_chassis.battery_label(), None);

        let by_battery = detect_from(&Signals {
            battery_percent: Some(80),
            battery_external_power: Some(false),
            ..windows_signals()
        });
        assert!(by_battery.is_laptop);
        assert_eq!(by_battery.device_name, "Windows laptop");
        assert_eq!(by_battery.mobility_label(), "Windows laptop");
        assert_eq!(
            by_battery.battery_label().as_deref(),
            Some("Battery 80% · on battery")
        );
        assert!(
            by_battery
                .evidence
                .iter()
                .any(|e| e.contains("Battery 80%")),
            "{:?}",
            by_battery.evidence
        );

        let plugged = detect_from(&Signals {
            chassis_type: Some(9),
            battery_percent: Some(97),
            battery_external_power: Some(true),
            ..windows_signals()
        });
        assert_eq!(
            plugged.battery_label().as_deref(),
            Some("Battery 97% · plugged in")
        );
    }

    #[test]
    fn windows_handheld_uses_smbios_chassis_or_name_and_keeps_its_own_wording() {
        let by_chassis = detect_from(&Signals {
            chassis_type: Some(11),
            ..windows_signals()
        });
        assert!(by_chassis.is_handheld && !by_chassis.is_laptop);
        assert!(by_chassis.handheld_ui_default());
        assert_eq!(by_chassis.device_name, "Windows handheld");
        assert_eq!(by_chassis.mobility_label(), "Windows handheld detected");

        let by_name = detect_from(&Signals {
            dmi_vendor: "ASUSTeK".into(),
            dmi_product: "ROG Ally RC71L".into(),
            ..windows_signals()
        });
        assert!(by_name.is_handheld);
        assert_eq!(by_name.device_name, "ASUSTeK ROG Ally RC71L");
    }

    #[test]
    fn linux_laptop_needs_no_chassis_when_a_battery_reports() {
        let p = detect_from(&Signals {
            os_release: arch_os(),
            battery_percent: Some(55),
            battery_external_power: Some(false),
            ..Default::default()
        });
        assert!(p.is_laptop && !p.is_handheld);
        assert_eq!(p.device_name, "Linux laptop");
        assert_eq!(p.mobility_label(), "Linux laptop");
        assert_eq!(
            p.battery_label().as_deref(),
            Some("Battery 55% · on battery")
        );
        assert!(p
            .evidence
            .iter()
            .any(|e| e.contains("SMBIOS") || e.contains("Battery")));
    }

    #[test]
    fn unknown_power_source_is_not_reported_as_running_on_battery() {
        let p = detect_from(&Signals {
            battery_percent: Some(55),
            battery_external_power: None,
            ..windows_signals()
        });
        assert!(p.is_laptop);
        assert_eq!(p.battery_label().as_deref(), Some("Battery 55%"));
        assert!(
            p.evidence
                .iter()
                .any(|e| e == "Battery 55% · power source not reported"),
            "{:?}",
            p.evidence
        );
        assert!(
            !p.evidence.iter().any(|e| e.contains("running on battery")),
            "{:?}",
            p.evidence
        );
    }

    #[test]
    fn only_system_batteries_count_as_a_laptop_battery() {
        for name in ["BAT0", "BAT1", "bat0", "cmb0", "CMB1"] {
            assert!(is_system_battery(name), "{name} is a system battery");
        }
        for name in [
            "hidpp_battery_0",
            "mouse_battery",
            "AC",
            "ADP1",
            "ucsi-source-psy-USBC000:001",
        ] {
            assert!(!is_system_battery(name), "{name} is not a system battery");
        }
    }

    fn smbios_struct(kind: u8, formatted: &[u8], strings: &[&str]) -> Vec<u8> {
        let mut s = vec![kind, (4 + formatted.len()) as u8, 0, 0];
        s.extend_from_slice(formatted);
        for t in strings {
            s.extend_from_slice(t.as_bytes());
            s.push(0);
        }
        // The string set ends with an empty string: two NULs after the last
        // string, or two NULs after the formatted area when there are none.
        s.push(0);
        if strings.is_empty() {
            s.push(0);
        }
        s
    }

    #[test]
    fn parse_smbios_reads_system_board_and_enclosure() {
        let mut table = Vec::new();
        // Type 1 (System): byte 4 = manufacturer index, byte 5 = product index.
        table.extend(smbios_struct(1, &[1, 2, 0, 0, 0, 0], &["LENOVO", "21CB"]));
        // Type 2 (Baseboard): byte 5 = board product index.
        table.extend(smbios_struct(2, &[0, 1, 0, 0, 0, 0], &["LNVNB161216"]));
        // Type 3 (Enclosure): byte 5 = chassis type; bit 7 is the lock flag.
        table.extend(smbios_struct(3, &[0, 0x8A, 0, 0, 0, 0], &[]));
        // End-of-table marker.
        table.extend([127, 4, 0, 0, 0, 0]);
        let mut raw = vec![0, 3, 2, 0];
        raw.extend((table.len() as u32).to_le_bytes());
        raw.extend(table);

        let info = parse_smbios(&raw);
        assert_eq!(info.vendor, "LENOVO");
        assert_eq!(info.product, "21CB");
        assert_eq!(info.board, "LNVNB161216");
        assert_eq!(info.chassis_type, Some(10));

        // Empty and cut-off input returns what could be read, never panics.
        assert_eq!(parse_smbios(&[]), SmbiosInfo::default());
        assert_eq!(parse_smbios(&raw[..10]).vendor, "");
    }
}
