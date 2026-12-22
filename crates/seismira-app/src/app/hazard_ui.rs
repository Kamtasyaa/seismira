//! Probabilistic hazard map layer ([`seismira_core::hazard`]): two sources.
//! ESHM20 (Europe + Türkiye; 8 intensity measures × 2 probabilities, CC BY 4.0)
//! and the GEM Global Seismic Hazard Map 2023.1 (whole world, only PGA at 10%
//! in 50 years; CC BY-NC-SA 4.0, separate folder `data/gem/`, CLAUDE.md Section
//! 12). The layer is selected with View → "Hazard map". Map: a texture with
//! colour classes (nearest neighbour), below the city boxes, in all visible
//! copies of the world; legend at the top left; value at the cursor position.
//! The spectrum window shows the uniform hazard spectrum of the same point
//! (ESHM20 only, spectrum_ui).
//!
//! Drawing: the grid is converted to a texture once (again when the layer
//! changes); it is placed on Web Mercator in latitude strips of 1° (linear
//! within a strip: at latitude 60° the shift in a 1° strip is < 0.02°).

use super::SeismiraApp;
use eframe::egui::{self, Color32, Stroke, vec2};
use seismira_core::hazard::{HazardMap, LayerInfo, SCALE_G};

pub type Hazard = HazardMap<memmap2::Mmap>;

/// Class boundaries (g) and colours (sequential, light to dark; colour-blind
/// friendly yellow → red → purple). The first class (< 0.02 g) is not drawn.
pub const CLASS_EDGES_G: [f64; 10] = [0.02, 0.05, 0.1, 0.2, 0.3, 0.4, 0.6, 0.8, 1.0, 1.5];
pub const CLASS_COLORS: [Color32; 10] = [
    Color32::from_rgb(255, 255, 204),
    Color32::from_rgb(255, 237, 160),
    Color32::from_rgb(254, 217, 118),
    Color32::from_rgb(254, 178, 76),
    Color32::from_rgb(253, 141, 60),
    Color32::from_rgb(252, 78, 42),
    Color32::from_rgb(227, 26, 28),
    Color32::from_rgb(189, 0, 38),
    Color32::from_rgb(128, 0, 38),
    Color32::from_rgb(84, 0, 84),
];

fn class_color(g: f64) -> Color32 {
    match CLASS_EDGES_G.iter().rposition(|&e| g >= e) {
        Some(k) => CLASS_COLORS[k],
        None => Color32::TRANSPARENT,
    }
}

/// Source of the hazard map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// ESHM20 (Europe + Türkiye), `data/hazard/eshm20.shaz`.
    Eshm20,
    /// GEM GSHM 2023.1 (global), `data/gem/gshm2023.shaz`.
    Gem,
}

/// Selected layer: source and index in the file.
pub type Selection = (Source, usize);

/// Value of `SEISMIRA_HAZARD`: "3" (ESHM20 layer 3) or "gem" / "gem:0".
pub fn parse_selection(v: &str) -> Option<Selection> {
    match v.split_once(':') {
        Some(("gem", i)) => Some((Source::Gem, i.parse().ok()?)),
        _ if v == "gem" => Some((Source::Gem, 0)),
        _ => Some((Source::Eshm20, v.parse().ok()?)),
    }
}

#[derive(Default)]
pub(super) struct HazardState {
    /// Selected layer; `None`: off.
    pub layer: Option<Selection>,
    pub(super) texture: Option<(Selection, egui::TextureHandle)>,
}

/// "PGA" / "SA(1.0 s)".
pub(super) fn imt_text(lang: crate::i18n::Lang, l: &LayerInfo) -> String {
    if l.period == 0.0 {
        "PGA".into()
    } else {
        format!(
            "SA({} s)",
            lang.num(l.period, if l.period < 1.0 { 1 } else { 0 })
        )
    }
}

/// "PGA — 10% in 50 years (475 years)".
pub(super) fn layer_text(lang: crate::i18n::Lang, l: &LayerInfo) -> String {
    lang.t_args(
        "hazard-layer",
        &[
            ("imt", imt_text(lang, l)),
            ("p", lang.num(l.poe_in(50.0) * 100.0, 0)),
            ("rp", lang.num(l.return_period(), 0)),
        ],
    )
}

impl SeismiraApp {
    /// Data of the source (if loaded).
    fn hazard_map(&self, src: Source) -> Option<&Hazard> {
        match src {
            Source::Eshm20 => self.hazard_data.as_deref(),
            Source::Gem => self.hazard_gem.as_deref(),
        }
    }

    /// Data and information of the selected layer.
    fn hazard_selected(&self) -> Option<(Selection, &Hazard, LayerInfo)> {
        let sel = self.hazard.layer?;
        let h = self.hazard_map(sel.0)?;
        let info = *h.layers().get(sel.1)?;
        Some((sel, h, info))
    }

    /// Selection in the View menu: first the ESHM20 layers, then GEM.
    pub(super) fn hazard_menu(&mut self, ui: &mut egui::Ui) {
        if self.hazard_data.is_none() && self.hazard_gem.is_none() {
            return;
        }
        let lang = self.lang;
        let groups: Vec<(Source, &str, Vec<LayerInfo>)> = [
            (Source::Eshm20, "hazard-src-eshm20"),
            (Source::Gem, "hazard-src-gem"),
        ]
        .into_iter()
        .filter_map(|(src, key)| Some((src, key, self.hazard_map(src)?.layers())))
        .collect();
        ui.menu_button(lang.t("menu-hazard"), |ui| {
            ui.radio_value(&mut self.hazard.layer, None, lang.t("hazard-off"));
            for (src, key, layers) in groups {
                ui.separator();
                ui.label(egui::RichText::new(lang.t(key)).weak());
                for (i, l) in layers.iter().enumerate() {
                    ui.radio_value(&mut self.hazard.layer, Some((src, i)), layer_text(lang, l));
                }
            }
        });
    }

    /// The layer on the map (below the city boxes).
    pub(super) fn draw_hazard(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        let Some((sel, h, _)) = self.hazard_selected() else {
            return;
        };
        let g = h.grid;
        if self.hazard.texture.as_ref().is_none_or(|t| t.0 != sel) {
            let Ok(codes) = h.codes(sel.1) else {
                return;
            };
            let (nx, ny) = (g.nx as usize, g.ny as usize);
            let mut img = egui::ColorImage::filled([nx, ny], Color32::TRANSPARENT);
            for y in 0..ny {
                // Image row 0 is north; grid row 0 is south.
                let src = (ny - 1 - y) * nx;
                for x in 0..nx {
                    let c = codes[src + x];
                    if c > 0 {
                        img.pixels[y * nx + x] = class_color(f64::from(c) * SCALE_G);
                    }
                }
            }
            let tex = ui
                .ctx()
                .load_texture("hazard", img, egui::TextureOptions::NEAREST);
            self.hazard.texture = Some((sel, tex));
        }
        let Some((_, tex)) = &self.hazard.texture else {
            return;
        };
        // Nodes are pixel centres: the edges are half a step further out.
        let west = g.west - g.step / 2.0;
        let east = g.west + (f64::from(g.nx) - 0.5) * g.step;
        let south = g.south - g.step / 2.0;
        let north = g.south + (f64::from(g.ny) - 0.5) * g.step;
        let mut mesh = egui::Mesh::with_texture(tex.id());
        let tint = Color32::from_white_alpha(170);
        // Mercator is clipped at ±85.05°: the strips are within this range (the
        // clipped north/south end of the texture is not drawn, there is no
        // shift).
        let max_lat = seismira_core::mercator::MAX_LAT;
        let (top, bottom) = (north.min(max_lat), south.max(-max_lat));
        // In each visible copy of the world (the global GEM layer crosses 180°;
        // ESHM20 should also appear in shifted copies).
        let (first, n) = self.map.world_copies(rect);
        for k in first..first + n as i32 {
            let p = |lon: f64, la: f64| self.map.to_screen_in_copy(rect, (lon, la), k);
            if p(east, 0.0).x < rect.left() || p(west, 0.0).x > rect.right() {
                continue;
            }
            let mut lat = top;
            while lat > bottom {
                let bot = (lat - 1.0).max(bottom);
                let v0 = ((north - lat) / (north - south)) as f32;
                let v1 = ((north - bot) / (north - south)) as f32;
                let base = mesh.vertices.len() as u32;
                for (pos, uv) in [
                    (p(west, lat), egui::pos2(0.0, v0)),
                    (p(east, lat), egui::pos2(1.0, v0)),
                    (p(east, bot), egui::pos2(1.0, v1)),
                    (p(west, bot), egui::pos2(0.0, v1)),
                ] {
                    mesh.vertices.push(egui::epaint::Vertex {
                        pos,
                        uv,
                        color: tint,
                    });
                }
                mesh.add_triangle(base, base + 1, base + 2);
                mesh.add_triangle(base, base + 2, base + 3);
                lat = bot;
            }
        }
        ui.painter_at(rect).add(egui::Shape::mesh(mesh));
    }

    /// Legend at the top left (classes, layer, attribution).
    pub(super) fn draw_hazard_legend(&self, ui: &egui::Ui, rect: egui::Rect) {
        let Some(((src, _), _, info)) = self.hazard_selected() else {
            return;
        };
        let lang = self.lang;
        let (title_key, credit_key) = match src {
            Source::Eshm20 => ("hazard-legend-title", "hazard-credit"),
            Source::Gem => ("hazard-legend-title-gem", "hazard-credit-gem"),
        };
        let painter = ui.painter_at(rect);
        let font = egui::FontId::proportional(12.0);
        let text_c = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();
        // Long texts wrap; the box stays inside the map.
        let max_w = (rect.width() - 40.0).clamp(200.0, 480.0);
        let title = painter.layout(
            lang.t_args(title_key, &[("layer", layer_text(lang, &info))]),
            egui::FontId::proportional(13.0),
            text_c,
            max_w,
        );
        let credit = painter.layout(lang.t(credit_key), font.clone(), weak, max_w);
        let sw = 30.0;
        let w = (title.size().x.max(credit.size().x)).max(sw * 10.0) + 16.0;
        let h_box = title.size().y + 14.0 + 16.0 + credit.size().y + 16.0;
        let top_left = rect.left_top() + vec2(12.0, 12.0);
        let bg = egui::Rect::from_min_size(top_left, vec2(w, h_box));
        painter.rect_filled(bg, 6.0, ui.visuals().extreme_bg_color.gamma_multiply(0.92));
        let mut y = top_left.y + 6.0;
        painter.galley(egui::pos2(top_left.x + 8.0, y), title, text_c);
        y += 20.0;
        for (k, c) in CLASS_COLORS.iter().enumerate() {
            let r = egui::Rect::from_min_size(
                egui::pos2(top_left.x + 8.0 + sw * k as f32, y),
                vec2(sw - 2.0, 10.0),
            );
            painter.rect_filled(r, 1.0, *c);
            painter.rect_stroke(
                r,
                1.0,
                Stroke::new(0.5, Color32::BLACK),
                egui::StrokeKind::Middle,
            );
            painter.text(
                egui::pos2(r.left(), r.bottom() + 1.0),
                egui::Align2::LEFT_TOP,
                lang.num(CLASS_EDGES_G[k], if CLASS_EDGES_G[k] < 0.1 { 2 } else { 1 }),
                egui::FontId::proportional(10.0),
                weak,
            );
        }
        y += 26.0;
        painter.galley(egui::pos2(top_left.x + 8.0, y), credit, weak);
    }

    /// Text of the value at the cursor (appended to the coordinate line).
    pub(super) fn hazard_at(&self, lon: f64, lat: f64) -> Option<String> {
        let ((_, layer), h, info) = self.hazard_selected()?;
        // The cursor longitude is in the copy of the view centre: bring it to
        // −180…180.
        let lon = (lon + 180.0).rem_euclid(360.0) - 180.0;
        let v = h.value(layer, lon, lat)?;
        Some(format!(
            "{}: {} g",
            imt_text(self.lang, &info),
            self.lang.num(v, 2)
        ))
    }
}

/// For the spectrum window: uniform hazard spectra at the point for 10% and 2%
/// (50 years).
pub(super) fn uhs_pair(h: &Hazard, lon: f64, lat: f64) -> Vec<(f64, Vec<(f64, f64)>)> {
    let mut poes: Vec<f64> = h.layers().iter().map(|l| l.annual_poe).collect();
    poes.sort_by(|a, b| b.total_cmp(a));
    poes.dedup_by(|a, b| (*a - *b).abs() < *b * 1e-3);
    poes.into_iter()
        .map(|p| (p, h.uhs(p, lon, lat)))
        .filter(|(_, u)| u.len() >= 2)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_parsing() {
        assert_eq!(parse_selection("3"), Some((Source::Eshm20, 3)));
        assert_eq!(parse_selection("gem"), Some((Source::Gem, 0)));
        assert_eq!(parse_selection("gem:0"), Some((Source::Gem, 0)));
        assert_eq!(parse_selection("x"), None);
    }
}
