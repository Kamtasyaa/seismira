//! Road closure and hospital access ([`seismira_core::roads`]). Data:
//! OpenStreetMap (ODbL), a separate file in the main data package.
//!
//! Map: when the shaking reaches the road (first S at the middle of the edge;
//! the region states are a pure function of time), edges with a closure
//! probability of [`ROAD_MAP_MIN_P`](crate::compute::ROAD_MAP_MIN_P) or above.
//! Shape + colour (colour is not the only carrier of information): P ≥ 50% thick solid, 20–50% thin dashed; both
//! cyan with a black edge (to stand out from the warm tones of the Shindo
//! colours; the blues of Shindo 1–3 do not occur at these intensities); a small
//! square at the middle of a bridge / tunnel edge. Window: summary, most
//! affected cities (time to the nearest hospital before / after), CSV.

use super::SeismiraApp;
use crate::compute::RoadResults;
use eframe::egui::{self, Color32, RichText, Stroke, vec2};
use seismira_core::roads::{CLOSED_P, Edge, EdgeState, MIN_BRIDGE_M};
use std::sync::Arc;

pub(super) struct RoadsState {
    pub show: bool,
    pub on_map: bool,
    pub results: Option<Arc<RoadResults>>,
    msg: Option<String>,
    /// Downloading the road network file (crate::roads_dl).
    download: Option<crate::roads_dl::Download>,
    dl_error: Option<String>,
}

impl Default for RoadsState {
    fn default() -> Self {
        Self {
            show: false,
            on_map: true,
            results: None,
            msg: None,
            download: None,
            dl_error: None,
        }
    }
}

/// Edges smaller than this on the screen are thinned (points).
const TINY_PX: f32 = 4.0;
const CLOSED: Color32 = Color32::from_rgb(0, 229, 255);
const LIKELY: Color32 = Color32::from_rgb(140, 240, 255);
/// The "cut off" text in the window.
const RED: Color32 = Color32::from_rgb(230, 40, 40);

fn minutes(lang: crate::i18n::Lang, s: f64) -> String {
    if s.is_finite() {
        lang.num(s / 60.0, 0)
    } else {
        "—".into()
    }
}

/// Sort key of a city row: those cut off first, then by increase (min).
pub(super) fn severity(a: &seismira_core::roads::Access) -> f64 {
    if !a.before_s.is_finite() {
        return -1.0;
    }
    if !a.after_s.is_finite() {
        return f64::INFINITY;
    }
    a.after_s - a.before_s
}

fn cause_key(e: &Edge, s: &EdgeState) -> &'static str {
    if s.p_fault >= s.p_struct && s.p_fault >= s.p_ground {
        return "roads-cause-fault";
    }
    if s.p_struct >= s.p_ground {
        if e.is_bridge() && e.length_m >= MIN_BRIDGE_M {
            "roads-cause-bridge"
        } else if e.is_tunnel() {
            "roads-cause-tunnel"
        } else {
            "roads-cause-ground"
        }
    } else {
        "roads-cause-ground"
    }
}

/// Summary numbers.
pub(super) struct Summary {
    pub km_total: f64,
    pub km_closed: f64,
    pub km_expected: f64,
    pub bridges: usize,
    pub bridges_closed: usize,
    pub tunnels: usize,
    pub tunnels_closed: usize,
}

pub(super) fn summarize(r: &RoadResults) -> Summary {
    let mut s = Summary {
        km_total: 0.0,
        km_closed: 0.0,
        km_expected: 0.0,
        bridges: 0,
        bridges_closed: 0,
        tunnels: 0,
        tunnels_closed: 0,
    };
    for (e, st) in r.edges.iter().zip(&r.states) {
        let km = f64::from(e.length_m) / 1000.0;
        s.km_total += km;
        s.km_expected += km * f64::from(st.p_closed);
        let closed = st.p_closed >= CLOSED_P;
        if closed {
            s.km_closed += km;
        }
        if e.is_bridge() && e.length_m >= MIN_BRIDGE_M {
            s.bridges += 1;
            s.bridges_closed += usize::from(st.p_struct >= CLOSED_P);
        } else if e.is_tunnel() {
            s.tunnels += 1;
            s.tunnels_closed += usize::from(st.p_struct >= CLOSED_P);
        }
    }
    s
}

impl SeismiraApp {
    /// Loads the file if a road network download in progress has finished.
    fn roads_download_poll(&mut self) {
        let Some(r) = self.roads.download.as_ref().and_then(|d| d.poll()) else {
            return;
        };
        self.roads.download = None;
        match r.and_then(|p| crate::compute::load_roads(&p)) {
            Ok(m) => {
                self.roads_data = Some(m);
                self.roads.dl_error = None;
            }
            Err(e) if e == crate::roads_dl::CANCELLED => {}
            Err(e) => self.roads.dl_error = Some(e),
        }
    }

    /// Without a road network: explanation, download button / progress.
    fn roads_download_ui(&mut self, ui: &mut egui::Ui) {
        let lang = self.lang;
        let gb = |b: u64| lang.num(b as f64 / 1e9, 2);
        ui.label(lang.t("roads-nodata"));
        ui.add_space(6.0);
        let st = &mut self.roads;
        if let Some(d) = &st.download {
            let done = d.done();
            let frac = done as f32 / crate::roads_dl::SIZE as f32;
            let text = match d.phase() {
                crate::roads_dl::Phase::Hashing => lang.t("roads-dl-hashing"),
                crate::roads_dl::Phase::Downloading => lang.t_args(
                    "roads-dl-progress",
                    &[("done", gb(done)), ("total", gb(crate::roads_dl::SIZE))],
                ),
                crate::roads_dl::Phase::Verifying => lang.t("roads-dl-verifying"),
            };
            ui.add(egui::ProgressBar::new(frac).text(text));
            if d.cancelling() {
                ui.label(RichText::new(lang.t("roads-dl-cancelling")).weak());
            } else if ui.button(lang.t("roads-dl-cancel")).clicked() {
                d.cancel();
            }
        } else {
            let label = lang.t_args("roads-dl-button", &[("size", gb(crate::roads_dl::SIZE))]);
            if ui.button(label).clicked() {
                st.dl_error = None;
                st.download = Some(crate::roads_dl::Download::start(ui.ctx().clone()));
            }
            if let Some(e) = &st.dl_error {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    lang.t_args("roads-dl-error", &[("err", e.clone())]),
                );
            }
        }
        ui.add_space(4.0);
        ui.label(RichText::new(lang.t("roads-dl-note")).small().weak());
        if let Some(p) = crate::roads_dl::download_path() {
            ui.label(
                RichText::new(lang.t_args("roads-dl-where", &[("path", p.display().to_string())]))
                    .small()
                    .weak(),
            );
        }
        ui.label(RichText::new(lang.t("roads-credit")).small().weak());
    }

    pub(super) fn roads_window(&mut self, ctx: &egui::Context) {
        self.roads_download_poll();
        let lang = self.lang;
        let t = |k: &str| lang.t(k);
        let mut open = self.roads.show;
        let mut on_map = self.roads.on_map;
        let mut goto = None;
        let mut export = false;
        let cities = self
            .cities
            .as_ref()
            .map(|l| l.cities.clone())
            .unwrap_or_default();
        egui::Window::new(t("roads-title"))
            .open(&mut open)
            .default_pos([360.0, 120.0])
            .constrain_to(super::window_area(ctx))
            .default_width(560.0)
            .show(ctx, |ui| {
                if self.roads_data.is_none() {
                    self.roads_download_ui(ui);
                    return;
                }
                let st = &mut self.roads;
                let Some(r) = st.results.clone() else {
                    ui.label(RichText::new(t("roads-start")).weak());
                    ui.label(RichText::new(t("roads-credit")).small().weak());
                    return;
                };
                let s = summarize(&r);
                egui::Grid::new("roads-summary")
                    .num_columns(2)
                    .spacing([14.0, 3.0])
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label(t("roads-sum-roads"));
                        ui.label(lang.t_args(
                            "roads-sum-roads-v",
                            &[
                                ("closed", lang.count(s.km_closed)),
                                ("expected", lang.count(s.km_expected)),
                                ("total", lang.count(s.km_total)),
                            ],
                        ));
                        ui.end_row();
                        ui.label(t("roads-sum-bridges"));
                        ui.label(lang.t_args(
                            "roads-sum-of",
                            &[
                                ("n", lang.count(s.bridges_closed as f64)),
                                ("total", lang.count(s.bridges as f64)),
                            ],
                        ));
                        ui.end_row();
                        ui.label(t("roads-sum-tunnels"));
                        ui.label(lang.t_args(
                            "roads-sum-of",
                            &[
                                ("n", lang.count(s.tunnels_closed as f64)),
                                ("total", lang.count(s.tunnels as f64)),
                            ],
                        ));
                        ui.end_row();
                        ui.label(t("roads-sum-hospitals"));
                        ui.label(lang.count(r.hospitals as f64));
                        ui.end_row();
                        ui.label(t("roads-sum-access"));
                        ui.label(lang.t_args(
                            "roads-sum-access-v",
                            &[
                                ("delayed", lang.count(r.km_delayed)),
                                ("cut", lang.count(r.km_cut)),
                                ("total", lang.count(r.km_reachable)),
                            ],
                        ));
                        ui.end_row();
                    });
                if !r.ground {
                    ui.label(RichText::new(t("roads-no-ground")).small().weak());
                }
                ui.label(RichText::new(t("roads-legend")).small());
                ui.horizontal(|ui| {
                    ui.checkbox(&mut on_map, t("roads-on-map"));
                    if ui.button(t("roads-export")).clicked() {
                        export = true;
                    }
                });
                if let Some(m) = &st.msg {
                    ui.label(RichText::new(m).small());
                }
                ui.separator();
                let mut rows: Vec<&crate::compute::CityAccess> = r.cities.iter().collect();
                rows.sort_by(|a, b| severity(&b.access).total_cmp(&severity(&a.access)));
                let cut = rows
                    .iter()
                    .filter(|c| c.access.before_s.is_finite() && !c.access.after_s.is_finite())
                    .count();
                ui.label(
                    RichText::new(lang.t_args(
                        "roads-cities-note",
                        &[
                            ("n", lang.num(rows.len() as f64, 0)),
                            ("cut", lang.num(cut as f64, 0)),
                        ],
                    ))
                    .small(),
                );
                let h = 18.0;
                egui::ScrollArea::vertical()
                    .max_height(super::list_height(ui.ctx(), 350.0))
                    .auto_shrink([false, true])
                    .show_rows(ui, h, rows.len() + 1, |ui, range| {
                        egui::Grid::new("roads-list")
                            .num_columns(4)
                            .spacing([12.0, 2.0])
                            .striped(true)
                            .min_row_height(h)
                            .show(ui, |ui| {
                                for i in range {
                                    if i == 0 {
                                        for k in [
                                            "roads-col-city",
                                            "roads-col-before",
                                            "roads-col-after",
                                            "roads-col-change",
                                        ] {
                                            ui.label(RichText::new(t(k)).weak().small());
                                        }
                                        ui.end_row();
                                        continue;
                                    }
                                    let c = rows[i - 1];
                                    let Some(city) = cities.get(c.city) else {
                                        continue;
                                    };
                                    let clicked = ui
                                        .allocate_ui(vec2(200.0, h), |ui| {
                                            ui.set_min_width(200.0);
                                            ui.add(
                                                egui::Label::new(RichText::new(&city.name).small())
                                                    .truncate()
                                                    .selectable(false)
                                                    .sense(egui::Sense::click()),
                                            )
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .on_hover_text(t("infra-goto"))
                                            .clicked()
                                        })
                                        .inner;
                                    if clicked {
                                        goto = Some((city.lon, city.lat));
                                    }
                                    let a = c.access;
                                    ui.label(RichText::new(minutes(lang, a.before_s)).small());
                                    ui.label(RichText::new(minutes(lang, a.after_s)).small());
                                    let change = if !a.before_s.is_finite() {
                                        RichText::new(t("roads-none")).small().weak()
                                    } else if !a.after_s.is_finite() {
                                        RichText::new(t("roads-cut")).small().strong().color(RED)
                                    } else {
                                        let d = (a.after_s - a.before_s) / 60.0;
                                        let txt = if d < 0.5 {
                                            "0".to_owned()
                                        } else {
                                            format!("+{}", lang.count(d))
                                        };
                                        if d >= 10.0 {
                                            RichText::new(txt).small().strong()
                                        } else {
                                            RichText::new(txt).small()
                                        }
                                    };
                                    ui.label(change);
                                    ui.end_row();
                                }
                            });
                    });
                ui.label(RichText::new(t("roads-method")).small().weak());
                ui.label(RichText::new(t("roads-credit")).small().weak());
            });
        self.roads.show = open;
        self.roads.on_map = on_map;
        if let Some(p) = goto {
            self.map.center_on(p);
        }
        if export {
            self.roads.msg = Some(self.roads_export());
        }
    }

    /// CSV: edges with a closure probability ≥ 5% and the access of the cities.
    fn roads_export(&self) -> String {
        use std::fmt::Write as _;
        let lang = self.lang;
        let Some(r) = &self.roads.results else {
            return String::new();
        };
        let cities = self
            .cities
            .as_ref()
            .map(|l| l.cities.clone())
            .unwrap_or_default();
        let mut s = String::from(
            "# Seismira yol kapanması / road closure. EĞİTİM SİMÜLASYONU / EDUCATIONAL SIMULATION.\n\
             # Veri / data: © OpenStreetMap contributors (ODbL 1.0); Hazus 4.2 SP3 (FEMA) Tables 7-4/7-5/7-6/7-9; OSRM car profile speeds\n\
             class,bridge,tunnel,length_m,p_closed,p_structure,p_ground,p_fault,im_g,mid_lon,mid_lat\n",
        );
        for (e, st) in r.edges.iter().zip(&r.states) {
            if st.p_closed < 0.05 {
                continue;
            }
            let m = e.midpoint();
            let _ = writeln!(
                s,
                "{},{},{},{:.0},{:.3},{:.3},{:.3},{:.3},{:.3},{:.5},{:.5}",
                e.class.code(),
                u8::from(e.is_bridge()),
                u8::from(e.is_tunnel()),
                e.length_m,
                st.p_closed,
                st.p_struct,
                st.p_ground,
                st.p_fault,
                st.im_g,
                m.0,
                m.1
            );
        }
        s.push_str(
            "\n# city,lon,lat,minutes_before,minutes_after (en yakın hastane / nearest hospital)\n",
        );
        for c in &r.cities {
            if let Some(city) = cities.get(c.city) {
                let m = |x: f64| {
                    if x.is_finite() {
                        format!("{:.1}", x / 60.0)
                    } else {
                        "inf".into()
                    }
                };
                let _ = writeln!(
                    s,
                    "\"{}\",{:.5},{:.5},{},{}",
                    city.name.replace('"', "\"\""),
                    city.lon,
                    city.lat,
                    m(c.access.before_s),
                    m(c.access.after_s)
                );
            }
        }
        let dir = super::user_ui::export_base();
        let path = dir.join(format!("yollar-{}.csv", super::user_ui::timestamp()));
        match std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, s)) {
            Ok(()) => lang.t_args("export-done", &[("dir", path.display().to_string())]),
            Err(e) => format!("{}: {e}", path.display()),
        }
    }

    /// Roads likely to be closed on the map (reached by shaking). Returns the
    /// label of the edge under the mouse.
    pub(super) fn draw_roads(
        &self,
        ui: &egui::Ui,
        rect: egui::Rect,
    ) -> Option<(String, egui::Pos2)> {
        if !self.roads.on_map {
            return None;
        }
        let (Some(r), Some(_)) = (&self.roads.results, &self.sim) else {
            return None;
        };
        let now = self.clock.t as f32;
        let painter = ui.painter_at(rect);
        let hover = ui.input(|i| i.pointer.hover_pos());
        let mut best: Option<(f32, usize, egui::Pos2)> = None;
        let mut cells = std::collections::HashSet::new();
        // The possible ones (thin) come first, then the closed ones (thick).
        for i in r.drawn.iter().map(|&i| i as usize) {
            let (e, st) = (&r.edges[i], &r.states[i]);
            if now < st.t_s {
                continue;
            }
            let closed = st.p_closed >= CLOSED_P;
            let pts: Vec<egui::Pos2> = e
                .pts
                .iter()
                .map(|&p| self.map.to_screen(rect, Edge::lonlat(p)))
                .collect();
            let bb = egui::Rect::from_points(&pts);
            if !rect.expand(4.0).intersects(bb) {
                continue;
            }
            // Far out, thousands of edges are smaller than the line is thick:
            // one per cell, without the dashes.
            let tiny = bb.width().max(bb.height()) < TINY_PX;
            if tiny {
                let cell = |v: f32| (v / TINY_PX).floor() as i32;
                let c = bb.center();
                if !cells.insert((cell(c.x), cell(c.y), closed)) {
                    continue;
                }
            }
            if tiny && !closed {
                let ends = [pts[0], pts[pts.len() - 1]];
                painter.line_segment(ends, Stroke::new(4.0, Color32::BLACK));
                painter.line_segment(ends, Stroke::new(2.0, LIKELY));
            } else if closed {
                painter.add(egui::Shape::line(
                    pts.clone(),
                    Stroke::new(6.0, Color32::BLACK),
                ));
                painter.add(egui::Shape::line(pts.clone(), Stroke::new(3.5, CLOSED)));
            } else {
                painter.extend(egui::Shape::dashed_line(
                    &pts,
                    Stroke::new(4.0, Color32::BLACK),
                    6.0,
                    4.0,
                ));
                painter.extend(egui::Shape::dashed_line(
                    &pts,
                    Stroke::new(2.0, LIKELY),
                    6.0,
                    4.0,
                ));
            }
            if (e.is_bridge() && e.length_m >= MIN_BRIDGE_M) || e.is_tunnel() {
                let c = self.map.to_screen(rect, e.midpoint());
                let sq = egui::Rect::from_center_size(c, vec2(7.0, 7.0));
                painter.rect(
                    sq,
                    0.0,
                    if closed { CLOSED } else { LIKELY },
                    Stroke::new(1.0, Color32::BLACK),
                    egui::StrokeKind::Middle,
                );
            }
            if let Some(h) = hover {
                let d = pts
                    .windows(2)
                    .map(|w| seg_dist(h, w[0], w[1]))
                    .fold(f32::INFINITY, f32::min);
                if d < 6.0 && best.is_none_or(|b| d < b.0) {
                    best = Some((d, i, h));
                }
            }
        }
        let (_, i, at) = best?;
        let (e, st) = (&r.edges[i], &r.states[i]);
        let lang = self.lang;
        Some((
            lang.t_args(
                "roads-tip",
                &[
                    ("p", lang.num(f64::from(st.p_closed) * 100.0, 0)),
                    ("cause", lang.t(cause_key(e, st))),
                    ("km", lang.num(f64::from(e.length_m) / 1000.0, 1)),
                ],
            ),
            at,
        ))
    }
}

fn seg_dist(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> f32 {
    let ab = b - a;
    let l2 = ab.length_sq();
    let t = if l2 > 0.0 {
        ((p - a).dot(ab) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + ab * t)
}
