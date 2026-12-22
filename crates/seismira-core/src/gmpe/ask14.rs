//! Abrahamson, Silva & Kamai (2014) NGA-West2 model, shallow crust.
//!
//! Reference: Abrahamson, N.A., Silva, W.J. & Kamai, R. (2014). Summary of the
//! ASK14 ground motion relation for active crustal regions. Earthquake Spectra
//! 30(3), 1025–1055. doi:10.1193/070913EQS198M
//!
//! Equations: PEER Report 2013/04 (same authors, open access; SHA256
//! 84f2ee74…), Eqs. 4.1–4.24 (mean) and 7.1–7.10 (standard deviation). The
//! journal version was not seen (closed access); pygmm 0.9.1 and OpenQuake
//! `abrahamson_2014.py` (compared for values / form only) both implement the
//! following three differences from the report in the same way, and they were
//! followed as the journal form:
//! - Reference rock Vs30 = 1180 m/s (1100 in the report): Sa1180.
//! - The Japan site term (a step function in Eq. 4.24 of the report) is
//!   linearly interpolated between the Vs30 bin centres 150, 250, 350, 450,
//!   600, 850, 1150 m/s and constant at the ends.
//! - The Taiwan Vs30 term (Eq. 4.23) uses min(Vs30, V1).
//!
//! Coefficients: USGS nshmp-lib `ASK14.csv` (CC0), see the header of
//! `ask14.csv`. Tested against pygmm 0.9.1 (`data/test/ask14_ref.csv`).
//!
//! Scope and choices:
//! - Component: RotD50.
//! - Region (Eq. 4.22): Taiwan, China, Japan; the base model for the others.
//! - No basin term (Z1 = Z1,ref → f10 = 0); no aftershock term.
//! - The hanging wall T5 taper uses Rjb (Eq. 4.15b; Ry0 is not computed, the
//!   report offers this option).
//! - Vs30 is taken as "estimated" (from the map; s1e, s2e).
//! - Validity: Mw 3–8.5, Rrup 0–300 km (report abstract); Vs30 180–1000 m/s
//!   (lower limit: report p. 59, not to be used at or below 180 m/s; the upper
//!   limit is the range suggested by pygmm, not seen in the primary source).

use super::{CrustRegion, Imt, LnMotion};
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
    /// Rupture width (km), for the hanging wall term.
    pub width: f64,
    pub fault: FaultType,
    /// Average shear-wave velocity of the upper 30 m (m/s).
    pub vs30: f64,
    pub region: CrustRegion,
}

/// Distance limit of the model (km, Rrup).
pub const MAX_RRUP_KM: f64 = 300.0;
/// Vs30 validity range (m/s), ends included.
pub const VS30_MIN: f64 = 180.0;
pub const VS30_MAX: f64 = 1000.0;
/// Reference rock (journal version; see the module notes).
const VS30_REF: f64 = 1180.0;
/// Second magnitude break in Eq. 4.2.
const M2: f64 = 5.0;

/// Is it within the published validity range of the model?
pub fn in_range(i: &Input) -> bool {
    (3.0..=8.5).contains(&i.mw)
        && (0.0..=MAX_RRUP_KM).contains(&i.rrup)
        && (VS30_MIN..=VS30_MAX).contains(&i.vs30)
}

#[derive(Clone, Debug)]
struct Coeffs {
    /// Period (s); 0 for PGA, `None` for PGV.
    period: Option<f64>,
    vlin: f64,
    b: f64,
    n: f64,
    m1: f64,
    c: f64,
    c4: f64,
    a: [f64; 9], // a1..a8 (indices 1..8; 0 is unused)
    a10: f64,
    a11: f64,
    a12: f64,
    a13: f64,
    a15: f64,
    a17: f64,
    a25: f64,
    a28: f64,
    a29: f64,
    a31: f64,
    /// a36..a42 (Japan Vs30 bins).
    jp: [f64; 7],
    s1e: f64,
    s2e: f64,
    s3: f64,
    s4: f64,
    s5: f64,
    s6: f64,
}

struct Table {
    pga: Coeffs,
    pgv: Coeffs,
    /// In increasing order of period.
    sa: Vec<Coeffs>,
}

static TABLE: LazyLock<Table> = LazyLock::new(|| parse(include_str!("ask14.csv")));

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
    let (mut pga, mut pgv, mut sa) = (None, None, Vec::new());
    for line in lines.filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = line.split(',').map(str::trim).collect();
        let v = |n: &str| -> f64 { f[col(n)].parse().expect("sayı") };
        let mut a = [0.0; 9];
        for (k, slot) in a.iter_mut().enumerate().skip(1) {
            *slot = v(&format!("a{k}"));
        }
        let jp = std::array::from_fn(|k| v(&format!("a{}", 36 + k)));
        let mut c = Coeffs {
            period: None,
            vlin: v("Vlin"),
            b: v("b"),
            n: v("n"),
            m1: v("M1"),
            c: v("c"),
            c4: v("c4"),
            a,
            a10: v("a10"),
            a11: v("a11"),
            a12: v("a12"),
            a13: v("a13"),
            a15: v("a15"),
            a17: v("a17"),
            a25: v("a25"),
            a28: v("a28"),
            a29: v("a29"),
            a31: v("a31"),
            jp,
            s1e: v("s1e"),
            s2e: v("s2e"),
            s3: v("s3"),
            s4: v("s4"),
            s5: v("s5"),
            s6: v("s6"),
        };
        match f[0] {
            "PGA" => {
                c.period = Some(0.0);
                pga = Some(c);
            }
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

/// Eq. 4.9: velocity at which the Vs30 scaling stops (m/s). PGV: 1500 (pygmm
/// and OpenQuake; the report gives it only by period).
fn v1(c: &Coeffs) -> f64 {
    match c.period {
        Some(t) if t >= 3.0 => 800.0,
        Some(t) if t > 0.5 => (-0.35 * (t / 0.5).ln() + 1500f64.ln()).exp(),
        _ => 1500.0,
    }
}

/// Eqs. 4.2–4.4: magnitude and distance scaling.
fn f1(c: &Coeffs, m: f64, rrup: f64) -> f64 {
    let a = &c.a;
    let c4m = c.c4 - (c.c4 - 1.0) * (5.0 - m).clamp(0.0, 1.0);
    let ln_r = (rrup * rrup + c4m * c4m).sqrt().ln();
    let base = if m <= M2 {
        a[4] * (M2 - c.m1)
            + a[8] * (8.5 - M2).powi(2)
            + a[6] * (m - M2)
            + a[7] * (m - M2).powi(2)
            + (a[2] + a[3] * (M2 - c.m1)) * ln_r
    } else {
        let slope = if m <= c.m1 { a[4] } else { a[5] };
        slope * (m - c.m1) + a[8] * (8.5 - m).powi(2) + (a[2] + a[3] * (m - c.m1)) * ln_r
    };
    a[1] + base + c.a17 * rrup
}

/// Eqs. 4.10–4.15b: hanging wall term. The side comes from the sign of Rx: −0
/// (on the footwall side, right above the trace) is the footwall.
fn f4(c: &Coeffs, i: &Input) -> f64 {
    if i.rx.is_sign_negative() {
        return 0.0;
    }
    let t1 = (90.0 - i.dip).min(60.0) / 45.0;
    let m = i.mw;
    let a2hw = 0.2;
    let t2 = if m >= 6.5 {
        1.0 + a2hw * (m - 6.5)
    } else if m > 5.5 {
        1.0 + a2hw * (m - 6.5) - (1.0 - a2hw) * (m - 6.5).powi(2)
    } else {
        0.0
    };
    let r1 = i.width * i.dip.to_radians().cos();
    let r2 = 3.0 * r1;
    let (h1, h2, h3) = (0.25, 1.5, -0.75);
    let t3 = if i.rx < r1 {
        h1 + h2 * (i.rx / r1) + h3 * (i.rx / r1).powi(2)
    } else if i.rx <= r2 {
        1.0 - (i.rx - r1) / (r2 - r1)
    } else {
        0.0
    };
    let t4 = (1.0 - i.ztor * i.ztor / 100.0).clamp(0.0, 1.0);
    let t5 = (1.0 - i.rjb / 30.0).clamp(0.0, 1.0);
    c.a13 * t1 * t2 * t3 * t4 * t5
}

/// Non-site terms (source + path + hanging wall + Ztor + fault type).
fn ln_source(c: &Coeffs, i: &Input) -> f64 {
    let taper = (i.mw - 4.0).clamp(0.0, 1.0); // Eqs. 4.5–4.6
    let sof = match i.fault {
        FaultType::Reverse => c.a11 * taper,
        FaultType::Normal => c.a12 * taper,
        FaultType::StrikeSlip => 0.0,
    };
    let f6 = c.a15 * (i.ztor / 20.0).clamp(0.0, 1.0); // Eq. 4.16
    f1(c, i.mw, i.rrup) + f4(c, i) + f6 + sof
}

/// Eqs. 4.22–4.24: regional term (including the Vs30-dependent part).
fn regional(c: &Coeffs, i: &Input, vs30: f64) -> f64 {
    match i.region {
        CrustRegion::Taiwan => c.a31 * (vs30.min(v1(c)) / c.vlin).ln() + c.a25 * i.rrup,
        CrustRegion::China => c.a28 * i.rrup,
        CrustRegion::Japan => {
            const BINS: [f64; 7] = [150.0, 250.0, 350.0, 450.0, 600.0, 850.0, 1150.0];
            let f13 = if vs30 <= BINS[0] {
                c.jp[0]
            } else if vs30 >= BINS[6] {
                c.jp[6]
            } else {
                let k = BINS.partition_point(|&b| b < vs30);
                let t = (vs30 - BINS[k - 1]) / (BINS[k] - BINS[k - 1]);
                c.jp[k - 1] + t * (c.jp[k] - c.jp[k - 1])
            };
            f13 + c.a29 * i.rrup
        }
        _ => 0.0,
    }
}

/// Eqs. 4.7–4.8: site term. `sa_ref`: prediction on reference rock (Sa1180).
fn f5(c: &Coeffs, vs30: f64, sa_ref: f64) -> f64 {
    let ratio = vs30.min(v1(c)) / c.vlin;
    if ratio < 1.0 {
        c.a10 * ratio.ln() - c.b * (sa_ref + c.c).ln() + c.b * (sa_ref + c.c * ratio.powf(c.n)).ln()
    } else {
        (c.a10 + c.b * c.n) * ratio.ln()
    }
}

fn compute(c: &Coeffs, i: &Input) -> LnMotion {
    let src = ln_source(c, i);
    // Reference rock: the site term is linear (Vs30 ≥ Vlin), regional term
    // included.
    let sa_ref = (src + regional(c, i, VS30_REF) + f5(c, VS30_REF, f64::NAN)).exp();
    let mean = src + regional(c, i, i.vs30) + f5(c, i.vs30, sa_ref);

    // Eqs. 7.1–7.3 and 7.7–7.10.
    let m = i.mw;
    let phi_al = if i.region == CrustRegion::Japan {
        c.s5 + (c.s6 - c.s5) * ((i.rrup - 30.0) / 50.0).clamp(0.0, 1.0)
    } else {
        c.s1e + (c.s2e - c.s1e) * ((m - 4.0) / 2.0).clamp(0.0, 1.0)
    };
    let tau_al = c.s3 + (c.s4 - c.s3) * ((m - 5.0) / 2.0).clamp(0.0, 1.0);
    let phi_amp = 0.4;
    let phi_b = (phi_al * phi_al - phi_amp * phi_amp).max(0.0).sqrt();
    let deriv = if i.vs30 >= c.vlin {
        0.0
    } else {
        -c.b * sa_ref / (sa_ref + c.c) + c.b * sa_ref / (sa_ref + c.c * (i.vs30 / c.vlin).powf(c.n))
    };
    let tau = tau_al * (1.0 + deriv);
    let phi = (phi_b * phi_b * (1.0 + deriv).powi(2) + phi_amp * phi_amp).sqrt();
    LnMotion {
        mean,
        sigma: (phi * phi + tau * tau).sqrt(),
        tau,
    }
}

/// ASK14 prediction. `None` outside the model range (no silent extrapolation).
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
            let periods: Vec<f64> = t.sa.iter().map(|c| c.period.unwrap()).collect();
            super::interp_period(&periods, period, |k| compute(&t.sa[k], input))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fault(s: &str) -> FaultType {
        match s {
            "SS" => FaultType::StrikeSlip,
            "RS" => FaultType::Reverse,
            "NS" => FaultType::Normal,
            _ => panic!("{s}"),
        }
    }

    fn region(s: &str) -> CrustRegion {
        match s {
            "global" => CrustRegion::Global,
            "japan" => CrustRegion::Japan,
            "taiwan" => CrustRegion::Taiwan,
            "china" => CrustRegion::China,
            _ => panic!("{s}"),
        }
    }

    /// Comparison with pygmm 0.9.1 (scripts/gen_gmpe_ref.py): mean and standard
    /// deviation within 0.01 in ln units (≈ 1%, CLAUDE.md Section 14).
    #[test]
    fn matches_pygmm() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/test/ask14_ref.csv");
        let csv = std::fs::read_to_string(path).expect("referans dosyası");
        let mut lines = csv.lines();
        let header: Vec<&str> = lines.next().unwrap().split(',').collect();
        let col = |n: &str| header.iter().position(|h| *h == n).unwrap();
        let (mut worst_mean, mut worst_sd, mut n) = (0f64, 0f64, 0);
        for line in lines {
            let f: Vec<&str> = line.split(',').collect();
            let num = |n: &str| f[col(n)].parse::<f64>().unwrap();
            let input = Input {
                mw: num("mag"),
                rrup: num("rrup"),
                rjb: num("rjb"),
                rx: num("rx"),
                ztor: num("ztor"),
                dip: num("dip"),
                width: num("width"),
                fault: fault(f[col("mech")]),
                vs30: num("vs30"),
                region: region(f[col("region")]),
            };
            let mut check = |imt: Imt, mean: &str, sd: &str| {
                let p = predict(imt, &input).expect("aralıkta");
                worst_mean = worst_mean.max((p.mean - num(mean)).abs());
                worst_sd = worst_sd.max((p.sigma - num(sd)).abs());
                n += 1;
            };
            check(Imt::Pga, "ln_pga", "sd_pga");
            check(Imt::Pgv, "ln_pgv", "sd_pgv");
            for t in ["0.3", "0.5", "0.75", "1.0"] {
                let period: f64 = t.parse().unwrap();
                check(Imt::Sa(period), &format!("ln_sa{t}"), &format!("sd_sa{t}"));
            }
        }
        assert!(n > 500, "{n}");
        assert!(worst_mean < 0.01, "en büyük ortalama farkı {worst_mean}");
        assert!(worst_sd < 0.01, "en büyük σ farkı {worst_sd}");
    }

    #[test]
    fn out_of_range_value() {
        let i = Input {
            mw: 7.0,
            rrup: 10.0,
            rjb: 10.0,
            rx: -10.0,
            ztor: 0.0,
            dip: 90.0,
            width: 15.0,
            fault: FaultType::StrikeSlip,
            vs30: 400.0,
            region: CrustRegion::Global,
        };
        assert!(predict(Imt::Pga, &i).is_some());
        assert!(predict(Imt::Pga, &Input { mw: 8.6, ..i }).is_none());
        assert!(predict(Imt::Pga, &Input { rrup: 301.0, ..i }).is_none());
        assert!(predict(Imt::Pga, &Input { vs30: 170.0, ..i }).is_none());
        assert!(predict(Imt::Pga, &Input { vs30: 1100.0, ..i }).is_none());
    }
}
