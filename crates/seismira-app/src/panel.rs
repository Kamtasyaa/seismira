//! Right panel: earthquake settings and validity warnings (CLAUDE.md Section
//! 6).

use eframe::egui::{self, Color32, RichText};
use seismira_core::gmpe::ngaw2::{MODELS, Model, Weights};
use seismira_core::quake::{FaultType, Issue, Quake, Setting, Trace, limits};
use seismira_core::shaking::has_gmpe;
use seismira_core::slab::{self, Slab2};
use seismira_core::source::Fault;
use seismira_core::warning::Network;

use crate::i18n::Lang;

/// Colour of a blocking / warning input issue (darkened in the light theme,
/// [`crate::theme::readable`]).
fn block_color() -> Color32 {
    crate::theme::readable(Color32::from_rgb(0xFF, 0x6B, 0x6B))
}

pub(crate) fn warn_color() -> Color32 {
    crate::theme::readable(Color32::from_rgb(0xE8, 0xB4, 0x4C))
}

/// Draft earthquake in the panel. Start is disabled until an epicentre is
/// chosen.
pub struct Draft {
    pub quake: Quake,
    pub has_epicenter: bool,
    /// Selected built-in scenario (id); dropped when an input is changed by
    /// hand.
    pub preset: Option<String>,
    /// Fault trace being drawn on the map (longitude, latitude); `None`: not
    /// drawing.
    pub drawing: Option<Vec<(f64, f64)>>,
    /// The drawing becomes a new branch of the existing trace.
    pub drawing_branch: bool,
    /// Station network of the hypothetical early warning. Not part of the
    /// earthquake: changing it does not restart the simulation.
    pub network: Network,
}

impl Draft {
    /// Finishes the drawing: with at least 2 points it becomes a trace (at most
    /// [`seismira_core::quake::MAX_TRACE_POINTS`]) or a new branch of the
    /// existing one. `true` if the trace changed.
    pub fn finish_drawing(&mut self) -> bool {
        let max = self.max_drawing_points();
        let branch = std::mem::take(&mut self.drawing_branch);
        let Some(mut pts) = self.drawing.take() else {
            return false;
        };
        pts.truncate(max);
        let trace = match self.quake.trace {
            Some(t) if branch => t.with_branch(&pts),
            _ => Trace::new(&pts),
        };
        let Some(trace) = trace else {
            return false;
        };
        self.set_trace(trace);
        true
    }

    /// Number of points the current drawing may have.
    pub fn max_drawing_points(&self) -> usize {
        match self.quake.trace {
            Some(t) if self.drawing_branch => t.free_points(),
            _ => seismira_core::quake::MAX_TRACE_POINTS,
        }
    }

    /// Sets the fault trace; if there is no epicentre it is placed in the
    /// middle of the first branch.
    pub fn set_trace(&mut self, trace: Trace) {
        self.quake.trace = Some(trace);
        if !self.has_epicenter {
            self.quake.epicenter = trace_midpoint(trace.branches()[0]);
            self.has_epicenter = true;
        }
        self.preset = None;
        self.drawing = None;
        self.drawing_branch = false;
    }
}

/// Midpoint of the polyline along its length (geodesic).
fn trace_midpoint(pts: &[(f64, f64)]) -> (f64, f64) {
    use seismira_core::geo;
    let lens: Vec<(f64, f64)> = pts
        .windows(2)
        .map(|w| geo::distance_azimuth(w[0], w[1]))
        .collect();
    let mut half = lens.iter().map(|l| l.0).sum::<f64>() / 2.0;
    for (w, (km, az)) in pts.windows(2).zip(lens) {
        if half <= km {
            return geo::destination(w[0], az, half);
        }
        half -= km;
    }
    pts[pts.len() - 1]
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            quake: Quake::new((0.0, 0.0)),
            has_epicenter: false,
            preset: None,
            drawing: None,
            drawing_branch: false,
            network: Network::default(),
        }
    }
}

pub enum Action {
    None,
    /// The draft changed (the running simulation is cancelled).
    Changed,
    /// A built-in scenario was selected: the draft changed, move the map to the
    /// epicentre.
    Preset,
    Start,
    /// Close the running simulation (so that clicking the map can choose an
    /// epicentre again).
    Stop,
}

/// Number box with the decimal separator of the language (with a right-click
/// menu, [`crate::clip`]).
fn number<'a>(
    lang: Lang,
    v: &'a mut f64,
    range: std::ops::RangeInclusive<f64>,
    decimals: usize,
    speed: f64,
) -> crate::clip::WithMenu<egui::DragValue<'a>> {
    crate::clip::WithMenu(
        egui::DragValue::new(v)
            .range(range)
            .speed(speed)
            .custom_formatter(move |v, _| lang.num(v, decimals))
            .custom_parser(|s| s.trim().replace(',', ".").parse().ok()),
        lang,
    )
}

fn setting_key(s: Setting) -> &'static str {
    match s {
        Setting::ShallowCrust => "setting-crust",
        Setting::Interface => "setting-interface",
        Setting::Intraslab => "setting-intraslab",
    }
}

fn fault_key(f: FaultType) -> &'static str {
    match f {
        FaultType::StrikeSlip => "fault-ss",
        FaultType::Normal => "fault-normal",
        FaultType::Reverse => "fault-reverse",
    }
}

pub fn issue_text(lang: Lang, issue: Issue) -> String {
    match issue {
        Issue::MwOutOfRange { min, max } => lang.t_args(
            "issue-mw",
            &[("min", lang.num(min, 1)), ("max", lang.num(max, 1))],
        ),
        Issue::DepthOutOfRange { min, max } => lang.t_args(
            "issue-depth",
            &[("min", lang.num(min, 0)), ("max", lang.num(max, 0))],
        ),
        Issue::InterfaceNotReverse => lang.t("issue-interface"),
        Issue::DeepFocus { max } => lang.t_args("issue-deep", &[("max", lang.num(max, 0))]),
        Issue::BadGeometry => lang.t("issue-geometry"),
        Issue::RuptureSizeExtrapolated { max } => {
            lang.t_args("issue-rupture-size", &[("max", lang.num(max, 1))])
        }
        Issue::ZtorOutOfRange { ztor, max } => lang.t_args(
            "issue-ztor",
            &[("ztor", lang.num(ztor, 1)), ("max", lang.num(max, 0))],
        ),
        Issue::RuptureSizeInvalid { max_l, max_w } => lang.t_args(
            "issue-rupture-invalid",
            &[("l", lang.num(max_l, 0)), ("w", lang.num(max_w, 0))],
        ),
        Issue::RuptureWidthClamped { width } => {
            lang.t_args("issue-rupture-clamped", &[("w", lang.num(width, 0))])
        }
        Issue::RuptureAreaUnusual { ratio } => lang.t_args(
            "issue-rupture-area",
            &[("r", lang.num(ratio, if ratio < 1.0 { 2 } else { 1 }))],
        ),
        Issue::StableContinental => lang.t("issue-stable"),
        Issue::TraceInvalid { max_l } => lang.t_args("issue-trace", &[("l", lang.num(max_l, 0))]),
        Issue::EpicenterOffTrace { km } => {
            lang.t_args("issue-epicenter-off-trace", &[("km", lang.num(km, 0))])
        }
    }
}

/// Subduction: the Slab2 slab beneath the epicentre, the Parker region and, for
/// an interface earthquake, "apply slab geometry" (strike, dip, hypocentre
/// depth = slab surface, rake 90°). The values are a suggestion; the user can
/// change them afterwards (docs/arayuz.md).
fn slab_section(ui: &mut egui::Ui, lang: Lang, q: &mut Quake, slab: &Slab2) {
    let (lon, lat) = q.epicenter;
    // The slab nearest the hypocentre depth, regardless of the setting (for
    // intraslab, also to show that the hypocentre is above the slab).
    let Some(hit) = slab.locate(lon, lat, q.depth_km, Setting::Interface) else {
        // A warning (not a grey note): an interface / intraslab earthquake is
        // unlikely where there is no slab. Not blocked: Slab2 does not cover
        // every zone (e.g. the Cyprus and Gibraltar arcs).
        ui.label(
            RichText::new(format!("⚠ {}", lang.t("slab-none")))
                .small()
                .color(warn_color()),
        );
        return;
    };
    let code = slab.code(hit.zone);
    let g = hit.geometry;
    let region = slab::parker_region(code, lon, lat);
    ui.label(
        RichText::new(lang.t_args(
            "slab-info",
            &[
                ("zone", lang.t(&format!("slab-zone-{code}"))),
                ("d", lang.num(g.depth_km, 0)),
                ("strike", lang.num(g.strike, 0)),
                ("dip", lang.num(g.dip, 0)),
            ],
        ))
        .small(),
    );
    ui.label(
        RichText::new(lang.t_args(
            "slab-region",
            &[("region", lang.t(&format!("parker-region-{}", region.key())))],
        ))
        .small()
        .weak(),
    );
    match q.setting {
        Setting::Interface => {
            let (lo, hi) = limits::INTERFACE_DEPTH;
            if (lo..=hi).contains(&g.depth_km) {
                if ui.button(lang.t("slab-apply")).clicked() {
                    q.strike = (g.strike.round()).rem_euclid(360.0);
                    q.dip = g.dip.round().max(1.0);
                    q.depth_km = g.depth_km.round().clamp(lo, hi);
                    q.rake = 90.0;
                    q.fault = FaultType::Reverse;
                }
            } else {
                ui.label(
                    RichText::new(format!(
                        "⚠ {}",
                        lang.t_args(
                            "slab-too-deep",
                            &[("d", lang.num(g.depth_km, 0)), ("max", lang.num(hi, 0))]
                        )
                    ))
                    .small()
                    .color(warn_color()),
                );
            }
        }
        Setting::Intraslab if q.depth_km < g.depth_km - 10.0 => {
            ui.label(
                RichText::new(format!(
                    "⚠ {}",
                    lang.t_args("slab-above", &[("d", lang.num(g.depth_km, 0))])
                ))
                .small()
                .color(warn_color()),
            );
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
pub fn ui(
    ui: &mut egui::Ui,
    lang: Lang,
    draft: &mut Draft,
    presets: &[crate::scenarios::Preset],
    slab: Option<&Slab2>,
    issues: &[Issue],
    can_run: bool,
    running: bool,
) -> Action {
    let t = |k| lang.t(k);
    let mut action = Action::None;

    // Built-in scenarios (the validation earthquakes of Section 14).
    if !presets.is_empty() {
        let selected = draft
            .preset
            .as_ref()
            .and_then(|id| presets.iter().find(|p| &p.id == id));
        let label = selected.map_or_else(|| t("scenario-custom"), |p| lang.t(&p.name_key()));
        let mut chosen = None;
        ui.horizontal(|ui| {
            let label_id = ui.label(t("scenario")).id;
            // A long scenario name must not widen the box (and the
            // right-aligned panel): selected text that does not fit is
            // shortened with "…"; the full name is in the list.
            egui::ComboBox::from_id_salt("scenario")
                .selected_text(label)
                .width(ui.available_width())
                .wrap_mode(egui::TextWrapMode::Truncate)
                .show_ui(ui, |ui| {
                    for p in presets {
                        let on = selected.is_some_and(|s| s.id == p.id);
                        if ui.selectable_label(on, lang.t(&p.name_key())).clicked() {
                            chosen = Some(p);
                        }
                    }
                })
                .response
                .labelled_by(label_id);
        });
        if let Some(p) = chosen {
            // The model weights are the user's choice, not the scenario's:
            // kept.
            draft.quake = Quake {
                gmm_weights: draft.quake.gmm_weights,
                ..p.quake
            };
            draft.has_epicenter = true;
            draft.preset = Some(p.id.clone());
            action = Action::Preset;
        }
        if draft.preset.is_some() {
            ui.label(RichText::new(t("scenario-note")).small().weak());
        }
        ui.add_space(4.0);
    }

    let before = draft.quake;
    let (mut finish_drawing, mut cancel_drawing) = (false, false);
    let q = &mut draft.quake;

    egui::Grid::new("quake-main")
        .num_columns(2)
        .spacing([10.0, 8.0])
        .show(ui, |ui| {
            let l = ui.label(t("lat")).id;
            if ui
                .add(number(lang, &mut q.epicenter.1, -90.0..=90.0, 3, 0.01))
                .labelled_by(l)
                .changed()
            {
                draft.has_epicenter = true;
            }
            ui.end_row();
            let l = ui.label(t("lon")).id;
            if ui
                .add(number(lang, &mut q.epicenter.0, -180.0..=180.0, 3, 0.01))
                .labelled_by(l)
                .changed()
            {
                draft.has_epicenter = true;
            }
            ui.end_row();

            let l = ui.label(t("mw")).id;
            // The range of the box is wider than the validity range: an
            // out-of-range value can be entered but is explicitly warned about
            // and blocked.
            ui.add(number(lang, &mut q.mw, 3.0..=9.9, 1, 0.02))
                .labelled_by(l);
            ui.end_row();
            let l = ui.label(t("depth")).id;
            ui.add(number(lang, &mut q.depth_km, 0.0..=800.0, 0, 0.5))
                .labelled_by(l);
            ui.end_row();

            let l = ui.label(t("setting")).id;
            egui::ComboBox::from_id_salt("setting")
                .selected_text(t(setting_key(q.setting)))
                // Fit into the cell in a narrow panel (see
                // `panel_content_fits`).
                .width(ui.available_width())
                .wrap_mode(egui::TextWrapMode::Truncate)
                .show_ui(ui, |ui| {
                    for s in [
                        Setting::ShallowCrust,
                        Setting::Interface,
                        Setting::Intraslab,
                    ] {
                        ui.selectable_value(&mut q.setting, s, t(setting_key(s)));
                    }
                })
                .response
                .labelled_by(l);
            ui.end_row();

            let l_fault = ui.label(t("fault")).id;
            let mut fault = q.fault;
            egui::ComboBox::from_id_salt("fault")
                .selected_text(t(fault_key(fault)))
                // Fit into the cell in a narrow panel (see
                // `panel_content_fits`).
                .width(ui.available_width())
                .wrap_mode(egui::TextWrapMode::Truncate)
                .show_ui(ui, |ui| {
                    for f in [FaultType::StrikeSlip, FaultType::Normal, FaultType::Reverse] {
                        ui.selectable_value(&mut fault, f, t(fault_key(f)));
                    }
                })
                .response
                .labelled_by(l_fault);
            if fault != q.fault {
                q.fault = fault;
                (q.dip, q.rake) = fault.default_dip_rake();
            }
            ui.end_row();
        });

    if q.setting != Setting::ShallowCrust && draft.has_epicenter {
        ui.add_space(4.0);
        match slab {
            Some(slab) => slab_section(ui, lang, q, slab),
            None => {
                ui.label(
                    RichText::new(format!("ⓘ {}", t("slab-missing")))
                        .small()
                        .weak(),
                );
            }
        }
    }

    ui.add_space(4.0);
    egui::CollapsingHeader::new(t("fault-geometry"))
        .default_open(true)
        .show(ui, |ui| {
            egui::Grid::new("quake-geom")
                .num_columns(2)
                .spacing([10.0, 8.0])
                .show(ui, |ui| {
                    // If there is a fault trace the strike is the direction of
                    // each segment: the field is not used and is shown
                    // disabled.
                    let l = ui.label(t("strike")).id;
                    let r = ui
                        .add_enabled(
                            q.trace.is_none(),
                            number(lang, &mut q.strike, 0.0..=360.0, 0, 1.0),
                        )
                        .labelled_by(l);
                    if r.changed() {
                        q.strike = q.strike.rem_euclid(360.0);
                    }
                    ui.end_row();
                    let l = ui.label(t("dip")).id;
                    ui.add(number(lang, &mut q.dip, 0.0..=90.0, 0, 0.5))
                        .labelled_by(l);
                    ui.end_row();
                    let l = ui.label(t("rake")).id;
                    // The computation uses the fault type; when the angle
                    // changes the type follows it (CY14 definition), the dip
                    // stays as it is.
                    if ui
                        .add(number(lang, &mut q.rake, -180.0..=180.0, 0, 1.0))
                        .labelled_by(l)
                        .changed()
                    {
                        q.fault = FaultType::from_rake(q.rake);
                    }
                    ui.end_row();
                });
            if let Some(tr) = q.trace {
                let r = seismira_core::rupture::Rupture::from_quake(q);
                let branches = tr.branches();
                ui.label(
                    RichText::new(lang.t_args(
                        if branches.len() > 1 {
                            "trace-info-branches"
                        } else {
                            "trace-info"
                        },
                        &[
                            ("b", lang.num(branches.len() as f64, 0)),
                            ("n", lang.num(tr.segments() as f64, 0)),
                            ("l", lang.num(r.length, 0)),
                        ],
                    ))
                    .small(),
                );
                // Segment table: length, strike; optional separate dip.
                egui::CollapsingHeader::new(lang.t_args(
                    "trace-segments",
                    &[("n", lang.num(tr.segments() as f64, 0))],
                ))
                .id_salt("trace-segments")
                .default_open(false)
                .show(ui, |ui| {
                    let mut edited = Some(tr);
                    // First segment of each branch, for the headings.
                    let mut starts = Vec::new();
                    let mut first = 0;
                    for b in &branches {
                        starts.push(first);
                        first += b.len() - 1;
                    }
                    // Two columns: "n. length · strike" and the separate dip
                    // (to fit in a narrow panel, `panel_content_fits`).
                    egui::Grid::new("trace-seg-grid")
                        .num_columns(2)
                        .spacing([8.0, 4.0])
                        .show(ui, |ui| {
                            ui.label(RichText::new(t("trace-seg-header")).small().weak());
                            ui.label(RichText::new(t("trace-seg-dip")).small().weak());
                            ui.end_row();
                            for (i, f) in r.segments.iter().enumerate() {
                                if branches.len() > 1
                                    && let Ok(k) = starts.binary_search(&i)
                                {
                                    ui.label(
                                        RichText::new(lang.t_args(
                                            "trace-branch",
                                            &[("n", lang.num((k + 1) as f64, 0))],
                                        ))
                                        .strong(),
                                    );
                                    if ui
                                        .small_button("✕")
                                        .on_hover_text(t("trace-branch-remove"))
                                        .clicked()
                                    {
                                        edited = tr.without_branch(k);
                                    }
                                    ui.end_row();
                                }
                                ui.label(format!(
                                    "{}. {} km · {}°",
                                    i + 1,
                                    lang.num(f.length, 0),
                                    lang.num(f.strike, 0)
                                ));
                                ui.horizontal(|ui| {
                                    let mut own = tr.segment_dip(i).is_some();
                                    if ui
                                        .checkbox(&mut own, "")
                                        .on_hover_text(t("trace-seg-own-dip"))
                                        .changed()
                                    {
                                        let mut e = tr;
                                        e.set_segment_dip(i, own.then_some(q.dip));
                                        edited = Some(e);
                                    }
                                    let mut d = tr.segment_dip(i).unwrap_or(q.dip);
                                    if ui
                                        .add_enabled(own, number(lang, &mut d, 1.0..=90.0, 0, 0.5))
                                        .changed()
                                    {
                                        let mut e = tr;
                                        e.set_segment_dip(i, Some(d));
                                        edited = Some(e);
                                    }
                                });
                                ui.end_row();
                            }
                        });
                    q.trace = edited;
                });
                if ui.button(t("trace-remove")).clicked() {
                    q.trace = None;
                }
            }
            // Drawing the fault trace on the map (Section 6: position from the
            // map).
            match &mut draft.drawing {
                Some(pts) => {
                    ui.label(
                        RichText::new(
                            lang.t_args("trace-drawing", &[("n", lang.num(pts.len() as f64, 0))]),
                        )
                        .small(),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(pts.len() >= 2, egui::Button::new(t("trace-finish")))
                            .clicked()
                        {
                            finish_drawing = true;
                        }
                        if ui
                            .add_enabled(!pts.is_empty(), egui::Button::new(t("trace-undo")))
                            .clicked()
                        {
                            pts.pop();
                        }
                        if ui.button(t("trace-cancel")).clicked() {
                            cancel_drawing = true;
                        }
                    });
                }
                None => {
                    let key = if q.trace.is_some() {
                        "trace-redraw"
                    } else {
                        "trace-draw"
                    };
                    if ui
                        .add_enabled(!running, egui::Button::new(t(key)))
                        .clicked()
                    {
                        draft.drawing = Some(Vec::new());
                        draft.drawing_branch = false;
                        action = Action::Stop;
                    }
                    // A branch needs at least two free points.
                    if let Some(tr) = q.trace
                        && ui
                            .add_enabled(
                                !running && tr.free_points() >= 2,
                                egui::Button::new(t("trace-add-branch")),
                            )
                            .clicked()
                    {
                        draft.drawing = Some(Vec::new());
                        draft.drawing_branch = true;
                        action = Action::Stop;
                    }
                }
            }
        });

    egui::CollapsingHeader::new(t("advanced"))
        .default_open(false)
        .show(ui, |ui| {
            // Label on top, slider below: fits in a narrow panel too (a long
            // label + slider on the same row overflowed the panel; see
            // `panel_content_fits`, 2026-11-24).
            let slider = |ui: &mut egui::Ui, key: &str, value: &mut f64| {
                let l = ui.label(lang.t(key)).id;
                // Value box and spacing ~65 px.
                ui.spacing_mut().slider_width = (ui.available_width() - 70.0).max(40.0);
                let mut pct = *value * 100.0;
                if ui
                    .add(
                        egui::Slider::new(&mut pct, 0.0..=100.0)
                            .integer()
                            // Round only when the user moves it: the default
                            // (Always) wrote the current value as an integer in
                            // every frame and counted as "changed"; a built-in
                            // scenario (e.g. 44.9%) dropped to "Custom"
                            // (2026-11-23).
                            .clamping(egui::SliderClamping::Edits)
                            .suffix(" %"),
                    )
                    .labelled_by(l)
                    .changed()
                {
                    *value = pct / 100.0;
                }
                ui.add_space(4.0);
            };
            // With a fault trace the hypocentre's position along the trace
            // comes from the epicentre.
            ui.add_enabled_ui(q.trace.is_none(), |ui| {
                slider(ui, "hypo-along", &mut q.hypo_along);
            });
            slider(ui, "hypo-down", &mut q.hypo_down);
            // Rupture size: automatic (WC94 / TMG17) or manual. Switching to
            // manual starts from the current automatic values.
            let mut manual = q.rupture_km.is_some();
            if ui.checkbox(&mut manual, t("rupture-manual")).changed() {
                q.rupture_km = manual.then(|| {
                    let auto = Fault::from_quake(&Quake {
                        rupture_km: None,
                        ..*q
                    });
                    [auto.length.round(), auto.width.round()]
                });
            }
            // With a fault trace the length box shows the actual length of the
            // trace (the stored single-plane length is not used and must not
            // confuse).
            let trace_len = q.trace.map(|_| {
                seismira_core::rupture::Rupture::from_quake(q)
                    .length
                    .round()
            });
            if let Some([l, w]) = &mut q.rupture_km {
                egui::Grid::new("quake-rupture")
                    .num_columns(2)
                    .spacing([10.0, 8.0])
                    .show(ui, |ui| {
                        let (max_l, max_w) = seismira_core::quake::limits::RUPTURE_MAX_KM;
                        let id = ui.label(t("rupture-length")).id;
                        // With a fault trace the length comes from the trace:
                        // the box shows it and cannot be edited.
                        match trace_len {
                            Some(mut tl) => ui.add_enabled(
                                false,
                                number(lang, &mut tl, 1.0..=max_l, 0, 1.0).suffix(" km"),
                            ),
                            None => ui.add(number(lang, l, 1.0..=max_l, 0, 1.0).suffix(" km")),
                        }
                        .labelled_by(id);
                        ui.end_row();
                        let id = ui.label(t("rupture-width")).id;
                        ui.add(number(lang, w, 1.0..=max_w, 0, 0.5).suffix(" km"))
                            .labelled_by(id);
                        ui.end_row();
                    });
            }
            let f = seismira_core::rupture::Rupture::from_quake(q);
            ui.label(
                RichText::new(lang.t_args(
                    "rupture-size",
                    &[
                        ("l", lang.num(f.length, 0)),
                        ("w", lang.num(f.width, 0)),
                        ("ztor", lang.num(f.ztor, 1)),
                    ],
                ))
                .weak(),
            );
            // Hypothetical early warning: station network.
            ui.add_space(6.0);
            let l = ui.label(t("eew-network")).id;
            egui::ComboBox::from_id_salt("eew-network")
                .selected_text(t(network_key(draft.network)))
                .width(ui.available_width())
                .wrap_mode(egui::TextWrapMode::Truncate)
                .show_ui(ui, |ui| {
                    for n in Network::ALL {
                        ui.selectable_value(&mut draft.network, n, t(network_key(n)));
                    }
                })
                .response
                .labelled_by(l);
            let note = match draft.network {
                Network::Dense => "eew-dense-note",
                Network::Sparse => "eew-sparse-note",
                Network::Off => "eew-none-note",
            };
            ui.label(RichText::new(t(note)).small().weak());
        });

    if q.setting == seismira_core::quake::Setting::ShallowCrust {
        gmm_section(ui, lang, q);
    }

    if cancel_drawing {
        draft.drawing = None;
        draft.drawing_branch = false;
    }
    if finish_drawing {
        draft.finish_drawing();
    }
    if draft.quake != before {
        action = Action::Changed;
        draft.preset = None;
    }

    ui.add_space(8.0);
    for &issue in issues {
        let (icon, color) = if issue.blocks() {
            ("⛔", block_color())
        } else {
            ("⚠", warn_color())
        };
        ui.label(RichText::new(format!("{icon} {}", issue_text(lang, issue))).color(color));
    }
    if !has_gmpe(&draft.quake) {
        ui.label(RichText::new(format!("ⓘ {}", t("no-gmpe"))).color(warn_color()));
    }
    if !draft.has_epicenter {
        ui.label(RichText::new(t("start-needs-epicenter")).weak());
    }

    ui.add_space(8.0);
    let start = egui::Button::new(RichText::new(t("button-start")).size(15.0))
        .min_size(egui::vec2(140.0, 34.0));
    ui.horizontal(|ui| {
        let clicked = ui
            .scope(|ui| {
                crate::theme::primary_button(ui);
                ui.add_enabled(can_run, start).clicked()
            })
            .inner;
        if clicked {
            action = Action::Start;
        }
        if running && ui.button(t("button-stop")).clicked() {
            action = Action::Stop;
        }
    });
    if running {
        ui.label(RichText::new(t("running-hint")).small().weak());
    }
    ui.add_space(8.0);
    ui.label(RichText::new(t("ranges-note")).small().weak());
    action
}

/// Translation key of the early warning network.
pub fn network_key(n: Network) -> &'static str {
    match n {
        Network::Dense => "eew-dense",
        Network::Sparse => "eew-sparse",
        Network::Off => "eew-none",
    }
}

/// Translation key for the model weights.
fn gmm_key(m: Model) -> &'static str {
    match m {
        Model::Ask14 => "gmm-ask14",
        Model::Bssa14 => "gmm-bssa14",
        Model::Cb14 => "gmm-cb14",
        Model::Cy14 => "gmm-cy14",
        Model::Asb14 => "gmm-asb14",
    }
}

/// List of the weighted models with their share: "ASK14 25%, …" (for the
/// report).
pub fn gmm_weights_text(lang: Lang, w: &Weights) -> String {
    MODELS
        .iter()
        .filter(|&&m| w.get(m) > 0.0)
        .map(|&m| {
            lang.t_args(
                "gmm-share",
                &[
                    ("model", m.code().to_string()),
                    ("p", lang.num(w.share(m) * 100.0, 0)),
                ],
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Weights of the shallow crustal ground motion models (logic tree). Default:
/// the four NGA-West2 models equal, ASB14 off (CLAUDE.md Section 7). Not all
/// weights can be set to zero: if the last active model is switched off, the
/// change is undone.
fn gmm_section(ui: &mut egui::Ui, lang: Lang, q: &mut Quake) {
    let t = |k: &str| lang.t(k);
    egui::CollapsingHeader::new(t("gmm-models"))
        .default_open(false)
        .show(ui, |ui| {
            let before = q.gmm_weights;
            ui.label(RichText::new(t("gmm-help")).small().weak());
            ui.add_space(4.0);
            for m in MODELS {
                let l = ui.label(t(gmm_key(m))).id;
                ui.spacing_mut().slider_width = (ui.available_width() - 120.0).max(40.0);
                ui.horizontal(|ui| {
                    let mut pct = q.gmm_weights.get(m) * 100.0;
                    if ui
                        .add(
                            egui::Slider::new(&mut pct, 0.0..=100.0)
                                .integer()
                                .clamping(egui::SliderClamping::Edits),
                        )
                        .labelled_by(l)
                        .changed()
                    {
                        q.gmm_weights.set(m, pct / 100.0);
                    }
                    ui.label(
                        RichText::new(lang.t_args(
                            "gmm-share-short",
                            &[("p", lang.num(q.gmm_weights.share(m) * 100.0, 0))],
                        ))
                        .weak(),
                    );
                });
                ui.add_space(2.0);
            }
            if !q.gmm_weights.any() {
                q.gmm_weights = before;
            }
            ui.label(RichText::new(t("gmm-asb14-note")).small().weak());
            if q.gmm_weights != Weights::default() && ui.button(t("gmm-reset")).clicked() {
                q.gmm_weights = Weights::default();
            }
        });
}

#[cfg(test)]
mod preset_tests {
    use super::*;
    use egui_kittest::kittest::Queryable;

    /// In the frames after a built-in scenario is selected, no widget may
    /// change the earthquake by itself (otherwise the selection drops to
    /// "Custom").
    #[test]
    fn scenario_selection_kept_across_frames() {
        let path = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/scenarios/scenarios.json"
        ));
        let presets = crate::scenarios::load(path).unwrap();
        for p in &presets {
            let draft = Draft {
                quake: p.quake,
                has_epicenter: true,
                preset: Some(p.id.clone()),
                drawing: None,
                ..Draft::default()
            };
            let mut h = egui_kittest::Harness::builder()
                .with_context_setup(|ctx| {
                    crate::fonts::install(ctx, &crate::paths::assets_dir(), Lang::Tr);
                })
                .build_ui_state(
                    |ui, draft: &mut Draft| {
                        let issues = seismira_core::quake::validate(&draft.quake);
                        super::ui(ui, Lang::Tr, draft, &presets, None, &issues, true, false);
                    },
                    draft,
                );
            h.run();
            h.get_by_label("İleri seviye").click();
            for _ in 0..3 {
                h.step();
            }
            let draft = h.state();
            assert_eq!(draft.quake, p.quake, "{}: deprem değişti", p.id);
            assert_eq!(draft.preset.as_deref(), Some(p.id.as_str()), "{}", p.id);
        }
    }

    /// Finishing the drawing: at least 2 points become a trace; without an
    /// epicentre it is placed in the middle of the trace along its length;
    /// nothing happens with a single point.
    #[test]
    fn finishing_drawing() {
        let mut d = Draft {
            drawing: Some(vec![(30.0, 40.0)]),
            ..Draft::default()
        };
        assert!(!d.finish_drawing());
        assert!(d.quake.trace.is_none() && d.drawing.is_none());
        let (a, b) = ((30.0, 40.0), (31.0, 40.0));
        let c = seismira_core::geo::destination(b, 0.0, 300.0);
        d.drawing = Some(vec![a, b, c]);
        assert!(d.finish_drawing());
        assert_eq!(d.quake.trace.unwrap().segments(), 2);
        assert!(d.has_epicenter && d.preset.is_none());
        // Total ~385 km; the midpoint is on the second segment, ~107 km north
        // of b.
        let (km_b, _) = seismira_core::geo::distance_azimuth(b, d.quake.epicenter);
        let (l1, _) = seismira_core::geo::distance_azimuth(a, b);
        assert!((km_b - (l1 + 300.0) / 2.0 + l1).abs() < 1.0, "{km_b}");
        // If there is an epicentre it stays in place.
        let e = d.quake.epicenter;
        d.drawing = Some(vec![a, b]);
        assert!(d.finish_drawing());
        assert_eq!(d.quake.epicenter, e);
        // A branch is added to the trace; the next drawing replaces it again.
        d.drawing = Some(vec![(30.5, 40.1), (30.6, 40.4)]);
        d.drawing_branch = true;
        assert_eq!(d.max_drawing_points(), 30);
        assert!(d.finish_drawing() && !d.drawing_branch);
        let t = d.quake.trace.unwrap();
        assert_eq!((t.branches().len(), t.segments()), (2, 2));
        d.drawing = Some(vec![a, b, c]);
        assert!(d.finish_drawing());
        assert_eq!(d.quake.trace.unwrap().branches().len(), 1);
    }

    /// The panel content must not exceed the panel width (bug of 2026-11-24: a
    /// long scenario name widened the drop-down, the right-aligned panel grew
    /// to the left and was clipped on the left: "Deprem ayarları" → "arları").
    /// Every scenario, every language, the narrowest panel width (260 px,
    /// `size_range`) and the default 300.
    #[test]
    fn panel_content_fits() {
        let path = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/scenarios/scenarios.json"
        ));
        let presets = crate::scenarios::load(path).unwrap();
        let mut failures = Vec::new();
        for width in [260.0, 300.0] {
            for lang in Lang::ALL {
                for p in &presets {
                    let draft = Draft {
                        quake: p.quake,
                        has_epicenter: true,
                        preset: Some(p.id.clone()),
                        // In one scenario also the drawing mode (long
                        // instruction text).
                        drawing: (p.id == "kumamoto2016")
                            .then(|| vec![(130.7, 32.7), (130.9, 32.8)]),
                        ..Draft::default()
                    };
                    let mut h = egui_kittest::Harness::builder()
                        .with_accessibility_check(false)
                        .with_size([width, 1200.0])
                        .with_context_setup(move |ctx| {
                            crate::fonts::install(ctx, &crate::paths::assets_dir(), lang);
                        })
                        .build_ui_state(
                            |ui, st: &mut (Draft, f32)| {
                                let avail = ui.available_width();
                                let issues = seismira_core::quake::validate(&st.0.quake);
                                super::ui(
                                    ui, lang, &mut st.0, &presets, None, &issues, true, false,
                                );
                                st.1 = st.1.max(ui.min_rect().width() - avail);
                            },
                            (draft, 0.0f32),
                        );
                    h.run();
                    // Also with "Advanced" open (sliders, manual size).
                    h.get_by_label(&lang.t("advanced")).click();
                    h.run();
                    // In shallow crust also with "Ground motion models" open.
                    if p.quake.setting == seismira_core::quake::Setting::ShallowCrust {
                        h.get_by_label(&lang.t("gmm-models")).click();
                        h.run();
                    }
                    // In a scenario with a fault trace also with the segment
                    // table open.
                    if let Some(tr) = p.quake.trace {
                        let n = lang.num(tr.segments() as f64, 0);
                        h.get_by_label(&lang.t_args("trace-segments", &[("n", n)]))
                            .click();
                        h.run();
                    }
                    let over = h.state().1;
                    if over > 0.5 {
                        failures.push(format!("{} {lang:?} {width}: {over:.0} px", p.id));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "taşıyor: {failures:#?}");
    }

    /// A real click: the list opens, a scenario is selected, and after a few
    /// frames the selection and the values are kept.
    #[test]
    fn scenario_selected_by_click() {
        let path = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/scenarios/scenarios.json"
        ));
        let presets = crate::scenarios::load(path).unwrap();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size([420.0, 900.0])
            .with_context_setup(|ctx| {
                crate::fonts::install(ctx, &crate::paths::assets_dir(), Lang::Tr);
            })
            .build_ui_state(
                |ui, draft: &mut Draft| {
                    let issues = seismira_core::quake::validate(&draft.quake);
                    super::ui(ui, Lang::Tr, draft, &presets, None, &issues, true, false);
                },
                Draft::default(),
            );
        h.run();
        h.get_by_label("İleri seviye").click();
        h.run();
        h.get_by_label("Hazır senaryo").click();
        h.run();
        h.get_by_label("2010 Maule (Şili), Mw 8,8").click();
        for _ in 0..5 {
            h.step();
        }
        let maule = presets.iter().find(|p| p.id == "maule2010").unwrap();
        let d = h.state();
        assert_eq!(
            d.preset.as_deref(),
            Some("maule2010"),
            "seçim düştü: {:?}",
            d.quake
        );
        assert_eq!(d.quake, maule.quake);
    }
}
