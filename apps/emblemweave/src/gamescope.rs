//! Gamescope guidance without changing the session.
//!
//! Steam Gaming Mode already runs the whole session inside Gamescope, so
//! wrapping a game or the launcher with another Gamescope there would nest two
//! compositors (extra latency, scaling conflicts and sometimes a black window).
//! On a desktop session a single nested Gamescope can be useful, but only if
//! the `gamescope` command is installed. This module only reports the
//! situation and, when appropriate, prints a copyable launch option. It never
//! starts Gamescope, edits a Steam shortcut or changes VRR, refresh rate or
//! fullscreen settings on its own.

use crate::device::DeviceProfile;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Advice {
    /// Steam Gaming Mode: Gamescope already owns the session.
    InGamingMode,
    /// A Gamescope session is already present (for example a nested desktop
    /// Gamescope session). A second wrapper is not suggested.
    AlreadyInSession,
    /// Desktop session and the gamescope command is available.
    Available { command: String, note: String },
    /// Desktop session without the gamescope command.
    Missing,
}

impl Advice {
    pub fn title(&self) -> &'static str {
        match self {
            Advice::InGamingMode => "Gamescope is handling this Gaming Mode session",
            Advice::AlreadyInSession => "A Gamescope session is already active",
            Advice::Available { .. } => "Optional desktop Gamescope launch option",
            Advice::Missing => "Gamescope is not installed",
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Advice::InGamingMode => "Steam Gaming Mode already runs inside Gamescope. Do not add a Gamescope wrapper to the shortcut here; choose resolution scaling and the frame limit in the game or launcher settings instead.".into(),
            Advice::AlreadyInSession => "The environment already reports a Gamescope session, so a second nested Gamescope wrapper is not recommended. Launch the game directly in this session.".into(),
            Advice::Available { note, .. } => note.clone(),
            Advice::Missing => "No gamescope command was found on PATH. Steam Gaming Mode does not need one (it is built into the session); desktop users who want nested Gamescope can install it with their distribution's normal user-approved method. EmblemWeave does not install or require it.".into(),
        }
    }

    pub fn command(&self) -> Option<&str> {
        match self {
            Advice::Available { command, .. } => Some(command.as_str()),
            _ => None,
        }
    }
}

fn command_for(profile: &DeviceProfile) -> String {
    let mut args: Vec<String> = vec!["gamescope".into()];
    let mut resolution = profile.display_resolution;
    if resolution.is_none() && profile.is_steam_deck {
        // Steam Deck LCD and OLED panels are both 1280 × 800 even if the DRM
        // connector mode was not readable.
        resolution = Some((1280, 800));
    }
    if let Some((w, h)) = resolution {
        args.push(format!("-W {w}"));
        args.push(format!("-H {h}"));
    }
    if let Some(hz) = profile.panel_refresh_hz() {
        args.push(format!("-r {hz}"));
    }
    args.push("-- %command%".into());
    args.join(" ")
}

/// Decide what to show for the current session. Pure over `DeviceProfile`, so
/// Gaming Mode, a nested desktop session and a missing binary are all testable
/// without a Steam Deck.
pub fn advice(profile: &DeviceProfile) -> Advice {
    if profile.gaming_mode {
        return Advice::InGamingMode;
    }
    if profile.gamescope_session {
        return Advice::AlreadyInSession;
    }
    if !profile.gamescope_installed {
        return Advice::Missing;
    }
    let command = command_for(profile);
    let mut note = String::from(
        "Desktop session only. Paste this as the game's (or launcher's) Steam launch option, or run it from a terminal before the executable. ",
    );
    if profile.display_resolution.is_none() && !profile.is_steam_deck {
        note.push_str("No active DRM mode was detected, so the window size is left to Gamescope's default; add -W and -H if you want a fixed size. ");
    }
    if profile.panel_refresh_hz().is_none() {
        note.push_str("No panel refresh was assumed; add -r 60 (or your panel's rate) to set a Gamescope refresh ceiling. ");
    }
    note.push_str("VRR, HDR and fullscreen flags are left at your defaults and are never forced by EmblemWeave.");
    Advice::Available { command, note }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::DeckModel;

    fn deck(model: DeckModel) -> DeviceProfile {
        let mut p = DeviceProfile::default();
        p.is_steam_deck = true;
        p.is_handheld = true;
        p.deck_model = Some(model);
        p
    }

    #[test]
    fn gaming_mode_never_suggests_a_nested_wrapper() {
        let mut p = deck(DeckModel::Lcd);
        p.gaming_mode = true;
        p.gamescope_installed = true;
        p.display_resolution = Some((1280, 800));
        let a = advice(&p);
        assert_eq!(a, Advice::InGamingMode);
        assert!(a.command().is_none());
        assert!(a.detail().contains("Do not add a Gamescope wrapper"));
    }

    #[test]
    fn existing_gamescope_session_is_not_wrapped_again() {
        let mut p = DeviceProfile::default();
        p.gamescope_session = true;
        p.gamescope_installed = true;
        assert_eq!(advice(&p), Advice::AlreadyInSession);
    }

    #[test]
    fn missing_gamescope_is_reported_without_requiring_it() {
        let p = DeviceProfile::default();
        assert_eq!(advice(&p), Advice::Missing);
        assert!(advice(&p).detail().contains("does not install or require"));
    }

    #[test]
    fn deck_desktop_offer_uses_detected_panel_size_and_refresh() {
        let mut p = deck(DeckModel::Lcd);
        p.gamescope_installed = true;
        p.display_resolution = Some((1280, 800));
        let a = advice(&p);
        assert_eq!(
            a.command(),
            Some("gamescope -W 1280 -H 800 -r 60 -- %command%")
        );
        let mut oled = deck(DeckModel::Oled);
        oled.gamescope_installed = true;
        // Even without a readable DRM mode the Deck panel is known to be 1280 × 800.
        assert_eq!(
            advice(&oled).command(),
            Some("gamescope -W 1280 -H 800 -r 90 -- %command%")
        );
    }

    #[test]
    fn desktop_offer_uses_detected_mode_and_does_not_invent_refresh() {
        let mut p = DeviceProfile::default();
        p.gamescope_installed = true;
        p.display_resolution = Some((1920, 1080));
        p.desktop = crate::device::DesktopEnv::KdePlasma;
        let a = advice(&p);
        assert_eq!(a.command(), Some("gamescope -W 1920 -H 1080 -- %command%"));
        let note = a.detail();
        assert!(note.contains("add -r 60"));
        assert!(note.contains("never forced"));
    }
}
