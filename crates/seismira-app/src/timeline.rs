//! Timeline: simulation clock, play/pause, seeking, speeds (CLAUDE.md Section
//! 10).

use eframe::egui::{self, Key, Modifiers, RichText};

use crate::i18n::Lang;

/// Playback speeds (simulation seconds / wall seconds). Up to 3600x, because a
/// tsunami lasts for hours.
pub const SPEEDS: [f64; 5] = [1.0, 10.0, 60.0, 600.0, 3600.0];

/// Step of ⏪ / ⏩ and ← / → (s); [`BIG_STEP`] with Shift.
const STEP: f64 = 10.0;
const BIG_STEP: f64 = 60.0;

/// Longest wall time to advance in a single frame (s). The simulation must not
/// jump if the window freezes for a while.
const MAX_FRAME_DT: f64 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clock {
    /// Simulation time (s, from the origin time).
    pub t: f64,
    pub playing: bool,
    /// Index in [`SPEEDS`].
    pub speed: usize,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            t: 0.0,
            playing: false,
            speed: 0,
        }
    }
}

impl Clock {
    /// Steps in time (seeking); stays within [0, end].
    pub fn seek_by(&mut self, delta: f64, end: f64) {
        self.t = (self.t + delta).clamp(0.0, end.max(0.0));
    }

    fn toggle_play(&mut self, end: f64) {
        if !self.playing && self.t >= end {
            self.t = 0.0; // at the end, play from the start
        }
        self.playing = !self.playing;
    }

    /// Advances by the elapsed wall clock time `dt`; stops at the end.
    pub fn advance(&mut self, dt: f64, end: f64) {
        if !self.playing {
            return;
        }
        self.t += dt.clamp(0.0, MAX_FRAME_DT) * SPEEDS[self.speed];
        if self.t >= end {
            self.t = end;
            self.playing = false;
        }
    }
}

/// "1:02:03" or "02:03".
pub fn format_hms(t: f64) -> String {
    let s = t.max(0.0).floor() as u64;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// `next_event`: time of the first notification after the current moment (for
/// ⏭); covers everything in the notification feed (computed by the caller).
pub fn ui(
    ui: &mut egui::Ui,
    lang: Lang,
    clock: &mut Clock,
    sim_end: Option<f64>,
    next_event: Option<f64>,
) {
    let t = |k| lang.t(k);
    let end = sim_end.unwrap_or(0.0);
    // Keyboard: when no text box has focus. Consumed before the slider so that
    // a focused slider does not process the same key a second time.
    if sim_end.is_some() && !ui.ctx().egui_wants_keyboard_input() {
        ui.input_mut(|i| {
            for (key, sign) in [(Key::ArrowLeft, -1.0), (Key::ArrowRight, 1.0)] {
                if i.consume_key(Modifiers::SHIFT, key) {
                    clock.seek_by(sign * BIG_STEP, end);
                } else if i.consume_key(Modifiers::NONE, key) {
                    clock.seek_by(sign * STEP, end);
                }
            }
            if i.consume_key(Modifiers::NONE, Key::Space) {
                clock.toggle_play(end);
            }
            if i.consume_key(Modifiers::NONE, Key::Home) {
                clock.t = 0.0;
            }
            if i.consume_key(Modifiers::NONE, Key::End) {
                clock.t = end;
                clock.playing = false;
            }
            // 1–5: speeds (the same order as the buttons on the timeline).
            for (k, key) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5]
                .into_iter()
                .enumerate()
            {
                if k < SPEEDS.len() && i.consume_key(Modifiers::NONE, key) {
                    clock.speed = k;
                }
            }
        });
    }

    ui.add_enabled_ui(sim_end.is_some(), |ui| {
        ui.horizontal(|ui| {
            if ui.button("⏮").on_hover_text(t("restart")).clicked() {
                clock.t = 0.0;
            }
            if ui.button("⏪").on_hover_text(t("step-back")).clicked() {
                clock.seek_by(-STEP, end);
            }
            let (icon, tip) = if clock.playing {
                ("⏸", t("pause"))
            } else {
                ("▶", t("play"))
            };
            if ui.button(icon).on_hover_text(tip).clicked() {
                clock.toggle_play(end);
            }
            if ui.button("⏩").on_hover_text(t("step-forward")).clicked() {
                clock.seek_by(STEP, end);
            }
            let next = next_event;
            if ui
                .add_enabled(next.is_some(), egui::Button::new("⏭"))
                .on_hover_text(t("next-event"))
                .clicked()
                && let Some(n) = next
            {
                clock.t = n;
            }

            let label = lang.t_args("time-elapsed", &[("t", format_hms(clock.t))]);
            ui.label(RichText::new(label).monospace());

            // Speed selection on the right, the slider takes the width in
            // between.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for i in (0..SPEEDS.len()).rev() {
                    ui.selectable_value(&mut clock.speed, i, format!("{}x", SPEEDS[i]));
                }
                ui.label(RichText::new(t("speed")).weak());
                ui.spacing_mut().slider_width = (ui.available_width() - 16.0).max(60.0);
                let slider = egui::Slider::new(&mut clock.t, 0.0..=end.max(1.0)).show_value(false);
                if ui.add(slider).dragged() {
                    clock.playing = false;
                }
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_format() {
        assert_eq!(format_hms(0.0), "00:00");
        assert_eq!(format_hms(125.9), "02:05");
        assert_eq!(format_hms(3723.0), "1:02:03");
    }

    #[test]
    fn seeking_stays_within_bounds() {
        let mut c = Clock::default();
        c.seek_by(-10.0, 100.0);
        assert_eq!(c.t, 0.0);
        c.seek_by(95.0, 100.0);
        c.seek_by(10.0, 100.0);
        assert_eq!(c.t, 100.0);
        // Play at the end: starts from the beginning.
        c.toggle_play(100.0);
        assert!(c.playing && c.t == 0.0);
    }

    #[test]
    fn clock_advances_and_stops_at_end() {
        let mut c = Clock {
            t: 0.0,
            playing: true,
            speed: 2, // 60x
        };
        c.advance(0.05, 100.0);
        assert!((c.t - 3.0).abs() < 1e-9);
        // Long frame: at most 0.1 s of wall time counts.
        c.advance(5.0, 100.0);
        assert!((c.t - 9.0).abs() < 1e-9);
        c.speed = 4;
        c.advance(0.1, 100.0);
        assert_eq!(c.t, 100.0);
        assert!(!c.playing);
        // Does not advance while paused.
        c.t = 10.0;
        c.advance(0.1, 100.0);
        assert_eq!(c.t, 10.0);
    }
}
