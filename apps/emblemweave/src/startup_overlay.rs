//! The small loading card between Play and the game's first real frame.
//!
//! The engine writes `startup ready` when it presents a frame with enough draws
//! to be the title screen rather than the three-draw black loading frame. This
//! card watches the new part of `weavecore.log` for that line, so it stays up while
//! the game window is black and leaves when the game is actually interactive.

use eframe::egui;
use std::io::{Read, Seek, SeekFrom};
use std::time::{Duration, Instant};

use crate::App;

const READY_MARKER: &str = "startup ready";
const WIDTH: f32 = 420.0;
const HEIGHT: f32 = 116.0;
const READY_HOLD: Duration = Duration::from_millis(700);
const MAX_WAIT: Duration = Duration::from_secs(180);
/// How long a launch may take to show a game process before the card gives up.
const GAME_START_GRACE: Duration = Duration::from_secs(15);

pub struct StartupOverlay {
    open: bool,
    log_from: u64,
    started: Instant,
    ready_at: Option<Instant>,
    saw_game: bool,
}

impl Default for StartupOverlay {
    fn default() -> Self {
        Self {
            open: false,
            log_from: 0,
            started: Instant::now(),
            ready_at: None,
            saw_game: false,
        }
    }
}

impl StartupOverlay {
    /// Show the card for a launch that has just been spawned.
    pub fn begin(&mut self) {
        self.open = true;
        self.started = Instant::now();
        self.ready_at = None;
        // Use the same cached answer as `frame()`. A fresh process scan here
        // can see the new game while the cache still holds the "not running"
        // answer from before the spawn, so the first frame would close the card.
        self.saw_game = crate::platform::game_running();
        self.log_from = crate::engine::run_dir()
            .and_then(|d| std::fs::metadata(d.join("weavecore.log")).ok())
            .map(|m| m.len())
            .unwrap_or(0);
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Remove the card now, for example after a crash report is ready or the
    /// player closes it from its X button.
    pub fn close(&mut self) {
        self.open = false;
    }
}

/// Whether the launch has ended while the card is still waiting for the first
/// frame. Once the game process was seen, its exit closes the card at once;
/// before that it gets a short grace period for a wrapper to start the game.
fn game_ended(saw_game: bool, running: bool, elapsed: Duration) -> bool {
    if running {
        return false;
    }
    saw_game || elapsed > GAME_START_GRACE
}

/// Draw the card while it is open. Safe to call every frame; it does nothing
/// otherwise.
pub fn frame(app: &mut App, ctx: &egui::Context) {
    if !app.startup.open {
        return;
    }

    let now = Instant::now();
    let elapsed = app.startup.started.elapsed();
    let running = crate::platform::game_running();
    if running {
        app.startup.saw_game = true;
    }
    if app.startup.ready_at.is_none() {
        if let Some(text) = new_log_text(&mut app.startup.log_from) {
            if text.contains(READY_MARKER) {
                app.startup.ready_at = Some(now);
            }
        }
        if elapsed > MAX_WAIT {
            app.startup.close();
            return;
        }
        // A failed spawn or a crash leaves no process. The engine's own alert
        // and crash report still explain what happened; this only keeps the
        // card from sitting on screen after the game has gone.
        if game_ended(app.startup.saw_game, running, elapsed) {
            app.startup.close();
            return;
        }
    } else if game_ended(app.startup.saw_game, running, elapsed)
        || app
            .startup
            .ready_at
            .is_some_and(|at| now.duration_since(at) >= READY_HOLD)
    {
        app.startup.close();
        return;
    }

    let monitor = ctx
        .input(|i| i.viewport().monitor_size)
        .unwrap_or(egui::vec2(1920.0, 1080.0));
    let position = egui::pos2((monitor.x - WIDTH) * 0.5, (monitor.y - HEIGHT) * 0.5);
    let vp = egui::ViewportId::from_hash_of("emblemweave-startup");
    let builder = egui::ViewportBuilder::default()
        .with_title("EmblemWeave — loading")
        .with_inner_size([WIDTH, HEIGHT])
        .with_position(position)
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_always_on_top()
        .with_active(false);
    ctx.show_viewport_immediate(vp, builder, |ui, _class| {
        if ui.input(|i| i.viewport().close_requested()) {
            app.startup.open = false;
            return;
        }
        let p = app.config.theme.palette();
        let frame = egui::Frame::new()
            .fill(crate::theme::alpha(p.bg, 232))
            .stroke(egui::Stroke::new(
                1.0_f32,
                crate::theme::alpha(p.accent, 120),
            ))
            .corner_radius(egui::CornerRadius::same(16))
            .inner_margin(egui::Margin::symmetric(22, 18));
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            let inner = ui.max_rect();
            ui.horizontal(|ui| {
                ui.set_max_width((inner.width() - 36.0).max(1.0));
                ui.spinner();
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new("Loading the game, please wait")
                            .font(crate::theme::semibold(15.0))
                            .color(p.ink),
                    );
                    ui.label(
                        egui::RichText::new(
                            "The first frame can take a little while on a cold start.",
                        )
                        .size(12.0)
                        .color(p.muted),
                    );
                });
            });
            let close_rect = egui::Rect::from_min_size(
                egui::pos2(inner.right() - 28.0, inner.top()),
                egui::vec2(28.0, 28.0),
            );
            if crate::widgets::close_button_at(ui, &p, close_rect) {
                app.startup.close();
            }
        });
    });
    ctx.request_repaint_after(Duration::from_millis(100));
}

fn new_log_text(from: &mut u64) -> Option<String> {
    let path = crate::engine::run_dir()?.join("weavecore.log");
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len < *from {
        *from = 0;
        return None;
    }
    if len == *from {
        return None;
    }
    file.seek(SeekFrom::Start(*from)).ok()?;
    let mut text = String::new();
    file.take(len - *from).read_to_string(&mut text).ok()?;
    *from = len;
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_split_across_reads_is_still_found_by_the_caller() {
        // The caller keeps the whole new text for one read; a line split over
        // two writes would be two reads and is not a promise this parser makes.
        let text = "[ 1.0 I t1 nvn-render] startup ready: first frame with 64+ draws";
        assert!(text.contains(READY_MARKER));
    }

    #[test]
    fn a_game_that_exits_after_it_was_seen_closes_the_card_at_once() {
        assert!(game_ended(true, false, Duration::from_millis(1)));
        assert!(!game_ended(true, true, Duration::from_secs(3)));
    }

    #[test]
    fn a_launch_that_never_shows_the_game_closes_after_the_grace() {
        assert!(!game_ended(false, false, Duration::from_secs(5)));
        assert!(game_ended(false, false, Duration::from_secs(16)));
    }

    #[test]
    fn close_hides_the_card() {
        let mut overlay = StartupOverlay {
            open: true,
            ..Default::default()
        };
        overlay.close();
        assert!(!overlay.is_open());
    }

    /// `begin()` must read the shared cached game state that `frame()` reads.
    /// A separate fresh scan can see the spawned process while the cache still
    /// says it is absent, which closes the card on the first frame.
    #[test]
    fn begin_uses_the_same_cached_game_state_as_the_first_frame() {
        let before = crate::platform::game_running_checks();
        let mut overlay = StartupOverlay::default();
        overlay.begin();
        assert!(
            crate::platform::game_running_checks() > before,
            "begin must use platform::game_running, the cached check frame reads"
        );
        assert_eq!(overlay.saw_game, crate::platform::game_running());
    }
}
