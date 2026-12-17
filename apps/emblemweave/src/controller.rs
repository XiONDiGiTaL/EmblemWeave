//! Controller-first navigation for the launcher.
//!
//! This module is a small, testable state machine between [`crate::pad`]'s
//! live gamepad snapshot and the launcher's existing widgets. It maps the
//! standard XInput-style positions that Steam Input and SDL expose:
//!
//! - D-pad and left stick: move focus (with hold-to-repeat)
//! - bottom face button (A / Cross position): confirm
//! - right face button (B / Circle position): back
//! - shoulders: previous / next page
//! - Start / Menu: open the Handheld hub
//!
//! The optional face-button swap only exchanges confirm and back for players
//! who prefer the Nintendo layout. No controller brand is assumed: the pad
//! layer already reports the kernel's Xbox-style bit layout.
//!
//! Confirm, back and the four directions become ordinary egui key events, so
//! the same buttons, toggles, sliders, lists, dialogs and scroll areas used by
//! keyboard and pointer users also work from a controller. Focus is handled by
//! egui; when nothing has focus, the first direction press starts the focus
//! walk with Tab so a controller-only user is never stuck.

use crate::pad::{button, Live};
use eframe::egui;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Up,
    Down,
    Left,
    Right,
    Confirm,
    Back,
    Menu,
    PreviousPage,
    NextPage,
}

/// Button and timing behaviour. Defaults match common gamepad expectations:
/// a 0.55 stick press threshold with a 0.35 release threshold to stop
/// chatter around the edge, then a 400 ms delay before repeating a direction
/// every 120 ms.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mapping {
    /// Exchange confirm and back between the bottom and right face buttons.
    pub swap_face_buttons: bool,
    pub stick_press: f32,
    pub stick_release: f32,
    pub repeat_delay: Duration,
    pub repeat_interval: Duration,
}

impl Default for Mapping {
    fn default() -> Self {
        Mapping {
            swap_face_buttons: false,
            stick_press: 0.55,
            stick_release: 0.35,
            repeat_delay: Duration::from_millis(400),
            repeat_interval: Duration::from_millis(120),
        }
    }
}

/// One controller navigation session. Kept in `App`; cheap to reset.
#[derive(Debug, Clone, Default)]
pub struct Nav {
    previous_buttons: u16,
    held_dir: Option<Action>,
    /// Latched stick direction, kept until the stick returns below the release
    /// threshold.
    stick_dir: Option<Action>,
    next_repeat: Option<Duration>,
    connected: bool,
    reconnecting: bool,
    /// Set by reset while a pad may still be held. The next live frame
    /// records its buttons as the baseline and emits nothing.
    resync: bool,
}

impl Nav {
    pub fn new() -> Nav {
        Nav::default()
    }

    /// Forget all held state, for example when focus should start over or a
    /// mapping option changed. The next live frame resynchronises against the
    /// buttons already down, so a held face button cannot trigger a second
    /// action (with swapped face buttons it would otherwise become Back).
    pub fn reset(&mut self) {
        self.previous_buttons = 0;
        self.held_dir = None;
        self.stick_dir = None;
        self.next_repeat = None;
        self.resync = true;
    }

    /// Advance one poll interval. `live` is the pad snapshot from
    /// [`crate::pad::poll`]; `now` is monotonic time since the launcher
    /// started. A `None` after a live pad is a disconnection: all held state
    /// clears, and the first frame after a reconnect ignores buttons that were
    /// already down so a cable or Bluetooth reconnect cannot activate a
    /// control by accident.
    pub fn step(&mut self, live: Option<Live>, now: Duration, map: &Mapping) -> Vec<Action> {
        let mut out = Vec::new();
        let Some(live) = live else {
            if self.connected {
                self.connected = false;
                self.reconnecting = true;
                self.reset();
            }
            return out;
        };
        if self.reconnecting || self.resync {
            self.reconnecting = false;
            self.resync = false;
            self.connected = true;
            self.previous_buttons = live.buttons;
            self.held_dir = None;
            self.stick_dir = None;
            self.next_repeat = None;
            return out;
        }
        self.connected = true;

        let pressed = live.buttons & !self.previous_buttons;
        self.previous_buttons = live.buttons;

        let (confirm_bit, back_bit) = if map.swap_face_buttons {
            (button::EAST, button::SOUTH)
        } else {
            (button::SOUTH, button::EAST)
        };
        if pressed & confirm_bit != 0 {
            out.push(Action::Confirm);
        }
        if pressed & back_bit != 0 || pressed & button::BACK != 0 {
            out.push(Action::Back);
        }
        if pressed & button::START != 0 {
            out.push(Action::Menu);
        }
        if pressed & button::LEFT_SHOULDER != 0 {
            out.push(Action::PreviousPage);
        }
        if pressed & button::RIGHT_SHOULDER != 0 {
            out.push(Action::NextPage);
        }

        let dpad = if live.buttons & button::DPAD_UP != 0 {
            Some(Action::Up)
        } else if live.buttons & button::DPAD_DOWN != 0 {
            Some(Action::Down)
        } else if live.buttons & button::DPAD_LEFT != 0 {
            Some(Action::Left)
        } else if live.buttons & button::DPAD_RIGHT != 0 {
            Some(Action::Right)
        } else {
            None
        };

        let (x, y) = live.left;
        let raw_stick = if x.abs() > y.abs() {
            if x >= map.stick_press {
                Some(Action::Right)
            } else if x <= -map.stick_press {
                Some(Action::Left)
            } else {
                None
            }
        } else if y >= map.stick_press {
            Some(Action::Up)
        } else if y <= -map.stick_press {
            Some(Action::Down)
        } else {
            None
        };
        let stick = if let Some(dir) = raw_stick {
            self.stick_dir = Some(dir);
            Some(dir)
        } else if let Some(prev) = self.stick_dir {
            let still = match prev {
                Action::Left => x <= -map.stick_release,
                Action::Right => x >= map.stick_release,
                Action::Up => y >= map.stick_release,
                Action::Down => y <= -map.stick_release,
                _ => false,
            };
            if still {
                Some(prev)
            } else {
                self.stick_dir = None;
                None
            }
        } else {
            None
        };
        let dir = dpad.or(stick);
        if dir != self.held_dir {
            self.held_dir = dir;
            if let Some(d) = dir {
                out.push(d);
                self.next_repeat = Some(now + map.repeat_delay);
            } else {
                self.next_repeat = None;
            }
        } else if let Some(d) = dir {
            if let Some(at) = self.next_repeat {
                if now >= at {
                    out.push(d);
                    self.next_repeat = Some(now + map.repeat_interval);
                }
            }
        }
        out
    }
}

/// The egui key events that implement a navigation action through the normal
/// focus system. Menu and shoulder page changes are handled by the launcher
/// directly, because they change pages rather than move focus.
pub fn navigation_keys(action: Action, has_focus: bool) -> Vec<(egui::Key, egui::Modifiers)> {
    let shift = egui::Modifiers::SHIFT;
    match action {
        Action::Up if has_focus => vec![(egui::Key::ArrowUp, egui::Modifiers::NONE)],
        Action::Down if has_focus => vec![(egui::Key::ArrowDown, egui::Modifiers::NONE)],
        Action::Left if has_focus => vec![(egui::Key::ArrowLeft, egui::Modifiers::NONE)],
        Action::Right if has_focus => vec![(egui::Key::ArrowRight, egui::Modifiers::NONE)],
        // With no focused widget, egui's arrow-key directional focus has no
        // starting point. Tab starts the focus walk reliably in both directions.
        Action::Down | Action::Right => vec![(egui::Key::Tab, egui::Modifiers::NONE)],
        Action::Up | Action::Left => vec![(egui::Key::Tab, shift)],
        Action::Confirm => vec![(egui::Key::Enter, egui::Modifiers::NONE)],
        Action::Back => vec![(egui::Key::Escape, egui::Modifiers::NONE)],
        Action::Menu | Action::PreviousPage | Action::NextPage => Vec::new(),
    }
}

/// Build an egui key event from a key and modifiers.
pub fn key_event(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(buttons: u16, left: (f32, f32)) -> Live {
        Live {
            slot: 0,
            buttons,
            left,
            right: (0.0, 0.0),
            lt: 0.0,
            rt: 0.0,
        }
    }

    #[test]
    fn dpad_press_moves_once_and_repeats_after_delay() {
        let mut nav = Nav::new();
        let map = Mapping::default();
        let t0 = Duration::from_millis(0);
        // First frame is neutral.
        assert!(nav.step(Some(live(0, (0.0, 0.0))), t0, &map).is_empty());
        let press = nav.step(
            Some(live(button::DPAD_DOWN, (0.0, 0.0))),
            Duration::from_millis(50),
            &map,
        );
        assert_eq!(press, vec![Action::Down]);
        // Still held before the delay: no repeat.
        assert!(nav
            .step(
                Some(live(button::DPAD_DOWN, (0.0, 0.0))),
                Duration::from_millis(400),
                &map
            )
            .is_empty());
        // At the delay boundary: one repeat.
        assert_eq!(
            nav.step(
                Some(live(button::DPAD_DOWN, (0.0, 0.0))),
                Duration::from_millis(450),
                &map
            ),
            vec![Action::Down]
        );
        assert!(nav
            .step(
                Some(live(button::DPAD_DOWN, (0.0, 0.0))),
                Duration::from_millis(500),
                &map
            )
            .is_empty());
        assert_eq!(
            nav.step(
                Some(live(button::DPAD_DOWN, (0.0, 0.0))),
                Duration::from_millis(570),
                &map
            ),
            vec![Action::Down]
        );
        // Release then press emits immediately again.
        assert!(nav
            .step(Some(live(0, (0.0, 0.0))), Duration::from_millis(600), &map)
            .is_empty());
        assert_eq!(
            nav.step(
                Some(live(button::DPAD_DOWN, (0.0, 0.0))),
                Duration::from_millis(610),
                &map
            ),
            vec![Action::Down]
        );
    }

    #[test]
    fn face_buttons_confirm_back_and_can_be_swapped() {
        let mut nav = Nav::new();
        let map = Mapping::default();
        assert!(nav
            .step(Some(live(0, (0.0, 0.0))), Duration::ZERO, &map)
            .is_empty());
        assert_eq!(
            nav.step(
                Some(live(button::SOUTH, (0.0, 0.0))),
                Duration::from_millis(10),
                &map
            ),
            vec![Action::Confirm]
        );
        assert!(nav
            .step(
                Some(live(button::SOUTH, (0.0, 0.0))),
                Duration::from_millis(20),
                &map
            )
            .is_empty());
        assert_eq!(
            nav.step(
                Some(live(button::SOUTH | button::EAST, (0.0, 0.0))),
                Duration::from_millis(30),
                &map
            ),
            vec![Action::Back]
        );

        let mut swapped = Nav::new();
        let swapped_map = Mapping {
            swap_face_buttons: true,
            ..Mapping::default()
        };
        assert!(swapped
            .step(Some(live(0, (0.0, 0.0))), Duration::ZERO, &swapped_map)
            .is_empty());
        assert_eq!(
            swapped.step(
                Some(live(button::EAST, (0.0, 0.0))),
                Duration::from_millis(10),
                &swapped_map
            ),
            vec![Action::Confirm]
        );
        assert_eq!(
            swapped.step(
                Some(live(button::EAST | button::SOUTH, (0.0, 0.0))),
                Duration::from_millis(20),
                &swapped_map
            ),
            vec![Action::Back]
        );
    }

    #[test]
    fn start_and_shoulders_emit_single_page_actions() {
        let mut nav = Nav::new();
        let map = Mapping::default();
        assert!(nav
            .step(Some(live(0, (0.0, 0.0))), Duration::ZERO, &map)
            .is_empty());
        assert_eq!(
            nav.step(
                Some(live(button::START, (0.0, 0.0))),
                Duration::from_millis(10),
                &map
            ),
            vec![Action::Menu]
        );
        assert_eq!(
            nav.step(Some(live(0, (0.0, 0.0))), Duration::from_millis(20), &map),
            Vec::<Action>::new()
        );
        assert_eq!(
            nav.step(
                Some(live(button::LEFT_SHOULDER, (0.0, 0.0))),
                Duration::from_millis(30),
                &map
            ),
            vec![Action::PreviousPage]
        );
        assert_eq!(
            nav.step(
                Some(live(
                    button::LEFT_SHOULDER | button::RIGHT_SHOULDER,
                    (0.0, 0.0)
                )),
                Duration::from_millis(40),
                &map
            ),
            vec![Action::NextPage]
        );
        assert_eq!(
            nav.step(
                Some(live(button::BACK, (0.0, 0.0))),
                Duration::from_millis(50),
                &map
            ),
            vec![Action::Back]
        );
    }

    #[test]
    fn left_stick_has_press_and_release_hysteresis() {
        let mut nav = Nav::new();
        let map = Mapping::default();
        assert!(nav
            .step(Some(live(0, (0.0, 0.0))), Duration::ZERO, &map)
            .is_empty());
        // Below press threshold: nothing.
        assert!(nav
            .step(Some(live(0, (0.5, 0.0))), Duration::from_millis(10), &map)
            .is_empty());
        // Cross the threshold: one Right.
        assert_eq!(
            nav.step(Some(live(0, (0.6, 0.0))), Duration::from_millis(20), &map),
            vec![Action::Right]
        );
        // Return between release and press thresholds: latch holds.
        assert!(nav
            .step(Some(live(0, (0.4, 0.0))), Duration::from_millis(30), &map)
            .is_empty());
        // Below release: released.
        assert!(nav
            .step(Some(live(0, (0.3, 0.0))), Duration::from_millis(40), &map)
            .is_empty());
        // Pushing Right again starts a new press.
        assert_eq!(
            nav.step(Some(live(0, (0.7, 0.0))), Duration::from_millis(50), &map),
            vec![Action::Right]
        );
        // Up is selected when the vertical axis dominates.
        let mut nav = Nav::new();
        assert!(nav
            .step(Some(live(0, (0.0, 0.0))), Duration::ZERO, &map)
            .is_empty());
        assert_eq!(
            nav.step(Some(live(0, (0.2, -0.8))), Duration::from_millis(10), &map),
            vec![Action::Down]
        );
    }

    #[test]
    fn disconnection_clears_state_and_reconnection_ignores_buttons_already_held() {
        let mut nav = Nav::new();
        let map = Mapping::default();
        assert!(nav
            .step(Some(live(0, (0.0, 0.0))), Duration::ZERO, &map)
            .is_empty());
        assert_eq!(
            nav.step(
                Some(live(button::SOUTH, (0.0, 0.0))),
                Duration::from_millis(10),
                &map
            ),
            vec![Action::Confirm]
        );
        // Signal lost.
        assert!(nav.step(None, Duration::from_millis(20), &map).is_empty());
        // Reconnect while A is still held: no ghost Confirm.
        assert!(nav
            .step(
                Some(live(button::SOUTH, (0.0, 0.0))),
                Duration::from_millis(30),
                &map
            )
            .is_empty());
        // Release and press again works normally.
        assert!(nav
            .step(Some(live(0, (0.0, 0.0))), Duration::from_millis(40), &map)
            .is_empty());
        assert_eq!(
            nav.step(
                Some(live(button::SOUTH, (0.0, 0.0))),
                Duration::from_millis(50),
                &map
            ),
            vec![Action::Confirm]
        );
    }

    #[test]
    fn reset_suppresses_a_button_held_across_a_mapping_swap() {
        let mut nav = Nav::new();
        let normal = Mapping::default();
        let swapped = Mapping {
            swap_face_buttons: true,
            ..Mapping::default()
        };
        assert!(nav
            .step(Some(live(0, (0.0, 0.0))), Duration::ZERO, &normal)
            .is_empty());
        assert_eq!(
            nav.step(
                Some(live(button::SOUTH, (0.0, 0.0))),
                Duration::from_millis(10),
                &normal
            ),
            vec![Action::Confirm]
        );
        // The toggle changed the mapping while A is still held down.
        nav.reset();
        assert!(nav
            .step(
                Some(live(button::SOUTH, (0.0, 0.0))),
                Duration::from_millis(20),
                &swapped
            )
            .is_empty());
        assert!(nav
            .step(
                Some(live(button::SOUTH, (0.0, 0.0))),
                Duration::from_millis(30),
                &swapped
            )
            .is_empty());
        // Release and press again: with swapped buttons A is Back.
        assert!(nav
            .step(
                Some(live(0, (0.0, 0.0))),
                Duration::from_millis(40),
                &swapped
            )
            .is_empty());
        assert_eq!(
            nav.step(
                Some(live(button::SOUTH, (0.0, 0.0))),
                Duration::from_millis(50),
                &swapped
            ),
            vec![Action::Back]
        );
    }

    #[test]
    fn no_focus_directions_start_focus_with_tab() {
        assert_eq!(
            navigation_keys(Action::Down, false),
            vec![(egui::Key::Tab, egui::Modifiers::NONE)]
        );
        assert_eq!(
            navigation_keys(Action::Up, false),
            vec![(egui::Key::Tab, egui::Modifiers::SHIFT)]
        );
        assert_eq!(
            navigation_keys(Action::Down, true),
            vec![(egui::Key::ArrowDown, egui::Modifiers::NONE)]
        );
        assert_eq!(
            navigation_keys(Action::Right, true),
            vec![(egui::Key::ArrowRight, egui::Modifiers::NONE)]
        );
        assert_eq!(
            navigation_keys(Action::Confirm, true),
            vec![(egui::Key::Enter, egui::Modifiers::NONE)]
        );
        assert_eq!(
            navigation_keys(Action::Back, true),
            vec![(egui::Key::Escape, egui::Modifiers::NONE)]
        );
        assert!(navigation_keys(Action::Menu, true).is_empty());
        assert!(navigation_keys(Action::NextPage, false).is_empty());
    }
}
