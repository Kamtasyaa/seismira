//! Intensity conversion: PGV → JMA instrumental intensity and Shindo class
//! (CLAUDE.md Section 7.6).
//!
//! Relation: Midorikawa, S., Fujimoto, K. & Muramatsu, I. (1999). Correlation
//! of new J.M.A. instrumental seismic intensity with former J.M.A. seismic
//! intensity and ground motion parameters. Journal of Social Safety Science 1,
//! 51-56. Table 2, |v(t)|max row, for I = 0~7: I = 2.54 + 1.82·log10(PGV) ±
//! 0.19 (PGV in cm/s). (For the I = 4~7 subset 2.68 + 1.72·log10 PGV ± 0.21;
//! JMA's early warning uses that one. We use the 0~7 fit, which covers the
//! whole range.) In the paper PGV is the peak of the VECTOR resultant of the
//! two horizontal components (= RotD100); the conversion from the GMPE's RotD50
//! is in [`crate::component`] (Boore & Kishida 2017).
//!
//! Class thresholds and rounding: JMA page "計測震度の算出方法", Table 1 (checked
//! 2026-11-14).

use std::fmt;

/// Midorikawa et al. (1999) Table 2, PGV, I = 0~7.
const A: f64 = 2.54;
const B: f64 = 1.82;
/// Standard deviation of the relation (intensity units).
pub const SIGMA_CONVERSION: f64 = 0.19;

/// Vector resultant (RotD100) PGV (cm/s) → JMA instrumental intensity (raw, not
/// rounded): the relation of the paper itself.
pub fn jma_from_pgv_vector(pgv_cm_s: f64) -> f64 {
    A + B * pgv_cm_s.log10()
}

/// RotD50 PGV (cm/s) → JMA instrumental intensity (raw, not rounded). The
/// GMPE's RotD50 is first converted to the vector resultant (RotD100): Boore &
/// Kishida (2017), a ratio depending on magnitude and distance
/// ([`crate::component`]). For PGV it is 1.19–1.29 for Mw 4–8.5 and Rrup 1–300
/// km; very close to the fault (Rrup → 0) it rises to 1.37. Until 2026-11-15 a
/// constant 1.23 was assumed: the difference is between −0.03 and +0.04
/// intensity units, +0.08 on the fault.
pub fn jma_from_pgv_rotd50(pgv_cm_s: f64, mw: f64, rrup_km: f64) -> f64 {
    let ratio = crate::component::ln_rotd100_per_rotd50_pgv(mw, rrup_km).exp();
    jma_from_pgv_vector(pgv_cm_s * ratio)
}

/// Carries the GMPE's ln(PGV) standard deviation to intensity units: the
/// scatter of the component conversion is added and combined with the
/// uncertainty of the relation (assumed independent).
pub fn jma_sigma(sigma_ln_pgv: f64) -> f64 {
    let s_ln = (sigma_ln_pgv.powi(2) + crate::component::SIGMA_ROTD100_PGV.powi(2)).sqrt();
    let from_gmpe = B * s_ln / std::f64::consts::LN_10;
    (from_gmpe * from_gmpe + SIGMA_CONVERSION * SIGMA_CONVERSION).sqrt()
}

/// JMA rule: "小数第３位を四捨五入し、小数第２位を切り捨て" (the third decimal is rounded, the second
/// is dropped) → instrumental intensity in steps of 0.1.
pub fn round_jma(i: f64) -> f64 {
    let hundredths = (i * 100.0).round();
    (hundredths / 10.0).floor() / 10.0
}

/// JMA Shindo class.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Shindo {
    S0,
    S1,
    S2,
    S3,
    S4,
    S5Lower,
    S5Upper,
    S6Lower,
    S6Upper,
    S7,
}

impl Shindo {
    pub const ALL: [Shindo; 10] = [
        Shindo::S0,
        Shindo::S1,
        Shindo::S2,
        Shindo::S3,
        Shindo::S4,
        Shindo::S5Lower,
        Shindo::S5Upper,
        Shindo::S6Lower,
        Shindo::S6Upper,
        Shindo::S7,
    ];

    /// Class from the instrumental intensity (with JMA rounding applied).
    pub fn from_instrumental(i: f64) -> Shindo {
        let i = round_jma(i);
        // Lower limit inclusive, upper limit exclusive (JMA Table 1).
        match i {
            x if x < 0.5 => Shindo::S0,
            x if x < 1.5 => Shindo::S1,
            x if x < 2.5 => Shindo::S2,
            x if x < 3.5 => Shindo::S3,
            x if x < 4.5 => Shindo::S4,
            x if x < 5.0 => Shindo::S5Lower,
            x if x < 5.5 => Shindo::S5Upper,
            x if x < 6.0 => Shindo::S6Lower,
            x if x < 6.5 => Shindo::S6Upper,
            _ => Shindo::S7,
        }
    }

    /// Label shown in the box (a digit; colour is not the only carrier of
    /// information).
    pub fn label(self) -> &'static str {
        match self {
            Shindo::S0 => "0",
            Shindo::S1 => "1",
            Shindo::S2 => "2",
            Shindo::S3 => "3",
            Shindo::S4 => "4",
            Shindo::S5Lower => "5-",
            Shindo::S5Upper => "5+",
            Shindo::S6Lower => "6-",
            Shindo::S6Upper => "6+",
            Shindo::S7 => "7",
        }
    }
}

impl fmt::Display for Shindo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jma_sinir_degerleri() {
        // JMA Table 1: lower limit inclusive.
        assert_eq!(Shindo::from_instrumental(0.49), Shindo::S0);
        assert_eq!(Shindo::from_instrumental(0.5), Shindo::S1);
        assert_eq!(Shindo::from_instrumental(4.5), Shindo::S5Lower);
        assert_eq!(Shindo::from_instrumental(4.99), Shindo::S5Lower);
        assert_eq!(Shindo::from_instrumental(5.0), Shindo::S5Upper);
        assert_eq!(Shindo::from_instrumental(6.49), Shindo::S6Upper);
        assert_eq!(Shindo::from_instrumental(6.5), Shindo::S7);
        assert_eq!(Shindo::from_instrumental(-1.0), Shindo::S0);
    }

    #[test]
    fn jma_yuvarlama_kurali() {
        // 4.496 → the third decimal is rounded (4.50) → the second is dropped
        // (4.5) → 5-.
        assert_eq!(round_jma(4.496), 4.5);
        assert_eq!(Shindo::from_instrumental(4.496), Shindo::S5Lower);
        // 4.494 → 4.49 → 4.4 → 4.
        assert_eq!(round_jma(4.494), 4.4);
        assert_eq!(Shindo::from_instrumental(4.494), Shindo::S4);
    }

    #[test]
    fn midorikawa_tablo2_degerleri() {
        // Vector PGV 10 cm/s → I = 2.54 + 1.82 = 4.36.
        assert!((jma_from_pgv_vector(10.0) - 4.36).abs() < 1e-12);
        // Vector PGV 1 cm/s → I = 2.54.
        assert!((jma_from_pgv_vector(1.0) - 2.54).abs() < 1e-12);
        // RotD50 → RotD100: ×1.2272 at M 5.5, 50 km (Boore & Kishida 2017).
        let i = jma_from_pgv_rotd50(10.0 / 1.2272, 5.5, 50.0);
        assert!((i - 4.36).abs() < 1e-4, "{i}");
        // Difference from the former constant 1.23 assumption: −0.03…+0.04 for
        // Rrup ≥ 1 km.
        for (m, r) in [(4.0, 300.0), (5.9, 1.0), (7.0, 10.0), (8.5, 300.0)] {
            let d = jma_from_pgv_rotd50(5.0, m, r) - jma_from_pgv_vector(5.0 * 1.23);
            assert!((-0.03..0.04).contains(&d), "M{m} R{r}: {d}");
        }
    }

    #[test]
    fn belirsizlik_birlesimi() {
        // With σ_lnPGV = 0 the component scatter (0.0856 ln → 0.068) and the
        // uncertainty of the relation (0.19) remain: √(0.068² + 0.19²) ≈
        // 0.2017.
        assert!((jma_sigma(0.0) - 0.2017).abs() < 1e-4);
        // σ_lnPGV = 0.6 → 1.82·√(0.6² + 0.0856²)/ln10 ≈ 0.479; total ≈ 0.515.
        assert!((jma_sigma(0.6) - 0.5154).abs() < 1e-3);
    }
}
