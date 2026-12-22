//! Chiou & Youngs (2014) NGA-West2 model, shallow crustal earthquakes.
//!
//! Reference: Chiou, B.S.-J. & Youngs, R.R. (2014). Update of the Chiou and
//! Youngs NGA model for the average horizontal component of peak ground motion
//! and response spectra. Earthquake Spectra 30(3), 1117-1153.
//! doi:10.1193/072813EQS219M
//!
//! Coefficients: USGS nshmp-lib `CY14.csv` (CC0), see the header of `cy14.csv`.
//! Equations carry the numbers of the paper; the port follows the base model of
//! nshmp-lib `ChiouYoungs_2014.java` (public domain) and is tested against
//! pygmm 0.9.1 (`data/test/cy14_ref.csv`).
//!
//! Scope and choices:
//! - Component: RotD50.
//! - Region (2026-11-27): report Appendix A (PEER 2013/07 pp. 75–76, Table A.1)
//!   and p. 30 (the Appendix A coefficients should be used in regions where
//!   regional differences are taken into account):
//!   - Japan and Italy: γ(M) × γ_JP_IT; only for 6.0 < M < 6.9 (report: the
//!     Japanese and Italian earthquakes in the data are in this range and the
//!     factor is valid only there).
//!   - China: γ(M) × γ_WN (from the 2008 Wenchuan data; at every magnitude, the
//!     same CHOICE as pygmm).
//!   - Japan: linear site coefficient φ1_JP and σ2_JP. φ5_JP / φ6_JP (basin)
//!     and the Japan Z1 relation are not used: the basin term is already 0.
//!   - Source check: Table A.1 matches our file at 21 periods (γ_WN at 10 s: 0
//!     according to the report's errata). The PGV row and σ2_JP are not in the
//!     report: nshmp-lib and the authors' NGA-West2 table v5.7 (pygmm) are
//!     identical.
//! - Directivity: Eqs. 3.6–3.8 (PEER 2013/07 p. 24, from the primary source
//!   2026-11-26): f_D = c8 · f_R · f_M · exp(−c8a (M − c8b)²) · ΔDPP, f_R =
//!   max(0, 1 − max(Rrup − 40, 0)/30), f_M = min(1, max(M − 5.5, 0)/0.8); added
//!   to ln y_ref (inside Eq. 11, before the site term; the same place as pygmm
//!   0.9.1). ΔDPP (centred DPP, Chiou & Spudich 2013) is an input
//!   ([`crate::rupture`]); 0 = average directivity (previous behaviour).
//! - No basin term (ΔZ1 = 0: Z1 from Vs30 with the model's own relation).
//! - Vs30 is taken as "estimated" (from the map; deviation term σ3).
//! - Validity (paper; confirmed with the pygmm warnings): Mw 3.5–8.5
//!   strike-slip, 3.5–8.0 reverse/normal; Rrup ≤ 300 km; Ztor 0–20 km; Vs30
//!   180–1500 m/s. Calls outside the limits return `None`.

use super::{Imt, LnMotion};
use crate::quake::FaultType;
use std::sync::LazyLock;

/// Input for one site.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Input {
    pub mw: f64,
    /// Shortest distance to the fault plane (km).
    pub rrup: f64,
    /// Shortest horizontal distance to the surface projection of the fault
    /// (km).
    pub rjb: f64,
    /// Horizontal distance perpendicular to the top edge trace (km); positive
    /// on the hanging wall side.
    pub rx: f64,
    /// Top edge depth of the fault (km).
    pub ztor: f64,
    /// Dip (degrees).
    pub dip: f64,
    pub fault: FaultType,
    /// Average shear-wave velocity of the upper 30 m (m/s).
    pub vs30: f64,
    /// Centred DPP (ΔDPP); 0: average directivity.
    pub dpp: f64,
    /// Regional adjustment (module notes); base model outside Japan, Italy and
    /// China.
    pub region: super::CrustRegion,
}

/// Distance limit of the model (km, Rrup).
pub const MAX_RRUP_KM: f64 = 300.0;

/// Vs30 validity range of the model (m/s), ends included (CY14; pygmm warns at
/// the same limits). If the map value is outside this range, [`crate::shaking`]
/// clamps it to the end and flags this in the result.
pub const VS30_MIN: f64 = 180.0;
pub const VS30_MAX: f64 = 1500.0;

/// Limit of the model's top edge depth (Ztor) (km). Input validation
/// ([`crate::quake::validate`]) blocks a source beyond it; if exceeded, `None`
/// is returned at every site.
pub const ZTOR_MAX_KM: f64 = 20.0;

/// Is it within the published validity range of the model?
pub fn in_range(i: &Input) -> bool {
    let mw_max = if i.fault == FaultType::StrikeSlip {
        8.5
    } else {
        8.0
    };
    (3.5..=mw_max).contains(&i.mw)
        && (0.0..=MAX_RRUP_KM).contains(&i.rrup)
        && (0.0..=ZTOR_MAX_KM).contains(&i.ztor)
        && (VS30_MIN..=VS30_MAX).contains(&i.vs30)
}

#[derive(Clone, Debug)]
struct Coeffs {
    period: Option<f64>, // None: PGA or PGV row
    c1: f64,
    c1a: f64,
    c1b: f64,
    c1c: f64,
    c1d: f64,
    cn: f64,
    cm: f64,
    c3: f64,
    c5: f64,
    chm: f64,
    c6: f64,
    c7: f64,
    c7b: f64,
    c9: f64,
    c9a: f64,
    c9b: f64,
    c11b: f64,
    c8: f64,
    c8a: f64,
    c8b: f64,
    g1: f64,
    g2: f64,
    g3: f64,
    phi1: f64,
    phi2: f64,
    phi3: f64,
    phi4: f64,
    phi5: f64,
    tau1: f64,
    tau2: f64,
    sigma1: f64,
    sigma2: f64,
    sigma3: f64,
    gamma_jp_it: f64,
    gamma_wn: f64,
    phi1_jp: f64,
    sigma2_jp: f64,
}

// Coefficients constant over all periods (paper Table 1).
const C2: f64 = 1.06;
const C4: f64 = -2.1;
const C4A: f64 = -0.5;
const CRB: f64 = 50.0;
const C11: f64 = 0.0;
const PHI6: f64 = 300.0;

struct Table {
    pga: Coeffs,
    pgv: Coeffs,
    /// In increasing order of period.
    sa: Vec<Coeffs>,
}

static TABLE: LazyLock<Table> = LazyLock::new(|| parse(include_str!("cy14.csv")));

fn parse(csv: &str) -> Table {
    let mut lines = csv.lines().filter(|l| !l.trim_start().starts_with('#'));
    let header: Vec<&str> = lines
        .next()
        .expect("başlık")
        .split(',')
        .map(str::trim)
        .collect();
    let col = |name: &str| {
        header
            .iter()
            .position(|h| *h == name)
            .unwrap_or_else(|| panic!("{name} sütunu yok"))
    };
    let idx: Vec<usize> = [
        "c1",
        "c1a",
        "c1b",
        "c1c",
        "c1d",
        "cn",
        "cM",
        "c3",
        "c5",
        "cHM",
        "c6",
        "c7",
        "c7b",
        "c9",
        "c9a",
        "c9b",
        "c11b",
        "cgamma1",
        "cgamma2",
        "cgamma3",
        "phi1",
        "phi2",
        "phi3",
        "phi4",
        "phi5",
        "tau1",
        "tau2",
        "sigma1",
        "sigma2",
        "sigma3",
        "c8",
        "c8a",
        "c8b",
        "gamma_JP_IT",
        "gamma_WN",
        "phi1_JP",
        "sigma2_JP",
    ]
    .iter()
    .map(|n| col(n))
    .collect();
    let (mut pga, mut pgv, mut sa) = (None, None, Vec::new());
    for line in lines.filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = line.split(',').map(str::trim).collect();
        let v = |k: usize| -> f64 { f[idx[k]].parse().expect("sayı") };
        let mut c = Coeffs {
            period: None,
            c1: v(0),
            c1a: v(1),
            c1b: v(2),
            c1c: v(3),
            c1d: v(4),
            cn: v(5),
            cm: v(6),
            c3: v(7),
            c5: v(8),
            chm: v(9),
            c6: v(10),
            c7: v(11),
            c7b: v(12),
            c9: v(13),
            c9a: v(14),
            c9b: v(15),
            c11b: v(16),
            g1: v(17),
            g2: v(18),
            g3: v(19),
            phi1: v(20),
            phi2: v(21),
            phi3: v(22),
            phi4: v(23),
            phi5: v(24),
            tau1: v(25),
            tau2: v(26),
            sigma1: v(27),
            sigma2: v(28),
            sigma3: v(29),
            c8: v(30),
            c8a: v(31),
            c8b: v(32),
            gamma_jp_it: v(33),
            gamma_wn: v(34),
            phi1_jp: v(35),
            sigma2_jp: v(36),
        };
        match f[0] {
            "PGA" => pga = Some(c),
            "PGV" => pgv = Some(c),
            t => {
                c.period = Some(t.parse().expect("periyot"));
                sa.push(c);
            }
        }
    }
    sa.sort_by(|a, b| a.period.partial_cmp(&b.period).expect("sayı"));
    Table {
        pga: pga.expect("PGA satırı"),
        pgv: pgv.expect("PGV satırı"),
        sa,
    }
}

/// Paper Eqs. 4–5: expected Ztor (km) for the magnitude, used for centring.
fn expected_ztor(fault: FaultType, mw: f64) -> f64 {
    let z = if fault == FaultType::Reverse {
        (2.704 - 1.226 * (mw - 5.849).max(0.0)).max(0.0)
    } else {
        (2.673 - 1.136 * (mw - 4.970).max(0.0)).max(0.0)
    };
    z * z
}

/// Computation with a single coefficient row (paper Eqs. 11, 12 and 3.9 / 13).
fn compute(c: &Coeffs, i: &Input) -> LnMotion {
    let m = i.mw;
    // Eq. 11: ln y_ref for reference rock (Vs30 = 1130 m/s).
    let r1 = c.c1 + C2 * (m - 6.0) + ((C2 - c.c3) / c.cn) * (1.0 + (c.cn * (c.cm - m)).exp()).ln();
    let r2 = C4 * (i.rrup + c.c5 * (c.c6 * (m - c.chm).max(0.0)).cosh()).ln();
    use super::CrustRegion;
    // Appendix A: regional anelastic attenuation factor.
    let scale = match i.region {
        CrustRegion::Japan | CrustRegion::Italy if m > 6.0 && m < 6.9 => c.gamma_jp_it,
        CrustRegion::China => c.gamma_wn,
        _ => 1.0,
    };
    let gamma = scale * (c.g1 + c.g2 / (m - c.g3).max(0.0).cosh());
    let r3 = (C4A - C4) * (i.rrup * i.rrup + CRB * CRB).sqrt().ln() + i.rrup * gamma;
    let cosh_m = (2.0 * (m - 4.5).max(0.0)).cosh();
    let cos_d = i.dip.to_radians().cos();
    let dz = i.ztor - expected_ztor(i.fault, m);
    let mut r4 = (c.c7 + c.c7b / cosh_m) * dz + (C11 + c.c11b / cosh_m) * cos_d * cos_d;
    r4 += match i.fault {
        FaultType::Reverse => c.c1a + c.c1c / cosh_m,
        FaultType::Normal => c.c1b + c.c1d / cosh_m,
        FaultType::StrikeSlip => 0.0,
    };
    // Hanging wall effect (Rx ≥ 0); zero for a vertical fault since cos δ = 0.
    let r5 = if i.rx >= 0.0 {
        c.c9 * cos_d
            * (c.c9a + (1.0 - c.c9a) * (i.rx / c.c9b).tanh())
            * (1.0 - (i.rjb * i.rjb + i.ztor * i.ztor).sqrt() / (i.rrup + 1.0))
    } else {
        0.0
    };
    // Eqs. 3.6–3.8: directivity (zero if ΔDPP = 0).
    let r6 = if i.dpp == 0.0 {
        0.0
    } else {
        let f_r = (1.0 - (i.rrup - 40.0).max(0.0) / 30.0).max(0.0);
        let f_m = ((m - 5.5).max(0.0) / 0.8).min(1.0);
        c.c8 * f_r * f_m * (-c.c8a * (m - c.c8b).powi(2)).exp() * i.dpp
    };
    let ln_ref = r1 + r2 + r3 + r4 + r5 + r6;
    let y_ref = ln_ref.exp();

    // Eq. 12: site effect (linear + nonlinear), basin term 0.
    let japan = i.region == CrustRegion::Japan;
    let phi1 = if japan { c.phi1_jp } else { c.phi1 };
    let sl = phi1 * (i.vs30 / 1130.0).ln().min(0.0);
    let snl_base = c.phi2
        * ((c.phi3 * (i.vs30.min(1130.0) - 360.0)).exp() - (c.phi3 * (1130.0 - 360.0)).exp());
    let snl = snl_base * ((y_ref + c.phi4) / c.phi4).ln();
    // Basin term (Eq. 12): φ5·(1 − exp(−ΔZ1/φ6)); Z1 is unknown, so ΔZ1 = 0 (Z1
    // from Vs30 with the model's own relation) → the term is 0.
    let delta_z1 = 0.0;
    let basin = c.phi5 * (1.0 - (-delta_z1 / PHI6).exp());
    let mean = ln_ref + sl + snl + basin;

    // Uncertainty: scaled by the nonlinear site response through NL0.
    let nl0 = snl_base * y_ref / (y_ref + c.phi4);
    let mt = m.clamp(5.0, 6.5) - 5.0;
    let tau = c.tau1 + (c.tau2 - c.tau1) / 1.5 * mt;
    let sigma2 = if japan { c.sigma2_jp } else { c.sigma2 };
    let sigma_nl0 =
        (c.sigma1 + (sigma2 - c.sigma1) / 1.5 * mt) * (c.sigma3 + (1.0 + nl0).powi(2)).sqrt();
    let tau_eff = tau * (1.0 + nl0);
    LnMotion {
        mean,
        sigma: (tau_eff * tau_eff + sigma_nl0 * sigma_nl0).sqrt(),
        tau: tau_eff,
    }
}

/// CY14 prediction. `None` outside the model range (no silent extrapolation).
/// An SA period not in the table is interpolated log-log from the neighbouring
/// periods (Section 7.4).
pub fn predict(imt: Imt, input: &Input) -> Option<LnMotion> {
    if !in_range(input) {
        return None;
    }
    let t = &*TABLE;
    match imt {
        Imt::Pga => Some(compute(&t.pga, input)),
        Imt::Pgv => Some(compute(&t.pgv, input)),
        Imt::Sa(period) => {
            let periods: Vec<f64> = t.sa.iter().map(|c| c.period.expect("SA")).collect();
            super::interp_period(&periods, period, |k| compute(&t.sa[k], input))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Directivity term against pygmm 0.9.1 ChiouYoungs2014 (dpp_centered): ln
    /// difference between the predictions with the given ΔDPP and with 0
    /// (including the nonlinear site term). The reference was computed in .venv
    /// on 2026-11-26.
    #[test]
    fn yonelim_pygmm() {
        for (mw, rrup, vs30, dpp, fault, dip, want_sa3, want_pgv) in [
            (
                7.5,
                20.0,
                400.0,
                0.8,
                FaultType::StrikeSlip,
                90.0,
                0.130_775_193,
                0.030_877_965,
            ),
            (
                7.0,
                55.0,
                760.0,
                -0.6,
                FaultType::StrikeSlip,
                90.0,
                -0.060_339_675,
                -0.021_970_117,
            ),
            (
                6.5,
                10.0,
                300.0,
                1.2,
                FaultType::Reverse,
                40.0,
                0.256_455_670,
                0.129_418_799,
            ),
        ] {
            let mk = |dpp| Input {
                region: crate::gmpe::CrustRegion::Global,
                mw,
                rrup,
                rjb: rrup,
                rx: -rrup,
                ztor: 0.0,
                dip,
                fault,
                vs30,
                dpp,
            };
            let d =
                |imt| predict(imt, &mk(dpp)).unwrap().mean - predict(imt, &mk(0.0)).unwrap().mean;
            let (sa3, pgv) = (d(Imt::Sa(3.0)), d(Imt::Pgv));
            assert!((sa3 - want_sa3).abs() < 1e-6, "{mw} SA3 {sa3} ≠ {want_sa3}");
            assert!((pgv - want_pgv).abs() < 1e-6, "{mw} PGV {pgv} ≠ {want_pgv}");
        }
    }

    fn fault(s: &str) -> FaultType {
        match s {
            "SS" => FaultType::StrikeSlip,
            "RS" => FaultType::Reverse,
            "NS" => FaultType::Normal,
            _ => panic!("{s}"),
        }
    }

    /// Section 14: difference from the reference implementation below 1%. For
    /// the median, ln difference < ln(1.01); for sigma, relative difference <
    /// 1%.
    #[test]
    fn pygmm_referansiyla_yuzde_birden_az_fark() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/test/cy14_ref.csv");
        let csv = std::fs::read_to_string(path).expect("referans dosyası");
        let mut lines = csv.lines();
        let header: Vec<&str> = lines.next().unwrap().split(',').collect();
        let col = |n: &str| header.iter().position(|h| *h == n).unwrap();
        let (mut worst_mean, mut worst_sd, mut n) = (0f64, 0f64, 0);
        for line in lines {
            let f: Vec<&str> = line.split(',').collect();
            let num = |n: &str| f[col(n)].parse::<f64>().unwrap();
            let mut input = Input {
                region: crate::gmpe::CrustRegion::Global,
                mw: num("mag"),
                rrup: num("rrup"),
                rjb: num("rjb"),
                rx: num("rx"),
                ztor: num("ztor"),
                dip: num("dip"),
                fault: fault(f[col("mech")]),
                vs30: num("vs30"),
                dpp: 0.0,
            };
            // The reference takes the hanging wall as a flag; here it is Rx
            // ≥ 0.
            if num("hw") == 0.0 && input.rx >= 0.0 && input.dip < 90.0 {
                input.rx = -1e-9;
            }
            // pygmm also computes outside the range (with a warning); for the
            // formula test we skip the range check and compute directly.
            let t = &*TABLE;
            let mut check = |c: Option<LnMotion>, m: &str, s: &str| {
                let c = c.expect("hesap");
                worst_mean = worst_mean.max((c.mean - num(m)).abs());
                worst_sd = worst_sd.max((c.sigma / num(s) - 1.0).abs());
                n += 1;
            };
            check(Some(compute(&t.pga, &input)), "ln_pga", "sd_pga");
            check(Some(compute(&t.pgv, &input)), "ln_pgv", "sd_pgv");
            for p in ["0.3", "0.5", "0.75", "1.0"] {
                let period: f64 = p.parse().unwrap();
                // The out-of-range (reverse/normal Mw > 8) SA comparison is
                // skipped; the PGA/PGV formula test above was done regardless
                // of the range.
                let got = if input.mw <= 8.0 || input.fault == FaultType::StrikeSlip {
                    predict(Imt::Sa(period), &input)
                } else {
                    None
                };
                if let Some(g) = got {
                    check(Some(g), &format!("ln_sa{p}"), &format!("sd_sa{p}"));
                }
            }
        }
        println!(
            "{n} karşılaştırma: en büyük |Δln| {worst_mean:.5}, en büyük σ farkı %{:.3}",
            worst_sd * 100.0
        );
        assert!(n > 1500);
        assert!(worst_mean < 1.01f64.ln(), "ortalama farkı {worst_mean}");
        assert!(worst_sd < 0.01, "sigma farkı {worst_sd}");
    }

    #[test]
    fn aralik_disi_none() {
        let i = Input {
            region: crate::gmpe::CrustRegion::Global,
            mw: 7.0,
            rrup: 350.0,
            rjb: 350.0,
            rx: -350.0,
            ztor: 0.0,
            dip: 90.0,
            fault: FaultType::StrikeSlip,
            vs30: 760.0,
            dpp: 0.0,
        };
        assert!(predict(Imt::Pga, &i).is_none());
        assert!(
            predict(
                Imt::Pga,
                &Input {
                    rrup: 10.0,
                    rjb: 10.0,
                    ..i
                }
            )
            .is_some()
        );
        assert!(
            predict(
                Imt::Pga,
                &Input {
                    rrup: 10.0,
                    mw: 8.3,
                    fault: FaultType::Reverse,
                    ..i
                }
            )
            .is_none()
        );
        assert!(predict(Imt::Sa(20.0), &Input { rrup: 10.0, ..i }).is_none());
    }

    #[test]
    fn fiziksel_egilimler() {
        let base = Input {
            region: crate::gmpe::CrustRegion::Global,
            mw: 6.5,
            rrup: 20.0,
            rjb: 20.0,
            rx: -20.0,
            ztor: 0.0,
            dip: 90.0,
            fault: FaultType::StrikeSlip,
            vs30: 760.0,
            dpp: 0.0,
        };
        let pgv = |i: Input| predict(Imt::Pgv, &i).unwrap().mean;
        // Increases with magnitude, decreases with distance, increases on soft
        // soil.
        assert!(pgv(Input { mw: 7.0, ..base }) > pgv(base));
        assert!(
            pgv(Input {
                rrup: 40.0,
                rjb: 40.0,
                ..base
            }) < pgv(base)
        );
        assert!(
            pgv(Input {
                vs30: 300.0,
                ..base
            }) > pgv(base)
        );
    }

    /// Regional branches (Japan, Italy, China) against pygmm 0.9.1
    /// (scripts/gen_gmpe_ref.py cy14_regions): within 0.01 in ln units. Also,
    /// the Japan/Italy factor is effective only for 6 < M < 6.9.
    #[test]
    fn bolgesel_kollar_pygmm_ile_ayni() {
        use crate::gmpe::CrustRegion;
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/test/cy14_region_ref.csv"
        );
        let csv = std::fs::read_to_string(path).expect("referans dosyası");
        let mut lines = csv.lines();
        let header: Vec<&str> = lines.next().unwrap().split(',').collect();
        let col = |n: &str| header.iter().position(|h| *h == n).unwrap();
        let mut n = 0;
        for line in lines {
            let f: Vec<&str> = line.split(',').collect();
            let num = |k: &str| f[col(k)].parse::<f64>().unwrap();
            let input = Input {
                mw: num("mag"),
                rrup: num("rrup"),
                rjb: num("rrup"),
                rx: 0.0,
                ztor: 0.0,
                dip: 90.0,
                fault: FaultType::StrikeSlip,
                vs30: num("vs30"),
                dpp: 0.0,
                region: match f[col("region")] {
                    "japan" => CrustRegion::Japan,
                    "italy" => CrustRegion::Italy,
                    "china" => CrustRegion::China,
                    r => panic!("{r}"),
                },
            };
            for (imt, m, sd) in [
                (Imt::Pga, "ln_pga", "sd_pga"),
                (Imt::Pgv, "ln_pgv", "sd_pgv"),
                (Imt::Sa(1.0), "ln_sa1.0", "sd_sa1.0"),
            ] {
                let p = predict(imt, &input).unwrap();
                assert!((p.mean - num(m)).abs() < 0.01, "{line} {imt:?}: {}", p.mean);
                assert!(
                    (p.sigma - num(sd)).abs() < 0.01,
                    "{line} {imt:?}: {}",
                    p.sigma
                );
                n += 1;
            }
        }
        assert_eq!(n, 540);
        // Magnitude range of the factor: at M 7.5 Japan = base model
        // attenuation (only the φ1_JP and σ differences), at M 6.5 stronger
        // attenuation.
        let at = |mw: f64, region, rrup: f64| {
            predict(
                Imt::Pgv,
                &Input {
                    mw,
                    rrup,
                    rjb: rrup,
                    rx: 0.0,
                    ztor: 0.0,
                    dip: 90.0,
                    fault: FaultType::StrikeSlip,
                    vs30: 760.0,
                    dpp: 0.0,
                    region,
                },
            )
            .unwrap()
            .mean
        };
        let decay = |mw, r| at(mw, r, 200.0) - at(mw, r, 50.0);
        assert!(decay(6.5, CrustRegion::Italy) < decay(6.5, CrustRegion::Global) - 0.05);
        assert!((decay(7.5, CrustRegion::Italy) - decay(7.5, CrustRegion::Global)).abs() < 1e-12);
    }
}
