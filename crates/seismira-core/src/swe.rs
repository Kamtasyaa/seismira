//! Tsunami wave propagation: linear long-wave (shallow water) equations on the
//! sphere (docs/bilim.md 7.10, stage 3).
//!
//! Source: IUGG/IOC TIME Project, "Numerical method of tsunami simulation with
//! the leap-frog scheme", IOC Manuals and Guides 35, UNESCO 1997, Part 2
//! (TUNAMI-F1, linear theory for far-field tsunamis): governing equations
//! (1)–(3), staggered leap-frog scheme (4)–(11), perfect reflection on land and
//! free transmission at the open sea boundary (13)–(14).
//!
//! ```text
//! ∂η/∂t + 1/(R cos θ) [∂M/∂λ + ∂(N cos θ)/∂θ] = 0
//! ∂M/∂t + g h/(R cos θ) ∂η/∂λ = 0      ∂N/∂t + g h/R ∂η/∂θ = 0
//! ```
//!
//! The Coriolis terms are left out (a few hours of propagation, wave periods of
//! minutes to tens of minutes). There is no friction, no nonlinear term and no
//! inundation: the result is the height of the wave at sea, not at the coast.
//!
//! The application steps the same scheme on the GPU (`tsunami_gpu.rs`) with the
//! coefficients of this module; [`Solver`] is the reference and the fallback.

use crate::quake::Quake;
use crate::rupture::Rupture;
use crate::tsunami::travel::{self, G};
use crate::tsunami::{forecast, source};
use rayon::prelude::*;
use std::sync::atomic::AtomicBool;

const R_M: f64 = 6_371_008.8;
/// Safety factor of the time step (the scheme is stable up to 1).
pub const COURANT: f64 = 0.9;

/// Computation window: longitude-latitude, row by row from the north. `depth`
/// (m): 0 on land.
#[derive(Clone, Debug)]
pub struct Domain {
    pub west: f64,
    pub north: f64,
    /// Cell side (degrees).
    pub cell: f64,
    pub width: usize,
    pub height: usize,
    pub depth: Vec<f32>,
}

/// Coefficients of a row (Eq. 11): `r1` = Δt/(R cos θ Δs), `r2` = g·r1, and
/// cos θ at the northern and southern faces.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub r1: f32,
    pub r2: f32,
    pub cos_n: f32,
    pub cos_s: f32,
}

impl Domain {
    /// `depth`: NaN or ≤ 0 on land.
    pub fn new(
        (west, north): (f64, f64),
        cell: f64,
        (width, height): (usize, usize),
        mut depth: Vec<f32>,
    ) -> Self {
        assert_eq!(depth.len(), width * height);
        for d in &mut depth {
            // `max` also turns NaN into 0.
            *d = d.max(0.0);
        }
        Self {
            west,
            north,
            cell,
            width,
            height,
            depth,
        }
    }

    fn lat(&self, row: f64) -> f64 {
        self.north - row * self.cell
    }

    /// Time step (s) from the CFL condition: c Δt √(1/Δx² + 1/Δy²) ≤ 1 in every
    /// sea cell, times [`COURANT`].
    pub fn dt(&self) -> f64 {
        let dy = R_M * self.cell.to_radians();
        let m = (0..self.height)
            .into_par_iter()
            .map(|r| {
                let row = &self.depth[r * self.width..(r + 1) * self.width];
                let d = f64::from(row.iter().copied().fold(0.0f32, f32::max));
                // The narrower of the two faces.
                let c = self.lat(r as f64).to_radians().cos();
                let c = c.min(self.lat(r as f64 + 1.0).to_radians().cos()).max(1e-3);
                let dx = dy * c;
                (G * d * (1.0 / (dx * dx) + 1.0 / (dy * dy))).sqrt()
            })
            .reduce(|| 0.0, f64::max);
        if m > 0.0 { COURANT / m } else { 1.0 }
    }

    pub fn rows(&self, dt: f64) -> Vec<Row> {
        let ds = self.cell.to_radians();
        (0..self.height)
            .map(|r| {
                let r = r as f64;
                let c = self.lat(r + 0.5).to_radians().cos().max(1e-3);
                let r1 = dt / (R_M * c * ds);
                Row {
                    r1: r1 as f32,
                    r2: (G * r1) as f32,
                    cos_n: self.lat(r).to_radians().cos().max(0.0) as f32,
                    cos_s: self.lat(r + 1.0).to_radians().cos().max(0.0) as f32,
                }
            })
            .collect()
    }

    /// R4 of Eq. (11): g Δt/(R Δs).
    pub fn r4(&self, dt: f64) -> f32 {
        (G * dt / (R_M * self.cell.to_radians())) as f32
    }
}

/// Water depth at a face; 0 (no flux: perfect reflection) next to land.
fn face(a: f32, b: f32) -> f32 {
    if a > 0.0 && b > 0.0 {
        0.5 * (a + b)
    } else {
        0.0
    }
}

/// The scheme on the CPU.
pub struct Solver {
    domain: Domain,
    rows: Vec<Row>,
    r4: f32,
    eta: Vec<f32>,
    /// Flux through the eastern / southern face of each cell (m²/s).
    m: Vec<f32>,
    n: Vec<f32>,
}

impl Solver {
    /// `eta0`: initial water level (m; ignored on land).
    pub fn new(domain: Domain, dt: f64, mut eta0: Vec<f32>) -> Self {
        assert_eq!(eta0.len(), domain.depth.len());
        for (e, d) in eta0.iter_mut().zip(&domain.depth) {
            if *d <= 0.0 {
                *e = 0.0;
            }
        }
        let len = eta0.len();
        Self {
            rows: domain.rows(dt),
            r4: domain.r4(dt),
            domain,
            eta: eta0,
            m: vec![0.0; len],
            n: vec![0.0; len],
        }
    }

    pub fn eta(&self) -> &[f32] {
        &self.eta
    }

    /// One time step: Eqs. (9), (10), then (8).
    pub fn step(&mut self) {
        let (w, h) = (self.domain.width, self.domain.height);
        let depth = &self.domain.depth;
        let (rows, r4) = (&self.rows, self.r4);
        let eta = &self.eta;
        self.m
            .par_chunks_mut(w)
            .zip(self.n.par_chunks_mut(w))
            .enumerate()
            .for_each(|(r, (m, n))| {
                let o = r * w;
                let (d, e) = (&depth[o..o + w], &eta[o..o + w]);
                for c in 0..w - 1 {
                    m[c] -= rows[r].r2 * face(d[c], d[c + 1]) * (e[c + 1] - e[c]);
                }
                if r + 1 < h {
                    let (ds, es) = (&depth[o + w..o + 2 * w], &eta[o + w..o + 2 * w]);
                    for c in 0..w {
                        n[c] -= r4 * face(d[c], ds[c]) * (es[c] - e[c]);
                    }
                }
            });
        let (m, n) = (&self.m, &self.n);
        self.eta.par_chunks_mut(w).enumerate().for_each(|(r, eta)| {
            let o = r * w;
            let k = rows[r];
            for (c, e) in eta.iter_mut().enumerate() {
                let i = o + c;
                if depth[i] <= 0.0 {
                    continue;
                }
                // Open boundary (14): the outgoing flux is √(g h) η.
                let out = || (G as f32 * depth[i]).sqrt() * *e;
                let east = if c + 1 < w { m[i] } else { out() };
                let west = if c > 0 { m[i - 1] } else { -out() };
                let south = if r + 1 < h { n[i] } else { out() };
                let north = if r > 0 { n[i - w] } else { -out() };
                *e -= k.r1 * (east - west + south * k.cos_s - north * k.cos_n);
            }
        });
    }
}

/// Recorded water levels: one image every `interval` seconds, on the
/// computation grid merged `merge` × `merge`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameSpec {
    pub west: f64,
    pub north: f64,
    pub cell: f64,
    pub width: usize,
    pub height: usize,
    pub merge: usize,
    pub interval: f64,
    /// Level (m) of the largest code.
    pub scale: f32,
}

/// Largest code of a stored level.
const CODES: f32 = 127.0;

impl FrameSpec {
    pub fn new(d: &Domain, merge: usize, interval: f64, scale: f32) -> Self {
        Self {
            west: d.west,
            north: d.north,
            cell: d.cell * merge as f64,
            width: d.width / merge,
            height: d.height / merge,
            merge,
            interval,
            scale,
        }
    }

    /// Stored with a square root scale: small waves far away keep their shape
    /// (scale 10 m: steps of 0.6 mm near zero).
    pub fn quantize(&self, v: f32) -> i8 {
        ((v.abs() / self.scale).sqrt().min(1.0) * CODES).round() as i8 * v.signum() as i8
    }

    pub fn value(&self, code: i8) -> f32 {
        let x = f32::from(code) / CODES;
        x * x.abs() * self.scale
    }

    /// Image of the level `eta` (mean of the sea cells merged).
    pub fn encode(&self, d: &Domain, eta: &[f32]) -> Vec<i8> {
        let mut out = vec![0i8; self.width * self.height];
        out.par_chunks_mut(self.width)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let (mut s, mut k) = (0.0f32, 0u32);
                    for j in 0..self.merge {
                        for i in 0..self.merge {
                            let c = (y * self.merge + j) * d.width + x * self.merge + i;
                            if d.depth[c] > 0.0 {
                                s += eta[c];
                                k += 1;
                            }
                        }
                    }
                    if k > 0 {
                        *o = self.quantize(s / k as f32);
                    }
                }
            });
        out
    }
}

/// Everything needed to run a scenario: window, initial level, time step,
/// images to record.
pub struct Plan {
    pub domain: Domain,
    pub eta0: Vec<f32>,
    pub dt: f64,
    pub frames: FrameSpec,
    /// Time steps between two images, and the number of images after the first.
    pub steps_per_frame: usize,
    pub n_frames: usize,
}

impl Plan {
    /// Cell updates of the whole computation.
    pub fn work(&self) -> f64 {
        self.domain.depth.len() as f64 * (self.steps_per_frame * self.n_frames) as f64
    }
}

/// Side of the depth grid (1′ cells per degree) and its extent in cells.
const PER_DEG: f64 = 60.0;
const WORLD: (i64, i64) = (21_600, 10_800);
/// Merging of the reach computation (10′) and of the wave computation; all are
/// divisors of [`WORLD`], so that every grid shares the cell borders.
const REACH_MERGE: i64 = 10;
const MERGES: [i64; 7] = [1, 2, 3, 4, 5, 6, 8];
/// The window is cut at this latitude: the cells narrow towards the poles and
/// the time step would drop.
const MAX_LAT: f64 = 75.0;
/// Upper bound of the propagation speed over a long path (m/s): √(g h) at 6000
/// m.
const MAX_SPEED: f64 = 243.0;
/// Margin of the vertical displacement around the fault (km): doubled from the
/// first value up to the second until the displacement at the edge is below
/// [`EDGE_LEVEL_M`]. It decays slowly (∝ 1/r²), so 200 km was not enough for Mw
/// 9: the cut edge travelled on as a false straight wave (2026-12-24).
const SOURCE_MARGIN_KM: (f64, f64) = (200.0, 1600.0);
/// Displacement (m) that may be cut off: half of what the map shows.
const EDGE_LEVEL_M: f32 = 0.005;
/// Limits of the recorded images.
const MAX_FRAME_CELLS: usize = 700_000;
const MAX_FRAMES: f64 = 240.0;
const MIN_INTERVAL_S: f64 = 15.0;

/// Vertical displacement with a margin wide enough for its size
/// ([`SOURCE_MARGIN_KM`]); also the margin.
fn wide_uplift(q: &Quake, rupture: &Rupture, cell: f64) -> (source::Uplift, f64) {
    let mut margin = SOURCE_MARGIN_KM.0;
    loop {
        let up = source::uplift(q, rupture, cell, margin);
        let (w, h) = (up.width, up.height);
        let edge = (0..w)
            .flat_map(|c| [c, (h - 1) * w + c])
            .chain((0..h).flat_map(|r| [r * w, r * w + w - 1]))
            .map(|i| up.uz[i].abs())
            .fold(0.0, f32::max);
        if edge < EDGE_LEVEL_M || margin >= SOURCE_MARGIN_KM.1 {
            return (up, margin);
        }
        margin *= 2.0;
    }
}

/// Plans the computation up to `t_end` (s). `work`: limit of cell updates, the
/// resolution (1′–8′) follows from it. `read(col, row, w, h, merge)`: depth
/// (m; NaN land) from the 1′ grid, columns wrapping in longitude. `None`: no
/// source at sea, or cancelled.
///
/// The initial level is the vertical displacement of the seafloor (Okada 1985,
/// `source::uplift`, the rupture of the application), as in the manual (Part
/// 2, 2.3): the whole rupture at once.
pub fn plan(
    q: &Quake,
    t_end: f64,
    work: f64,
    read: impl Fn(i64, i64, u32, u32, u32) -> Vec<f32>,
    cancel: &AtomicBool,
) -> Option<Plan> {
    let rupture = Rupture::from_quake(q);
    let half = rupture
        .segments
        .iter()
        .flat_map(|f| f.surface_outline_lonlat())
        .map(|p| crate::geo::distance_km(q.epicenter, p))
        .fold(0.0, f64::max);
    // Box that the wave cannot leave, then the area it really reaches (fast
    // marching on the coarse grid).
    let deg = ((t_end * MAX_SPEED / 1000.0 + half + 50.0) / 111.0).min(180.0);
    let north = (q.epicenter.1 + deg).min(MAX_LAT);
    let south = (q.epicenter.1 - deg).max(-MAX_LAT);
    let widest = north.abs().max(south.abs()).to_radians().cos();
    let dlon = (deg / widest).min(180.0);
    let align = |v: f64, k: i64| (v / k as f64).floor() as i64 * k;
    let k = REACH_MERGE;
    let col = align((q.epicenter.0 - dlon + 180.0) * PER_DEG, k);
    let row = align((90.0 - north) * PER_DEG, k);
    let w = (align(2.0 * dlon * PER_DEG, k) + k).min(WORLD.0);
    let h = (align((north - south) * PER_DEG, k) + k).min(WORLD.1 - row);
    let origin = |col: i64, row: i64| (col as f64 / PER_DEG - 180.0, 90.0 - row as f64 / PER_DEG);
    let depth = read(col, row, w as u32, h as u32, k as u32);
    let (west, top) = origin(col, row);
    let coarse = forecast::Depth {
        west,
        north: top,
        cell: k as f64 / PER_DEG,
        width: (w / k) as usize,
        height: (h / k) as usize,
        depth: &depth,
        wrap: w == WORLD.0,
    };
    if depth.len() != coarse.width * coarse.height {
        return None;
    }
    let (up, margin) = wide_uplift(q, &rupture, coarse.cell);
    let thr = forecast::SOURCE_FRACTION * up.h_max;
    let mut seeds = Vec::new();
    for (i, v) in up.uz.iter().enumerate() {
        let (r, c) = (i / up.width, i % up.width);
        if f64::from(v.abs()) >= thr
            && up.h_max > 0.0
            && let Some(j) = coarse.index(
                up.west + (c as f64 + 0.5) * up.cell,
                up.north - (r as f64 + 0.5) * up.cell,
            )
            && depth[j].is_finite()
        {
            seeds.push((j, 0.0));
        }
    }
    if seeds.is_empty() {
        return None;
    }
    let reach = travel::compute(
        &travel::Grid {
            west,
            north: top,
            cell: coarse.cell,
            width: coarse.width,
            height: coarse.height,
            depth: &depth,
            wrap: coarse.wrap,
        },
        &seeds,
        t_end,
        cancel,
    )?;
    let (mut c0, mut c1, mut r0, mut r1) = (i64::MAX, 0, i64::MAX, 0);
    let mut deepest = 0.0f32;
    for (i, t) in reach.iter().enumerate() {
        if f64::from(*t) <= t_end {
            let (r, c) = ((i / coarse.width) as i64, (i % coarse.width) as i64);
            (c0, c1) = (c0.min(c), c1.max(c + 1));
            (r0, r1) = (r0.min(r), r1.max(r + 1));
            deepest = deepest.max(depth[i]);
        }
    }
    // One coarse cell of margin; the window in 1′ cells.
    let (c0, c1) = ((c0 - 1).max(0), (c1 + 1).min(w / k));
    let (r0, r1) = ((r0 - 1).max(0), (r1 + 1).min(h / k));
    let (c0, r0) = (col + c0 * k, row + r0 * k);
    let (cw, rh) = (col + c1 * k - c0, row + r1 * k - r0);
    // Resolution: the finest one within the limit (the time step is estimated
    // from the deepest cell at the narrowest row).
    let edge = |r: i64| (90.0 - r as f64 / PER_DEG).to_radians().cos().max(0.05);
    let narrow = edge(r0).min(edge(r0 + rh));
    let cost = |m: i64| {
        let ds = R_M * (m as f64 / PER_DEG).to_radians();
        let c = (G * f64::from(deepest) * (1.0 + 1.0 / (narrow * narrow))).sqrt();
        (cw / m) as f64 * (rh / m) as f64 * t_end / (COURANT * ds / c)
    };
    let m = MERGES
        .into_iter()
        .find(|&m| cost(m) <= work)
        .unwrap_or(MERGES[MERGES.len() - 1]);
    // Borders on multiples of m.
    let (c0, r0) = (align(c0 as f64, m), align(r0 as f64, m));
    let (cw, rh) = (cw / m * m, (rh / m * m).min((WORLD.1 - r0) / m * m));
    let depth = read(c0, r0, cw as u32, rh as u32, m as u32);
    let size = ((cw / m) as usize, (rh / m) as usize);
    if depth.len() != size.0 * size.1 || cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    let domain = Domain::new(origin(c0, r0), m as f64 / PER_DEG, size, depth);
    let up = source::uplift(q, &rupture, domain.cell, margin);
    let mut eta0 = vec![0.0f32; domain.depth.len()];
    let mut top_level = 0.0f32;
    for (i, &v) in up.uz.iter().enumerate() {
        let (r, c) = (i / up.width, i % up.width);
        let lon = up.west + (c as f64 + 0.5) * up.cell;
        let lat = up.north - (r as f64 + 0.5) * up.cell;
        let x = ((lon - domain.west).rem_euclid(360.0) / domain.cell).floor() as usize;
        let y = ((domain.north - lat) / domain.cell).floor();
        if x < size.0 && y >= 0.0 && (y as usize) < size.1 {
            let j = y as usize * size.0 + x;
            if domain.depth[j] > 0.0 {
                eta0[j] = v;
                top_level = top_level.max(v.abs());
            }
        }
    }
    let dt = domain.dt();
    let interval = (t_end / MAX_FRAMES).max(MIN_INTERVAL_S);
    let steps_per_frame = ((interval / dt).round() as usize).max(1);
    let interval = steps_per_frame as f64 * dt;
    let merge = (1..)
        .find(|m| (size.0 / m) * (size.1 / m) <= MAX_FRAME_CELLS)
        .unwrap_or(1);
    Some(Plan {
        frames: FrameSpec::new(&domain, merge, interval, (2.0 * top_level).max(1.0)),
        n_frames: (t_end / interval).ceil() as usize,
        steps_per_frame,
        domain,
        eta0,
        dt,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: f64 = 1.0 / 30.0;

    /// East-west channel at the equator (walls in the north and south), with
    /// the initial level `f(x)`.
    fn channel(depth: impl Fn(usize) -> f32, w: usize, f: impl Fn(usize) -> f32) -> (Solver, f64) {
        let h = 5;
        let mut d = Vec::new();
        let mut e = Vec::new();
        for r in 0..h {
            for c in 0..w {
                d.push(if r == 0 || r == h - 1 {
                    f32::NAN
                } else {
                    depth(c)
                });
                e.push(f(c));
            }
        }
        let dom = Domain::new((0.0, 2.5 * CELL), CELL, (w, h), d);
        let dt = dom.dt();
        (Solver::new(dom, dt, e), dt)
    }

    fn gauss(c: usize, at: f32, sd: f32) -> f32 {
        (-0.5 * ((c as f32 - at) / sd).powi(2)).exp()
    }

    fn peak(row: &[f32]) -> (usize, f32) {
        let mut best = (0, f32::MIN);
        for (i, &v) in row.iter().enumerate() {
            if v > best.1 {
                best = (i, v);
            }
        }
        best
    }

    #[test]
    fn wave_splits_and_travels_at_long_wave_speed() {
        // d'Alembert: two waves of half the height, speed √(g h).
        let (mut s, dt) = channel(|_| 4000.0, 1000, |c| gauss(c, 500.0, 15.0));
        let steps = (3000.0 / dt).round() as usize;
        for _ in 0..steps {
            s.step();
        }
        let (at, v) = peak(&s.eta()[2 * 1000 + 500..3 * 1000]);
        let km = at as f64 * CELL.to_radians() * R_M / 1000.0;
        let want = (G * 4000.0).sqrt() * steps as f64 * dt / 1000.0;
        assert!((km / want - 1.0).abs() < 0.01, "{km} km, beklenen {want}");
        assert!((v - 0.5).abs() < 0.01, "{v}");
    }

    #[test]
    fn greens_law_on_a_gentle_slope() {
        // 4000 m → 1000 m over 1200 cells: height × (4000 / 1000)^¼ = 1.414.
        let depth = |c: usize| 4000.0 - 3000.0 * ((c as f32 - 300.0) / 1200.0).clamp(0.0, 1.0);
        let (mut s, dt) = channel(depth, 2000, |c| gauss(c, 150.0, 20.0));
        // The peak arrives after about 36,500 s (∫ dx/√(g h)).
        let mut v = 0.0f32;
        for _ in 0..(40_000.0 / dt) as usize {
            s.step();
            v = v.max(s.eta()[2 * 2000 + 1600]);
        }
        let ratio = v / 0.5;
        assert!((ratio / 1.414 - 1.0).abs() < 0.03, "{ratio}");
    }

    #[test]
    fn open_boundary_lets_the_wave_out() {
        let (mut s, dt) = channel(|_| 4000.0, 400, |c| gauss(c, 200.0, 15.0));
        for _ in 0..(8000.0 / dt) as usize {
            s.step();
        }
        let left = s.eta().iter().fold(0.0f32, |a, v| a.max(v.abs()));
        assert!(left < 0.01, "{left}");
    }

    #[test]
    fn closed_basin_conserves_water_and_land_reflects() {
        // Sea surrounded by land at 40–50° N.
        let (w, h) = (120, 100);
        let edge = |i: usize| {
            let (r, c) = (i / w, i % w);
            r < 5 || c < 5 || r >= h - 5 || c >= w - 5
        };
        let depth = (0..w * h)
            .map(|i| if edge(i) { f32::NAN } else { 3000.0 })
            .collect();
        let eta: Vec<f32> = (0..w * h)
            .map(|i| gauss(i / w, 40.0, 6.0) * gauss(i % w, 50.0, 6.0))
            .collect();
        let dom = Domain::new((20.0, 50.0), 0.1, (w, h), depth);
        let volume = |e: &[f32]| -> f64 {
            e.iter()
                .enumerate()
                .map(|(i, &v)| {
                    let lat = 50.0 - ((i / w) as f64 + 0.5) * 0.1;
                    f64::from(v) * lat.to_radians().cos()
                })
                .sum()
        };
        let dt = dom.dt();
        let mut s = Solver::new(dom, dt, eta);
        let v0 = volume(s.eta());
        for _ in 0..2000 {
            s.step();
        }
        let v1 = volume(s.eta());
        assert!((v1 / v0 - 1.0).abs() < 1e-3, "{v0} → {v1}");
        let max = s.eta().iter().fold(0.0f32, |a, v| a.max(v.abs()));
        assert!(max < 1.0 && max > 0.01, "kararsız ya da sönmüş: {max}");
        assert!((0..w * h).all(|i| !edge(i) || s.eta()[i] == 0.0));
    }

    #[test]
    fn plan_covers_the_source_and_respects_the_limit() {
        // Flat ocean, Mw 8 near the 180° meridian.
        let mut q = Quake::new((179.5, 30.0));
        q.mw = 8.0;
        q.depth_km = 20.0;
        q.dip = 15.0;
        q.rake = 90.0;
        let flat =
            |_: i64, _: i64, w: u32, h: u32, k: u32| vec![4000.0f32; ((w / k) * (h / k)) as usize];
        let no = AtomicBool::new(false);
        let p = plan(&q, 3600.0, 3e8, flat, &no).unwrap();
        // 3600 s · 198 m/s = 713 km = 6.4° on each side, plus the source.
        let (d, km) = (&p.domain, 111.2);
        assert!(d.north > 30.0 + 713.0 / km, "{}", d.north);
        assert!(d.west < 179.5 - 713.0 / km && d.width as f64 * d.cell > 13.0);
        assert!(p.work() < 4e8, "{:e}", p.work());
        let max = p.eta0.iter().fold(0.0f32, |a, v| a.max(*v));
        assert!(max > 0.5, "{max}");
        assert!((p.n_frames as f64 * p.frames.interval - 3600.0).abs() <= p.frames.interval);
        // All land: no source.
        let land =
            |_: i64, _: i64, w: u32, h: u32, k: u32| vec![f32::NAN; ((w / k) * (h / k)) as usize];
        assert!(plan(&q, 3600.0, 3e8, land, &no).is_none());
    }

    /// The displacement has no cut edge: a step at the border of the source
    /// would travel as a false wave.
    #[test]
    fn source_margin_grows_with_the_magnitude() {
        let mut q = Quake::new((143.0, 38.0));
        q.depth_km = 25.0;
        q.dip = 12.0;
        q.rake = 90.0;
        let run = |mw: f64| {
            let mut q = q;
            q.mw = mw;
            wide_uplift(&q, &Rupture::from_quake(&q), 0.25)
        };
        assert_eq!(run(7.0).1, 200.0);
        let (up, margin) = run(9.1);
        assert!(margin > 200.0, "{margin}");
        let (w, h) = (up.width, up.height);
        for r in 0..h {
            for c in 0..w {
                if r == 0 || c == 0 || r == h - 1 || c == w - 1 {
                    assert!(up.uz[r * w + c].abs() < 2.0 * EDGE_LEVEL_M);
                }
            }
        }
    }

    #[test]
    fn level_codes() {
        let dom = Domain::new((0.0, 1.0), 0.5, (2, 2), vec![100.0, f32::NAN, 100.0, 100.0]);
        let f = FrameSpec::new(&dom, 1, 30.0, 10.0);
        for v in [0.0f32, 0.01, -0.01, 0.5, -3.0, 10.0] {
            let back = f.value(f.quantize(v));
            // Half a step of √v at the scale.
            let tol = (v.abs() * 10.0).sqrt() / 127.0 + 10.0 / (127.0 * 127.0);
            assert!((back - v).abs() <= tol, "{v} → {back}");
        }
        assert_eq!(f.quantize(-50.0), -127);
        // Merged: land cells do not dilute the mean.
        let g = FrameSpec::new(&dom, 2, 30.0, 10.0);
        let e = g.encode(&dom, &[1.0, 0.0, 1.0, 1.0]);
        assert_eq!(e, vec![g.quantize(1.0)]);
    }
}
