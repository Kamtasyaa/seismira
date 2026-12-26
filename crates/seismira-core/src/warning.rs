//! HYPOTHETICAL earthquake early warning system (CLAUDE.md Section 7.3). Most
//! countries have no public system; the interface labels it as such.
//!
//! The warning criterion is JMA's (verified, 2026-11-14):
//! - JMA FAQ (www.jma.go.jp/jma/kishou/know/faq/faq25.html): "最大震度が５弱以上 …
//!   と予想された場合に、震度４以上 … が予想される地域を対象に緊急地震速報（警報）を発表します" — if the highest estimated
//!   Shindo is 5- or above, a warning to the regions where Shindo 4 or above is
//!   expected.
//! - JMA EEW details
//!   (www.jma.go.jp/jma/kishou/know/jishin/eew/shikumi/shousai.html):
//!   "地震波が２点以上の地震観測点で観測され" — observed at two stations or more.
//!
//! Timing model (2026-11-24): warning time = P arrival at the virtual FIRST
//! station, [`Network::first_station_km`] from the epicentre (JMA's "地震検知",
//! detection) + [`LATENCY_S`] (from detection to the first report).
//! - 4.5 s: JMA, 験震時報 73 (2010) 1–122, Doi, Matsumori, Aikawa & Yokota,
//!   "緊急地震速報の評価・改善に向けた検討", appendix table "地震検知から第1報までの時間" (2007-10-01 –
//!   2008-12-31, 44 events): median 4.55 s, quartiles 4.0–5.8 s, minimum 2.6,
//!   maximum 26.7 s; median 4.1 s in the 9 events with a warning (警報). The time
//!   includes waiting for the second station and processing.
//!   (jma.go.jp/jma/kishou/books/kenshin/vol73p001.pdf; data/raw/refs/misc/.)
//! - 10 km: the distance of the first station is an ASSUMPTION: K-NET spacing
//!   is ~20 km (NIED); the station nearest a random epicentre is about half the
//!   spacing away. (Previous model: second station at 20 km + 5 s, without a
//!   source; it gave the warning ~2 s late depending on depth.)
//! - Open sea (2026-11-27): the virtual network is ON LAND (seafloor networks,
//!   e.g. Japan's S-net / DONET, are not assumed; most countries have none).
//!   The first station is at least 10 km from the epicentre and at least as far
//!   as the nearest land ([`first_station_km`]). Validation, 2011 Tōhoku (JMA
//!   災害時地震・津波速報 2011-01 and 緊急地震速報の発表状況 2011-03; data/raw/refs/misc/): origin
//!   14:46:18.1; detection 40.2 (+22.1 s); first report (予報) 45.6 (+27.5 s);
//!   warning (警報) 48.8 (+30.7 s). Model: test `tohoku_open_sea`.
//!
//! Network choice (2026-12-26, [`Network`]): the station spacing changes the
//! blind zone, or there is no system at all.
//! - Dense: 20 km spacing (K-NET; the values above).
//! - Sparse: 40 km spacing, the target density of ShakeAlert for lower-risk
//!   areas ("10 km spacing in urban areas, 20 km in seismic source areas that
//!   endanger population centers, and 40 km in lower risk areas"; Given et al.
//!   2018, USGS Open-File Report 2018-1155, doi:10.3133/ofr20181155, "Seismic
//!   Stations"). The first station is again half the spacing away. The report
//!   needs two stations and the 4.5 s already include that wait for a 20 km
//!   network, so only the DIFFERENCE is added: P travel time over
//!   [`SECOND_STATION_FRACTION`] × spacing beyond the first station, minus the
//!   same for 20 km. Processing time is assumed equal.

use crate::geo;
use crate::intensity::Shindo;
use crate::traveltime::{Phase, TravelTimes};

/// Time from detection to the first report (s): waiting for the second station
/// of a dense network + processing + transmission (module notes).
pub const LATENCY_S: f64 = 4.5;

/// Mean extra distance of the second nearest station of a square grid, as a
/// fraction of the spacing: for a random epicentre the nearest station is on
/// average 0.383 and the second nearest 0.700 spacings away (geometry; test
/// `second_station_distance`).
pub const SECOND_STATION_FRACTION: f64 = 0.317;

/// Station network of the virtual early warning system.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Network {
    /// About 20 km between stations (default).
    #[default]
    Dense,
    /// About 40 km between stations.
    Sparse,
    /// No system: no warning is issued.
    Off,
}

impl Network {
    pub const ALL: [Network; 3] = [Network::Dense, Network::Sparse, Network::Off];

    /// Station spacing (km); `None` without a system.
    pub fn spacing_km(self) -> Option<f64> {
        match self {
            Network::Dense => Some(20.0),
            Network::Sparse => Some(40.0),
            Network::Off => None,
        }
    }

    /// Distance of the first (detecting) station from the epicentre (km): half
    /// the spacing or the distance to the nearest land, whichever is larger.
    /// `nearest_land_km` `None`: no land within the search radius,
    /// [`MAX_STATION_KM`].
    pub fn first_station_km(self, nearest_land_km: Option<f64>) -> Option<f64> {
        Some(
            nearest_land_km
                .unwrap_or(MAX_STATION_KM)
                .max(self.spacing_km()? / 2.0),
        )
    }

    /// Moment the warning is issued (s, relative to the origin time). `None`
    /// without a system or if the travel time table does not cover this depth.
    pub fn alert_time(
        self,
        tt: &TravelTimes,
        depth_km: f64,
        nearest_land_km: Option<f64>,
    ) -> Option<f64> {
        let p = |km: f64| tt.time(Phase::P, depth_km, geo::km_to_deg(km));
        let first = self.first_station_km(nearest_land_km)?;
        let t_p = p(first)?;
        let spacing = self.spacing_km()?;
        let dense = Network::Dense.spacing_km()?;
        let extra = if spacing > dense {
            p(first + SECOND_STATION_FRACTION * spacing)?
                - p(first + SECOND_STATION_FRACTION * dense)?
        } else {
            0.0
        };
        Some(t_p + LATENCY_S + extra)
    }
}

/// Radius of the land search (km). For open-sea earthquakes beyond it Shindo 5-
/// is not expected on land, so no warning is issued anyway.
pub const MAX_STATION_KM: f64 = 300.0;

/// Is a warning issued? (highest estimated Shindo 5- or above)
pub fn issued(predicted_max: Shindo) -> bool {
    predicted_max >= Shindo::S5Lower
}

/// Is the region covered by the warning? (estimated Shindo 4 or above)
pub fn region_covered(region_max: Shindo) -> bool {
    region_max >= Shindo::S4
}

/// Warning time at a site: S arrival − warning time. If zero or negative, the
/// site is in the "blind zone" (the warning comes after the shaking).
pub fn lead_time(t_s: f64, t_alert: f64) -> f64 {
    t_s - t_alert
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn tt() -> TravelTimes {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/traveltime/ak135.ttt"
        );
        TravelTimes::load(Path::new(p)).unwrap()
    }

    #[test]
    fn warning_moment_is_plausible() {
        let t = tt();
        // 10 km depth, 10 km distance: P ~ 14 km / ~6 km/s ≈ 2.4 s; + 4.5 s.
        let a = Network::Dense.alert_time(&t, 10.0, Some(0.0)).unwrap();
        assert!((6.0..8.0).contains(&a), "{a}");
        // In a deep earthquake P reaches the station later.
        assert!(Network::Dense.alert_time(&t, 100.0, Some(0.0)).unwrap() > a);
    }

    #[test]
    fn criterion_and_coverage() {
        assert!(!issued(Shindo::S4));
        assert!(issued(Shindo::S5Lower));
        assert!(!region_covered(Shindo::S3));
        assert!(region_covered(Shindo::S4));
    }

    #[test]
    fn blind_zone() {
        let t = tt();
        let a = Network::Dense.alert_time(&t, 10.0, Some(0.0)).unwrap();
        // At the epicentre S arrives before the warning → blind zone.
        let ts_near = t.time(Phase::S, 10.0, 0.0).unwrap();
        assert!(lead_time(ts_near, a) <= 0.0);
        // At 150 km, tens of seconds of warning.
        let ts_far = t.time(Phase::S, 10.0, geo::km_to_deg(150.0)).unwrap();
        assert!(lead_time(ts_far, a) > 20.0);
    }

    /// 2011 Tōhoku: JMA epicentre 38°06.2′N 142°51.6′E, 24 km; JMA detection
    /// 22.1 s after the origin, first report 27.5 s, warning 30.7 s. Nearest
    /// land (Oshika peninsula) ~110–125 km: the model should give the first
    /// report between 22 and 32 s (old model: 10 km → ~9 s).
    #[test]
    fn tohoku_open_sea() {
        let tt = tt();
        let old = Network::Dense.alert_time(&tt, 24.0, Some(0.0)).unwrap();
        assert!(old < 10.0, "{old}");
        for land in [110.0, 125.0] {
            let t = Network::Dense.alert_time(&tt, 24.0, Some(land)).unwrap();
            assert!((22.0..32.0).contains(&t), "{land} km: {t}");
        }
        assert_eq!(Network::Dense.first_station_km(Some(0.0)), Some(10.0));
        assert_eq!(Network::Dense.first_station_km(None), Some(MAX_STATION_KM));
    }

    /// Sparse network: the first station is 20 km away and the second one
    /// farther; at 10 km depth the warning comes ~2–4 s later, so the blind
    /// zone grows. No system: no warning.
    #[test]
    fn network_choice() {
        let t = tt();
        let at = |n: Network, land| n.alert_time(&t, 10.0, Some(land));
        let (d, s) = (
            at(Network::Dense, 0.0).unwrap(),
            at(Network::Sparse, 0.0).unwrap(),
        );
        assert!((2.0..4.0).contains(&(s - d)), "{d} {s}");
        assert_eq!(Network::Sparse.first_station_km(Some(0.0)), Some(20.0));
        assert_eq!(at(Network::Off, 0.0), None);
        // Blind zone radius: S arrives before the warning.
        let blind = |alert: f64| {
            (0..200)
                .map(f64::from)
                .take_while(|&km| t.time(Phase::S, 10.0, geo::km_to_deg(km)).unwrap() <= alert)
                .count()
        };
        assert!(blind(s) >= blind(d) + 6, "{} {}", blind(d), blind(s));
        // Far offshore the first station is on the coast for both networks;
        // only the wait for the second one differs.
        let far = at(Network::Sparse, 120.0).unwrap() - at(Network::Dense, 120.0).unwrap();
        assert!((0.3..1.5).contains(&far), "{far}");
    }

    /// Mean distances of the two nearest stations on a square grid (numerical
    /// integration over a quarter cell).
    #[test]
    fn second_station_distance() {
        let n = 200;
        let (mut first, mut second) = (0.0, 0.0);
        for i in 0..n {
            for j in 0..n {
                let c = |k: i32| (f64::from(k) + 0.5) / f64::from(n) * 0.5;
                let mut d = [(0.0, 0.0), (0.0, 1.0), (1.0, 0.0), (1.0, 1.0)]
                    .map(|(x, y): (f64, f64)| (x - c(i)).hypot(y - c(j)));
                d.sort_by(f64::total_cmp);
                first += d[0];
                second += d[1];
            }
        }
        let k = f64::from(n * n);
        assert!((first / k - 0.383).abs() < 1e-3 && (second / k - 0.700).abs() < 1e-3);
        assert!(((second - first) / k - SECOND_STATION_FRACTION).abs() < 1e-3);
    }
}
