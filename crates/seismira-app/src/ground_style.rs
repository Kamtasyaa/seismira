//! Ground failure (liquefaction, landslide) squares and their legend (Section
//! 2.6, docs/arayuz.md on red squares).
//!
//! Each risky box of ~25 km is shown with a hollow, thick red frame; the city
//! boxes beneath stay visible. Both kinds use the same frame and the letter in
//! the corner tells them apart (colour is not the only carrier of information,
//! Section 3). The frame blinks softly at ≤ 1 Hz; steady with "Reduce motion".

use crate::i18n::Lang;
use eframe::egui::{self, Color32, FontId, Painter, Rect, Stroke, StrokeKind, vec2};

/// Frame colour.
pub const RED: Color32 = Color32::from_rgb(0xFF, 0x1A, 0x1A);
/// Frame width (pixels); there is a dark contrast line beneath it.
const WIDTH: f32 = 3.0;
/// Squares with a side below this (pixels) are enlarged so that they do not
/// turn into dots.
const MIN_SIDE: f32 = 14.0;

/// Opacity of the blinking (`wall`: wall clock, s): a cosine between 35% and
/// 100%, 1 Hz; steady with "Reduce motion".
pub fn pulse(wall: f64, reduce_motion: bool) -> f32 {
    if reduce_motion {
        1.0
    } else {
        (0.675 + 0.325 * (std::f64::consts::TAU * wall).cos()) as f32
    }
}

/// Full blinking (tsunami coasts; user decision 2026-11-25: on/off instead of a
/// soft transition): 1 Hz, fully visible in the first 60% of the period and off
/// for the rest (the visible part is long so that the colour can be read).
/// Steady with "Reduce motion". Returns: (opacity, s until the next switch).
pub fn blink(wall: f64, reduce_motion: bool) -> (f32, f64) {
    const ON: f64 = 0.6;
    if reduce_motion {
        return (1.0, f64::INFINITY);
    }
    let ph = wall.rem_euclid(1.0);
    if ph < ON {
        (1.0, ON - ph)
    } else {
        (0.0, 1.0 - ph)
    }
}

/// A single square: `r` screen rectangle, `alpha` opacity, `letter` letter of
/// the kind, `right`: the letter is in the top right corner (so that two kinds
/// in the same box do not overlap).
pub fn draw_box(painter: &Painter, r: Rect, alpha: f32, letter: &str, right: bool) {
    let r = if r.width() < MIN_SIDE {
        Rect::from_center_size(r.center(), vec2(MIN_SIDE, MIN_SIDE))
    } else {
        r
    };
    painter.rect_stroke(
        r,
        0.0,
        Stroke::new(
            WIDTH + 2.0,
            Color32::from_black_alpha((140.0 * alpha) as u8),
        ),
        StrokeKind::Middle,
    );
    painter.rect_stroke(
        r,
        0.0,
        Stroke::new(WIDTH, RED.gamma_multiply(alpha)),
        StrokeKind::Middle,
    );
    // Letter: a small label with a red background in the top corner.
    if r.width() >= 2.0 * MIN_SIDE {
        let font = FontId::proportional(11.0);
        let galley = painter.layout_no_wrap(letter.to_owned(), font, Color32::WHITE);
        let pad = vec2(3.0, 1.0);
        let size = galley.size() + 2.0 * pad;
        let tag = if right {
            Rect::from_min_size(r.right_top() - vec2(size.x, 0.0), size)
        } else {
            Rect::from_min_size(r.left_top(), size)
        };
        painter.rect_filled(tag, 0.0, RED.gamma_multiply(alpha));
        painter.galley(tag.min + pad, galley, Color32::WHITE);
    }
}

/// Legend: above the Shindo legend, at the bottom right. `kinds`: (letter,
/// name) pairs of the kinds shown.
pub fn draw_legend(ui: &egui::Ui, rect: Rect, lang: Lang, kinds: &[(String, String)]) {
    if kinds.is_empty() {
        return;
    }
    let painter = ui.painter_at(rect);
    // Height of the Shindo legend (city_layer::draw_legend): box + title +
    // model limit note + margins.
    let below = 12.0 + crate::shindo_style::BOX_SIZE.y + 18.0 + 22.0 + 14.0;
    let font = FontId::proportional(12.0);
    let rows: Vec<String> = kinds
        .iter()
        .map(|(l, name)| format!("{l}  {name}"))
        .collect();
    let note = lang.t_args(
        "ground-legend-note",
        &[("km", lang.num(crate::compute::BOX_KM, 0))],
    );
    let icon = 14.0;
    let max_w = (rect.width() - icon - 44.0).clamp(120.0, 440.0);
    let galleys: Vec<_> = rows
        .iter()
        .chain(std::iter::once(&note))
        .enumerate()
        .map(|(k, t)| {
            let c = if k < rows.len() {
                ui.visuals().text_color()
            } else {
                ui.visuals().weak_text_color()
            };
            // The long note wraps when the map is narrow.
            painter.layout(t.clone(), font.clone(), c, max_w)
        })
        .collect();
    let line_h = |g: &egui::Galley| g.size().y + 2.0;
    let width = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max) + icon + 8.0;
    let height: f32 = galleys.iter().map(|g| line_h(g)).sum();
    let bottom_right = rect.right_bottom() - vec2(12.0, below);
    let bg = Rect::from_min_max(
        bottom_right - vec2(width + 12.0, height + 10.0),
        bottom_right,
    );
    painter.rect_filled(bg, 4.0, crate::theme::box_bg(0.85));
    let mut y = bg.top() + 5.0;
    for (k, g) in galleys.into_iter().enumerate() {
        let x = bg.left() + 6.0;
        if k < rows.len() {
            let sq = Rect::from_min_size(egui::pos2(x, y + 2.0), vec2(icon, icon - 2.0));
            painter.rect_stroke(sq, 0.0, Stroke::new(2.0, RED), StrokeKind::Inside);
        }
        let dy = line_h(&g);
        painter.galley(egui::pos2(x + icon + 6.0, y), g, crate::theme::box_text());
        y += dy;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_blinking() {
        assert_eq!(blink(10.1, false).0, 1.0);
        assert_eq!(blink(10.7, false).0, 0.0);
        assert!((blink(10.1, false).1 - 0.5).abs() < 1e-9);
        assert_eq!(blink(10.7, true), (1.0, f64::INFINITY));
    }

    #[test]
    fn blinking_limits() {
        assert_eq!(pulse(123.4, true), 1.0);
        for k in 0..100 {
            let p = pulse(f64::from(k) * 0.013, false);
            assert!((0.349..=1.0).contains(&p), "{p}");
        }
        // 1 Hz: the same value one second later.
        assert!((pulse(0.3, false) - pulse(1.3, false)).abs() < 1e-5);
    }
}
