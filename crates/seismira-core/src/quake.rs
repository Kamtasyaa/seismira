//! Earthquake definition and input validity rules (CLAUDE.md Section 6).
//!
//! The ranges come from the published validity ranges of the ground motion
//! models: CY14 in shallow crust (Phase 3), Parker et al. (2020) in subduction
//! (Phase 5, [`crate::gmpe::psbah20`]). The LOWER depth limits of the settings
//! (interface 5 km, intraslab 30 km) are approximate values that come from
//! classification, not from the model (docs/arayuz.md, validity rules). No
//! silent extrapolation: out-of-range input is blocked or explicitly warned
//! about.

/// Tectonic setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    /// Shallow crust (active tectonic region).
    ShallowCrust,
    /// Subduction interface.
    Interface,
    /// Intraslab (inside the subducting slab).
    Intraslab,
}

/// Fault type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultType {
    StrikeSlip,
    Normal,
    Reverse,
}

impl FaultType {
    /// Default (dip, rake), degrees. Dip: Kaklamanos, Boore, Thompson &
    /// Campbell (2010, version 1.1 2011), USGS Open-File Report 2010-1296,
    /// Table 2 "Estimation of dip angle from style of faulting" (recommendation
    /// of Kaklamanos et al. 2011, Earthquake Spectra 27(4),
    /// doi:10.1193/1.3650372): strike-slip 90°, reverse 40°, normal 50°
    /// (verified 2026-11-24; normal used to be 55°). Rake: pure mechanism (0°,
    /// +90°, −90°; convention).
    pub fn default_dip_rake(self) -> (f64, f64) {
        match self {
            FaultType::StrikeSlip => (90.0, 0.0),
            FaultType::Normal => (50.0, -90.0),
            FaultType::Reverse => (40.0, 90.0),
        }
    }

    /// Fault type from the rake (degrees). Definition of the fault type flags
    /// in Chiou & Youngs (2014): reverse (F_RV) 30° ≤ λ ≤ 150°, normal (F_NM)
    /// −120° ≤ λ ≤ −60°, the rest strike-slip. Bounds inclusive. Confirmed with
    /// two independent implementations (2026-11-15): OpenQuake hazardlib
    /// `chiou_youngs_2014` and wltcwpf/GMPE `cy_2014_nga.R`; the paper's text
    /// was not seen. The interface selects the fault type from this when the
    /// rake changes, so the type used in the computation never contradicts the
    /// angle entered.
    pub fn from_rake(rake: f64) -> FaultType {
        if (30.0..=150.0).contains(&rake) {
            FaultType::Reverse
        } else if (-120.0..=-60.0).contains(&rake) {
            FaultType::Normal
        } else {
            FaultType::StrikeSlip
        }
    }
}

/// Maximum number of points in a fault trace (31 segments). The most segmented
/// rupture in the NGA-West2 database has 12 segments (PEER 2013/03 App. D), but
/// USGS ShakeMap traces are more detailed (2023 Pazarcık: 16 points); a margin
/// was left.
pub const MAX_TRACE_POINTS: usize = 32;

/// Top edge trace (surface projection) of a multi-segment rupture: every
/// straight line between consecutive points is a segment ([`crate::rupture`]).
/// It may consist of several branches (separate lines, e.g. a splay fault next
/// to the main fault); segments are numbered through all branches in order.
/// The order of the points determines the strike (Aki & Richards: the fault
/// dips to the right when looking along strike). Fixed size so that `Quake`
/// stays copyable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trace {
    n: usize,
    points: [(f64, f64); MAX_TRACE_POINTS],
    /// Bit `i`: point `i` starts a new branch (never set for point 0).
    starts: u32,
    /// Segment-specific dip (degrees); `None`: the common dip of the
    /// earthquake.
    dips: [Option<f64>; MAX_TRACE_POINTS - 1],
}

impl Trace {
    /// Trace from points (at least 2, at most [`MAX_TRACE_POINTS`]); otherwise
    /// `None`.
    pub fn new(points: &[(f64, f64)]) -> Option<Self> {
        Self::branched(&[points])
    }

    /// Trace of several branches, each with at least 2 points and at most
    /// [`MAX_TRACE_POINTS`] points in total; otherwise `None`.
    pub fn branched<P: AsRef<[(f64, f64)]>>(branches: &[P]) -> Option<Self> {
        let n: usize = branches.iter().map(|b| b.as_ref().len()).sum();
        if branches.is_empty()
            || n > MAX_TRACE_POINTS
            || branches.iter().any(|b| b.as_ref().len() < 2)
        {
            return None;
        }
        let mut t = Self {
            n: 0,
            points: [(0.0, 0.0); MAX_TRACE_POINTS],
            starts: 0,
            dips: [None; MAX_TRACE_POINTS - 1],
        };
        for b in branches {
            let b = b.as_ref();
            if t.n > 0 {
                t.starts |= 1 << t.n;
            }
            t.points[t.n..t.n + b.len()].copy_from_slice(b);
            t.n += b.len();
        }
        Some(t)
    }

    /// The branches in order, each as its points.
    pub fn branches(&self) -> Vec<&[(f64, f64)]> {
        let mut out = Vec::new();
        let mut a = 0;
        for i in 1..=self.n {
            if i == self.n || self.starts >> i & 1 == 1 {
                out.push(&self.points[a..i]);
                a = i;
            }
        }
        out
    }

    /// Number of points still free for a new branch.
    pub fn free_points(&self) -> usize {
        MAX_TRACE_POINTS - self.n
    }

    /// The trace with one more branch; the segment dips are kept. `None` if it
    /// does not fit.
    pub fn with_branch(&self, points: &[(f64, f64)]) -> Option<Self> {
        let mut b = self.branches();
        b.push(points);
        let mut t = Self::branched(&b)?;
        t.dips = self.dips;
        Some(t)
    }

    /// The trace without branch `k`; the dips of the other segments are kept.
    /// `None` if nothing remains.
    pub fn without_branch(&self, k: usize) -> Option<Self> {
        let mut b = self.branches();
        if k >= b.len() {
            return Some(*self);
        }
        let first: usize = b[..k].iter().map(|b| b.len() - 1).sum();
        let removed = b.remove(k).len() - 1;
        let mut t = Self::branched(&b)?;
        for i in 0..t.segments() {
            t.dips[i] = self.dips[if i < first { i } else { i + removed }];
        }
        Some(t)
    }

    pub fn segments(&self) -> usize {
        self.n - 1 - self.starts.count_ones() as usize
    }

    /// Own dip of the `i`-th segment (the common dip is used if there is none).
    pub fn segment_dip(&self, i: usize) -> Option<f64> {
        self.dips.get(i).copied().flatten()
    }

    pub fn set_segment_dip(&mut self, i: usize, dip: Option<f64>) {
        if i < self.segments() {
            self.dips[i] = dip;
        }
    }
}

/// Earthquake defined by the user.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quake {
    /// Epicentre (longitude, latitude), degrees.
    pub epicenter: (f64, f64),
    /// Moment magnitude.
    pub mw: f64,
    /// Hypocentre depth (km).
    pub depth_km: f64,
    pub setting: Setting,
    pub fault: FaultType,
    /// Strike, 0–360°.
    pub strike: f64,
    /// Dip, 0–90°.
    pub dip: f64,
    /// Rake, −180–180°.
    pub rake: f64,
    /// Advanced: position of the hypocentre on the fault, along strike (0 =
    /// starting end of the strike, 1 = far end). Default 0.5.
    pub hypo_along: f64,
    /// Advanced: position of the hypocentre along dip (0 = top edge, 1 = bottom
    /// edge). Default 0.5. The Ztor ≥ 0 and seismogenic bottom constraints
    /// change it if necessary (see source.rs).
    pub hypo_down: f64,
    /// Advanced: manual rupture size [length, width] (km). `None`: automatic
    /// (WC94 area; TMG17 length and width for shallow crustal strike-slip,
    /// [`crate::source::Fault::from_quake`]). If the width does not fit the
    /// seismogenic bottom / interface limit it is clipped
    /// ([`Issue::RuptureWidthClamped`]).
    pub rupture_km: Option<[f64; 2]>,
    /// Multi-segment rupture trace; `None`: single plane (strike + size). If
    /// given, the length comes from the trace and the strike is the direction
    /// of each segment; `strike`, `hypo_along` and the length in `rupture_km`
    /// are not used (width: from `rupture_km` or automatic).
    pub trace: Option<Trace>,
    /// Ground motion model weights in shallow crust (logic tree,
    /// [`crate::gmpe::ngaw2::Weights`]). Default: the four NGA-West2 models
    /// equally. Not used for the interface and intraslab (single model).
    pub gmm_weights: crate::gmpe::ngaw2::Weights,
}

impl Quake {
    pub fn new(epicenter: (f64, f64)) -> Self {
        let fault = FaultType::StrikeSlip;
        let (dip, rake) = fault.default_dip_rake();
        Self {
            epicenter,
            mw: 7.0,
            depth_km: 10.0,
            setting: Setting::ShallowCrust,
            fault,
            strike: 0.0,
            dip,
            rake,
            hypo_along: 0.5,
            hypo_down: 0.5,
            rupture_km: None,
            trace: None,
            gmm_weights: Default::default(),
        }
    }
}

/// Table of Section 6 (see the module notes).
pub mod limits {
    use crate::gmpe::psbah20;

    /// Depth limit of the travel time table (km).
    pub const MAX_DEPTH: f64 = 700.0;

    pub const CRUST_MW: (f64, f64) = (4.0, 8.5);
    /// Upper limit for reverse and normal faults in shallow crust.
    pub const CRUST_MW_MAX_DIP_SLIP: f64 = 8.0;
    pub const CRUST_DEPTH: (f64, f64) = (0.0, 35.0);
    /// Interface: Parker et al. (2020) M 4.5–9.5, Zhyp ≤ 40 km.
    pub const INTERFACE_MW: (f64, f64) = psbah20::INTERFACE_MW;
    pub const INTERFACE_DEPTH: (f64, f64) = (5.0, psbah20::INTERFACE_ZHYP_MAX);
    /// Intraslab: Parker et al. (2020) M 4.5–8.5.
    pub const INTRASLAB_MW: (f64, f64) = psbah20::INTRASLAB_MW;
    /// Intraslab: starts at 30 km. Beyond the model limit (200 km) it is
    /// allowed up to the limit of the travel time table, with the
    /// [`super::Issue::DeepFocus`] warning: waves are shown, intensity is not
    /// computed.
    pub const INTRASLAB_DEPTH: (f64, f64) = (30.0, MAX_DEPTH);
    /// No ground motion model beyond this depth (Parker et al. 2020, intraslab
    /// Zhyp ≤ 200 km).
    pub const DEEP_FOCUS_FROM: f64 = psbah20::INTRASLAB_ZHYP_MAX;
    /// Input limit of the manual rupture size [length, width] (km). Not a
    /// scientific coefficient but a sanity limit that catches typos: the
    /// longest recorded rupture is 2004 Sumatra–Andaman (~1300–1500 km);
    /// interface width saturates at ~200 km
    /// ([`crate::source::INTERFACE_MAX_WIDTH_KM`]).
    pub const RUPTURE_MAX_KM: (f64, f64) = (1500.0, 250.0);
    /// If the epicentre is this far from the fault trace (Rjb, km) an
    /// information note appears (interface transparency; not a model limit, not
    /// based on a source).
    pub const EPICENTER_TRACE_NOTE_KM: f64 = 10.0;
    /// Warning for a manual area deviating from the WC94 area: standard
    /// deviation of Table 2A M–RA s = 0.24 (M units), b = 0.98 → 0.245 in log10
    /// A; 2.5σ = 0.61 → ×4.1.
    pub const RUPTURE_AREA_FACTOR: f64 = 4.1;
}

/// A validity issue. `Block` prevents the simulation, `Warn` is shown
/// explicitly but does not prevent it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Issue {
    /// Mw out of range for the setting / fault type.
    MwOutOfRange { min: f64, max: f64 },
    /// Depth out of range for the setting.
    DepthOutOfRange { min: f64, max: f64 },
    /// The subduction interface allows reverse faulting only.
    InterfaceNotReverse,
    /// Hypocentre deeper than the depth limit of the ground motion model
    /// ([`limits::DEEP_FOCUS_FROM`]): no intensity is computed, only waves are
    /// shown. Does not block, warns explicitly.
    DeepFocus { max: f64 },
    /// Dip outside 0–90° or not a number.
    BadGeometry,
    /// In shallow crust the top edge of the rupture (Ztor) is deeper than the
    /// ground motion model's limit: the model is not valid at any site (CY14,
    /// Ztor ≤ 20 km). Happens for small, deep earthquakes; the depth range
    /// (0–35 km) alone does not catch it because Ztor also depends on
    /// magnitude.
    ZtorOutOfRange { ztor: f64, max: f64 },
    /// With automatic size, the magnitude is above the data range of the
    /// rupture size relation ([`crate::source::auto_size_mw_max`]: WC94 7.9;
    /// TMG17 8.7 for crustal strike-slip, which cannot occur since the input
    /// limit is 8.5; also 7.9 on the interface and in the slab): the fault
    /// dimensions are an extrapolation. Does not block, warns explicitly.
    RuptureSizeExtrapolated { max: f64 },
    /// Manual rupture size out of range or not a number (length
    /// 1–[`limits::RUPTURE_MAX_KM`].0, width 1–[`limits::RUPTURE_MAX_KM`].1).
    RuptureSizeInvalid { max_l: f64, max_w: f64 },
    /// The manual width did not fit the seismogenic bottom / interface limit;
    /// it was clipped to this value. Does not block, warns explicitly.
    RuptureWidthClamped { width: f64 },
    /// The manual area differs from the WC94 area of the magnitude by more than
    /// a factor of [`limits::RUPTURE_AREA_FACTOR`] (~2.5σ). Does not block,
    /// warns explicitly.
    RuptureAreaUnusual { ratio: f64 },
    /// Shallow crustal earthquake inside a stable continent
    /// ([`crate::tectonic`]): the ground motion models are for active crust;
    /// the results are not representative in this region. Does not block, warns
    /// explicitly (docs/bilim.md 7.4).
    StableContinental,
    /// Invalid fault trace: a segment shorter than 1 km, total length above
    /// [`limits::RUPTURE_MAX_KM`].0, a point that is not a number, or a segment
    /// dip outside 1–90°. Blocks.
    TraceInvalid { max_l: f64 },
    /// The epicentre is farther than [`limits::EPICENTER_TRACE_NOTE_KM`] from
    /// the fault trace (Rjb, km): the rupture is assumed to start at the
    /// nearest point of the trace ([`crate::rupture`]).
    /// Information; does not block.
    EpicenterOffTrace { km: f64 },
}

impl Issue {
    pub fn blocks(self) -> bool {
        !matches!(
            self,
            Issue::DeepFocus { .. }
                | Issue::RuptureSizeExtrapolated { .. }
                | Issue::RuptureWidthClamped { .. }
                | Issue::RuptureAreaUnusual { .. }
                | Issue::StableContinental
                | Issue::EpicenterOffTrace { .. }
        )
    }
}

/// Checks the input against the rules of Section 6.
pub fn validate(q: &Quake) -> Vec<Issue> {
    use limits::*;
    let mut out = Vec::new();
    let (mw_range, depth_range) = match q.setting {
        Setting::ShallowCrust => {
            let max = if q.fault == FaultType::StrikeSlip {
                CRUST_MW.1
            } else {
                CRUST_MW_MAX_DIP_SLIP
            };
            ((CRUST_MW.0, max), CRUST_DEPTH)
        }
        Setting::Interface => (INTERFACE_MW, INTERFACE_DEPTH),
        Setting::Intraslab => (INTRASLAB_MW, INTRASLAB_DEPTH),
    };
    if !(mw_range.0..=mw_range.1).contains(&q.mw) {
        out.push(Issue::MwOutOfRange {
            min: mw_range.0,
            max: mw_range.1,
        });
    }
    if !(depth_range.0..=depth_range.1).contains(&q.depth_km) {
        out.push(Issue::DepthOutOfRange {
            min: depth_range.0,
            max: depth_range.1,
        });
    }
    if q.setting == Setting::Interface && q.fault != FaultType::Reverse {
        out.push(Issue::InterfaceNotReverse);
    }
    if q.depth_km > DEEP_FOCUS_FROM && q.depth_km <= MAX_DEPTH {
        out.push(Issue::DeepFocus {
            max: DEEP_FOCUS_FROM,
        });
    }
    let finite = [
        q.mw,
        q.depth_km,
        q.strike,
        q.dip,
        q.rake,
        q.epicenter.0,
        q.epicenter.1,
    ]
    .iter()
    .all(|v| v.is_finite());
    if !finite || !(0.0..=90.0).contains(&q.dip) || !(-90.0..=90.0).contains(&q.epicenter.1) {
        out.push(Issue::BadGeometry);
    } else if let Some([l, w]) = q.rupture_km
        && !(l.is_finite()
            && w.is_finite()
            && (1.0..=RUPTURE_MAX_KM.0).contains(&l)
            && (1.0..=RUPTURE_MAX_KM.1).contains(&w))
    {
        out.push(Issue::RuptureSizeInvalid {
            max_l: RUPTURE_MAX_KM.0,
            max_w: RUPTURE_MAX_KM.1,
        });
    } else if q.trace.is_some_and(|t| !trace_valid(&t)) {
        out.push(Issue::TraceInvalid {
            max_l: RUPTURE_MAX_KM.0,
        });
    } else {
        if q.rupture_km.is_some() || q.trace.is_some() {
            // Manual size or drawn trace: was the width clipped, is the area
            // usual for the magnitude (the trace length is the user's).
            let r = crate::rupture::Rupture::from_quake(q);
            if let Some([_, w]) = q.rupture_km
                && r.width < w - 1e-6
            {
                out.push(Issue::RuptureWidthClamped { width: r.width });
            }
            let l = match (q.trace, q.rupture_km) {
                (None, Some([l, _])) => l,
                _ => r.length,
            };
            if q.trace.is_some() {
                let km = r.distances(q.epicenter).rjb;
                if km > EPICENTER_TRACE_NOTE_KM {
                    out.push(Issue::EpicenterOffTrace { km });
                }
            }
            let ratio = l * r.width / crate::source::area_wc94(q.mw);
            if !(1.0 / RUPTURE_AREA_FACTOR..=RUPTURE_AREA_FACTOR).contains(&ratio) {
                out.push(Issue::RuptureAreaUnusual { ratio });
            }
        }
        // Data range of the automatic size relation (all settings; bilim.md
        // 7.1: no silent extrapolation).
        let max = crate::source::auto_size_mw_max(q);
        if q.rupture_km.is_none() && q.trace.is_none() && q.mw > max {
            out.push(Issue::RuptureSizeExtrapolated { max });
        }
        if q.setting == Setting::ShallowCrust {
            crust_checks(q, &mut out);
        }
    }
    out
}

/// Fault trace: segments ≥ 1 km, total ≤ limit, points are numbers, dips 1–90°.
fn trace_valid(t: &Trace) -> bool {
    let branches = t.branches();
    let finite = branches
        .iter()
        .flat_map(|b| b.iter())
        .all(|p| p.0.is_finite() && p.1.is_finite() && (-90.0..=90.0).contains(&p.1));
    if !finite {
        return false;
    }
    let lens: Vec<f64> = branches
        .iter()
        .flat_map(|b| b.windows(2))
        .map(|w| crate::geo::distance_azimuth(w[0], w[1]).0)
        .collect();
    let dips_ok =
        (0..t.segments()).all(|i| t.segment_dip(i).is_none_or(|d| (1.0..=90.0).contains(&d)));
    lens.iter().all(|&l| l >= 1.0)
        && lens.iter().sum::<f64>() <= limits::RUPTURE_MAX_KM.0
        && dips_ok
}

/// Shallow crust: Ztor limit.
fn crust_checks(q: &Quake, out: &mut Vec<Issue>) {
    // If the source geometry can be built: is the top edge within the model
    // limit?
    let ztor = crate::rupture::Rupture::from_quake(q).ztor;
    let max = crate::gmpe::cy14::ZTOR_MAX_KM;
    if ztor > max {
        out.push(Issue::ZtorOutOfRange { ztor, max });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quake() -> Quake {
        Quake::new((29.0, 40.7))
    }

    #[test]
    fn manual_rupture_size() {
        let mut q = quake();
        q.mw = 7.6;
        // İzmit-like: 145 × 20 km (WC94 area ~3,950 km² → ratio 0.73).
        q.rupture_km = Some([145.0, 20.0]);
        assert!(validate(&q).is_empty(), "{:?}", validate(&q));
        let f = crate::source::Fault::from_quake(&q);
        assert_eq!((f.length, f.width), (145.0, 20.0));
        // Bottom at 20 km, vertical fault: a 30 km width is clipped, with a
        // warning.
        q.rupture_km = Some([145.0, 30.0]);
        let v = validate(&q);
        assert!(
            v.contains(&Issue::RuptureWidthClamped { width: 20.0 }),
            "{v:?}"
        );
        assert!(v.iter().all(|i| !i.blocks()));
        // Area too small: warning.
        q.rupture_km = Some([20.0, 10.0]);
        assert!(matches!(
            validate(&q)[..],
            [Issue::RuptureAreaUnusual { .. }]
        ));
        // Out of range: blocks.
        q.rupture_km = Some([0.0, 10.0]);
        assert!(validate(&q).iter().any(|i| i.blocks()));
        q.rupture_km = Some([f64::NAN, 10.0]);
        assert!(validate(&q).iter().any(|i| i.blocks()));
        // No WC94 extrapolation warning with a manual size.
        q.mw = 8.2;
        q.rupture_km = Some([400.0, 20.0]);
        assert!(
            !validate(&q)
                .iter()
                .any(|i| matches!(i, Issue::RuptureSizeExtrapolated { .. }))
        );
    }

    #[test]
    fn default_is_valid() {
        assert!(validate(&quake()).is_empty());
    }

    #[test]
    fn crustal_magnitude_limit_depends_on_fault_type() {
        let mut q = quake();
        q.mw = 8.3;
        // Strike-slip: allowed up to 8.5; the size relation (TMG17, Mw ≤ 8.7)
        // covers this range, no warning.
        assert!(validate(&q).is_empty(), "{:?}", validate(&q));
        q.mw = 8.5;
        assert!(validate(&q).is_empty(), "{:?}", validate(&q));
        q.mw = 8.3;
        // Reverse fault: 8.0 limit and the WC94 (7.9) extrapolation warning.
        let warn = Issue::RuptureSizeExtrapolated { max: 7.9 };
        assert!(!warn.blocks());
        q.fault = FaultType::Reverse;
        assert_eq!(
            validate(&q),
            vec![Issue::MwOutOfRange { min: 4.0, max: 8.0 }, warn]
        );
        q.mw = 7.9;
        assert!(validate(&q).is_empty());
    }

    #[test]
    fn depth_by_setting() {
        let mut q = quake();
        q.depth_km = 50.0;
        assert!(matches!(validate(&q)[0], Issue::DepthOutOfRange { .. }));
        q.setting = Setting::Intraslab;
        assert!(validate(&q).is_empty());
        q.depth_km = 200.0;
        assert!(validate(&q).is_empty(), "modelin sınırı dahil");
        q.depth_km = 450.0;
        let issues = validate(&q);
        assert_eq!(issues, vec![Issue::DeepFocus { max: 200.0 }]);
        assert!(!issues[0].blocks());
        q.depth_km = 701.0;
        assert!(validate(&q).iter().any(|i| i.blocks()));
    }

    #[test]
    fn interface_only_reverse_fault() {
        let mut q = quake();
        q.setting = Setting::Interface;
        q.mw = 7.9;
        q.depth_km = 25.0;
        assert_eq!(validate(&q), vec![Issue::InterfaceNotReverse]);
        q.fault = FaultType::Reverse;
        assert!(validate(&q).is_empty());
        // Parker et al. (2020): on the interface Zhyp ≤ 40 km, M ≤ 9.5.
        q.depth_km = 41.0;
        assert_eq!(
            validate(&q),
            vec![Issue::DepthOutOfRange {
                min: 5.0,
                max: 40.0
            }]
        );
        q.depth_km = 40.0;
        q.mw = 9.6;
        assert!(matches!(validate(&q)[..], [Issue::MwOutOfRange { max, .. }, _] if max == 9.5));
    }

    #[test]
    fn intraslab_magnitude_limit() {
        let mut q = quake();
        q.setting = Setting::Intraslab;
        q.depth_km = 60.0;
        q.mw = 7.9;
        assert!(validate(&q).is_empty());
        q.mw = 8.6;
        assert!(matches!(validate(&q)[..], [Issue::MwOutOfRange { max, .. }, _] if max == 8.5));
    }

    #[test]
    fn fault_trace_check() {
        let mut q = quake();
        q.mw = 7.8;
        let e = q.epicenter;
        let p1 = crate::geo::destination(e, 40.0, 150.0);
        let p2 = crate::geo::destination(p1, 60.0, 150.0);
        q.trace = Trace::new(&[e, p1, p2]);
        // Mw 7.8, 300 km trace: WC94 area ~6,400 km² / 300 → ~21 km, clipped at
        // the bottom (20 km); ratio ~0.94, usual. No extrapolation warning.
        assert!(validate(&q).is_empty(), "{:?}", validate(&q));
        // Segment too short: blocks.
        let p_close = crate::geo::destination(p1, 60.0, 0.5);
        q.trace = Trace::new(&[e, p1, p_close]);
        let issues = validate(&q);
        assert!(
            issues
                .iter()
                .any(|i| matches!(i, Issue::TraceInvalid { .. }) && i.blocks())
        );
        // Trace too long for the magnitude (user test 2026-11-25: Mw 7, 326
        // km): width 20 km, area 6,520 / 977 ≈ a factor of 6.7 → warning.
        q.mw = 7.0;
        let far = crate::geo::destination(e, 40.0, 326.0);
        q.trace = Trace::new(&[e, far]);
        assert!(
            validate(&q)
                .iter()
                .any(|i| matches!(i, Issue::RuptureAreaUnusual { .. }))
        );
        q.mw = 7.8;
        // Trace too short for the magnitude: unusual area warning.
        let short = crate::geo::destination(e, 40.0, 15.0);
        q.trace = Trace::new(&[e, short]);
        assert!(
            validate(&q)
                .iter()
                .any(|i| matches!(i, Issue::RuptureAreaUnusual { .. }))
        );
        // Invalid segment dip.
        let mut t = Trace::new(&[e, p1, p2]).unwrap();
        t.set_segment_dip(0, Some(95.0));
        q.trace = Some(t);
        assert!(validate(&q).iter().any(|i| i.blocks()));
    }

    /// The WC94 extrapolation warning of the automatic size also appears on the
    /// interface and in the slab (previously only in the crust); not with a
    /// manual size.
    #[test]
    fn subduction_size_extrapolation_warning() {
        let warn = Issue::RuptureSizeExtrapolated { max: 7.9 };
        for (setting, fault, depth) in [
            (Setting::Interface, FaultType::Reverse, 25.0),
            (Setting::Intraslab, FaultType::Normal, 60.0),
        ] {
            let mut q = quake();
            q.setting = setting;
            q.fault = fault;
            q.depth_km = depth;
            q.mw = 8.2;
            assert_eq!(validate(&q), vec![warn], "{setting:?}");
            q.rupture_km = Some([300.0, 60.0]);
            assert!(!validate(&q).contains(&warn), "{setting:?}");
        }
    }

    #[test]
    fn fault_type_from_rake() {
        use FaultType::*;
        for (rake, want) in [
            (0.0, StrikeSlip),
            (180.0, StrikeSlip),
            (-180.0, StrikeSlip),
            (29.9, StrikeSlip),
            (30.0, Reverse),
            (90.0, Reverse),
            (150.0, Reverse),
            (150.1, StrikeSlip),
            (-59.9, StrikeSlip),
            (-60.0, Normal),
            (-90.0, Normal),
            (-120.0, Normal),
            (-120.1, StrikeSlip),
        ] {
            assert_eq!(FaultType::from_rake(rake), want, "{rake}");
        }
        // The default angles map back to their own types.
        for f in [StrikeSlip, Normal, Reverse] {
            assert_eq!(FaultType::from_rake(f.default_dip_rake().1), f);
        }
    }

    #[test]
    fn deep_and_small_crustal_earthquake_is_blocked() {
        // Mw 5, 30 km: the depth is in range but the top edge is at ~28 km →
        // outside CY14.
        let mut q = quake();
        q.mw = 5.0;
        q.depth_km = 30.0;
        let issues = validate(&q);
        assert!(
            matches!(issues[..], [Issue::ZtorOutOfRange { ztor, max }] if ztor > max),
            "{issues:?}"
        );
        assert!(issues[0].blocks());
        // Large earthquake at the same depth: the plane extends upwards, no
        // problem.
        q.mw = 7.0;
        assert!(validate(&q).is_empty());
        // If validation passes, the model gives a result at the epicentre (no
        // silent gap).
        for (mw, depth) in [(4.0, 20.0), (5.0, 21.0), (6.0, 25.0), (6.5, 35.0)] {
            q.mw = mw;
            q.depth_km = depth;
            if validate(&q).is_empty() {
                let f = crate::source::Fault::from_quake(&q);
                assert!(f.ztor <= crate::gmpe::cy14::ZTOR_MAX_KM, "{mw} {depth}");
            }
        }
        // There is no such check in the slab (Parker et al. do not use Ztor).
        q.mw = 5.0;
        q.depth_km = 60.0;
        q.setting = Setting::Intraslab;
        assert!(validate(&q).is_empty());
    }

    #[test]
    fn invalid_number_is_blocked() {
        let mut q = quake();
        q.mw = f64::NAN;
        assert!(validate(&q).iter().any(|i| i.blocks()));
    }

    /// Branched trace: segment numbering, limits, adding and removing a branch
    /// with the dips of the other segments kept.
    #[test]
    fn trace_branches() {
        let a = [(37.0, 37.0), (37.5, 37.5), (38.0, 37.8)];
        let b = [(37.1, 37.3), (37.2, 37.4)];
        let mut t = Trace::new(&a).unwrap();
        assert_eq!((t.segments(), t.branches().len()), (2, 1));
        t.set_segment_dip(1, Some(70.0));
        let two = t.with_branch(&b).unwrap();
        assert_eq!((two.segments(), two.branches().len()), (3, 2));
        assert_eq!(two.branches(), [&a[..], &b[..]]);
        assert_eq!(two.segment_dip(1), Some(70.0));
        assert_eq!(two.segment_dip(2), None);
        // Removing either branch; the dip moves with its segment.
        assert_eq!(two.without_branch(1), Some(t));
        let swapped = Trace::branched(&[&b[..], &a[..]]).unwrap();
        let mut swapped = swapped;
        swapped.set_segment_dip(2, Some(70.0));
        assert_eq!(swapped.without_branch(0), Some(t));
        assert_eq!(t.without_branch(0), None);
        // Limits: 2 points per branch, 32 in total.
        assert!(Trace::branched(&[&a[..], &b[..1]]).is_none());
        let long: Vec<_> = (0..30).map(|i| (30.0 + 0.1 * f64::from(i), 40.0)).collect();
        let full = Trace::new(&long).unwrap().with_branch(&b).unwrap();
        assert_eq!(full.free_points(), 0);
        assert!(full.with_branch(&b).is_none());
        // The gap between two branches is not a segment: no length limit on it.
        let mut q = Quake::new((37.0, 37.0));
        q.mw = 7.6;
        q.trace = Some(two);
        assert!(validate(&q).iter().all(|i| !i.blocks()));
    }
}
