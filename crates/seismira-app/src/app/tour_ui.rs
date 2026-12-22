//! First-use tour (2026-11-30, roadmap item "short first-use tour").
//!
//! Appears by itself once, on the first launch (saved setting `tour_done`), and
//! afterwards from Help → Short tour. In each step the relevant part of the
//! interface is highlighted with a steady frame (no animation: independent of
//! "Reduce motion" and needs no extra redraws), with an explanation card next
//! to it. The texts are in the translation file (`tour-*`).

use super::SeismiraApp;
use eframe::egui::{self, Align2, Rect, Stroke, vec2};

/// Part of the interface to highlight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Map,
    Right,
    Bottom,
    Left,
    Menu,
}

/// Steps: (translation key prefix, target).
pub(super) const STEPS: [(&str, Target); 6] = [
    ("tour-map", Target::Map),
    ("tour-settings", Target::Right),
    ("tour-start", Target::Right),
    ("tour-timeline", Target::Bottom),
    ("tour-notes", Target::Left),
    ("tour-menus", Target::Menu),
];

/// Rectangles of the main parts drawn in this frame.
#[derive(Clone, Copy, Debug)]
pub(super) struct Rects {
    pub menu: Rect,
    pub bottom: Rect,
    pub right: Rect,
    pub left: Rect,
    pub map: Rect,
}

impl Rects {
    /// The parts are filled in during this frame.
    pub fn empty() -> Self {
        Self {
            menu: Rect::NOTHING,
            bottom: Rect::NOTHING,
            right: Rect::NOTHING,
            left: Rect::NOTHING,
            map: Rect::NOTHING,
        }
    }
    fn get(&self, t: Target) -> Rect {
        match t {
            Target::Map => self.map,
            Target::Right => self.right,
            Target::Bottom => self.bottom,
            Target::Left => self.left,
            Target::Menu => self.menu,
        }
    }
}

/// Position of the card: next to the target, over the map.
fn card_anchor(t: Target, r: &Rects) -> (Align2, egui::Pos2) {
    let gap = 16.0;
    match t {
        Target::Map => (Align2::CENTER_CENTER, r.map.center()),
        Target::Right => (
            Align2::RIGHT_TOP,
            egui::pos2(r.right.left() - gap, r.right.top() + 60.0),
        ),
        Target::Bottom => (
            Align2::CENTER_BOTTOM,
            egui::pos2(r.map.center().x, r.bottom.top() - gap),
        ),
        Target::Left => (
            Align2::LEFT_TOP,
            egui::pos2(r.left.right() + gap, r.left.top() + 60.0),
        ),
        Target::Menu => (
            Align2::LEFT_TOP,
            egui::pos2(r.map.left() + gap, r.menu.bottom() + gap),
        ),
    }
}

impl SeismiraApp {
    /// Starts the tour (Help menu or first launch).
    pub(super) fn tour_open(&mut self) {
        self.tour_step = Some(0);
    }

    /// If the tour is open, the highlight frame and the explanation card.
    pub(super) fn tour_ui(&mut self, ctx: &egui::Context, rects: &Rects) {
        let Some(step) = self.tour_step else {
            return;
        };
        let step = step.min(STEPS.len() - 1);
        let (key, target) = STEPS[step];
        let lang = self.lang;

        // Highlight: a thick frame just inside the target (in the foreground
        // layer).
        let accent = ctx.global_style().visuals.selection.bg_fill;
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("tour-highlight"),
        ));
        painter.rect_stroke(
            rects.get(target).shrink(3.0),
            6.0,
            Stroke::new(3.0, accent),
            egui::StrokeKind::Inside,
        );

        let (pivot, pos) = card_anchor(target, rects);
        let mut next = Some(step);
        let mut open = true;
        let title = lang.t_args(
            "tour-title",
            &[
                ("n", (step + 1).to_string()),
                ("total", STEPS.len().to_string()),
            ],
        );
        egui::Window::new(title)
            .id(egui::Id::unique("tour-card"))
            .open(&mut open)
            .pivot(pivot)
            .fixed_pos(pos)
            .resizable(false)
            .collapsible(false)
            .default_width(360.0)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_max_width(360.0);
                ui.label(egui::RichText::new(lang.t(&format!("{key}-head"))).strong());
                ui.add_space(2.0);
                ui.label(lang.t(&format!("{key}-body")));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(lang.t("tour-skip")).clicked() {
                        next = None;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let last = step + 1 == STEPS.len();
                        let label = if last {
                            lang.t("tour-done")
                        } else {
                            lang.t("tour-next")
                        };
                        let b = ui.add(egui::Button::new(label).min_size(vec2(72.0, 0.0)));
                        if b.clicked() {
                            next = if last { None } else { Some(step + 1) };
                        }
                        if step > 0 && ui.button(lang.t("tour-back")).clicked() {
                            next = Some(step - 1);
                        }
                    });
                });
            });
        if !open {
            next = None;
        }
        if next.is_none() {
            self.tour_done = true;
        }
        self.tour_step = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Lang;

    /// The title and the text of each step are in the translation file in both
    /// languages.
    #[test]
    fn tur_metinleri_var() {
        for lang in Lang::ALL {
            for (key, _) in STEPS {
                for part in ["head", "body"] {
                    let k = format!("{key}-{part}");
                    let s = lang.t(&k);
                    assert!(!s.is_empty() && !s.starts_with('⟨'), "{lang:?} {k}");
                }
            }
        }
    }
}
