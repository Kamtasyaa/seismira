//! City layer: points, names, P arrival markers, Shindo boxes (CLAUDE.md
//! Section 2 steps 4–5, Section 10).

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Stroke, vec2};
use seismira_core::cities::City;
use seismira_core::intensity::Shindo;

use crate::mmi_style::{self, Scale};
use std::path::Path;
use std::sync::Arc;

use crate::compute::CityResults;
use crate::map::MapWidget;
use crate::shindo_style;

/// Maximum number of name labels and Shindo boxes drawn (readability).
const MAX_LABELS: usize = 250;
const MAX_BOXES: usize = 300;

pub struct CityLayer {
    pub cities: Arc<Vec<City>>,
    /// Ground per city (Vs30 weighted by built-up area, `.ssit`); without it
    /// the computation reads the Vs30 map at the point.
    pub sites: Option<Arc<Vec<seismira_core::site::Site>>>,
}

/// Cities drawn in a frame (for picking with the mouse).
pub struct Drawn {
    pub hovered: Option<usize>,
}

impl CityLayer {
    pub fn load(path: &Path) -> Result<Self, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let cities = seismira_core::cities::read(&mut std::io::BufReader::new(file))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        log::info!("{} şehir yüklendi", cities.len());
        let site_path = path.with_extension("ssit");
        let sites = std::fs::File::open(&site_path)
            .and_then(|f| seismira_core::site::read_sites(&mut std::io::BufReader::new(f)))
            .inspect_err(|e| log::warn!("{}: {e}", site_path.display()))
            .ok()
            .filter(|s| {
                let ok = s.len() == cities.len();
                if !ok {
                    log::warn!(
                        "{}: şehir sayısı uyuşmuyor, kullanılmıyor",
                        site_path.display()
                    );
                }
                ok
            })
            .map(Arc::new);
        Ok(Self {
            cities: Arc::new(cities),
            sites,
        })
    }

    /// Smallest population for which a name is shown at this scale. Visual
    /// setting.
    fn min_population(scale: f64) -> u32 {
        match scale {
            s if s < 1_500.0 => 5_000_000,
            s if s < 4_000.0 => 1_000_000,
            s if s < 12_000.0 => 300_000,
            s if s < 40_000.0 => 80_000,
            s if s < 150_000.0 => 30_000,
            _ => 0,
        }
    }

    /// Order of the Shindo box candidates: strongest shaking, then population.
    pub fn rank_for_boxes(&self, results: &CityResults) -> Vec<usize> {
        let mut idx: Vec<usize> = results
            .sites
            .iter()
            .enumerate()
            .filter(|(_, r)| r.motion.is_some_and(|m| m.shindo() >= Shindo::S1))
            .map(|(i, _)| i)
            .collect();
        idx.sort_by(|&a, &b| {
            let sa = results.sites[a].motion.map(|m| m.jma).unwrap_or(0.0);
            let sb = results.sites[b].motion.map(|m| m.jma).unwrap_or(0.0);
            sb.total_cmp(&sa)
                .then(self.cities[b].population.cmp(&self.cities[a].population))
        });
        idx
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        map: &MapWidget,
        sim: Option<(&CityResults, &[usize], f64)>,
        p_color: Color32,
        hover: Option<Pos2>,
        scale: Scale,
    ) -> Drawn {
        let painter = ui.painter_at(rect);
        let label_font = FontId::proportional(12.0);
        // ≥ 4.5:1 on land (text grey 175: 6.9:1; Phase 10 step 6).
        let text = ui.visuals().text_color();
        let dot = Color32::from_gray(200);
        let min_pop = Self::min_population(map.scale());
        let inside = rect.shrink(2.0);

        let mut occupied: Vec<Rect> = Vec::new();
        let mut placed: Vec<bool> = vec![false; self.cities.len()];
        // (city, point, box if any): for picking with the mouse.
        let mut candidates: Vec<(usize, Pos2, Option<Rect>)> = Vec::new();

        // Current Shindo of the city (rises in steps after S arrives).
        let shindo_at = |i: usize| -> Option<Shindo> {
            let (results, _, t) = sim?;
            results.sites[i].shindo_at(t)
        };
        // Box to show: colour and label, in the selected scale. The stepped
        // rise of MMI ends at the same moment as that of Shindo; I is not
        // shown.
        let box_at = |i: usize| -> Option<(Color32, &'static str)> {
            let s = shindo_at(i)?;
            match scale {
                Scale::Shindo => Some((shindo_style::color(s), s.label())),
                Scale::Mmi => {
                    let (results, _, _) = sim?;
                    let m = results.sites[i].motion?;
                    let k = mmi_style::class_at(
                        mmi_style::class(m.mmi),
                        s as usize,
                        m.shindo() as usize,
                    );
                    Some((mmi_style::color(k)?, mmi_style::label(k)))
                }
            }
        };
        // P has arrived, S has not yet.
        let p_only = |i: usize| -> bool {
            sim.is_some_and(|(results, _, t)| {
                let r = &results.sites[i];
                r.t_p.is_some_and(|tp| t >= tp) && r.t_s.is_none_or(|ts| t < ts)
            })
        };
        let shown = |c: &City| c.population >= min_pop || (c.capital && map.scale() >= 1_500.0);

        // 1) Shindo boxes (if S has arrived), starting with the strongest.
        if let Some((_, ranked, _)) = sim {
            let mut drawn = 0;
            for &i in ranked {
                if drawn >= MAX_BOXES {
                    break;
                }
                if placed[i] {
                    continue;
                }
                let Some((fill, label)) = box_at(i) else {
                    continue;
                };
                let c = &self.cities[i];
                let p = map.to_screen(rect, (c.lon, c.lat));
                if !inside.contains(p) {
                    continue;
                }
                let box_rect =
                    Rect::from_center_size(p - vec2(0.0, 13.0), shindo_style::box_size(label));
                if occupied.iter().any(|o| o.intersects(box_rect.expand(1.0))) {
                    continue;
                }
                painter.circle_filled(p, 2.5, dot);
                shindo_style::draw_labeled_box(&painter, box_rect.center(), fill, label);
                occupied.push(box_rect);
                placed[i] = true;
                candidates.push((i, p, Some(box_rect)));
                drawn += 1;
            }
        }

        // 2) City names (by population; the file is sorted by decreasing
        //    population).
        let mut labels = 0;
        for (i, c) in self.cities.iter().enumerate() {
            if labels >= MAX_LABELS {
                break;
            }
            if placed[i] || !shown(c) {
                continue;
            }
            let p = map.to_screen(rect, (c.lon, c.lat));
            if !inside.contains(p) {
                continue;
            }
            let galley = painter.layout_no_wrap(c.name.clone(), label_font.clone(), text);
            let label_rect =
                Rect::from_min_size(p + vec2(5.0, -galley.size().y / 2.0), galley.size());
            let dot_rect = Rect::from_center_size(p, vec2(6.0, 6.0));
            if occupied
                .iter()
                .any(|o| o.intersects(label_rect) || o.intersects(dot_rect))
            {
                continue;
            }
            if p_only(i) {
                painter.circle_stroke(p, 5.0, Stroke::new(1.5, p_color));
            }
            match box_at(i) {
                // Its box was not drawn because it overlaps a neighbouring one:
                // the point is in the intensity colour (the value is on the
                // card on hover; colour is not the only carrier).
                Some((fill, _)) => {
                    painter.circle_filled(p, 4.0, fill);
                    painter.circle_stroke(p, 4.0, Stroke::new(1.0, Color32::from_gray(20)));
                }
                None => {
                    painter.circle_filled(p, 2.5, dot);
                }
            }
            draw_label(&painter, label_rect.min, galley, text);
            occupied.push(label_rect);
            occupied.push(dot_rect);
            candidates.push((i, p, None));
            labels += 1;
        }

        // 3) City under the mouse: the Shindo box above it, or the one nearest
        //    the point (within 10 points).
        let hovered = hover.and_then(|h| {
            candidates
                .iter()
                .find(|(_, _, b)| b.is_some_and(|b| b.expand(1.0).contains(h)))
                .map(|&(i, _, _)| i)
                .or_else(|| {
                    candidates
                        .iter()
                        .map(|&(i, p, _)| (i, p.distance(h)))
                        .filter(|&(_, d)| d < 10.0)
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(i, _)| i)
                })
        });
        Drawn { hovered }
    }
}

/// City name with a thin halo in the background colour, so that it can be read
/// on the shaking and hazard colours too.
fn draw_label(painter: &egui::Painter, pos: Pos2, galley: Arc<egui::Galley>, color: Color32) {
    let halo = crate::theme::label_halo();
    for d in [
        vec2(-1.0, 0.0),
        vec2(1.0, 0.0),
        vec2(0.0, -1.0),
        vec2(0.0, 1.0),
    ] {
        painter.galley_with_override_text_color(pos + d, galley.clone(), halo);
    }
    painter.galley(pos, galley, color);
}

/// Colour of the model validity limit line.
pub fn model_limit_color() -> Color32 {
    crate::theme::model_limit()
}

/// Shindo scale legend at the bottom right (Section 10).
pub fn draw_legend(ui: &egui::Ui, rect: Rect, title: &str, limit_note: Option<&str>, scale: Scale) {
    let painter = ui.painter_at(rect);
    // (colour, label); without Shindo 0 and MMI I, MMI II–III a single box.
    let items: Vec<(Color32, &str)> = match scale {
        Scale::Shindo => Shindo::ALL
            .iter()
            .skip(1)
            .map(|s| (shindo_style::color(*s), s.label()))
            .collect(),
        Scale::Mmi => [2u8, 4, 5, 6, 7, 8, 9, 10]
            .iter()
            .filter_map(|&k| {
                let label = if k == 2 {
                    "II–III"
                } else {
                    mmi_style::label(k)
                };
                Some((mmi_style::color(k)?, label))
            })
            .collect(),
    };
    let widths: Vec<f32> = items
        .iter()
        .map(|(_, l)| shindo_style::box_size(l).x + 2.0)
        .collect();
    let boxes_w: f32 = widths.iter().sum();
    let title = painter.layout_no_wrap(
        title.to_owned(),
        FontId::proportional(12.0),
        ui.visuals().text_color(),
    );
    let note = limit_note.map(|n| {
        painter.layout_no_wrap(
            n.to_owned(),
            FontId::proportional(11.5),
            ui.visuals().weak_text_color(),
        )
    });
    // The note can be wider than the row of boxes (long languages).
    let width = boxes_w
        .max(title.size().x)
        .max(note.as_ref().map_or(0.0, |g| 28.0 + g.size().x));
    let note_h = if limit_note.is_some() { 18.0 } else { 0.0 };
    let origin = rect.right_bottom() - vec2(12.0 + width, 12.0 + shindo_style::BOX_SIZE.y + note_h);
    let bg = Rect::from_min_max(
        origin - vec2(6.0, 22.0),
        rect.right_bottom() - vec2(6.0, 6.0),
    );
    painter.rect_filled(bg, 4.0, crate::theme::box_bg(0.85));
    painter.galley(
        origin - vec2(0.0, 4.0 + title.size().y),
        title,
        ui.visuals().text_color(),
    );
    let mut x = 0.0;
    for ((fill, label), w) in items.iter().zip(&widths) {
        let c = origin + vec2(x + w / 2.0, shindo_style::BOX_SIZE.y / 2.0);
        shindo_style::draw_labeled_box(&painter, c, *fill, label);
        x += w;
    }
    if let Some(note) = note {
        let y = origin.y + shindo_style::BOX_SIZE.y + 11.0;
        painter.add(egui::Shape::dashed_line(
            &[egui::pos2(origin.x, y), egui::pos2(origin.x + 22.0, y)],
            Stroke::new(1.5, model_limit_color()),
            5.0,
            3.0,
        ));
        painter.galley(
            egui::pos2(origin.x + 28.0, y - note.size().y / 2.0),
            note,
            ui.visuals().weak_text_color(),
        );
    }
}
