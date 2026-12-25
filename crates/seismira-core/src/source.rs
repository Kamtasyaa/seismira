//! Finite fault source: dimensions, placement of the plane and distance
//! measures (CLAUDE.md Section 7.1).
//!
//! The fault is a single rectangular plane. Convention (Aki & Richards):
//! looking along strike the fault dips to the RIGHT; the hanging wall is on the
//! dip side.
//!
//! Distance measures follow the NGA-West2 definitions (Ancheta et al. 2014,
//! Earthquake Spectra 30(3)): Rrup (shortest 3D distance to the plane), Rjb
//! (shortest horizontal distance to the surface projection), Rx (horizontal
//! distance perpendicular to the top edge trace, positive on the hanging wall
//! side), Ztor (depth of the top edge).
//!
//! The site is moved to a local plane around the epicentre with geodesic
//! distance and azimuth (azimuthal equidistant projection). Distance and
//! azimuth to the epicentre are exact; the scale error in the perpendicular
//! direction is ≈ (d/R)²/6: 0.04% at CY14's 300 km limit, 0.4% (~4 km) at the
//! 1000 km limit of Parker et al. (2020). Its effect on intensity is negligible
//! at that distance (2026-11-20).

use crate::geo;
use crate::quake::{FaultType, Quake, Setting};

/// Depth of the seismogenic bottom in shallow crust (km). ASSUMPTION: CLAUDE.md
/// says "~15–25 km (verify)"; a middle value for active crust was chosen. If
/// the hypocentre is deeper, the bottom moves down far enough to include it.
pub const SEISMOGENIC_BOTTOM_KM: f64 = 20.0;

/// Seismogenic lower limit of the subduction interface (km): mean depth of the
/// slab surface where interface earthquakes are deepest, "Z_BC". Source:
/// Contreras et al., PEER Report 2020/02 (NGA-Sub database), Section 4.4, pp.
/// 65–66 (based on Hayes et al. 2012; Tichelaar & Ruff 1993): "50 km in ALK and
/// CAM, 55 km in JPN and SAM". The lower, region-independent value was chosen
/// (55 km would increase the width by ~10%). The interface fault cannot exceed
/// this depth: in a great earthquake the width saturates and the length grows
/// with the area preserved (like [`SEISMOGENIC_BOTTOM_KM`] in the crust).
pub const INTERFACE_BOTTOM_KM: f64 = 50.0;

/// Upper limit of the rupture width of an interface earthquake (km). Source:
/// Allen & Hayes (2017), BSSA 107(3), 1240–1253, doi:10.1785/0120160255,
/// ABSTRACT (USGS Publications Warehouse 70189636; full text is closed access,
/// not seen): "the down-dip rupture width for interface earthquakes saturates
/// near 200 km (196 km on average)", for about Mw > 8.6. On very gently dipping
/// interfaces (dip < ~15°) the [`INTERFACE_BOTTOM_KM`] limit would give a wider
/// fault than this.
pub const INTERFACE_MAX_WIDTH_KM: f64 = 196.0;

/// Fault area (km²), inverse of the "all slip types" M–RA relation M = 4.07 +
/// 0.98·log10(A) in Wells & Coppersmith (1994, BSSA 84(4), 974-1002), Table 2A.
/// USGS nshmp-lib also computes the area from this inverse
/// (`RuptureScaling.lengthCa08`, M < 6.9 branch).
///
/// VERIFIED against the primary source (2026-11-15, paper p. 990, Table 2A, "M
/// = a + b·log(RA)", row "All"): 148 earthquakes, a = 4.07 (±0.06), b = 0.98
/// (±0.03), s = 0.24, r = 0.95, magnitude range 4.8–7.9, area range 2.2–5,184
/// km². For the region above the range see [`WC94_MW_MAX`].
pub fn area_wc94(mw: f64) -> f64 {
    10f64.powf((mw - 4.07) / 0.98)
}

/// Upper end of the data range of the [`area_wc94`] relation (Table 2A:
/// 4.8–7.9). Above it the area is an extrapolation (~10,200 km² at Mw 8.0,
/// twice the largest area in the data). Input validation warns about this
/// EXPLICITLY (it does not block). Shallow crustal strike-slip faults use
/// [`length_tmg17_ss`] instead of WC94 (2026-11-24): there WC94 + 20 km width
/// gave 512 km at Mw 8.0 and 1,657 km at 8.5. No warning below the lower limit
/// (4.8): at Mw 4.0 the area is ~0.9 km², the source is practically a point and
/// its effect on distances is under 1 km.
pub const WC94_MW_MAX: f64 = 7.9;

/// Rupture length of shallow crustal strike-slip faults (km): Thingbaijam, Mai
/// & Goda (2017), "New empirical earthquake source-scaling laws", BSSA 107(5),
/// 2225–2246, doi:10.1785/0120170017. Table 1, "Strike-slip" row: log10 L =
/// −2.943 + 0.681·Mw (σ = 0.151; general orthogonal regression, finite fault
/// models). VERIFIED against the primary source (2026-11-24, author's accepted
/// manuscript, Bristol: Table 1).
///
/// Data range Mw 5.38–8.70, L 6.0–580.0 km ([`TMG17_SS_MW`]). The length is a
/// regression independent of the width: it does not change when the width is
/// clipped at the seismogenic bottom (paper: for strike-slip, width growth is
/// "strongly inhibited" and L grows faster with magnitude than W). WC94 area +
/// saturated width gives ~1,650 km at Mw 8.5, this gives ~700 km.
///
/// Use (2026-11-24): for shallow crustal strike-slip, length = min(length from
/// the WC94 area, this). The width is as in the WC94 branch (√A, clipped at the
/// bottom). With a 20 km width the two lengths are equal at Mw ≈ 7.4; WC94
/// below (no change), TMG17 above. Why not TMG17 alone: in validation
/// (docs/dogrulama.md) TMG17 gave longer faults than observed around Mw ~7
/// (Kumamoto 67 km ↔ ~30–50; Düzce 83 km ↔ ~47) and increased the misfit, while
/// WC94 blows up by extrapolation above 7.9.
pub fn length_tmg17_ss(mw: f64) -> f64 {
    10f64.powf(-2.943 + 0.681 * mw)
}

/// Rupture width of shallow crustal strike-slip faults (km), same source, Table
/// 1: log10 W = −0.543 + 0.261·Mw (σ = 0.105; data W 6.5–50.0 km). NOT USED
/// when building the fault (the width comes from the WC94 branch; for Mw ≥ 7.4
/// both are clipped at the 20 km bottom); kept for comparison and tests.
pub fn width_tmg17_ss(mw: f64) -> f64 {
    10f64.powf(-0.543 + 0.261 * mw)
}

/// Data range (Mw) of [`length_tmg17_ss`] / [`width_tmg17_ss`], Table 1. The
/// input limit for crustal strike-slip (8.5) stays within it.
pub const TMG17_SS_MW: (f64, f64) = (5.38, 8.70);

/// Rupture length of the subduction interface (km): Thingbaijam, Mai & Goda
/// (2017), BSSA 107(5), 2225–2246, doi:10.1785/0120170017, Table 1,
/// "Subduction-interface" row: log10 L = −2.412 + 0.583·Mw (σ = 0.107; general
/// orthogonal regression). VERIFIED against the primary source (2026-11-25,
/// author's accepted manuscript, p. 68 Table 1). Data range Mw 6.68–9.19, L
/// 29.2–1420.0 km ([`TMG17_SI_MW`]).
///
/// Use (2026-11-25): on the interface, length = min(length from the WC94 area,
/// this), the same approach as [`length_tmg17_ss`] for strike-slip. Why: WC94
/// area + saturated width made the fault far too long at steep dips (dip 40°,
/// i.e. the crustal reverse fault default: width 50 / sin 40° ≈ 78 km, 2,791 km
/// at Mw 9.3; 2004 Sumatra Mw ~9.1 ~1,000–1,500 km). At shallow dips (Slab2,
/// ~10–20°) the WC94 length is usually shorter and does not change (Tōhoku-like
/// Mw 9, 14°: 547 km). TMG17 alone was not used: according to the paper the
/// relation fits Sumatra 2004 but is too long for Tōhoku (~350 km) (Mw 9.0: 684
/// km).
pub fn length_tmg17_si(mw: f64) -> f64 {
    10f64.powf(-2.412 + 0.583 * mw)
}

/// Data range (Mw) of [`length_tmg17_si`], Table 1.
pub const TMG17_SI_MW: (f64, f64) = (6.68, 9.19);

/// Rupture length and width of normal-faulting intraslab events (km):
/// Thingbaijam, Mai & Goda (2017), Table 1 "Normal-faulting": log10 L =
/// −1.722 + 0.485·Mw (σ 0.128), log10 W = −0.829 + 0.323·Mw (σ 0.128); data Mw
/// 5.86–8.39, L 9.0–262.5 km, W 6.0–112.5 km ([`TMG17_NS_MW`]). VERIFIED
/// against the primary source (2026-11-25, author's copy p. 68). The data
/// combine crustal, intraslab and outer-rise normal events (paper p. 23:
/// statistically consistent even when intraslab and outer-rise events are
/// removed).
///
/// Use (2026-11-25, user decision): only for intraslab + normal faulting, with
/// automatic size: W = min(√A_WC94, W_TMG17), L = min(A/W, L_TMG17). There is
/// no other width limit inside the slab; the WC94 square was 182 × 182 km at Mw
/// 8.5 and covered 0–117 km depth at a 40° dip (→ 251 × 82 km). Reverse /
/// strike-slip intraslab events stay with WC94 (not the data of this row).
pub fn length_tmg17_ns(mw: f64) -> f64 {
    10f64.powf(-1.722 + 0.485 * mw)
}

/// See [`length_tmg17_ns`].
pub fn width_tmg17_ns(mw: f64) -> f64 {
    10f64.powf(-0.829 + 0.323 * mw)
}

/// Data range (Mw) of [`length_tmg17_ns`] / [`width_tmg17_ns`], Table 1.
pub const TMG17_NS_MW: (f64, f64) = (5.86, 8.39);

/// Is it a normal-faulting intraslab event ([`length_tmg17_ns`] is used).
fn uses_tmg17_ns(q: &Quake) -> bool {
    q.setting == Setting::Intraslab && q.fault == FaultType::Normal
}

/// Is the automatic rupture length limited by TMG17 (shallow crustal
/// strike-slip only); otherwise only the WC94 area.
pub fn uses_tmg17_ss(q: &Quake) -> bool {
    q.setting == Setting::ShallowCrust && q.fault == FaultType::StrikeSlip
}

/// TMG17 upper limit of the automatic rupture length (km): [`length_tmg17_ss`]
/// for shallow crustal strike-slip, [`length_tmg17_si`] on the interface,
/// [`length_tmg17_ns`] for normal-faulting intraslab; none for the others.
pub fn tmg17_length_cap(q: &Quake) -> Option<f64> {
    if uses_tmg17_ss(q) {
        Some(length_tmg17_ss(q.mw))
    } else if q.setting == Setting::Interface {
        Some(length_tmg17_si(q.mw))
    } else if uses_tmg17_ns(q) {
        Some(length_tmg17_ns(q.mw))
    } else {
        None
    }
}

/// Upper end of the data range (Mw) of the automatic rupture size relation:
/// above it is extrapolation. For strike-slip the length at Mw > 7.9 always
/// comes from TMG17 (the WC94 length is longer after ~7.4)
/// ([`crate::quake::Issue::RuptureSizeExtrapolated`]). On the interface and in
/// the slab it is 7.9, because area and width come from WC94 (even though the
/// interface length is limited by TMG17).
pub fn auto_size_mw_max(q: &Quake) -> f64 {
    if uses_tmg17_ss(q) {
        TMG17_SS_MW.1
    } else {
        WC94_MW_MAX
    }
}

/// Mean rupture velocity (km/s) by fault type. Vera, Tilmann & Saul (2024), "A
/// decade of short-period earthquake rupture histories from multi-array
/// back-projection", JGR Solid Earth 129, e2023JB027260 (CC BY), Section 3.5.2:
/// all Mw ≥ 7.5 earthquakes of 2010–2022 (56); reverse fault mean 2.1 km/s (56%
/// of Vs; range 25–86%), normal 2.5 km/s (60%), strike-slip 2.7 km/s (78%; some
/// exceed Vs). Notes (paper): the values come from the horizontal projection
/// and are the "maximum average speed"; on dipping faults the horizontal
/// projection may underestimate the speed by up to ~15%. In small earthquakes
/// the fault is short, so the effect of the speed on timing is negligible.
///
/// The "≈ 0.8·Vs ≈ 2.8 km/s (verify)" in CLAUDE.md turned out to fit only
/// strike-slip faults; reverse faults are markedly slower (2026-11-20).
pub fn rupture_velocity_kms(fault: FaultType) -> f64 {
    match fault {
        FaultType::Reverse => 2.1,
        FaultType::Normal => 2.5,
        FaultType::StrikeSlip => 2.7,
    }
}

/// Fault point nearest the site (subfault timing, Section 7.3 "t_peak").
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PeakPath {
    /// Distance on the fault plane from the hypocentre to this point (km);
    /// rupture time = this / rupture velocity.
    pub rupture_km: f64,
    /// Depth of the point (km).
    pub depth_km: f64,
    /// Horizontal distance from the point's surface projection to the site
    /// (km).
    pub horiz_km: f64,
}

/// A placed fault plane. Local coordinates in km: x east, y north, z down;
/// origin at the epicentre (surface projection of the hypocentre).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fault {
    pub epicenter: (f64, f64),
    pub hypo_depth: f64,
    pub strike: f64,
    pub dip: f64,
    pub fault: FaultType,
    pub length: f64,
    pub width: f64,
    pub ztor: f64,
    /// Start point of the top edge along strike (local x, y).
    top_start: [f64; 2],
    /// Plane coordinates of the hypocentre (along strike, along dip; km).
    hypo_plane: [f64; 2],
}

/// Result of [`Fault::closest`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Closest {
    pub rrup: f64,
    pub cu: f64,
    pub cv: f64,
    pub depth_km: f64,
    pub horiz_km: f64,
}

/// Seismogenic bottom (km): 20 in the crust, 50 on the interface (hypocentre +
/// 1 if the hypocentre is deeper), no limit inside the slab.
pub(crate) fn bottom_km(q: &Quake) -> f64 {
    match q.setting {
        Setting::ShallowCrust => SEISMOGENIC_BOTTOM_KM.max(q.depth_km + 1.0),
        Setting::Interface => INTERFACE_BOTTOM_KM.max(q.depth_km + 1.0),
        // Intraslab: no width limit (ASSUMPTION; no source was found for a
        // limit tied to the slab thickness).
        Setting::Intraslab => f64::INFINITY,
    }
}

/// Largest width (km) of a plane with dip `dip` that fits above the bottom; on
/// the interface also the Allen & Hayes (2017) upper limit.
pub(crate) fn width_limit(q: &Quake, dip: f64) -> f64 {
    let sin_d = dip.clamp(1.0, 90.0).to_radians().sin();
    let w = bottom_km(q) / sin_d;
    match q.setting {
        Setting::Interface => w.min(INTERFACE_MAX_WIDTH_KM),
        _ => w,
    }
}

/// Upper width limit for the automatic size: `w_max`, and for normal-faulting
/// intraslab also the TMG17 width (a manual width is not clipped).
pub(crate) fn auto_width_cap(q: &Quake, w_max: f64) -> f64 {
    if uses_tmg17_ns(q) {
        w_max.min(width_tmg17_ns(q.mw))
    } else {
        w_max
    }
}

struct PlaneCoords {
    u: f64,
    w: f64,
    v: f64,
    n: f64,
    cu: f64,
    cv: f64,
}

/// Distance measures for a site (km).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Distances {
    pub rrup: f64,
    pub rjb: f64,
    pub rx: f64,
    /// Geodesic surface distance to the epicentre (km).
    pub repi: f64,
    /// Centred directivity parameter ΔDPP ([`crate::rupture`]; CY14 directivity
    /// term). 0: average directivity (if not computed or outside the effect
    /// distance).
    pub dpp: f64,
}

impl Fault {
    /// Builds the fault plane from the earthquake. The hypocentre's position on
    /// the plane is given by `Quake::hypo_along` and `hypo_down` (both centred
    /// by default); the plane cannot rise above the surface (Ztor ≥ 0) and
    /// cannot exceed the seismogenic bottom in the crust. Automatic size: WC94
    /// area, once the width saturates the length grows so that the area is
    /// preserved; for shallow crustal strike-slip and the interface the length
    /// is limited to the TMG17 length ([`tmg17_length_cap`]). If
    /// `Quake::rupture_km` is given, the dimensions come from it (the width may
    /// be clipped).
    pub fn from_quake(q: &Quake) -> Self {
        let dip = q.dip.clamp(1.0, 90.0);
        let sin_d = dip.to_radians().sin();
        let bottom = bottom_km(q);
        let w_max = width_limit(q, dip);
        let (length, width) = match q.rupture_km {
            // Manual size: the width is clipped to fit above the bottom, the
            // length is kept as is (area not preserved; whatever the user
            // gave).
            Some([l, w]) => (l, w.min(w_max)),
            None => {
                let area = area_wc94(q.mw);
                let width = area.sqrt().min(auto_width_cap(q, w_max));
                let length = area / width;
                // Crustal strike-slip and interface: if the WC94 length exceeds
                // TMG17, use TMG17 (area not preserved). Rationale:
                // [`length_tmg17_ss`], [`length_tmg17_si`].
                match tmg17_length_cap(q) {
                    Some(cap) => (length.min(cap), width),
                    None => (length, width),
                }
            }
        };
        let vertical = width * sin_d;
        // Hypocentre centred along dip; the plane is kept within [0, bottom].
        let down = q.hypo_down.clamp(0.0, 1.0);
        let along = q.hypo_along.clamp(0.0, 1.0);
        let ztor = (q.depth_km - down * vertical).clamp(0.0, (bottom - vertical).max(0.0));
        let down_dip_frac = if vertical > 0.0 {
            (q.depth_km - ztor) / vertical
        } else {
            0.0
        };
        // The hypocentre's horizontal position is the origin; the top edge lies
        // opposite to the dip direction, down_dip_frac·W·cos δ away
        // horizontally.
        let (s, d) = Self::axes(q.strike);
        let back = down_dip_frac * width * dip.to_radians().cos();
        let top_mid = [-d[0] * back, -d[1] * back];
        let top_start = [
            top_mid[0] - s[0] * length * along,
            top_mid[1] - s[1] * length * along,
        ];
        Self {
            epicenter: q.epicenter,
            hypo_depth: q.depth_km,
            strike: q.strike,
            dip,
            fault: q.fault,
            length,
            width,
            ztor,
            top_start,
            hypo_plane: [length * along, width * down_dip_frac],
        }
    }

    /// Builds the plane directly (for the segments of a multi-segment rupture,
    /// [`crate::rupture`]). `top_start`: start of the top edge (local km,
    /// origin at the epicentre); `hypo_plane`: coordinates of the hypocentre on
    /// this plane (not used for segments, rupture time is handled at the
    /// rupture level).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn plane(
        q: &Quake,
        strike: f64,
        dip: f64,
        length: f64,
        width: f64,
        ztor: f64,
        top_start: [f64; 2],
        hypo_plane: [f64; 2],
    ) -> Self {
        Self {
            epicenter: q.epicenter,
            hypo_depth: q.depth_km,
            strike,
            dip,
            fault: q.fault,
            length,
            width,
            ztor,
            top_start,
            hypo_plane,
        }
    }

    pub(crate) fn hypo_plane(&self) -> [f64; 2] {
        self.hypo_plane
    }

    /// Point of the plane nearest a site at a local horizontal position: Rrup,
    /// plane coordinates (along strike, along dip), depth, and horizontal
    /// distance from that point's surface projection to the site.
    pub(crate) fn closest(&self, p: [f64; 2]) -> Closest {
        let c = self.plane_coords(p);
        let (s, d) = Self::axes(self.strike);
        let (sin_d, cos_d) = (self.dip.to_radians().sin(), self.dip.to_radians().cos());
        let along_dip = c.cv * cos_d;
        let q = [
            self.top_start[0] + s[0] * c.cu + d[0] * along_dip,
            self.top_start[1] + s[1] * c.cu + d[1] * along_dip,
        ];
        Closest {
            rrup: ((c.u - c.cu).powi(2) + (c.v - c.cv).powi(2) + c.n * c.n).sqrt(),
            cu: c.cu,
            cv: c.cv,
            depth_km: self.ztor + c.cv * sin_d,
            horiz_km: (p[0] - q[0]).hypot(p[1] - q[1]),
        }
    }

    /// Horizontal unit vectors: strike direction and (horizontal) dip direction
    /// (x east, y north).
    pub(crate) fn axes(strike: f64) -> ([f64; 2], [f64; 2]) {
        let a = strike.to_radians();
        let s = [a.sin(), a.cos()];
        let d = [a.cos(), -a.sin()]; // 90° clockwise from strike
        (s, d)
    }

    /// Start point of the top edge along strike (local km).
    pub(crate) fn top_start(&self) -> [f64; 2] {
        self.top_start
    }

    /// The two ends of the top edge (longitude, latitude): surface trace /
    /// preview line.
    pub fn top_edge_lonlat(&self) -> [(f64, f64); 2] {
        let (s, _) = Self::axes(self.strike);
        let a = self.top_start;
        let b = [a[0] + s[0] * self.length, a[1] + s[1] * self.length];
        [self.local_to_lonlat(a), self.local_to_lonlat(b)]
    }

    /// Four corners of the surface projection (longitude, latitude).
    pub fn surface_outline_lonlat(&self) -> [(f64, f64); 4] {
        self.surface_outline_local()
            .map(|p| self.local_to_lonlat(p))
    }

    /// Four corners of the surface projection (local km).
    pub(crate) fn surface_outline_local(&self) -> [[f64; 2]; 4] {
        let (s, d) = Self::axes(self.strike);
        let h = self.width * self.dip.to_radians().cos();
        let a = self.top_start;
        let b = [a[0] + s[0] * self.length, a[1] + s[1] * self.length];
        let c = [b[0] + d[0] * h, b[1] + d[1] * h];
        let e = [a[0] + d[0] * h, a[1] + d[1] * h];
        [a, b, c, e]
    }

    pub(crate) fn local_to_lonlat(&self, p: [f64; 2]) -> (f64, f64) {
        let dist = (p[0] * p[0] + p[1] * p[1]).sqrt();
        let az = p[0].atan2(p[1]).to_degrees();
        geo::destination(self.epicenter, az, dist)
    }

    pub(crate) fn lonlat_to_local(&self, site: (f64, f64)) -> ([f64; 2], f64) {
        let (km, az) = geo::distance_azimuth(self.epicenter, site);
        let a = az.to_radians();
        ([km * a.sin(), km * a.cos()], km)
    }

    /// Plane coordinates of a surface point: (u along strike, w horizontal in
    /// the dip direction, v along dip in the plane, n normal) and the nearest
    /// point of the plane (cu, cv).
    fn plane_coords(&self, p: [f64; 2]) -> PlaneCoords {
        let (s, d) = Self::axes(self.strike);
        let (sin_d, cos_d) = (self.dip.to_radians().sin(), self.dip.to_radians().cos());
        let rel = [p[0] - self.top_start[0], p[1] - self.top_start[1]];
        let u = rel[0] * s[0] + rel[1] * s[1];
        let w = rel[0] * d[0] + rel[1] * d[1];
        // Fault plane coordinates: strike axis (u), dip axis (v, downwards in
        // the plane), normal. The site is on the surface: z = 0; top edge z =
        // Ztor.
        let dz = -self.ztor; // site – top edge (positive down)
        let v = w * cos_d + dz * sin_d;
        let n = -w * sin_d + dz * cos_d;
        PlaneCoords {
            u,
            w,
            v,
            n,
            cu: u.clamp(0.0, self.length),
            cv: v.clamp(0.0, self.width),
        }
    }

    /// Fault point nearest the site and the rupture path from the hypocentre to
    /// it.
    pub fn peak_path(&self, site: (f64, f64)) -> PeakPath {
        let (p, _) = self.lonlat_to_local(site);
        self.peak_path_local(p)
    }

    /// [`Fault::peak_path`] for a local horizontal position.
    pub fn peak_path_local(&self, p: [f64; 2]) -> PeakPath {
        let c = self.plane_coords(p);
        let (s, d) = Self::axes(self.strike);
        let (sin_d, cos_d) = (self.dip.to_radians().sin(), self.dip.to_radians().cos());
        // Surface projection (local) and depth of the nearest point.
        let along_dip = c.cv * cos_d;
        let q = [
            self.top_start[0] + s[0] * c.cu + d[0] * along_dip,
            self.top_start[1] + s[1] * c.cu + d[1] * along_dip,
        ];
        PeakPath {
            rupture_km: (c.cu - self.hypo_plane[0]).hypot(c.cv - self.hypo_plane[1]),
            depth_km: self.ztor + c.cv * sin_d,
            horiz_km: (p[0] - q[0]).hypot(p[1] - q[1]),
        }
    }

    /// Distances for a site at a local horizontal position.
    pub fn distances_local(&self, p: [f64; 2], repi: f64) -> Distances {
        let cos_d = self.dip.to_radians().cos();
        let PlaneCoords { u, w, v, n, cu, cv } = self.plane_coords(p);

        // Rx: horizontal distance perpendicular to the top edge trace, positive
        // in the dip direction.
        let rx = w;
        // Rjb: surface projection rectangle [0, L] × [0, W cos δ].
        let du = (-u).max(0.0).max(u - self.length);
        let dw = (-w).max(0.0).max(w - self.width * cos_d);
        let rjb = (du * du + dw * dw).sqrt();
        // Rrup: 3D point–rectangle.
        let rrup = ((u - cu).powi(2) + (v - cv).powi(2) + n * n).sqrt();
        Distances {
            rrup,
            rjb,
            rx,
            repi,
            dpp: 0.0,
        }
    }

    /// Rrup = `limit_km` equidistance curve (longitude, latitude) at `n`
    /// azimuths; closed (the last point repeats the first). Used to show the
    /// model validity limit on the map. Found on each azimuth by bisection
    /// outwards from the epicentre (outside the fault Rrup increases
    /// monotonically along the ray).
    pub fn rrup_contour(&self, limit_km: f64, n: usize) -> Vec<(f64, f64)> {
        (0..=n)
            .map(|i| {
                let az = 360.0 * i as f64 / n as f64;
                let dir = [az.to_radians().sin(), az.to_radians().cos()];
                let rrup = |r: f64| self.distances_local([dir[0] * r, dir[1] * r], r).rrup;
                let (mut lo, mut hi) = (0.0, limit_km + self.length + self.width);
                for _ in 0..40 {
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

    pub fn distances(&self, site: (f64, f64)) -> Distances {
        let (p, repi) = self.lonlat_to_local(site);
        self.distances_local(p, repi)
    }

    /// Distances and peak path together (a single geodesic conversion).
    pub fn distances_and_peak(&self, site: (f64, f64)) -> (Distances, PeakPath) {
        let (p, repi) = self.lonlat_to_local(site);
        (self.distances_local(p, repi), self.peak_path_local(p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quake(mw: f64, depth: f64, fault: FaultType, strike: f64) -> Quake {
        let mut q = Quake::new((30.0, 40.0));
        q.mw = mw;
        q.depth_km = depth;
        q.fault = fault;
        (q.dip, q.rake) = fault.default_dip_rake();
        q.strike = strike;
        q
    }

    /// Nearest point: at the epicentre, the top edge directly above the
    /// hypocentre (the rupture propagates from the hypocentre up to Ztor);
    /// beyond the end of the fault, the end point. Vertical strike-slip fault,
    /// strike 90° (east).
    #[test]
    fn peak_path_nearest_fault_point() {
        let f = Fault::from_quake(&quake(7.6, 10.0, FaultType::StrikeSlip, 90.0));
        let at = f.peak_path_local([0.0, 0.0]);
        assert!((at.rupture_km - (10.0 - f.ztor)).abs() < 1e-9, "{at:?}");
        assert!(at.horiz_km < 1e-9 && (at.depth_km - f.ztor).abs() < 1e-9);
        // To the east, 50 km beyond the end of the fault: the rupture travels
        // half the length (plus the depth difference); horizontal distance 50
        // km.
        let half = f.length / 2.0;
        let far = f.peak_path_local([half + 50.0, 0.0]);
        assert!((far.horiz_km - 50.0).abs() < 1e-6, "{far:?}");
        // Site on the surface: nearest point on the top edge (Ztor), hypocentre
        // at 10 km.
        let dv = 10.0 - f.ztor;
        assert!((far.rupture_km - half.hypot(dv)).abs() < 1e-6, "{far:?}");
        assert!((far.depth_km - f.ztor).abs() < 1e-9);
    }

    #[test]
    fn wc94_area() {
        // M = 4.07 + 0.98 log A → A = 100 km² for M 6.03.
        assert!((area_wc94(4.07 + 0.98 * 2.0) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn length_grows_once_width_saturates() {
        // Reverse fault (WC94): width limited by the bottom, area preserved.
        let mut q = quake(7.6, 15.0, FaultType::Reverse, 90.0);
        q.dip = 90.0;
        let f = Fault::from_quake(&q);
        assert!((f.width - SEISMOGENIC_BOTTOM_KM).abs() < 1e-9);
        assert!((f.length * f.width - area_wc94(7.6)).abs() < 1e-6);
        assert!(f.length > 100.0);
        assert!(f.ztor >= 0.0 && f.ztor + f.width <= SEISMOGENIC_BOTTOM_KM + 1e-9);
        // Square plane in a small earthquake, hypocentre centred along dip.
        let g = Fault::from_quake(&quake(5.0, 10.0, FaultType::Reverse, 0.0));
        assert!((g.length - g.width).abs() < 1e-9);
        let half_v = g.width / 2.0 * g.dip.to_radians().sin();
        assert!((g.ztor + half_v - 10.0).abs() < 1e-9);
    }

    /// Thingbaijam et al. (2017) Table 1, strike-slip: at Mw 8.0 log10 L =
    /// −2.943 + 5.448 = 2.505 → 319.9 km; log10 W = −0.543 + 2.088 = 1.545 →
    /// 35.08 km. Mw 7.0: L = 10^1.824 = 66.68 km.
    #[test]
    fn tmg17_strike_slip() {
        assert!((length_tmg17_ss(8.0) - 10f64.powf(2.505)).abs() < 1e-9);
        assert!((length_tmg17_ss(8.0) - 319.9).abs() < 0.1);
        assert!((width_tmg17_ss(8.0) - 35.08).abs() < 0.01);
        assert!((length_tmg17_ss(7.0) - 66.68).abs() < 0.01);
        // On the fault: vertical fault, width clipped at the bottom (20 km),
        // length TMG17 (WC94: 10,200 / 20 ≈ 512 km).
        let f = Fault::from_quake(&quake(8.0, 10.0, FaultType::StrikeSlip, 90.0));
        assert!((f.width - SEISMOGENIC_BOTTOM_KM).abs() < 1e-9, "{f:?}");
        assert!((f.length - length_tmg17_ss(8.0)).abs() < 1e-9, "{f:?}");
        // Mw 8.5: ~700 km (was ~1,657 km with WC94 + 20 km).
        let g = Fault::from_quake(&quake(8.5, 10.0, FaultType::StrikeSlip, 90.0));
        assert!((690.0..710.0).contains(&g.length), "{g:?}");
        // Below Mw 7.4 WC94 unchanged (area preserved): Mw 7.0 → 977 / 20 ≈ 49
        // km.
        let h = Fault::from_quake(&quake(7.0, 10.0, FaultType::StrikeSlip, 0.0));
        assert!((h.length * h.width - area_wc94(7.0)).abs() < 1e-6, "{h:?}");
        assert!(h.length < length_tmg17_ss(7.0), "{h:?}");
        // Crossover (20 km width): 1.0204·M − 5.454 = 0.681·M − 2.943 → M ≈
        // 7.40.
        for m in [7.35, 7.45] {
            let k = Fault::from_quake(&quake(m, 10.0, FaultType::StrikeSlip, 0.0));
            let wc = area_wc94(m) / k.width;
            assert_eq!(k.length < wc, m > 7.4, "{m}: {k:?} wc {wc}");
        }
        // Length increases monotonically with magnitude (no jump at the
        // crossover).
        let mut prev = 0.0;
        for i in 0..=40 {
            let m = 6.5 + 0.05 * f64::from(i);
            let l = Fault::from_quake(&quake(m, 10.0, FaultType::StrikeSlip, 0.0)).length;
            assert!(l > prev, "{m}: {l} ≤ {prev}");
            prev = l;
        }
        // Reverse faults stay with WC94.
        assert!(!uses_tmg17_ss(&quake(8.0, 10.0, FaultType::Reverse, 0.0)));
    }

    /// Similar to 2011 Tōhoku: Mw 9, dip 14°, hypocentre at 29 km. The width
    /// saturates: 50 / sin 14° ≈ 207 km, Allen & Hayes (2017) upper limit 196
    /// km; L = A / W ≈ 549 km (observed rupture ~450–500 × 200 km). Without the
    /// limit it came out square (~328 × 328 km). At a 25° dip the 50 km bottom
    /// limit governs. TMG17 Table 1 interface row by hand: Mw 9.0 → log10 L =
    /// −2.412 + 5.247 = 2.835 → 683.9 km; Mw 8.0 → 10^2.252 = 178.6 km.
    #[test]
    fn tmg17_interface() {
        assert!((length_tmg17_si(9.0) - 683.9).abs() < 0.1);
        assert!((length_tmg17_si(8.0) - 178.6).abs() < 0.1);
        let interface = |mw: f64, dip: f64| {
            let mut q = quake(mw, 25.0, FaultType::Reverse, 0.0);
            q.setting = Setting::Interface;
            q.dip = dip;
            Fault::from_quake(&q)
        };
        // Dip 40° (crustal reverse fault default), Mw 9.3: was 2,791 km.
        let f = interface(9.3, 40.0);
        assert!((f.length - length_tmg17_si(9.3)).abs() < 1e-9, "{f:?}");
        assert!((1000.0..1050.0).contains(&f.length), "{f:?}");
        // At a shallow dip WC94 is shorter and does not change (area
        // preserved).
        let g = interface(9.0, 14.0);
        assert!((g.length * g.width - area_wc94(9.0)).abs() < 1e-6, "{g:?}");
        assert!(g.length < length_tmg17_si(9.0));
        // Reverse-faulting intraslab is not limited.
        let mut q = quake(8.0, 60.0, FaultType::Reverse, 0.0);
        q.setting = Setting::Intraslab;
        assert!(tmg17_length_cap(&q).is_none());
    }

    /// TMG17 Table 1 normal fault row by hand: Mw 8.5 → log10 L = −1.722 +
    /// 4.1225 = 2.4005 → 251.5 km; log10 W = −0.829 + 2.7455 = 1.9165 → 82.5
    /// km.
    #[test]
    fn tmg17_intraslab_normal() {
        assert!((length_tmg17_ns(8.5) - 251.5).abs() < 0.1);
        assert!((width_tmg17_ns(8.5) - 82.5).abs() < 0.1);
        let slab = |mw: f64, fault: FaultType| {
            let mut q = quake(mw, 50.0, fault, 0.0);
            q.setting = Setting::Intraslab;
            q.dip = 40.0;
            q
        };
        // Mw 8.5, dip 40°: was a 182 × 182 km square (0–117 km).
        let f = Fault::from_quake(&slab(8.5, FaultType::Normal));
        assert!((f.width - width_tmg17_ns(8.5)).abs() < 1e-9, "{f:?}");
        assert!((f.length - length_tmg17_ns(8.5)).abs() < 1e-9, "{f:?}");
        assert!(f.ztor > 0.0, "{f:?}");
        // Reverse-faulting intraslab stays with the WC94 square.
        let g = Fault::from_quake(&slab(8.5, FaultType::Reverse));
        assert!((g.width - g.length).abs() < 1e-9, "{g:?}");
        // A manual width is not clipped to TMG17.
        let mut q = slab(8.5, FaultType::Normal);
        q.rupture_km = Some([200.0, 120.0]);
        assert!((Fault::from_quake(&q).width - 120.0).abs() < 1e-9);
    }

    #[test]
    fn interface_width_saturates() {
        let mut q = quake(9.0, 29.0, FaultType::Reverse, 193.0);
        q.setting = Setting::Interface;
        q.dip = 14.0;
        let f = Fault::from_quake(&q);
        assert!((f.width - INTERFACE_MAX_WIDTH_KM).abs() < 1e-9, "{f:?}");
        assert!((f.length * f.width - area_wc94(9.0)).abs() < 1e-6);
        assert!((540.0..560.0).contains(&f.length), "{f:?}");
        assert!(
            f.ztor >= 0.0
                && f.ztor + f.width * 14f64.to_radians().sin() <= INTERFACE_BOTTOM_KM + 1e-9
        );
        // On a steep interface the bottom limit governs: 50 / sin 25° ≈ 118 km.
        let mut steep = q;
        steep.dip = 25.0;
        let f = Fault::from_quake(&steep);
        let w_max = INTERFACE_BOTTOM_KM / 25f64.to_radians().sin();
        assert!((f.width - w_max).abs() < 1e-9, "{f:?}");
        // A small interface earthquake does not saturate (square).
        q.mw = 7.0;
        let f = Fault::from_quake(&q);
        assert!((f.width - f.length).abs() < 1e-9, "{f:?}");
    }

    #[test]
    fn hypocentre_position_shifts_fault() {
        // Strike 90° (east): hypo_along = 0 → the fault lies entirely to the
        // east.
        let mut q = quake(7.0, 10.0, FaultType::StrikeSlip, 90.0);
        q.hypo_along = 0.0;
        let f = Fault::from_quake(&q);
        let west = f.distances_local([-5.0, 0.0], 5.0);
        let east = f.distances_local([5.0, 0.0], 5.0);
        assert!((west.rjb - 5.0).abs() < 1e-9, "{west:?}");
        assert!(east.rjb.abs() < 1e-9, "{east:?}");
    }

    #[test]
    fn rrup_equidistance_curve() {
        let f = Fault::from_quake(&quake(7.6, 15.0, FaultType::StrikeSlip, 85.0));
        for p in f.rrup_contour(300.0, 36) {
            let d = f.distances(p);
            assert!((d.rrup - 300.0).abs() < 0.5, "{d:?}");
        }
    }

    #[test]
    fn ztor_never_above_surface() {
        let f = Fault::from_quake(&quake(7.0, 3.0, FaultType::Reverse, 0.0));
        assert_eq!(f.ztor, 0.0);
    }

    #[test]
    fn vertical_fault_distances() {
        // Strike 90° (east), vertical, surface rupture: the top edge is along y
        // = 0, x ∈ [-L/2, L/2].
        let mut q = quake(6.0, 2.0, FaultType::StrikeSlip, 90.0);
        q.depth_km = 2.0;
        let f = Fault::from_quake(&q);
        assert_eq!(f.ztor, 0.0);
        let half = f.length / 2.0;
        // 10 km north of the middle of the fault.
        let d = f.distances_local([0.0, 10.0], 10.0);
        assert!((d.rjb - 10.0).abs() < 1e-9 && (d.rrup - 10.0).abs() < 1e-9);
        // With strike 90° the dip direction is south; north is the footwall: Rx
        // < 0.
        assert!((d.rx + 10.0).abs() < 1e-9);
        // 5 km beyond the end, on the trace.
        let d = f.distances_local([half + 5.0, 0.0], half + 5.0);
        assert!((d.rjb - 5.0).abs() < 1e-9 && (d.rrup - 5.0).abs() < 1e-9);
    }

    #[test]
    fn dipping_fault_hanging_wall() {
        // Reverse fault, strike 0° (north), dipping 40° east; surface rupture.
        let mut q = quake(6.5, 0.0, FaultType::Reverse, 0.0);
        q.depth_km = 0.0;
        let f = Fault::from_quake(&q);
        assert_eq!(f.ztor, 0.0);
        let cos_d = 40f64.to_radians().cos();
        let tan_d = 40f64.to_radians().tan();
        // A site on the hanging wall, between the trace and the bottom edge of
        // the projection: Rjb = 0, Rx = x, Rrup = x·sin δ (distance
        // perpendicular to the plane).
        let x = 0.5 * f.width * cos_d;
        let d = f.distances_local([x, f.length / 2.0], x);
        assert!(d.rjb.abs() < 1e-9);
        assert!((d.rx - x).abs() < 1e-9);
        assert!((d.rrup - x * 40f64.to_radians().sin()).abs() < 1e-9);
        // 10 km west on the footwall: Rrup = Rjb = 10, Rx = −10.
        let d = f.distances_local([-10.0, f.length / 2.0], 10.0);
        assert!(
            (d.rjb - 10.0).abs() < 1e-9
                && (d.rrup - 10.0).abs() < 1e-9
                && (d.rx + 10.0).abs() < 1e-9
        );
        let _ = tan_d;
    }

    #[test]
    fn geodesic_and_local_consistent() {
        let q = quake(7.0, 10.0, FaultType::StrikeSlip, 45.0);
        let f = Fault::from_quake(&q);
        // The ends of the surface trace must map back to their own local
        // positions.
        let [a, _] = f.top_edge_lonlat();
        let d = f.distances(a);
        assert!(d.rjb < 1e-6, "{d:?}");
        assert!((d.rrup - f.ztor).abs() < 1e-6, "{d:?}");
    }
}
