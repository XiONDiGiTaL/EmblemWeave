//! The controller the Controls page listens to, and the pad settings it writes
//! into the engine's `controls.ini`.
//!
//! The game takes player 1 from the first XInput gamepad and reads its pad
//! settings from the `[pad]` section of `controls.ini` in its play folder
//! (`engine/fefw-recomp/runtime/docs/CONFIG.md`): `deadzone`, `right_deadzone`,
//! `stick_max`, `trigger_threshold`, and the haptics keys:
//! - `haptic` (`auto`, `off`, `rumble`, `dualsense`)
//! - `haptic_strength` (a percentage, or `-1` to follow the rumble strength)
//! - `haptic_advanced` (enable advanced controller haptics)
//! - `haptic_xbox_direct` (Xbox Direct mode: grips + triggers via SDL)
//! - `haptic_dualsense_bt36` (DualSense BT report 0x36: combined rumble + triggers + speaker)
//! - `haptic_adaptive_triggers` (adaptive trigger effects)
//! - `haptic_steam_grips` (Steam Controller grip haptics)
//! - `haptic_switch2_pro` (Switch 2 Pro Controller HD Rumble 2)
//! - `haptic_crisp_notes` (crisp note shaping for transients)
//! - `haptic_envelope_5ms` (5ms envelope for crisp transients)
//! - `dualsense_haptics_volume` (DualSense speaker volume 0-100)
//! The page writes those keys where the game looks for them.

use std::path::Path;

/// XInput button bits, as the pad reports them. The face buttons are named by
/// position, which is how the game maps them: the bottom one is the console's
/// B, the right one its A, the left one Y and the top one X.
pub mod button {
    pub const DPAD_UP: u16 = 0x0001;
    pub const DPAD_DOWN: u16 = 0x0002;
    pub const DPAD_LEFT: u16 = 0x0004;
    pub const DPAD_RIGHT: u16 = 0x0008;
    pub const START: u16 = 0x0010;
    pub const BACK: u16 = 0x0020;
    pub const LEFT_SHOULDER: u16 = 0x0100;
    pub const RIGHT_SHOULDER: u16 = 0x0200;
    pub const SOUTH: u16 = 0x1000;
    pub const EAST: u16 = 0x2000;
    pub const WEST: u16 = 0x4000;
    pub const NORTH: u16 = 0x8000;
}

/// The physical pad controls the engine's `[padmap]` names, in the engine's own order
/// (`kPadSrcNames` in `play_types.cpp`). The same file is read on Windows and on Linux, so
/// both platforms use these words.
pub const SOURCES: [(&str, &str); 16] = [
    ("south", "Bottom face button"),
    ("east", "Right face button"),
    ("west", "Left face button"),
    ("north", "Top face button"),
    ("left_shoulder", "Left shoulder (LB)"),
    ("right_shoulder", "Right shoulder (RB)"),
    ("left_trigger", "Left trigger (LT)"),
    ("right_trigger", "Right trigger (RT)"),
    ("start", "Start"),
    ("back", "Back"),
    ("left_stick", "Left stick click"),
    ("right_stick", "Right stick click"),
    ("dpad_up", "D-pad up"),
    ("dpad_down", "D-pad down"),
    ("dpad_left", "D-pad left"),
    ("dpad_right", "D-pad right"),
];

/// What a physical control can be set to press, in the engine's own words. `default` keeps
/// the built-in mapping; `none` presses nothing.
pub const CHOICES: [(&str, &str); 18] = [
    ("default", "Default (built-in)"),
    ("none", "Nothing"),
    ("A", "A"),
    ("B", "B"),
    ("X", "X"),
    ("Y", "Y"),
    ("L", "L"),
    ("R", "R"),
    ("ZL", "ZL"),
    ("ZR", "ZR"),
    ("PLUS", "Plus (+)"),
    ("MINUS", "Minus (\u{2212})"),
    ("UP", "D-pad up"),
    ("DOWN", "D-pad down"),
    ("LEFT", "D-pad left"),
    ("RIGHT", "D-pad right"),
    ("LSTICK", "Left stick click"),
    ("RSTICK", "Right stick click"),
];

/// One row of the game's `[padmap]`: a physical control and the text the engine reads.
#[derive(Debug, Clone, PartialEq)]
pub struct PadRow {
    /// The engine's word for the control, which is the key in `[padmap]`.
    pub source: &'static str,
    /// The name the page shows.
    pub label: &'static str,
    /// `default`, `none`, or a `+` list of the game's pad buttons.
    pub value: String,
}

/// The game's `[padmap]` section: which game-pad button each physical control presses.
#[derive(Debug, Clone, PartialEq)]
pub struct PadMap {
    pub rows: Vec<PadRow>,
}

impl Default for PadMap {
    fn default() -> Self {
        PadMap::from_ini("")
    }
}

impl PadMap {
    /// The map in `text` (a `controls.ini`). A control the file does not name keeps the
    /// built-in mapping, which is also what the engine does. An empty value is the engine's
    /// "presses nothing", not a default: its own writer leaves the value empty for that.
    pub fn from_ini(text: &str) -> PadMap {
        let rows = SOURCES
            .iter()
            .map(|(source, label)| PadRow {
                source,
                label,
                value: match value(text, "padmap", source).map(str::trim) {
                    None => "default".to_string(),
                    Some("") => "none".to_string(),
                    Some(v) => v.to_string(),
                },
            })
            .collect();
        PadMap { rows }
    }

    /// The text the file holds for `source`, or `None` when that is not one of the engine's controls.
    pub fn get(&self, source: &str) -> Option<&str> {
        self.rows
            .iter()
            .find(|r| r.source == source)
            .map(|r| r.value.as_str())
    }

    /// Set one row. False when `source` is not one of the engine's controls.
    pub fn set(&mut self, source: &str, value: &str) -> bool {
        match self.rows.iter_mut().find(|r| r.source == source) {
            Some(row) => {
                row.value = canonical(value);
                true
            }
            None => false,
        }
    }

    /// Every control back to the built-in mapping.
    pub fn reset(&mut self) {
        for row in &mut self.rows {
            row.value = "default".to_string();
        }
    }

    /// The offered choice this row holds, or `None` for a combination the game's own menu
    /// can write (for example `A+B`), which the page keeps until it is changed.
    pub fn choice(&self, row: &PadRow) -> Option<usize> {
        choice_index(&row.value)
    }
}

/// The index in [`CHOICES`] of `value`, or `None` when it is not one of them.
pub fn choice_index(value: &str) -> Option<usize> {
    CHOICES
        .iter()
        .position(|(word, _)| word.eq_ignore_ascii_case(value.trim()))
}

/// A choice in the spelling the engine writes, so a stored value does not depend on how it was typed.
fn canonical(value: &str) -> String {
    match choice_index(value) {
        Some(i) => CHOICES[i].0.to_string(),
        None => value.trim().to_string(),
    }
}

/// Write one `[padmap]` row into the game's `controls.ini`, keeping every other line of the
/// file as it was. The engine reads the section at the next start.
pub fn write_padmap(path: &Path, source: &str, value: &str) -> Result<(), String> {
    if !SOURCES.iter().any(|(name, _)| *name == source) {
        return Err(format!("{source} is not a pad control the game knows"));
    }
    write_in(path, "padmap", source, &canonical(value))
}

/// A pad as it is this frame. Sticks run -1..1 with up positive, triggers 0..1.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Live {
    /// The XInput slot, 0 for the first pad.
    pub slot: u32,
    pub buttons: u16,
    pub left: (f32, f32),
    pub right: (f32, f32),
    pub lt: f32,
    pub rt: f32,
}

impl Live {
    pub fn held(&self, bit: u16) -> bool {
        bit != 0 && self.buttons & bit != 0
    }
}

/// The first connected pad, if any: the one the game will use.
#[cfg(windows)]
pub fn poll() -> Option<Live> {
    use windows_sys::Win32::UI::Input::XboxController::*;
    for slot in 0..4 {
        let mut st: XINPUT_STATE = unsafe { std::mem::zeroed() };
        if unsafe { XInputGetState(slot, &mut st) } != 0 {
            continue;
        }
        let g = st.Gamepad;
        let axis = |v: i16| (v as f32 / 32767.0).clamp(-1.0, 1.0);
        return Some(Live {
            slot,
            buttons: g.wButtons,
            left: (axis(g.sThumbLX), axis(g.sThumbLY)),
            right: (axis(g.sThumbRX), axis(g.sThumbRY)),
            lt: g.bLeftTrigger as f32 / 255.0,
            rt: g.bRightTrigger as f32 / 255.0,
        });
    }
    None
}

/// On Linux the pad comes from the kernel's input subsystem: the game reads it through
/// SDL3, which uses the same `/dev/input/event*` files, so the launcher reads them too.
/// One background thread per pad keeps the state current, and a watcher re-scans so a
/// pad plugged in after the page opened is seen without a restart.
#[cfg(target_os = "linux")]
pub fn poll() -> Option<Live> {
    crate::pad_linux::poll()
}

/// The name of the pad whose events are being read but which has not sent one yet, if any.
/// A pad that is plugged in and readable is connected and waiting; it is not missing.
#[cfg(target_os = "linux")]
pub fn waiting() -> Option<String> {
    crate::pad_linux::waiting()
}

/// What the kernel lists and whether this user may read it: the sentence the page shows
/// when there is no live pad. A missing pad and a pad without permission have different
/// fixes, so they are reported apart.
#[cfg(target_os = "linux")]
pub fn diagnostics() -> String {
    crate::pad_linux::diagnostics()
}

/// Only the kernel backend reports a pad that is open but silent; XInput always returns
/// the pad's current state, so a Windows pad never waits for its first event.
#[cfg(not(target_os = "linux"))]
pub fn waiting() -> Option<String> {
    None
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn poll() -> Option<Live> {
    None
}

/// Buzz the first connected pad for a moment: the one check a player can make
/// without starting the game. The pulse is stopped on its own thread because
/// XInput keeps the last motor state until a new one is sent.
#[cfg(windows)]
pub fn rumble_test() -> Result<(), String> {
    use windows_sys::Win32::UI::Input::XboxController::*;
    let slot = (0..4)
        .find(|slot| {
            let mut st: XINPUT_STATE = unsafe { std::mem::zeroed() };
            (unsafe { XInputGetState(*slot, &mut st) }) == 0
        })
        .ok_or("No XInput controller is connected. Plug one in; Windows' Xbox and most third-party pads use XInput.")?;
    let mut on: XINPUT_VIBRATION = unsafe { std::mem::zeroed() };
    on.wLeftMotorSpeed = 48_000;
    on.wRightMotorSpeed = 38_000;
    if unsafe { XInputSetState(slot, &on) } != 0 {
        return Err("Windows refused to start the controller's motors".into());
    }
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(450));
        let off: XINPUT_VIBRATION = unsafe { std::mem::zeroed() };
        unsafe { XInputSetState(slot, &off) };
    });
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn rumble_test() -> Result<(), String> {
    Err(
        "Vibration is tested by the game: the launcher has no force-feedback handle on \
         Linux, and the kernel interface for it is per-device. Start the game and use its \
         own controller test."
            .into(),
    )
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn rumble_test() -> Result<(), String> {
    Err("Controller vibration is only wired on Windows and Linux".into())
}

/// The `[pad]` values the game reads, as the page shows them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tuning {
    pub left_deadzone: f32,
    pub right_deadzone: f32,
    pub stick_max: f32,
    pub trigger: f32,
    /// `rumble`: whether the game may shake the pad at all.
    pub rumble: bool,
    /// `rumble_scale`: 0 to 1, multiplied into the game's own amplitude.
    pub rumble_scale: f32,
    // Advanced haptics settings (RenHDrum 0.6.0+)
    /// `haptic_advanced`: enable advanced controller haptics (Xbox Direct, DualSense BT 0x36, etc.)
    pub haptic_advanced: bool,
    /// `haptic_xbox_direct`: Xbox Direct mode (grips + triggers via SDL_RumbleJoystick + Triggers)
    pub haptic_xbox_direct: bool,
    /// `haptic_dualsense_bt36`: DualSense Bluetooth report 0x36 (combined rumble + triggers + speaker)
    pub haptic_dualsense_bt36: bool,
    /// `haptic_adaptive_triggers`: adaptive trigger effects (DualSense)
    pub haptic_adaptive_triggers: bool,
    /// `haptic_steam_grips`: Steam Controller grip haptics
    pub haptic_steam_grips: bool,
    /// `haptic_switch2_pro`: Switch 2 Pro Controller HD Rumble 2
    pub haptic_switch2_pro: bool,
    /// `haptic_crisp_notes`: crisp note shaping for transients
    pub haptic_crisp_notes: bool,
    /// `haptic_envelope_5ms`: 5ms envelope for crisp transients
    pub haptic_envelope_5ms: bool,
    /// `dualsense_haptics_volume`: DualSense speaker volume 0-100
    pub dualsense_haptics_volume: u32,
}

impl Default for Tuning {
    /// The engine's own defaults (`play_types.h`).
    fn default() -> Self {
        Tuning {
            left_deadzone: 0.10,
            right_deadzone: 0.10,
            stick_max: 1.0,
            trigger: 0.35,
            rumble: true,
            rumble_scale: 1.0,
            // Advanced haptics defaults (off by default for compatibility)
            haptic_advanced: false,
            haptic_xbox_direct: false,
            haptic_dualsense_bt36: false,
            haptic_adaptive_triggers: false,
            haptic_steam_grips: false,
            haptic_switch2_pro: false,
            haptic_crisp_notes: false,
            haptic_envelope_5ms: false,
            dualsense_haptics_volume: 60, // Default volume 60%
        }
    }
}

/// Read `key` in `[section]` of ini text, without its comment.
pub fn value<'a>(text: &'a str, section: &str, key: &str) -> Option<&'a str> {
    let mut in_section = false;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            in_section = l.trim_matches(['[', ']']).eq_ignore_ascii_case(section);
        } else if in_section {
            if let Some((k, v)) = l.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    return Some(v.split([';', '#']).next().unwrap_or("").trim());
                }
            }
        }
    }
    None
}

impl Tuning {
    /// The settings in `text` (a `controls.ini`), with the engine's rules: a
    /// number outside its range is ignored and the default kept, and a file
    /// with `deadzone` but no `right_deadzone` gives the right stick the left
    /// stick's value. `seed` is used for the left stick when the file has no
    /// `deadzone` at all (a launcher preference saved before the game ever
    /// wrote the file).
    pub fn from_ini(text: &str, seed: f32) -> Tuning {
        let num = |key: &str| value(text, "pad", key).and_then(|v| v.parse::<f32>().ok());
        let num_u32 = |key: &str| value(text, "pad", key).and_then(|v| v.parse::<u32>().ok());
        let flag_val = |key: &str| value(text, "pad", key).and_then(flag);
        let mut t = Tuning {
            left_deadzone: seed.clamp(0.0, 0.5),
            ..Tuning::default()
        };
        if let Some(v) = num("deadzone").filter(|v| (0.0..=0.5).contains(v)) {
            t.left_deadzone = v;
        }
        // The engine gives the right stick the left stick's value when only
        // `deadzone` is in the file.
        t.right_deadzone = t.left_deadzone;
        if let Some(v) = num("right_deadzone").filter(|v| (0.0..=0.5).contains(v)) {
            t.right_deadzone = v;
        }
        if let Some(v) = num("stick_max").filter(|v| (0.5..=1.0).contains(v)) {
            t.stick_max = v;
        }
        if let Some(v) = num("trigger_threshold").filter(|v| (0.05..=1.0).contains(v)) {
            t.trigger = v;
        }
        // Haptics: the engine's own keys are `haptic` (auto, off, rumble, dualsense) and `haptic_strength`
        // (0 to 100 %, or -1 for "follow the rumble strength"). The older `rumble` and `rumble_scale`, which
        // this page wrote before the engine had a haptics module, are still read so an existing file keeps
        // its setting.
        match value(text, "pad", "haptic").map(|v| v.trim().to_ascii_lowercase()) {
            Some(m) if !m.is_empty() => {
                t.rumble = !matches!(m.as_str(), "off" | "none" | "0" | "false")
            }
            _ => {
                if let Some(v) = value(text, "pad", "rumble").and_then(flag) {
                    t.rumble = v;
                }
            }
        }
        if let Some(v) = num("haptic_strength") {
            if v < 0.0 {
                t.rumble_scale = 1.0;
            } else if (0.0..=100.0).contains(&v) {
                t.rumble_scale = v / 100.0;
            }
        } else if let Some(v) = num("rumble_scale").filter(|v| (0.0..=1.0).contains(v)) {
            t.rumble_scale = v;
        }
        // Advanced haptics settings (RenHDrum 0.6.0+)
        if let Some(v) = flag_val("haptic_advanced") {
            t.haptic_advanced = v;
        }
        if let Some(v) = flag_val("haptic_xbox_direct") {
            t.haptic_xbox_direct = v;
        }
        if let Some(v) = flag_val("haptic_dualsense_bt36") {
            t.haptic_dualsense_bt36 = v;
        }
        if let Some(v) = flag_val("haptic_adaptive_triggers") {
            t.haptic_adaptive_triggers = v;
        }
        if let Some(v) = flag_val("haptic_steam_grips") {
            t.haptic_steam_grips = v;
        }
        if let Some(v) = flag_val("haptic_switch2_pro") {
            t.haptic_switch2_pro = v;
        }
        if let Some(v) = flag_val("haptic_crisp_notes") {
            t.haptic_crisp_notes = v;
        }
        if let Some(v) = flag_val("haptic_envelope_5ms") {
            t.haptic_envelope_5ms = v;
        }
        if let Some(v) = num_u32("dualsense_haptics_volume").filter(|v| *v <= 100) {
            t.dualsense_haptics_volume = v;
        }
        t
    }

    /// `from_ini`, with the launcher's saved vibration used for `rumble_scale` when the file has none: a
    /// player who set it before the game ever wrote a `controls.ini` keeps their setting.
    pub fn from_ini_seeded(text: &str, deadzone: f32, vibration: f32) -> Tuning {
        let mut t = Tuning::from_ini(text, deadzone);
        if value(text, "pad", "haptic_strength").is_none()
            && value(text, "pad", "rumble_scale").is_none()
        {
            t.rumble_scale = vibration.clamp(0.0, 1.0);
        }
        t
    }

    /// The game's `controls.ini` at `path`, or the defaults when it is not
    /// there yet.
    pub fn load(path: &Path, seed: f32) -> Tuning {
        match std::fs::read_to_string(path) {
            Ok(text) => Tuning::from_ini(&text, seed),
            Err(_) => Tuning {
                left_deadzone: seed.clamp(0.0, 0.5),
                ..Tuning::default()
            },
        }
    }
}

/// `0`, `1`, `true`, `false`, `on` or `off`, as the engine's own reader takes them.
fn flag(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Some(true),
        "0" | "false" | "off" | "no" => Some(false),
        _ => None,
    }
}

/// Write one `[pad]` value into the game's `controls.ini`, keeping every other
/// line of the file as it was.
pub fn write(path: &Path, key: &str, value: f32) -> Result<(), String> {
    write_text(path, key, &format!("{value:.2}"))
}

/// The same for a `[pad]` switch (`rumble`), written as `1` or `0`: the engine's reader takes both.
pub fn write_flag(path: &Path, key: &str, on: bool) -> Result<(), String> {
    write_text(path, key, if on { "1" } else { "0" })
}

/// The haptics backend the engine's file names, or `auto` when it names none.
pub fn haptic_mode(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    match value(&text, "pad", "haptic").map(|v| v.trim().to_ascii_lowercase()) {
        Some(m)
            if matches!(
                m.as_str(),
                "off" | "auto" | "rumble" | "standard" | "dualsense"
            ) =>
        {
            if m == "standard" {
                "rumble".into()
            } else {
                m
            }
        }
        _ => "auto".into(),
    }
}

/// Write the haptics backend as the engine reads it: `auto`, `rumble` (the standard two motors, the most
/// compatible path) or `dualsense`.
pub fn write_haptic_mode(path: &Path, mode: &str) -> Result<(), String> {
    let mode = match mode {
        "off" | "rumble" | "dualsense" => mode,
        _ => "auto",
    };
    write_text(path, "haptic", mode)
}

/// The haptics switch, as the engine reads it: `[pad] haptic`. Off writes `off`; on keeps a backend the file
/// already names (`dualsense`, `rumble`) and writes `auto` when there is none or when it reads `off`, so a mode
/// chosen in the in-game menu survives a trip through this page.
pub fn write_haptic(path: &Path, on: bool) -> Result<(), String> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mode = value(&text, "pad", "haptic")
        .map(|v| v.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let keep = matches!(
        mode.as_str(),
        "auto" | "rumble" | "standard" | "dualsense" | "haptics"
    );
    let value = if !on {
        "off"
    } else if keep {
        mode.as_str()
    } else {
        "auto"
    };
    write_text(path, "haptic", value)
}

/// The haptics strength, as the engine reads it: `[pad] haptic_strength`, a percentage from 0 to 100.
pub fn write_haptic_strength(path: &Path, scale: f32) -> Result<(), String> {
    let pct = (scale.clamp(0.0, 1.0) * 100.0).round() as i32;
    write_text(path, "haptic_strength", &pct.to_string())
}

/// Write an advanced haptics boolean flag.
pub fn write_haptic_flag(path: &Path, key: &str, on: bool) -> Result<(), String> {
    write_text(path, key, if on { "1" } else { "0" })
}

/// Write the DualSense haptics volume (0-100).
pub fn write_dualsense_volume(path: &Path, volume: u32) -> Result<(), String> {
    write_text(
        path,
        "dualsense_haptics_volume",
        &volume.clamp(0, 100).to_string(),
    )
}

fn write_text(path: &Path, key: &str, value: &str) -> Result<(), String> {
    write_in(path, "pad", key, value)
}

fn write_in(path: &Path, section: &str, key: &str, value: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    }
    crate::ingame::ini_set(path, section, key, value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_file_gives_the_engine_defaults() {
        assert_eq!(Tuning::from_ini("", 0.10), Tuning::default());
        assert_eq!(Tuning::from_ini("[pad]\n", 0.10), Tuning::default());
    }

    #[test]
    fn keys_are_read_and_clamped_like_the_engine() {
        let t = Tuning::from_ini(
            "[pad]\ndeadzone = 0.25\nstick_max = 0.85\ntrigger_threshold = 0.50\n",
            0.10,
        );
        assert_eq!(t.left_deadzone, 0.25);
        assert_eq!(t.stick_max, 0.85);
        assert_eq!(t.trigger, 0.50);
        // Out of range and unreadable values keep the default.
        let bad = Tuning::from_ini(
            "[pad]\ndeadzone = 0.7\nstick_max = x\ntrigger_threshold = 0\n",
            0.10,
        );
        assert_eq!(bad, Tuning::default());
    }

    #[test]
    fn the_right_stick_falls_back_to_the_left_dead_zone() {
        let t = Tuning::from_ini("[pad]\ndeadzone = 0.30\n", 0.10);
        assert_eq!((t.left_deadzone, t.right_deadzone), (0.30, 0.30));
        let t = Tuning::from_ini("[pad]\ndeadzone = 0.30\nright_deadzone = 0.05\n", 0.10);
        assert_eq!((t.left_deadzone, t.right_deadzone), (0.30, 0.05));
    }

    #[test]
    fn values_ignore_case_and_comments() {
        let text = "[Pad]\nDeadZone = 0.20 ; the left stick\n";
        assert_eq!(value(text, "pad", "deadzone"), Some("0.20"));
        assert_eq!(value(text, "pad", "missing"), None);
        assert_eq!(value("[mouse]\ndeadzone = 0.1\n", "pad", "deadzone"), None);
    }

    #[test]
    fn rumble_is_read_and_written_where_the_game_reads_it() {
        let t = Tuning::from_ini(
            "[pad]
rumble = 0
rumble_scale = 0.40
",
            0.10,
        );
        assert!(!t.rumble);
        assert!((t.rumble_scale - 0.40).abs() < 1e-6);
        assert_eq!(Tuning::from_ini("", 0.10), Tuning::default());
        // The launcher's own saved vibration seeds the scale only when the file has none.
        assert!((Tuning::from_ini_seeded("", 0.10, 0.55).rumble_scale - 0.55).abs() < 1e-6);
        assert!(
            (Tuning::from_ini_seeded(
                "[pad]
rumble_scale = 0.20
",
                0.10,
                0.55
            )
            .rumble_scale
                - 0.20)
                .abs()
                < 1e-6
        );
        let path = std::env::temp_dir().join(format!("ew-pad-rumble-{}.ini", std::process::id()));
        let _ = std::fs::remove_file(&path);
        write_haptic(&path, false).unwrap();
        write_haptic_strength(&path, 0.60).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(value(&text, "pad", "haptic"), Some("off"));
        assert_eq!(value(&text, "pad", "haptic_strength"), Some("60"));
        let t = Tuning::from_ini(&text, 0.10);
        assert!(!t.rumble);
        assert!((t.rumble_scale - 0.60).abs() < 1e-6);
        // A backend the file names (the in-game menu can set one) is kept when vibration is switched on again,
        // and a file that was off gets `auto` back, which is the mode the game starts with.
        write_text(&path, "haptic", "dualsense").unwrap();
        write_haptic(&path, true).unwrap();
        assert_eq!(
            value(&std::fs::read_to_string(&path).unwrap(), "pad", "haptic"),
            Some("dualsense")
        );
        write_haptic(&path, false).unwrap();
        write_haptic(&path, true).unwrap();
        assert_eq!(
            value(&std::fs::read_to_string(&path).unwrap(), "pad", "haptic"),
            Some("auto")
        );
        write_haptic_mode(&path, "rumble").unwrap();
        assert_eq!(haptic_mode(&path), "rumble");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn writing_lands_where_the_game_reads_it() {
        let path = std::env::temp_dir().join(format!("ew-pad-{}.ini", std::process::id()));
        std::fs::write(
            &path,
            "[display]\nwindow_mode = windowed\n\n[pad]\ndeadzone = 0.10\n",
        )
        .unwrap();
        write(&path, "stick_max", 0.90).unwrap();
        write(&path, "trigger_threshold", 0.50).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let t = Tuning::from_ini(&text, 0.10);
        assert_eq!((t.stick_max, t.trigger), (0.90, 0.50));
        // Everything else in the file survives.
        assert_eq!(value(&text, "display", "window_mode"), Some("windowed"));
        assert_eq!(value(&text, "pad", "deadzone"), Some("0.10"));
        // A file that does not exist yet is created with the section.
        let fresh = std::env::temp_dir().join(format!("ew-pad-new-{}.ini", std::process::id()));
        let _ = std::fs::remove_file(&fresh);
        write(&fresh, "deadzone", 0.20).unwrap();
        assert_eq!(
            value(&std::fs::read_to_string(&fresh).unwrap(), "pad", "deadzone"),
            Some("0.20")
        );
        let _ = std::fs::remove_file(&fresh);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_file_without_a_padmap_keeps_the_built_in_mapping() {
        let map = PadMap::from_ini("");
        assert_eq!(map.rows.len(), SOURCES.len());
        for row in &map.rows {
            assert_eq!(row.value, "default", "{} has no default", row.source);
        }
        // A file that names other sections only is the same as an empty one.
        let map = PadMap::from_ini("[pad]\ndeadzone = 0.20\n");
        assert!(map.rows.iter().all(|r| r.value == "default"));
    }

    #[test]
    fn the_pad_map_is_read_by_the_engine_s_own_names() {
        let text = "[padmap]\nsouth = X\nstart = none\neast = A+B\ntriangle = A\n";
        let map = PadMap::from_ini(text);
        assert_eq!(map.get("south"), Some("X"));
        assert_eq!(map.get("start"), Some("none"));
        // A combination the game's own menu can write is kept exactly as it is.
        assert_eq!(map.get("east"), Some("A+B"));
        assert_eq!(map.get("west"), Some("default"));
        assert_eq!(map.rows.len(), SOURCES.len(), "an unknown key adds no row");
    }

    #[test]
    fn an_empty_value_is_nothing_not_a_default() {
        // The engine's own writer leaves the value empty for "presses nothing".
        let map = PadMap::from_ini("[padmap]\nsouth =\n");
        assert_eq!(map.get("south"), Some("none"));
        assert_eq!(map.choice(&map.rows[0]), Some(1));
    }

    #[test]
    fn a_binding_lands_in_the_padmap_section_and_leaves_the_rest_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("controls.ini");
        std::fs::write(
            &path,
            "[pad]\ndeadzone = 0.10\n\n[padmap]\nsouth = default\nstart = default\n",
        )
        .unwrap();
        write_padmap(&path, "south", "ZR").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(value(&text, "padmap", "south"), Some("ZR"));
        assert_eq!(value(&text, "padmap", "start"), Some("default"));
        assert_eq!(value(&text, "pad", "deadzone"), Some("0.10"));
        assert_eq!(PadMap::from_ini(&text).get("south"), Some("ZR"));
        // A file without the section gets one, and a control that is not the engine's is refused.
        write_padmap(&path, "west", "none").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(value(&text, "padmap", "west"), Some("none"));
        assert!(write_padmap(&path, "triangle", "A").is_err());
    }

    #[test]
    fn a_choice_is_written_in_the_spelling_the_engine_uses() {
        let mut map = PadMap::default();
        assert!(map.set("south", "x"));
        assert_eq!(map.get("south"), Some("X"));
        assert!(map.set("east", "Default"));
        assert_eq!(map.get("east"), Some("default"));
        // A combination the page does not offer is kept as it was typed.
        assert!(map.set("north", "A+B"));
        assert_eq!(map.get("north"), Some("A+B"));
        assert!(!map.set("triangle", "A"));
        map.reset();
        assert!(map.rows.iter().all(|r| r.value == "default"));
    }

    #[test]
    fn every_control_and_choice_has_a_name() {
        assert_eq!(SOURCES.len(), 16);
        assert_eq!(CHOICES.len(), 2 + 16);
        assert_eq!(CHOICES[0].0, "default");
        assert_eq!(CHOICES[1].0, "none");
        for (source, label) in SOURCES {
            assert!(!source.is_empty() && !label.is_empty(), "{source}");
            assert!(
                source == source.to_ascii_lowercase(),
                "{source} is not a file key"
            );
        }
        for (word, label) in CHOICES {
            assert!(!word.is_empty() && !label.is_empty(), "{word}");
        }
        // The names are the engine's: no two controls may share one.
        let mut names: Vec<&str> = SOURCES.iter().map(|(s, _)| *s).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), SOURCES.len());
    }
}
