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
//! station, [`System::station_km`] from the epicentre (JMA's "地震検知",
//! detection) + [`System::latency_s`] (from detection to the first report).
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

use crate::geo;
use crate::intensity::Shindo;
use crate::traveltime::{Phase, TravelTimes};

/// Virtual early warning system.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct System {
    /// Distance of the first (detecting) station from the epicentre (km).
    pub station_km: f64,
    /// Time from detection to the first report (s): waiting for the second
    /// station + processing + transmission.
    pub latency_s: f64,
}

impl System {
    /// Dense network (default).
    pub const DENSE: System = System {
        station_km: 10.0,
        latency_s: 4.5,
    };

    /// Moment the warning is issued (s, relative to the origin time). `None` if
    /// the travel time table does not cover this depth.
    pub fn alert_time(&self, tt: &TravelTimes, depth_km: f64) -> Option<f64> {
        let t_p = tt.time(Phase::P, depth_km, geo::km_to_deg(self.station_km))?;
        Some(t_p + self.latency_s)
    }
}

/// Distance of the first station (km): the [`System::DENSE`] distance of the
/// dense network or the distance from the epicentre to the nearest land,
/// whichever is larger. [`MAX_STATION_KM`] if no land was found within the
/// search radius (`None`).
pub fn first_station_km(nearest_land_km: Option<f64>) -> f64 {
    nearest_land_km
        .unwrap_or(MAX_STATION_KM)
        .max(System::DENSE.station_km)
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
        let a = System::DENSE.alert_time(&t, 10.0).unwrap();
        assert!((6.0..8.0).contains(&a), "{a}");
        // In a deep earthquake P reaches the station later.
        assert!(System::DENSE.alert_time(&t, 100.0).unwrap() > a);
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
        let a = System::DENSE.alert_time(&t, 10.0).unwrap();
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
        let old = System::DENSE.alert_time(&tt, 24.0).unwrap();
        assert!(old < 10.0, "{old}");
        for land in [110.0, 125.0] {
            let sys = System {
                station_km: first_station_km(Some(land)),
                ..System::DENSE
            };
            let t = sys.alert_time(&tt, 24.0).unwrap();
            assert!((22.0..32.0).contains(&t), "{land} km: {t}");
        }
        assert_eq!(first_station_km(Some(0.0)), 10.0);
        assert_eq!(first_station_km(None), MAX_STATION_KM);
    }
}
