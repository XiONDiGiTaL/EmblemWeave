//! The Linux controller behind the Controls page: the kernel's input subsystem.
//!
//! The game reads its pad through SDL3, which opens the same `/dev/input/event*` files,
//! so the launcher reads those files directly and shows the state the game sees. No
//! second backend is involved: the device is discovered in
//! `/proc/bus/input/devices`, and its events are the kernel's `input_event` records.
//!
//! A pad can be missing, or present but unreadable. Those have different fixes, so
//! `diagnostics()` reports them apart instead of showing a silent "no controller".

#![cfg(target_os = "linux")]

use crate::pad::{button, Live};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// One device from `/proc/bus/input/devices` that has the shape of a gamepad.
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub name: String,
    pub path: PathBuf,
    /// Whether this user may open the device. Without read access the pad is present but
    /// its state cannot be read: the fix is the `input` group or a udev rule.
    pub readable: bool,
}

struct Shared {
    live: Mutex<Option<Live>>,
    started: Mutex<bool>,
    pad: Mutex<Option<PathBuf>>,
    /// The pad whose reader is open and has not reported a state yet. Such a pad is
    /// connected and readable: it is waiting for its first event, not missing.
    waiting: Mutex<Option<String>>,
}

fn shared() -> &'static Arc<Shared> {
    static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();
    SHARED.get_or_init(|| {
        Arc::new(Shared {
            live: Mutex::new(None),
            started: Mutex::new(false),
            pad: Mutex::new(None),
            waiting: Mutex::new(None),
        })
    })
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The first pad the game will use, as it is this moment, or `None` until a reader has
/// seen an event.
pub fn poll() -> Option<Live> {
    let s = shared();
    start_watcher(s.clone());
    lock(&s.live).clone()
}

/// The name of the pad whose events are being read but which has not sent one yet.
/// Reading can open the device at once, so a pad that is plugged in and readable shows
/// here before its first press; it is not the same as no pad at all.
pub fn waiting() -> Option<String> {
    let s = shared();
    start_watcher(s.clone());
    lock(&s.waiting).clone()
}

/// What the kernel lists and whether this user may read it. A missing pad, a pad without
/// permission and a pad that is ready each get their own sentence.
pub fn diagnostics() -> String {
    let found = devices();
    if found.is_empty() {
        return "The kernel lists no gamepad: /proc/bus/input/devices has no device with \
                gamepad buttons and stick axes. Check the cable, the receiver or the pair \
                button, then reopen this page."
            .into();
    }
    if let Some(d) = found.iter().find(|d| !d.readable) {
        return format!(
            "{} is connected at {}, but this user cannot read it, so neither the launcher nor \
             the game can use it. Add your user to the input group (sudo usermod -aG input \
             $USER), sign out and in again, then reopen this page.",
            d.name,
            d.path.display()
        );
    }
    format!(
        "Connected: {}.",
        found
            .iter()
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// The gamepads the kernel lists, in `/proc` order.
pub fn devices() -> Vec<Device> {
    devices_from(
        &std::fs::read_to_string("/proc/bus/input/devices").unwrap_or_default(),
        Path::new("/dev/input"),
    )
}

fn start_watcher(s: Arc<Shared>) {
    {
        let mut started = lock(&s.started);
        if *started {
            return;
        }
        *started = true;
    }
    let _ = std::thread::Builder::new()
        .name("pad-watch".into())
        .spawn(move || loop {
            let first = devices().into_iter().find(|d| d.readable);
            let want = first.as_ref().map(|d| d.path.clone());
            let changed = {
                let mut current = lock(&s.pad);
                if *current == want {
                    false
                } else {
                    *current = want;
                    true
                }
            };
            if changed {
                // The old pad's state means nothing now: a new pad may hold its sticks
                // anywhere, and the page must not keep showing the old one.
                *lock(&s.live) = None;
                *lock(&s.waiting) = None;
                if let Some(device) = first {
                    spawn_reader(s.clone(), device);
                }
            }
            std::thread::sleep(Duration::from_secs(2));
        });
}

fn spawn_reader(s: Arc<Shared>, device: Device) {
    let _ = std::thread::Builder::new()
        .name("pad-read".into())
        .spawn(move || {
            let Ok(mut file) = File::open(&device.path) else {
                *lock(&s.live) = None;
                *lock(&s.waiting) = None;
                return;
            };
            // Open is not the same as heard from: a pad can sit still for as long as the
            // page is open. Until an event arrives the page says it is connected and
            // waiting, which is what this name is for.
            *lock(&s.waiting) = Some(device.name.clone());
            let mut live = Live::default();
            let mut event = [0u8; EVENT_LEN];
            loop {
                // evdev hands out whole records, so a blocking read of one record never
                // splits an event. A disconnect ends the read with an error.
                if file.read_exact(&mut event).is_err() {
                    *lock(&s.live) = None;
                    *lock(&s.waiting) = None;
                    return;
                }
                if decode(&event, &mut live) {
                    *lock(&s.live) = Some(live);
                    *lock(&s.waiting) = None;
                }
            }
        });
}

/// `struct input_event` on x86-64 Linux: 16 bytes of `timeval`, then type, code, value.
const EVENT_LEN: usize = 24;
const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;

const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_Z: u16 = 0x02;
const ABS_RX: u16 = 0x03;
const ABS_RY: u16 = 0x04;
const ABS_RZ: u16 = 0x05;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;

/// The XInput button a Linux key code stands for. The kernel names the face buttons by
/// position (`BTN_SOUTH` is the bottom one), which is what the game's mapping uses.
fn button_bit(code: u16) -> Option<u16> {
    Some(match code {
        0x130 => button::SOUTH, // BTN_SOUTH, printed A on an Xbox pad
        0x131 => button::EAST,  // BTN_EAST, printed B
        0x133 => button::NORTH, // BTN_NORTH, printed Y
        0x134 => button::WEST,  // BTN_WEST, printed X
        0x136 => button::LEFT_SHOULDER,
        0x137 => button::RIGHT_SHOULDER,
        0x13a => button::BACK,
        0x13b => button::START,
        _ => return None,
    })
}

/// A stick axis value to -1..1. The kernel reports the pad's own range; Xbox pads use the
/// full 16-bit signed range.
fn stick(value: i32) -> f32 {
    (value as f32 / 32768.0).clamp(-1.0, 1.0)
}

/// A trigger to 0..1. `xpad` reports 0..255.
fn trigger(value: i32) -> f32 {
    (value as f32 / 255.0).clamp(0.0, 1.0)
}

fn hat(value: i32, negative: u16, positive: u16, live: &mut Live) {
    live.buttons &= !(negative | positive);
    if value < 0 {
        live.buttons |= negative;
    } else if value > 0 {
        live.buttons |= positive;
    }
}

/// Apply one `input_event` record. Returns whether it changed the pad state.
pub(crate) fn decode(event: &[u8], live: &mut Live) -> bool {
    if event.len() < EVENT_LEN {
        return false;
    }
    let kind = u16::from_le_bytes([event[16], event[17]]);
    let code = u16::from_le_bytes([event[18], event[19]]);
    let value = i32::from_le_bytes([event[20], event[21], event[22], event[23]]);
    match kind {
        EV_KEY => {
            let Some(bit) = button_bit(code) else {
                return false;
            };
            if value != 0 {
                live.buttons |= bit;
            } else {
                live.buttons &= !bit;
            }
        }
        EV_ABS => match code {
            // The kernel's Y axis grows downwards; the pad model here grows upwards.
            ABS_X => live.left.0 = stick(value),
            ABS_Y => live.left.1 = -stick(value),
            ABS_RX => live.right.0 = stick(value),
            ABS_RY => live.right.1 = -stick(value),
            ABS_Z => live.lt = trigger(value),
            ABS_RZ => live.rt = trigger(value),
            ABS_HAT0X => hat(value, button::DPAD_LEFT, button::DPAD_RIGHT, live),
            ABS_HAT0Y => hat(value, button::DPAD_UP, button::DPAD_DOWN, live),
            _ => return false,
        },
        _ => return false,
    }
    true
}

/// Whether bit `b` is set in a `/proc` bitmap value such as `B: KEY=7cdb321d 0 0`.
/// The kernel prints `unsigned long` words, most significant first, in hex.
pub(crate) fn bitmap_bit(words: &str, b: u32) -> bool {
    let words: Vec<&str> = words.split_whitespace().collect();
    let from_end = (b / 64) as usize;
    if from_end >= words.len() {
        return false;
    }
    let word = words[words.len() - 1 - from_end];
    u64::from_str_radix(word, 16)
        .map(|w| w & (1u64 << (b % 64)) != 0)
        .unwrap_or(false)
}

/// The gamepads in a `/proc/bus/input/devices` dump. A device counts when it reports the
/// gamepad button (BTN_SOUTH, 0x130) and both stick axes (ABS_X, ABS_Y). That leaves out
/// keyboards, mice, touchpads, microphones and the power button.
pub(crate) fn devices_from(proc_input: &str, dev_input: &Path) -> Vec<Device> {
    let mut out = Vec::new();
    for block in proc_input.split("\n\n") {
        let mut name: Option<String> = None;
        let mut event: Option<PathBuf> = None;
        let mut key = "";
        let mut abs = "";
        for line in block.lines() {
            if let Some(v) = line.strip_prefix("N: Name=") {
                name = Some(v.trim().trim_matches('"').to_string());
            } else if let Some(v) = line.strip_prefix("H: Handlers=") {
                event = v
                    .split_whitespace()
                    .find(|h| h.starts_with("event"))
                    .map(|h| dev_input.join(h));
            } else if let Some(v) = line.strip_prefix("B: KEY=") {
                key = v;
            } else if let Some(v) = line.strip_prefix("B: ABS=") {
                abs = v;
            }
        }
        let (Some(name), Some(path)) = (name, event) else {
            continue;
        };
        if !bitmap_bit(key, 0x130)
            || !bitmap_bit(abs, ABS_X as u32)
            || !bitmap_bit(abs, ABS_Y as u32)
        {
            continue;
        }
        let readable = File::open(&path).is_ok();
        out.push(Device {
            name,
            path,
            readable,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: u16, code: u16, value: i32) -> [u8; EVENT_LEN] {
        let mut e = [0u8; EVENT_LEN];
        e[16..18].copy_from_slice(&kind.to_le_bytes());
        e[18..20].copy_from_slice(&code.to_le_bytes());
        e[20..24].copy_from_slice(&value.to_le_bytes());
        e
    }

    #[test]
    fn a_bitmap_bit_is_read_from_the_right_word() {
        // The words are printed most significant first, so BTN_SOUTH (0x130, bit 304) sits in
        // the word four places from the end, at bit 48 of that word.
        assert!(bitmap_bit("ffff000000000000 0 0 0 0", 0x130));
        assert!(bitmap_bit("ffff000000000000 0 0 0 0", 0x13f));
        assert!(!bitmap_bit("ffff 0 0 0 0", 0x130));
        assert!(bitmap_bit("1", 0));
        assert!(!bitmap_bit("1", 1));
        assert!(!bitmap_bit("", 0x130));
        // A longer line (the kernel prints as many words as the highest code needs) keeps
        // the same meaning: 0x130 is still four words from the end.
        assert!(bitmap_bit("0 0 0 0 0 0 0 ffff000000000000 0 0 0 0", 0x130));
    }

    #[test]
    fn a_gamepad_is_told_apart_from_a_keyboard_and_a_mouse() {
        let dump = "\
I: Bus=0019 Vendor=0000 Product=0001 Version=0000
N: Name=\"Power Button\"
H: Handlers=kbd event0
B: KEY=1000000000000 0 0 0

I: Bus=0003 Vendor=046d Product=c248 Version=0110
N: Name=\"Logitech Gaming Keyboard G105\"
H: Handlers=sysrq kbd leds event2
B: KEY=1000000000000 0 0 0

I: Bus=0003 Vendor=045e Product=0b12 Version=0105
N: Name=\"Xbox Wireless Controller\"
H: Handlers=event21 js0
B: KEY=ffff000000000000 0 0 0 0
B: ABS=3006f
";
        let dev = std::env::temp_dir();
        let device = devices_from(dump, &dev);
        assert_eq!(device.len(), 1, "{device:?}");
        assert_eq!(device[0].name, "Xbox Wireless Controller");
        assert_eq!(device[0].path, dev.join("event21"));
    }

    #[test]
    fn buttons_sticks_triggers_and_the_dpad_reach_the_pad_state() {
        let mut live = Live::default();

        assert!(decode(&event(EV_KEY, 0x130, 1), &mut live));
        assert!(live.held(button::SOUTH));
        assert!(decode(&event(EV_KEY, 0x130, 0), &mut live));
        assert!(!live.held(button::SOUTH));

        assert!(decode(&event(EV_ABS, ABS_X, -16384), &mut live));
        assert!((live.left.0 + 0.5).abs() < 0.01, "left x: {}", live.left.0);
        // The kernel's Y grows downwards: a negative value is a push up.
        assert!(decode(&event(EV_ABS, ABS_Y, -16384), &mut live));
        assert!((live.left.1 - 0.5).abs() < 0.01, "left y: {}", live.left.1);

        assert!(decode(&event(EV_ABS, ABS_Z, 255), &mut live));
        assert!((live.lt - 1.0).abs() < 0.01, "left trigger: {}", live.lt);

        assert!(decode(&event(EV_ABS, ABS_HAT0Y, -1), &mut live));
        assert!(live.held(button::DPAD_UP));
        assert!(decode(&event(EV_ABS, ABS_HAT0Y, 1), &mut live));
        assert!(live.held(button::DPAD_DOWN));
        assert!(!live.held(button::DPAD_UP));
        assert!(decode(&event(EV_ABS, ABS_HAT0Y, 0), &mut live));
        assert!(!live.held(button::DPAD_DOWN));
    }

    #[test]
    fn syn_events_and_unknown_codes_leave_the_state_alone() {
        let mut live = Live::default();
        live.buttons = button::SOUTH;
        assert!(!decode(&event(0x00, 0, 0), &mut live)); // EV_SYN
        assert!(!decode(&event(0x04, 0x04, 1), &mut live)); // EV_MSC, unrelated
        assert!(!decode(&event(EV_ABS, 0x3f, 5), &mut live)); // an axis this pad has no use for
        assert_eq!(live.buttons, button::SOUTH);
        assert_eq!(live.left, (0.0, 0.0));
    }

    #[test]
    fn a_short_record_is_not_decoded() {
        let mut live = Live::default();
        assert!(!decode(&[0u8; 8], &mut live));
    }
}
