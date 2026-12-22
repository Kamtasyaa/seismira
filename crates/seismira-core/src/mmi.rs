//! PGV → Modified Mercalli Intensity (MMI), CLAUDE.md Section 7.6.
//!
//! Source: Worden, C. B., Gerstenberger, M. C., Rhoades, D. A. & Wald, D. J.
//! (2012). Probabilistic relationships between ground-motion parameters and
//! Modified Mercalli Intensity in California. BSSA 102(1), 204-221. Bilinear
//! relation + distance and magnitude terms:
//!
//! ```text
//! MMI = c1 + c2·log10(PGV)                 log10(PGV) ≤ t1
//! MMI = c3 + c4·log10(PGV)                 log10(PGV) > t1
//!       + c5 + c6·log10(D) + c7·M          (clamped to D 10–300 km, M 3.0–7.3)
//! ```
//! PGV in cm/s, the LARGER of the two horizontal components
//! ([`crate::component`]). The result is clamped to 1–10.
//!
//! Coefficients and implementation details: USGS ShakeMap (public domain / CC0)
//! `shakelib/gmice/wgrw12.py`, 2026-11-15 (the paper itself was not seen).
//! ShakeMap's additional line below MMI 2 (the 1–2 range discussed but not
//! given explicitly in the paper) also comes from there.

use crate::component;

// PGV row.
const C1: f64 = 3.78;
const C2: f64 = 1.47;
const C3: f64 = 2.89;
const C4: f64 = 3.16;
const C5: f64 = 0.90;
const C6: f64 = 0.00;
const C7: f64 = -0.18;
/// log10(PGV) where the lines meet (MMI ≈ 4.56).
const T1: f64 = 0.53;
// MMI 1–2 range (ShakeMap).
const LOW_C1: f64 = 4.62;
const LOW_C2: f64 = 2.17;
const LOW_T1: f64 = -1.21;

/// Standard deviation of the relation (MMI units), PGV.
pub const SIGMA_MMI: f64 = 0.63;

/// Unclamped MMI and slope (dMMI / dlog10 PGV). `pgv_larger`: the larger of the
/// two horizontal components (cm/s).
fn raw(pgv_larger: f64, mw: f64, rrup_km: f64) -> (f64, f64) {
    let l = pgv_larger.log10();
    let (base, slope) = if l < LOW_T1 {
        (LOW_C1 + LOW_C2 * l, LOW_C2)
    } else if l < T1 {
        (C1 + C2 * l, C2)
    } else {
        (C3 + C4 * l, C4)
    };
    let resid = C5 + C6 * rrup_km.clamp(10.0, 300.0).log10() + C7 * mw.clamp(3.0, 7.3);
    (base + resid, slope)
}

/// Larger-component PGV (cm/s) → MMI (1–10).
pub fn mmi_from_pgv_larger(pgv_larger: f64, mw: f64, rrup_km: f64) -> f64 {
    raw(pgv_larger, mw, rrup_km).0.clamp(1.0, 10.0)
}

/// RotD50 PGV (cm/s) → MMI (1–10); component conversion Boore & Kishida (2017).
pub fn mmi_from_pgv_rotd50(pgv_rotd50: f64, mw: f64, rrup_km: f64) -> f64 {
    let larger = pgv_rotd50 * component::ln_larger_per_rotd50_pgv(mw, rrup_km).exp();
    mmi_from_pgv_larger(larger, mw, rrup_km)
}

/// Carries the GMPE's ln(PGV) standard deviation to MMI units: the scatter of
/// the component conversion is added, multiplied by the slope of the relation
/// at that point and combined with the relation's own uncertainty (assumed
/// independent).
pub fn mmi_sigma(pgv_rotd50: f64, sigma_ln_pgv: f64, mw: f64, rrup_km: f64) -> f64 {
    let larger = pgv_rotd50 * component::ln_larger_per_rotd50_pgv(mw, rrup_km).exp();
    let slope = raw(larger, mw, rrup_km).1;
    let s_ln = (sigma_ln_pgv.powi(2) + component::SIGMA_LARGER_PGV.powi(2)).sqrt();
    let from_gm = slope * s_ln / std::f64::consts::LN_10;
    (from_gm * from_gm + SIGMA_MMI * SIGMA_MMI).sqrt()
}

/// MMI class in Roman numerals (nearest integer, I–X).
pub fn roman(mmi: f64) -> &'static str {
    const R: [&str; 10] = ["I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X"];
    R[(mmi.round().clamp(1.0, 10.0) as usize) - 1]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Distance / magnitude term: c5 + c7·M for PGV (c6 = 0).
    fn resid(mw: f64) -> f64 {
        0.90 - 0.18 * mw
    }

    #[test]
    fn worden_pgv_values() {
        // By hand: log10(PGV) = 1 (upper line): 2.89 + 3.16 = 6.05.
        let m = mmi_from_pgv_larger(10.0, 6.0, 50.0);
        assert!((m - (6.05 + resid(6.0))).abs() < 1e-12, "{m}");
        // log10(PGV) = 0 (lower line): 3.78.
        let m = mmi_from_pgv_larger(1.0, 5.0, 50.0);
        assert!((m - (3.78 + resid(5.0))).abs() < 1e-12, "{m}");
        // The term is zero at M 5 (0.90 − 0.18·5).
        assert!(resid(5.0).abs() < 1e-12);
        // Magnitude is clamped to 3.0–7.3; distance has no effect for PGV (c6 =
        // 0).
        assert_eq!(
            mmi_from_pgv_larger(10.0, 8.0, 20.0),
            mmi_from_pgv_larger(10.0, 7.3, 250.0)
        );
    }

    #[test]
    fn lines_continuous_at_intersection_and_limits() {
        // At t1 = 0.53 the two lines meet at ~4.56 (within coefficient
        // rounding).
        let (a, b) = (C1 + C2 * T1, C3 + C4 * T1);
        assert!((a - 4.56).abs() < 0.01 && (b - 4.56).abs() < 0.01);
        // Joins the lower extension at MMI 2.
        assert!(((LOW_C1 + LOW_C2 * LOW_T1) - (C1 + C2 * LOW_T1)).abs() < 0.02);
        // Clamped to 1–10, increases with PGV.
        assert_eq!(mmi_from_pgv_larger(1e-6, 6.0, 50.0), 1.0);
        assert_eq!(mmi_from_pgv_larger(1e4, 6.0, 50.0), 10.0);
        let mut last = 0.0;
        for k in 0..60 {
            let v = 10f64.powf(-2.0 + 0.08 * f64::from(k));
            let m = mmi_from_pgv_larger(v, 6.5, 30.0);
            assert!(m >= last);
            last = m;
        }
    }

    #[test]
    fn component_conversion_and_uncertainty() {
        // RotD50 → larger component: ×1.1327 at M 5.5, 50 km.
        let direct = mmi_from_pgv_larger(10.0 * 1.1327, 5.5, 50.0);
        assert!((mmi_from_pgv_rotd50(10.0, 5.5, 50.0) - direct).abs() < 1e-3);
        // σ_lnPGV = 0 and slope 3.16: only the component scatter + the
        // relation.
        let s = mmi_sigma(10.0, 0.0, 5.5, 50.0);
        let want =
            ((3.16f64 * 0.0962530004202919 / std::f64::consts::LN_10).powi(2) + 0.63 * 0.63).sqrt();
        assert!((s - want).abs() < 1e-12);
        assert!(mmi_sigma(10.0, 0.6, 5.5, 50.0) > s);
    }

    #[test]
    fn roman_numeral() {
        assert_eq!(roman(1.0), "I");
        assert_eq!(roman(6.49), "VI");
        assert_eq!(roman(6.5), "VII");
        assert_eq!(roman(9.7), "X");
        assert_eq!(roman(12.0), "X");
    }
}
