//! Main window and panel layout (CLAUDE.md Section 10).

use eframe::egui::{self, Align2, Color32, FontId, RichText, Stroke};
use seismira_core::intensity::Shindo;
use seismira_core::sim::{Event, EventKind, Simulation};
use seismira_core::slab::Slab2;
use seismira_core::traveltime::{Front, Phase, TravelTimes};
use seismira_core::{geo, mercator, quake};
use std::path::PathBuf;
use std::sync::Arc;

use crate::city_layer::{self, CityLayer};
use crate::compute::{self, CityResults};
use crate::map::{MapWidget, view::MapView};
use crate::timeline::{self, Clock};
use crate::{fonts, i18n::Lang, panel, paths, shindo_style, text_test, theme};

mod batch_ui;
mod district_ui;
mod hazard_ui;
mod infra_ui;
mod lines_ui;
mod observed_ui;
mod real_ui;
mod record_ui;
mod report;
mod roads_ui;
mod shot_ui;
mod spectrum_ui;
mod tour_ui;
mod user_ui;

/// Wave ring colours. P (arrives first, weak shaking) is cool, S (strong
/// shaking) is warm. Colour is not the only carrier of information: the map has
/// a legend (Section 3.2).
const P_COLOR: Color32 = Color32::from_rgb(0x5A, 0xB0, 0xFF);
const S_COLOR: Color32 = Color32::from_rgb(0xFF, 0x8A, 0x45);
/// Number of geodesic points per ring.
const RING_POINTS: usize = 256;

const STORAGE_LANG: &str = "lang";
const STORAGE_REDUCE_MOTION: &str = "reduce_motion";
const STORAGE_FAULT_TRACE: &str = "fault_trace";
const STORAGE_GROUND_FAILURE: &str = "ground_failure";
const STORAGE_LANDSLIDE: &str = "landslide";
const STORAGE_TSUNAMI: &str = "tsunami";
const STORAGE_WAVES: &str = "tsunami_waves";
const STORAGE_LINES: &str = "base_lines";
const STORAGE_QUALITY: &str = "quality";
const STORAGE_SCALE: &str = "intensity_scale";
const STORAGE_TOUR_DONE: &str = "tour_done";
const STORAGE_FOLLOW_THEME: &str = "follow_system_theme";

/// Width of the tsunami coast band by category (points; so that colour is not
/// the only carrier of information, Phase 10 step 6).
fn tsunami_width(c: crate::tsunami::Category) -> f32 {
    use crate::tsunami::Category;
    match c {
        Category::Advisory => 3.0,
        Category::Warning => 4.5,
        Category::Major => 6.0,
    }
}
/// Width of the dark edge of the band (points).
const TSUNAMI_OUTER: f32 = 9.0;

/// Blink frequency of the region borders (Hz). Sections 3 / 9: ≤ ~1 Hz, soft.
const BLINK_HZ: f64 = 1.0;

/// Shortest time a region
/// visual stays on screen (wall seconds). Section 9: if a state lasts very
/// briefly during fast playback, its visual stays on screen for at least ~1 s
/// (presentation only; the simulation state does not change).
const MIN_SHOW_S: f64 = 1.0;

/// Phase of the region shown ON SCREEN: 0 quiet, 1 warning, 2 shaking, 3
/// settled; `since`: wall clock time when this phase appeared on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shown {
    stage: u8,
    since: f64,
}

/// Advances the displayed phase towards the actual one (`actual`, a pure
/// function of simulation time). With `hold` (while playing) the warning and
/// shaking visuals stay on screen for at least [`MIN_SHOW_S`] and the phases
/// are shown in order; if the region never goes through the warning phase (not
/// `passes_warning`), that phase is skipped. When rewinding or paused, the
/// actual phase is shown at once.
fn advance_shown(shown: Shown, actual: u8, passes_warning: bool, wall: f64, hold: bool) -> Shown {
    if actual == shown.stage {
        return shown;
    }
    if !hold || actual < shown.stage {
        return Shown {
            stage: actual,
            since: wall,
        };
    }
    // Forwards: the quiet phase does not wait, the others stay for at least
    // MIN_SHOW_S.
    if shown.stage != 0 && wall - shown.since < MIN_SHOW_S {
        return shown;
    }
    let mut next = shown.stage + 1;
    if next == 1 && actual > 1 && !passes_warning {
        next = 2;
    }
    Shown {
        stage: next,
        since: wall,
    }
}

/// Appearance of the regions in this frame (Section 9; since the user request
/// of 2026-11-15 the province AREA blinks with low contrast while the border is
/// high-contrast and steady). `t` is simulation time, `wall` the wall clock
/// (blinking does not depend on the simulation speed). Second return value: is
/// any region blinking (continuous redraw needed).
fn region_styles(
    results: &[compute::RegionResult],
    alert: Option<&Alert>,
    (t, wall): (f64, f64),
    reduce_motion: bool,
    shown: &mut std::collections::HashMap<seismira_core::region::RegionId, Shown>,
    hold: bool,
    (scale, mw): (crate::mmi_style::Scale, f64),
) -> (Vec<crate::map::RegionStyle>, bool) {
    use seismira_core::region::RegionState;
    // Soft wave between 0 and 1 (cosine); fixed at the middle with "Reduce
    // motion".
    let pulse = if reduce_motion {
        0.5
    } else {
        (0.5 + 0.5 * (std::f64::consts::TAU * BLINK_HZ * wall).cos()) as f32
    };
    // Fill opacity: 8%–30% when blinking, a constant 12% when settled (Section
    // 9 asks for a very light fill of the same colour). Visual setting.
    let blink_fill = |c: Color32| c.gamma_multiply(0.08 + 0.22 * pulse);
    let mut out = Vec::new();
    let mut blinking = false;
    for r in results {
        let s = &r.summary;
        // Widespread value in the selected scale (used for the colour).
        let typical = region_level(scale, mw, s.typical, s.pgv_typical);
        let t_alert = alert.filter(|a| a.regions.contains(&s.id)).map(|a| a.t);
        let end = s.t_end.is_finite().then_some(s.t_end);
        // Presentation: actual state → phase shown for at least ~1 s (Section
        // 9).
        let actual = s.state(t, t_alert, end);
        let actual_stage = match actual {
            RegionState::Quiet => 0,
            RegionState::Warning => 1,
            RegionState::Shaking(_) => 2,
            RegionState::Settled(_) => 3,
        };
        // Is the warning visible before shaking starts (after P arrives)?
        let passes_warning =
            t_alert.is_some_and(|a| a.max(s.t_first_p) < s.class_times[Shindo::S1 as usize]);
        let entry = shown.entry(s.id).or_insert(Shown {
            stage: actual_stage,
            since: wall,
        });
        *entry = advance_shown(*entry, actual_stage, passes_warning, wall, hold);
        // If the displayed phase lags behind the actual one, drawing must
        // continue.
        blinking |= entry.stage != actual_stage;
        let visible = match entry.stage {
            0 => RegionState::Quiet,
            1 => RegionState::Warning,
            2 => RegionState::Shaking(s.typical_at(t).unwrap_or(Shindo::S1)),
            _ => RegionState::Settled(s.typical),
        };
        // (order, border colour, width, fill, is it blinking)
        let style = match visible {
            RegionState::Quiet => None,
            // For a warning the white fill is even lighter (4%–14%): the
            // coverage can be wide (e.g. 41 provinces) and must not turn the
            // whole map grey.
            RegionState::Warning => Some((
                0u8,
                theme::warning_edge(),
                2.0,
                theme::warning_fill(pulse),
                true,
            )),
            RegionState::Shaking(now) => {
                let c = typical.rising(now, s.typical).color();
                // Regions whose final maximum Shindo is below 3 do not blink.
                if s.max >= Shindo::S3 {
                    Some((1 + now as u8, c, 2.5, blink_fill(c), true))
                } else {
                    Some((1 + now as u8, c, 1.5, Color32::TRANSPARENT, false))
                }
            }
            RegionState::Settled(max) => {
                let c = typical.color();
                let fill = if max >= Shindo::S3 {
                    c.gamma_multiply(0.12)
                } else {
                    Color32::TRANSPARENT
                };
                Some((1 + max as u8, c, 2.0, fill, false))
            }
        };
        if let Some((order, line, width, fill, blink)) = style {
            blinking |= blink && !reduce_motion;
            out.push((
                order,
                crate::map::RegionStyle {
                    id: s.id,
                    line,
                    line_width: width,
                    fill,
                    halo: crate::map::HALO_EXTRA,
                },
            ));
        }
    }
    // The stronger one on top (at shared borders).
    out.sort_by_key(|(o, _)| *o);
    (out.into_iter().map(|(_, s)| s).collect(), blinking)
}

/// District borders: thin line in the colour of the district's current
/// widespread class (after shaking starts; no blinking, no fill). Comes first
/// so that it is drawn BELOW the province styles.
fn district_styles(
    results: &[compute::RegionResult],
    t: f64,
    (scale, mw): (crate::mmi_style::Scale, f64),
) -> Vec<crate::map::RegionStyle> {
    let mut out: Vec<(u8, crate::map::RegionStyle)> = results
        .iter()
        .filter_map(|r| {
            let s = &r.summary;
            let now = s.typical_at(t)?;
            let c = region_level(scale, mw, s.typical, s.pgv_typical)
                .rising(now, s.typical)
                .color();
            Some((
                now as u8,
                crate::map::RegionStyle {
                    id: s.id + crate::map::DISTRICT_ID_OFFSET,
                    line: c,
                    line_width: 1.2,
                    fill: Color32::TRANSPARENT,
                    halo: 1.2,
                },
            ))
        })
        .collect();
    out.sort_by_key(|(o, _)| *o);
    out.into_iter().map(|(_, s)| s).collect()
}

/// Region value in the selected scale: Shindo from the grid, MMI from the
/// larger-component PGV of the same cells (Worden et al. 2012; the distance
/// coefficient is zero, Rrup has no effect; same rule as the grid display).
fn region_level(
    scale: crate::mmi_style::Scale,
    mw: f64,
    shindo: Shindo,
    pgv: f32,
) -> crate::mmi_style::Level {
    let mmi = if pgv.is_finite() && pgv > 0.0 {
        seismira_core::mmi::mmi_from_pgv_larger(f64::from(pgv), mw, 10.0)
    } else {
        1.0
    };
    crate::mmi_style::Level::of(scale, shindo, mmi)
}

/// City notifications (part of the notification feed).
#[derive(Clone, Copy, Debug)]
enum CityEventKind {
    PArrived,
    Shindo(Shindo),
}

#[derive(Clone, Copy, Debug)]
struct CityEvent {
    t: f64,
    city: usize,
    /// Most populous city of the region (province/state); used in notifications
    /// instead of the region name (admin1 names in GeoNames are in English and
    /// sometimes empty).
    region_main: usize,
    kind: CityEventKind,
}

/// Hover label of a marker on the map (facility, station).
fn paint_map_tip(ui: &egui::Ui, rect: egui::Rect, text: String, at: egui::Pos2) {
    let painter = ui.painter_at(rect);
    let galley =
        painter.layout_no_wrap(text, FontId::proportional(13.0), ui.visuals().text_color());
    let pos = at + egui::vec2(10.0, -galley.size().y - 6.0);
    let bg = egui::Rect::from_min_size(pos, galley.size()).expand(4.0);
    painter.rect_filled(bg, 4.0, ui.visuals().extreme_bg_color);
    painter.galley(pos, galley, ui.visuals().text_color());
}

/// Hypothetical early warning (Section 7.3; `seismira_core::warning`).
#[derive(Clone, Debug)]
struct Alert {
    t: f64,
    /// Regions covered by the warning, strongest first.
    regions: Vec<seismira_core::region::RegionId>,
}

/// Is a warning issued, and to which regions? (JMA criterion)
fn early_warning(
    results: &[compute::RegionResult],
    tt: &seismira_core::traveltime::TravelTimes,
    depth_km: f64,
    network: seismira_core::warning::Network,
    land_km: Option<f64>,
) -> Option<Alert> {
    use seismira_core::warning;
    let max = results.iter().map(|r| r.summary.max).max()?;
    if !warning::issued(max) {
        return None;
    }
    let t = network.alert_time(tt, depth_km, land_km)?;
    let mut covered: Vec<_> = results
        .iter()
        .filter(|r| warning::region_covered(r.summary.max))
        .collect();
    covered.sort_by(|a, b| {
        b.summary
            .max
            .cmp(&a.summary.max)
            .then(a.summary.t_first_s.total_cmp(&b.summary.t_first_s))
    });
    Some(Alert {
        t,
        regions: covered.iter().map(|r| r.summary.id).collect(),
    })
}

/// Region Shindo notification (from the grid, with the region identity raster).
#[derive(Clone, Copy, Debug)]
struct RegionEvent {
    /// Moment the region reaches its maximum Shindo.
    t: f64,
    region: seismira_core::region::RegionId,
    shindo: Shindo,
    /// Highest PGV of the region (for the MMI display).
    pgv: f32,
    best_city: Option<usize>,
    at: (f64, f64),
}

/// Region notifications: those with a maximum Shindo of 5- or above and the 3
/// strongest regions (lower ones are visible on the map). Independent of the id
/// order.
fn region_events(results: &[compute::RegionResult]) -> Vec<RegionEvent> {
    let mut v: Vec<_> = results
        .iter()
        .filter(|r| r.summary.max >= Shindo::S1)
        .collect();
    v.sort_by(|a, b| {
        b.summary
            .max
            .cmp(&a.summary.max)
            .then(a.summary.t_peak.total_cmp(&b.summary.t_peak))
    });
    v.iter()
        .enumerate()
        .take_while(|(k, r)| *k < 3 || r.summary.max >= Shindo::S5Lower)
        .map(|(_, r)| RegionEvent {
            t: r.summary.t_peak,
            region: r.summary.id,
            shindo: r.summary.max,
            pgv: r.summary.pgv_max,
            best_city: r.best_city,
            at: r.summary.at,
        })
        .collect()
}

/// City events for the notification feed. To avoid clutter they are grouped by
/// province / state (GeoNames admin1) (the examples in Section 10 are also at
/// region level; GeoNames counts districts of large cities as separate cities):
/// - P arrival: the most populous city of the regions where it is felt, if its
///   population is ≥ 1 million or it is a capital; the earliest 10 regions.
/// - Shindo: the maximum Shindo in the region; regions at 5- and above and the
///   3 strongest regions (lower ones are visible on the map and the city card).
///   The event time is the moment that city's box reaches its final value
///   (stepped rise after the S arrival; physical peak time t_peak,
///   `SiteResult::rise`).
fn city_events(layer: &CityLayer, results: &CityResults) -> Vec<CityEvent> {
    use std::collections::HashMap;
    let jma = |i: usize| results.sites[i].motion.map(|m| m.jma).unwrap_or(f64::MIN);
    // region → (most populous city, city that shakes most)
    let mut regions: HashMap<([u8; 2], &str), (usize, usize)> = HashMap::new();
    for (i, r) in results.sites.iter().enumerate() {
        if !r.motion.is_some_and(|m| m.shindo() >= Shindo::S1) {
            continue;
        }
        let c = &layer.cities[i];
        let key = (
            c.country,
            if c.admin1.is_empty() {
                c.name.as_str()
            } else {
                c.admin1.as_str()
            },
        );
        let e = regions.entry(key).or_insert((i, i));
        if c.population > layer.cities[e.0].population {
            e.0 = i;
        }
        if jma(i) > jma(e.1) {
            e.1 = i;
        }
    }
    let mut out = Vec::new();
    let mut big: Vec<usize> = regions
        .values()
        .map(|&(main, _)| main)
        .filter(|&i| layer.cities[i].population >= 1_000_000 || layer.cities[i].capital)
        .collect();
    let tp = |i: usize| results.sites[i].t_p.unwrap_or(f64::MAX);
    big.sort_by(|&a, &b| tp(a).total_cmp(&tp(b)));
    for &i in big.iter().take(10) {
        if let Some(t) = results.sites[i].t_p {
            out.push(CityEvent {
                t,
                city: i,
                region_main: i,
                kind: CityEventKind::PArrived,
            });
        }
    }
    let mut strong: Vec<(usize, usize)> = regions.values().copied().collect();
    strong.sort_by(|a, b| jma(b.1).total_cmp(&jma(a.1)));
    for (k, &(main, best)) in strong.iter().enumerate() {
        let r = &results.sites[best];
        let Some(m) = r.motion else { continue };
        if k >= 3 && m.shindo() < Shindo::S5Lower {
            break;
        }
        if let Some(t) = r.t_peak() {
            out.push(CityEvent {
                t,
                city: best,
                region_main: main,
                kind: CityEventKind::Shindo(m.shindo()),
            });
        }
    }
    out.sort_by(|a, b| a.t.total_cmp(&b.t));
    out
}

pub struct SeismiraApp {
    lang: Lang,
    assets: PathBuf,
    show_text_test: bool,
    /// "Data Sources and Licences" window.
    show_sources: bool,
    /// Keyboard shortcuts window (F1, Help menu).
    show_shortcuts: bool,
    /// First-use tour: the step if open (tour_ui.rs).
    tour_step: Option<usize>,
    /// The tour was finished / skipped once (saved).
    tour_done: bool,
    sources: Result<Vec<crate::sources::Source>, String>,
    /// Education notice. Can be closed but reappears at every launch
    /// (deliberately not saved); it can be reopened from the View menu.
    show_disclaimer: bool,
    /// Is the shaking area (grid) layer visible (View menu).
    show_grid: bool,
    /// "Reduce motion": no blinking, steady thick line (Section 3).
    reduce_motion: bool,
    /// The model's fault rupture trace at the end of the simulation (Section
    /// 2.8; off by default, View menu, saved).
    show_fault_trace: bool,
    /// Quality setting (View menu; saved).
    quality: compute::Quality,
    /// Intensity scale on the map (View menu; saved).
    scale: crate::mmi_style::Scale,
    /// Liquefaction layer (Section 2.6; on by default, View menu, saved).
    show_ground: bool,
    /// Landslide layer (Section 2.6; on by default, View menu, saved; not shown
    /// in the menu if there is no data).
    show_landslide: bool,
    /// Tsunami layer and notifications (Section 2.7; on by default, View menu,
    /// saved).
    show_tsunami: bool,
    show_waves: bool,
    /// Base map: main roads and railways (Türkiye; lines_ui.rs).
    base_lines: Option<Arc<Vec<seismira_core::lines::Line>>>,
    show_lines: bool,
    /// Screenshot (shot_ui.rs).
    shot: shot_ui::ShotState,
    /// Recording as GIF / MP4 (record_ui.rs) and the map area of the last
    /// frame.
    record: record_ui::RecordState,
    map_rect: egui::Rect,
    map: MapWidget,
    /// Draft earthquake in the right panel.
    draft: panel::Draft,
    /// Built-in scenarios (data/scenarios/scenarios.json; empty if absent).
    presets: Vec<crate::scenarios::Preset>,
    /// Running simulation; cancelled when the draft changes.
    sim: Option<Simulation>,
    clock: Clock,
    travel_times: Result<Arc<TravelTimes>, String>,
    cities: Result<CityLayer, String>,
    /// Vs30 map; if absent the reference soil is used (stated on the card).
    vs30: Option<Arc<compute::Vs30>>,
    /// Slab2 slab geometry (~2 MB, read at startup; zones are decompressed on
    /// first use). Without it, the global model for subduction.
    slab: Option<Arc<Slab2>>,
    /// Stable continental regions (STREC; without it no warning appears, only a
    /// log entry).
    stable: Option<seismira_core::tectonic::StableRegions>,
    /// ESRM20 building stock and fragility (~0.3 MB, read at startup).
    exposure: Option<Arc<seismira_core::exposure::Exposure>>,
    /// GEM package (optional, CC BY-NC-SA; data/gem/gem.svul).
    vuln: compute::GemSlot,
    /// Critical facility file (OSM, ODbL); `None` if absent.
    infra_data: Option<Arc<compute::InfraMap>>,
    /// Critical facilities window and results ([`infra_ui`]).
    infra: infra_ui::InfraState,
    /// Road network file (OSM, ODbL); `None` if absent.
    roads_data: Option<Arc<compute::RoadMap>>,
    /// Road closure / hospital access window and results ([`roads_ui`]).
    roads: roads_ui::RoadsState,
    /// Batch scenario window and result ([`batch_ui`]).
    batch: batch_ui::BatchState,
    /// ESHM20 hazard maps (CC BY 4.0); `None` if absent.
    hazard_data: Option<Arc<hazard_ui::Hazard>>,
    /// GEM global hazard map (`data/gem/gshm2023.shaz`).
    hazard_gem: Option<Arc<hazard_ui::Hazard>>,
    /// Hazard map layer ([`hazard_ui`]).
    hazard: hazard_ui::HazardState,
    /// Theme (View → Theme): dark / light for the session (dark at every
    /// launch); "follow system" is remembered.
    theme_mode: theme::Mode,
    /// Estimated building damage of the last computation.
    damage: Option<compute::DamageResults>,
    /// Ground failure inputs (`data/ground/`); without them the layer is not
    /// shown.
    ground: Option<Arc<compute::Ground>>,
    /// Device for the wave propagation (`None`: CPU) and the waves of the
    /// scenario.
    gpu: Option<crate::waves::Gpu>,
    waves: Option<Arc<crate::waves::Waves>>,
    /// Tsunami data (`data/tsunami/`); without it no tsunami is computed.
    tsunami_data: Option<Arc<crate::tsunami::TsunamiData>>,
    /// Tsunami forecast of the last computation.
    tsunami: Option<crate::tsunami::TsunamiResult>,
    /// Tsunami summary per region for the region card: (highest category,
    /// highest estimate, first arrival).
    tsunami_regions: std::collections::HashMap<
        seismira_core::region::RegionId,
        (crate::tsunami::Category, Option<f64>, f64),
    >,
    /// Ground failure results of the last computation (in the order of
    /// [`compute::GroundKind`]): region summaries (sorted by id; region card)
    /// and the red squares on the map (sorted by appearance time).
    ground_failure: [(Vec<compute::RegionGroundFailure>, Vec<compute::GroundBox>); 2],
    /// Region identity raster (province / state); without it region
    /// notifications are derived from cities using GeoNames admin1 names.
    regions: Option<Arc<compute::Regions>>,
    region_events: Vec<RegionEvent>,
    /// Region results (for state and highlighting) and the hypothetical early
    /// warning.
    region_results: Vec<compute::RegionResult>,
    /// District results (Türkiye; only the map line and the region card).
    district_results: Vec<compute::RegionResult>,
    /// District border base map (read in the background; district_ui.rs).
    district_base: district_ui::DistrictBase,
    alert: Option<Alert>,
    /// City computation (in the background) and its results.
    job: Option<compute::Job>,
    results: Option<CityResults>,
    ranked: Vec<usize>,
    city_events: Vec<CityEvent>,
    /// Point under the cursor (longitude, latitude).
    hover: Option<(f64, f64)>,
    /// Open region card: the region and the clicked point (the card stays
    /// attached to it).
    region_card: Option<(seismira_core::region::RegionId, (f64, f64))>,
    /// Phase of the regions shown on screen (the at-least ~1 s visibility
    /// rule).
    region_shown: std::collections::HashMap<seismira_core::region::RegionId, Shown>,
    /// The user's own data and export ([`user_ui`]).
    user: user_ui::UserState,
    /// Response spectrum window ([`spectrum_ui`]).
    spectrum: spectrum_ui::SpectrumState,
    /// Real earthquakes window ([`real_ui`]).
    real: real_ui::RealState,
    /// Comparison with ShakeMap stations for a real earthquake.
    observed: observed_ui::ObservedState,
}

/// Initial view. For development `SEISMIRA_VIEW=longitude,latitude,scale`.
fn initial_view() -> MapView {
    let parsed = std::env::var("SEISMIRA_VIEW").ok().and_then(|s| {
        let v: Vec<f64> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        (v.len() == 3).then(|| (v[0], v[1], v[2]))
    });
    // Default: Europe, Africa and the west of Asia are visible.
    let (lon, lat, scale) = parsed.unwrap_or((30.0, 30.0, 1800.0));
    let (x, y) = mercator::to_unit(lon, lat);
    MapView::new([x, y], scale)
}

impl SeismiraApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // For development `SEISMIRA_LANG=<code>`.
        let lang = std::env::var("SEISMIRA_LANG")
            .ok()
            .or_else(|| cc.storage.and_then(|s| s.get_string(STORAGE_LANG)))
            .and_then(|code| Lang::from_code(&code))
            .unwrap_or_else(Lang::from_system);
        if let Some(rs) = &cc.wgpu_render_state {
            let i = rs.adapter.get_info();
            log::info!(
                "GPU: {} ({:?}, {:?}), sürücü {} {}",
                i.name,
                i.backend,
                i.device_type,
                i.driver,
                i.driver_info
            );
        }
        crate::touchpad::init(cc);
        crate::clip::install(&cc.egui_ctx);
        let assets = paths::assets_dir();
        log::info!("varlık klasörü: {}", assets.display());
        // Theme: dark at every launch (user request 2026-11-27: the light theme
        // is only for that session and is not remembered) unless "follow
        // system" was chosen; for development `SEISMIRA_THEME=light|dark|system`.
        let theme_mode = std::env::var("SEISMIRA_THEME")
            .ok()
            .and_then(|v| theme::Mode::from_code(&v))
            .or_else(|| {
                cc.storage
                    .and_then(|s| s.get_string(STORAGE_FOLLOW_THEME))
                    .filter(|v| v == "1")
                    .map(|_| theme::Mode::System)
            })
            .unwrap_or_default();
        theme::apply(&cc.egui_ctx, theme_mode);
        fonts::install(&cc.egui_ctx, &assets, lang);
        // Small table (~0.5 MB): read at startup, before the first frame.
        let tt_path = paths::data_dir().join("traveltime").join("ak135.ttt");
        let travel_times = TravelTimes::load(&tt_path).map(Arc::new).map_err(|e| {
            log::error!("{}: {e}", tt_path.display());
            format!("{}: {e}", tt_path.display())
        });
        // The city list (~1.3 MB) is also read at startup.
        let cities = CityLayer::load(&paths::data_dir().join("cities").join("cities15000.scty"));
        if let Err(e) = &cities {
            log::error!("{e}");
        }
        // Vs30 (~150 MB) is memory-mapped; only the header is read at startup.
        let vs30 = compute::load_vs30(&paths::data_dir().join("vs30").join("vs30.sras"))
            .inspect_err(|e| log::warn!("Vs30 haritası yok, referans zemin kullanılacak: {e}"))
            .ok();
        let ground = vs30.as_ref().and_then(|v| {
            compute::Ground::load(&paths::data_dir().join("ground"), v)
                .inspect_err(|e| log::warn!("zemin yenilmesi girdileri yok: {e}"))
                .ok()
        });
        let tsunami_data = crate::tsunami::TsunamiData::load(&paths::data_dir().join("tsunami"))
            .inspect_err(|e| log::warn!("tsunami verisi yok: {e}"))
            .ok();
        let regions = compute::Regions::load(&paths::data_dir().join("regions"))
            .inspect_err(|e| log::warn!("bölge verisi yok: {e}"))
            .ok();
        let district_base = district_ui::spawn_load(regions.as_ref());
        let exposure_path = paths::data_dir().join("exposure").join("esrm20.sexp");
        let exposure = std::fs::File::open(&exposure_path)
            .and_then(|f| seismira_core::exposure::Exposure::read(&mut std::io::BufReader::new(f)))
            .map(Arc::new)
            .inspect_err(|e| {
                log::warn!("{}: {e} (bina hasarı gösterilmez)", exposure_path.display())
            })
            .ok();
        // GEM curves in the background (~1.7 s; must not delay the startup).
        let vuln = compute::load_gem(paths::data_dir().join("gem").join("gem.svul"));
        let presets =
            crate::scenarios::load(&paths::data_dir().join("scenarios").join("scenarios.json"))
                .inspect_err(|e| log::warn!("hazır senaryolar yok: {e}"))
                .unwrap_or_default();
        let slab = Slab2::load(&paths::data_dir().join("slab2").join("slab2.sslb"))
            .map(Arc::new)
            .inspect_err(|e| log::warn!("Slab2 yok, dalma-batmada küresel model: {e}"))
            .ok();
        // Critical facilities (~30 MB, memory-mapped; only the index is read).
        let infra_data = compute::load_infra(&paths::data_dir().join("infra").join("infra.sinf"))
            .inspect_err(|e| log::info!("kritik tesis verisi yok: {e}"))
            .ok();
        // Road network (memory-mapped; only the index is read). The file in the
        // package / placed by hand, otherwise the one downloaded from within
        // the application (crate::roads_dl; not in the platform package since
        // 2026-11-30).
        let roads_data = crate::roads_dl::candidates().iter().find_map(|p| {
            compute::load_roads(p)
                .inspect_err(|e| log::info!("yol ağı verisi yok: {e}"))
                .ok()
        });
        // Hazard maps: ESHM20 (~1.8 MB) and GEM global (~1.4 MB);
        // memory-mapped, layers are decompressed on first use.
        let open_hazard = |path: std::path::PathBuf| {
            std::fs::File::open(&path)
                .and_then(|f| {
                    // SAFETY: same as load_vs30 (read-only data file).
                    #[allow(unsafe_code)]
                    let m = unsafe { memmap2::Mmap::map(&f) }?;
                    seismira_core::hazard::HazardMap::open(m)
                })
                .map(Arc::new)
                .inspect_err(|e| log::info!("{}: {e} (tehlike haritası yok)", path.display()))
                .ok()
        };
        let hazard_data = open_hazard(paths::data_dir().join("hazard").join("eshm20.shaz"));
        let hazard_gem = open_hazard(paths::data_dir().join("gem").join("gshm2023.shaz"));
        let stable_path = paths::data_dir().join("regions").join("stable.sout");
        let stable = std::fs::File::open(&stable_path)
            .and_then(|f| {
                seismira_core::tectonic::StableRegions::read(&mut std::io::BufReader::new(f))
            })
            .inspect_err(|e| log::warn!("{}: {e}", stable_path.display()))
            .ok();
        Self {
            lang,
            assets,
            show_text_test: false,
            show_sources: std::env::var("SEISMIRA_SOURCES").is_ok_and(|v| v == "1"),
            show_shortcuts: std::env::var("SEISMIRA_SHORTCUTS").is_ok_and(|v| v == "1"),
            // Once, on the first launch (only in the real window, which has a
            // settings store; not in tests or the screenshot tool).
            // `SEISMIRA_TOUR=<step>`: opens that step (for screenshots).
            tour_step: std::env::var("SEISMIRA_TOUR")
                .ok()
                .and_then(|v| v.parse().ok())
                .filter(|&n: &usize| n < tour_ui::STEPS.len())
                .or_else(|| {
                    let first = cc
                        .storage
                        .is_some_and(|s| s.get_string(STORAGE_TOUR_DONE).is_none_or(|v| v != "1"));
                    (first && std::env::var_os("SEISMIRA_SCREENSHOT").is_none()).then_some(0)
                }),
            tour_done: cc
                .storage
                .and_then(|s| s.get_string(STORAGE_TOUR_DONE))
                .is_some_and(|v| v == "1"),
            sources: crate::sources::load(&paths::data_dir().join("SOURCES.toml"))
                .inspect_err(|e| log::error!("veri kaynakları okunamadı: {e}")),
            show_disclaimer: true,
            show_grid: true,
            reduce_motion: cc
                .storage
                .and_then(|s| s.get_string(STORAGE_REDUCE_MOTION))
                .is_some_and(|v| v == "1"),
            show_fault_trace: cc
                .storage
                .and_then(|s| s.get_string(STORAGE_FAULT_TRACE))
                .is_some_and(|v| v == "1"),
            quality: cc
                .storage
                .and_then(|s| s.get_string(STORAGE_QUALITY))
                .and_then(|v| compute::Quality::from_code(&v))
                .unwrap_or_default(),
            scale: cc
                .storage
                .and_then(|s| s.get_string(STORAGE_SCALE))
                .and_then(|v| crate::mmi_style::Scale::from_code(&v))
                .unwrap_or_default(),
            show_ground: cc
                .storage
                .and_then(|s| s.get_string(STORAGE_GROUND_FAILURE))
                .is_none_or(|v| v == "1"),
            show_landslide: cc
                .storage
                .and_then(|s| s.get_string(STORAGE_LANDSLIDE))
                .is_none_or(|v| v == "1"),
            show_tsunami: cc
                .storage
                .and_then(|s| s.get_string(STORAGE_TSUNAMI))
                .is_none_or(|v| v == "1"),
            show_waves: cc
                .storage
                .and_then(|s| s.get_string(STORAGE_WAVES))
                .is_none_or(|v| v == "1"),
            base_lines: lines_ui::load(&paths::data_dir().join("lines").join("tr.slin"))
                .inspect_err(|e| log::info!("altlık çizgileri yok: {e}"))
                .ok()
                .map(Arc::new),
            shot: Default::default(),
            record: Default::default(),
            map_rect: egui::Rect::NOTHING,
            show_lines: cc
                .storage
                .and_then(|s| s.get_string(STORAGE_LINES))
                .is_none_or(|v| v == "1"),
            map: MapWidget::new(paths::data_dir(), initial_view()),
            draft: panel::Draft::default(),
            presets,
            sim: None,
            clock: Clock::default(),
            travel_times,
            cities,
            vs30,
            slab,
            stable,
            exposure,
            vuln,
            infra_data,
            infra: Default::default(),
            roads_data,
            roads: Default::default(),
            batch: Default::default(),
            hazard_data,
            hazard_gem,
            theme_mode,
            // `SEISMIRA_HAZARD=<layer>`: starts with the hazard layer on
            // (screenshot / trial).
            hazard: hazard_ui::HazardState {
                layer: std::env::var("SEISMIRA_HAZARD")
                    .ok()
                    .and_then(|v| hazard_ui::parse_selection(&v)),
                ..Default::default()
            },
            damage: None,
            ground,
            ground_failure: Default::default(),
            tsunami_data,
            gpu: cc
                .wgpu_render_state
                .as_ref()
                .and_then(crate::waves::Gpu::new),
            waves: None,
            tsunami: None,
            tsunami_regions: Default::default(),
            regions,
            region_events: Vec::new(),
            region_results: Vec::new(),
            district_results: Vec::new(),
            district_base,
            user: Default::default(),
            spectrum: Default::default(),
            real: Default::default(),
            observed: Default::default(),
            alert: None,
            job: None,
            results: None,
            ranked: Vec::new(),
            city_events: Vec::new(),
            hover: None,
            region_card: None,
            region_shown: Default::default(),
        }
        .with_demo(&cc.egui_ctx)
    }

    /// Development: starts the earthquake given by
    /// `SEISMIRA_DEMO=longitude,latitude,Mw,depth,seconds[,strike]` (and
    /// optionally `SEISMIRA_DEMO_SETTING=interface[,dip]`) and pauses at the
    /// given moment (for screenshot tests).
    fn with_demo(mut self, ctx: &egui::Context) -> Self {
        // `SEISMIRA_QUALITY=low|medium|high|ultra`: quality (overrides the
        // saved setting; for measurements).
        if let Some(q) = std::env::var("SEISMIRA_QUALITY")
            .ok()
            .and_then(|v| compute::Quality::from_code(&v))
        {
            self.quality = q;
        }
        // `SEISMIRA_SCALE=shindo|mmi`: intensity scale on the map.
        if let Some(s) = std::env::var("SEISMIRA_SCALE")
            .ok()
            .and_then(|v| crate::mmi_style::Scale::from_code(&v))
        {
            self.scale = s;
        }
        // `SEISMIRA_PRESET=id`: opens with a built-in scenario selected (for a
        // screenshot of the panel layout; does not start it).
        if let Ok(id) = std::env::var("SEISMIRA_PRESET")
            && let Some(p) = self.presets.iter().find(|p| p.id == id)
        {
            self.draft.quake = p.quake;
            self.draft.has_epicenter = true;
            self.draft.preset = Some(p.id.clone());
            // `SEISMIRA_OBSERVED=<stationlist.json>`: loads a local ShakeMap
            // station list into the observation comparison and opens the window
            // (screenshot / trial; normally it comes from a real earthquake).
            if let Some(path) = std::env::var_os("SEISMIRA_OBSERVED") {
                match std::fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|t| crate::realquakes::parse_stations(&t))
                {
                    Ok(st) => {
                        self.observed.set(p.quake.epicenter, &p.id, st);
                        self.observed.show = true;
                    }
                    Err(e) => log::error!("SEISMIRA_OBSERVED: {e}"),
                }
            }
            // `SEISMIRA_NETWORK=sparse|off`: early warning network.
            match std::env::var("SEISMIRA_NETWORK").as_deref() {
                Ok("sparse") => self.draft.network = seismira_core::warning::Network::Sparse,
                Ok("off") => self.draft.network = seismira_core::warning::Network::Off,
                _ => {}
            }
            // `SEISMIRA_PRESET_START=1`: starts immediately (report / export
            // trial; together with `SEISMIRA_EXPORT=1`).
            if std::env::var("SEISMIRA_PRESET_START").is_ok_and(|v| v == "1") {
                self.start_sim(ctx);
                // `SEISMIRA_T=<s>`: moves the simulation clock forward and
                // stops it; `SEISMIRA_SHOW_INFRA=1`: opens the critical
                // facilities window (for screenshots).
                if let Some(t) = std::env::var("SEISMIRA_T")
                    .ok()
                    .and_then(|v| v.parse().ok())
                {
                    self.clock.t = t;
                    self.clock.playing = false;
                }
                self.infra.show |= std::env::var("SEISMIRA_SHOW_INFRA").is_ok_and(|v| v == "1");
                self.roads.show |= std::env::var("SEISMIRA_SHOW_ROADS").is_ok_and(|v| v == "1");
                self.record.show |= std::env::var("SEISMIRA_SHOW_RECORD").is_ok_and(|v| v == "1");
            }
            // `SEISMIRA_BATCH=1`: starts batch scenarios on the built-in
            // scenario's fault and opens the window (screenshot / trial).
            if std::env::var("SEISMIRA_BATCH").is_ok_and(|v| v == "1") {
                self.batch.show = true;
                self.batch_start_dev(ctx);
            }
        }
        let Some(v) = std::env::var("SEISMIRA_DEMO").ok().map(|s| {
            s.split(',')
                .filter_map(|x| x.trim().parse::<f64>().ok())
                .collect::<Vec<_>>()
        }) else {
            return self;
        };
        let (strike, v) = match v[..] {
            [a, b, c, d, e, strike] => (strike, vec![a, b, c, d, e]),
            _ => (0.0, v),
        };
        if let [lon, lat, mw, depth, t] = v[..] {
            let q = &mut self.draft.quake;
            q.strike = strike;
            q.epicenter = (lon, lat);
            q.mw = mw;
            q.depth_km = depth;
            if depth > quake::limits::CRUST_DEPTH.1 {
                q.setting = quake::Setting::Intraslab;
            }
            // `SEISMIRA_DEMO_SETTING=interface[,dip]`: subduction interface
            // (reverse fault; the reverse fault default if no dip is given).
            if let Ok(s) = std::env::var("SEISMIRA_DEMO_SETTING") {
                let mut it = s.split(',');
                if it.next() == Some("interface") {
                    q.setting = quake::Setting::Interface;
                    q.fault = quake::FaultType::Reverse;
                    let (dip, rake) = q.fault.default_dip_rake();
                    q.dip = it.next().and_then(|d| d.trim().parse().ok()).unwrap_or(dip);
                    q.rake = rake;
                }
            }
            self.draft.has_epicenter = true;
            // `SEISMIRA_DEMO_TRACE=1`: fault trace on (without touching the
            // saved setting).
            if std::env::var("SEISMIRA_DEMO_TRACE").is_ok_and(|v| v == "1") {
                self.show_fault_trace = true;
            }
            self.start_sim(ctx);
            self.clock.t = t;
            self.clock.playing = false;
        }
        self
    }

    /// Development: `SEISMIRA_CARD=city name` shows that city's card without
    /// the cursor (for screenshot tests).
    fn dev_card(&self, rect: egui::Rect) -> Option<(usize, egui::Pos2)> {
        let name = std::env::var("SEISMIRA_CARD").ok()?;
        let layer = self.cities.as_ref().ok()?;
        let i = layer.cities.iter().position(|c| c.name == name)?;
        let c = &layer.cities[i];
        Some((i, self.map.to_screen(rect, (c.lon, c.lat))))
    }

    fn set_lang(&mut self, ctx: &egui::Context, lang: Lang) {
        if lang != self.lang {
            self.lang = lang;
            fonts::install(ctx, &self.assets, lang);
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let lang = self.lang;
        let t = |k| lang.t(k);
        let mut new_lang = self.lang;
        egui::MenuBar::new().ui(ui, |ui| {
            ui.label(RichText::new(t("app-title")).strong());
            ui.separator();
            ui.menu_button(t("menu-data"), |ui| {
                if ui.button(t("menu-user-load")).clicked() {
                    self.user.show_load = true;
                }
                if ui.button(t("menu-export")).clicked() {
                    self.user.show_export = true;
                }
                if ui.button(t("menu-spectrum")).clicked() {
                    self.spectrum.show = true;
                }
                if ui.button(t("menu-real")).clicked() {
                    self.real.show = true;
                }
                if ui.button(t("menu-observed")).clicked() {
                    self.observed.show = true;
                }
                if ui.button(t("menu-infra")).clicked() {
                    self.infra.show = true;
                }
                if ui.button(t("menu-roads")).clicked() {
                    self.roads.show = true;
                }
                if ui.button(t("menu-batch")).clicked() {
                    self.batch.show = true;
                }
            });
            ui.menu_button(t("menu-view"), |ui| {
                ui.checkbox(&mut self.show_disclaimer, t("menu-disclaimer"));
                ui.checkbox(&mut self.show_grid, t("menu-shake-grid"));
                ui.checkbox(&mut self.show_fault_trace, t("menu-fault-trace"));
                ui.checkbox(&mut self.show_ground, t("menu-liquefaction"));
                if self.infra_data.is_some() {
                    ui.checkbox(&mut self.infra.on_map, t("menu-infra-map"));
                }
                if self.roads_data.is_some() {
                    ui.checkbox(&mut self.roads.on_map, t("menu-roads-map"));
                }
                self.hazard_menu(ui);
                ui.menu_button(t("menu-theme"), |ui| {
                    let before = self.theme_mode;
                    ui.radio_value(&mut self.theme_mode, theme::Mode::Dark, t("theme-dark"));
                    ui.radio_value(&mut self.theme_mode, theme::Mode::Light, t("theme-light"));
                    ui.radio_value(&mut self.theme_mode, theme::Mode::System, t("theme-system"));
                    if self.theme_mode != before {
                        theme::apply(ui.ctx(), self.theme_mode);
                    }
                });
                if self.ground.as_ref().is_some_and(|g| g.has_landslide()) {
                    ui.checkbox(&mut self.show_landslide, t("menu-landslide"));
                }
                if self.tsunami_data.is_some() {
                    ui.checkbox(&mut self.show_tsunami, t("menu-tsunami"));
                    ui.checkbox(&mut self.show_waves, t("menu-waves"))
                        .on_hover_text(t("menu-waves-tip"));
                }
                if self.base_lines.is_some() {
                    ui.checkbox(&mut self.show_lines, t("menu-lines"));
                }
                ui.separator();
                if ui
                    .add(egui::Button::new(t("menu-screenshot")).shortcut_text("F12"))
                    .clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.take_screenshot(&ctx);
                    ui.close();
                }
                if ui.button(t("menu-record")).clicked() {
                    self.record.show = true;
                    ui.close();
                }
                ui.checkbox(&mut self.reduce_motion, t("menu-reduce-motion"));
                ui.menu_button(t("menu-scale"), |ui| {
                    use crate::mmi_style::Scale;
                    ui.radio_value(&mut self.scale, Scale::Shindo, t("scale-shindo"));
                    ui.radio_value(&mut self.scale, Scale::Mmi, t("scale-mmi"));
                    ui.label(RichText::new(t("scale-note")).small().weak());
                });
                ui.menu_button(t("menu-quality"), |ui| {
                    let before = self.quality;
                    for q in compute::Quality::ALL {
                        ui.radio_value(&mut self.quality, q, t(q.key()));
                    }
                    ui.label(RichText::new(t("quality-note")).small().weak());
                    if self.quality != before {
                        // An open simulation is recomputed with the new quality
                        // (clock and playback state are kept).
                        let ctx = ui.ctx().clone();
                        self.spawn_job(&ctx);
                    }
                });
                ui.checkbox(&mut self.show_text_test, t("menu-text-test"));
            });
            ui.menu_button(t("menu-language"), |ui| {
                for lang in Lang::ALL {
                    ui.radio_value(&mut new_lang, lang, lang.endonym());
                }
            });
            ui.menu_button(t("menu-help"), |ui| {
                if ui.button(t("menu-tour")).clicked() {
                    self.tour_open();
                }
                if ui
                    .add(egui::Button::new(t("menu-shortcuts")).shortcut_text("F1"))
                    .clicked()
                {
                    self.show_shortcuts = true;
                }
                if ui.button(t("menu-sources")).clicked() {
                    self.show_sources = true;
                }
            });
        });
        let ctx = ui.ctx().clone();
        self.set_lang(&ctx, new_lang);
    }
}

impl SeismiraApp {
    fn map_area(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        let lang = self.lang;
        let rect = ui.max_rect();
        if self.sim.is_some() {
            let wall = self.wall_time(ui);
            let (styles, blinking) = region_styles(
                &self.region_results,
                self.alert.as_ref(),
                (self.clock.t, wall),
                self.reduce_motion,
                &mut self.region_shown,
                self.clock.playing,
                (self.scale, self.sim.as_ref().map_or(0.0, |s| s.quake.mw)),
            );
            // Districts only at close range (visible width ≤ ~8°).
            let view_deg = f64::from(rect.width()) / self.map.scale() * 360.0;
            let styles = if crate::map::SHOW_DISTRICTS
                && view_deg <= crate::map::DISTRICT_MAX_VIEW_DEG
                && !self.district_results.is_empty()
            {
                let mut all = district_styles(
                    &self.district_results,
                    self.clock.t,
                    (self.scale, self.sim.as_ref().map_or(0.0, |s| s.quake.mw)),
                );
                all.extend(styles);
                all
            } else {
                styles
            };
            self.map.set_region_styles(styles);
            if blinking {
                ui.ctx().request_repaint();
            }
        }
        self.map.set_waves_time(
            self.sim
                .as_ref()
                .filter(|_| self.show_waves)
                .map(|_| self.clock.t),
        );
        self.map.set_grid_time(
            self.sim
                .as_ref()
                .filter(|_| self.show_grid)
                .map(|_| self.clock.t),
        );
        let mw = self.sim.as_ref().map_or(0.0, |s| s.quake.mw);
        self.map.set_intensity_scale(self.scale, mw);
        self.batch_map_frame();
        self.map.reduce_motion = self.reduce_motion;
        let out = self.map.ui(ui, frame, crate::MSAA);
        let max_points = self.draft.max_drawing_points();
        if let Some(pts) = &mut self.draft.drawing {
            // Drawing the fault trace: a click adds a point, double-click /
            // Enter finishes, Esc cancels, Backspace deletes the last point
            // (when no text box has focus).
            let typing = ui.ctx().memory(|m| m.focused().is_some());
            let (enter, esc, back) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::Enter),
                    i.key_pressed(egui::Key::Escape),
                    i.key_pressed(egui::Key::Backspace),
                )
            });
            if out.double_clicked || (enter && !typing) {
                // The second click of a double-click does not add a point: the
                // first click is the last point.
                if self.draft.finish_drawing() {
                    self.cancel_sim();
                }
            } else if esc && !typing {
                self.draft.drawing = None;
                self.draft.drawing_branch = false;
            } else {
                if back && !typing {
                    pts.pop();
                }
                if let Some(c) = out.clicked
                    && pts.len() < max_points
                {
                    pts.push(c);
                }
            }
        } else if let Some(c) = out.secondary_clicked
            && self.sim.is_some()
        {
            // Right click: response spectrum point.
            self.spectrum_pick(c);
        } else if let Some(c) = out.clicked {
            if self.sim.is_some() {
                // A click does not disturb a running simulation: it opens or
                // closes the region card (Section 9). For a new epicentre,
                // "Close simulation" first.
                self.toggle_region_card(c);
            } else {
                self.draft.quake.epicenter = c;
                self.draft.has_epicenter = true;
                // The epicentre changed: no longer a built-in scenario.
                self.draft.preset = None;
                self.cancel_sim();
            }
        }
        self.hover = out.hover;

        let felt = self.results.as_ref().and_then(|r| r.felt_radius_deg);
        if let Some(sim) = &self.sim {
            let (p, s) = sim.fronts(self.clock.t);
            let center = sim.quake.epicenter;
            for (front, color) in [(s, S_COLOR), (p, P_COLOR)] {
                if let Front::At(deg) = front
                    && deg > 0.0
                {
                    // Faint beyond the felt limit (Section 7.2).
                    let color = if felt.is_some_and(|f| deg > f) {
                        color.gamma_multiply(0.35)
                    } else {
                        color
                    };
                    let pts = geo::ring(center, deg, RING_POINTS);
                    self.map
                        .draw_lonlat_line(ui, rect, &pts, Stroke::new(2.0, color));
                }
            }
        } else if let Some(pts) = &self.draft.drawing {
            // While a branch is drawn the existing trace stays visible.
            if self.draft.drawing_branch {
                self.draw_fault(ui, rect, &self.draft.quake, false);
            }
            self.draw_trace_preview(ui, rect, pts, out.hover);
        } else if self.draft.has_epicenter {
            self.draw_fault(ui, rect, &self.draft.quake, false);
        }
        // If the simulation has ended and it was requested, the model's fault
        // rupture trace.
        if let Some(sim) = &self.sim
            && self.show_fault_trace
            && self.clock.t >= sim.end_time()
        {
            self.draw_fault(ui, rect, &sim.quake, true);
        }

        // Model validity limit (dashed): no intensity estimate beyond it.
        if self.sim.is_some()
            && let Some(limit) = self.results.as_ref().and_then(|r| r.model_limit.as_ref())
        {
            self.map.draw_lonlat_dashed(
                ui,
                rect,
                limit,
                Stroke::new(1.5, city_layer::model_limit_color()),
            );
        }

        // Facility and station markers go BELOW the city boxes and labels
        // (2026-11-27: they were drawn over the boxes); their labels come last.
        self.draw_district_base(ui, rect);
        let lines_tip = self.draw_base_lines(ui, rect);
        self.draw_hazard(ui, rect);
        let roads_tip = self.draw_roads(ui, rect);
        let infra_tip = self.draw_infra(ui, rect);
        let observed_tip = self.draw_observed(ui, rect);
        // Cities, P markers and Shindo boxes.
        let hover_pos = ui
            .input(|i| i.pointer.hover_pos())
            .filter(|p| rect.contains(*p));
        let mut hovered_city = None;
        if let Ok(layer) = &self.cities {
            let sim_state = match (&self.sim, &self.results) {
                (Some(_), Some(r)) => Some((r, self.ranked.as_slice(), self.clock.t)),
                _ => None,
            };
            hovered_city = layer
                .draw(
                    ui, rect, &self.map, sim_state, P_COLOR, hover_pos, self.scale,
                )
                .hovered;
        }

        if let Some(sim) = &self.sim {
            self.map.draw_epicenter(ui, rect, sim.quake.epicenter);
            self.legend(ui, rect);
            let gmm = seismira_core::shaking::Gmm::for_quake(&sim.quake);
            if let (Some(_), Some(gmm)) = (&self.results, gmm) {
                let limit = lang.t_args("model-limit", &[("km", lang.num(gmm.max_rrup_km(), 0))]);
                let title = match self.scale {
                    crate::mmi_style::Scale::Shindo => lang.t("shindo-legend"),
                    crate::mmi_style::Scale::Mmi => lang.t("mmi-legend"),
                };
                city_layer::draw_legend(ui, rect, &title, Some(&limit), self.scale);
            }
            self.draw_ground_failure(ui, rect);
            self.draw_tsunami(ui, rect);
            self.tsunami_legend(ui, rect);
        } else if self.draft.has_epicenter {
            self.map
                .draw_epicenter(ui, rect, self.draft.quake.epicenter);
        }
        // Development: `SEISMIRA_REGION=longitude,latitude` opens the card of
        // the region at that point without a click (for screenshot tests).
        if self.region_card.is_none()
            && let Some(v) = std::env::var("SEISMIRA_REGION").ok().map(|s| {
                s.split(',')
                    .filter_map(|x| x.trim().parse::<f64>().ok())
                    .collect::<Vec<_>>()
            })
            && let [lon, lat] = v[..]
        {
            self.toggle_region_card((lon, lat));
        }
        self.draw_user_overlays(ui, rect);
        self.screenshot_ui(ui, rect);
        self.draw_spectrum_marker(ui, rect);
        self.draw_hazard_legend(ui, rect);
        let labels = (lang.t("map-zoom-in"), lang.t("map-zoom-out"));
        if !self.recording() {
            self.map.zoom_buttons(ui, rect, (&labels.0, &labels.1));
        }
        self.record_caption(ui, rect);
        if let Some((id, at)) = self.region_card {
            self.draw_region_card(ui, rect, id, at, self.map.to_screen(rect, at));
        }
        if let (Some(i), Some(p)) = (hovered_city, hover_pos) {
            self.city_card(ui, rect, i, p);
        } else if let Some((i, p)) = self.dev_card(rect) {
            self.city_card(ui, rect, i, p);
        } else if let Some((text, at)) = infra_tip.or(observed_tip).or(roads_tip).or(lines_tip) {
            paint_map_tip(ui, rect, text, at);
        }

        let painter = ui.painter_at(rect);
        let weak = ui.visuals().weak_text_color();
        if !self.map.is_ready() {
            let msg = if self.map.errors().is_empty() {
                lang.t("map-loading")
            } else {
                format!(
                    "{}\n\npython3 scripts/prepare_data.py",
                    lang.t("map-missing")
                )
            };
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                msg,
                FontId::proportional(15.0),
                weak,
            );
        }
        // Cursor coordinates at the bottom left.
        if let Some((lon, lat)) = self.hover {
            let galley = painter.layout_no_wrap(
                match self.hazard_at(lon, lat) {
                    Some(h) => format!("{} · {h}", lang.lonlat(lon, lat)),
                    None => lang.lonlat(lon, lat),
                },
                FontId::proportional(13.0),
                ui.visuals().text_color(),
            );
            let pos = rect.left_bottom() + egui::vec2(10.0, -10.0 - galley.size().y);
            let bg = egui::Rect::from_min_size(pos, galley.size()).expand(4.0);
            painter.rect_filled(bg, 4.0, theme::box_bg(0.85));
            painter.galley(pos, galley, weak);
        }
    }
}

/// Area in which the windows stay: everything below the menu bar.
fn window_area(ctx: &egui::Context) -> egui::Rect {
    let mut r = ctx.content_rect();
    r.min.y += 32.0;
    r
}

/// Height of a long list in a window whose other content takes `other` points:
/// at most 300, less in a low application window.
fn list_height(ctx: &egui::Context, other: f32) -> f32 {
    (window_area(ctx).height() - other).clamp(90.0, 300.0)
}

/// Information card on the map: rows and (if any) an intensity box at the top
/// left (in the selected scale). The card is placed to the lower right of `at`,
/// or on the other side if it does not fit.
fn paint_card(
    ui: &egui::Ui,
    rect: egui::Rect,
    at: egui::Pos2,
    lines: Vec<(String, Color32)>,
    level: Option<crate::mmi_style::Level>,
) {
    let text = ui.visuals().text_color();
    let painter = ui.painter_at(rect);
    let font = FontId::proportional(13.0);
    let galleys: Vec<_> = lines
        .into_iter()
        .map(|(t, c)| painter.layout_no_wrap(t, font.clone(), c))
        .collect();
    let w = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max);
    let h: f32 = galleys.iter().map(|g| g.size().y + 2.0).sum();
    let badge = level.map_or(0.0, |l| shindo_style::box_size(l.label()).x + 6.0);
    let mut origin = at + egui::vec2(14.0, 14.0);
    let size = egui::vec2(w + badge + 16.0, h + 12.0);
    if origin.x + size.x > rect.right() {
        origin.x = at.x - 14.0 - size.x;
    }
    if origin.y + size.y > rect.bottom() {
        origin.y = at.y - 14.0 - size.y;
    }
    let card = egui::Rect::from_min_size(origin, size);
    painter.rect_filled(card, 6.0, ui.visuals().window_fill);
    painter.rect_stroke(
        card,
        6.0,
        ui.visuals().window_stroke,
        egui::StrokeKind::Inside,
    );
    if let Some(l) = level {
        let size = shindo_style::box_size(l.label());
        shindo_style::draw_labeled_box(
            &painter,
            card.left_top() + egui::vec2(8.0, 8.0) + size / 2.0,
            l.color(),
            l.label(),
        );
    }
    let mut y = card.top() + 6.0;
    for g in galleys {
        let gh = g.size().y;
        painter.galley(egui::pos2(card.left() + 8.0 + badge, y), g, text);
        y += gh + 2.0;
    }
}

fn quake_has_gmpe(q: &quake::Quake) -> bool {
    seismira_core::shaking::has_gmpe(q)
}

impl SeismiraApp {
    /// Fault plane: top edge and, for a dipping fault, the surface projection.
    /// - Preview (`trace = false`, before the simulation): thin and faint.
    ///   Section 6: this is NOT the resulting rupture trace.
    /// - Rupture trace (`trace = true`, at the end of the simulation, optional;
    ///   Section 2.8): the finite fault used in the computation, prominent. NO
    ///   animation of the propagation (Section 2).
    fn draw_fault(&self, ui: &egui::Ui, rect: egui::Rect, quake: &quake::Quake, trace: bool) {
        let rupture = seismira_core::rupture::Rupture::from_quake(quake);
        let (outline, edge) = if trace {
            (
                Stroke::new(1.5, theme::map_ink(0.59)),
                Stroke::new(3.0, theme::map_ink(1.0)),
            )
        } else {
            (
                Stroke::new(1.0, theme::map_ink(0.24)),
                Stroke::new(1.5, theme::map_ink(0.67)),
            )
        };
        let densify = |a: (f64, f64), b: (f64, f64)| -> Vec<(f64, f64)> {
            let mut b = b;
            if (b.0 - a.0).abs() > 180.0 {
                b.0 -= 360.0 * (b.0 - a.0).signum();
            }
            (0..=24)
                .map(|k| {
                    let f = f64::from(k) / 24.0;
                    (a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f)
                })
                .collect()
        };
        // Surface projection of each segment (if dipping) and the top edge
        // trace.
        for f in &rupture.segments {
            if f.dip < 89.0 {
                let c = f.surface_outline_lonlat();
                let mut ring = Vec::new();
                for k in 0..4 {
                    ring.extend(densify(c[k], c[(k + 1) % 4]));
                }
                self.map.draw_lonlat_line(ui, rect, &ring, outline);
            }
        }
        for tr in rupture.traces_lonlat() {
            let mut line = Vec::new();
            for w in tr.windows(2) {
                line.extend(densify(w[0], w[1]));
            }
            self.map.draw_lonlat_line(ui, rect, &line, edge);
        }
    }

    /// Fault trace being drawn: the points, the line between them and a dashed
    /// rubber band from the last point to the cursor.
    fn draw_trace_preview(
        &self,
        ui: &egui::Ui,
        rect: egui::Rect,
        pts: &[(f64, f64)],
        hover: Option<(f64, f64)>,
    ) {
        let edge = Stroke::new(2.5, theme::map_ink(1.0));
        if pts.len() >= 2 {
            self.map.draw_lonlat_line(ui, rect, pts, edge);
        }
        if let (Some(&last), Some(h)) = (pts.last(), hover) {
            self.map.draw_lonlat_dashed(
                ui,
                rect,
                &[last, h],
                Stroke::new(1.5, theme::map_ink(0.67)),
            );
        }
        let painter = ui.painter_at(rect);
        for &p in pts {
            let c = self.map.to_screen(rect, p);
            painter.circle_filled(c, 5.0, Color32::from_black_alpha(160));
            painter.circle_filled(c, 3.5, theme::map_ink(1.0));
        }
        // Update the rubber band as the cursor moves.
        if hover.is_some() {
            ui.ctx().request_repaint();
        }
    }

    /// Final intensity of the city in the selected scale (`None` if there is no
    /// result).
    fn city_level(&self, i: usize) -> Option<crate::mmi_style::Level> {
        let m = self.results.as_ref()?.sites[i].motion?;
        Some(crate::mmi_style::Level::of(self.scale, m.shindo(), m.mmi))
    }

    /// City card (on hover): Shindo and likely range, PGA, PGV, arrival times,
    /// S − P. The full city card comes in Phase 4.
    fn city_card(&self, ui: &egui::Ui, rect: egui::Rect, i: usize, at: egui::Pos2) {
        let lang = self.lang;
        let Ok(layer) = &self.cities else { return };
        let c = &layer.cities[i];
        let mut lines: Vec<(String, Color32)> = Vec::new();
        let text = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();
        let place = if c.admin1.is_empty() {
            String::from_utf8_lossy(&c.country).into_owned()
        } else {
            format!("{}, {}", c.admin1, String::from_utf8_lossy(&c.country))
        };
        lines.push((c.name.clone(), text));
        lines.push((place, weak));
        let mut level = None;
        if let (Some(sim), Some(res)) = (&self.sim, &self.results) {
            let r = &res.sites[i];
            match r.motion {
                Some(m) => {
                    let (lo, hi) = m.shindo_range();
                    level = Some(crate::mmi_style::Level::of(self.scale, m.shindo(), m.mmi));
                    // The row of the selected scale first (the same scale as
                    // the box).
                    let first = lines.len();
                    lines.push((
                        lang.t_args(
                            "tip-shindo",
                            &[
                                ("s", m.shindo().to_string()),
                                ("i", lang.num(seismira_core::intensity::round_jma(m.jma), 1)),
                                ("lo", lo.to_string()),
                                ("hi", hi.to_string()),
                            ],
                        ),
                        text,
                    ));
                    let (mmi_lo, mmi_hi) = m.mmi_range();
                    let mmi_line = (
                        lang.t_args(
                            "tip-mmi",
                            &[
                                ("roman", seismira_core::mmi::roman(m.mmi).to_owned()),
                                ("v", lang.num(m.mmi, 1)),
                                ("lo", seismira_core::mmi::roman(mmi_lo).to_owned()),
                                ("hi", seismira_core::mmi::roman(mmi_hi).to_owned()),
                            ],
                        ),
                        text,
                    );
                    match self.scale {
                        crate::mmi_style::Scale::Shindo => lines.push(mmi_line),
                        crate::mmi_style::Scale::Mmi => lines.insert(first, mmi_line),
                    }
                    lines.push((
                        lang.t_args("tip-pga", &[("v", lang.num(m.pga.median() * 100.0, 1))]),
                        text,
                    ));
                    lines.push((
                        lang.t_args("tip-pgv", &[("v", lang.num(m.pgv.median(), 1))]),
                        text,
                    ));
                }
                None if quake_has_gmpe(&sim.quake) => {
                    lines.push((lang.t("tip-outside-model"), weak))
                }
                None => lines.push((lang.t("no-gmpe-short"), weak)),
            }
            if let (Some(tp), Some(ts)) = (r.t_p, r.t_s) {
                lines.push((
                    lang.t_args(
                        "tip-arrivals",
                        &[
                            ("p", timeline::format_hms(tp)),
                            ("s", timeline::format_hms(ts)),
                            ("sp", lang.num(ts - tp, 1)),
                        ],
                    ),
                    text,
                ));
            }
            // Early warning time (if a warning was issued and the city has
            // Shindo ≥ 4).
            if let (Some(alert), Some(ts), Some(m)) = (&self.alert, r.t_s, r.motion)
                && seismira_core::warning::region_covered(m.shindo())
            {
                let lead = seismira_core::warning::lead_time(ts, alert.t);
                lines.push(if lead > 0.0 {
                    (
                        lang.t_args("tip-lead-time", &[("s", lang.num(lead, 1))]),
                        text,
                    )
                } else {
                    (lang.t("tip-blind-zone"), text)
                });
            } else if self.draft.network == seismira_core::warning::Network::Off
                && r.motion
                    .is_some_and(|m| seismira_core::warning::region_covered(m.shindo()))
            {
                lines.push((lang.t("eew-none-card"), weak));
            }
            lines.push((
                lang.t_args("tip-distance", &[("d", lang.num(r.dist.rrup, 0))]),
                weak,
            ));
            if r.motion.is_some() {
                use seismira_core::site::Vs30Source;
                let v = lang.num(r.site.vs30, 0);
                let key = match r.site.source {
                    Vs30Source::Map => "tip-vs30-map",
                    Vs30Source::Nearby => "tip-vs30-nearby",
                    Vs30Source::Reference => "tip-vs30-reference",
                    Vs30Source::Built => "tip-vs30-built",
                    Vs30Source::User => "tip-vs30-user",
                };
                lines.push((lang.t_args(key, &[("v", v)]), weak));
                if r.backarc {
                    lines.push((lang.t("tip-backarc"), text));
                }
                if let Some([m, lo, hi]) = self
                    .damage
                    .as_ref()
                    .and_then(|d| d.cities.get(i).copied().flatten())
                {
                    let heavy = |d: [f64; 4]| d[2] + d[3];
                    lines.push((
                        lang.t_args(
                            "tip-damage",
                            &[
                                ("p", fmt_percent(lang, heavy(m))),
                                ("lo", fmt_percent(lang, heavy(lo))),
                                ("hi", fmt_percent(lang, heavy(hi))),
                            ],
                        ),
                        text,
                    ));
                    lines.push((lang.t("tip-damage-note"), weak));
                }
                if let (Some(sd), Some(effect)) = (r.site.vs30_ln_sd, r.jma_vs30_effect) {
                    lines.push((
                        lang.t_args(
                            "tip-vs30-sd",
                            &[("f", lang.num(sd.exp(), 2)), ("d", lang.num(effect, 1))],
                        ),
                        weak,
                    ));
                }
                if (r.vs30_used - r.site.vs30).abs() > 0.5 {
                    lines.push((
                        lang.t_args("tip-vs30-clamped", &[("v", lang.num(r.vs30_used, 0))]),
                        weak,
                    ));
                }
            }
        }
        paint_card(ui, rect, at, lines, level);
    }

    /// Time of the first notification after `t` ("jump to next event"): core
    /// events, early warning, region and city notifications.
    fn next_event_after(&self, t: f64) -> Option<f64> {
        let sim = self.sim.as_ref()?;
        sim.next_event_after(t)
            .into_iter()
            .chain(self.alert.iter().map(|a| a.t))
            .chain(self.region_events.iter().map(|e| e.t))
            .chain(self.city_events.iter().map(|e| e.t))
            .chain(
                compute::GroundKind::ALL
                    .into_iter()
                    .filter(|&k| self.ground_shown(k))
                    .flat_map(|k| self.ground_failure[k as usize].1.iter().map(|b| b.t)),
            )
            .chain(
                self.tsunami
                    .iter()
                    .filter(|_| self.show_tsunami)
                    .flat_map(|ts| {
                        std::iter::once(crate::tsunami::ISSUE_S)
                            .chain(ts.region_arrivals().into_iter().map(|r| r.t))
                    }),
            )
            .filter(|&et| et > t + 1e-6)
            .min_by(f64::total_cmp)
    }

    /// Opens the card of the region at the clicked point; closes it when the
    /// same region or a place without a result (sea, outside the model) is
    /// clicked.
    fn toggle_region_card(&mut self, lonlat: (f64, f64)) {
        let id = self
            .regions
            .as_ref()
            .and_then(|r| r.map.id_at(lonlat.0, lonlat.1).ok())
            .filter(|id| self.region_results.iter().any(|r| r.summary.id == *id));
        self.region_card = match (id, self.region_card) {
            (Some(id), Some((open, _))) if id == open => None,
            (Some(id), _) => Some((id, lonlat)),
            (None, _) => None,
        };
    }

    /// The hypothetical early warning from the region results and the chosen
    /// station network (no new computation of the shaking).
    fn update_alert(&mut self) {
        self.alert = match (&self.travel_times, &self.sim) {
            (Ok(tt), Some(sim)) => early_warning(
                &self.region_results,
                tt,
                sim.quake.depth_km,
                self.draft.network,
                self.results.as_ref().map_or(Some(0.0), |c| c.land_km),
            ),
            _ => None,
        };
    }

    /// Region card (Section 10): maximum and widespread Shindo, arrivals, early
    /// warning. The values are the final estimate (as on the city card).
    /// Estimated damage is added in Phase 6, tsunami in Phase 8.
    fn draw_region_card(
        &self,
        ui: &egui::Ui,
        rect: egui::Rect,
        id: seismira_core::region::RegionId,
        lonlat: (f64, f64),
        at: egui::Pos2,
    ) {
        let lang = self.lang;
        let (Some(regions), Some(res)) = (
            &self.regions,
            self.region_results.iter().find(|r| r.summary.id == id),
        ) else {
            return;
        };
        let Some(info) = regions.info(id) else { return };
        let s = &res.summary;
        let text = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();
        let name = lang.region_name(info).to_owned();
        let mut lines = vec![(name, text), (info.iso.clone(), weak)];
        let mw = self.sim.as_ref().map_or(0.0, |s| s.quake.mw);
        let max = region_level(self.scale, mw, s.max, s.pgv_max);
        let typical = region_level(self.scale, mw, s.typical, s.pgv_typical);
        // "Highest: city" only if the city's value equals the region's (the
        // region value comes from the grid; same rule as the notifications).
        let city = self
            .cities
            .as_ref()
            .ok()
            .zip(res.best_city)
            .filter(|&(_, i)| self.city_level(i) == Some(max))
            .map(|(l, i)| l.cities[i].name.clone());
        lines.push((
            match city {
                Some(city) => {
                    lang.t_args("region-max-city", &[("s", max.text(lang)), ("city", city)])
                }
                None => lang.t_args("region-max", &[("s", max.text(lang))]),
            },
            text,
        ));
        lines.push((
            lang.t_args("region-typical", &[("s", typical.text(lang))]),
            text,
        ));
        // District of the clicked point (Türkiye): its name and maximum value.
        if let Some(d) = regions.districts.as_ref()
            && let Ok(did) = d.map.id_at(lonlat.0, lonlat.1)
            && let Some(dres) = self.district_results.iter().find(|r| r.summary.id == did)
            && let Some(dinfo) = d.info(did)
        {
            let ds = &dres.summary;
            lines.push((
                lang.t_args(
                    "region-district",
                    &[
                        ("name", dinfo.name_tr.clone()),
                        (
                            "s",
                            region_level(self.scale, mw, ds.max, ds.pgv_max).text(lang),
                        ),
                    ],
                ),
                text,
            ));
        }
        lines.push((
            lang.t_args(
                "region-arrivals",
                &[
                    ("p", timeline::format_hms(s.t_first_p)),
                    ("s", timeline::format_hms(s.t_first_s)),
                ],
            ),
            text,
        ));
        if let Some(alert) = &self.alert {
            lines.push(if !alert.regions.contains(&id) {
                (lang.t("region-not-covered"), weak)
            } else {
                let lead = seismira_core::warning::lead_time(s.t_first_s, alert.t);
                if lead > 0.0 {
                    (
                        lang.t_args("region-lead", &[("s", lang.num(lead, 1))]),
                        text,
                    )
                } else {
                    (lang.t("region-blind"), text)
                }
            });
        } else if self.draft.network == seismira_core::warning::Network::Off
            && seismira_core::warning::region_covered(s.max)
        {
            lines.push((lang.t("eew-none-card"), weak));
        }
        // Tsunami: highest category on the region's coast, estimate, first
        // arrival.
        if self.show_tsunami
            && self.clock.t >= crate::tsunami::ISSUE_S
            && let Some(&(cat, h, eta)) = self.tsunami_regions.get(&id)
        {
            let h = h.map_or_else(
                || lang.t("tsunami-no-height"),
                |m| {
                    lang.t_args(
                        "tsunami-height",
                        &[("m", lang.num(m, if m < 10.0 { 1 } else { 0 }))],
                    )
                },
            );
            lines.push((
                lang.t_args(
                    "region-tsunami",
                    &[
                        ("cat", lang.t(cat.key())),
                        ("h", h),
                        ("eta", timeline::format_hms(eta)),
                    ],
                ),
                text,
            ));
        }
        // Liquefaction and landslide: if the first square has appeared in the
        // region (and the layer is on).
        for kind in compute::GroundKind::ALL {
            let (show, key) = match kind {
                compute::GroundKind::Liquefaction => (self.show_ground, "region-liquefaction"),
                compute::GroundKind::Landslide => (self.show_landslide, "region-landslide"),
            };
            let regions = &self.ground_failure[kind as usize].0;
            if show
                && let Ok(k) = regions.binary_search_by_key(&id, |r| r.id)
                && self.clock.t >= regions[k].t_first
            {
                let fmt = |km2: f64| {
                    if km2 < 10.0 {
                        lang.num(km2, 1)
                    } else {
                        lang.num(km2, 0)
                    }
                };
                let [m, lo, hi] = regions[k].km2;
                lines.push((
                    lang.t_args(key, &[("km2", fmt(m)), ("lo", fmt(lo)), ("hi", fmt(hi))]),
                    text,
                ));
            }
        }
        match self.damage.as_ref().and_then(|d| d.region(id)) {
            Some(d) if d.buildings > 0.0 => {
                let heavy = |x: &[f64; 4]| x[2] + x[3];
                let pct = |x: f64| fmt_percent(lang, x / d.buildings);
                lines.push((
                    lang.t_args("region-damage-head", &[("n", fmt_count(lang, d.buildings))]),
                    weak,
                ));
                let h = heavy(&d.median);
                lines.push((
                    if h < 1.0 {
                        lang.t("region-damage-heavy-none")
                    } else {
                        lang.t_args(
                            "region-damage-heavy",
                            &[
                                ("n", fmt_count(lang, h)),
                                ("p", pct(h)),
                                ("lo", pct(heavy(&d.low))),
                                ("hi", pct(heavy(&d.high))),
                            ],
                        )
                    },
                    text,
                ));
                if d.median[1] >= 1.0 {
                    lines.push((
                        lang.t_args(
                            "region-damage-moderate",
                            &[("n", fmt_count(lang, d.median[1])), ("p", pct(d.median[1]))],
                        ),
                        text,
                    ));
                }
            }
            _ => match self.damage.as_ref().and_then(|d| d.loss(id)) {
                Some(l) if l.cost > 0.0 => {
                    let pct = |x: f64| fmt_percent(lang, x);
                    let [m, lo, hi] = l.ratio;
                    lines.push((lang.t("region-loss-head"), weak));
                    lines.push((
                        if m < 0.0005 {
                            lang.t("region-loss-none")
                        } else {
                            lang.t_args(
                                "region-loss-ratio",
                                &[("p", pct(m)), ("lo", pct(lo)), ("hi", pct(hi))],
                            )
                        },
                        text,
                    ));
                }
                _ if self.damage.is_some() => {
                    lines.push((
                        lang.t(if self.vuln.get().is_some_and(Option::is_some) {
                            "region-damage-nodata"
                        } else {
                            "region-damage-nodata-nogem"
                        }),
                        weak,
                    ));
                }
                _ => {}
            },
        }
        paint_card(ui, rect, at, lines, Some(max));
    }

    /// End of the simulation: the S front or the last tsunami arrival (+10
    /// min).
    fn sim_end(&self) -> Option<f64> {
        let sim = self.sim.as_ref()?;
        let tsu = self
            .tsunami
            .as_ref()
            .and_then(crate::tsunami::TsunamiResult::end_time)
            .unwrap_or(0.0);
        Some(sim.end_time().max(tsu))
    }

    /// Tsunami coastline and tooltip (Section 2.7): from the moment of
    /// the warning (~3 min after the earthquake), in JMA colours, blinking
    /// FULLY at 1 Hz (on/off, [`crate::ground_style::blink`]; steady with
    /// "Reduce motion"). Neighbouring coastal points are joined by a thick band
    /// (user request, 2026-11-23); between two points of different categories
    /// the colour changes in the middle of the piece.
    fn draw_tsunami(&self, ui: &egui::Ui, rect: egui::Rect) {
        use crate::tsunami::{Category, ISSUE_S};
        let Some(ts) = &self.tsunami else {
            return;
        };
        if !self.show_tsunami || self.clock.t < ISSUE_S || ts.coast.is_empty() {
            return;
        }
        let lang = self.lang;
        let (alpha, next_toggle) =
            crate::ground_style::blink(self.wall_time(ui), self.reduce_motion);
        let painter = ui.painter_at(rect);
        let hover = ui
            .input(|i| i.pointer.hover_pos())
            .filter(|p| rect.contains(*p));
        let mut best: Option<(f32, &crate::tsunami::CoastNote)> = None;
        let inner = tsunami_width;
        const OUTER: f32 = TSUNAMI_OUTER;
        let font = FontId::proportional(12.0);
        let shadow = Color32::from_black_alpha((150.0 * alpha) as u8);
        let ll = |i: u32| {
            let c = &ts.coast[i as usize];
            (c.lon, c.lat)
        };
        // Pieces (screen ends, categories of both ends), in the visible copies.
        let segs: Vec<([egui::Pos2; 2], Category, Category)> = ts
            .links
            .iter()
            .flat_map(|&(a, b)| {
                let (ca, cb) = (ts.coast[a as usize].category, ts.coast[b as usize].category);
                self.map
                    .segment_positions(rect, ll(a), ll(b))
                    .into_iter()
                    .map(move |s| (s, ca, cb))
            })
            .collect();
        let points: Vec<(egui::Pos2, &crate::tsunami::CoastNote)> = ts
            .coast
            .iter()
            .flat_map(|c| {
                self.map
                    .screen_positions(rect, (c.lon, c.lat))
                    .into_iter()
                    .map(move |p| (p, c))
            })
            .collect();
        // First the dark edge (the whole band), then the colours; lower
        // categories first so that the higher ones stay on top. The circles at
        // the ends round the joints and also show unconnected points.
        for (s, _, _) in &segs {
            painter.line_segment(*s, Stroke::new(OUTER, shadow));
        }
        for (p, _) in &points {
            painter.circle_filled(*p, OUTER / 2.0, shadow);
        }
        for cat in [Category::Advisory, Category::Warning, Category::Major] {
            let stroke = Stroke::new(inner(cat), cat.color().gamma_multiply(alpha));
            for &([p, q], ca, cb) in &segs {
                let m = p.lerp(q, 0.5);
                if ca == cat {
                    painter.line_segment([p, if cb == cat { q } else { m }], stroke);
                }
                if cb == cat && ca != cat {
                    painter.line_segment([m, q], stroke);
                }
            }
            for &(p, c) in points.iter().filter(|(_, c)| c.category == cat) {
                painter.circle_filled(p, inner(cat) / 2.0, stroke.color);
                if let Some(h) = hover {
                    let d = h.distance(p);
                    if d < 8.0 && best.is_none_or(|(bd, _)| d < bd) {
                        best = Some((d, c));
                    }
                }
            }
        }
        // Tooltip: the nearest point.
        if let Some((_, c)) = best
            && let Some(hp) = hover
        {
            let place = c
                .place
                .as_ref()
                .map_or_else(|| lang.t("tsunami-unnamed"), |(n, r)| format!("{n} ({r})"));
            let height = c.height.map_or_else(
                || lang.t("tsunami-no-height"),
                |m| {
                    lang.t_args(
                        "tsunami-height",
                        &[("m", lang.num(m, if m < 10.0 { 1 } else { 0 }))],
                    )
                },
            );
            let text = lang.t_args(
                "tsunami-tip",
                &[
                    ("place", place),
                    ("cat", lang.t(c.category.key())),
                    ("h", height),
                    ("eta", timeline::format_hms(c.eta_s)),
                ],
            );
            let g = painter.layout_no_wrap(text, font, theme::box_text());
            let r = egui::Rect::from_min_size(hp + egui::vec2(14.0, 10.0), g.size()).expand(5.0);
            painter.rect_filled(r, 4.0, theme::box_bg(0.95));
            painter.galley(r.min + egui::vec2(5.0, 5.0), g, theme::box_text());
        }
        // Redraw only at the on/off moments (Section 11).
        if next_toggle.is_finite() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(next_toggle));
        }
    }

    /// Tsunami legend at the bottom left: the warning categories from the
    /// moment of the warning, and the colours of the waves at sea with the
    /// progress of their computation. The long note wraps when the map is
    /// narrow.
    fn tsunami_legend(&self, ui: &egui::Ui, rect: egui::Rect) {
        use crate::tsunami::{Category, ISSUE_S};
        enum Mark {
            None,
            Coast(Category),
            Waves,
        }
        if self.tsunami.as_ref().is_none_or(|t| t.coast.is_empty()) {
            return;
        }
        let lang = self.lang;
        let mut rows: Vec<(Mark, String, bool)> = Vec::new();
        if self.show_tsunami && self.clock.t >= ISSUE_S {
            rows.push((Mark::None, lang.t("tsunami-legend-title"), false));
            for (c, k) in [
                (Category::Major, "tsunami-legend-major"),
                (Category::Warning, "tsunami-legend-warning"),
                (Category::Advisory, "tsunami-legend-advisory"),
            ] {
                rows.push((Mark::Coast(c), lang.t(k), false));
            }
            rows.push((Mark::None, lang.t("tsunami-legend-note"), true));
        }
        if let Some(w) = self.waves.as_ref().filter(|_| self.show_waves) {
            let m = |v: f32| lang.num(f64::from(v), if v < 0.1 { 2 } else { 0 });
            rows.push((
                Mark::Waves,
                lang.t_args(
                    "waves-legend",
                    &[
                        ("low", m(crate::map::WAVE_LOW_M)),
                        ("high", m(crate::map::WAVE_HIGH_M)),
                    ],
                ),
                false,
            ));
            let done = w.len();
            if done < w.total {
                let pct = lang.num((100 * done / w.total) as f64, 0);
                rows.push((Mark::None, lang.t_args("waves-busy", &[("p", pct)]), true));
            }
        }
        if rows.is_empty() {
            return;
        }
        let painter = ui.painter_at(rect);
        const LEGENDS_RIGHT: f32 = 320.0;
        // Width of the mark column (the wave bar is the widest).
        let mark_w = if rows.iter().any(|r| matches!(r.0, Mark::Waves)) {
            46.0
        } else {
            12.0
        };
        let font = FontId::proportional(12.0);
        let max_w = (rect.width() - LEGENDS_RIGHT - 30.0).clamp(240.0, 560.0);
        let galleys: Vec<_> = rows
            .iter()
            .map(|(_, t, weak)| {
                let c = if *weak {
                    ui.visuals().weak_text_color()
                } else {
                    ui.visuals().text_color()
                };
                painter.layout(t.clone(), font.clone(), c, max_w)
            })
            .collect();
        let w = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max) + mark_w + 14.0;
        let row_h = |g: &egui::Galley| g.size().y + 1.0;
        let h = galleys.iter().map(|g| row_h(g)).sum::<f32>() + 10.0;
        // On a narrow map there is no room next to the legends at the bottom
        // right: this one goes to the top left.
        let top = if w + LEGENDS_RIGHT > rect.width() {
            rect.top() + 12.0
        } else {
            rect.bottom() - 48.0 - h
        };
        let bg = egui::Rect::from_min_size(egui::pos2(rect.left() + 12.0, top), egui::vec2(w, h));
        painter.rect_filled(bg, 4.0, theme::box_bg(0.85));
        let mut y = bg.top() + 5.0;
        for ((mark, _, _), g) in rows.iter().zip(galleys) {
            let x = bg.left() + 6.0;
            match mark {
                Mark::None => {}
                Mark::Coast(c) => {
                    let (a, b) = (egui::pos2(x, y + 8.0), egui::pos2(x + 12.0, y + 8.0));
                    painter.line_segment(
                        [a, b],
                        Stroke::new(TSUNAMI_OUTER, Color32::from_black_alpha(150)),
                    );
                    painter.line_segment([a, b], Stroke::new(tsunami_width(*c), c.color()));
                }
                // Trough on the left, crest on the right, over the sea colour.
                Mark::Waves => {
                    let bar =
                        egui::Rect::from_min_size(egui::pos2(x, y + 3.0), egui::vec2(mark_w, 9.0));
                    painter.rect_filled(bar, 0.0, theme::map_bg());
                    let [crest, trough] = theme::wave_colors();
                    let mut mesh = egui::Mesh::default();
                    let mid = bar.center().x;
                    for (x, c) in [
                        (bar.left(), trough),
                        (mid, Color32::TRANSPARENT),
                        (bar.right(), crest),
                    ] {
                        mesh.colored_vertex(egui::pos2(x, bar.top()), c);
                        mesh.colored_vertex(egui::pos2(x, bar.bottom()), c);
                    }
                    for k in [0, 2] {
                        mesh.add_triangle(k, k + 1, k + 2);
                        mesh.add_triangle(k + 1, k + 2, k + 3);
                    }
                    painter.add(mesh);
                }
            }
            let dy = row_h(&g);
            painter.galley(egui::pos2(x + mark_w + 6.0, y), g, theme::box_text());
            y += dy;
        }
    }

    /// Is the layer of this kind on in the View menu?
    fn ground_shown(&self, kind: compute::GroundKind) -> bool {
        match kind {
            compute::GroundKind::Liquefaction => self.show_ground,
            compute::GroundKind::Landslide => self.show_landslide,
        }
    }

    /// Letter and name of the kind (square corner, legend, notification).
    fn ground_label(&self, kind: compute::GroundKind) -> (String, String) {
        let lang = self.lang;
        match kind {
            compute::GroundKind::Liquefaction => (
                lang.t("ground-letter-liquefaction"),
                lang.t("ground-name-liquefaction"),
            ),
            compute::GroundKind::Landslide => (
                lang.t("ground-letter-landslide"),
                lang.t("ground-name-landslide"),
            ),
        }
    }

    /// Red squares that have appeared, and their legend (Section 2.6).
    fn draw_ground_failure(&self, ui: &egui::Ui, rect: egui::Rect) {
        let now = self.clock.t;
        let alpha = crate::ground_style::pulse(self.wall_time(ui), self.reduce_motion);
        let mut legend = Vec::new();
        let labels: Vec<(String, String)> = compute::GroundKind::ALL
            .iter()
            .map(|&k| self.ground_label(k))
            .collect();
        let mut boxes = Vec::new();
        for kind in compute::GroundKind::ALL {
            if !self.ground_shown(kind) {
                continue;
            }
            let letter = labels[kind as usize].0.as_str();
            let n0 = boxes.len();
            boxes.extend(
                self.ground_failure[kind as usize]
                    .1
                    .iter()
                    .take_while(|b| b.t <= now)
                    .map(|b| {
                        (
                            b.bounds,
                            alpha,
                            letter,
                            kind == compute::GroundKind::Landslide,
                        )
                    }),
            );
            if boxes.len() > n0 {
                legend.push(labels[kind as usize].clone());
            }
        }
        if boxes.is_empty() {
            return;
        }
        self.map.draw_ground_boxes(ui, rect, &boxes);
        crate::ground_style::draw_legend(ui, rect, self.lang, &legend);
        if !self.reduce_motion {
            ui.ctx().request_repaint();
        }
    }

    fn cancel_sim(&mut self) {
        self.record_reset();
        self.region_card = None;
        self.job = None; // Drop → background computation cancelled
        self.map.set_grid(None);
        self.ground_failure = Default::default();
        self.tsunami = None;
        self.waves = None;
        self.map.set_waves(None);
        self.tsunami_regions.clear();
        self.map.set_region_lines(None);
        self.map.set_region_styles(Vec::new());
        self.region_shown.clear();
        self.results = None;
        self.ranked.clear();
        self.city_events.clear();
        self.region_events.clear();
        self.region_results.clear();
        self.district_results.clear();
        self.damage = None;
        self.alert = None;
        self.sim = None;
        self.user.grid = None;
        self.user.inventory_results = None;
        self.spectrum.clear();
        self.infra.results = None;
        self.roads.results = None;
        self.batch.on_map = false;
        self.clock = Clock {
            speed: self.clock.speed,
            ..Clock::default()
        };
    }

    fn start_sim(&mut self, ctx: &egui::Context) {
        let Ok(tt) = &self.travel_times else {
            return;
        };
        let tt = tt.clone();
        if quake::validate(&self.draft.quake)
            .iter()
            .any(|i| i.blocks())
        {
            log::warn!("geçersiz girdiyle başlatma engellendi");
            return;
        }
        self.cancel_sim();
        self.sim = Simulation::new(self.draft.quake, &tt);
        self.spawn_job(ctx);
        self.clock = Clock {
            t: 0.0,
            playing: self.sim.is_some(),
            speed: self.clock.speed,
        };
    }

    /// (Re)starts the background computation of the open simulation; the old
    /// job is cancelled when dropped, and new results replace the old ones as
    /// they arrive.
    fn spawn_job(&mut self, ctx: &egui::Context) {
        let Ok(tt) = &self.travel_times else {
            return;
        };
        let tt = tt.clone();
        if let Some(sim) = &self.sim
            && let Ok(layer) = &self.cities
        {
            let data = compute::Datasets {
                cities: layer.cities.clone(),
                city_sites: layer.sites.clone(),
                tt,
                vs30: self.vs30.clone(),
                regions: self.regions.clone(),
                slab: self.slab.clone(),
                exposure: self.exposure.clone(),
                vuln: self.vuln.clone(),
                infra: self.infra_data.clone(),
                roads: self.roads_data.clone(),
                ground: self.ground.clone(),
                tsunami: self.tsunami_data.clone(),
                gpu: self.gpu.clone(),
                waves: self.show_waves,
                quality: self.quality,
                user_vs30: self.user.vs30.clone(),
                inventory: self.user.inventory.clone(),
            };
            self.job = Some(compute::Job::spawn(sim.quake, data, ctx.clone()));
        }
    }

    /// Wave colour legend at the top right.
    fn legend(&self, ui: &egui::Ui, rect: egui::Rect) {
        let painter = ui.painter_at(rect);
        let font = FontId::proportional(13.0);
        let color = ui.visuals().text_color();
        let rows = [("wave-p", P_COLOR), ("wave-s", S_COLOR)].map(|(k, c)| {
            (
                painter.layout_no_wrap(self.lang.t(k), font.clone(), color),
                c,
            )
        });
        const ROW: f32 = 19.0;
        let w = rows.iter().map(|(g, _)| g.size().x).fold(0.0, f32::max) + 26.0;
        let origin = rect.right_top() + egui::vec2(-16.0 - w, 14.0);
        let bg = egui::Rect::from_min_size(origin, egui::vec2(w, ROW * rows.len() as f32));
        painter.rect_filled(bg.expand2(egui::vec2(6.0, 4.0)), 4.0, theme::box_bg(0.85));
        for (k, (galley, line)) in rows.into_iter().enumerate() {
            let mid = origin.y + ROW * (k as f32 + 0.5);
            painter.line_segment(
                [egui::pos2(origin.x, mid), egui::pos2(origin.x + 20.0, mid)],
                Stroke::new(2.0, line),
            );
            let pos = egui::pos2(origin.x + 26.0, mid - galley.size().y / 2.0);
            painter.galley(pos, galley, color);
        }
    }

    fn event_text(&self, sim: &Simulation, e: &Event) -> String {
        let lang = self.lang;
        let limit = || lang.num(sim.max_distance(), 0);
        match e.kind {
            EventKind::Origin => lang.t_args(
                "event-origin",
                &[
                    ("mw", lang.num(sim.quake.mw, 1)),
                    ("depth", lang.num(sim.quake.depth_km, 0)),
                ],
            ),
            EventKind::Surfaced(Phase::P) => lang.t("event-surfaced-p"),
            EventKind::Surfaced(Phase::S) => lang.t("event-surfaced-s"),
            EventKind::ReachedLimit(Phase::P) => lang.t_args("event-limit-p", &[("deg", limit())]),
            EventKind::ReachedLimit(Phase::S) => lang.t_args("event-limit-s", &[("deg", limit())]),
        }
    }

    /// Left panel: notification feed, newest on top. Clicking moves the map
    /// there.
    fn notifications(&mut self, ui: &mut egui::Ui) {
        let lang = self.lang;
        ui.add_space(6.0);
        ui.heading(lang.t("panel-notifications"));
        let Some(sim) = &self.sim else {
            ui.label(RichText::new(lang.t("notifications-empty")).weak());
            return;
        };
        // Core events and city events in a single feed, by time.
        struct Note {
            t: f64,
            text: String,
            color: Color32,
            badge: Option<crate::mmi_style::Level>,
            at: (f64, f64),
        }
        let mw = sim.quake.mw;
        let now = self.clock.t;
        let mut notes: Vec<Note> = sim
            .events_until(now)
            .iter()
            .map(|e| Note {
                t: e.t,
                text: self.event_text(sim, e),
                color: match e.kind {
                    EventKind::Origin => Color32::from_rgb(0xFF, 0x6B, 0x6B),
                    EventKind::Surfaced(_) => ui.visuals().text_color(),
                    EventKind::ReachedLimit(_) => ui.visuals().weak_text_color(),
                },
                badge: None,
                at: e.location,
            })
            .collect();
        if let Ok(layer) = &self.cities {
            for e in self.city_events.iter().filter(|e| e.t <= now) {
                let c = &layer.cities[e.city];
                let (text, badge) = match e.kind {
                    CityEventKind::PArrived => (
                        lang.t_args("city-p-arrived", &[("city", c.name.clone())]),
                        None,
                    ),
                    CityEventKind::Shindo(s) => {
                        let level = self
                            .city_level(e.city)
                            .unwrap_or(crate::mmi_style::Level::Shindo(s));
                        let main = &layer.cities[e.region_main];
                        // Region name: province/state (GeoNames admin1);
                        // otherwise the most populous city of the region.
                        let region = if c.admin1.is_empty() {
                            main.name.clone()
                        } else {
                            c.admin1.clone()
                        };
                        let text = if region == c.name {
                            lang.t_args(
                                "city-shindo",
                                &[("city", c.name.clone()), ("shindo", level.text(lang))],
                            )
                        } else {
                            lang.t_args(
                                "region-shindo",
                                &[
                                    ("region", region),
                                    ("city", c.name.clone()),
                                    ("shindo", level.text(lang)),
                                ],
                            )
                        };
                        (text, Some((level, s)))
                    }
                };
                notes.push(Note {
                    t: e.t,
                    text,
                    // Highlight: the same Shindo criterion as the notification
                    // selection.
                    color: if badge.is_some_and(|(_, s)| s >= Shindo::S5Lower) {
                        Color32::from_rgb(0xFF, 0x9A, 0x6B)
                    } else {
                        ui.visuals().text_color()
                    },
                    badge: badge.map(|(l, _)| l),
                    at: (c.lon, c.lat),
                });
            }
        }
        if let Some(regions) = &self.regions {
            for e in self.region_events.iter().filter(|e| e.t <= now) {
                let Some(info) = regions.info(e.region) else {
                    continue;
                };
                let region = lang.region_name(info).to_owned();
                let level = region_level(self.scale, mw, e.shindo, e.pgv);
                // "Highest: city" only if the city's value equals the maximum
                // of the region (the region value comes from the grid).
                let city = self
                    .cities
                    .as_ref()
                    .ok()
                    .zip(e.best_city)
                    .filter(|&(_, i)| self.city_level(i) == Some(level))
                    .map(|(l, i)| l.cities[i].name.clone())
                    .filter(|c| *c != region);
                let text = match city {
                    Some(city) => lang.t_args(
                        "region-shindo",
                        &[
                            ("region", region),
                            ("city", city),
                            ("shindo", level.text(lang)),
                        ],
                    ),
                    None => lang.t_args(
                        "city-shindo",
                        &[("city", region), ("shindo", level.text(lang))],
                    ),
                };
                notes.push(Note {
                    t: e.t,
                    text,
                    color: if e.shindo >= Shindo::S5Lower {
                        Color32::from_rgb(0xFF, 0x9A, 0x6B)
                    } else {
                        ui.visuals().text_color()
                    },
                    badge: Some(level),
                    at: e.at,
                });
            }
        }
        if let (Some(alert), Some(regions)) = (&self.alert, &self.regions)
            && alert.t <= now
        {
            const SHOWN: usize = 6;
            let names: Vec<String> = alert
                .regions
                .iter()
                .take(SHOWN)
                .filter_map(|&id| regions.info(id))
                .map(|i| lang.region_name(i).to_owned())
                .collect();
            let mut list = names.join(", ");
            if alert.regions.len() > SHOWN {
                list = lang.t_args(
                    "early-warning-more",
                    &[
                        ("regions", list),
                        ("n", (alert.regions.len() - SHOWN).to_string()),
                    ],
                );
            }
            notes.push(Note {
                t: alert.t,
                text: lang.t_args("early-warning", &[("regions", list)]),
                color: Color32::WHITE,
                badge: None,
                at: sim.quake.epicenter,
            });
        }
        // Tsunami: warning (~3 min) and the first arrival per province.
        if let Some(ts) = self.tsunami.as_ref().filter(|_| self.show_tsunami) {
            use crate::tsunami::{Category, ISSUE_S};
            use seismira_core::tsunami::trigger::{Assessment, Reason};
            if now >= ISSUE_S {
                match ts.assessment {
                    Assessment::Information(r) => notes.push(Note {
                        t: ISSUE_S,
                        text: lang.t(match r {
                            Reason::TooSmall => "tsunami-info-small",
                            Reason::TooDeep => "tsunami-info-deep",
                            Reason::Inland => "tsunami-info-inland",
                        }),
                        color: ui.visuals().text_color(),
                        badge: None,
                        at: sim.quake.epicenter,
                    }),
                    Assessment::Threat { .. } => {
                        let arrivals = ts.region_arrivals();
                        for cat in [Category::Major, Category::Warning, Category::Advisory] {
                            let names: Vec<&str> = arrivals
                                .iter()
                                .filter(|r| r.category == cat)
                                .map(|r| r.region.as_str())
                                .collect();
                            if names.is_empty() {
                                continue;
                            }
                            const SHOWN: usize = 6;
                            let mut list = names[..names.len().min(SHOWN)].join(", ");
                            if names.len() > SHOWN {
                                list = lang.t_args(
                                    "early-warning-more",
                                    &[("regions", list), ("n", (names.len() - SHOWN).to_string())],
                                );
                            }
                            notes.push(Note {
                                t: ISSUE_S,
                                text: lang.t_args(
                                    "tsunami-issued",
                                    &[("cat", lang.t(cat.key())), ("regions", list)],
                                ),
                                color: cat.color(),
                                badge: None,
                                at: sim.quake.epicenter,
                            });
                        }
                        // Height list as in the video: the 6 highest places.
                        let mut seen = std::collections::HashSet::new();
                        let mut tops: Vec<&crate::tsunami::CoastNote> = ts
                            .coast
                            .iter()
                            .filter(|c| c.height.is_some() && c.place.is_some())
                            .collect();
                        tops.sort_by(|a, b| b.height.unwrap().total_cmp(&a.height.unwrap()));
                        let list: Vec<String> = tops
                            .into_iter()
                            .filter(|c| seen.insert(c.place.as_ref().unwrap().0.clone()))
                            .take(6)
                            .map(|c| {
                                let m = c.height.unwrap();
                                format!(
                                    "{} ({} m)",
                                    c.place.as_ref().unwrap().0,
                                    lang.num(m, if m < 10.0 { 1 } else { 0 })
                                )
                            })
                            .collect();
                        if !list.is_empty() {
                            notes.push(Note {
                                t: ISSUE_S,
                                text: lang.t_args("tsunami-heights", &[("list", list.join(", "))]),
                                color: ui.visuals().text_color(),
                                badge: None,
                                at: sim.quake.epicenter,
                            });
                        }
                        for r in arrivals.into_iter().filter(|r| r.t <= now) {
                            let h = r.height.map_or_else(String::new, |m| {
                                lang.t_args(
                                    "tsunami-height-suffix",
                                    &[("m", lang.num(m, if m < 10.0 { 1 } else { 0 }))],
                                )
                            });
                            notes.push(Note {
                                t: r.t,
                                text: lang
                                    .t_args("tsunami-arrived", &[("region", r.region), ("h", h)]),
                                color: r.category.color(),
                                badge: None,
                                at: r.at,
                            });
                        }
                    }
                    Assessment::None => {}
                }
            }
        }
        // Red squares: the moment the first square appears in each region (per
        // kind).
        for kind in compute::GroundKind::ALL {
            if !self.ground_shown(kind) {
                continue;
            }
            let (letter, name) = self.ground_label(kind);
            let mut seen = std::collections::HashSet::new();
            for b in self.ground_failure[kind as usize]
                .1
                .iter()
                .take_while(|b| b.t <= now)
            {
                let center = (
                    (b.bounds[0] + b.bounds[2]) / 2.0,
                    (b.bounds[1] + b.bounds[3]) / 2.0,
                );
                // If not in the region raster (e.g. coastal cells): the
                // province / state of the city nearest the box.
                let region = self
                    .regions
                    .as_ref()
                    .and_then(|r| r.info(b.region))
                    .map(|i| lang.region_name(i).to_owned())
                    .or_else(|| {
                        let layer = self.cities.as_ref().ok()?;
                        let d2 = |c: &seismira_core::cities::City| {
                            let dx = (c.lon - center.0) * center.1.to_radians().cos();
                            let dy = c.lat - center.1;
                            dx * dx + dy * dy
                        };
                        let c = layer.cities.iter().min_by(|a, b| d2(a).total_cmp(&d2(b)))?;
                        Some(if c.admin1.is_empty() {
                            c.name.clone()
                        } else {
                            c.admin1.clone()
                        })
                    });
                // Only the first square per region (within a kind) is reported.
                if !seen.insert(region.clone()) {
                    continue;
                }
                let text = match region {
                    Some(region) => lang.t_args(
                        "ground-notice",
                        &[
                            ("letter", letter.clone()),
                            ("name", name.clone()),
                            ("region", region),
                        ],
                    ),
                    None => lang.t_args(
                        "ground-notice-unnamed",
                        &[("letter", letter.clone()), ("name", name.clone())],
                    ),
                };
                notes.push(Note {
                    t: b.t,
                    text,
                    color: crate::ground_style::RED,
                    badge: None,
                    at: center,
                });
            }
        }
        notes.sort_by(|a, b| b.t.total_cmp(&a.t)); // newest on top
        let mut focus = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for n in &notes {
                let time = lang.t_args("time-elapsed", &[("t", timeline::format_hms(n.t))]);
                let r = egui::Frame::group(ui.style())
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(time).small().weak().monospace());
                        ui.horizontal_top(|ui| {
                            if let Some(l) = n.badge {
                                let (rect, _) = ui.allocate_exact_size(
                                    shindo_style::box_size(l.label()),
                                    egui::Sense::hover(),
                                );
                                shindo_style::draw_labeled_box(
                                    ui.painter(),
                                    rect.center(),
                                    l.color(),
                                    l.label(),
                                );
                            }
                            // Wrap to the next line in the remaining width.
                            ui.vertical(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&n.text).color(theme::on_panel(ui, n.color)),
                                    )
                                    .wrap(),
                                );
                            });
                        });
                    })
                    .response
                    .interact(egui::Sense::click());
                if r.clicked() {
                    focus = Some(n.at);
                }
            }
        });
        if let Some(loc) = focus {
            self.map.center_on(loc);
        }
    }
}

impl eframe::App for SeismiraApp {
    fn on_exit(&mut self) {
        crate::touchpad::shutdown();
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.recording() {
            // The map must not move or show cards under the pointer while it is
            // being recorded; the bottom panel (cancel) works.
            let area = self.map_rect;
            for e in &mut raw.events {
                if let egui::Event::PointerMoved(p) | egui::Event::PointerButton { pos: p, .. } = e
                    && area.contains(*p)
                {
                    *e = egui::Event::PointerGone;
                }
            }
            raw.events
                .retain(|e| !matches!(e, egui::Event::MouseWheel { .. } | egui::Event::Zoom(_)));
        }
        #[cfg(feature = "screenshot")]
        if crate::devshot::active() {
            raw.events.retain(|e| {
                !matches!(e, egui::Event::PointerMoved(_) | egui::Event::MouseMoved(_))
            });
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let lang = self.lang;
        let t = |k| lang.t(k);

        let ctx = ui.ctx().clone();
        crate::gpu_guard::frame(&ctx);
        theme::sync(&ctx, self.theme_mode);
        self.user_poll(&ctx);

        let mut rects = tour_ui::Rects::empty();
        rects.menu = egui::Panel::top("menu")
            .show(ui, |ui| {
                ui.add_space(3.0);
                self.menu_bar(ui);
                ui.add_space(1.0);
            })
            .response
            .rect;

        // Bottom: timeline, with the (closable) education notice below it.
        rects.bottom = egui::Panel::bottom("bottom")
            .resizable(false)
            .show(ui, |ui| {
                ui.add_space(4.0);
                if self.recording() {
                    self.record_bar(ui);
                } else {
                    let next = self.next_event_after(self.clock.t);
                    let end = self.sim_end();
                    timeline::ui(ui, lang, &mut self.clock, end, next);
                }
                if self.show_disclaimer {
                    ui.separator();
                    egui::Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label(
                                RichText::new(format!("⚠ {}", t("disclaimer")))
                                    .color(theme::warn_text()),
                            );
                        },
                        |ui| {
                            if ui
                                .small_button("✕")
                                .on_hover_text(t("disclaimer-close"))
                                .clicked()
                            {
                                self.show_disclaimer = false;
                            }
                        },
                    );
                }
                ui.add_space(2.0);
            })
            .response
            .rect;

        rects.right = egui::Panel::right("settings")
            .default_size(300.0)
            .size_range(260.0..=420.0)
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.heading(t("panel-settings"));
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let mut issues = quake::validate(&self.draft.quake);
                    if self.draft.has_epicenter
                        && let Some(stable) = &self.stable
                    {
                        seismira_core::tectonic::check(&self.draft.quake, stable, &mut issues);
                    }
                    let can_run = self.draft.has_epicenter
                        && self.travel_times.is_ok()
                        && !issues.iter().any(|i| i.blocks());
                    let running = self.sim.is_some();
                    let slab = self.slab.as_deref();
                    let network = self.draft.network;
                    match panel::ui(
                        ui,
                        lang,
                        &mut self.draft,
                        &self.presets,
                        slab,
                        &issues,
                        can_run,
                        running,
                    ) {
                        panel::Action::Changed | panel::Action::Stop => self.cancel_sim(),
                        panel::Action::Preset => {
                            self.cancel_sim();
                            self.map.center_on(self.draft.quake.epicenter);
                        }
                        panel::Action::Start => {
                            let ctx = ui.ctx().clone();
                            self.start_sim(&ctx);
                        }
                        panel::Action::None => {}
                    }
                    if self.draft.network != network {
                        self.update_alert();
                    }
                    // Ctrl + Enter (⌘ + Enter on macOS): Start.
                    let start_key = ui.input_mut(|i| {
                        i.consume_shortcut(&egui::KeyboardShortcut::new(
                            egui::Modifiers::COMMAND,
                            egui::Key::Enter,
                        ))
                    });
                    if start_key && can_run && !running {
                        let ctx = ui.ctx().clone();
                        self.start_sim(&ctx);
                    }
                    if self.travel_times.is_err() {
                        ui.colored_label(ui.visuals().error_fg_color, t("traveltime-missing"));
                    }
                });
            })
            .response
            .rect;

        rects.left = egui::Panel::left("left")
            .default_size(280.0)
            .size_range(220.0..=420.0)
            .show(ui, |ui| self.notifications(ui))
            .response
            .rect;

        // Results of the background computation (cities, coarse / fine grid).
        if let Some(job) = &self.job {
            let (msgs, done) = job.poll();
            for msg in msgs {
                match msg {
                    compute::JobMsg::Cities(results) => {
                        if let Ok(layer) = &self.cities {
                            self.ranked = layer.rank_for_boxes(&results);
                            self.city_events = city_events(layer, &results);
                            // If there is region data, Shindo notifications
                            // come from the region summary (JobMsg::Regions).
                            if self.regions.is_some() {
                                self.city_events
                                    .retain(|e| matches!(e.kind, CityEventKind::PArrived));
                            }
                        }
                        self.results = Some(results);
                    }
                    compute::JobMsg::Districts(d) => self.district_results = d,
                    compute::JobMsg::Grid(grid, fine) => {
                        self.user.grid = Some(grid.clone());
                        self.map.set_grid_smooth(Some(grid), !fine);
                    }
                    compute::JobMsg::Inventory(r) => self.user.inventory_results = Some(r),
                    compute::JobMsg::Infra(r) => self.infra.results = Some(r),
                    compute::JobMsg::Roads(r) => self.roads.results = Some(r),
                    compute::JobMsg::Regions(r, lines) => {
                        self.map.set_region_lines(lines);
                        self.region_events = region_events(&r);
                        self.region_results = r;
                        self.update_alert();
                    }
                    compute::JobMsg::Damage(d) => self.damage = Some(d),
                    compute::JobMsg::GroundFailure {
                        kind,
                        regions,
                        boxes,
                    } => self.ground_failure[kind as usize] = (regions, boxes),
                    compute::JobMsg::Waves(w) => {
                        self.map.set_waves(Some(w.clone()));
                        self.waves = Some(w);
                    }
                    compute::JobMsg::Tsunami(r) => {
                        self.tsunami_regions = self
                            .regions
                            .as_ref()
                            .map(|reg| crate::tsunami::by_region(&r, &reg.map))
                            .unwrap_or_default();
                        self.tsunami = Some(r);
                    }
                }
            }
            if done {
                self.job = None;
                // Development: `SEISMIRA_EXPORT=1` exports once when the
                // computation ends (report trial).
                if std::env::var("SEISMIRA_EXPORT").is_ok_and(|v| v == "1")
                    && !self.user.dev_exported
                {
                    self.user.dev_exported = true;
                    let ctx = ui.ctx().clone();
                    self.export_now(&ctx);
                }
            }
        }

        // Simulation clock: advances with the wall clock; continuous redraw
        // while playing.
        if let Some(end) = self.sim_end() {
            let dt = f64::from(ui.input(|i| i.stable_dt));
            self.clock.advance(dt, end);
            if self.clock.playing {
                ui.ctx().request_repaint();
            }
        }

        rects.map = egui::CentralPanel::no_frame()
            .show(ui, |ui| self.map_area(ui, frame))
            .response
            .rect;

        let mut open = self.show_text_test;
        egui::Window::new(t("text-test-title"))
            .open(&mut open)
            .default_pos([240.0, 48.0])
            .constrain_to(window_area(&ctx))
            .default_size([520.0, 700.0])
            .vscroll(true)
            .show(ui.ctx(), |ui| {
                ui.label(RichText::new(t("text-test-note")).small().weak());
                ui.separator();
                egui::Grid::new("samples")
                    .num_columns(2)
                    .spacing([16.0, 6.0])
                    .show(ui, |ui| {
                        for (name, text) in text_test::SAMPLES {
                            ui.label(RichText::new(*name).weak());
                            ui.label(RichText::new(*text).size(18.0));
                            ui.end_row();
                        }
                    });
            });
        self.show_text_test = open;

        self.map_rect = rects.map;
        self.record_window(ui.ctx());
        self.user_windows(ui.ctx());
        self.spectrum_window(ui.ctx());
        self.real_window(ui.ctx());
        self.observed_update(ui.ctx());
        self.observed_window(ui.ctx());
        self.infra_window(ui.ctx());
        self.roads_window(ui.ctx());
        self.batch_update(ui.ctx());
        self.batch_window(ui.ctx());

        let mut open = self.show_sources;
        egui::Window::new(t("sources-title"))
            .open(&mut open)
            .default_pos([300.0, 60.0])
            .constrain_to(window_area(&ctx))
            .default_size([620.0, 640.0])
            .show(ui.ctx(), |ui| crate::sources::ui(ui, lang, &self.sources));
        self.show_sources = open;

        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F1)) {
            self.show_shortcuts = !self.show_shortcuts;
        }
        let mut open = self.show_shortcuts;
        egui::Window::new(t("shortcuts-title"))
            .open(&mut open)
            .default_pos([360.0, 120.0])
            .constrain_to(window_area(&ctx))
            .resizable(false)
            .collapsible(false)
            .show(ui.ctx(), |ui| shortcuts_ui(ui, lang));
        self.show_shortcuts = open;

        self.tour_ui(ui.ctx(), &rects);

        self.record_tick(ui.ctx(), rects.map);
        #[cfg(feature = "screenshot")]
        self.record_dev(ui.ctx());

        crate::clip::frame(ui.ctx(), lang);
        crate::clip::self_test(ui.ctx());
        #[cfg(feature = "screenshot")]
        // Do not take the picture before the background computation (grid,
        // regions) ends.
        {
            let ready = self.map.is_ready() && self.job.is_none() && !self.batch_busy();
            crate::devshot::tick(ui.ctx(), ready);
            if let Some(t) = crate::devshot::record(ui.ctx(), ready) {
                self.clock.t = t;
                self.clock.playing = false;
                // Without blinking: it would run faster in the animation than
                // the ≤ 1 Hz of the application.
                self.reduce_motion = true;
                // Fewer symbols: the small animation stays readable.
                self.infra.on_map = false;
                self.roads.on_map = false;
            }
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string(STORAGE_LANG, self.lang.code().to_owned());
        storage.set_string(
            STORAGE_FOLLOW_THEME,
            u8::from(self.theme_mode == theme::Mode::System).to_string(),
        );
        storage.set_string(
            STORAGE_REDUCE_MOTION,
            if self.reduce_motion { "1" } else { "0" }.to_owned(),
        );
        storage.set_string(
            STORAGE_FAULT_TRACE,
            if self.show_fault_trace { "1" } else { "0" }.to_owned(),
        );
        storage.set_string(
            STORAGE_GROUND_FAILURE,
            if self.show_ground { "1" } else { "0" }.to_owned(),
        );
        storage.set_string(
            STORAGE_LANDSLIDE,
            if self.show_landslide { "1" } else { "0" }.to_owned(),
        );
        storage.set_string(
            STORAGE_TSUNAMI,
            if self.show_tsunami { "1" } else { "0" }.to_owned(),
        );
        storage.set_string(
            STORAGE_WAVES,
            if self.show_waves { "1" } else { "0" }.to_owned(),
        );
        storage.set_string(
            STORAGE_LINES,
            if self.show_lines { "1" } else { "0" }.to_owned(),
        );
        storage.set_string(STORAGE_QUALITY, self.quality.code().to_owned());
        storage.set_string(STORAGE_SCALE, self.scale.code().to_owned());
        if self.tour_done {
            storage.set_string(STORAGE_TOUR_DONE, "1".to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;

    #[test]
    fn region_visual_stays_at_least_one_second() {
        let at = |stage, since| Shown { stage, since };
        // Quiet goes to the warning at once (the quiet phase does not wait).
        let s = advance_shown(at(0, 10.0), 3, true, 10.0, true);
        assert_eq!(s, at(1, 10.0));
        // The warning does not change before 1 s has passed; then shaking, then
        // settled.
        assert_eq!(advance_shown(s, 3, true, 10.9, true), s);
        let s = advance_shown(s, 3, true, 11.0, true);
        assert_eq!(s, at(2, 11.0));
        assert_eq!(advance_shown(s, 3, true, 11.5, true), s);
        assert_eq!(advance_shown(s, 3, true, 12.1, true), at(3, 12.1));
        // A region that never goes through the warning shows shaking directly.
        assert_eq!(advance_shown(at(0, 0.0), 3, false, 5.0, true), at(2, 5.0));
        // If the actual state is the warning, the warning is shown (not
        // skipped).
        assert_eq!(advance_shown(at(0, 0.0), 1, false, 5.0, true), at(1, 5.0));
        // Rewinding and paused: the actual phase at once.
        assert_eq!(advance_shown(at(3, 5.0), 1, true, 5.1, true), at(1, 5.1));
        assert_eq!(advance_shown(at(1, 5.0), 3, true, 5.1, false), at(3, 5.1));
        // Within the same phase the start time is kept.
        assert_eq!(advance_shown(at(2, 5.0), 2, true, 9.0, true), at(2, 5.0));
    }

    /// Screenshot: `cargo test -p seismira-app -- --ignored screenshot`.
    /// Output: target/screenshots/*.png. It needs a GPU, so it does not run in
    /// CI.
    #[test]
    #[ignore]
    fn screenshot_images() {
        let out = PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../target/screenshots"
        ));
        std::fs::create_dir_all(&out).unwrap();
        for (lang, text_test) in [(Lang::Tr, false), (Lang::Tr, true), (Lang::En, true)] {
            let mut harness = Harness::builder()
                .with_size([1280.0, 800.0])
                .wgpu()
                .build_eframe(|cc| {
                    let mut app = SeismiraApp::new(cc);
                    app.set_lang(&cc.egui_ctx, lang);
                    app.show_text_test = text_test;
                    app
                });
            harness.run();
            let img = harness.render().expect("render");
            let name = format!(
                "app_{}_{}.png",
                lang.code(),
                if text_test { "yazi" } else { "bos" }
            );
            img.save(out.join(&name)).unwrap();
        }
    }
}

/// Estimated number of buildings: rounded to 2 significant digits (≥ 100), with
/// a thousands separator ("12 000"). To avoid an impression of false precision.
fn fmt_count(lang: Lang, n: f64) -> String {
    let r = if n >= 100.0 {
        let mag = 10f64.powi(n.log10().floor() as i32 - 1);
        (n / mag).round() * mag
    } else {
        n.round()
    };
    lang.count(r)
}

/// Fraction (0–1) → percentage text: one decimal below 10%, an integer above;
/// "<0,1" below 0.1%.
fn fmt_percent(lang: Lang, x: f64) -> String {
    let p = x * 100.0;
    if p < 0.05 {
        format!("<{}", lang.num(0.1, 1))
    } else if p < 10.0 {
        lang.num(p, 1)
    } else {
        lang.num(p, 0)
    }
}

#[cfg(test)]
mod damage_fmt_tests {
    use super::*;

    #[test]
    fn number_and_percent_format() {
        assert_eq!(fmt_count(Lang::Tr, 12_345.0), "12.000");
        assert_eq!(fmt_count(Lang::En, 1_234_567.0), "1,200,000");
        assert_eq!(fmt_count(Lang::De, 12_345.0), "12.000");
        assert_eq!(fmt_count(Lang::Es, 12_345.0), "12\u{a0}000");
        assert_eq!(fmt_count(Lang::Fr, 12_345.0), "12\u{a0}000");
        assert_eq!(fmt_count(Lang::It, 12_345.0), "12.000");
        assert_eq!(fmt_count(Lang::Id, 12_345.0), "12.000");
        assert_eq!(fmt_count(Lang::Ja, 12_345.0), "12,000");
        assert_eq!(fmt_count(Lang::Tr, 87.4), "87");
        assert_eq!(fmt_count(Lang::Tr, 156.0), "160");
        assert_eq!(fmt_percent(Lang::Tr, 0.0312), "3,1");
        assert_eq!(fmt_percent(Lang::En, 0.256), "26");
        assert_eq!(fmt_percent(Lang::Tr, 0.0001), "<0,1");
    }
}

/// List of keyboard shortcuts (the keys are the same in every language; the
/// descriptions are in the translation file). On macOS ⌘ instead of Ctrl (egui
/// `Modifiers::COMMAND`).
fn shortcuts_ui(ui: &mut egui::Ui, lang: Lang) {
    let ctrl = if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl"
    };
    let rows: [(String, &str); 13] = [
        (format!("{ctrl} + Enter"), "sc-start"),
        (lang.t("key-space"), "sc-play"),
        ("← / →".into(), "sc-step"),
        ("Shift + ← / →".into(), "sc-step-big"),
        ("Home / End".into(), "sc-home-end"),
        ("1 – 5".into(), "sc-speed"),
        ("+ / −".into(), "sc-zoom"),
        (format!("{ctrl} + ← ↑ → ↓"), "sc-pan"),
        (format!("{ctrl} + + / −"), "sc-ui-zoom"),
        ("Enter / Esc / Backspace".into(), "sc-trace"),
        ("Tab".into(), "sc-tab"),
        ("F1".into(), "sc-help"),
        ("F12".into(), "sc-screenshot"),
    ];
    egui::Grid::new("shortcuts")
        .num_columns(2)
        .spacing([18.0, 6.0])
        .striped(true)
        .show(ui, |ui| {
            for (keys, k) in rows {
                ui.label(egui::RichText::new(keys).monospace().strong());
                ui.label(lang.t(k));
                ui.end_row();
            }
        });
    ui.add_space(4.0);
    ui.label(egui::RichText::new(lang.t("sc-note")).small().weak());
}
