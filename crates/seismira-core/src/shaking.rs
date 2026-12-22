//! Point-wise shaking computation: distance, ground motion, intensity and
//! arrival times per city/site for one earthquake (CLAUDE.md Sections 7.3, 7.4,
//! 7.6).
//!
//! Everything is computed once at the start of the simulation (Section 11); the
//! time-varying appearance (when a box shows up, etc.) is a pure function of
//! these values.

use crate::geo;
use crate::gmpe::psbah20::{self, EventType};
use crate::gmpe::{CrustRegion, Imt, LnMotion, ngaw2};
use crate::intensity::{self, Shindo};
use crate::quake::{Quake, Setting};
use crate::rupture::Rupture;
use crate::site::{REFERENCE_VS30, Site};
use crate::slab::{self, Slab2};
use crate::source::{self, Distances, PeakPath};
use crate::traveltime::{Phase, TravelTimes};

/// Result for one site.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SiteResult {
    pub dist: Distances,
    /// Site condition (from the Vs30 map, or the reference).
    pub site: Site,
    /// Vs30 used in the computation: clamped to the model's range
    /// ([`Gmm::vs30_range`]). If it differs from `site.vs30`, the interface
    /// says "clamped to the model limit" (Section 6: no silent extrapolation).
    pub vs30_used: f64,
    /// First P and first S arrival (s). `None` beyond the table limit (~100°).
    pub t_p: Option<f64>,
    pub t_s: Option<f64>,
    /// Ground motion and intensity if the model is valid; otherwise `None`
    /// ("outside the model").
    pub motion: Option<Motion>,
    /// Effect of the soil uncertainty on intensity (JMA units): half the change
    /// in instrumental intensity when Vs30 varies by ±1 log standard deviation
    /// of the map. `None` if the map has no SD or outside the model.
    ///
    /// It is NOT ADDED on top of the "likely range": CY14's σ is already
    /// enlarged for sites whose Vs30 was not measured ("inferred") (Eq. 13, σ3
    /// term); adding it would count the same uncertainty twice. Shown as
    /// information on the city card (docs/bilim.md 7.7).
    pub jma_vs30_effect: Option<f64>,
    /// Time for the displayed Shindo to rise by one class (s): at least
    /// [`RISE_STEP_S`]; if the physical peak time (t_peak,
    /// [`Scenario::physical_peak`]) is later, it is stretched so that the final
    /// value is reached exactly then.
    pub rise: f64,
    /// In a subduction earthquake the site is in the backarc (Slab2,
    /// [`Slab2::is_backarc`]). Parker et al. (2020) was developed for forearc
    /// sites only and has no backarc term (PEER 2020/03, 8.3.2); intensity is
    /// still computed but the interface says so. Stronger attenuation has been
    /// observed in the backarc in Japan; at the Tōhoku 2011 stations the
    /// difference is small but in the same direction (docs/dogrulama.md).
    pub backarc: bool,
}

/// SHORTEST time (s) for the displayed Shindo to rise by one class after the S
/// arrival. The box starts at 1 and climbs one class per step to the final
/// value. VISUAL lower limit (user request, 2026-11-14): near the hypocentre
/// the rise stays visible even though the physical peak is almost simultaneous
/// with the S arrival. At sites near the far end the step is stretched to match
/// t_peak (Phase 5).
pub const RISE_STEP_S: f64 = 0.4;

impl SiteResult {
    /// Shindo to display at time `t`: `None` if S has not arrived, outside the
    /// model, or if the final value is below 1.
    pub fn shindo_at(&self, t: f64) -> Option<Shindo> {
        let fin = self.motion?.shindo();
        let ts = self.t_s?;
        if t < ts || fin < Shindo::S1 {
            return None;
        }
        // Small tolerance: at `t_peak` (ts + n·step) floating-point error must
        // not round down to n − 1 (seen with the macOS libm, CI 2026-11-14).
        let step = ((t - ts) / self.rise + 1e-9).floor() as usize;
        let k = (Shindo::S1 as usize + step).min(fin as usize);
        Some(Shindo::ALL[k])
    }

    /// Moment when the displayed Shindo reaches its final value.
    pub fn t_peak(&self) -> Option<f64> {
        let fin = self.motion?.shindo();
        let steps = (fin as usize).saturating_sub(Shindo::S1 as usize);
        Some(self.t_s? + steps as f64 * self.rise)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    pub pga: LnMotion,
    pub pgv: LnMotion,
    /// JMA instrumental intensity (median) and its standard deviation
    /// (intensity units).
    pub jma: f64,
    pub jma_sigma: f64,
    /// MMI (median, 1–10; Worden et al. 2012) and its standard deviation.
    pub mmi: f64,
    pub mmi_sigma: f64,
}

impl Motion {
    pub fn shindo(&self) -> Shindo {
        Shindo::from_instrumental(self.jma)
    }

    /// "Likely range": ±1σ (Section 7.7).
    pub fn shindo_range(&self) -> (Shindo, Shindo) {
        (
            Shindo::from_instrumental(self.jma - self.jma_sigma),
            Shindo::from_instrumental(self.jma + self.jma_sigma),
        )
    }

    /// "Likely range" for MMI: ±1σ, within 1–10.
    pub fn mmi_range(&self) -> (f64, f64) {
        (
            (self.mmi - self.mmi_sigma).clamp(1.0, 10.0),
            (self.mmi + self.mmi_sigma).clamp(1.0, 10.0),
        )
    }
}

/// Ground motion model of an earthquake (Section 7.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gmm {
    /// Shallow crust: equally weighted average of the four NGA-West2 models
    /// (ASK14, BSSA14, CB14, CY14; [`ngaw2`]), with regional adjustments.
    Crust,
    /// Subduction interface and intraslab: Parker et al. (2020), global.
    Psbah20(EventType),
}

impl Gmm {
    /// Model suited to the earthquake; `None` if there is none (only waves are
    /// shown). In the slab, anything beyond the model's depth limit is outside
    /// the model (input validation warns about it with
    /// [`crate::quake::Issue::DeepFocus`]).
    pub fn for_quake(q: &Quake) -> Option<Gmm> {
        match q.setting {
            Setting::ShallowCrust => Some(Gmm::Crust),
            Setting::Interface => Some(Gmm::Psbah20(EventType::Interface)),
            Setting::Intraslab => (q.depth_km <= psbah20::INTRASLAB_ZHYP_MAX)
                .then_some(Gmm::Psbah20(EventType::Intraslab)),
        }
    }

    /// Distance limit of the model (km, Rrup); beyond it is "outside the
    /// model".
    pub fn max_rrup_km(self) -> f64 {
        match self {
            Gmm::Crust => ngaw2::MAX_RRUP_KM,
            Gmm::Psbah20(_) => psbah20::MAX_RRUP_KM,
        }
    }

    /// Vs30 validity range of the model (m/s); the map value is clamped to it.
    pub fn vs30_range(self) -> (f64, f64) {
        match self {
            Gmm::Crust => (ngaw2::VS30_MIN, ngaw2::VS30_MAX),
            Gmm::Psbah20(_) => (psbah20::VS30_MIN, psbah20::VS30_MAX),
        }
    }
}

/// Is there a ground motion model for this earthquake?
pub fn has_gmpe(q: &Quake) -> bool {
    Gmm::for_quake(q).is_some()
}

/// Spectrum periods (s): 0.02–6 s, 46 logarithmic points (up to TBDY T_L = 6 s;
/// the NGA-West2 and Parker et al. 2020 tables go up to 10 s).
pub const SPECTRUM_PERIODS: [f64; 46] = {
    let mut p = [0.0; 46];
    // 0.02 · 300^(k/45): a loop instead of a precomputed multiplier table, to
    // keep a constant expression (no powf in const fn): step ratio r =
    // 300^(1/45).
    let r = 1.135_134_018_185_281_4_f64;
    let mut k = 0;
    let mut v = 0.02;
    while k < 46 {
        p[k] = v;
        v *= r;
        k += 1;
    }
    p
};

/// Result of [`Scenario::spectrum`].
#[derive(Clone, Debug)]
pub struct SiteSpectrum {
    pub dist: Distances,
    /// Vs30 used in the computation (clamped to the model's range).
    pub vs30: f64,
    pub pga: Option<LnMotion>,
    /// (period s, ln SA).
    pub sa: Vec<(f64, Option<LnMotion>)>,
}

/// Computation context of an earthquake.
pub struct Scenario<'a> {
    pub quake: Quake,
    pub fault: Rupture,
    /// Ground motion model; if absent, only arrival times are computed.
    pub gmm: Option<Gmm>,
    /// For subduction, the Slab2 zone beneath the epicentre (if found).
    pub slab_zone: Option<usize>,
    /// Parker et al. (2020) region: from the zone ([`slab::parker_region`]);
    /// global if there is no zone.
    pub region: psbah20::Region,
    /// Region of the shallow crust models (country of the epicentre;
    /// [`Scenario::with_crust_region`]). Default: global.
    pub crust_region: CrustRegion,
    slab: Option<&'a Slab2>,
    tt: &'a TravelTimes,
}

impl<'a> Scenario<'a> {
    /// Without Slab2: global model for subduction, no backarc distinction.
    pub fn new(quake: Quake, tt: &'a TravelTimes) -> Self {
        Self::with_slab(quake, tt, None)
    }

    pub fn with_slab(quake: Quake, tt: &'a TravelTimes, slab: Option<&'a Slab2>) -> Self {
        let gmm = Gmm::for_quake(&quake);
        let (lon, lat) = quake.epicenter;
        let slab_zone = match gmm {
            Some(Gmm::Psbah20(_)) => slab
                .and_then(|m| m.locate(lon, lat, quake.depth_km, quake.setting))
                .map(|h| h.zone),
            _ => None,
        };
        let region = match (slab, slab_zone) {
            (Some(m), Some(z)) => slab::parker_region(m.code(z), lon, lat),
            _ => psbah20::Region::Global,
        };
        Self {
            fault: {
                // Directivity (CY14 ΔDPP): only in shallow crust and for Mw >
                // 5.5 (CY14 f_M = 0 below; the subduction model has no such
                // term).
                let r = Rupture::from_quake(&quake);
                if quake.setting == crate::quake::Setting::ShallowCrust && quake.mw > 5.5 {
                    r.with_directivity(quake.rake)
                } else {
                    r
                }
            },
            gmm,
            slab_zone,
            region,
            crust_region: CrustRegion::Global,
            slab,
            quake,
            tt,
        }
    }

    /// Sets the shallow crust region (e.g. [`CrustRegion::from_iso`] from the
    /// country code found by [`crate::region::country_near`]).
    pub fn with_crust_region(mut self, region: CrustRegion) -> Self {
        self.crust_region = region;
        self
    }

    /// Distance limit of the model (km); `None` if there is no model.
    pub fn max_rrup_km(&self) -> Option<f64> {
        self.gmm.map(Gmm::max_rrup_km)
    }

    /// Any ground motion measure (ln, g or cm/s) with the earthquake's model
    /// (average of the four NGA-West2 models in the crust, Parker et al. 2020
    /// for subduction; with their regions). For SA, a period not in the table
    /// is interpolated log-log ([`crate::gmpe`]). `None` if there is no model
    /// or the distance or an input is out of range. Component: RotD50.
    pub fn ln_motion(&self, imt: Imt, d: &Distances, vs30: f64) -> Option<LnMotion> {
        match self.gmm? {
            Gmm::Crust => ngaw2::predict(
                imt,
                &ngaw2::Input {
                    mw: self.quake.mw,
                    rrup: d.rrup,
                    rjb: d.rjb,
                    rx: d.rx,
                    ztor: self.fault.ztor,
                    zhyp: self.quake.depth_km,
                    dip: self.fault.dip,
                    width: self.fault.width,
                    fault: self.quake.fault,
                    vs30,
                    region: self.crust_region,
                    dpp: d.dpp,
                    weights: self.quake.gmm_weights,
                },
            ),
            Gmm::Psbah20(event) => psbah20::predict(
                imt,
                &psbah20::Input {
                    mw: self.quake.mw,
                    rrup: d.rrup,
                    zhyp: self.quake.depth_km,
                    vs30,
                    event,
                    region: self.region,
                },
            ),
        }
    }

    /// 5%-damped response spectrum of a point (RotD50, g): at the
    /// [`SPECTRUM_PERIODS`] periods with the earthquake's model (`ln_motion`,
    /// periods not in the table interpolated log-log). Outside the model
    /// (distance, input) `None`. Returns: distances, the Vs30 used (clamped to
    /// the model), PGA and the spectrum.
    pub fn spectrum(&self, lonlat: (f64, f64), vs30: f64) -> SiteSpectrum {
        let d = self.fault.distances(lonlat);
        let v = self.clamp_vs30(vs30);
        let in_range = self.max_rrup_km().is_some_and(|m| d.rrup <= m);
        let get = |imt| in_range.then(|| self.ln_motion(imt, &d, v)).flatten();
        SiteSpectrum {
            dist: d,
            vs30: v,
            pga: get(Imt::Pga),
            sa: SPECTRUM_PERIODS
                .iter()
                .map(|&t| (t, get(Imt::Sa(t))))
                .collect(),
        }
    }

    /// Median significant duration D5-95 (s) at a site: Afshari & Stewart
    /// (2016) in the crust, Bahrampouri et al. (2021) for subduction
    /// ([`crate::duration`]; same choice as t_end in the grid).
    pub fn d595(&self, rrup: f64, vs30_used: f64) -> f64 {
        let q = &self.quake;
        match self.gmm {
            Some(Gmm::Psbah20(event)) => {
                crate::duration::bahrampouri2021::d595(q.mw, rrup, vs30_used, event, q.fault).0
            }
            _ => crate::duration::d595(q.mw, rrup, vs30_used, q.fault).0,
        }
    }

    /// Vs30 used in the computation: clamped to the model's range.
    pub fn clamp_vs30(&self, vs30: f64) -> f64 {
        let (lo, hi) = self.gmm.map_or((0.0, f64::INFINITY), Gmm::vs30_range);
        vs30.clamp(lo, hi)
    }

    fn motion(&self, d: &Distances, vs30: f64) -> Option<Motion> {
        let pga = self.ln_motion(Imt::Pga, d, vs30)?;
        let pgv = self.ln_motion(Imt::Pgv, d, vs30)?;
        let (mw, v) = (self.quake.mw, pgv.median());
        Some(Motion {
            pga,
            pgv,
            jma: intensity::jma_from_pgv_rotd50(v, mw, d.rrup),
            jma_sigma: intensity::jma_sigma(pgv.sigma),
            mmi: crate::mmi::mmi_from_pgv_rotd50(v, mw, d.rrup),
            mmi_sigma: crate::mmi::mmi_sigma(v, pgv.sigma, mw, d.rrup),
        })
    }

    /// Site result. `site` is only called if ground motion will be computed
    /// (there is a model for the setting and Rrup ≤ limit); reading the Vs30
    /// map is expensive, so distant cities get the reference soil. Physical
    /// peak time t_peak (Section 7.3): rupture time of the fault point nearest
    /// the site (distance on the plane from the hypocentre / rupture velocity,
    /// [`source::rupture_velocity_kms`]) + ak135 S time from that point to the
    /// site. This is the continuous form of the "nearest subfault" definition:
    /// the plane is not split into discrete subfaults, the nearest point is
    /// found directly. `None` outside the table.
    pub fn physical_peak(&self, path: &PeakPath) -> Option<f64> {
        let t_rup = path.rupture_km / source::rupture_velocity_kms(self.quake.fault);
        let ts = self
            .tt
            .time(Phase::S, path.depth_km, geo::km_to_deg(path.horiz_km))?;
        Some(t_rup + ts)
    }

    pub fn site(&self, lonlat: (f64, f64), site: impl FnOnce() -> Site) -> SiteResult {
        let (dist, path) = self.fault.distances_and_peak(lonlat);
        let site = match self.max_rrup_km() {
            Some(max) if dist.rrup <= max => site(),
            _ => Site::reference(),
        };
        let deg = geo::km_to_deg(dist.repi);
        let h = self.quake.depth_km;
        let (vs_min, vs_max) = self.gmm.map_or((0.0, f64::INFINITY), Gmm::vs30_range);
        let vs30_used = site.vs30.clamp(vs_min, vs_max);
        let motion = self.motion(&dist, vs30_used);
        let jma_vs30_effect = motion.zip(site.vs30_ln_sd).and_then(|(_, sd)| {
            let at = |f: f64| {
                let v = (site.vs30 * f).clamp(vs_min, vs_max);
                self.motion(&dist, v).map(|m| m.jma)
            };
            // Soft soil (low Vs30) shakes more strongly.
            Some((at((-sd).exp())? - at(sd.exp())?) / 2.0)
        });
        let t_s = self.tt.time(Phase::S, h, deg);
        // Rise step: the final value is reached at t_peak (at least
        // RISE_STEP_S).
        let rise = match (motion, t_s, self.physical_peak(&path)) {
            (Some(m), Some(ts), Some(peak)) => {
                let steps = (m.shindo() as usize).saturating_sub(Shindo::S1 as usize);
                if steps == 0 {
                    RISE_STEP_S
                } else {
                    ((peak - ts) / steps as f64).max(RISE_STEP_S)
                }
            }
            _ => RISE_STEP_S,
        };
        let backarc = motion.is_some()
            && self
                .slab
                .zip(self.slab_zone)
                .and_then(|(m, z)| m.is_backarc(z, lonlat.0, lonlat.1))
                .unwrap_or(false);
        SiteResult {
            backarc,
            t_p: self.tt.time(Phase::P, h, deg),
            t_s,
            rise,
            motion,
            jma_vs30_effect,
            dist,
            site,
            vs30_used,
        }
    }

    /// Felt limit (epicentral angle, degrees): beyond this distance the
    /// estimated Shindo is below 1. The rings are drawn faint beyond it
    /// (Section 7.2). Searched along a profile perpendicular to strike, towards
    /// the footwall, and half the fault length is added (for visual purposes).
    pub fn felt_radius_deg(&self) -> Option<f64> {
        let max = self.max_rrup_km()?;
        let mut last_felt = None;
        let mut r = 0.0;
        while r <= max {
            let rrup = (r * r + self.fault.ztor * self.fault.ztor).sqrt();
            let d = Distances {
                rrup,
                rjb: r,
                rx: -r,
                repi: r,
                dpp: 0.0,
            };
            // Visual limit: for the reference soil (not tied to a site).
            match self.motion(&d, REFERENCE_VS30) {
                Some(m) if m.jma >= 0.5 => last_felt = Some(r),
                Some(_) => break,
                None => break,
            }
            r += 2.0;
        }
        // For a single plane, half the fault length (previous behaviour); for
        // multiple segments, the rupture corner farthest from the epicentre.
        let pad = if self.fault.segments.len() == 1 {
            self.fault.length / 2.0
        } else {
            self.fault.max_extent_km()
        };
        last_felt.map(|r| geo::km_to_deg(r + pad))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spectrum: periods 0.02–6 s; near the source there is a value at every
    /// period; the short-period end is close to PGA (0.02 s), much smaller at 6
    /// s.
    #[test]
    fn spektrum() {
        assert!((SPECTRUM_PERIODS[0] - 0.02).abs() < 1e-12);
        assert!(
            (SPECTRUM_PERIODS[45] - 6.0).abs() < 1e-6,
            "{}",
            SPECTRUM_PERIODS[45]
        );
        let t = tt();
        let mut q = Quake::new((29.97, 40.7));
        q.mw = 7.4;
        let s = Scenario::new(q, &t);
        let sp = s.spectrum((30.2, 40.6), 400.0);
        assert!(sp.sa.iter().all(|(_, m)| m.is_some()));
        let pga = sp.pga.unwrap().median();
        let sa002 = sp.sa[0].1.unwrap().median();
        let sa6 = sp.sa[45].1.unwrap().median();
        assert!((sa002 / pga - 1.0).abs() < 0.15, "{sa002} {pga}");
        assert!(sa6 < 0.2 * pga, "{sa6} {pga}");
        // Outside the model limit: all None.
        let far = s.spectrum((45.0, 40.0), 400.0);
        assert!(far.pga.is_none() && far.sa.iter().all(|(_, m)| m.is_none()));
    }
    use crate::quake::FaultType;
    use std::path::Path;

    fn tt() -> TravelTimes {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/traveltime/ak135.ttt"
        );
        TravelTimes::load(Path::new(p)).unwrap()
    }

    fn izmit() -> Quake {
        let mut q = Quake::new((29.97, 40.76));
        q.mw = 7.6;
        q.depth_km = 15.0;
        q.fault = FaultType::StrikeSlip;
        q.strike = 90.0;
        q
    }

    #[test]
    fn yakin_saha_guclu_uzak_saha_zayif() {
        let t = tt();
        let s = Scenario::new(izmit(), &t);
        let near = s.site((29.92, 40.77), Site::reference).motion.unwrap();
        let far = s.site((32.85, 39.93), Site::reference).motion.unwrap(); // Ankara ~260 km
        assert!(near.shindo() >= Shindo::S6Lower, "{:?}", near);
        assert!(far.jma < near.jma);
        let (lo, hi) = near.shindo_range();
        assert!(lo <= near.shindo() && near.shindo() <= hi);
    }

    #[test]
    fn s_her_zaman_p_den_sonra() {
        let t = tt();
        let s = Scenario::new(izmit(), &t);
        for site in [(29.0, 41.0), (35.0, 39.0), (2.35, 48.85)] {
            let r = s.site(site, Site::reference);
            assert!(r.t_s.unwrap() > r.t_p.unwrap());
        }
    }

    #[test]
    fn model_disi_mesafe_ve_ortam() {
        let t = tt();
        let s = Scenario::new(izmit(), &t);
        assert_eq!(s.gmm, Some(Gmm::Crust));
        assert!(s.site((2.35, 48.85), Site::reference).motion.is_none()); // Paris: > 300 km
        // Beyond the model's depth limit (200 km) in the slab: no model,
        // arrival times still available.
        let mut q = izmit();
        q.setting = Setting::Intraslab;
        q.depth_km = 250.0;
        let s = Scenario::new(q, &t);
        assert_eq!(s.gmm, None);
        assert!(s.felt_radius_deg().is_none());
        let r = s.site((29.92, 40.77), Site::reference);
        assert!(r.motion.is_none() && r.t_s.is_some());
        q.depth_km = 200.0;
        assert_eq!(
            Scenario::new(q, &t).gmm,
            Some(Gmm::Psbah20(EventType::Intraslab))
        );
    }

    /// Interface earthquake similar to 2011 Tōhoku (Mw 9.0, hypocentre at 24
    /// km, strike 195°, dip 10°; geometry is rough until the Phase 5 scaling).
    /// Parker et al. (2020) applies: strong at the coast, computed up to ~1000
    /// km, outside the model beyond.
    #[test]
    fn dalma_batma_arayuz_depremi() {
        let t = tt();
        let mut q = Quake::new((142.37, 38.30));
        q.setting = Setting::Interface;
        q.fault = FaultType::Reverse;
        q.mw = 9.0;
        q.depth_km = 24.0;
        q.strike = 195.0;
        q.dip = 10.0;
        q.rake = 90.0;
        let s = Scenario::new(q, &t);
        assert_eq!(s.gmm, Some(Gmm::Psbah20(EventType::Interface)));
        assert_eq!(s.max_rrup_km(), Some(1000.0));
        let sendai = s.site((140.87, 38.27), Site::reference).motion.unwrap();
        let tokyo = s.site((139.69, 35.69), Site::reference).motion.unwrap();
        assert!(sendai.shindo() >= Shindo::S5Lower, "{sendai:?}");
        assert!(
            tokyo.jma < sendai.jma && tokyo.shindo() >= Shindo::S3,
            "{tokyo:?}"
        );
        // Beijing ~2000 km: outside the model.
        assert!(s.site((116.40, 39.90), Site::reference).motion.is_none());
        // The felt limit exceeds the crustal model's 300 km.
        assert!(s.felt_radius_deg().unwrap() > geo::km_to_deg(300.0));
        // Vs30 is clamped to Parker's range (150–2000), not CY14's.
        use crate::site::Vs30Source;
        let at = |vs30| {
            let site = Site {
                vs30,
                vs30_ln_sd: None,
                source: Vs30Source::Map,
            };
            s.site((140.87, 38.27), || site).vs30_used
        };
        assert_eq!(at(160.0), 160.0);
        assert_eq!(at(2100.0), 2000.0);
    }

    #[test]
    fn yumusak_zemin_daha_guclu_ve_kirpma_isaretli() {
        use crate::site::Vs30Source;
        let t = tt();
        let s = Scenario::new(izmit(), &t);
        let at = |vs30| {
            let site = Site {
                vs30,
                vs30_ln_sd: None,
                source: Vs30Source::Map,
            };
            s.site((30.40, 40.78), || site)
        };
        let soft = at(200.0);
        let rock = at(1000.0);
        assert!(soft.motion.unwrap().pgv.median() > rock.motion.unwrap().pgv.median());
        // 100 m/s is below the model: clamped to 180, still computed.
        let very_soft = at(100.0);
        assert_eq!(very_soft.vs30_used, 180.0);
        assert!(very_soft.motion.is_some());
        assert_eq!(at(2000.0).vs30_used, 1500.0);
        // Without a map SD the soil effect is not computed.
        assert!(soft.jma_vs30_effect.is_none());
    }

    #[test]
    fn zemin_belirsizliginin_siddete_etkisi() {
        use crate::site::Vs30Source;
        let t = tt();
        let s = Scenario::new(izmit(), &t);
        let at = |vs30: f64, sd: f64| {
            let site = Site {
                vs30,
                vs30_ln_sd: Some(sd),
                source: Vs30Source::Map,
            };
            s.site((30.40, 40.78), || site)
        };
        // By hand: half the difference of two separate computations for
        // Vs30·e^∓sd.
        let r = at(400.0, 0.4);
        let direct = |v: f64| {
            let site = Site {
                vs30: v,
                vs30_ln_sd: None,
                source: Vs30Source::Map,
            };
            s.site((30.40, 40.78), || site).motion.unwrap().jma
        };
        let want = (direct(400.0 * (-0.4f64).exp()) - direct(400.0 * 0.4f64.exp())) / 2.0;
        let got = r.jma_vs30_effect.unwrap();
        assert!((got - want).abs() < 1e-12 && got > 0.0, "{got} {want}");
        // The effect grows with the uncertainty; it is zero for zero SD.
        assert!(at(400.0, 0.5).jma_vs30_effect.unwrap() > got);
        assert_eq!(at(400.0, 0.0).jma_vs30_effect, Some(0.0));
        // At the model limit (180 m/s) the lower end is clipped: the effect
        // shrinks.
        assert!(at(180.0, 0.4).jma_vs30_effect.unwrap() < at(400.0, 0.4).jma_vs30_effect.unwrap());
    }

    #[test]
    fn shindo_kademeli_yukselir() {
        let t = tt();
        let s = Scenario::new(izmit(), &t);
        let r = s.site((29.92, 40.77), Site::reference);
        let fin = r.motion.unwrap().shindo();
        let ts = r.t_s.unwrap();
        assert_eq!(r.shindo_at(ts - 0.01), None);
        assert_eq!(r.shindo_at(ts), Some(Shindo::S1));
        assert_eq!(r.shindo_at(ts + RISE_STEP_S), Some(Shindo::S2));
        // Never decreases, never exceeds the final value, and reaches it at the
        // peak time.
        let peak = r.t_peak().unwrap();
        let mut last = Shindo::S0;
        let mut k = 0.0;
        while ts + k <= peak + 2.0 {
            let now = r.shindo_at(ts + k).unwrap();
            assert!(now >= last && now <= fin);
            last = now;
            k += 0.05;
        }
        assert_eq!(r.shindo_at(peak), Some(fin));
        assert!(r.shindo_at(peak - 0.01).unwrap() < fin);
    }

    /// Subfault timing (t_peak): a site beyond the far end of the fault reaches
    /// its final value when the rupture gets there and the S wave arrives; near
    /// the hypocentre the shortest step governs.
    #[test]
    fn uzak_uctaki_saha_tepeye_kirilma_ile_ulasir() {
        let t = tt();
        let mut q = izmit();
        q.mw = 7.8; // ~320 km strike-slip fault, to the east (90°)
        let s = Scenario::new(q, &t);
        let half = s.fault.length / 2.0;
        assert!(half > 100.0, "{}", s.fault.length);
        // 20 km beyond the eastern end of the fault.
        let east = geo::destination(q.epicenter, 90.0, half + 20.0);
        let r = s.site(east, Site::reference);
        let ts = r.t_s.unwrap();
        let (_, path) = s.fault.distances_and_peak(east);
        let peak = s.physical_peak(&path).unwrap();
        // The rupture covers ~half km at 2.7 km/s; clearly later than the first
        // S.
        assert!(peak - ts > 10.0, "ts {ts} tepe {peak}");
        assert!(r.rise > RISE_STEP_S);
        assert!((r.t_peak().unwrap() - peak).abs() < 1e-9);
        assert_eq!(r.shindo_at(peak), Some(r.motion.unwrap().shindo()));
        assert!(r.shindo_at(peak - 0.5).unwrap() < r.motion.unwrap().shindo());
        // Site next to the hypocentre: shortest step (physical peak almost
        // simultaneous with S).
        let near = s.site((29.97, 40.80), Site::reference);
        assert_eq!(near.rise, RISE_STEP_S);
    }

    /// With Slab2: region (Japan – Pacific) and backarc flag.
    #[test]
    fn slab2_bolge_ve_yay_ardi() {
        let t = tt();
        let slab = crate::slab::test_model();
        let mut q = Quake::new((142.37, 38.30));
        q.setting = Setting::Interface;
        q.fault = FaultType::Reverse;
        q.mw = 8.0;
        q.depth_km = 24.0;
        q.strike = 195.0;
        q.dip = 10.0;
        q.rake = 90.0;
        let s = Scenario::with_slab(q, &t, Some(&slab));
        assert_eq!(s.region, psbah20::Region::JapanPac);
        let sendai = s.site((140.87, 38.27), Site::reference);
        let akita = s.site((140.10, 39.72), Site::reference);
        assert!(!sendai.backarc && akita.backarc);
        // The regional model gives a different result from the global one.
        let global = Scenario::new(q, &t).site((140.87, 38.27), Site::reference);
        assert!(!global.backarc);
        let (a, b) = (sendai.motion.unwrap().jma, global.motion.unwrap().jma);
        assert!((a - b).abs() > 0.01, "bölgesel {a} küresel {b}");
        // Slab2 is not used in shallow crust.
        let mut crust = q;
        crust.setting = Setting::ShallowCrust;
        crust.mw = 7.0;
        crust.depth_km = 10.0;
        let s = Scenario::with_slab(crust, &t, Some(&slab));
        assert_eq!((s.slab_zone, s.region), (None, psbah20::Region::Global));
        assert!(!s.site((140.10, 39.72), Site::reference).backarc);
    }

    #[test]
    fn hissedilme_siniri_buyuklukle_artar() {
        let t = tt();
        let mut q = izmit();
        let big = Scenario::new(q, &t).felt_radius_deg().unwrap();
        q.mw = 5.0;
        let small = Scenario::new(q, &t).felt_radius_deg().unwrap();
        assert!(big > small && small > 0.0);
    }
}
