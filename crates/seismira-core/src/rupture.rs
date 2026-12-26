//! Rupture: one or several adjoining plane segments (multi-segment fault, e.g.
//! Pazarcık, 6 February 2023). A single plane is the one-segment special case
//! and its results are identical to [`Fault`] (tests).
//!
//! Definitions (PEER Report 2013/03, Ancheta et al., NGA-West2 Database,
//! Sections 2.3 and 4.2; read from the primary source 2026-11-25):
//! - Length and area are the SUM over the segments; width is the LARGEST
//!   segment width (App. D "Total Fault Width: the maximum width").
//! - Strike is weighted by segment length and dip by segment width ("The fault
//!   strike and dip reported was based on a weighted sum of the segment length
//!   and width, respectively"). Strike is a circular mean.
//! - Ztor: top edge of the rupture model ("Depth to the top of the finite
//!   rupture model") → the shallowest segment.
//! - Rx (and Ry): with GC2; other distances relative to the nearest segment
//!   ("RX and RY were estimated using the GC2 methodology ... All other
//!   distances were based on the closest segment or minimum distance").
//!
//! GC2: Spudich & Chiou (2015), "Strike-parallel and strike-normal coordinate
//! system around geometrically complicated rupture traces—Use by NGA-West2 and
//! further improvements", USGS Open-File Report 2015-1028,
//! doi:10.3133/ofr20151028 (public domain). Single trace equations 1–10 (pp.
//! 3–5): T = Σ wᵢtᵢ / Σ wᵢ, U = Σ wᵢ(uᵢ + sᵢ) / Σ wᵢ, wᵢ = ∫ r⁻² du (closed
//! form Eqs. 4–5); on the trace T = 0, U = uᵢ + sᵢ. "|T| = Rx" (p. 4); U is Ry
//! when the common origin is at the start of the trace.
//!
//! Branches (2026-12-26): a rupture may consist of several disconnected traces
//! (e.g. the Narlı splay of Pazarcık 2023). Same report, "Generalized
//! Coordinate System for Multiple Rupture Traces" (pp. 5–6): traces whose
//! direction disagrees with the whole system are reversed (trial vector a
//! between the two most distant endpoints), nominal strike b (Eq. 11), shift
//! s_{i,j} = Σ l_{k,j} + (p_{1,j} − p_origin)·b̂ (Eq. 12, "GC2T"); the gaps have
//! zero weight. Checked with the report's worked example (Fig. 3, test
//! `gc2_report_example`).
//!
//! Rupture times on branches (ASSUMPTION, no published rule): the rupture starts
//! on the branch nearest the epicentre, runs along it and jumps to another
//! branch at the closest pair of points, all at the same rupture velocity. Each
//! branch is reached by the earliest path.
//!
//! Directivity on branches (ASSUMPTION): CY14's DPP is defined for a chain of
//! adjoining segments, so it is computed on the longest branch only, starting
//! from the point where the rupture reaches that branch.
//!
//! Simplification (DOCUMENTED): the segments are rectangles joined at their top
//! edges; at the bends a gap/overlap remains at depth (NGA-West2 joined them
//! with trapezoids, p. 68). Since distance is relative to the nearest segment,
//! the effect is limited to the surroundings of the bend.

use crate::geo;
use crate::quake::{FaultType, Quake};
use crate::source::{self, Distances, Fault, PeakPath};

/// A constructed rupture. Same local coordinates as [`Fault`] (km; x east, y
/// north; origin at the epicentre).
#[derive(Clone, Debug, PartialEq)]
pub struct Rupture {
    pub segments: Vec<Fault>,
    pub epicenter: (f64, f64),
    pub fault: FaultType,
    /// Length-weighted strike (circular mean).
    pub strike: f64,
    /// Width-weighted dip.
    pub dip: f64,
    /// Total length (km).
    pub length: f64,
    /// Largest width (km).
    pub width: f64,
    /// Shallowest top edge (km).
    pub ztor: f64,
    /// The branches (a continuous trace has one), covering `segments` in
    /// order.
    branches: Vec<Branch>,
    /// GC2 segments: discordant branches reversed, shifts included.
    gc2: Vec<Gc2Segment>,
    /// Hypocentre along dip (km).
    hypo_v: f64,
    /// Directivity (CY14 ΔDPP); only added in a computation context
    /// ([`Rupture::with_directivity`]), otherwise ΔDPP = 0.
    directivity: Option<Box<crate::directivity::Directivity>>,
}

/// One continuous trace of the rupture.
#[derive(Clone, Debug, PartialEq)]
struct Branch {
    /// Points of the top edge trace (local km), number of segments + 1.
    trace: Vec<[f64; 2]>,
    /// Index of its first segment in [`Rupture::segments`].
    first: usize,
    length: f64,
    /// Where the rupture reaches this branch (km from its start; on the first
    /// branch the hypocentre) and the rupture path length up to there (km).
    entry_u: f64,
    entry_km: f64,
}

impl Branch {
    /// Along-trace position (km) and point nearest to `p`, with the distance.
    fn nearest(&self, p: [f64; 2]) -> (f64, [f64; 2], f64) {
        let mut best = (0.0, self.trace[0], f64::INFINITY);
        let mut s = 0.0;
        for w in self.trace.windows(2) {
            let (dx, dy) = (w[1][0] - w[0][0], w[1][1] - w[0][1]);
            let l = dx.hypot(dy);
            if l > 0.0 {
                let u = ((p[0] - w[0][0]) * dx + (p[1] - w[0][1]) * dy) / l;
                let u = u.clamp(0.0, l);
                let c = [w[0][0] + dx * u / l, w[0][1] + dy * u / l];
                let d = (p[0] - c[0]).hypot(p[1] - c[1]);
                if d < best.2 {
                    best = (s + u, c, d);
                }
            }
            s += l;
        }
        best
    }

    /// Closest pair of points of two branches: position on `self`, on `other`
    /// and the gap (km). For lines that do not cross, one of the two points is
    /// a vertex; a crossing gives zero gap.
    fn link(&self, other: &Branch) -> (f64, f64, f64) {
        let mut best = (0.0, 0.0, f64::INFINITY);
        let mut s = 0.0;
        for (i, &p) in self.trace.iter().enumerate() {
            let (u, _, d) = other.nearest(p);
            if d < best.2 {
                best = (s, u, d);
            }
            if let Some(&q) = self.trace.get(i + 1) {
                let l = (q[0] - p[0]).hypot(q[1] - p[1]);
                let mut so = 0.0;
                for w in other.trace.windows(2) {
                    let lo = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
                    if let Some((a, b)) = crossing(p, q, w[0], w[1]) {
                        return (s + a * l, so + b * lo, 0.0);
                    }
                    so += lo;
                }
                s += l;
            }
        }
        let mut s = 0.0;
        for (i, &p) in other.trace.iter().enumerate() {
            let (u, _, d) = self.nearest(p);
            if d < best.2 {
                best = (u, s, d);
            }
            if let Some(&q) = other.trace.get(i + 1) {
                s += (q[0] - p[0]).hypot(q[1] - p[1]);
            }
        }
        best
    }
}

/// Fractions along a→b and c→d where the two lines cross, if they do.
fn crossing(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> Option<(f64, f64)> {
    let (r, s) = ([b[0] - a[0], b[1] - a[1]], [d[0] - c[0], d[1] - c[1]]);
    let den = r[0] * s[1] - r[1] * s[0];
    if den.abs() < 1e-12 {
        return None;
    }
    let ac = [c[0] - a[0], c[1] - a[1]];
    let t = (ac[0] * s[1] - ac[1] * s[0]) / den;
    let u = (ac[0] * r[1] - ac[1] * r[0]) / den;
    ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then_some((t, u))
}

/// Segment of the GC2 system: end points in the corrected direction and the
/// shift s of its start.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Gc2Segment {
    p: [f64; 2],
    q: [f64; 2],
    s: f64,
}

/// GC2 segments of the traces (Spudich & Chiou 2015, pp. 5–6). A single trace
/// keeps its direction and starts at U = 0 (Eq. 10).
fn gc2_segments(traces: &[&[[f64; 2]]]) -> Vec<Gc2Segment> {
    let sub = |a: [f64; 2], b: [f64; 2]| [a[0] - b[0], a[1] - b[1]];
    let dot = |a: [f64; 2], b: [f64; 2]| a[0] * b[0] + a[1] * b[1];
    let chain = |t: &[[f64; 2]], shift: f64, out: &mut Vec<Gc2Segment>| {
        let mut s = shift;
        for w in t.windows(2) {
            out.push(Gc2Segment {
                p: w[0],
                q: w[1],
                s,
            });
            s += (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        }
    };
    let mut out = Vec::new();
    if let [t] = traces {
        chain(t, 0.0, &mut out);
        return out;
    }
    let end = |t: &[[f64; 2]]| sub(t[t.len() - 1], t[0]);
    // Trial vector a: between the two most distant endpoints, pointing east.
    let ends: Vec<[f64; 2]> = traces.iter().flat_map(|t| [t[0], t[t.len() - 1]]).collect();
    let (mut far, mut dist) = ((ends[0], ends[1]), -1.0);
    for (i, &p) in ends.iter().enumerate() {
        for &q in &ends[i + 1..] {
            let d = (q[0] - p[0]).hypot(q[1] - p[1]);
            if d > dist {
                dist = d;
                far = if q[0] >= p[0] { (p, q) } else { (q, p) };
            }
        }
    }
    let a = sub(far.1, far.0);
    let e: Vec<f64> = traces.iter().map(|t| dot(end(t), a)).collect();
    let total: f64 = e.iter().sum();
    let fixed: Vec<Vec<[f64; 2]>> = traces
        .iter()
        .zip(&e)
        .map(|(t, &e)| {
            let mut t = t.to_vec();
            if e * total < 0.0 {
                t.reverse();
            }
            t
        })
        .collect();
    // Nominal strike b (Eq. 11) and the origin at its back end.
    let b = fixed.iter().fold([0.0, 0.0], |b, t| {
        let v = end(t);
        [b[0] + v[0], b[1] + v[1]]
    });
    let norm = b[0].hypot(b[1]).max(1e-12);
    let b = [b[0] / norm, b[1] / norm];
    let origin = if dot(a, b) >= 0.0 { far.0 } else { far.1 };
    for t in &fixed {
        chain(t, dot(sub(t[0], origin), b), &mut out);
    }
    out
}

/// GC2 (T, U) at `y` (Eqs. 1–10).
fn gc2_at(segments: &[Gc2Segment], y: [f64; 2]) -> (f64, f64) {
    let (mut sw, mut swt, mut swu) = (0.0, 0.0, 0.0);
    for &Gc2Segment { p, q, s } in segments {
        let l = (q[0] - p[0]).hypot(q[1] - p[1]);
        if l <= 0.0 {
            continue;
        }
        // ûᵢ strike, t̂ᵢ = ûᵢ × ẑ (90° clockwise from strike: the dip
        // direction).
        let uh = [(q[0] - p[0]) / l, (q[1] - p[1]) / l];
        let th = [uh[1], -uh[0]];
        let rel = [y[0] - p[0], y[1] - p[1]];
        let t = rel[0] * th[0] + rel[1] * th[1];
        let u = rel[0] * uh[0] + rel[1] * uh[1];
        let w = if t.abs() > 1e-9 {
            // Eq. 4 (−π/2 < tan⁻¹ < π/2).
            (((l - u) / t).atan() - (-u / t).atan()) / t
        } else if !(0.0..=l).contains(&u) {
            // Eq. 5: on the extension of the segment.
            1.0 / (u - l) - 1.0 / u
        } else {
            // On the trace: T = 0, U = uᵢ + sᵢ.
            return (0.0, u + s);
        };
        sw += w;
        swt += w * t;
        swu += w * (u + s);
    }
    (swt / sw, swu / sw)
}

/// Rupture path from the hypocentre to each branch (module notes): the start
/// branch is entered at `start_u`, the others by the earliest path (Dijkstra).
fn spread(branches: &mut [Branch], start: usize, start_u: f64) {
    for b in branches.iter_mut() {
        b.entry_km = f64::INFINITY;
    }
    (branches[start].entry_u, branches[start].entry_km) = (start_u, 0.0);
    let mut done = vec![false; branches.len()];
    while let Some(i) = (0..branches.len())
        .filter(|&i| !done[i])
        .min_by(|&a, &b| branches[a].entry_km.total_cmp(&branches[b].entry_km))
    {
        done[i] = true;
        for j in 0..branches.len() {
            if done[j] {
                continue;
            }
            let (ui, uj, gap) = branches[i].link(&branches[j]);
            let km = branches[i].entry_km + (ui - branches[i].entry_u).abs() + gap;
            if km < branches[j].entry_km {
                (branches[j].entry_u, branches[j].entry_km) = (uj, km);
            }
        }
    }
}

impl Rupture {
    /// Rupture from the earthquake: multi-segment if there is a trace,
    /// otherwise a single plane ([`Fault::from_quake`]).
    pub fn from_quake(q: &Quake) -> Self {
        match q.trace {
            Some(t) if t.segments() >= 1 => Self::from_trace(q, &t),
            _ => Self::single(Fault::from_quake(q)),
        }
    }

    /// Single-plane rupture.
    pub fn single(f: Fault) -> Self {
        let (s, _) = Fault::axes(f.strike);
        let a = f.top_start();
        let b = [a[0] + s[0] * f.length, a[1] + s[1] * f.length];
        let [hu, hv] = f.hypo_plane();
        Self {
            epicenter: f.epicenter,
            fault: f.fault,
            strike: f.strike,
            dip: f.dip,
            length: f.length,
            width: f.width,
            ztor: f.ztor,
            gc2: gc2_segments(&[&[a, b]]),
            branches: vec![Branch {
                trace: vec![a, b],
                first: 0,
                length: f.length,
                entry_u: hu,
                entry_km: 0.0,
            }],
            hypo_v: hv,
            segments: vec![f],
            directivity: None,
        }
    }

    fn from_trace(q: &Quake, t: &crate::quake::Trace) -> Self {
        let traces: Vec<Vec<[f64; 2]>> = t
            .branches()
            .iter()
            .map(|b| b.iter().map(|&ll| local(q.epicenter, ll)).collect())
            .collect();
        // End points of every segment, branch after branch.
        let ends: Vec<([f64; 2], [f64; 2])> = traces
            .iter()
            .flat_map(|t| t.windows(2).map(|w| (w[0], w[1])))
            .collect();
        let n = ends.len();
        let lens: Vec<f64> = ends
            .iter()
            .map(|(a, b)| (b[0] - a[0]).hypot(b[1] - a[1]))
            .collect();
        let dips: Vec<f64> = (0..n)
            .map(|i| t.segment_dip(i).unwrap_or(q.dip).clamp(1.0, 90.0))
            .collect();
        let length: f64 = lens.iter().sum();
        // Width: the manual one if given, otherwise √A_WC94 as for a single
        // plane (clipped at the bottom and at the TMG17 normal limit). The
        // length is what the user drew; the area is not preserved, and if it
        // does not suit the magnitude validation says "unusual area"
        // (2026-11-25: it used to be A / L; Mw 7, 326 km trace → 3 km width,
        // without a warning).
        let w_max = dips
            .iter()
            .map(|&d| source::width_limit(q, d))
            .fold(f64::INFINITY, f64::min);
        let width = match q.rupture_km {
            Some([_, w]) => w.min(w_max),
            None => source::area_wc94(q.mw)
                .sqrt()
                .min(source::auto_width_cap(q, w_max)),
        };
        // Ztor: from the hypocentre's position along dip, as for a single plane
        // (with the common dip); clipped so that the steepest segment fits
        // above the bottom.
        let sin_q = q.dip.clamp(1.0, 90.0).to_radians().sin();
        let max_vertical = dips
            .iter()
            .map(|d| width * d.to_radians().sin())
            .fold(0.0, f64::max);
        let bottom = source::bottom_km(q);
        let ztor = (q.depth_km - q.hypo_down.clamp(0.0, 1.0) * width * sin_q)
            .clamp(0.0, (bottom - max_vertical).max(0.0));
        let segments: Vec<Fault> = (0..n)
            .map(|i| {
                let (a, b) = ends[i];
                let strike = (b[0] - a[0])
                    .atan2(b[1] - a[1])
                    .to_degrees()
                    .rem_euclid(360.0);
                Fault::plane(q, strike, dips[i], lens[i], width, ztor, a, [0.0, 0.0])
            })
            .collect();
        let refs: Vec<&[[f64; 2]]> = traces.iter().map(Vec::as_slice).collect();
        let gc2 = gc2_segments(&refs);
        // Length-weighted circular mean strike, in the corrected directions (a
        // branch drawn the other way must not cancel the main fault).
        let (se, ce) = segments.iter().zip(&gc2_order(&traces, &gc2)).fold(
            (0.0, 0.0),
            |(se, ce), (f, &sign)| {
                let a = f.strike.to_radians();
                (
                    se + sign * f.length * a.sin(),
                    ce + sign * f.length * a.cos(),
                )
            },
        );
        let mut first = 0;
        let branches: Vec<Branch> = traces
            .into_iter()
            .map(|trace| {
                let k = trace.len() - 1;
                let b = Branch {
                    length: lens[first..first + k].iter().sum(),
                    trace,
                    first,
                    entry_u: 0.0,
                    entry_km: 0.0,
                };
                first += k;
                b
            })
            .collect();
        let mut r = Self {
            epicenter: q.epicenter,
            fault: q.fault,
            strike: se.atan2(ce).to_degrees().rem_euclid(360.0),
            // The widths are equal: width-weighted = arithmetic mean.
            dip: dips.iter().sum::<f64>() / n as f64,
            length,
            width,
            ztor,
            branches,
            gc2,
            hypo_v: ((q.depth_km - ztor) / sin_q).clamp(0.0, width),
            segments,
            directivity: None,
        };
        if r.branches.len() == 1 {
            // Hypocentre along the trace: GC2 U coordinate of the epicentre
            // (moved to the end if it is beyond the trace).
            r.branches[0].entry_u = r.gc2([0.0, 0.0]).1.clamp(0.0, length);
        } else {
            // The branch nearest the epicentre, at its nearest point.
            let (start, u) = r
                .branches
                .iter()
                .map(|b| b.nearest([0.0, 0.0]))
                .enumerate()
                .min_by(|a, b| a.1.2.total_cmp(&b.1.2))
                .map(|(i, n)| (i, n.0))
                .expect("en az bir kol");
            spread(&mut r.branches, start, u);
        }
        r
    }

    /// Adds the directivity computation (CY14 ΔDPP; centring table ~10–50 ms).
    /// Meaningful only in shallow crust and for Mw > 5.5 (CY14 f_M = 0 below);
    /// the caller decides ([`crate::shaking::Scenario`]).
    pub fn with_directivity(mut self, rake: f64) -> Self {
        let d = crate::directivity::Directivity::new(&self, rake);
        self.directivity = Some(Box::new(d));
        self
    }

    /// The longest branch (the only one of a continuous trace): its segments,
    /// its length, where the rupture reaches it (km from its start; the
    /// hypocentre if it starts there) and the hypocentre along dip (km). For
    /// the directivity (module notes).
    pub(crate) fn main_branch(&self) -> (&[Fault], f64, f64, f64) {
        let b = self
            .branches
            .iter()
            .rev()
            .max_by(|a, b| a.length.total_cmp(&b.length))
            .expect("en az bir kol");
        let segments = &self.segments[b.first..b.first + b.trace.len() - 1];
        (segments, b.length, b.entry_u, self.hypo_v)
    }

    /// GC2 (T, U) coordinates for a local horizontal position (Spudich & Chiou
    /// 2015, Eqs. 1–10). T is positive in the dip direction (hanging wall), U
    /// runs along the trace from its start (with branches: along the nominal
    /// strike of the system).
    pub fn gc2(&self, y: [f64; 2]) -> (f64, f64) {
        gc2_at(&self.gc2, y)
    }

    /// Distances for a site at a local horizontal position: Rrup and Rjb to the
    /// nearest segment, Rx from GC2 T; ΔDPP if directivity was added.
    pub fn distances_local(&self, p: [f64; 2], repi: f64) -> Distances {
        let mut d = self.distances_local_raw_repi(p, repi);
        if let Some(dir) = &self.directivity {
            d.dpp = dir.centered(p, d.rrup);
        }
        d
    }

    /// Distances without directivity (repi 0; for the centring table).
    pub(crate) fn distances_local_raw(&self, p: [f64; 2]) -> Distances {
        self.distances_local_raw_repi(p, 0.0)
    }

    fn distances_local_raw_repi(&self, p: [f64; 2], repi: f64) -> Distances {
        let (mut rrup, mut rjb) = (f64::INFINITY, f64::INFINITY);
        for f in &self.segments {
            let d = f.distances_local(p, repi);
            rrup = rrup.min(d.rrup);
            rjb = rjb.min(d.rjb);
        }
        let rx = if self.segments.len() == 1 {
            // Single plane: T = t (Eq. 2, a single weight); directly.
            self.segments[0].distances_local(p, repi).rx
        } else {
            self.gc2(p).0
        };
        Distances {
            rrup,
            rjb,
            rx,
            repi,
            dpp: 0.0,
        }
    }

    /// Rupture point nearest the site and the rupture path from the hypocentre
    /// to it: resultant of the distances along the trace (U difference) and
    /// along dip (the rupture spreads from the hypocentre both ways along the
    /// trace; to another branch as in the module notes).
    pub fn peak_path_local(&self, p: [f64; 2]) -> PeakPath {
        if self.segments.len() == 1 {
            return self.segments[0].peak_path_local(p);
        }
        let mut best = None::<(f64, usize, source::Closest)>;
        for (i, f) in self.segments.iter().enumerate() {
            let c = f.closest(p);
            if best.is_none_or(|(r, _, _)| c.rrup < r) {
                best = Some((c.rrup, i, c));
            }
        }
        let (_, i, c) = best.expect("en az bir parça");
        let b = self
            .branches
            .iter()
            .rfind(|b| b.first <= i)
            .expect("en az bir kol");
        let s: f64 = self.segments[b.first..i].iter().map(|f| f.length).sum();
        let along = b.entry_km + (s + c.cu - b.entry_u).abs();
        PeakPath {
            rupture_km: along.hypot(c.cv - self.hypo_v),
            depth_km: c.depth_km,
            horiz_km: c.horiz_km,
        }
    }

    pub fn distances(&self, site: (f64, f64)) -> Distances {
        let (p, repi) = self.lonlat_to_local(site);
        self.distances_local(p, repi)
    }

    pub fn peak_path(&self, site: (f64, f64)) -> PeakPath {
        let (p, _) = self.lonlat_to_local(site);
        self.peak_path_local(p)
    }

    /// Distances and peak path together (a single geodesic conversion).
    pub fn distances_and_peak(&self, site: (f64, f64)) -> (Distances, PeakPath) {
        let (p, repi) = self.lonlat_to_local(site);
        (self.distances_local(p, repi), self.peak_path_local(p))
    }

    pub(crate) fn lonlat_to_local(&self, site: (f64, f64)) -> ([f64; 2], f64) {
        let (km, az) = geo::distance_azimuth(self.epicenter, site);
        let a = az.to_radians();
        ([km * a.sin(), km * a.cos()], km)
    }

    /// Distance from the epicentre to the farthest corner of the rupture's
    /// surface projection (km).
    pub fn max_extent_km(&self) -> f64 {
        self.segments
            .iter()
            .flat_map(|f| f.surface_outline_local())
            .map(|p| p[0].hypot(p[1]))
            .fold(0.0, f64::max)
    }

    /// Rrup = `limit_km` equidistance curve (longitude, latitude) at `n`
    /// azimuths; closed. On each azimuth it steps outwards from the epicentre,
    /// and the LAST place where Rrup crosses the limit is found by bisection
    /// (with a multi-segment trace Rrup may not be monotonic along the ray).
    pub fn rrup_contour(&self, limit_km: f64, n: usize) -> Vec<(f64, f64)> {
        if self.segments.len() == 1 {
            return self.segments[0].rrup_contour(limit_km, n);
        }
        let r_max = limit_km + self.max_extent_km() + self.width;
        let step = 2.0;
        (0..=n)
            .map(|i| {
                let az = 360.0 * i as f64 / n as f64;
                let dir = [az.to_radians().sin(), az.to_radians().cos()];
                let rrup = |r: f64| self.distances_local([dir[0] * r, dir[1] * r], r).rrup;
                let mut last_in = 0.0;
                let mut r = 0.0;
                while r <= r_max {
                    if rrup(r) < limit_km {
                        last_in = r;
                    }
                    r += step;
                }
                let (mut lo, mut hi) = (last_in, last_in + step);
                for _ in 0..30 {
                    let mid = 0.5 * (lo + hi);
                    if rrup(mid) < limit_km {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                geo::destination(self.epicenter, az, 0.5 * (lo + hi))
            })
            .collect()
    }

    /// Top edge traces of the branches (longitude, latitude).
    pub fn traces_lonlat(&self) -> Vec<Vec<(f64, f64)>> {
        self.branches
            .iter()
            .map(|b| {
                b.trace
                    .iter()
                    .map(|&p| self.segments[0].local_to_lonlat(p))
                    .collect()
            })
            .collect()
    }
}

/// +1 for the segments GC2 keeps in the drawn direction, −1 for the reversed
/// ones, in the order of the traces.
fn gc2_order(traces: &[Vec<[f64; 2]>], gc2: &[Gc2Segment]) -> Vec<f64> {
    let mut out = Vec::new();
    for t in traces {
        let sign = if gc2[out.len()].p == t[0] { 1.0 } else { -1.0 };
        out.resize(out.len() + t.len() - 1, sign);
    }
    out
}

/// Gap between two fault lines (longitude, latitude), km; 0 if they touch or
/// cross.
pub fn gap_km(a: &[(f64, f64)], b: &[(f64, f64)]) -> f64 {
    let Some(&origin) = a.first().filter(|_| !b.is_empty()) else {
        return f64::INFINITY;
    };
    let branch = |l: &[(f64, f64)]| Branch {
        trace: l.iter().map(|&p| local(origin, p)).collect(),
        first: 0,
        length: 0.0,
        entry_u: 0.0,
        entry_km: 0.0,
    };
    branch(a).link(&branch(b)).2
}

/// Local horizontal position relative to the epicentre (km; azimuthal
/// equidistant).
fn local(epicenter: (f64, f64), site: (f64, f64)) -> [f64; 2] {
    let (km, az) = geo::distance_azimuth(epicenter, site);
    let a = az.to_radians();
    [km * a.sin(), km * a.cos()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quake::{Setting, Trace};

    fn quake(strike: f64, dip: f64) -> Quake {
        let mut q = Quake::new((37.0, 37.5));
        q.mw = 7.6;
        q.depth_km = 10.0;
        q.fault = FaultType::Reverse;
        q.strike = strike;
        q.dip = dip;
        q.setting = Setting::ShallowCrust;
        q
    }

    fn sites() -> Vec<(f64, f64)> {
        let mut v = Vec::new();
        for i in -6..=6 {
            for j in -6..=6 {
                v.push((37.0 + 0.23 * f64::from(i), 37.5 + 0.19 * f64::from(j)));
            }
        }
        v
    }

    /// Single plane: Rupture is identical to Fault.
    #[test]
    fn single_segment_matches_fault() {
        let q = quake(40.0, 35.0);
        let f = Fault::from_quake(&q);
        let r = Rupture::from_quake(&q);
        for s in sites() {
            assert_eq!(r.distances(s), f.distances(s));
            assert_eq!(r.peak_path(s), f.peak_path(s));
        }
        assert_eq!(r.rrup_contour(300.0, 36), f.rrup_contour(300.0, 36));
    }

    /// Splitting a straight trace into collinear segments does not change the
    /// result (invariance of GC2 to "non-strike-related within-segment
    /// subdivision", p. 5; Rrup/Rjb are the same union of rectangles).
    #[test]
    fn linear_splitting_is_invariant() {
        let base = quake(30.0, 60.0);
        let f = Fault::from_quake(&base);
        let [a, b] = f.top_edge_lonlat();
        // Split the trace into 3 segments (on the same line, geodesic
        // intermediate points).
        let (km, az) = geo::distance_azimuth(a, b);
        let pts = [
            a,
            geo::destination(a, az, km * 0.2),
            geo::destination(a, az, km * 0.65),
            b,
        ];
        let mut q = base;
        q.trace = Trace::new(&pts);
        q.rupture_km = Some([f.length, f.width]);
        let r = Rupture::from_quake(&q);
        assert_eq!(r.segments.len(), 3);
        assert!(
            (r.length - f.length).abs() < 1e-3,
            "{} {}",
            r.length,
            f.length
        );
        assert!((r.ztor - f.ztor).abs() < 1e-6);
        for s in sites() {
            let (d1, d2) = (r.distances(s), f.distances(s));
            assert!((d1.rrup - d2.rrup).abs() < 0.05, "{s:?} {d1:?} {d2:?}");
            assert!((d1.rjb - d2.rjb).abs() < 0.05, "{s:?} {d1:?} {d2:?}");
            assert!((d1.rx - d2.rx).abs() < 0.05, "{s:?} {d1:?} {d2:?}");
            let (p1, p2) = (r.peak_path(s), f.peak_path(s));
            assert!(
                (p1.rupture_km - p2.rupture_km).abs() < 0.05,
                "{s:?} {p1:?} {p2:?}"
            );
        }
    }

    /// GC2 sanity: with a bent trace T does not jump on the bisector of the
    /// bend; it is positive in the dip direction; on the trace it is 0 and U =
    /// distance along the trace.
    #[test]
    fn gc2_bend() {
        let mut q = quake(0.0, 90.0);
        q.fault = FaultType::StrikeSlip;
        // 50 km north, then 50 km north-east (longitude/latitude from local
        // km).
        let e = q.epicenter;
        let p0 = geo::destination(e, 180.0, 50.0);
        let p1 = e;
        let p2 = geo::destination(e, 45.0, 50.0);
        q.trace = Trace::new(&[p0, p1, p2]);
        let r = Rupture::from_quake(&q);
        // On the trace.
        let (t, u) = r.gc2([0.0, 0.0]);
        assert_eq!(t, 0.0);
        assert!((u - 50.0).abs() < 0.1, "{u}");
        // Dip direction (right of strike: east) positive, west negative.
        assert!(r.gc2([10.0, -30.0]).0 > 0.0);
        assert!(r.gc2([-10.0, -30.0]).0 < 0.0);
        // T is continuous around the bend: no jump between neighbouring values
        // in small steps along the bisector.
        let bis = (-67.5f64).to_radians(); // bisector on the convex side (local)
        let mut prev = None::<f64>;
        for k in 1..200 {
            let rr = 0.25 * f64::from(k);
            let y = [rr * bis.sin(), rr * bis.cos()];
            let t = r.gc2(y).0;
            if let Some(p) = prev {
                assert!((t - p).abs() < 0.5, "{rr}: {t} {p}");
            }
            prev = Some(t);
        }
        // Distances: Rrup to the nearest segment; 0 on the trace.
        let d = r.distances_local([0.0, -20.0], 20.0);
        assert!(d.rrup < 1e-9 + r.ztor, "{d:?}");
    }

    /// Rupture time: if the hypocentre is at the start of the trace, the
    /// rupture path to a site at the far end ~ trace length.
    #[test]
    fn rupture_path_along_trace() {
        let mut q = quake(0.0, 90.0);
        q.fault = FaultType::StrikeSlip;
        let e = q.epicenter;
        let p1 = geo::destination(e, 0.0, 100.0);
        let p2 = geo::destination(p1, 60.0, 100.0);
        q.trace = Trace::new(&[e, p1, p2]);
        let r = Rupture::from_quake(&q);
        let end = geo::destination(p2, 60.0, 5.0);
        let path = r.peak_path(end);
        assert!((path.rupture_km - 200.0).abs() < 2.0, "{path:?}");
        // Site near the start: rupture path ~0.
        let near = geo::destination(e, 90.0, 5.0);
        assert!(r.peak_path(near).rupture_km < 2.0 * r.width);
    }

    /// Multi-segment summary parameters (PEER 2013/03): total length, largest
    /// width, width-weighted dip, shallowest Ztor.
    #[test]
    fn summary_parameters() {
        let mut q = quake(0.0, 60.0);
        let e = q.epicenter;
        let p1 = geo::destination(e, 0.0, 40.0);
        let p2 = geo::destination(p1, 20.0, 60.0);
        let mut t = Trace::new(&[e, p1, p2]).unwrap();
        t.set_segment_dip(1, Some(80.0));
        q.trace = Some(t);
        let r = Rupture::from_quake(&q);
        assert!((r.length - 100.0).abs() < 0.1, "{}", r.length);
        assert!((r.dip - 70.0).abs() < 1e-9);
        assert_eq!(r.segments[1].dip, 80.0);
        // Width √A, clipped at the bottom: Mw 7.6 → √(10^((7.6−4.07)/0.98)) ≈
        // 63 km; the 80° segment limits it to 20 / sin 80° ≈ 20.3 km.
        let w_max = 20.0 / 80f64.to_radians().sin();
        assert!((r.width - w_max).abs() < 1e-9, "{}", r.width);
        // The end points are on the trace.
        let tr = &r.traces_lonlat()[0];
        assert!(geo::distance_azimuth(tr[2], p2).0 < 0.01);
    }

    /// Worked example of the report (Fig. 3 and p. 6): trace 3 is discordant
    /// and reversed, b = (5.654, 1.895), U origin at p6. The order here is
    /// p1–p2, p3–p5, p6–p9 (point numbering of the figure).
    #[test]
    fn gc2_report_example() {
        let t1 = [[2.0, 2.0], [3.0, 3.732]];
        let t2 = [[6.654, 3.328], [7.939, 4.860], [4.0, 4.165]];
        let t3 = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [2.0, 1.0]];
        let g = gc2_segments(&[&t1, &t2, &t3]);
        assert_eq!(g.len(), 6);
        // Reversed: p5 → p4 → p3; the others as drawn.
        assert_eq!((g[1].p, g[1].q), (t2[2], t2[1]));
        assert_eq!((g[2].p, g[2].q), (t2[1], t2[0]));
        assert_eq!((g[0].p, g[3].p), (t1[0], t3[0]));
        // Shifts (Eq. 12) with b̂ = (0.948, 0.318).
        let b = [5.654f64, 1.895];
        let n = b[0].hypot(b[1]);
        let deg = b[1].atan2(b[0]).to_degrees();
        assert!(
            (deg - 318f64.atan2(948.0).to_degrees()).abs() < 0.05,
            "{deg}"
        );
        let shift = |p: [f64; 2]| (p[0] * b[0] + p[1] * b[1]) / n;
        assert!((g[0].s - shift(t1[0])).abs() < 1e-9);
        assert!((g[1].s - shift(t2[2])).abs() < 1e-9);
        let l = (7.939f64 - 4.0).hypot(4.860 - 4.165);
        assert!((g[2].s - shift(t2[2]) - l).abs() < 1e-9);
        assert_eq!(g[3].s, 0.0);
        assert!((g[5].s - 2.0).abs() < 1e-12);
        // Far away the T = 0 line runs along b̂ (p. 6).
        let far = [1e6 * b[0] / n, 1e6 * b[1] / n];
        assert!(gc2_at(&g, far).0.abs() < 5.0, "{:?}", gc2_at(&g, far));
        // Drawing a trace the other way round changes nothing.
        let mut rev = t2;
        rev.reverse();
        let r = gc2_segments(&[&t1, &rev, &t3]);
        for y in [[0.5, 3.0], [5.0, 1.0], [9.0, 9.0], [-4.0, 2.0]] {
            let (a, b) = (gc2_at(&g, y), gc2_at(&r, y));
            assert!((a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9);
        }
    }

    /// Strike-slip main fault (100 km, east) with a branch south of it and the
    /// epicentre on the branch.
    fn branched() -> (Quake, Rupture) {
        let mut q = quake(0.0, 90.0);
        q.fault = FaultType::StrikeSlip;
        q.rupture_km = Some([100.0, 15.0]);
        let e = q.epicenter;
        // Epicentre 10 km from the southern end of a 30 km branch pointing
        // north; its tip is 5 km south of the main fault, 40 km from the
        // western end of that.
        let tail = geo::destination(e, 180.0, 10.0);
        let tip = geo::destination(e, 0.0, 20.0);
        let j = geo::destination(e, 0.0, 25.0);
        let w = geo::destination(j, 270.0, 40.0);
        let ea = geo::destination(j, 90.0, 60.0);
        q.trace = Trace::branched(&[&[w, j, ea][..], &[tail, tip][..]]);
        let r = Rupture::from_quake(&q);
        (q, r)
    }

    /// Distances: the branch counts (Rrup, Rjb), the gap does not; total length
    /// is the sum.
    #[test]
    fn branch_distances() {
        let (q, r) = branched();
        assert_eq!(r.segments.len(), 3);
        assert!((r.length - 130.0).abs() < 0.1, "{}", r.length);
        let near = r.distances(q.epicenter);
        assert!(near.rjb < 0.1, "{near:?}");
        let mut main = q;
        main.trace = Trace::new(q.trace.unwrap().branches()[0]);
        let main = Rupture::from_quake(&main).distances(q.epicenter);
        assert!((main.rjb - 25.0).abs() < 0.1, "{main:?}");
        // In the 5 km gap the site is 2.5 km from both, not on the rupture.
        let gap = r.distances(geo::destination(q.epicenter, 0.0, 22.5));
        assert!((gap.rjb - 2.5).abs() < 0.05, "{gap:?}");
    }

    /// Rupture path: along the branch, over the gap, then both ways along the
    /// main fault.
    #[test]
    fn branch_rupture_path() {
        let (q, r) = branched();
        let at = |r: &Rupture, p| r.peak_path(p).rupture_km;
        let j = geo::destination(q.epicenter, 0.0, 25.0);
        // 20 km to the tip + 5 km gap + 60 km east / 40 km west.
        let east = geo::destination(geo::destination(j, 90.0, 60.0), 90.0, 3.0);
        let west = geo::destination(geo::destination(j, 270.0, 40.0), 270.0, 3.0);
        assert!((at(&r, east) - 85.0).abs() < 1.5, "{}", at(&r, east));
        assert!((at(&r, west) - 65.0).abs() < 1.5, "{}", at(&r, west));
        // Southern end of the branch: 10 km along it, 7.5 km up to the surface.
        let south = geo::destination(q.epicenter, 180.0, 12.0);
        let km = 10f64.hypot(7.5);
        assert!((at(&r, south) - km).abs() < 0.1, "{}", at(&r, south));
        // Directivity starts where the rupture reaches the main fault.
        let (segments, len, u, _) = r.main_branch();
        assert_eq!(segments.len(), 2);
        assert!(
            (len - 100.0).abs() < 0.1 && (u - 40.0).abs() < 0.1,
            "{len} {u}"
        );
        // The order of the branches and their direction do not matter.
        let t = q.trace.unwrap();
        let b = t.branches();
        let back: Vec<_> = b[1].iter().rev().copied().collect();
        let mut q2 = q;
        q2.trace = Trace::branched(&[&back[..], b[0]]);
        let r2 = Rupture::from_quake(&q2);
        for s in sites() {
            let (d1, d2) = (r.distances(s), r2.distances(s));
            assert!((d1.rrup - d2.rrup).abs() < 1e-6 && (d1.rx - d2.rx).abs() < 1e-6);
            assert!((at(&r, s) - at(&r2, s)).abs() < 1e-6, "{s:?}");
        }
        assert!((r.strike - 90.0).abs() < 20.0, "{}", r.strike);
        assert!((r.strike - r2.strike).abs() < 1e-6);
    }

    /// Branches that cross: no gap, the rupture turns at the crossing.
    #[test]
    fn crossing_branches() {
        let mk = |t: &[[f64; 2]]| Branch {
            trace: t.to_vec(),
            first: 0,
            length: 0.0,
            entry_u: 0.0,
            entry_km: 0.0,
        };
        let (a, b) = (
            mk(&[[0.0, 0.0], [10.0, 0.0]]),
            mk(&[[4.0, -5.0], [4.0, 5.0]]),
        );
        assert_eq!(a.link(&b), (4.0, 5.0, 0.0));
        // Parallel, 3 km apart.
        let c = mk(&[[2.0, 3.0], [8.0, 3.0]]);
        assert!((a.link(&c).2 - 3.0).abs() < 1e-12);
    }
}
