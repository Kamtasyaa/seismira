//! Base map: main roads (with number shields) and railways
//! ([`seismira_core::lines`]; Türkiye, OpenStreetMap, ODbL; separate file
//! `data/lines/tr.slin`).
//!
//! Drawn only at close range (visible width: motorways, state roads and
//! railways ≤ [`MAX_VIEW_DEG`], primary roads ≤ [`PRIMARY_VIEW_DEG`]); number
//! shields only at even closer range. Shields are placed along the line
//! ~[`SHIELD_GAP`] points apart without overlapping (motorways first). Colour
//! is not the only carrier of information: railways are dashed (sleepers),
//! roads differ in width, and the shield shows the number. View → "Railways".
//!
//! User decision 2026-11-30: roads and number shields are OFF ("fazla harita
//! uygulamasına benzemeye başladı", it started to look too much like a map
//! application); only railways are drawn. The code and the data remain:
//! [`SHOW_ROADS`] turns them back on.

use super::SeismiraApp;
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Stroke};
use seismira_core::lines::{Kind, Line};

/// Are roads and number shields drawn (off by user decision).
const SHOW_ROADS: bool = false;
/// Motorways, state roads and railways from this width (degrees) onwards.
const MAX_VIEW_DEG: f64 = 12.0;
/// Primary roads.
const PRIMARY_VIEW_DEG: f64 = 6.0;
/// Motorway / state road shields.
const SHIELD_VIEW_DEG: f64 = 6.0;
/// Primary road shields.
const PRIMARY_SHIELD_VIEW_DEG: f64 = 3.0;
/// Minimum screen length between shields on the same line (points).
const SHIELD_GAP: f32 = 260.0;

/// Reads `data/lines/tr.slin` (~0.8 MB; at startup).
pub fn load(path: &std::path::Path) -> Result<Vec<Line>, String> {
    let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    seismira_core::lines::read(&mut std::io::BufReader::new(f))
        .map_err(|e| format!("{}: {e}", path.display()))
}

struct Style {
    width: f32,
    color: Color32,
}

fn style(kind: Kind, dark: bool) -> Style {
    // Faint (user 2026-11-30: "yollar ÇOK belirgin", the roads are MUCH too
    // prominent): semi-transparent and thin; the base map must not get in front
    // of the map, the shields must stay readable.
    let a = |r: u8, g: u8, b: u8, alpha: u8| {
        if dark {
            Color32::from_rgba_unmultiplied(r, g, b, alpha)
        } else {
            Color32::from_rgba_unmultiplied(r / 2 + 40, g / 2 + 40, b / 2 + 40, alpha)
        }
    };
    match kind {
        Kind::Motorway => Style {
            width: 1.4,
            color: a(232, 160, 90, 150),
        },
        Kind::Trunk => Style {
            width: 1.0,
            color: a(214, 196, 140, 110),
        },
        Kind::Primary => Style {
            width: 0.7,
            color: a(170, 170, 170, 90),
        },
        Kind::RailMain | Kind::RailHighSpeed | Kind::RailOther => Style {
            width: if kind == Kind::RailHighSpeed {
                1.6
            } else {
                1.3
            },
            color: if dark {
                Color32::from_rgba_unmultiplied(205, 205, 215, 130)
            } else {
                Color32::from_rgba_unmultiplied(60, 60, 70, 150)
            },
        },
    }
}

/// Shield colour: motorways (O-) and E roads green, state roads (D-) blue.
fn shield_color(text: &str) -> Color32 {
    match text.chars().next() {
        Some('O' | 'E') => Color32::from_rgb(0, 112, 60),
        Some('D') => Color32::from_rgb(20, 70, 150),
        _ => Color32::from_rgb(90, 90, 90),
    }
}

fn seg_dist(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

impl SeismiraApp {
    /// Base map lines and shields; returns the label of the line under the
    /// mouse.
    pub(super) fn draw_base_lines(&self, ui: &egui::Ui, rect: Rect) -> Option<(String, Pos2)> {
        let lines = self.base_lines.as_ref()?;
        if !self.show_lines {
            return None;
        }
        let view_deg = f64::from(rect.width()) / self.map.scale() * 360.0;
        if view_deg > MAX_VIEW_DEG {
            return None;
        }
        let (w, n) = self.map.to_lonlat(rect, rect.left_top());
        let (e, s) = self.map.to_lonlat(rect, rect.right_bottom());
        let (w, s, e, n) = (w as f32, s as f32, e as f32, n as f32);
        let dark = ui.visuals().dark_mode;
        let painter = ui.painter_at(rect);
        let hover = ui
            .input(|i| i.pointer.hover_pos())
            .filter(|p| rect.contains(*p));
        let lang = self.lang;
        let mut best: Option<(f32, &Line)> = None;
        let visible = |l: &&Line| {
            (SHOW_ROADS || l.kind.is_rail())
                && (l.kind != Kind::Primary || view_deg <= PRIMARY_VIEW_DEG)
                && l.bbox[2] >= w
                && l.bbox[0] <= e
                && l.bbox[3] >= s
                && l.bbox[1] <= n
        };
        // Screen points: consecutive vertices closer than 1.5 points are
        // skipped.
        let screen = |l: &Line| -> Vec<Pos2> {
            let mut pts: Vec<Pos2> = Vec::with_capacity(l.pts.len());
            for p in &l.pts {
                let q = self.map.to_screen(rect, (f64::from(p[0]), f64::from(p[1])));
                if pts.last().is_none_or(|last: &Pos2| last.distance(q) >= 1.5) {
                    pts.push(q);
                }
            }
            if let (Some(last), Some(p)) = (pts.last().copied(), l.pts.last())
                && pts.len() == 1
            {
                let q = self.map.to_screen(rect, (f64::from(p[0]), f64::from(p[1])));
                if q != last {
                    pts.push(q);
                }
            }
            pts
        };
        let halo = if dark {
            Color32::from_black_alpha(90)
        } else {
            Color32::from_white_alpha(120)
        };
        // Order: primary road, state road, motorway (on top), then railway.
        let mut order: Vec<&Line> = lines.iter().filter(visible).collect();
        order.sort_by_key(|l| match l.kind {
            Kind::Primary => 0,
            Kind::Trunk => 1,
            Kind::Motorway => 2,
            _ => 3,
        });
        let mut drawn: Vec<(&Line, Vec<Pos2>)> = Vec::with_capacity(order.len());
        for l in order {
            let pts = screen(l);
            if pts.len() < 2 {
                continue;
            }
            let st = style(l.kind, dark);
            if l.kind.is_rail() {
                painter.add(egui::Shape::line(
                    pts.clone(),
                    Stroke::new(st.width + 1.0, halo),
                ));
                painter.add(egui::Shape::line(
                    pts.clone(),
                    Stroke::new(st.width, st.color),
                ));
                // Sleepers: spaced dark dashes.
                painter.extend(egui::Shape::dashed_line(
                    &pts,
                    Stroke::new(st.width * 0.55, halo),
                    5.0,
                    5.0,
                ));
            } else {
                painter.add(egui::Shape::line(
                    pts.clone(),
                    Stroke::new(st.width + 0.8, halo),
                ));
                painter.add(egui::Shape::line(
                    pts.clone(),
                    Stroke::new(st.width, st.color),
                ));
            }
            if let Some(h) = hover {
                let d = pts
                    .windows(2)
                    .map(|q| seg_dist(h, q[0], q[1]))
                    .fold(f32::INFINITY, f32::min);
                if d < 5.0 && best.is_none_or(|b| d < b.0) {
                    best = Some((d, l));
                }
            }
            drawn.push((l, pts));
        }
        // Number shields: motorways first, then state roads, primary roads.
        let mut placed: Vec<Rect> = Vec::new();
        // At least SHIELD_GAP between shields of the same number as well (dual
        // carriageways are separate lines in OSM; each must not place its own
        // shield).
        let mut by_text: std::collections::HashMap<&str, Vec<Pos2>> = Default::default();
        let font = FontId::proportional(11.0);
        for kind in [Kind::Motorway, Kind::Trunk, Kind::Primary] {
            let max_deg = if kind == Kind::Primary {
                PRIMARY_SHIELD_VIEW_DEG
            } else {
                SHIELD_VIEW_DEG
            };
            if view_deg > max_deg {
                continue;
            }
            for (l, pts) in drawn.iter().filter(|(l, _)| l.kind == kind) {
                let text = if l.ref_.is_empty() {
                    &l.int_ref
                } else {
                    &l.ref_
                };
                if text.is_empty() {
                    continue;
                }
                // First shield along the line at SHIELD_GAP/2, then every
                // SHIELD_GAP.
                let mut next = SHIELD_GAP / 2.0;
                let mut walked = 0.0f32;
                for q in pts.windows(2) {
                    let seg = q[0].distance(q[1]);
                    while walked + seg >= next {
                        let t = (next - walked) / seg.max(1e-6);
                        let c = q[0] + (q[1] - q[0]) * t;
                        next += SHIELD_GAP;
                        if !rect.shrink(12.0).contains(c) {
                            continue;
                        }
                        let galley =
                            painter.layout_no_wrap(text.clone(), font.clone(), Color32::WHITE);
                        let r = Rect::from_center_size(c, galley.size() + egui::vec2(8.0, 4.0));
                        if placed.iter().any(|p| p.expand(6.0).intersects(r))
                            || by_text
                                .get(text.as_str())
                                .is_some_and(|v| v.iter().any(|q| q.distance(c) < SHIELD_GAP))
                        {
                            continue;
                        }
                        by_text.entry(text.as_str()).or_default().push(c);
                        painter.rect(
                            r,
                            3.0,
                            shield_color(text),
                            Stroke::new(1.0, Color32::WHITE),
                            egui::StrokeKind::Inside,
                        );
                        painter.galley(r.center() - galley.size() / 2.0, galley, Color32::WHITE);
                        placed.push(r);
                    }
                    walked += seg;
                }
            }
        }
        let (_, l) = best?;
        let kind = lang.t(match l.kind {
            Kind::Motorway => "lines-motorway",
            Kind::Trunk => "lines-trunk",
            Kind::Primary => "lines-primary",
            Kind::RailMain => "lines-rail-main",
            Kind::RailHighSpeed => "lines-rail-hs",
            Kind::RailOther => "lines-rail",
        });
        let label = [l.ref_.as_str(), l.int_ref.as_str(), l.name.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let text = if label.is_empty() {
            kind
        } else {
            format!("{label} ({kind})")
        };
        Some((text, hover?))
    }
}
