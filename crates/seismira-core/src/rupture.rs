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
//! when the common origin is at the start of the trace. Multiple-trace
//! (disconnected) rupture is not implemented: the trace is single and
//! continuous.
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
    /// Points of the top edge trace (local km), number of segments + 1.
    trace: Vec<[f64; 2]>,
    /// Hypocentre: along the trace (km, from the start of the trace) and along
    /// dip (km).
    hypo_u: f64,
    hypo_v: f64,
    /// Directivity (CY14 ΔDPP); only added in a computation context
    /// ([`Rupture::with_directivity`]), otherwise ΔDPP = 0.
    directivity: Option<Box<crate::directivity::Directivity>>,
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
            trace: vec![a, b],
            hypo_u: hu,
            hypo_v: hv,
            segments: vec![f],
            directivity: None,
        }
    }

    fn from_trace(q: &Quake, t: &crate::quake::Trace) -> Self {
        let pts: Vec<[f64; 2]> = t
            .points()
            .iter()
            .map(|&ll| local(q.epicenter, ll))
            .collect();
        let n = pts.len() - 1;
        let lens: Vec<f64> = (0..n)
            .map(|i| (pts[i + 1][0] - pts[i][0]).hypot(pts[i + 1][1] - pts[i][1]))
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
                let (a, b) = (pts[i], pts[i + 1]);
                let strike = (b[0] - a[0])
                    .atan2(b[1] - a[1])
                    .to_degrees()
                    .rem_euclid(360.0);
                Fault::plane(q, strike, dips[i], lens[i], width, ztor, a, [0.0, 0.0])
            })
            .collect();
        // Length-weighted circular mean strike.
        let (se, ce) = segments.iter().fold((0.0, 0.0), |(se, ce), f| {
            let a = f.strike.to_radians();
            (se + f.length * a.sin(), ce + f.length * a.cos())
        });
        let mut r = Self {
            epicenter: q.epicenter,
            fault: q.fault,
            strike: se.atan2(ce).to_degrees().rem_euclid(360.0),
            // The widths are equal: width-weighted = arithmetic mean.
            dip: dips.iter().sum::<f64>() / n as f64,
            length,
            width,
            ztor,
            trace: pts,
            hypo_u: 0.0,
            hypo_v: ((q.depth_km - ztor) / sin_q).clamp(0.0, width),
            segments,
            directivity: None,
        };
        // Hypocentre along the trace: GC2 U coordinate of the epicentre (moved
        // to the end if it is beyond the trace).
        r.hypo_u = r.gc2([0.0, 0.0]).1.clamp(0.0, length);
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

    /// Position of the hypocentre along the trace (km, from the start of the
    /// trace) and along dip (km).
    pub fn hypocenter_plane(&self) -> (f64, f64) {
        (self.hypo_u, self.hypo_v)
    }

    /// GC2 (T, U) coordinates for a local horizontal position (Spudich & Chiou
    /// 2015, Eqs. 1–10). T is positive in the dip direction (hanging wall), U
    /// runs along the trace from its start.
    pub fn gc2(&self, y: [f64; 2]) -> (f64, f64) {
        let (mut sw, mut swt, mut swu, mut s) = (0.0, 0.0, 0.0, 0.0);
        for k in 0..self.trace.len() - 1 {
            let (p, q) = (self.trace[k], self.trace[k + 1]);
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
            s += l;
        }
        (swt / sw, swu / sw)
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
    /// trace).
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
        let s: f64 = self.segments[..i].iter().map(|f| f.length).sum();
        PeakPath {
            rupture_km: (s + c.cu - self.hypo_u).hypot(c.cv - self.hypo_v),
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

    /// Top edge trace (longitude, latitude).
    pub fn trace_lonlat(&self) -> Vec<(f64, f64)> {
        self.trace
            .iter()
            .map(|&p| self.segments[0].local_to_lonlat(p))
            .collect()
    }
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
        let tr = r.trace_lonlat();
        assert!(geo::distance_azimuth(tr[2], p2).0 < 0.01);
    }
}
