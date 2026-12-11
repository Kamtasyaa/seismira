//! Olasılıksal tehlike haritası katmanı ([`seismira_core::hazard`]): iki
//! kaynak. ESHM20 (Avrupa + Türkiye; 8 şiddet ölçüsü × 2 olasılık, CC BY 4.0)
//! ve GEM Küresel Sismik Tehlike Haritası 2023.1 (tüm dünya, yalnız PGA 50
//! yılda %10; CC BY-NC-SA 4.0, `data/gem/` ayrı klasör, CLAUDE.md Bölüm 12).
//! Görünüm → "Tehlike haritası" ile katman seçilir. Harita: renk sınıflı
//! doku (en yakın komşu), şehir kutularının altında, görünen tüm dünya
//! kopyalarında; sol üstte açıklama; imleç konumunda değer. Spektrum
//! penceresinde aynı noktanın eş tehlike spektrumu (yalnız ESHM20,
//! spectrum_ui).
//!
//! Çizim: ızgara bir kez dokuya çevrilir (katman değişince yeniden);
//! Web Mercator'a 1°'lik enlem şeritleriyle yerleştirilir (şerit içinde
//! doğrusal: 60° enlemde 1°'lik şeritte kayma < 0,02°).

use super::SeismiraApp;
use eframe::egui::{self, Color32, Stroke, vec2};
use seismira_core::hazard::{HazardMap, LayerInfo, SCALE_G};

pub type Hazard = HazardMap<memmap2::Mmap>;

/// Sınıf sınırları (g) ve renkleri (sıralı, açıktan koyuya; renk körü
/// dostu sarı → kırmızı → mor). İlk sınıf (< 0,02 g) çizilmez.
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

/// Tehlike haritası kaynağı.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// ESHM20 (Avrupa + Türkiye), `data/hazard/eshm20.shaz`.
    Eshm20,
    /// GEM GSHM 2023.1 (küresel), `data/gem/gshm2023.shaz`.
    Gem,
}

/// Seçili katman: kaynak ve dosyadaki sıra.
pub type Selection = (Source, usize);

/// `SEISMIRA_HAZARD` değeri: "3" (ESHM20 katman 3) ya da "gem" / "gem:0".
pub fn parse_selection(v: &str) -> Option<Selection> {
    match v.split_once(':') {
        Some(("gem", i)) => Some((Source::Gem, i.parse().ok()?)),
        _ if v == "gem" => Some((Source::Gem, 0)),
        _ => Some((Source::Eshm20, v.parse().ok()?)),
    }
}

#[derive(Default)]
pub(super) struct HazardState {
    /// Seçili katman; `None`: kapalı.
    pub layer: Option<Selection>,
    pub(super) texture: Option<(Selection, egui::TextureHandle)>,
}

/// "PGA" / "SA(1,0 s)".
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

/// "PGA — 50 yılda %10 (475 yıl)".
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
    /// Kaynağın verisi (yüklenmişse).
    fn hazard_map(&self, src: Source) -> Option<&Hazard> {
        match src {
            Source::Eshm20 => self.hazard_data.as_deref(),
            Source::Gem => self.hazard_gem.as_deref(),
        }
    }

    /// Seçili katmanın verisi ve bilgisi.
    fn hazard_selected(&self) -> Option<(Selection, &Hazard, LayerInfo)> {
        let sel = self.hazard.layer?;
        let h = self.hazard_map(sel.0)?;
        let info = *h.layers().get(sel.1)?;
        Some((sel, h, info))
    }

    /// Görünüm menüsündeki seçim: önce ESHM20 katmanları, sonra GEM.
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

    /// Haritada katman (şehir kutularının altında).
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
                // Görüntü satırı 0 kuzey; ızgara satırı 0 güney.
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
        // Düğümler piksel merkezi: kenarlar yarım adım dışarıda.
        let west = g.west - g.step / 2.0;
        let east = g.west + (f64::from(g.nx) - 0.5) * g.step;
        let south = g.south - g.step / 2.0;
        let north = g.south + (f64::from(g.ny) - 0.5) * g.step;
        let mut mesh = egui::Mesh::with_texture(tex.id());
        let tint = Color32::from_white_alpha(170);
        // Mercator ±85,05°'de kırpılır: şeritler bu aralıkta (dokunun
        // kırpılan kuzey/güney ucu çizilmez, kayma yok).
        let max_lat = seismira_core::mercator::MAX_LAT;
        let (top, bottom) = (north.min(max_lat), south.max(-max_lat));
        // Görünen her dünya kopyasında (küresel GEM katmanı 180°'yi aşar;
        // ESHM20 de kaydırılmış kopyalarda görünsün).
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

    /// Sol üstte açıklama (sınıflar, katman, atıf).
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
        let title = painter.layout_no_wrap(
            lang.t_args(title_key, &[("layer", layer_text(lang, &info))]),
            egui::FontId::proportional(13.0),
            text_c,
        );
        let credit = painter.layout_no_wrap(lang.t(credit_key), font.clone(), weak);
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

    /// İmleçteki değer metni (koordinat satırına eklenir).
    pub(super) fn hazard_at(&self, lon: f64, lat: f64) -> Option<String> {
        let ((_, layer), h, info) = self.hazard_selected()?;
        // İmleç boylamı görünüm merkezinin kopyasında: −180…180'e indir.
        let lon = (lon + 180.0).rem_euclid(360.0) - 180.0;
        let v = h.value(layer, lon, lat)?;
        Some(format!(
            "{}: {} g",
            imt_text(self.lang, &info),
            self.lang.num(v, 2)
        ))
    }
}

/// Spektrum penceresi için: noktada %10 ve %2 (50 yıl) eş tehlike spektrumları.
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
    fn secim_ayristirma() {
        assert_eq!(parse_selection("3"), Some((Source::Eshm20, 3)));
        assert_eq!(parse_selection("gem"), Some((Source::Gem, 0)));
        assert_eq!(parse_selection("gem:0"), Some((Source::Gem, 0)));
        assert_eq!(parse_selection("x"), None);
    }
}
