//! Horizontal elastic design spectrum of the Turkish Building Earthquake Code
//! (TBDY-2018). Source: Official Gazette 18.03.2018, no. 30364 (repeated
//! issue), annex 20180318M1-2-1.pdf (SHA256 8d3a9a46…; data/raw/refs/tbdy/),
//! read from the primary text 2026-11-26:
//! - 2.3.2.2, Eq. (2.1): S_DS = S_S·F_S, S_D1 = S_1·F_1.
//! - 2.3.3, Table 2.1 (F_S) and Table 2.2 (F_1); "Tablolarda harita spektral
//!   ivme katsayılarının ara değerleri için doğrusal enterpolasyon yapılabilir"
//!   (linear interpolation is allowed for intermediate map coefficients).
//!   Beyond the ends of the tables the end value is constant (≤ and ≥ columns).
//! - 2.3.4.1, Eqs. (2.2)–(2.3): S_ae(T); T_A = 0.2·S_D1/S_DS, T_B = S_D1/S_DS,
//!   T_L = 6 s.
//! - 16.4, Table 16.1: local soil classes by (Vs)30: ZA > 1500, ZB 760–1500, ZC
//!   360–760, ZD 180–360, ZE < 180 m/s. At the boundary values (the table
//!   overlaps) the better class was chosen: 760 → ZB, 360 → ZC, 180 → ZD, 1500
//!   → ZB (ASSUMPTION; the code is not explicit). ZF (site-specific analysis)
//!   cannot be determined from Vs30; if the user selects it there is no
//!   spectrum.
//!
//! S_S and S_1 are taken from the AFAD Türkiye Earthquake Hazard Maps
//! (tdth.afad.gov.tr) for the ground motion level (DD-1…DD-4); the application
//! does NOT contain this map, the values are entered by the user. The map
//! values are for reference soil (Vs)30 = 760 m/s and the geometric mean of the
//! two horizontal components (2.3.2.1).

/// Local soil class (Table 16.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SiteClass {
    ZA,
    ZB,
    ZC,
    ZD,
    ZE,
    ZF,
}

impl SiteClass {
    pub const ALL: [SiteClass; 6] = [
        SiteClass::ZA,
        SiteClass::ZB,
        SiteClass::ZC,
        SiteClass::ZD,
        SiteClass::ZE,
        SiteClass::ZF,
    ];

    /// Class from (Vs)30 (never ZF: it requires a soil investigation).
    pub fn from_vs30(vs30: f64) -> SiteClass {
        if vs30 > 1500.0 {
            SiteClass::ZA
        } else if vs30 >= 760.0 {
            SiteClass::ZB
        } else if vs30 >= 360.0 {
            SiteClass::ZC
        } else if vs30 >= 180.0 {
            SiteClass::ZD
        } else {
            SiteClass::ZE
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SiteClass::ZA => "ZA",
            SiteClass::ZB => "ZB",
            SiteClass::ZC => "ZC",
            SiteClass::ZD => "ZD",
            SiteClass::ZE => "ZE",
            SiteClass::ZF => "ZF",
        }
    }

    fn row(self) -> Option<usize> {
        match self {
            SiteClass::ZA => Some(0),
            SiteClass::ZB => Some(1),
            SiteClass::ZC => Some(2),
            SiteClass::ZD => Some(3),
            SiteClass::ZE => Some(4),
            SiteClass::ZF => None,
        }
    }
}

/// Table 2.1 columns (S_S) and F_S values (ZA…ZE).
const SS_COLS: [f64; 6] = [0.25, 0.50, 0.75, 1.00, 1.25, 1.50];
const FS: [[f64; 6]; 5] = [
    [0.8, 0.8, 0.8, 0.8, 0.8, 0.8],
    [0.9, 0.9, 0.9, 0.9, 0.9, 0.9],
    [1.3, 1.3, 1.2, 1.2, 1.2, 1.2],
    [1.6, 1.4, 1.2, 1.1, 1.0, 1.0],
    [2.4, 1.7, 1.3, 1.1, 0.9, 0.8],
];
/// Table 2.2 columns (S_1) and F_1 values (ZA…ZE).
const S1_COLS: [f64; 6] = [0.10, 0.20, 0.30, 0.40, 0.50, 0.60];
const F1: [[f64; 6]; 5] = [
    [0.8, 0.8, 0.8, 0.8, 0.8, 0.8],
    [0.8, 0.8, 0.8, 0.8, 0.8, 0.8],
    [1.5, 1.5, 1.5, 1.5, 1.5, 1.4],
    [2.4, 2.2, 2.0, 1.9, 1.8, 1.7],
    [4.2, 3.3, 2.8, 2.4, 2.2, 2.0],
];

/// Linear interpolation between the table columns; constant beyond the ends.
fn table(cols: &[f64; 6], row: &[f64; 6], x: f64) -> f64 {
    if x <= cols[0] {
        return row[0];
    }
    for k in 1..6 {
        if x <= cols[k] {
            let f = (x - cols[k - 1]) / (cols[k] - cols[k - 1]);
            return row[k - 1] + f * (row[k] - row[k - 1]);
        }
    }
    row[5]
}

/// Local soil effect coefficients (F_S, F_1); `None` for ZF.
pub fn site_factors(class: SiteClass, ss: f64, s1: f64) -> Option<(f64, f64)> {
    let r = class.row()?;
    Some((table(&SS_COLS, &FS[r], ss), table(&S1_COLS, &F1[r], s1)))
}

/// Horizontal elastic design spectrum (Eqs. 2.2–2.3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DesignSpectrum {
    pub sds: f64,
    pub sd1: f64,
    pub ta: f64,
    pub tb: f64,
    pub tl: f64,
}

/// T_L (s), 2.3.4.1.
pub const TL: f64 = 6.0;

impl DesignSpectrum {
    /// From the map coefficients and the soil class; `None` for ZF or invalid
    /// input.
    pub fn new(ss: f64, s1: f64, class: SiteClass) -> Option<Self> {
        if !(ss > 0.0 && s1 > 0.0 && ss.is_finite() && s1.is_finite()) {
            return None;
        }
        let (fs, f1) = site_factors(class, ss, s1)?;
        let (sds, sd1) = (ss * fs, s1 * f1);
        Some(Self {
            sds,
            sd1,
            ta: 0.2 * sd1 / sds,
            tb: sd1 / sds,
            tl: TL,
        })
    }

    /// S_ae(T), in g.
    pub fn sae(&self, t: f64) -> f64 {
        if t <= self.ta {
            (0.4 + 0.6 * t / self.ta) * self.sds
        } else if t <= self.tb {
            self.sds
        } else if t <= self.tl {
            self.sd1 / t
        } else {
            self.sd1 * self.tl / (t * t)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_class_check() {
        assert_eq!(SiteClass::from_vs30(1600.0), SiteClass::ZA);
        assert_eq!(SiteClass::from_vs30(1500.0), SiteClass::ZB);
        assert_eq!(SiteClass::from_vs30(760.0), SiteClass::ZB);
        assert_eq!(SiteClass::from_vs30(759.0), SiteClass::ZC);
        assert_eq!(SiteClass::from_vs30(360.0), SiteClass::ZC);
        assert_eq!(SiteClass::from_vs30(250.0), SiteClass::ZD);
        assert_eq!(SiteClass::from_vs30(179.0), SiteClass::ZE);
    }

    /// Table values and linear interpolation (by hand): ZD, S_S = 0.6 → 1.4 +
    /// 0.4·(1.2 − 1.4) = 1.32; S_1 = 0.15 → 2.4 + 0.5·(2.2 − 2.4) = 2.3. ZE
    /// ends: S_S 0.1 → 2.4; S_S 2.0 → 0.8.
    #[test]
    fn site_coefficients() {
        let (fs, f1) = site_factors(SiteClass::ZD, 0.6, 0.15).unwrap();
        assert!((fs - 1.32).abs() < 1e-12, "{fs}");
        assert!((f1 - 2.3).abs() < 1e-12, "{f1}");
        assert_eq!(site_factors(SiteClass::ZE, 0.1, 0.05).unwrap(), (2.4, 4.2));
        assert_eq!(site_factors(SiteClass::ZE, 2.0, 0.9).unwrap(), (0.8, 2.0));
        assert_eq!(site_factors(SiteClass::ZC, 1.0, 0.6).unwrap(), (1.2, 1.4));
        assert!(site_factors(SiteClass::ZF, 1.0, 0.3).is_none());
    }

    /// Spectrum (by hand): S_S 1.0, S_1 0.3, ZC → S_DS 1.2, S_D1 0.45, T_A
    /// 0.075, T_B 0.375; S_ae(0) 0.48; S_ae(0.2) 1.2; S_ae(1) 0.45; S_ae(8) =
    /// 0.45·6/64 = 0.0421875.
    #[test]
    fn design_spectrum_shape() {
        let d = DesignSpectrum::new(1.0, 0.3, SiteClass::ZC).unwrap();
        assert!((d.sds - 1.2).abs() < 1e-12 && (d.sd1 - 0.45).abs() < 1e-12);
        assert!((d.ta - 0.075).abs() < 1e-12 && (d.tb - 0.375).abs() < 1e-12);
        assert!((d.sae(0.0) - 0.48).abs() < 1e-12);
        assert!((d.sae(0.2) - 1.2).abs() < 1e-12);
        assert!((d.sae(1.0) - 0.45).abs() < 1e-12);
        assert!((d.sae(8.0) - 0.0421875).abs() < 1e-12);
        // Continuity: both sides are equal at the corners.
        for t in [d.ta, d.tb, d.tl] {
            assert!((d.sae(t - 1e-9) - d.sae(t + 1e-9)).abs() < 1e-6, "{t}");
        }
        assert!(DesignSpectrum::new(0.0, 0.3, SiteClass::ZC).is_none());
        assert!(DesignSpectrum::new(1.0, 0.3, SiteClass::ZF).is_none());
    }
}
