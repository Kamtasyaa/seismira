//! "Real earthquakes" window ([`crate::realquakes`]): lists the earthquakes of
//! the last 30 days (or of the selected years in the Kandilli catalogue) and
//! transfers the selected one to the scenario.
//!
//! Guess of the setting (ASSUMPTION, docs/arayuz.md): if there is a Slab2 slab,
//! a hypocentre ≤ 20 km from the slab surface and ≤ 40 km deep → interface
//! (slab strike / dip, reverse fault); inside the slab and > 40 km → intraslab;
//! otherwise ≤ 35 km shallow crust, deeper intraslab. The user can change it in
//! the panel.

use super::SeismiraApp;
use crate::realquakes::{self, Geometry, RealQuake, Source};
use eframe::egui::{self, RichText};
use seismira_core::quake::{FaultType, Quake, Setting, limits};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError};

type Fetch = Result<realquakes::Fetched, String>;
type Apply = (RealQuake, Result<realquakes::Detail, String>);

pub(super) struct RealState {
    pub show: bool,
    source: Source,
    min_mag: f64,
    /// Year range of the Kandilli catalogue.
    years: (i32, i32),
    loading: Option<Receiver<Fetch>>,
    /// Moment the request started (waiting time indicator).
    loading_since: Option<std::time::Instant>,
    list: Vec<RealQuake>,
    /// If the list came from the catalogue cache, when it was fetched from the
    /// server (UNIX s).
    cached_at: Option<i64>,
    error: Option<String>,
    selected: Option<usize>,
    applying: Option<Receiver<Apply>>,
    /// After the transfer, start the simulation and open the comparison with
    /// observations ("Load and compare", a single button).
    compare_after: bool,
    msg: Option<String>,
    /// The last search succeeded but found nothing.
    none_found: bool,
    /// USGS event id → does it have ShakeMap station records (`None`: unknown,
    /// the button stays enabled).
    stations: HashMap<String, Option<bool>>,
    /// Station check in progress: (event id, channel).
    checking: Option<(String, Receiver<Option<bool>>)>,
}

impl Default for RealState {
    fn default() -> Self {
        Self {
            show: false,
            source: Source::Usgs,
            min_mag: 5.5,
            years: (1900, realquakes::current_year()),
            loading: None,
            loading_since: None,
            list: Vec::new(),
            cached_at: None,
            error: None,
            selected: None,
            applying: None,
            compare_after: false,
            msg: None,
            none_found: false,
            stations: HashMap::new(),
            checking: None,
        }
    }
}

impl SeismiraApp {
    pub(super) fn real_window(&mut self, ctx: &egui::Context) {
        let lang = self.lang;
        let t = |k: &str| lang.t(k);
        // Background results.
        if let Some(rx) = &self.real.loading {
            match rx.try_recv() {
                Ok(r) => {
                    self.real.loading = None;
                    self.real.loading_since = None;
                    match r {
                        Ok(f) => {
                            self.real.none_found = f.list.is_empty();
                            self.real.list = f.list;
                            self.real.cached_at = f.cached_at;
                            self.real.error = None;
                        }
                        Err(e) => {
                            self.real.none_found = false;
                            self.real.error = Some(e);
                        }
                    }
                    self.real.selected = None;
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(150));
                }
                Err(_) => {
                    self.real.loading = None;
                    self.real.loading_since = None;
                }
            }
        }
        if let Some(rx) = &self.real.applying {
            match rx.try_recv() {
                Ok((q, np)) => {
                    self.real.applying = None;
                    self.real_apply(&q, np);
                    if std::mem::take(&mut self.real.compare_after) {
                        self.start_sim(ctx);
                        // Without station records the window is not opened; the
                        // message says so.
                        self.observed.show |= self.observed.has_data();
                    }
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(150));
                }
                Err(_) => self.real.applying = None,
            }
        }
        if let Some((id, rx)) = &self.real.checking {
            match rx.try_recv() {
                Ok(has) => {
                    self.real.stations.insert(id.clone(), has);
                    self.real.checking = None;
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(150));
                }
                Err(_) => self.real.checking = None,
            }
        }
        let mut open = self.real.show;
        // Some(bypass the cache).
        let mut fetch = None;
        let mut apply = None;
        egui::Window::new(t("real-title"))
            .open(&mut open)
            .default_pos([340.0, 90.0])
            .constrain_to(super::window_area(ctx))
            .default_width(520.0)
            .show(ctx, |ui| {
                let st = &mut self.real;
                ui.label(RichText::new(t("real-intro")).small());
                ui.horizontal_wrapped(|ui| {
                    let l = ui.label(t("real-source")).id;
                    for s in Source::ALL {
                        ui.selectable_value(&mut st.source, s, s.label())
                            .labelled_by(l);
                    }
                    ui.separator();
                    let l = ui.label(t("real-minmag")).id;
                    egui::ComboBox::from_id_salt("real-minmag")
                        .selected_text(format!("M ≥ {}", lang.num(st.min_mag, 1)))
                        .show_ui(ui, |ui| {
                            for m in [4.5, 5.0, 5.5, 6.0, 6.5, 7.0] {
                                ui.selectable_value(
                                    &mut st.min_mag,
                                    m,
                                    format!("M ≥ {}", lang.num(m, 1)),
                                );
                            }
                        })
                        .response
                        .labelled_by(l);
                    let busy = st.loading.is_some();
                    if st.source == Source::KandilliCatalog {
                        ui.separator();
                        let max = realquakes::current_year();
                        let l = ui.label(t("real-years")).id;
                        ui.add(crate::clip::WithMenu(
                            egui::DragValue::new(&mut st.years.0)
                                .range(1900..=max)
                                .speed(0.2),
                            lang,
                        ))
                        .labelled_by(l);
                        ui.label("–");
                        ui.add(crate::clip::WithMenu(
                            egui::DragValue::new(&mut st.years.1)
                                .range(1900..=max)
                                .speed(0.2),
                            lang,
                        ))
                        .labelled_by(l);
                        if st.years.0 > st.years.1 {
                            std::mem::swap(&mut st.years.0, &mut st.years.1);
                        }
                    }
                    if ui
                        .add_enabled(!busy, egui::Button::new(t("real-fetch")))
                        .clicked()
                    {
                        fetch = Some(false);
                    }
                    if busy {
                        ui.spinner();
                        let s = st.loading_since.map_or(0, |t| t.elapsed().as_secs());
                        ui.label(
                            RichText::new(lang.t_args("real-waiting", &[("s", s.to_string())]))
                                .small()
                                .weak(),
                        );
                        // The request cannot be interrupted (ureq); we stop
                        // waiting for the reply, and the thread sends it to a
                        // closed channel and ends.
                        if ui.small_button(t("real-cancel")).clicked() {
                            st.loading = None;
                            st.loading_since = None;
                        }
                    }
                });
                if st.source == Source::KandilliCatalog {
                    ui.label(
                        RichText::new(lang.t_args(
                            "real-catalog-note",
                            &[("n", realquakes::CATALOG_MAX.to_string())],
                        ))
                        .small()
                        .weak(),
                    );
                }
                if let Some(e) = &st.error {
                    ui.colored_label(
                        crate::panel::warn_color(),
                        lang.t_args("real-error", &[("e", e.clone())]),
                    );
                }
                if st.none_found && st.loading.is_none() {
                    ui.label(t("real-none-found"));
                }
                if !st.list.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(
                                lang.t_args(
                                    "real-count",
                                    &[("n", lang.num(st.list.len() as f64, 0))],
                                ),
                            )
                            .small()
                            .weak(),
                        );
                        if let Some(at) = st.cached_at {
                            ui.label(
                                RichText::new(lang.t_args(
                                    "real-cached",
                                    &[("date", realquakes::format_utc(at * 1000))],
                                ))
                                .small()
                                .weak(),
                            );
                            if ui
                                .add_enabled(
                                    st.loading.is_none(),
                                    egui::Button::new(RichText::new(t("real-refresh")).small()),
                                )
                                .clicked()
                            {
                                fetch = Some(true);
                            }
                        }
                    });
                    // The catalogue can have thousands of rows: only the
                    // visible ones are drawn.
                    let row_h = ui.text_style_height(&egui::TextStyle::Small)
                        + 2.0 * ui.spacing().button_padding.y
                        + ui.spacing().item_spacing.y;
                    egui::ScrollArea::vertical()
                        .max_height(super::list_height(ui.ctx(), 300.0))
                        .show_rows(ui, row_h, st.list.len(), |ui, rows| {
                            for (i, q) in
                                st.list.iter().enumerate().skip(rows.start).take(rows.len())
                            {
                                let text = format!(
                                    "{} · M{} {} · {} · {} km",
                                    realquakes::format_utc(q.time_ms),
                                    lang.num(q.mag, 1),
                                    q.mag_type,
                                    q.place,
                                    lang.num(q.depth_km, 0)
                                );
                                if ui
                                    .selectable_label(
                                        st.selected == Some(i),
                                        RichText::new(text).small(),
                                    )
                                    .clicked()
                                {
                                    st.selected = Some(i);
                                }
                            }
                        });
                    ui.horizontal(|ui| {
                        let busy = st.applying.is_some();
                        if ui
                            .add_enabled(
                                st.selected.is_some() && !busy,
                                egui::Button::new(t("real-apply")),
                            )
                            .clicked()
                        {
                            apply = st.selected.map(|i| st.list[i].clone());
                            st.compare_after = false;
                        }
                        // Observations (ShakeMap stations) exist only at USGS;
                        // on selection, whether there are station records is
                        // checked in the background.
                        let sel = st.selected.map(|i| &st.list[i]);
                        if let Some(q) = sel.filter(|q| q.detail.is_some()) {
                            let checking = st.checking.as_ref().is_some_and(|(id, _)| *id == q.id);
                            let none = st.stations.get(&q.id) == Some(&Some(false));
                            let b = ui.add_enabled(
                                !busy && !checking && !none,
                                egui::Button::new(t("real-compare")),
                            );
                            let b = if none {
                                b.on_disabled_hover_text(t("real-no-stations-tip"))
                            } else {
                                b.on_hover_text(t("real-compare-tip"))
                            };
                            if b.clicked() {
                                apply = Some(q.clone());
                                st.compare_after = true;
                            }
                            if checking {
                                ui.spinner();
                                ui.label(RichText::new(t("real-checking-stations")).small().weak());
                            } else if none {
                                ui.label(RichText::new(t("real-stations-none")).small().weak())
                                    .on_hover_text(t("real-no-stations-tip"));
                            }
                        }
                        if busy {
                            ui.spinner();
                        }
                    });
                    ui.label(RichText::new(t(st.source_credit())).small().weak());
                }
                if let Some(m) = &st.msg {
                    ui.label(RichText::new(m).small());
                }
                ui.label(RichText::new(t("real-disclaimer")).small().weak());
            });
        self.real.show = open;
        if let Some(refresh) = fetch {
            let (tx, rx) = std::sync::mpsc::channel();
            let (src, min, years, c) = (
                self.real.source,
                self.real.min_mag,
                self.real.years,
                ctx.clone(),
            );
            let _ = std::thread::Builder::new()
                .name("gerçek-depremler".into())
                .spawn(move || {
                    let _ = tx.send(realquakes::fetch(src, min, years, refresh));
                    c.request_repaint();
                });
            self.real.loading = Some(rx);
            self.real.loading_since = Some(std::time::Instant::now());
            self.real.msg = None;
        }
        // Selected USGS earthquake: station record check (once, in the
        // background).
        let check = self
            .real
            .selected
            .and_then(|i| self.real.list.get(i))
            .and_then(|q| {
                let url = q.detail.clone()?;
                let known = self.real.stations.contains_key(&q.id);
                let running = self
                    .real
                    .checking
                    .as_ref()
                    .is_some_and(|(id, _)| *id == q.id);
                (!known && !running).then(|| (q.id.clone(), url))
            });
        if let Some((id, url)) = check {
            let (tx, rx) = std::sync::mpsc::channel();
            let c = ctx.clone();
            let _ = std::thread::Builder::new()
                .name("istasyon-denetimi".into())
                .spawn(move || {
                    let has = realquakes::check_stations(&url).unwrap_or_else(|e| {
                        log::warn!("ShakeMap istasyon denetimi yapılamadı: {e}");
                        None
                    });
                    let _ = tx.send(has);
                    c.request_repaint();
                });
            self.real.checking = Some((id, rx));
        }
        if let Some(q) = apply {
            // USGS: moment tensor from the detail (in the background); EMSC:
            // none.
            let (tx, rx) = std::sync::mpsc::channel();
            let c = ctx.clone();
            let _ = std::thread::Builder::new()
                .name("moment-tensörü".into())
                .spawn(move || {
                    // USGS: moment tensor + ShakeMap rupture model.
                    let d = match &q.detail {
                        Some(u) => realquakes::fetch_detail(u),
                        None => Ok(realquakes::Detail::default()),
                    };
                    let _ = tx.send((q, d));
                    c.request_repaint();
                });
            self.real.applying = Some(rx);
        }
    }

    /// Transfers the selected earthquake to the draft.
    fn real_apply(&mut self, rq: &RealQuake, detail: Result<realquakes::Detail, String>) {
        let lang = self.lang;
        let mut q = Quake::new((rq.lon, rq.lat));
        q.mw = rq.mag;
        q.depth_km = rq.depth_km.max(1.0);
        // Setting (module note).
        let hit = self
            .slab
            .as_deref()
            .and_then(|s| s.locate(rq.lon, rq.lat, q.depth_km, Setting::Interface));
        q.setting = match hit {
            Some(h)
                if (h.geometry.depth_km - q.depth_km).abs() <= 20.0
                    && q.depth_km <= limits::INTERFACE_DEPTH.1 =>
            {
                Setting::Interface
            }
            Some(h) if q.depth_km > 40.0 && q.depth_km >= h.geometry.depth_km - 10.0 => {
                Setting::Intraslab
            }
            _ if q.depth_km <= limits::CRUST_DEPTH.1 => Setting::ShallowCrust,
            _ => Setting::Intraslab,
        };
        let mut detail = detail.unwrap_or_else(|e| {
            log::warn!("olay ayrıntısı alınamadı: {e}");
            realquakes::Detail::default()
        });
        // If there is a ShakeMap rupture model the fault comes from it; the
        // nodal plane is the one closest to the rupture (resolves the two-plane
        // ambiguity).
        let rupture = realquakes::rupture_geometry(
            &detail.quads,
            &detail.planes,
            (rq.lon, rq.lat),
            q.depth_km,
        );
        let np = rupture
            .as_ref()
            .map(|(_, p)| *p)
            .or(detail.planes.first().copied());
        let mut segments = 0;
        if let Some((g, p)) = &rupture {
            q.rake = p.rake;
            q.fault = FaultType::from_rake(p.rake);
            match g {
                Geometry::Trace {
                    branches,
                    dip,
                    width,
                    hypo_down,
                } => {
                    q.trace = seismira_core::quake::Trace::branched(branches);
                    segments = q.trace.map_or(0, |t| t.segments());
                    q.dip = *dip;
                    q.hypo_down = *hypo_down;
                    let len: f64 = branches
                        .iter()
                        .flat_map(|b| b.windows(2))
                        .map(|w| seismira_core::geo::distance_km(w[0], w[1]))
                        .sum();
                    q.rupture_km = Some([len.round(), width.round().max(1.0)]);
                }
                Geometry::Plane {
                    strike,
                    dip,
                    length,
                    width,
                    hypo_along,
                    hypo_down,
                } => {
                    segments = 1;
                    q.strike = strike.round().rem_euclid(360.0);
                    q.dip = dip.round().clamp(1.0, 90.0);
                    q.hypo_along = *hypo_along;
                    q.hypo_down = *hypo_down;
                    q.rupture_km = Some([length.round().max(1.0), width.round().max(1.0)]);
                }
            }
            // The interface model requires a reverse fault (Parker et al.
            // 2020).
            if q.setting == Setting::Interface && q.fault != FaultType::Reverse {
                q.rake = 90.0;
                q.fault = FaultType::Reverse;
            }
        }
        match (q.setting, np, hit) {
            _ if rupture.is_some() => {}
            // Interface: slab geometry, reverse fault (CY / Parker interface).
            (Setting::Interface, _, Some(h)) => {
                q.strike = h.geometry.strike.round().rem_euclid(360.0);
                q.dip = h.geometry.dip.round().max(1.0);
                q.rake = 90.0;
                q.fault = FaultType::Reverse;
            }
            (_, Some(p), _) => {
                q.strike = p.strike.rem_euclid(360.0);
                q.dip = p.dip.clamp(1.0, 90.0);
                q.rake = p.rake;
                q.fault = FaultType::from_rake(p.rake);
            }
            _ => {}
        }
        self.cancel_sim();
        // The model weights are the user's choice: kept.
        q.gmm_weights = self.draft.quake.gmm_weights;
        self.draft.quake = q;
        self.draft.has_epicenter = true;
        self.draft.preset = None;
        self.draft.drawing = None;
        self.draft.drawing_branch = false;
        self.map.center_on((rq.lon, rq.lat));
        let stations = std::mem::take(&mut detail.stations);
        let n_stations = stations.len();
        self.observed.set((rq.lon, rq.lat), &rq.place, stations);
        let mut msg = lang.t_args(
            "real-applied",
            &[
                ("place", rq.place.clone()),
                (
                    "setting",
                    lang.t(match q.setting {
                        Setting::ShallowCrust => "setting-crust",
                        Setting::Interface => "setting-interface",
                        Setting::Intraslab => "setting-intraslab",
                    }),
                ),
            ],
        );
        if !rq.is_mw() {
            msg.push(' ');
            msg.push_str(&lang.t_args("real-not-mw", &[("t", rq.mag_type.clone())]));
        }
        msg.push(' ');
        if segments > 0 {
            msg.push_str(&lang.t_args("real-rupture-used", &[("n", lang.num(segments as f64, 0))]));
        } else {
            msg.push_str(&lang.t(if np.is_some() {
                "real-mt-used"
            } else {
                "real-mt-none"
            }));
        }
        if n_stations > 0 {
            msg.push(' ');
            msg.push_str(&lang.t_args("real-stations", &[("n", lang.num(n_stations as f64, 0))]));
        } else if self.real.compare_after {
            msg.push(' ');
            msg.push_str(&lang.t("real-no-stations"));
        }
        self.real.msg = Some(msg);
    }
}

impl RealState {
    fn source_credit(&self) -> &'static str {
        self.list
            .first()
            .map_or(self.source, |q| q.source)
            .credit_key()
    }
}
