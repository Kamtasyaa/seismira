//! Tsunami (Phase 8; docs/bilim.md 7.10).
//!
//! - [`bathy`]: depth grid read by the application (`data/tsunami/bathy.sras`).
//! - [`coast`]: coastal forecast points (`data/tsunami/coast.bin`).
//! - [`okada85`]: surface displacement from a finite rectangular fault.
//! - [`trigger`]: initial evaluation (PTWC criteria).
//! - [`travel`]: arrival time map (fast marching, √(g·h)).
//! - [`runup`]: maximum near-field runup (Riquelme et al. 2015).
//! - [`source`]: vertical seafloor displacement from the earthquake (Okada).
//! - [`forecast`]: scenario forecast combining all of the above.

/// Ocean depth grid: NOAA NCEI ETOPO 2022 (60″, CC0) + Natural Earth ocean mask
/// (scripts/gen_bathy.py, `seismira-data bathy`; docs/veri.md).
///
/// Single layer `depth_m`: logarithmic 1–11,000 m, 251 codes (relative step
/// 3.8%; wave speed √(g·h) off by at most ±1%). [`LAND`] = land, lake, ice
/// shelf.
pub mod bathy {
    use crate::raster::{LayerInfo, Scale};

    pub const FILE: &str = "bathy.sras";
    pub const LAND: u8 = 255;
    pub const DEPTH_LO: f32 = 1.0;
    pub const DEPTH_HI: f32 = 11_000.0;

    pub fn layers() -> Vec<LayerInfo> {
        vec![LayerInfo {
            name: "depth_m".into(),
            scale: Scale::Log,
            n_valid: 251,
            lo: DEPTH_LO,
            hi: DEPTH_HI,
        }]
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn depth_encoding() {
            let l = &layers()[0];
            for d in [1.0f32, 3.0, 50.0, 200.0, 4000.0, 10_752.0] {
                let back = l.value(l.quantize(d)).unwrap();
                // Half a step: 1.9%.
                assert!((back / d - 1.0).abs() < 0.019, "{d} → {back}");
            }
            assert!(l.value(LAND).is_none());
        }
    }
}

/// Coastal forecast points (`data/tsunami/coast.bin`, `seismira-data
/// coast-points`): picked from the 1′ sea cells facing the ocean,
/// ~[`coast::SPACING_KM`] apart; tsunami arrival time and height are computed
/// at these points (docs/bilim.md 7.10).
pub mod coast {
    use std::io::{self, Read, Write};

    pub const FILE: &str = "coast.bin";
    pub const SPACING_KM: f64 = 10.0;
    const MAGIC: &[u8; 4] = b"SCST";
    const VERSION: u32 = 1;

    /// A coastal point. `city`: index of the nearest city (cities15000.scty),
    /// `city_km`: distance to it.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct CoastPoint {
        pub lon: f32,
        pub lat: f32,
        /// Depth (m) of the point (of the 1′ sea cell on the coast).
        pub depth_m: f32,
        pub city: u32,
        pub city_km: f32,
    }

    pub fn write(points: &[CoastPoint], w: &mut impl Write) -> io::Result<()> {
        w.write_all(MAGIC)?;
        w.write_all(&VERSION.to_le_bytes())?;
        w.write_all(&(points.len() as u32).to_le_bytes())?;
        for p in points {
            for v in [p.lon, p.lat, p.depth_m] {
                w.write_all(&v.to_le_bytes())?;
            }
            w.write_all(&p.city.to_le_bytes())?;
            w.write_all(&p.city_km.to_le_bytes())?;
        }
        Ok(())
    }

    pub fn read(r: &mut impl Read) -> io::Result<Vec<CoastPoint>> {
        let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidData, m.to_owned());
        let mut b4 = [0u8; 4];
        r.read_exact(&mut b4)?;
        if &b4 != MAGIC {
            return Err(bad("kıyı dosyası değil"));
        }
        r.read_exact(&mut b4)?;
        if u32::from_le_bytes(b4) != VERSION {
            return Err(bad("kıyı dosyası sürümü farklı"));
        }
        r.read_exact(&mut b4)?;
        let n = u32::from_le_bytes(b4) as usize;
        if n > 10_000_000 {
            return Err(bad("kıyı noktası sayısı makul değil"));
        }
        let mut buf = vec![0u8; n * 20];
        r.read_exact(&mut buf)?;
        Ok(buf
            .as_chunks::<20>()
            .0
            .iter()
            .map(|c| {
                let f = |k: usize| f32::from_le_bytes([c[k], c[k + 1], c[k + 2], c[k + 3]]);
                CoastPoint {
                    lon: f(0),
                    lat: f(4),
                    depth_m: f(8),
                    city: u32::from_le_bytes([c[12], c[13], c[14], c[15]]),
                    city_km: f(16),
                }
            })
            .collect())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn write_read() {
            let v = vec![
                CoastPoint {
                    lon: 28.97,
                    lat: 41.0,
                    depth_m: 12.5,
                    city: 7,
                    city_km: 3.2,
                },
                CoastPoint {
                    lon: -179.99,
                    lat: -50.0,
                    depth_m: 1.0,
                    city: u32::MAX,
                    city_km: f32::INFINITY,
                },
            ];
            let mut b = Vec::new();
            write(&v, &mut b).unwrap();
            assert_eq!(read(&mut &b[..]).unwrap(), v);
            assert!(read(&mut &b"XXXX"[..]).is_err());
        }
    }
}

/// Okada, Y. (1985), "Surface deformation due to shear and tensile faults in a
/// half-space", BSSA 75(4), 1135–1154 (PDF: NIED, bosai.go.jp). Finite
/// rectangular source, surface displacement: Eqs. (24)–(30); singularity rules
/// p. 1148 (i)–(iii). The unit tests are Table 2 of the paper.
///
/// Coordinates (Figure 1): x along strike, z up; the fault spans 0…L in x and
/// η' = 0…W along dip (up as η' grows: depth d − η' sin δ, y offset η' cos δ).
/// `d`: depth of the η' = 0 edge (the BOTTOM edge of the fault). U1
/// strike-slip, U2 dip-slip, U3 tensile (components of the Burgers vector,
/// motion of the hanging wall relative to the footwall).
pub mod okada85 {
    use std::f64::consts::PI;

    /// Medium: μ / (λ + μ). 0.5 for a Poisson solid (λ = μ), the same as in
    /// Table 2; a common assumption for the crust.
    pub const POISSON_SOLID: f64 = 0.5;

    /// Contribution (ux, uy, uz) of one source type, for unit slip.
    type Disp = [f64; 3];

    /// Eqs. (25)–(30): [strike, dip, tensile] × (ux, uy, uz) for a single
    /// corner (ξ, η), unit slip (U = 1).
    fn corner(xi: f64, eta: f64, q: f64, sd: f64, cd: f64, m: f64) -> [Disp; 3] {
        let r = (xi * xi + eta * eta + q * q).sqrt();
        let x = (xi * xi + q * q).sqrt();
        let yt = eta * cd + q * sd;
        let dt = eta * sd - q * cd;
        // (iii) R + η = 0: terms with R + η in the denominator are 0, ln(R + η)
        // → −ln(R − η).
        let r_eta_zero = (r + eta).abs() < 1e-12;
        let inv_reta = if r_eta_zero { 0.0 } else { 1.0 / (r + eta) };
        let ln_reta = if r_eta_zero {
            -(r - eta).ln()
        } else {
            (r + eta).ln()
        };
        let inv_rxi = if (r + xi).abs() < 1e-12 {
            0.0
        } else {
            1.0 / (r + xi)
        };
        // (i) q = 0: tan⁻¹(ξη / qR) = 0.
        let th = if q.abs() < 1e-12 {
            0.0
        } else {
            (xi * eta / (q * r)).atan()
        };
        // Eq. (28) / (29).
        let (i1, i2, i3, i4, i5);
        if cd.abs() > 1e-12 {
            i4 = m / cd * ((r + dt).ln() - sd * ln_reta);
            // (ii) ξ = 0: I5 = 0.
            i5 = if xi.abs() < 1e-12 {
                0.0
            } else {
                m * 2.0 / cd
                    * ((eta * (x + q * cd) + x * (r + x) * sd) / (xi * (r + x) * cd)).atan()
            };
            i3 = m * (1.0 / cd * yt / (r + dt) - ln_reta) + sd / cd * i4;
            i1 = m * (-1.0 / cd * xi / (r + dt)) - sd / cd * i5;
        } else {
            let rd = r + dt;
            i1 = -m / 2.0 * xi * q / (rd * rd);
            i3 = m / 2.0 * (eta / rd + yt * q / (rd * rd) - ln_reta);
            i4 = -m * q / rd;
            i5 = -m * xi * sd / rd;
        }
        i2 = m * (-ln_reta) - i3;
        let k = 1.0 / (2.0 * PI);
        let a = xi * q / r * inv_reta; // ξq / R(R+η)
        let strike = [
            -k * (a + th + i1 * sd),
            -k * (yt * q / r * inv_reta + q * cd * inv_reta + i2 * sd),
            -k * (dt * q / r * inv_reta + q * sd * inv_reta + i4 * sd),
        ];
        let dip = [
            -k * (q / r - i3 * sd * cd),
            -k * (yt * q / r * inv_rxi + cd * th - i1 * sd * cd),
            -k * (dt * q / r * inv_rxi + sd * th - i5 * sd * cd),
        ];
        let tensile = [
            k * (q * q / r * inv_reta - i3 * sd * sd),
            k * (-dt * q / r * inv_rxi - sd * (a - th) - i1 * sd * sd),
            k * (yt * q / r * inv_rxi + cd * (a - th) - i5 * sd * sd),
        ];
        [strike, dip, tensile]
    }

    /// Displacement (ux, uy, uz) at the surface point (x, y) in Chinnery's
    /// notation (Eq. 24): f(x, p) − f(x, p − W) − f(x − L, p) + f(x − L, p −
    /// W). `u`: slip (U1, U2, U3); `m`: μ / (λ + μ).
    #[allow(clippy::too_many_arguments)]
    pub fn displacement(
        x: f64,
        y: f64,
        d: f64,
        dip_deg: f64,
        l: f64,
        w: f64,
        u: [f64; 3],
        m: f64,
    ) -> [f64; 3] {
        let (sd, cd) = dip_deg.to_radians().sin_cos();
        // cos δ = 0 must be exact (sin_cos gives 6e-17 for 90°).
        let cd = if cd.abs() < 1e-12 { 0.0 } else { cd };
        let p = y * cd + d * sd;
        let q = y * sd - d * cd;
        let mut out = [0.0; 3];
        for (xi, eta, sign) in [
            (x, p, 1.0),
            (x, p - w, -1.0),
            (x - l, p, -1.0),
            (x - l, p - w, 1.0),
        ] {
            let c = corner(xi, eta, q, sd, cd, m);
            for (t, ut) in c.iter().zip(u) {
                for (o, v) in out.iter_mut().zip(t) {
                    *o += sign * ut * v;
                }
            }
        }
        out
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Table 2 values are given to four significant digits: relative 5e-4
        /// (or absolute 1e-12 for the zeros).
        fn check(case: (f64, f64, f64, f64), want: [[f64; 3]; 3]) {
            let (x, y, d, dip) = case;
            for (k, w) in want.iter().enumerate() {
                let mut u = [0.0; 3];
                u[k] = 1.0;
                let got = displacement(x, y, d, dip, 3.0, 2.0, u, POISSON_SOLID);
                for (g, e) in got.iter().zip(w) {
                    let ok = if *e == 0.0 {
                        g.abs() < 1e-12
                    } else {
                        ((g - e) / e).abs() < 5e-4
                    };
                    assert!(ok, "durum {case:?}, tip {k}: {got:?} ≠ {w:?}");
                }
            }
        }

        #[test]
        fn table2_case2_dipping() {
            check(
                (2.0, 3.0, 4.0, 70.0),
                [
                    [-8.689e-3, -4.298e-3, -2.747e-3],
                    [-4.682e-3, -3.527e-2, -3.564e-2],
                    [-2.660e-4, 1.056e-2, 3.214e-3],
                ],
            );
        }

        #[test]
        fn table2_case3_vertical() {
            check(
                (0.0, 0.0, 4.0, 90.0),
                [
                    [0.0, 5.253e-3, 0.0],
                    [0.0, 0.0, 0.0],
                    [1.223e-2, 0.0, -1.606e-2],
                ],
            );
        }

        #[test]
        fn table2_case4_minus_90() {
            check(
                (0.0, 0.0, 4.0, -90.0),
                [
                    [0.0, -1.303e-3, 0.0],
                    [0.0, 0.0, 0.0],
                    [3.507e-3, 0.0, -7.740e-3],
                ],
            );
        }
    }
}

/// Initial evaluation: criteria of PTWC's first text product. Source: IOC
/// Technical Series 135 (2017), "User's Guide for the Pacific Tsunami Warning
/// Center Enhanced Products for the CARIBE-EWS", Table 2
/// (www.weather.gov/media/ctwp/PDF/Users guide 2017.pdf; data/raw/papers/). The
/// rows for outside the Caribbean ("Atlantic") are used; in the Caribbean the
/// information threshold is 6.0 (same table).
///
/// Mediterranean and connected seas (Marmara, Black Sea): NEAMTWS decision
/// matrix. Source: IOC Manuals and Guides 57 (UNESCO 2011), "Reducing and
/// Managing the Risk of Tsunamis", Table 4.3 "Decision matrix for the
/// Mediterranean", p. 29 (the table's own source: ICG/NEAMTWS Interim
/// Operational Users Guide; NOT COMPARED with the current operational guide).
/// https://unesdoc.unesco.org/images/0021/002147/214734e.pdf
/// Why (2026-12-03): Samos 2020 (Mw 7.0) came out as "too small" with the PTWC
/// table; in reality KOERI and NOA issued a "Tsunami Watch" for Greece and
/// Türkiye, and Sığacık was flooded (docs/dogrulama.md).
pub mod trigger {
    /// Result of the evaluation.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Assessment {
        /// No product (Mw < 6.5).
        None,
        /// Information statement: no tsunami threat expected.
        Information(Reason),
        /// Threat message: possible threat; coasts within `radius_km` (`None`:
        /// Mw ≥ 7.9, coasts with an arrival time ≤ 3 hours).
        Threat { radius_km: Option<f64> },
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Reason {
        TooSmall,
        TooDeep,
        Inland,
    }

    /// Latest arrival time (s) of the coasts under threat for Mw ≥ 7.9.
    pub const BASIN_ETA_S: f64 = 3.0 * 3600.0;

    /// "Basin-wide" threat radius (km) in the Mediterranean: larger than the
    /// whole basin (Gibraltar–Batumi ~4000 km). In practice the regional window
    /// (at most 14°, app/tsunami.rs) is the limit.
    pub const MED_BASIN_KM: f64 = 4000.0;

    /// Is the epicentre inside the area of the NEAMTWS Mediterranean table:
    /// Mediterranean, Marmara, Black Sea, Azov. Rough boxes; points on land are
    /// filtered out by `at_sea`. The Atlantic side (Biscay, Cádiz, Portugal),
    /// the Red Sea and the Caspian are outside.
    pub fn is_mediterranean((lon, lat): (f64, f64)) -> bool {
        // Mediterranean: between the Strait of Gibraltar (−5.6°) and the Levant
        // (36.5°); west of 0° latitude ≤ 39.5° to exclude Biscay.
        let med = (-5.6..=36.5).contains(&lon)
            && (30.0..=46.0).contains(&lat)
            && (lon >= 0.0 || lat <= 39.5);
        // Black Sea and Azov (Marmara is in both boxes).
        let black = (27.0..=42.0).contains(&lon) && (40.0..=47.5).contains(&lat);
        med || black
    }

    /// `at_sea`: the epicentre is under the sea or very near the coast (the
    /// table's "under the sea or very near the coast"; how to decide that is up
    /// to the application). `epicenter` (longitude, latitude) selects which
    /// table is used.
    pub fn assess(mw: f64, depth_km: f64, at_sea: bool, epicenter: (f64, f64)) -> Assessment {
        if is_mediterranean(epicenter) {
            return neamtws_med(mw, depth_km, at_sea);
        }
        ptwc(mw, depth_km, at_sea)
    }

    /// NEAMTWS Mediterranean table (IOC M&G 57, Table 4.3). Depth < 100 km, at
    /// sea or near the coast: 5.5–6.0 local (< 100 km) Advisory; 6.0–6.5 local
    /// Watch, regional (100–400 km) Advisory; 6.5–7.0 local and regional Watch,
    /// basin-wide (> 400 km) Advisory; ≥ 7.0 Watch everywhere. Depth ≥ 100 km:
    /// information. Mw < 5.5: no message. The threat area is the distance for
    /// which an Advisory or Watch is given (colours still come from the JMA
    /// heights). Range ends: lower end inclusive (6.0 → 6.0–6.5). The table
    /// also counts earthquakes on land (≤ 40 / 100 km inland); here no tsunami
    /// can be computed without a seafloor source: no message for Mw < 6.5
    /// (consistent with the table's row "Mw < 6.5 and > 40 km from the coast:
    /// no message"), an "on land" note for Mw ≥ 6.5 (as with PTWC). ASSUMPTION:
    /// for Mw ≥ 7.9 ocean scale instead of basin-wide (global 4′ arrivals, same
    /// path as PTWC), so that coverage does not shrink for great Hellenic arc
    /// earthquakes.
    fn neamtws_med(mw: f64, depth_km: f64, at_sea: bool) -> Assessment {
        if mw < 5.5 {
            return Assessment::None;
        }
        if !at_sea {
            return if mw < 6.5 {
                Assessment::None
            } else {
                Assessment::Information(Reason::Inland)
            };
        }
        if depth_km >= 100.0 {
            return Assessment::Information(Reason::TooDeep);
        }
        let radius_km = if mw < 6.0 {
            Some(100.0)
        } else if mw < 6.5 {
            Some(400.0)
        } else if mw < 7.9 {
            Some(MED_BASIN_KM)
        } else {
            None
        };
        Assessment::Threat { radius_km }
    }

    fn ptwc(mw: f64, depth_km: f64, at_sea: bool) -> Assessment {
        if mw < 6.5 {
            return Assessment::None;
        }
        if !at_sea {
            return Assessment::Information(Reason::Inland);
        }
        if mw <= 7.0 {
            return Assessment::Information(Reason::TooSmall);
        }
        if depth_km >= 100.0 {
            return Assessment::Information(Reason::TooDeep);
        }
        // The table gives Mw to one decimal (7.1–7.5, 7.6–7.8, ≥ 7.9); values
        // in between are rounded up to the next range.
        let radius_km = if mw < 7.55 {
            Some(300.0)
        } else if mw < 7.85 {
            Some(1000.0)
        } else {
            None
        };
        Assessment::Threat { radius_km }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// A point in the Pacific (PTWC table).
        const PAC: (f64, f64) = (142.0, 38.0);
        fn assess(mw: f64, depth_km: f64, at_sea: bool) -> Assessment {
            super::assess(mw, depth_km, at_sea, PAC)
        }

        #[test]
        fn ptwc_table2() {
            use Assessment::*;
            assert_eq!(assess(6.4, 10.0, true), None);
            assert_eq!(assess(6.8, 10.0, true), Information(Reason::TooSmall));
            assert_eq!(assess(7.0, 10.0, true), Information(Reason::TooSmall));
            assert_eq!(assess(7.3, 10.0, false), Information(Reason::Inland));
            assert_eq!(assess(7.3, 120.0, true), Information(Reason::TooDeep));
            assert_eq!(
                assess(7.3, 99.0, true),
                Threat {
                    radius_km: Some(300.0)
                }
            );
            assert_eq!(
                assess(7.5, 30.0, true),
                Threat {
                    radius_km: Some(300.0)
                }
            );
            assert_eq!(
                assess(7.7, 30.0, true),
                Threat {
                    radius_km: Some(1000.0)
                }
            );
            assert_eq!(
                assess(7.8, 30.0, true),
                Threat {
                    radius_km: Some(1000.0)
                }
            );
            assert_eq!(
                assess(9.0, 30.0, true),
                Threat {
                    radius_km: Option::None
                }
            );
        }

        /// NEAMTWS Mediterranean table (IOC M&G 57, Table 4.3), every row, in
        /// the Aegean (Samos 2020 epicentre).
        #[test]
        fn neamtws_mediterranean_table_4_3() {
            use Assessment::*;
            let ege = (26.78, 37.90);
            let a = |mw, d, sea| super::assess(mw, d, sea, ege);
            let r = |km: f64| Threat {
                radius_km: Some(km),
            };
            assert_eq!(a(5.4, 10.0, true), None);
            assert_eq!(a(5.5, 10.0, true), r(100.0));
            assert_eq!(a(5.9, 10.0, true), r(100.0));
            assert_eq!(a(6.0, 10.0, true), r(400.0));
            assert_eq!(a(6.4, 99.0, true), r(400.0));
            assert_eq!(a(6.5, 10.0, true), r(MED_BASIN_KM));
            // Samos 2020: "too small" with PTWC, Watch everywhere with NEAMTWS.
            assert_eq!(a(7.0, 21.0, true), r(MED_BASIN_KM));
            assert_ne!(a(7.0, 21.0, true), ptwc(7.0, 21.0, true));
            assert_eq!(a(7.8, 20.0, true), r(MED_BASIN_KM));
            assert_eq!(
                a(8.0, 20.0, true),
                Threat {
                    radius_km: Option::None
                }
            );
            // Depth ≥ 100 km: information.
            assert_eq!(a(5.6, 100.0, true), Information(Reason::TooDeep));
            assert_eq!(a(7.2, 150.0, true), Information(Reason::TooDeep));
            // No seafloor source.
            assert_eq!(a(6.2, 10.0, false), None);
            assert_eq!(a(6.8, 10.0, false), Information(Reason::Inland));
        }

        #[test]
        fn mediterranean_area() {
            for (ad, p) in [
                ("Marmara", (28.5, 40.7)),
                ("Karadeniz", (34.0, 43.5)),
                ("Azak", (36.5, 46.0)),
                ("Ege", (25.0, 38.5)),
                ("Adriyatik", (15.0, 43.0)),
                ("Ligurya", (8.5, 44.0)),
                ("Alboran", (-4.0, 36.0)),
                ("Levant", (35.0, 33.0)),
                ("Girit güneyi", (25.0, 34.5)),
            ] {
                assert!(is_mediterranean(p), "{ad} içeride olmalı");
            }
            for (ad, p) in [
                ("Biskay", (-3.0, 45.0)),
                ("Cádiz", (-6.5, 36.5)),
                ("Portekiz", (-9.5, 38.7)),
                ("Kızıldeniz", (38.0, 20.0)),
                ("Hazar", (51.0, 42.0)),
                ("Japonya", (142.0, 38.0)),
            ] {
                assert!(!is_mediterranean(p), "{ad} dışarıda olmalı");
            }
        }
    }
}

/// Arrival time: eikonal equation |∇T| = 1 / c, c = √(g·h) (long-wave speed),
/// first-order fast marching (Sethian 1996, PNAS 93(4), 1591–1595; update rule:
/// Sethian 1999, "Level Set Methods and Fast Marching Methods", 2nd ed.,
/// Cambridge, Chapter 8). Longitude-latitude grid: cell sides dx = R·cos φ·Δλ,
/// dy = R·Δφ; 4 neighbours, two-directional (quadratic equation) update.
/// Accuracy in the unit test: at constant depth from a point source, against
/// the analytic time, < 1% along the axes and +0.66% on the 45° diagonal
/// (docs/bilim.md 7.10).
pub mod travel {
    use std::cmp::Ordering;
    use std::collections::BinaryHeap;
    use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

    /// Gravitational acceleration (m/s²).
    pub const G: f64 = 9.81;
    const R_M: f64 = 6_371_008.8;

    /// Computation grid: row by row, north to south; `depth` (m) NaN = land.
    pub struct Grid<'a> {
        pub west: f64,
        pub north: f64,
        pub cell: f64,
        pub width: usize,
        pub height: usize,
        pub depth: &'a [f32],
        /// Wraps around in longitude if the grid covers 360°.
        pub wrap: bool,
    }

    #[derive(PartialEq)]
    struct Item(f64, usize);
    impl Eq for Item {}
    impl PartialOrd for Item {
        fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
            Some(self.cmp(o))
        }
    }
    impl Ord for Item {
        fn cmp(&self, o: &Self) -> Ordering {
            // Smallest time first (BinaryHeap yields the largest).
            o.0.total_cmp(&self.0).then(o.1.cmp(&self.1))
        }
    }

    /// `seeds`: (cell, start time in s). `t_max`: nothing is computed beyond
    /// this time (stays INFINITY). Cancelled: `None`.
    pub fn compute(
        g: &Grid,
        seeds: &[(usize, f64)],
        t_max: f64,
        cancel: &AtomicBool,
    ) -> Option<Vec<f32>> {
        let n = g.width * g.height;
        assert_eq!(g.depth.len(), n);
        let mut t = vec![f64::INFINITY; n];
        let mut done = vec![false; n];
        let mut heap = BinaryHeap::new();
        for &(i, t0) in seeds {
            if g.depth[i].is_finite() && t0 < t[i] {
                t[i] = t0;
                heap.push(Item(t0, i));
            }
        }
        let dy = R_M * g.cell.to_radians();
        let dx_row: Vec<f64> = (0..g.height)
            .map(|r| {
                let lat = g.north - (r as f64 + 0.5) * g.cell;
                (R_M * lat.to_radians().cos() * g.cell.to_radians()).max(1.0)
            })
            .collect();
        let mut steps = 0u64;
        while let Some(Item(ti, i)) = heap.pop() {
            if done[i] || ti > t[i] {
                continue;
            }
            done[i] = true;
            if ti > t_max {
                break;
            }
            steps += 1;
            if steps.is_multiple_of(1 << 16) && cancel.load(AtomicOrdering::Relaxed) {
                return None;
            }
            let (r, c) = (i / g.width, i % g.width);
            let mut nb = [usize::MAX; 4];
            if c > 0 {
                nb[0] = i - 1;
            } else if g.wrap {
                nb[0] = i + g.width - 1;
            }
            if c + 1 < g.width {
                nb[1] = i + 1;
            } else if g.wrap {
                nb[1] = i + 1 - g.width;
            }
            if r > 0 {
                nb[2] = i - g.width;
            }
            if r + 1 < g.height {
                nb[3] = i + g.width;
            }
            for &j in &nb {
                if j == usize::MAX || done[j] || !g.depth[j].is_finite() {
                    continue;
                }
                let tj = update(g, &t, &done, j, dx_row[j / g.width], dy);
                if tj < t[j] {
                    t[j] = tj;
                    heap.push(Item(tj, j));
                }
            }
        }
        Some(t.into_iter().map(|v| v as f32).collect())
    }

    /// Speed of the cell (m/s); 0 on land.
    pub fn speed(depth_m: f32) -> f64 {
        if depth_m.is_finite() && depth_m > 0.0 {
            (G * f64::from(depth_m)).sqrt()
        } else {
            0.0
        }
    }

    /// First-order upwind update: from the accepted neighbours, ((T − a)/dx)² +
    /// ((T − b)/dy)² = 1/c².
    fn update(g: &Grid, t: &[f64], done: &[bool], j: usize, dx: f64, dy: f64) -> f64 {
        let (r, c) = (j / g.width, j % g.width);
        let val = |k: usize| if done[k] { t[k] } else { f64::INFINITY };
        let left = if c > 0 {
            val(j - 1)
        } else if g.wrap {
            val(j + g.width - 1)
        } else {
            f64::INFINITY
        };
        let right = if c + 1 < g.width {
            val(j + 1)
        } else if g.wrap {
            val(j + 1 - g.width)
        } else {
            f64::INFINITY
        };
        let up = if r > 0 {
            val(j - g.width)
        } else {
            f64::INFINITY
        };
        let down = if r + 1 < g.height {
            val(j + g.width)
        } else {
            f64::INFINITY
        };
        let a = left.min(right);
        let b = up.min(down);
        let f = 1.0 / speed(g.depth[j]);
        let one = (a + dx * f).min(b + dy * f);
        if !a.is_finite() || !b.is_finite() {
            return one;
        }
        // Two-directional solution: (1/dx² + 1/dy²)T² − 2(a/dx² + b/dy²)T +
        // (a²/dx² + b²/dy² − f²) = 0.
        let (ax, by) = (1.0 / (dx * dx), 1.0 / (dy * dy));
        let qa = ax + by;
        let qb = -2.0 * (a * ax + b * by);
        let qc = a * a * ax + b * b * by - f * f;
        let disc = qb * qb - 4.0 * qa * qc;
        if disc < 0.0 {
            return one;
        }
        let tt = (-qb + disc.sqrt()) / (2.0 * qa);
        if tt >= a.max(b) { tt.min(one) } else { one }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn constant_depth_analytic() {
            // 601 × 601 grid with 0.02° cells on the equator, 4000 m depth,
            // point source in the centre.
            let (w, h) = (601usize, 601usize);
            let depth = vec![4000.0f32; w * h];
            let g = Grid {
                west: -6.01,
                north: 6.01,
                cell: 0.02,
                width: w,
                height: h,
                depth: &depth,
                wrap: false,
            };
            let mid = 300 * w + 300;
            let t = compute(&g, &[(mid, 0.0)], f64::INFINITY, &AtomicBool::new(false)).unwrap();
            let c = speed(4000.0);
            let cell_m = R_M * 0.02f64.to_radians();
            // East: 250 cells (latitude 0, cos ≈ 1).
            let east = f64::from(t[300 * w + 550]);
            let exact = 250.0 * cell_m / c;
            assert!((east / exact - 1.0).abs() < 0.01, "doğu {east} / {exact}");
            // South.
            let south = f64::from(t[550 * w + 300]);
            assert!(
                (south / exact - 1.0).abs() < 0.01,
                "güney {south} / {exact}"
            );
            // Diagonal (45°): small excess with the two-directional update.
            let diag = f64::from(t[(300 + 177) * w + 300 + 177]);
            let exact_d = 177.0 * 2f64.sqrt() * cell_m / c;
            // Measured: 1.0066 (2026-11-23).
            assert!(
                diag >= exact_d * 0.99 && diag < exact_d * 1.02,
                "köşegen {diag} / {exact_d}"
            );
        }

        #[test]
        fn land_barrier_and_wrapping() {
            // 10 × 3 grid, a land column in the middle (gap only in the bottom
            // row), wrap-around on: source on the left, the shortest way across
            // is through the wrap.
            let (w, h) = (10usize, 3usize);
            let mut depth = vec![1000.0f32; w * h];
            for r in 0..2 {
                depth[r * w + 5] = f32::NAN;
            }
            let g = Grid {
                west: 0.0,
                north: 1.0,
                cell: 0.1,
                width: w,
                height: h,
                depth: &depth,
                wrap: true,
            };
            let t = compute(&g, &[(0, 0.0)], f64::INFINITY, &AtomicBool::new(false)).unwrap();
            assert!(t[5].is_infinite());
            // Column 9, adjacent to the source through the wrap.
            let one = (R_M * 0.1f64.to_radians() * (0.95f64).to_radians().cos()) / speed(1000.0);
            assert!((f64::from(t[9]) / one - 1.0).abs() < 0.01);
            // Cancellation.
            let stop = AtomicBool::new(true);
            let big = vec![1000.0f32; 512 * 256];
            let gb = Grid {
                west: 0.0,
                north: 1.0,
                cell: 0.01,
                width: 512,
                height: 256,
                depth: &big,
                wrap: false,
            };
            assert!(compute(&gb, &[(0, 0.0)], f64::INFINITY, &stop).is_none());
        }
    }
}

/// Near-field tsunami runup height. Riquelme, S., Fuentes, M., Hayes, G. P.,
/// Campos, J. (2015), "A rapid estimation of near-field tsunami runup", JGR
/// Solid Earth 120, 6487–6500, doi:10.1002/2015JB012218 (CC BY-NC-ND;
/// data/raw/papers/). Extension of the Synolakis (1987) solitary wave runup law
/// to a multi-slope beach (Kânoğlu & Synolakis 1998; Fuentes et al. 2015).
///
/// Validity (paper): subduction zones with a well-defined geometry, near field;
/// strike-slip faults, islands, bays and estuaries are OUT of scope; single
/// (first) wave, no breaking / friction / resonance. In the paper's tests the
/// maximum runup is mostly close to the observation (Peru 2001: 8 / 8.2 m;
/// Pisco 2007: 9.2 / 10.1 m; Tokachi 2003: 6 / 4.4 m). Shown in the application
/// as a "rough estimate".
pub mod runup {
    /// Eq. (3): maximum runup R (m). `h`: largest height of the first wave
    /// (maximum of the Okada vertical displacement, m), `d`: mean ocean depth
    /// (m), `slope`: slope |b| of the shelf segment nearest the coast
    /// (dimensionless, e.g. 0.0027). R = 2.831 H (H/d)^¼ (1 + H/d)^¼ |b|^(−½).
    pub fn max_runup(h: f64, d: f64, slope: f64) -> f64 {
        if h <= 0.0 || d <= 0.0 || slope <= 0.0 {
            return 0.0;
        }
        let r = h / d;
        2.831 * h * r.powf(0.25) * (1.0 + r).powf(0.25) / slope.abs().sqrt()
    }

    /// Along-coast decay in Eq. (2) (Lorentzian): f(p) = 1 / (1 + (2p/L)²), `p`
    /// (km) distance along the coast from the highest point, `l` (km) fault
    /// length. If the incoming wave angle is unknown, θ = 90° (the paper's
    /// "worst case" suggestion): p₀ = α·y, α = √(1 + H/d).
    pub fn along_coast(p_km: f64, l_km: f64) -> f64 {
        1.0 / (1.0 + (2.0 * p_km / l_km).powi(2))
    }

    /// α = √(1 + H/d) (Eq. 2).
    pub fn alpha(h: f64, d: f64) -> f64 {
        (1.0 + h / d).sqrt()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn equation_3_and_lorentz() {
            // By hand: 2.831 · 2 · (5e-4)^¼ · (1.0005)^¼ / √0.0027 = 16.2961 m.
            let r = max_runup(2.0, 4000.0, 0.0027);
            assert!((r - 16.296_14).abs() < 1e-4, "{r}");
            // Grows with H to the power 5/4 through (H/d)^¼.
            let r2 = max_runup(4.0, 4000.0, 0.0027);
            assert!((r2 / r - 2f64.powf(1.25) * ((1.001f64 / 1.0005).powf(0.25))).abs() < 1e-9);
            assert_eq!(max_runup(0.0, 4000.0, 0.003), 0.0);
            // f(50 km; L = 200 km) = 1 / (1 + 0,25) = 0,8.
            assert!((along_coast(50.0, 200.0) - 0.8).abs() < 1e-12);
            assert_eq!(along_coast(0.0, 100.0), 1.0);
        }
    }
}

/// Tsunami source from the earthquake: uniform-slip finite fault
/// (`source::Fault`, the same plane as the application's shaking computation)
/// and surface vertical displacement with Okada (1985) (passive generation: the
/// sea surface follows the seafloor; the approach of Riquelme et al. 2015).
pub mod source {
    use super::okada85;
    use crate::quake::Quake;
    use crate::rupture::Rupture;
    use crate::source::Fault;
    use rayon::prelude::*;

    /// Choice of the peak point: with uniform slip the uplift along the trench
    /// is almost constant, but if the top edge is shallow the narrow crest
    /// fluctuates by ±10% on the grid (Tōhoku Mw 9, 2′: 4.3–5.0 m). So that the
    /// peak does not land on a random end, the cell nearest the epicentre is
    /// taken among those above 90% of the maximum.
    pub const PEAK_FRACTION: f64 = 0.9;

    /// Shear modulus (Pa): same as Riquelme et al. (2015) (30 GPa; p. 6492).
    pub const SHEAR_MODULUS_PA: f64 = 3.0e10;

    /// Seismic moment (N·m): Hanks & Kanamori (1979), M0 = 10^(1.5 Mw + 9.05)
    /// (docs/bilim.md, moment relation).
    pub fn moment(mw: f64) -> f64 {
        10f64.powf(1.5 * mw + 9.05)
    }

    /// Mean slip D = M0 / (μ A) (m); `area_km2` is the fault area.
    pub fn mean_slip(mw: f64, area_km2: f64) -> f64 {
        moment(mw) / (SHEAR_MODULUS_PA * area_km2 * 1e6)
    }

    /// Vertical displacement grid (longitude-latitude, row by row from the
    /// north).
    #[derive(Clone, Debug)]
    pub struct Uplift {
        pub west: f64,
        pub north: f64,
        pub cell: f64,
        pub width: usize,
        pub height: usize,
        /// uz (m), positive up.
        pub uz: Vec<f32>,
        /// Largest |uz| (m), its sign (+1 uplift / −1 subsidence) and its
        /// position (longitude, latitude): the cell nearest the epicentre among
        /// those reaching [`PEAK_FRACTION`] of the maximum.
        pub h_max: f64,
        pub sign: f64,
        pub at: (f64, f64),
        /// Mean slip (m).
        pub slip: f64,
    }

    /// uz on a grid of `cell` degrees around the surface projection of the
    /// fault (`margin_km` on every side). Okada coordinates: x along strike, y
    /// 90° counterclockwise from strike (the up-dip direction), origin at the
    /// start of the BOTTOM edge, d = top edge depth + W sin δ. U1 = D
    /// cos(rake), U2 = D sin(rake) (Okada: U2 > 0 hanging wall up = reverse
    /// faulting).
    pub fn uplift(q: &Quake, rupture: &Rupture, cell: f64, margin_km: f64) -> Uplift {
        // Multi-segment rupture: each segment is a separate Okada source with
        // the same mean slip (over the total area); displacements are summed
        // (linear elasticity).
        let area: f64 = rupture.segments.iter().map(|f| f.length * f.width).sum();
        let slip = mean_slip(q.mw, area);
        let rake = q.rake.to_radians();
        let u = [slip * rake.cos(), slip * rake.sin(), 0.0];
        struct Seg {
            s: [f64; 2],
            dvec: [f64; 2],
            origin: [f64; 2],
            depth_bottom: f64,
            dip: f64,
            length: f64,
            width: f64,
        }
        let segs: Vec<Seg> = rupture
            .segments
            .iter()
            .map(|f| {
                let (s, dvec) = Fault::axes(f.strike);
                let (sd, cd) = f.dip.to_radians().sin_cos();
                let top = f.top_start();
                let horiz = f.width * cd;
                Seg {
                    s,
                    dvec,
                    origin: [top[0] + dvec[0] * horiz, top[1] + dvec[1] * horiz],
                    depth_bottom: f.ztor + f.width * sd,
                    dip: f.dip,
                    length: f.length,
                    width: f.width,
                }
            })
            .collect();
        // Bounding box: projected corners of all segments ± margin.
        let corners: Vec<(f64, f64)> = rupture
            .segments
            .iter()
            .flat_map(|f| f.surface_outline_lonlat())
            .collect();
        let km_deg = 111.195;
        let lat_mid = corners.iter().map(|c| c.1).sum::<f64>() / corners.len() as f64;
        let pad_lat = margin_km / km_deg;
        let pad_lon = margin_km / (km_deg * lat_mid.to_radians().cos().max(0.05));
        // Longitudes are kept continuous relative to the epicentre (near 180°).
        let unwrap = |lon: f64| {
            let mut d = lon - q.epicenter.0;
            d -= 360.0 * (d / 360.0).round();
            q.epicenter.0 + d
        };
        let west = corners
            .iter()
            .map(|c| unwrap(c.0))
            .fold(f64::INFINITY, f64::min)
            - pad_lon;
        let east = corners
            .iter()
            .map(|c| unwrap(c.0))
            .fold(f64::NEG_INFINITY, f64::max)
            + pad_lon;
        let south = corners.iter().map(|c| c.1).fold(f64::INFINITY, f64::min) - pad_lat;
        let north = corners
            .iter()
            .map(|c| c.1)
            .fold(f64::NEG_INFINITY, f64::max)
            + pad_lat;
        let west = (west / cell).floor() * cell;
        let north = (north / cell).ceil() * cell;
        let width = ((east - west) / cell).ceil() as usize;
        let height = ((north - south) / cell).ceil() as usize;
        let mut uz = vec![0f32; width * height];
        uz.par_chunks_mut(width).enumerate().for_each(|(r, row)| {
            let lat = north - (r as f64 + 0.5) * cell;
            for (c, out) in row.iter_mut().enumerate() {
                let lon = west + (c as f64 + 0.5) * cell;
                let (p, _) = rupture.lonlat_to_local((lon, lat));
                let v: f64 = segs
                    .iter()
                    .map(|g| {
                        let rel = [p[0] - g.origin[0], p[1] - g.origin[1]];
                        let x = rel[0] * g.s[0] + rel[1] * g.s[1];
                        let y = -(rel[0] * g.dvec[0] + rel[1] * g.dvec[1]);
                        okada85::displacement(
                            x,
                            y,
                            g.depth_bottom,
                            g.dip,
                            g.length,
                            g.width,
                            u,
                            okada85::POISSON_SOLID,
                        )[2]
                    })
                    .sum();
                *out = v as f32;
            }
        });
        let h_max = uz.iter().fold(0.0f64, |m, v| m.max(f64::from(v.abs())));
        let (mut at, mut best, mut sign) = (q.epicenter, f64::INFINITY, 1.0);
        for r in 0..height {
            let lat = north - (r as f64 + 0.5) * cell;
            for c in 0..width {
                let v = f64::from(uz[r * width + c]);
                if v.abs() >= PEAK_FRACTION * h_max {
                    let lon = west + (c as f64 + 0.5) * cell;
                    let km = crate::geo::distance_azimuth(q.epicenter, (lon, lat)).0;
                    if km < best {
                        (best, at, sign) = (km, (lon, lat), v.signum());
                    }
                }
            }
        }
        Uplift {
            west,
            north,
            cell,
            width,
            height,
            uz,
            h_max,
            sign,
            at,
            slip,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::quake::{FaultType, Quake, Setting};

        fn thrust() -> Quake {
            let mut q = Quake::new((143.0, 38.0));
            q.mw = 8.0;
            q.depth_km = 20.0;
            q.strike = 0.0; // to the north; dip to the east (clockwise from strike)
            q.dip = 15.0;
            q.rake = 90.0;
            q.fault = FaultType::Reverse;
            q.setting = Setting::Interface;
            q
        }

        #[test]
        fn reverse_fault_hanging_wall_rises() {
            let q = thrust();
            let f = Rupture::from_quake(&q);
            let up = uplift(&q, &f, 0.05, 100.0);
            // Strike north, dip east: the fault deepens eastwards, the hanging
            // wall (the uplifted part) is east of the top edge, above the
            // fault.
            let top = f.segments[0].top_edge_lonlat();
            let top_lon = (top[0].0 + top[1].0) / 2.0;
            let max_pos = up.uz.iter().cloned().fold(f32::MIN, f32::max);
            let max_neg = up.uz.iter().cloned().fold(f32::MAX, f32::min);
            assert!(max_pos > 0.5, "yükselme yok: {max_pos}");
            assert!(
                f64::from(max_pos) >= f64::from(-max_neg),
                "{max_pos} {max_neg}"
            );
            assert!(
                up.at.0 > top_lon - 0.05,
                "en büyük yükselme üst kenarın batısında: {:?} / {top_lon}",
                up.at
            );
            // Mean slip is plausible (Mw 8, A ~ WC94).
            assert!(up.slip > 1.0 && up.slip < 20.0, "{}", up.slip);
        }

        #[test]
        fn moment_hk79() {
            // Mw 9.0 → 10^(13.5 + 9.05) = 3.548e22 N·m.
            assert!((moment(9.0) / 3.548_133_9e22 - 1.0).abs() < 1e-6);
        }
    }
}

/// Scenario forecast: trigger, source, near-field runup, arrival times
/// (docs/bilim.md 7.10). Depth is passed as a window (the application and the
/// data tool fill it with their own readers).
pub mod forecast {
    use super::{coast::CoastPoint, runup, source, travel, trigger};
    use crate::geo;
    use crate::quake::Quake;
    use crate::rupture::Rupture;
    use std::sync::atomic::AtomicBool;

    /// Source cell threshold: SAME sign as the largest displacement and |uz| ≥
    /// this fraction × H (FMM seeds and the "under the sea" check). ASSUMPTION
    /// (25%): 10% without regard to sign also counted the ~1 m subsidence at
    /// the coast in Tōhoku as source and gave an arrival of 0 min there
    /// (2026-11-23).
    pub const SOURCE_FRACTION: f64 = 0.25;
    /// Isobath (m) and search distance (km) for the shelf slope. ASSUMPTION:
    /// mean slope from the coast to the 200 m isobath instead of Riquelme's
    /// "segment nearest the coast".
    pub const SHELF_DEPTH_M: f64 = 200.0;
    pub const SHELF_SEARCH_KM: f64 = 300.0;
    /// Near field: limit of the distance perpendicular to strike (km).
    /// ASSUMPTION.
    pub const NEAR_ACROSS_KM: f64 = 300.0;
    /// Plausible range of the slope (Riquelme: 1°–2° wedge; shelf example
    /// 0.0027).
    pub const SLOPE_MIN: f64 = 5e-4;
    pub const SLOPE_MAX: f64 = 0.1;
    /// Sheltered coast check (2026-11-24): on the great circle from the coastal
    /// point to the nearest source cell AT SEA (|uz| ≥ 25% H,
    /// [`SOURCE_FRACTION`]; thinned with 0.25° buckets), after skipping the
    /// first `SHELTER_SKIP_KM`, at least `SHELTER_LAND_KM` of uninterrupted
    /// land means the coast does not see the source directly (inside a bay /
    /// gulf, behind a peninsula, opposite coast). Riquelme et al. (2015) treat
    /// bays and estuaries as out of scope; NO near-field height is given for
    /// these coasts (only threat and arrival, as in the far field). The
    /// criterion itself is an ASSUMPTION: shoreline roughness on the 1′ grid (5
    /// km) and small islets (< 5 km) are ignored.
    pub const SHELTER_SKIP_KM: f64 = 5.0;
    pub const SHELTER_LAND_KM: f64 = 20.0;

    /// Small island limit (km): "small island" if the larger of the east-west
    /// and north-south extents of the landmass is below this (2026-11-24).
    /// Riquelme et al. (2015) treat islands as out of scope; PTWC (IOC TS 135,
    /// Part II) notes that coastal amplitude forecasts are too high on small
    /// islands (< 30 km). NO near-field height is given for the coasts of these
    /// islands.
    pub const SMALL_ISLAND_KM: f64 = 30.0;

    /// Is the landmass of the land cell `start` a small island: bounded flood
    /// fill; `false` as soon as the extent exceeds [`SMALL_ISLAND_KM`] or it
    /// touches the window edge (it may be part of a continent).
    fn small_land(depth: &Depth, start: usize) -> bool {
        let (w, h) = (depth.width, depth.height);
        let land = |i: usize| !depth.depth[i].is_finite();
        let km = depth.cell * geo::deg_to_km(1.0);
        let lat = depth.north - ((start / w) as f64 + 0.5) * depth.cell;
        let ew_km = km * lat.to_radians().cos().max(0.05);
        let mut seen = std::collections::HashSet::from([start]);
        let mut stack = vec![start];
        let (r, c) = (start / w, start % w);
        let (mut r0, mut r1, mut c0, mut c1) = (r, r, c, c);
        while let Some(i) = stack.pop() {
            let (r, c) = (i / w, i % w);
            if r == 0 || c == 0 || r + 1 == h || c + 1 == w {
                return false;
            }
            (r0, r1, c0, c1) = (r0.min(r), r1.max(r), c0.min(c), c1.max(c));
            let ns = (r1 - r0 + 1) as f64 * km;
            let ew = (c1 - c0 + 1) as f64 * ew_km;
            if ns.max(ew) >= SMALL_ISLAND_KM {
                return false;
            }
            for j in [i - w, i + w, i - 1, i + 1] {
                if land(j) && seen.insert(j) {
                    stack.push(j);
                }
            }
        }
        true
    }

    /// Do all land cells adjacent to the coastal point (a sea cell) belong to
    /// small islands.
    fn on_small_island(depth: &Depth, pt: (f64, f64)) -> bool {
        let Some(i) = depth.index(pt.0, pt.1) else {
            return false;
        };
        let (w, h) = (depth.width as i64, depth.height as i64);
        let (r, c) = ((i / depth.width) as i64, (i % depth.width) as i64);
        let mut any = false;
        for dr in -1..=1 {
            for dc in -1..=1 {
                let (nr, nc) = (r + dr, c + dc);
                if nr < 0 || nc < 0 || nr >= h || nc >= w {
                    continue;
                }
                let j = (nr * w + nc) as usize;
                if !depth.depth[j].is_finite() {
                    if !small_land(depth, j) {
                        return false;
                    }
                    any = true;
                }
            }
        }
        any
    }

    /// Does the coastal point fail to see the source at sea directly (see
    /// [`SHELTER_SKIP_KM`]); `target`: nearest source cell. Samples outside the
    /// window do not count as land.
    pub fn sheltered(depth: &Depth, from: (f64, f64), target: (f64, f64)) -> bool {
        let (km, az) = geo::distance_azimuth(from, target);
        let step = 1.0;
        let (mut x, mut land) = (SHELTER_SKIP_KM, 0.0);
        while x < km {
            let p = geo::destination(from, az, x);
            match depth.index(p.0, p.1) {
                Some(i) if !depth.depth[i].is_finite() => {
                    land += step;
                    if land >= SHELTER_LAND_KM {
                        return true;
                    }
                }
                _ => land = 0.0,
            }
            x += step;
        }
        false
    }

    /// Depth window (m; NaN land), longitude-latitude, row by row from the
    /// north.
    pub struct Depth<'a> {
        pub west: f64,
        pub north: f64,
        pub cell: f64,
        pub width: usize,
        pub height: usize,
        pub depth: &'a [f32],
        pub wrap: bool,
    }

    impl Depth<'_> {
        pub fn index(&self, lon: f64, lat: f64) -> Option<usize> {
            let mut dl = lon - self.west;
            if self.wrap {
                dl = dl.rem_euclid(360.0);
            } else if dl < 0.0 {
                // If the window crosses 180° the longitude is tried with +360.
                dl += 360.0;
            }
            let c = (dl / self.cell).floor();
            let r = ((self.north - lat) / self.cell).floor();
            if c < 0.0 || r < 0.0 || c >= self.width as f64 || r >= self.height as f64 {
                return None;
            }
            Some(r as usize * self.width + c as usize)
        }

        pub fn at(&self, lon: f64, lat: f64) -> Option<f64> {
            let v = self.depth[self.index(lon, lat)?];
            v.is_finite().then_some(f64::from(v))
        }

        pub fn center(&self, i: usize) -> (f64, f64) {
            let (r, c) = (i / self.width, i % self.width);
            (
                self.west + (c as f64 + 0.5) * self.cell,
                self.north - (r as f64 + 0.5) * self.cell,
            )
        }
    }

    /// Result for one coastal point.
    #[derive(Clone, Copy, Debug)]
    pub struct CoastResult {
        /// Index in the `coast` list.
        pub point: usize,
        /// First arrival (s); INFINITY if unreachable.
        pub eta_s: f64,
        /// Near-field runup (m); `None` in the far field and on sheltered
        /// coasts.
        pub runup_m: Option<f64>,
        /// Coast in the near field that does not see the source directly
        /// ([`sheltered`]): no height is given.
        pub sheltered: bool,
        /// In the near field, coast of a small island ([`SMALL_ISLAND_KM`]): no
        /// height is given.
        pub small_island: bool,
        /// Is it in the PTWC threat area.
        pub threat: bool,
    }

    /// The forecast.
    #[derive(Clone, Debug)]
    pub struct Forecast {
        pub assessment: trigger::Assessment,
        /// Source (only if "under the sea" and Mw ≥ 6.5).
        pub h_max: f64,
        pub at: (f64, f64),
        pub slip: f64,
        pub d: f64,
        pub slope: f64,
        pub r0: f64,
        pub coast: Vec<CoastResult>,
        /// Arrival time grid of the window (s; same cells as `depth`; empty if
        /// the source is not at sea).
        pub eta: Vec<f32>,
    }

    /// `depth`: window covering the surroundings of the source and the threat
    /// area. `coast`: all coastal points (those outside the window are
    /// skipped). Cancelled: `None`.
    pub fn compute(
        q: &Quake,
        depth: &Depth,
        coast: &[CoastPoint],
        t_max_s: f64,
        cancel: &AtomicBool,
    ) -> Option<Forecast> {
        let fault = Rupture::from_quake(q);
        let up = source::uplift(q, &fault, depth.cell.max(1.0 / 60.0), 50.0);
        // Source cells: |uz| ≥ SOURCE_FRACTION · H with the sign of H, at sea.
        let mut seeds = Vec::new();
        let thr = SOURCE_FRACTION * up.h_max;
        let sign = up.sign;
        for r in 0..up.height {
            for c in 0..up.width {
                let v = f64::from(up.uz[r * up.width + c]) * sign;
                if v < thr || up.h_max <= 0.0 {
                    continue;
                }
                let lon = up.west + (c as f64 + 0.5) * up.cell;
                let lat = up.north - (r as f64 + 0.5) * up.cell;
                if let Some(i) = depth.index(lon, lat)
                    && depth.depth[i].is_finite()
                {
                    seeds.push((i, 0.0));
                }
            }
        }
        seeds.sort_unstable_by_key(|s| s.0);
        seeds.dedup_by_key(|s| s.0);
        let assessment = trigger::assess(q.mw, q.depth_km, !seeds.is_empty(), q.epicenter);
        let empty = Forecast {
            assessment,
            h_max: up.h_max,
            at: up.at,
            slip: up.slip,
            d: f64::NAN,
            slope: f64::NAN,
            r0: 0.0,
            coast: Vec::new(),
            eta: Vec::new(),
        };
        // In the Mediterranean (NEAMTWS) a threat is possible from Mw 5.5.
        let threat = matches!(assessment, trigger::Assessment::Threat { .. });
        if seeds.is_empty() || (q.mw < 6.5 && !threat) {
            return Some(empty);
        }
        // The height chain (H, d, b, R0, along-coast decay) follows the method
        // of Riquelme et al. (2015): "given any moment tensor, we assume fault
        // dimensions from Blaser et al. [2010] with uniform slip" (JGR 120, p.
        // 6493); the formula was calibrated with this source. If the rupture
        // size given by the user / the built-in scenario (e.g. ShakeMap) is
        // smaller, slip and H grow and R0 is overestimated (Tōhoku 435 × 191
        // km: H 8.5 m, R0 74 m; observed maximum 38.6 m, docs/dogrulama.md
        // 2026-11-28). Arrival times, source cells and the peak position (d,
        // shelf slope, position along the coast) still come from the actual
        // rupture (`up`): with the small Blaser plane placed around the
        // hypocentre, its peak moved towards the coast, d dropped and R0 was
        // inflated (Maule built-in scenario: d 1530 → 320 m, R0 15 → 31 m).
        // Only H (and the L of the along-coast decay) is taken from the
        // Riquelme source. Only for the subduction interface: that is the
        // paper's scope and calibration; for crustal events (Noto) the Blaser
        // size gave R0 57 m in shallow water (observed 6.6 m), so the
        // application's own plane is used there as before.
        let rq = if q.setting == crate::quake::Setting::Interface {
            riquelme_quake(q)
        } else {
            *q
        };
        let rfault = Rupture::from_quake(&rq);
        let up_r = source::uplift(&rq, &rfault, depth.cell.max(1.0 / 60.0), 50.0);
        // d: depth at the largest uplift; if that is on land, the median of the
        // seeds.
        let d = depth.at(up.at.0, up.at.1).unwrap_or_else(|| {
            let mut v: Vec<f32> = seeds.iter().map(|s| depth.depth[s.0]).collect();
            v.sort_by(f32::total_cmp);
            f64::from(v[v.len() / 2])
        });
        let d = d.max(50.0);
        // Nearest coastal point and shelf slope.
        let near = coast
            .iter()
            .map(|p| geo::distance_azimuth(up.at, (f64::from(p.lon), f64::from(p.lat))))
            .enumerate()
            .min_by(|a, b| a.1.0.total_cmp(&b.1.0));
        let slope = near.map_or(SLOPE_MIN, |(k, (km, _))| {
            let p = &coast[k];
            let start = (f64::from(p.lon), f64::from(p.lat));
            let d0 = f64::from(p.depth_m);
            // Search for the 200 m isobath from the coast towards the source in
            // 1 km steps.
            let toward = geo::distance_azimuth(start, up.at).1;
            let mut found = None;
            let lim = SHELF_SEARCH_KM.min(km.max(1.0));
            let mut x = 1.0;
            while x <= lim {
                let pt = geo::destination(start, toward, x);
                if let Some(dd) = depth.at(pt.0, pt.1)
                    && dd >= SHELF_DEPTH_M
                {
                    found = Some((dd - d0) / (x * 1000.0));
                    break;
                }
                x += 1.0;
            }
            found
                .unwrap_or_else(|| (d - d0).max(1.0) / (km.max(1.0) * 1000.0))
                .clamp(SLOPE_MIN, SLOPE_MAX)
        });
        let r0 = runup::max_runup(up_r.h_max, d, slope);
        let alpha = runup::alpha(up_r.h_max, d);
        // Arrival times.
        let g = travel::Grid {
            west: depth.west,
            north: depth.north,
            cell: depth.cell,
            width: depth.width,
            height: depth.height,
            depth: depth.depth,
            wrap: depth.wrap,
        };
        let eta = travel::compute(&g, &seeds, t_max_s, cancel)?;
        let (sx, sy) = {
            let a = fault.strike.to_radians();
            (a.sin(), a.cos())
        };
        // Targets for sheltered coasts: source cells are thinned to one
        // representative per 0.25° bucket (keeps the nearest cell search
        // cheap).
        let targets: Vec<(f64, f64)> = {
            let mut keys = std::collections::HashSet::new();
            seeds
                .iter()
                .map(|s| depth.center(s.0))
                .filter(|c| keys.insert(((c.0 * 4.0).floor() as i64, (c.1 * 4.0).floor() as i64)))
                .collect()
        };
        let threat_radius = match assessment {
            trigger::Assessment::Threat { radius_km } => Some(radius_km),
            _ => None,
        };
        let mut out = Vec::new();
        for (k, p) in coast.iter().enumerate() {
            let pt = (f64::from(p.lon), f64::from(p.lat));
            let Some(i) = depth.index(pt.0, pt.1) else {
                continue;
            };
            let t = f64::from(eta[i]);
            if !t.is_finite() {
                continue;
            }
            let (km, az) = geo::distance_azimuth(up.at, pt);
            let a = az.to_radians();
            let (ex, ny) = (km * a.sin(), km * a.cos());
            let along = ex * sx + ny * sy;
            let across = (ex * sy - ny * sx).abs();
            let near =
                across <= NEAR_ACROSS_KM && fault.fault != crate::quake::FaultType::StrikeSlip;
            let shelter = near && {
                let target = targets
                    .iter()
                    .min_by(|a, b| geo::distance_km(pt, **a).total_cmp(&geo::distance_km(pt, **b)))
                    .copied()
                    .unwrap_or(up.at);
                sheltered(depth, pt, target)
            };
            let island = near && !shelter && on_small_island(depth, pt);
            let runup_m = (near && !shelter && !island)
                .then(|| r0 * runup::along_coast(alpha * along, rfault.length));
            let threat = match threat_radius {
                Some(Some(r)) => geo::distance_azimuth(q.epicenter, pt).0 <= r,
                Some(None) => t <= trigger::BASIN_ETA_S,
                None => false,
            };
            out.push(CoastResult {
                point: k,
                eta_s: t,
                runup_m,
                sheltered: shelter,
                small_island: island,
                threat,
            });
        }
        Some(Forecast {
            assessment,
            d,
            slope,
            r0,
            h_max: up_r.h_max,
            at: up.at,
            slip: up_r.slip,
            coast: out,
            eta,
        })
    }

    /// Height source of Riquelme et al. (2015): same epicentre, depth, strike /
    /// dip / rake and hypocentre position; single plane, size from Blaser et
    /// al. (2010): log L = −2.81 + 0.62 Mw, log W = −1.79 + 0.45 Mw (km;
    /// Riquelme et al. 2015 JGR 120, p. 6496, "the scaling laws was taken from
    /// Blaser et al. [2010]"). If the width does not fit the interface limit,
    /// `Rupture::from_quake` clips it (as for the application's shaking plane).
    pub fn riquelme_quake(q: &Quake) -> Quake {
        let mut r = *q;
        r.trace = None;
        r.rupture_km = Some([blaser_length_km(q.mw), blaser_width_km(q.mw)]);
        r
    }

    pub fn blaser_length_km(mw: f64) -> f64 {
        10f64.powf(-2.81 + 0.62 * mw)
    }

    pub fn blaser_width_km(mw: f64) -> f64 {
        10f64.powf(-1.79 + 0.45 * mw)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Blaser et al. (2010) in the form given by Riquelme et al. (2015): Mw
        /// 9.1 → L ≈ 679 km, W ≈ 202 km; Mw 8.0 → L ≈ 141 km, W ≈ 65 km.
        #[test]
        fn blaser_dimensions() {
            assert!((blaser_length_km(9.1) - 679.2).abs() < 1.0);
            assert!((blaser_width_km(9.1) - 201.8).abs() < 0.5);
            assert!((blaser_length_km(8.0) - 141.3).abs() < 0.5);
            assert!((blaser_width_km(8.0) - 64.6).abs() < 0.2);
        }

        /// 3° × 1° sea (1′) with a land strip `wall` degrees wide in between
        /// (starting at 1.0°E).
        fn grid(wall: f64) -> Vec<f32> {
            let (w, h) = (180, 60);
            (0..w * h)
                .map(|i| {
                    let lon = (i % w) as f64 / 60.0 + 1.0 / 120.0;
                    if (1.0..1.0 + wall).contains(&lon) {
                        f32::NAN
                    } else {
                        1000.0
                    }
                })
                .collect()
        }

        fn depth(v: &[f32]) -> Depth<'_> {
            Depth {
                west: 0.0,
                north: 1.0,
                cell: 1.0 / 60.0,
                width: 180,
                height: 60,
                depth: v,
                wrap: false,
            }
        }

        /// ~44 km of land between source and coast: sheltered. ~11 km (narrow
        /// peninsula; the wave goes around): NOT sheltered. Land outside the
        /// window does not count.
        #[test]
        fn sheltered_coast() {
            let wide = grid(0.4);
            assert!(sheltered(&depth(&wide), (0.5, 0.5), (2.5, 0.5)));
            let narrow = grid(0.1);
            assert!(!sheltered(&depth(&narrow), (0.5, 0.5), (2.5, 0.5)));
            let sea = grid(0.0);
            assert!(!sheltered(&depth(&sea), (0.5, 0.5), (2.5, 0.5)));
            // Target outside the window (to the north): no land once the path
            // leaves the window.
            assert!(!sheltered(&depth(&sea), (0.5, 0.5), (0.5, 3.0)));
        }

        /// The ~11 km island is small, the ~44 km strip (touching the northern
        /// and southern window edges) is large; the sea cell on the island's
        /// shore is a "small island coast".
        #[test]
        fn tiny_island() {
            let mut v = grid(0.0);
            // 0.1° × 0.1° island (2.0–2.1°E, 0.45–0.55°N).
            for r in 0..60 {
                for c in 0..180 {
                    let lon = c as f64 / 60.0 + 1.0 / 120.0;
                    let lat = 1.0 - (r as f64 + 0.5) / 60.0;
                    if (2.0..2.1).contains(&lon) && (0.45..0.55).contains(&lat) {
                        v[r * 180 + c] = f32::NAN;
                    }
                }
            }
            let d = depth(&v);
            assert!(small_land(&d, d.index(2.05, 0.5).unwrap()));
            assert!(on_small_island(&d, (1.99, 0.5)));
            assert!(!on_small_island(&d, (1.5, 0.5)));
            let wall = grid(0.4);
            let dw = depth(&wall);
            assert!(!small_land(&dw, dw.index(1.2, 0.5).unwrap()));
            assert!(!on_small_island(&dw, (0.99, 0.5)));
        }
    }
}
