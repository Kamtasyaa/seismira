//! Shaking grid: final Shindo class, instrumental intensity and S arrival time
//! for every cell in the model's validity domain (Rrup ≤ limit) (CLAUDE.md
//! Sections 7, 11).
//!
//! - Cells are aligned to the grid of the Vs30 map (30″), so each cell uses the
//!   Vs30 of one map cell directly (no resampling). If the domain is very large
//!   the step is increased ([`MAX_DIM`]).
//! - Progressive result: first a grid coarser by `COARSE_FACTOR`, then the fine
//!   one (the caller calls [`compute`] twice).
//! - Water / ice cells and cells outside the model are [`NO_DATA`].
//! - Parallel (rayon), cancellation is checked per row.
//!
//! The time-varying appearance (has S arrived, the stepped rise) is a pure
//! function of these values and is computed on the drawing side.

use crate::duration;
use crate::gmpe::cy14;
use crate::intensity::Shindo;
use crate::shaking::{Gmm, Scenario};
use crate::site::{REFERENCE_VS30, Site, Vs30Source};
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// Result of one cell: (class, instrumental intensity, P arrival, S arrival,
/// end, rise step, median PGV, median PGA, PGV τ, PGA τ).
type Cell = (u8, f32, f32, f32, f32, f32, f32, f32, f32, f32);

const EMPTY: Cell = (
    NO_DATA,
    f32::NAN,
    f32::NAN,
    f32::NAN,
    f32::NAN,
    f32::NAN,
    f32::NAN,
    f32::NAN,
    f32::NAN,
    f32::NAN,
);

/// No data: water, ice, outside the model.
pub const NO_DATA: u8 = u8::MAX;

/// Maximum number of cells along one side of the grid (GPU texture limit: the
/// lowest common limit in wgpu is 2048, including the WebGL2 / GL fallback).
pub const MAX_DIM: u32 = 2048;

/// Step multiplier of the coarse pass relative to the fine one.
pub const COARSE_FACTOR: u32 = 8;

/// Base grid (that of the Vs30 map): top-left edge and cell size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Base {
    pub west: f64,
    pub north: f64,
    pub cell: f64,
}

impl Base {
    /// Without a map: 30″, global grid with its corner at −180° / 90°.
    pub const GLOBAL_30S: Base = Base {
        west: -180.0,
        north: 90.0,
        cell: 1.0 / 120.0,
    };
}

/// Computation domain: top-left cell and size on the base grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Domain {
    pub base: Base,
    pub col0: i64,
    pub row0: i64,
    pub w: u32,
    pub h: u32,
}

/// Geometry of a grid (cell edges; `west`/`north` is the top-left corner).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridSpec {
    pub west: f64,
    pub north: f64,
    pub cell: f64,
    pub width: u32,
    pub height: u32,
}

impl GridSpec {
    pub fn center(&self, col: u32, row: u32) -> (f64, f64) {
        (
            self.west + (f64::from(col) + 0.5) * self.cell,
            self.north - (f64::from(row) + 0.5) * self.cell,
        )
    }
}

impl Domain {
    /// Domain covering the curve Rrup ≤ model limit of the fault (300 km in the
    /// crust, 1000 km for subduction). Longitudes are unwrapped relative to the
    /// epicentre (domains crossing the 180° meridian are continuous). Not
    /// called for an earthquake without a model; if it is, the crustal limit is
    /// used.
    pub fn for_scenario(scenario: &Scenario, base: Base) -> Domain {
        let max = scenario.max_rrup_km().unwrap_or(cy14::MAX_RRUP_KM);
        let contour = scenario.fault.rrup_contour(max, 180);
        let lon0 = scenario.quake.epicenter.0;
        let unwrap = |lon: f64| lon0 + (lon - lon0 + 180.0).rem_euclid(360.0) - 180.0;
        let (mut w, mut e, mut s, mut n) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
        for &(lon, lat) in &contour {
            let lon = unwrap(lon);
            w = w.min(lon);
            e = e.max(lon);
            s = s.min(lat);
            n = n.max(lat);
        }
        let (s, n) = (s.max(-85.0), n.min(85.0));
        let col0 = ((w - base.west) / base.cell).floor() as i64;
        let col1 = ((e - base.west) / base.cell).ceil() as i64;
        let row0 = ((base.north - n) / base.cell).floor() as i64;
        let row1 = ((base.north - s) / base.cell).ceil() as i64;
        Domain {
            base,
            col0,
            row0,
            w: (col1 - col0).max(1) as u32,
            h: (row1 - row0).max(1) as u32,
        }
    }

    /// Step of the fine pass (number of base cells): side ≤ [`MAX_DIM`].
    pub fn fine_step(&self) -> u32 {
        self.fine_step_for(MAX_DIM)
    }

    /// Step of the fine pass, side ≤ `max_dim` (at most [`MAX_DIM`]); for the
    /// quality setting.
    pub fn fine_step_for(&self, max_dim: u32) -> u32 {
        self.w
            .max(self.h)
            .div_ceil(max_dim.clamp(1, MAX_DIM))
            .max(1)
    }

    /// Grid geometry with a step of `step` base cells.
    pub fn spec(&self, step: u32) -> GridSpec {
        GridSpec {
            west: self.base.west + self.col0 as f64 * self.base.cell,
            north: self.base.north - self.row0 as f64 * self.base.cell,
            cell: self.base.cell * f64::from(step),
            width: self.w.div_ceil(step),
            height: self.h.div_ceil(step),
        }
    }
}

/// A computed grid.
#[derive(Clone, Debug)]
pub struct ShakeGrid {
    pub spec: GridSpec,
    /// Final Shindo class (`Shindo as u8`, 0–9) or [`NO_DATA`].
    pub class: Vec<u8>,
    /// Instrumental intensity (median); NaN if there is no data.
    pub jma: Vec<f32>,
    /// P arrival (s); NaN if there is no data.
    pub t_p: Vec<f32>,
    /// S arrival (s); NaN if there is no data.
    pub t_s: Vec<f32>,
    /// Moment when shaking ends (s): peak time + D5-95 (Afshari & Stewart 2016;
    /// Section 7.3 "t_end"); NaN if there is no data.
    pub t_end: Vec<f32>,
    /// Time for the displayed Shindo to rise by one class (s;
    /// [`crate::shaking::SiteResult::rise`]); NaN if there is no data.
    pub rise: Vec<f32>,
    /// Median PGV (cm/s), the larger of the two horizontal components (Boore &
    /// Kishida 2017 conversion; ShakeMap convention), and median PGA (g,
    /// RotD50: no conversion factor, it is only used in the threshold mask;
    /// docs/bilim.md 7.9). For the ground failure models
    /// ([`crate::groundfailure`]); NaN if there is no data.
    pub pgv: Vec<f32>,
    pub pga: Vec<f32>,
    /// Between-event standard deviation (τ) of ln PGV and ln PGA: for the
    /// "likely range" of regional totals (all cells shift together; same
    /// approach as the damage computation, docs/bilim.md 7.7).
    pub pgv_tau: Vec<f32>,
    pub pga_tau: Vec<f32>,
}

impl ShakeGrid {
    /// Highest final Shindo in the cells (cells with data).
    pub fn max_class(&self) -> Option<Shindo> {
        self.class
            .iter()
            .filter(|&&c| c != NO_DATA)
            .max()
            .map(|&c| Shindo::ALL[c as usize])
    }
}

/// Computes the grid. `vs30`: window of the domain at base resolution
/// (`domain.w × domain.h`, row by row; water / ice NaN), or `None` without a
/// map (reference soil in every cell). The step is `step` base cells; each grid
/// cell takes the Vs30 of the middle one of the base cells it covers. `None` if
/// cancelled.
pub fn compute(
    scenario: &Scenario,
    domain: &Domain,
    step: u32,
    vs30: Option<&[f32]>,
    cancel: &AtomicBool,
) -> Option<ShakeGrid> {
    let spec = domain.spec(step);
    let (w, h) = (spec.width as usize, spec.height as usize);
    let rows: Vec<Option<Vec<Cell>>> = (0..spec.height)
        .into_par_iter()
        .map(|row| {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let out = (0..spec.width)
                .map(|col| {
                    let site = match vs30 {
                        Some(win) => {
                            let bx = (col * step + step / 2).min(domain.w - 1) as usize;
                            let by = (row * step + step / 2).min(domain.h - 1) as usize;
                            let v = win[by * domain.w as usize + bx];
                            if v.is_nan() {
                                return EMPTY;
                            }
                            Site {
                                vs30: f64::from(v),
                                vs30_ln_sd: None,
                                source: Vs30Source::Map,
                            }
                        }
                        None => Site {
                            vs30: REFERENCE_VS30,
                            vs30_ln_sd: None,
                            source: Vs30Source::Reference,
                        },
                    };
                    let r = scenario.site(spec.center(col, row), || site);
                    match (r.motion, r.t_p, r.t_s, r.t_peak()) {
                        (Some(m), Some(tp), Some(ts), Some(peak)) => {
                            let q = &scenario.quake;
                            let (d, _) = match scenario.gmm {
                                Some(Gmm::Psbah20(event)) => duration::bahrampouri2021::d595(
                                    q.mw,
                                    r.dist.rrup,
                                    r.vs30_used,
                                    event,
                                    q.fault,
                                ),
                                _ => duration::d595(q.mw, r.dist.rrup, r.vs30_used, q.fault),
                            };
                            let c = m.shindo() as u8;
                            let rise = r.rise as f32;
                            (
                                c,
                                m.jma as f32,
                                tp as f32,
                                ts as f32,
                                (peak + d) as f32,
                                rise,
                                // ShakeMap convention (the larger of the two
                                // horizontal components): the USGS ground
                                // failure models were calibrated with ShakeMap
                                // PGV.
                                (m.pgv.median()
                                    * crate::component::ln_larger_per_rotd50_pgv(q.mw, r.dist.rrup)
                                        .exp()) as f32,
                                m.pga.median() as f32,
                                m.pgv.tau as f32,
                                m.pga.tau as f32,
                            )
                        }
                        _ => EMPTY,
                    }
                })
                .collect();
            Some(out)
        })
        .collect();
    let mut grid = ShakeGrid {
        spec,
        class: Vec::with_capacity(w * h),
        jma: Vec::with_capacity(w * h),
        t_p: Vec::with_capacity(w * h),
        t_s: Vec::with_capacity(w * h),
        t_end: Vec::with_capacity(w * h),
        rise: Vec::with_capacity(w * h),
        pgv: Vec::with_capacity(w * h),
        pga: Vec::with_capacity(w * h),
        pgv_tau: Vec::with_capacity(w * h),
        pga_tau: Vec::with_capacity(w * h),
    };
    for row in rows {
        for (c, j, tp, ts, e, r, v, a, vt, at) in row? {
            grid.pgv.push(v);
            grid.pga.push(a);
            grid.pgv_tau.push(vt);
            grid.pga_tau.push(at);
            grid.class.push(c);
            grid.jma.push(j);
            grid.t_p.push(tp);
            grid.t_s.push(ts);
            grid.t_end.push(e);
            grid.rise.push(r);
        }
    }
    Some(grid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quake::{FaultType, Quake};
    use crate::traveltime::TravelTimes;
    use std::path::Path;

    fn tt() -> TravelTimes {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/traveltime/ak135.ttt"
        );
        TravelTimes::load(Path::new(p)).unwrap()
    }

    fn quake(lon: f64) -> Quake {
        let mut q = Quake::new((lon, 40.76));
        q.mw = 7.0;
        q.depth_km = 10.0;
        q.fault = FaultType::StrikeSlip;
        q.strike = 90.0;
        q
    }

    #[test]
    fn domain_covers_model_limit() {
        let t = tt();
        let s = Scenario::new(quake(29.97), &t);
        let d = Domain::for_scenario(&s, Base::GLOBAL_30S);
        let spec = d.spec(1);
        for (lon, lat) in s.fault.rrup_contour(cy14::MAX_RRUP_KM, 36) {
            assert!(lon >= spec.west && lon <= spec.west + spec.cell * f64::from(spec.width));
            assert!(lat <= spec.north && lat >= spec.north - spec.cell * f64::from(spec.height));
        }
        // 300 km radius + fault: ~7° × 6°, 30″ → thousands of cells, below the
        // limit.
        assert!(d.w > 500 && d.w <= 4000, "{d:?}");
        assert_eq!(d.fine_step(), d.w.max(d.h).div_ceil(MAX_DIM).max(1));
    }

    #[test]
    fn cells_match_city_computation() {
        let t = tt();
        let s = Scenario::new(quake(29.97), &t);
        let d = Domain::for_scenario(&s, Base::GLOBAL_30S);
        let step = 40; // keep the test fast
        let g = compute(&s, &d, step, None, &AtomicBool::new(false)).unwrap();
        assert_eq!(g.class.len(), (g.spec.width * g.spec.height) as usize);
        // A random cell: same result as the city computation.
        let (col, row) = (g.spec.width / 2 + 3, g.spec.height / 2 - 2);
        let i = (row * g.spec.width + col) as usize;
        let r = s.site(g.spec.center(col, row), Site::reference);
        let m = r.motion.unwrap();
        assert_eq!(g.class[i], m.shindo() as u8);
        assert!((f64::from(g.jma[i]) - m.jma).abs() < 1e-4);
        assert!((f64::from(g.t_s[i]) - r.t_s.unwrap()).abs() < 1e-3);
        // Shaking ends after the peak time (D5-95 > 0).
        assert!(g.t_end[i] > g.t_s[i]);
        assert!(g.t_p[i] < g.t_s[i]);
        // The corners are outside the model (Rrup > 300 km).
        assert_eq!(g.class[0], NO_DATA);
        // With a step of 40 cells (~37 km) even the cell nearest the fault is a
        // few km away.
        assert!(g.max_class().unwrap() >= Shindo::S5Lower);
    }

    #[test]
    fn water_cell_and_cancel() {
        let t = tt();
        let s = Scenario::new(quake(29.97), &t);
        let d = Domain::for_scenario(&s, Base::GLOBAL_30S);
        let win = vec![f32::NAN; (d.w * d.h) as usize];
        let g = compute(&s, &d, 50, Some(&win), &AtomicBool::new(false)).unwrap();
        assert!(g.class.iter().all(|&c| c == NO_DATA));
        assert!(compute(&s, &d, 50, None, &AtomicBool::new(true)).is_none());
    }

    #[test]
    fn domain_crossing_180_meridian_is_continuous() {
        let t = tt();
        let s = Scenario::new(quake(179.5), &t);
        let d = Domain::for_scenario(&s, Base::GLOBAL_30S);
        let spec = d.spec(1);
        // The domain crosses 180° but is in one piece (width ~7°, not 360°).
        assert!(spec.west < 180.0 && spec.west + spec.cell * f64::from(spec.width) > 180.0);
        assert!(f64::from(spec.width) * spec.cell < 20.0);
    }
}
