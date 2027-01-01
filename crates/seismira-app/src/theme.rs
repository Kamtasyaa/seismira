//! Theme: dark (default; plain colours that bring the map forward) and light
//! (user request 2026-11-27; View → Theme, for the session: dark at every
//! launch), or the desktop's own setting (2026-12-22; this choice is
//! remembered).
//!
//! The map and the drawings on it use the functions here instead of fixed
//! colours ([`map_bg`], [`map_land`], [`box_bg`], [`box_text`], [`map_ink`],
//! [`readable`] …); the selected theme is a single process-wide value.

use eframe::egui::{self, Color32, Theme};
use std::sync::atomic::{AtomicBool, Ordering};

static LIGHT: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Dark,
    Light,
    /// Follows the light / dark setting of the operating system.
    System,
}

impl Mode {
    pub fn from_code(s: &str) -> Option<Mode> {
        match s {
            "dark" => Some(Mode::Dark),
            "light" => Some(Mode::Light),
            "system" => Some(Mode::System),
            _ => None,
        }
    }
}

fn light() -> bool {
    LIGHT.load(Ordering::Relaxed)
}

/// Map background (ocean). Dark: the panels are slightly lighter so that the
/// map is the darkest and largest surface. Light: a light blue similar to OSM.
pub fn map_bg() -> Color32 {
    if light() {
        Color32::from_rgb(0xB8, 0xD4, 0xE3)
    } else {
        Color32::from_rgb(0x0B, 0x0E, 0x13)
    }
}

/// Land on the map (also for the contrast of the box edge).
pub fn map_land() -> Color32 {
    if light() {
        Color32::from_rgb(0xF2, 0xEF, 0xE9)
    } else {
        Color32::from_rgb(0x1F, 0x26, 0x31)
    }
}

/// Tsunami wave at sea: crest and trough (also different in brightness, so
/// that the hue is not the only carrier of information). Kept away from the JMA
/// warning colours and the Shindo scale.
pub fn wave_colors() -> [Color32; 2] {
    if light() {
        [
            Color32::from_rgb(0x0B, 0x4F, 0x8C),
            Color32::from_rgb(0xFF, 0xFF, 0xFF),
        ]
    } else {
        [
            Color32::from_rgb(0x9A, 0xF0, 0xFF),
            Color32::from_rgb(0x1E, 0x4F, 0xC8),
        ]
    }
}

/// Country and province borders.
pub fn admin0() -> Color32 {
    if light() {
        Color32::from_rgb(0x8C, 0x86, 0x80)
    } else {
        Color32::from_rgb(0x55, 0x61, 0x73)
    }
}

pub fn admin1() -> Color32 {
    if light() {
        Color32::from_rgb(0xC4, 0xBE, 0xB6)
    } else {
        Color32::from_rgb(0x33, 0x3D, 0x4B)
    }
}

/// Rivers (hairline on the land): closer to the land than the sea is, so that
/// they stay behind the borders.
pub fn map_river() -> Color32 {
    if light() {
        Color32::from_rgb(0xBF, 0xD6, 0xE1)
    } else {
        Color32::from_rgb(0x12, 0x1A, 0x26)
    }
}

/// Background of the boxes on the map (legend, tooltip); `alpha` 0–1 opacity.
pub fn box_bg(alpha: f32) -> Color32 {
    if light() {
        Color32::from_rgb(0xFF, 0xFF, 0xFF).gamma_multiply(alpha)
    } else {
        Color32::from_rgb(0x0B, 0x0E, 0x13).gamma_multiply(alpha)
    }
}

/// Text on [`box_bg`].
pub fn box_text() -> Color32 {
    if light() {
        Color32::from_gray(25)
    } else {
        Color32::WHITE
    }
}

/// Neutral line / point drawn directly on the map (fault, trace, warning
/// limit): white in the dark theme, almost black in the light one; `alpha` 0–1.
pub fn map_ink(alpha: f32) -> Color32 {
    if light() {
        Color32::from_gray(30).gamma_multiply(alpha)
    } else {
        Color32::WHITE.gamma_multiply(alpha)
    }
}

/// Border and blinking fill of a province covered by the early warning (`pulse`
/// 0–1). White in the dark theme; in the light theme, because white / dark grey
/// could not be read on light land (user, 2026-11-27), a blue-violet tone and a
/// denser fill.
pub fn warning_edge() -> Color32 {
    if light() {
        Color32::from_rgb(0x3F, 0x3D, 0xB8)
    } else {
        Color32::WHITE
    }
}

pub fn warning_fill(pulse: f32) -> Color32 {
    if light() {
        Color32::from_rgb(0x3F, 0x3D, 0xB8).gamma_multiply(0.10 + 0.22 * pulse)
    } else {
        Color32::WHITE.gamma_multiply(0.04 + 0.10 * pulse)
    }
}

/// Distance limit of the model (dashed line).
pub fn model_limit() -> Color32 {
    if light() {
        Color32::from_rgba_premultiplied(70, 70, 80, 210)
    } else {
        Color32::from_rgba_premultiplied(150, 150, 160, 170)
    }
}

/// Halo beneath the border lines.
pub fn halo() -> Color32 {
    if light() {
        Color32::from_rgba_premultiplied(255, 255, 255, 200)
    } else {
        Color32::from_rgba_premultiplied(0, 0, 0, 190)
    }
}

/// Halo around the city names on the map.
pub fn label_halo() -> Color32 {
    if light() {
        Color32::from_rgba_premultiplied(200, 200, 200, 200)
    } else {
        Color32::from_rgba_premultiplied(5, 7, 10, 200)
    }
}

/// Coloured text to be read on the panel background (warning, notification):
/// darkened in the light theme (bright yellow / red cannot be read on a light
/// background).
pub fn readable(c: Color32) -> Color32 {
    readable_in(light(), c)
}

fn readable_in(light: bool, c: Color32) -> Color32 {
    if light {
        let k = |v: u8| (f32::from(v) * 0.55) as u8;
        Color32::from_rgb(k(c.r()), k(c.g()), k(c.b()))
    } else {
        c
    }
}

/// Coloured text in the panel (notification feed): in the light theme white
/// becomes the normal text colour, the others are darkened with [`readable`].
pub fn on_panel(ui: &egui::Ui, c: Color32) -> Color32 {
    if !light() {
        c
    } else if c == Color32::WHITE {
        ui.visuals().text_color()
    } else {
        readable(c)
    }
}

/// Information text that must always be visible, such as the education notice.
pub fn warn_text() -> Color32 {
    if light() {
        Color32::from_rgb(0x7A, 0x52, 0x00)
    } else {
        Color32::from_rgb(0xD9, 0xB8, 0x6A)
    }
}

const ACCENT: Color32 = Color32::from_rgb(0x3B, 0xA7, 0xB8);

/// Main button ("Start"): filled, white text (≥ 4.5:1 in every state).
pub fn primary_button(ui: &mut egui::Ui) {
    let w = &mut ui.visuals_mut().widgets;
    for (state, fill) in [&mut w.inactive, &mut w.hovered, &mut w.active]
        .into_iter()
        .zip(PRIMARY)
    {
        state.weak_bg_fill = fill;
        state.fg_stroke.color = Color32::WHITE;
    }
}

/// Normal, under the pointer, pressed.
const PRIMARY: [Color32; 3] = [
    Color32::from_rgb(0x1C, 0x72, 0x80),
    Color32::from_rgb(0x1F, 0x7E, 0x8D),
    Color32::from_rgb(0x18, 0x60, 0x6C),
];

/// Buttons, sliders and lists in the tone of the panels instead of neutral
/// grey; `fills`: normal, under the pointer, pressed / open; `line`: separators,
/// `edge`: outline of the controls (an empty check box must be seen).
fn soften(v: &mut egui::Visuals, fills: [Color32; 3], [line, edge]: [Color32; 2]) {
    use egui::{CornerRadius, Stroke};
    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0, line);
    w.noninteractive.corner_radius = CornerRadius::same(6);
    for (state, fill) in [&mut w.inactive, &mut w.hovered, &mut w.active]
        .into_iter()
        .zip(fills)
    {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.corner_radius = CornerRadius::same(6);
    }
    w.inactive.bg_stroke = Stroke::new(1.0, edge);
    w.hovered.bg_stroke = Stroke::new(1.0, ACCENT.gamma_multiply(0.7));
    w.active.bg_stroke = Stroke::new(1.0, ACCENT);
    w.open.bg_fill = fills[1];
    w.open.weak_bg_fill = fills[1];
    w.open.corner_radius = CornerRadius::same(6);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.window_stroke = Stroke::new(1.0, line);
    // The part of the timeline that has been played.
    v.slider_trailing_fill = true;
}

fn dark_visuals() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    v.panel_fill = Color32::from_rgb(0x15, 0x19, 0x1F);
    v.window_fill = Color32::from_rgb(0x1A, 0x1F, 0x27);
    v.extreme_bg_color = map_bg();
    v.faint_bg_color = Color32::from_rgb(0x1E, 0x24, 0x2D);
    v.hyperlink_color = ACCENT;
    // Accessibility (Phase 10 step 6, WCAG 2.2 AA, docs/arayuz.md):
    // egui's default text (grey 140) gave 5.2:1 on the panel and its
    // weak text (60% alpha) 2.7:1. Text grey 175 (8.4:1 on the panel),
    // weak text grey 135 (4.9:1 on the panel, 4.7:1 in a window).
    v.widgets.noninteractive.fg_stroke.color = Color32::from_gray(175);
    v.weak_text_color = Some(Color32::from_gray(135));
    v.selection.bg_fill = ACCENT.gamma_multiply(0.45);
    soften(
        &mut v,
        [
            Color32::from_rgb(0x29, 0x31, 0x3D),
            Color32::from_rgb(0x33, 0x3D, 0x4B),
            Color32::from_rgb(0x3C, 0x48, 0x59),
        ],
        [
            Color32::from_rgb(0x2C, 0x34, 0x40),
            Color32::from_rgb(0x4A, 0x58, 0x6A),
        ],
    );
    v
}

fn light_visuals() -> egui::Visuals {
    let mut v = egui::Visuals::light();
    v.panel_fill = Color32::from_rgb(0xF4, 0xF5, 0xF7);
    v.window_fill = Color32::from_rgb(0xFB, 0xFB, 0xFC);
    v.extreme_bg_color = Color32::WHITE;
    v.faint_bg_color = Color32::from_rgb(0xEC, 0xEE, 0xF1);
    v.hyperlink_color = Color32::from_rgb(0x0B, 0x6E, 0x7C);
    // WCAG 2.2 AA: text grey 30 (~14:1 on the panel), weak text grey 90
    // (~6.8:1 on the panel, ~7.2:1 in a window).
    v.widgets.noninteractive.fg_stroke.color = Color32::from_gray(30);
    v.weak_text_color = Some(Color32::from_gray(90));
    v.selection.bg_fill = ACCENT.gamma_multiply(0.35);
    soften(
        &mut v,
        [
            Color32::from_rgb(0xDF, 0xE4, 0xEA),
            Color32::from_rgb(0xD2, 0xDA, 0xE3),
            Color32::from_rgb(0xC3, 0xCE, 0xDA),
        ],
        [
            Color32::from_rgb(0xD3, 0xD8, 0xDF),
            Color32::from_rgb(0xA9, 0xB5, 0xC3),
        ],
    );
    v
}

/// Applies and selects the theme.
pub fn apply(ctx: &egui::Context, mode: Mode) {
    ctx.set_visuals_of(Theme::Dark, dark_visuals());
    ctx.set_visuals_of(Theme::Light, light_visuals());
    ctx.set_theme(match mode {
        Mode::Dark => egui::ThemePreference::Dark,
        Mode::Light => egui::ThemePreference::Light,
        Mode::System => egui::ThemePreference::System,
    });
    sync(ctx, mode);
}

/// Called at every frame: takes over a change of the system setting. egui
/// knows it on Windows and macOS; on Linux it comes from the desktop portal
/// and is given to egui as the fallback. Unknown → dark.
pub fn sync(ctx: &egui::Context, mode: Mode) {
    #[cfg(target_os = "linux")]
    if mode == Mode::System {
        let system = crate::system_theme::get(ctx).unwrap_or(Theme::Dark);
        ctx.options_mut(|o| o.fallback_theme = system);
    }
    let light = match mode {
        Mode::Dark => false,
        Mode::Light => true,
        Mode::System => ctx.theme() == Theme::Light,
    };
    if LIGHT.swap(light, Ordering::Relaxed) != light {
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG relative luminance and contrast (the same definition as
    /// shindo_style).
    fn lum(c: Color32) -> f32 {
        let f = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// Text on the buttons of both themes, in every state.
    #[test]
    fn button_contrast() {
        for c in PRIMARY {
            assert!(contrast(Color32::WHITE, c) >= 4.5, "{c:?}");
        }
        for v in [dark_visuals(), light_visuals()] {
            let w = &v.widgets;
            for s in [&w.inactive, &w.hovered, &w.active, &w.open] {
                let k = contrast(s.fg_stroke.color, s.weak_bg_fill);
                assert!(k >= 4.5, "{k}: {s:?}");
            }
        }
    }

    /// In the light theme text and weak text are AA (≥ 4.5:1) on the panel /
    /// window; the darkened warning colours are ≥ 4.5:1 on the panel.
    #[test]
    fn light_theme_contrast() {
        let panel = Color32::from_rgb(0xF4, 0xF5, 0xF7);
        let window = Color32::from_rgb(0xFB, 0xFB, 0xFC);
        for bg in [panel, window] {
            assert!(contrast(Color32::from_gray(30), bg) >= 4.5);
            assert!(contrast(Color32::from_gray(90), bg) >= 4.5);
        }
        for c in [
            Color32::from_rgb(0xE8, 0xB4, 0x4C),
            Color32::from_rgb(0xFF, 0x6B, 0x6B),
            Color32::from_rgb(0xFF, 0x9A, 0x6B),
        ] {
            let r = readable_in(true, c);
            assert!(
                contrast(r, panel) >= 4.5,
                "{c:?} → {r:?}: {}",
                contrast(r, panel)
            );
        }
        assert!(contrast(Color32::from_rgb(0x7A, 0x52, 0x00), panel) >= 4.5);
        assert!(contrast(Color32::from_gray(25), Color32::WHITE) >= 4.5);
    }
}
