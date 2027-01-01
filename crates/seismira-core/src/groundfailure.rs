//! Earthquake-induced ground failure: probability models for liquefaction (Zhu
//! et al. 2017) and landslides (Nowicki Jessee et al. 2018) (CLAUDE.md Section
//! 7.9, docs/bilim.md 7.9).
//!
//! Coefficients, clips and masks: USGS groundfailure reference implementation
//! (code.usgs.gov/ghsc/esi/groundfailure/groundfailure, public domain, commit
//! fa7bd289, 2026-08-27): `src/gfail/models/zhu_2017.py`,
//! `zhu_2017_coastal.py`, `jessee_2018.py`, `logbase.py` and
//! `defaultconfigfiles/models/*.ini`. The Jessee coefficients were compared
//! with Table 3 of the paper (docs/bilim.md).
//!
//! Both models are logistic: X = Σ bᵢ·termᵢ, P = 1 / (1 + e^(−X)); P is then
//! converted to "areal coverage" (affected fraction of the cell area). The
//! value shown by USGS (and on our map) is the areal coverage. Same order as
//! USGS: P → shaking/Vs30 masks → coverage → slope mask (multiplier).

/// Zhu, Baise & Thompson (2017), "An Updated Geospatial Liquefaction Model for
/// Global Application", BSSA 107(3), 1365–1385, doi:10.1785/0120160198.
pub mod zhu2017 {
    /// The general model needs the water table depth (wtd); the coastal model
    /// does not (fallback when there is no wtd data, docs/bilim.md 7.9).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Variant {
        General,
        Coastal,
    }

    /// Inputs of one cell.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Inputs {
        /// Median PGV (cm/s) and PGA (g).
        pub pgv_cms: f64,
        pub pga_g: f64,
        pub mw: f64,
        /// Vs30 of the map (m/s; not clamped to the ground motion model's
        /// limit: USGS also uses the raw Vs30 layer).
        pub vs30: f64,
        /// Annual precipitation (mm), distance to the coast and to a river
        /// (km).
        pub precip_mm: f64,
        pub dc_km: f64,
        pub dr_km: f64,
        /// Water table depth (m); general model only.
        pub wtd_m: f64,
    }

    /// Slope mask: slope ≤ 5° (ini: slopemin 0, slopemax 5).
    pub const SLOPE_MAX_DEG: f64 = 5.0;
    /// Shaking and soil masks (ini): PGV ≥ 3 cm/s, PGA ≥ 10% g, Vs30 ≤ 620 m/s.
    pub const MIN_PGV_CMS: f64 = 3.0;
    pub const MIN_PGA_G: f64 = 0.10;
    pub const MAX_VS30: f64 = 620.0;

    /// Magnitude scaling factor SF = 1 / (1 + e^(−2(M − 6))). USGS rounds the
    /// magnitude to one decimal and writes 2.71828 instead of e (difference
    /// ~1e−6, negligible). Returned: ln(PGV·SF), with PGV clipped to 0–150
    /// cm/s.
    pub fn ln_pgv_sf(pgv_cms: f64, mw: f64) -> f64 {
        let m = (mw * 10.0).round() / 10.0;
        let sf = 1.0 / (1.0 + (-2.0 * (m - 6.0)).exp());
        (pgv_cms.clamp(0.0, 150.0) * sf).ln()
    }

    /// Coefficient of the ln(PGV·SF) term.
    pub fn pgv_coef(v: Variant) -> f64 {
        match v {
            Variant::General => 0.334,
            Variant::Coastal => 0.301,
        }
    }

    /// Coefficient of the −ln(Vs30) term (used to move the precomputed soil
    /// part to another Vs30, [`super::liquefaction_grid::Vs30Change`]).
    pub fn vs30_coef(v: Variant) -> f64 {
        match v {
            Variant::General => 1.918,
            Variant::Coastal => 2.615,
        }
    }

    /// Part of the logistic variable that does NOT depend on shaking
    /// (constant + soil terms; `pgv_cms`, `pga_g`, `mw` are not used). Can be precomputed
    /// once per cell (package size, docs/bilim.md 7.9).
    pub fn static_logit(v: Variant, i: &Inputs) -> f64 {
        let pr = i.precip_mm.clamp(0.0, 2500.0);
        let vs = vs30_coef(v) * i.vs30.ln();
        match v {
            Variant::General => {
                8.801 - vs + 0.0005408 * pr - 0.2054 * i.dc_km.min(i.dr_km) - 0.0333 * i.wtd_m
            }
            Variant::Coastal => {
                let sdc = i.dc_km.sqrt();
                12.435 - vs + 0.0005556 * pr - 0.0287 * sdc + 0.0666 * i.dr_km
                    - 0.0369 * sdc * i.dr_km
            }
        }
    }

    /// Logistic variable X = static part + coefficient·ln(PGV·SF). Clips (USGS
    /// CLIPS): precipitation 0–2500 mm, PGV 0–150 cm/s.
    pub fn logit(v: Variant, i: &Inputs) -> f64 {
        static_logit(v, i) + pgv_coef(v) * ln_pgv_sf(i.pgv_cms, i.mw)
    }

    /// Probability P; `None` = no hazard in a masked cell (below the shaking
    /// threshold or Vs30 > 620 m/s).
    pub fn probability(v: Variant, i: &Inputs) -> Option<f64> {
        if i.pgv_cms < MIN_PGV_CMS || i.pga_g < MIN_PGA_G || i.vs30 > MAX_VS30 {
            return None;
        }
        Some(1.0 / (1.0 + (-logit(v, i)).exp()))
    }

    /// Areal coverage (Zhu 2017; USGS COV_COEFFS): a / (1 + b·e^(−c·P))².
    pub fn coverage(v: Variant, p: f64) -> f64 {
        let (a, b, c) = match v {
            Variant::General => (0.4915, 42.4, 9.165),
            Variant::Coastal => (0.4208, 62.59, 11.43),
        };
        a / (1.0 + b * (-c * p).exp()).powi(2)
    }

    /// Areal coverage of the cell: `flat_fraction` = fraction of the cell area
    /// with slope ≤ 5° (0–1).
    pub fn cell_coverage(v: Variant, i: &Inputs, flat_fraction: f64) -> f64 {
        probability(v, i).map_or(0.0, |p| coverage(v, p) * flat_fraction)
    }

    /// Same as [`cell_coverage`], but with the soil part precomputed
    /// ([`static_logit`]; the Vs30 mask must have been applied at that stage).
    pub fn cell_coverage_static(
        v: Variant,
        x_static: f64,
        pgv_cms: f64,
        pga_g: f64,
        mw: f64,
        flat_fraction: f64,
    ) -> f64 {
        if pgv_cms < MIN_PGV_CMS || pga_g < MIN_PGA_G {
            return 0.0;
        }
        let x = x_static + pgv_coef(v) * ln_pgv_sf(pgv_cms, mw);
        coverage(v, 1.0 / (1.0 + (-x).exp())) * flat_fraction
    }
}

/// Nowicki Jessee, M.A. et al. (2018), "A Global Empirical Model for
/// Near-Real-Time Assessment of Seismically Induced Landslides", JGR Earth
/// Surface 123, 1835–1859, doi:10.1029/2017JF004494. Eqs. 8 and 9, Table 3.
pub mod jessee2018 {
    /// Slope mask: slope > 2° (ini: slopemin 2, slopemax 90).
    pub const SLOPE_MIN_DEG: f64 = 2.0;
    /// Shaking mask: PGA ≥ 2% g (ini; Jibson & Harp 2016).
    pub const MIN_PGA_G: f64 = 0.02;

    /// Logistic variable X (Eq. 8). `rock` and `land` are the class
    /// coefficients ([`lithology_coef`], [`land_cover_coef`]). Clips (USGS):
    /// PGV 0–211 cm/s, CTI 0–19.
    pub fn logit(pgv_cms: f64, slope_deg: f64, rock: f64, cti: f64, land: f64) -> f64 {
        logit_static(static_part(rock, cti, land), pgv_cms, slope_deg)
    }

    /// Cell-specific part A of X, independent of shaking and slope: −6.30 +
    /// lithology + 0.03·CTI + land cover.
    pub fn static_part(rock: f64, cti: f64, land: f64) -> f64 {
        -6.30 + rock + 0.03 * cti.clamp(0.0, 19.0) + land
    }

    /// X from A: A + 1.65·ln(PGV) + 0.06·slope + 0.01·ln(PGV)·slope.
    pub fn logit_static(a: f64, pgv_cms: f64, slope_deg: f64) -> f64 {
        let l = pgv_cms.clamp(0.0, 211.0).ln();
        a + 1.65 * l + 0.06 * slope_deg + 0.01 * l * slope_deg
    }

    /// [`sub_coverage`], from A.
    pub fn sub_coverage_static(a: f64, pgv_cms: f64, pga_g: f64, slope_deg: f64) -> f64 {
        if pga_g < MIN_PGA_G || slope_deg <= SLOPE_MIN_DEG {
            return 0.0;
        }
        coverage(1.0 / (1.0 + (-logit_static(a, pgv_cms, slope_deg)).exp()))
    }

    /// Areal coverage (Eq. 9): exp(−7.592 + 5.237P − 3.042P² + 4.035P³).
    pub fn coverage(p: f64) -> f64 {
        (-7.592 + 5.237 * p - 3.042 * p * p + 4.035 * p * p * p).exp()
    }

    /// Coverage of a sub-area; 0 if slope ≤ 2° or PGA < 2% g.
    pub fn sub_coverage(
        pgv_cms: f64,
        pga_g: f64,
        slope_deg: f64,
        rock: f64,
        cti: f64,
        land: f64,
    ) -> f64 {
        sub_coverage_static(static_part(rock, cti, land), pgv_cms, pga_g, slope_deg)
    }

    /// Coverage of the 30″ cell: mean over its 7.5″ slope quarters (each a
    /// quarter of the cell, docs/bilim.md 7.9).
    pub fn cell_coverage(
        pgv_cms: f64,
        pga_g: f64,
        slopes_deg: [f64; 4],
        rock: f64,
        cti: f64,
        land: f64,
    ) -> f64 {
        slopes_deg
            .iter()
            .map(|&s| sub_coverage(pgv_cms, pga_g, s, rock, cti, land))
            .sum::<f64>()
            / 4.0
    }

    /// GLiM top-level classes (Hartmann & Moosdorf 2012), in the order of the
    /// USGS file (alphabetical, from 1): 1 ev … 16 wb.
    pub const GLIM_CLASSES: [&str; 16] = [
        "ev", "ig", "mt", "nd", "pa", "pb", "pi", "py", "sc", "sm", "ss", "su", "va", "vb", "vi",
        "wb",
    ];

    /// Unconsolidated sediment (su): −3.22 in the paper; USGS uses −1.36 in
    /// operation (jessee_2018.py, "OLD_UNCONSOLIDATED"/"NEW_UNCONSOLIDATED").
    /// Choice: the USGS value (docs/bilim.md 7.9).
    pub const UNCONSOLIDATED_USGS: f64 = -1.36;

    /// Lithology coefficient (Table 3), by GLiM class number (1–16). ev
    /// (evaporite, reference level in R) and ig (glacier), which are not in the
    /// table, = 0 (ASSUMPTION, docs/bilim.md). Water body (wb) and unknown
    /// codes: `None` (the model is not applied).
    pub fn lithology_coef(class: u8) -> Option<f64> {
        Some(
            match GLIM_CLASSES.get(usize::from(class).checked_sub(1)?)? {
                &"ev" | &"ig" => 0.0,
                &"mt" => -1.87,
                &"nd" => -0.66,
                &"pa" => -0.78,
                &"pb" => -1.88,
                &"pi" => -1.61,
                &"py" => -1.05,
                &"sc" => -0.95,
                &"sm" => -1.36,
                &"ss" => -1.92,
                &"su" => UNCONSOLIDATED_USGS,
                &"va" => -1.54,
                &"vb" => -1.50,
                &"vi" => -0.81,
                _ => return None,
            },
        )
    }

    /// Land cover coefficient (Table 3), by GlobCover 2009 class code. 11
    /// (reference level) and 170, which are not in the table, = 0; 210 (water)
    /// and unknown codes: `None`.
    pub fn land_cover_coef(class: u8) -> Option<f64> {
        Some(match class {
            11 | 170 => 0.0,
            14 => 0.91,
            20 => 0.88,
            30 => 0.78,
            40 => 0.68,
            50 => 0.30,
            60 => 1.77,
            70 => 1.71,
            90 => -1.26,
            100 => 1.50,
            110 => 0.68,
            120 => 1.13,
            130 => 0.79,
            140 => 1.03,
            150 => 0.54,
            160 => 2.34,
            180 => 1.19,
            190 => 0.30,
            200 => -0.06,
            220 => -0.18,
            230 => -1.08,
            _ => return None,
        })
    }

    /// GlobCover 2009 class(es) corresponding to an ESA CCI Land Cover class
    /// (v2.0.7, PUG v2 Table 3-1). Both legends derive from UN-LCCS but the
    /// codes differ; the mapping was made by comparing the class definitions
    /// (docs/bilim.md 7.9). CCI 60 and 70 ("closed to open, >15%") are split by
    /// density in GlobCover (closed >40% / open 15–40%); they are mapped to the
    /// CLOSED class: in validation against the maps USGS produced with
    /// GlobCover (Kahramanmaraş 2023, Noto 2024) the closed mapping gave ratios
    /// of 0.90 / 0.88 and correlations of 0.94 / 0.95, while averaging the two
    /// coefficients dropped to 0.28 for Noto (docs/dogrulama.md). If several
    /// classes are returned, their coefficients are averaged
    /// ([`cci_land_cover_coef`]). `None`: water (210), no data (0), unknown
    /// code.
    pub fn cci_to_globcover(cci: u8) -> Option<&'static [u8]> {
        Some(match cci {
            10..=12 => &[14],
            20 => &[11],
            30 => &[20],
            40 => &[30],
            50 => &[40],
            60 | 61 => &[50],
            62 => &[60],
            70 | 71 => &[70],
            // GlobCover has no closed needleleaved deciduous class; 90 is "open
            // needleleaved, deciduous or evergreen".
            72 | 80..=82 => &[90],
            90 => &[100],
            100 => &[110],
            110 => &[120],
            120..=122 => &[130],
            // Lichens and mosses do not exist in GlobCover; mapped to
            // herbaceous vegetation (140).
            130 | 140 => &[140],
            150..=153 => &[150],
            160 => &[160],
            170 => &[170],
            180 => &[180],
            190 => &[190],
            200..=202 => &[200],
            220 => &[220],
            _ => return None,
        })
    }

    /// Jessee land cover coefficient of a CCI class (mean [`land_cover_coef`]
    /// of the [`cci_to_globcover`] classes).
    pub fn cci_land_cover_coef(cci: u8) -> Option<f64> {
        let gc = cci_to_globcover(cci)?;
        let mut sum = 0.0;
        for &g in gc {
            sum += land_cover_coef(g)?;
        }
        Some(sum / gc.len() as f64)
    }
}

/// Precomputed layers of the soil part of liquefaction
/// (`data/ground/liq_static.sras`, Vs30 grid; docs/bilim.md 7.9 on package
/// size). They let the application ship two or three `u8` layers instead of
/// seven raw input layers (~930 MB).
///
/// - `liq_x`: [`zhu2017::static_logit`], linear [`X_LO`]–[`X_HI`], 251 codes
///   (step 0.06). [`MASKED`] = model not applied (water, no data, Vs30 > 620
///   m/s, no flat quarter at all).
/// - `liq_xf` (optional): fine correction; since `liq_x` is the nearest code,
///   the difference is within ±0.5 code and is stored as (code − 128) / 254 (16
///   bits).
/// - `liq_cls`: (number of flat quarters − 1) + 4·(1 if coastal model).
///
/// X_LO clip: if static X < −9, then even in the strongest shaking (PGV 150
/// cm/s, +1.67) P < 6.3·10⁻⁴; the coverage differs from its floor value
/// (2.6·10⁻⁴) by at most 1.1%. X_HI: analytic upper limit of the coastal model
/// (~5.2) + margin.
pub mod static_layer {
    use super::zhu2017::Variant;
    use crate::raster::{LayerInfo, Scale};

    pub const FILE: &str = "liq_static.sras";
    pub const X_LO: f64 = -9.0;
    pub const X_HI: f64 = 6.0;
    const N_VALID: u8 = 251;
    pub const MASKED: u8 = 255;

    pub fn layers(fine: bool) -> Vec<LayerInfo> {
        let mut v = vec![LayerInfo {
            name: "liq_x".into(),
            scale: Scale::Linear,
            n_valid: N_VALID,
            lo: X_LO as f32,
            hi: X_HI as f32,
        }];
        if fine {
            v.push(LayerInfo {
                name: "liq_xf".into(),
                scale: Scale::Linear,
                n_valid: 255,
                lo: -0.5,
                hi: 0.5,
            });
        }
        v.push(LayerInfo {
            name: "liq_cls".into(),
            scale: Scale::Linear,
            n_valid: 8,
            lo: 0.0,
            hi: 7.0,
        });
        v
    }

    /// Codes (liq_x, liq_xf, liq_cls); `flat` 1–4. For a masked cell the
    /// [`MASKED`] triple is used.
    pub fn encode(x: f64, flat: u8, v: Variant) -> [u8; 3] {
        debug_assert!((1..=4).contains(&flat));
        let n = f64::from(N_VALID - 1);
        let t = ((x - X_LO) / (X_HI - X_LO)).clamp(0.0, 1.0) * n;
        let c = t.round();
        let f = ((t - c) * 254.0).round() + 128.0;
        let cls = (flat - 1) + if v == Variant::Coastal { 4 } else { 0 };
        [c as u8, f.clamp(1.0, 255.0) as u8, cls]
    }

    /// (static X, number of flat quarters, model); `None` for a masked or
    /// corrupt code. Without `fine` only the coarse code is used.
    pub fn decode(x: u8, fine: Option<u8>, cls: u8) -> Option<(f64, u8, Variant)> {
        if x >= N_VALID || cls >= 8 {
            return None;
        }
        let mut t = f64::from(x);
        if let Some(f) = fine {
            t += (f64::from(f) - 128.0) / 254.0;
        }
        let xs = X_LO + t / f64::from(N_VALID - 1) * (X_HI - X_LO);
        let v = if cls >= 4 {
            Variant::Coastal
        } else {
            Variant::General
        };
        Some((xs, cls % 4 + 1, v))
    }
}

/// Precomputed layers of the shaking-independent part of the landslide model
/// (Nowicki Jessee et al. 2018) (`data/ground/ls_static.sras`, Vs30 grid;
/// `seismira-data ls-static`; docs/bilim.md 7.9).
///
/// - `ls_a`: [`jessee2018::static_part`] (A), linear [`A_LO`]–[`A_HI`], 251
///   codes (step 0.0256; at most ±0.013 logit). [`MASKED`] = model not applied
///   (water, no lithology or land cover, no CTI, no quarter steeper than 2°).
/// - `ls_q0`–`ls_q3`: 7.5″ slope quarters (same codes as slope75, 0–75°, 0.3°
///   step); a quarter not exceeding 2° is written as 0 (it is masked anyway;
///   flat areas compress well this way).
///
/// Range of A: lithology −1.92…0, land cover −1.26…2.34, 0.03·CTI 0…0.57 →
/// −9.48…−3.39; a margin was left.
pub mod landslide_static {
    use super::jessee2018;
    use crate::raster::{LayerInfo, Scale};

    pub const FILE: &str = "ls_static.sras";
    pub const A_LO: f64 = -9.6;
    pub const A_HI: f64 = -3.2;
    const N_VALID: u8 = 251;
    pub const MASKED: u8 = 255;
    /// Slope quarter code → degrees (same as slope75).
    pub const SLOPE_HI: f64 = 75.0;

    pub fn layers() -> Vec<LayerInfo> {
        let mut v = vec![LayerInfo {
            name: "ls_a".into(),
            scale: Scale::Linear,
            n_valid: N_VALID,
            lo: A_LO as f32,
            hi: A_HI as f32,
        }];
        v.extend((0..4).map(|q| LayerInfo {
            name: format!("ls_q{q}"),
            scale: Scale::Linear,
            n_valid: N_VALID,
            lo: 0.0,
            hi: SLOPE_HI as f32,
        }));
        v
    }

    pub fn encode_a(a: f64) -> u8 {
        let n = f64::from(N_VALID - 1);
        (((a - A_LO) / (A_HI - A_LO)).clamp(0.0, 1.0) * n).round() as u8
    }

    pub fn decode_a(code: u8) -> Option<f64> {
        (code < N_VALID).then(|| A_LO + f64::from(code) / f64::from(N_VALID - 1) * (A_HI - A_LO))
    }

    pub fn slope_deg(code: u8) -> f64 {
        if code >= N_VALID {
            return 0.0;
        }
        f64::from(code) / f64::from(N_VALID - 1) * SLOPE_HI
    }

    /// Prepares a quarter code for storage: not exceeding 2° → 0.
    pub fn keep_slope(code: u8) -> u8 {
        if slope_deg(code) > jessee2018::SLOPE_MIN_DEG {
            code
        } else {
            0
        }
    }
}

/// Landslide computation on the shaking grid (CLAUDE.md Section 2.6). Same
/// cells and same representative base cell as liquefaction.
pub mod landslide_grid {
    use super::jessee2018;
    use super::landslide_static::{decode_a, slope_deg};
    use crate::grid::{Domain, GridSpec, NO_DATA, ShakeGrid};
    use rayon::prelude::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Windows of the precomputed layers on the base grid.
    pub struct StaticInputs<'a> {
        pub a: &'a [u8],
        pub q: [&'a [u8]; 4],
    }

    /// Areal coverage per cell (0–1; masked or no data: 0).
    #[derive(Clone, Debug)]
    pub struct LandslideGrid {
        pub spec: GridSpec,
        pub coverage: Vec<f32>,
        /// Shaking at −1τ / +1τ (same approach as liquefaction).
        pub coverage_lo: Vec<f32>,
        pub coverage_hi: Vec<f32>,
    }

    /// Computes on the same grid as `shake`. Cancelled: `None`.
    pub fn compute(
        shake: &ShakeGrid,
        domain: &Domain,
        step: u32,
        inputs: &StaticInputs,
        cancel: &AtomicBool,
    ) -> Option<LandslideGrid> {
        let spec = shake.spec;
        let n = domain.w as usize * domain.h as usize;
        assert_eq!(inputs.a.len(), n, "zemin penceresi alanla uyuşmuyor");
        let rows: Vec<Option<Vec<[f32; 3]>>> = (0..spec.height)
            .into_par_iter()
            .map(|row| {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let out = (0..spec.width)
                    .map(|col| {
                        let g = (row * spec.width + col) as usize;
                        if shake.class[g] == NO_DATA {
                            return [0.0; 3];
                        }
                        let bx = (col * step + step / 2).min(domain.w - 1) as usize;
                        let by = (row * step + step / 2).min(domain.h - 1) as usize;
                        cell(shake, g, inputs, by * domain.w as usize + bx).unwrap_or([0.0; 3])
                    })
                    .collect();
                Some(out)
            })
            .collect();
        let cap = (spec.width * spec.height) as usize;
        let mut grid = LandslideGrid {
            spec,
            coverage: Vec::with_capacity(cap),
            coverage_lo: Vec::with_capacity(cap),
            coverage_hi: Vec::with_capacity(cap),
        };
        for row in rows {
            for [c, lo, hi] in row? {
                grid.coverage.push(c);
                grid.coverage_lo.push(lo);
                grid.coverage_hi.push(hi);
            }
        }
        Some(grid)
    }

    /// [median, −1τ, +1τ] coverage: mean of the four quarters (same as
    /// [`jessee2018::cell_coverage`]).
    fn cell(shake: &ShakeGrid, g: usize, inputs: &StaticInputs, i: usize) -> Option<[f32; 3]> {
        let a = decode_a(*inputs.a.get(i)?)?;
        let slopes = inputs.q.map(|q| q.get(i).map_or(0.0, |&c| slope_deg(c)));
        let (pgv, pga) = (f64::from(shake.pgv[g]), f64::from(shake.pga[g]));
        if !(pgv.is_finite() && pga.is_finite()) {
            return None;
        }
        let (tv, ta) = (f64::from(shake.pgv_tau[g]), f64::from(shake.pga_tau[g]));
        Some([0.0, -1.0, 1.0].map(|k: f64| {
            let (kv, ka) = if tv.is_finite() && ta.is_finite() {
                ((k * tv).exp(), (k * ta).exp())
            } else {
                (1.0, 1.0)
            };
            (slopes
                .iter()
                .map(|&s| jessee2018::sub_coverage_static(a, pgv * kv, pga * ka, s))
                .sum::<f64>()
                / 4.0) as f32
        }))
    }
}

/// Liquefaction computation on the shaking grid (CLAUDE.md Section 2.6).
pub mod liquefaction_grid {
    use super::zhu2017::{self, Variant};
    use crate::grid::{Domain, GridSpec, NO_DATA, ShakeGrid};
    use crate::raster::LayerInfo;
    use rayon::prelude::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A layer window on the base grid (`domain.w × domain.h`, row by row):
    /// codes and the code → value mapping.
    #[derive(Clone, Copy)]
    pub struct Layer<'a> {
        pub codes: &'a [u8],
        pub info: &'a LayerInfo,
    }

    impl Layer<'_> {
        fn at(&self, i: usize) -> Option<f64> {
            self.info.value(*self.codes.get(i)?).map(f64::from)
        }
    }

    /// Raw input windows, all aligned to the Vs30 grid (base grid). For data
    /// preparation and sensitivity experiments; the application uses
    /// [`StaticInputs`].
    pub struct RawInputs<'a> {
        /// Vs30 (m/s; water / ice NaN).
        pub vs30: &'a [f32],
        pub precip_mm: Layer<'a>,
        pub dc_km: Layer<'a>,
        pub dr_km: Layer<'a>,
        /// 7.5″ slope quarters (degrees).
        pub slope_q: [Layer<'a>; 4],
        /// Water table depth (m); if absent (or no value in the cell), the
        /// coastal model.
        pub wtd_m: Option<Layer<'a>>,
    }

    /// Precomputed soil part ([`super::static_layer`] codes, window on the base
    /// grid).
    pub struct StaticInputs<'a> {
        pub x: &'a [u8],
        pub fine: Option<&'a [u8]>,
        pub cls: &'a [u8],
        /// A Vs30 other than the one the layer was computed with.
        pub vs30: Option<Vs30Change<'a>>,
    }

    /// Replaces the Vs30 inside the precomputed soil part. Static X is linear
    /// in ln Vs30 (Zhu et al. 2017), so adding −b·ln(new / base) gives the same
    /// value as computing the cell from the raw inputs with the new Vs30. The
    /// mask Vs30 > 620 m/s is applied to the new value. A cell masked in the
    /// layer stays masked even if the new Vs30 is ≤ 620 m/s: its other soil
    /// terms are not stored.
    #[derive(Clone, Copy)]
    pub struct Vs30Change<'a> {
        /// Vs30 the layer was computed with (m/s; window on the base grid).
        pub base: &'a [f32],
        /// Vs30 to be used (same window).
        pub new: &'a [f32],
    }

    impl Vs30Change<'_> {
        /// Change of static X in a base cell; `None` if the new Vs30 is masked
        /// or there is no value.
        fn shift(&self, i: usize, v: Variant) -> Option<f64> {
            let (b, n) = (f64::from(*self.base.get(i)?), f64::from(*self.new.get(i)?));
            if !(b > 0.0 && n > 0.0) || n > zhu2017::MAX_VS30 {
                return None;
            }
            Some(-zhu2017::vs30_coef(v) * (n / b).ln())
        }
    }

    pub enum Inputs<'a> {
        Raw(RawInputs<'a>),
        Static(StaticInputs<'a>),
    }

    impl Inputs<'_> {
        fn len(&self) -> usize {
            match self {
                Inputs::Raw(r) => r.vs30.len(),
                Inputs::Static(s) => s.x.len(),
            }
        }

        /// (static X, flat quarters, model) of a base cell; `None` if masked or
        /// an input is missing (coverage 0).
        fn base(&self, i: usize) -> Option<(f64, u8, Variant)> {
            match self {
                Inputs::Static(s) => {
                    let (x, flat, v) = super::static_layer::decode(
                        *s.x.get(i)?,
                        s.fine.and_then(|f| f.get(i).copied()),
                        *s.cls.get(i)?,
                    )?;
                    let dx = match &s.vs30 {
                        Some(c) => c.shift(i, v)?,
                        None => 0.0,
                    };
                    Some((x + dx, flat, v))
                }
                Inputs::Raw(r) => raw_base(r, i),
            }
        }
    }

    /// Static part from the raw inputs (the data tool uses the same function,
    /// so the precomputed layer and the raw path stay identical).
    pub fn raw_base(r: &RawInputs, i: usize) -> Option<(f64, u8, Variant)> {
        let vs30 = f64::from(*r.vs30.get(i)?);
        if !vs30.is_finite() || vs30 > zhu2017::MAX_VS30 {
            return None;
        }
        let mut flat = 0u8;
        for q in &r.slope_q {
            if q.at(i)? <= zhu2017::SLOPE_MAX_DEG {
                flat += 1;
            }
        }
        if flat == 0 {
            return None;
        }
        let wtd = r.wtd_m.and_then(|l| l.at(i));
        let variant = if wtd.is_some() {
            Variant::General
        } else {
            Variant::Coastal
        };
        let x = zhu2017::Inputs {
            pgv_cms: 0.0,
            pga_g: 0.0,
            mw: 0.0,
            vs30,
            precip_mm: r.precip_mm.at(i)?,
            dc_km: r.dc_km.at(i)?,
            dr_km: r.dr_km.at(i)?,
            wtd_m: wtd.unwrap_or(0.0),
        };
        Some((zhu2017::static_logit(variant, &x), flat, variant))
    }

    /// Areal coverage per cell (0–1; masked or no data: 0).
    #[derive(Clone, Debug)]
    pub struct LiquefactionGrid {
        pub spec: GridSpec,
        /// With median shaking.
        pub coverage: Vec<f32>,
        /// With shaking (ln PGV, ln PGA) shifted by the between-event −1τ /
        /// +1τ: the "likely range" of the region totals.
        pub coverage_lo: Vec<f32>,
        pub coverage_hi: Vec<f32>,
        /// Number of cells (above zero) computed with the general / coastal
        /// model.
        pub general: u32,
        pub coastal: u32,
    }

    /// Computes on the same grid as `shake` (same step, same representative
    /// base cell: the same rule as [`crate::grid::compute`]). Cancelled:
    /// `None`.
    pub fn compute(
        shake: &ShakeGrid,
        domain: &Domain,
        step: u32,
        mw: f64,
        inputs: &Inputs,
        cancel: &AtomicBool,
    ) -> Option<LiquefactionGrid> {
        let spec = shake.spec;
        let n = domain.w as usize * domain.h as usize;
        assert_eq!(inputs.len(), n, "zemin penceresi alanla uyuşmuyor");
        let rows: Vec<Option<Vec<CellOut>>> = (0..spec.height)
            .into_par_iter()
            .map(|row| {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let out = (0..spec.width)
                    .map(|col| {
                        let g = (row * spec.width + col) as usize;
                        if shake.class[g] == NO_DATA {
                            return ([0.0; 3], 0);
                        }
                        let bx = (col * step + step / 2).min(domain.w - 1) as usize;
                        let by = (row * step + step / 2).min(domain.h - 1) as usize;
                        let i = by * domain.w as usize + bx;
                        cell(shake, g, mw, inputs.base(i)).unwrap_or(([0.0; 3], 0))
                    })
                    .collect();
                Some(out)
            })
            .collect();
        let mut grid = LiquefactionGrid {
            spec,
            coverage: Vec::with_capacity((spec.width * spec.height) as usize),
            coverage_lo: Vec::with_capacity((spec.width * spec.height) as usize),
            coverage_hi: Vec::with_capacity((spec.width * spec.height) as usize),
            general: 0,
            coastal: 0,
        };
        for row in rows {
            for ([c, lo, hi], v) in row? {
                grid.coverage.push(c);
                grid.coverage_lo.push(lo);
                grid.coverage_hi.push(hi);
                if c > 0.0 {
                    match v {
                        1 => grid.general += 1,
                        2 => grid.coastal += 1,
                        _ => {}
                    }
                }
            }
        }
        Some(grid)
    }

    /// Result of one cell: ([median, −1τ, +1τ] coverage, 1 general / 2
    /// coastal).
    type CellOut = ([f32; 3], u8);

    /// One cell ([`CellOut`]); `None` if masked or an input is missing.
    fn cell(
        shake: &ShakeGrid,
        g: usize,
        mw: f64,
        base: Option<(f64, u8, Variant)>,
    ) -> Option<CellOut> {
        let (xs, flat, variant) = base?;
        let (pgv, pga) = (f64::from(shake.pgv[g]), f64::from(shake.pga[g]));
        if !(pgv.is_finite() && pga.is_finite()) {
            return None;
        }
        let (tv, ta) = (f64::from(shake.pgv_tau[g]), f64::from(shake.pga_tau[g]));
        let c = [0.0, -1.0, 1.0].map(|k: f64| {
            let (kv, ka) = if tv.is_finite() && ta.is_finite() {
                ((k * tv).exp(), (k * ta).exp())
            } else {
                (1.0, 1.0)
            };
            zhu2017::cell_coverage_static(
                variant,
                xs,
                pgv * kv,
                pga * ka,
                mw,
                f64::from(flat) / 4.0,
            ) as f32
        });
        Some((c, if variant == Variant::General { 1 } else { 2 }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() < tol, "{a} ≠ {b}");
    }

    // Expected values: the USGS formulas were computed independently in Python
    // (2026-11-22; including 2.71828 instead of e, difference < 1e−6).
    fn zhu_in() -> zhu2017::Inputs {
        zhu2017::Inputs {
            pgv_cms: 60.0,
            pga_g: 0.4,
            mw: 7.4,
            vs30: 250.0,
            precip_mm: 800.0,
            dc_km: 3.0,
            dr_km: 1.5,
            wtd_m: 2.0,
        }
    }

    #[test]
    fn zhu_general_matches_usgs() {
        use zhu2017::*;
        let i = zhu_in();
        close(logit(Variant::General, &i), -0.383_428, 1e-5);
        let p = probability(Variant::General, &i).unwrap();
        close(p, 0.405_300, 1e-6);
        close(coverage(Variant::General, p), 0.118_906, 1e-6);
        // Clipping (PGV 200 → 150, precipitation 3000 → 2500) and M 6.04 → 6.0.
        let j = Inputs {
            pgv_cms: 200.0,
            mw: 6.04,
            vs30: 180.0,
            precip_mm: 3000.0,
            dc_km: 10.0,
            dr_km: 20.0,
            wtd_m: 0.5,
            ..i
        };
        close(logit(Variant::General, &j), -0.435_700, 1e-5);
        // At P = 1 the coverage equals the USGS maxprob value (0.487).
        close(coverage(Variant::General, 1.0), 0.487, 5e-4);
    }

    #[test]
    fn zhu_coastal_matches_usgs() {
        use zhu2017::*;
        let i = zhu_in();
        close(logit(Variant::Coastal, &i), -0.390_190, 1e-5);
        let p = probability(Variant::Coastal, &i).unwrap();
        close(coverage(Variant::Coastal, p), 0.160_258, 1e-6);
    }

    #[test]
    fn zhu_masks() {
        use zhu2017::*;
        let i = zhu_in();
        for m in [
            Inputs { pgv_cms: 2.9, ..i },
            Inputs { pga_g: 0.09, ..i },
            Inputs { vs30: 621.0, ..i },
        ] {
            assert!(probability(Variant::General, &m).is_none());
            assert_eq!(cell_coverage(Variant::General, &m, 1.0), 0.0);
        }
        let full = cell_coverage(Variant::General, &i, 1.0);
        close(cell_coverage(Variant::General, &i, 0.25), full / 4.0, 1e-12);
    }

    #[test]
    fn jessee_matches_usgs() {
        use jessee2018::*;
        let sc = lithology_coef(9).unwrap(); // sc
        assert_eq!(GLIM_CLASSES[8], "sc");
        let lc = land_cover_coef(120).unwrap();
        close(logit(80.0, 25.0, sc, 8.0, lc), 3.945_851, 1e-5);
        close(sub_coverage(80.0, 0.3, 25.0, sc, 8.0, lc), 0.207_565, 1e-6);
        // Unconsolidated sediment: the USGS value (−1.36), not the paper's
        // −3.22.
        let su = lithology_coef(12).unwrap();
        close(su, -1.36, 1e-12);
        close(sub_coverage(80.0, 0.3, 25.0, su, 8.0, lc), 0.187_583, 1e-6);
        // Clipping: PGV 300 → 211, CTI 25 → 19.
        let mt = lithology_coef(3).unwrap();
        close(logit(300.0, 10.0, mt, 25.0, 0.0), 2.365_752, 1e-5);
        // At P = 1 the coverage equals the USGS maxprob (0.256).
        close(coverage(1.0), 0.256, 5e-4);
    }

    #[test]
    fn jessee_masks_and_quarters() {
        use jessee2018::*;
        assert_eq!(sub_coverage(80.0, 0.3, 2.0, 0.0, 8.0, 0.0), 0.0);
        assert_eq!(sub_coverage(80.0, 0.019, 30.0, 0.0, 8.0, 0.0), 0.0);
        let one = sub_coverage(80.0, 0.3, 30.0, 0.0, 8.0, 0.0);
        let c = cell_coverage(80.0, 0.3, [0.5, 1.0, 1.5, 30.0], 0.0, 8.0, 0.0);
        close(c, one / 4.0, 1e-12);
        // A water body and unknown codes switch the model off.
        assert!(lithology_coef(16).is_none());
        assert!(lithology_coef(0).is_none());
        assert!(land_cover_coef(210).is_none());
        assert_eq!(land_cover_coef(11), Some(0.0));
    }

    #[test]
    fn landslide_static_matches() {
        use jessee2018::*;
        use landslide_static::*;
        let (rock, cti, land) = (
            lithology_coef(9).unwrap(),
            8.0,
            land_cover_coef(120).unwrap(),
        );
        let a = static_part(rock, cti, land);
        close(
            logit_static(a, 80.0, 25.0),
            logit(80.0, 25.0, rock, cti, land),
            1e-12,
        );
        // Quantization: A ±0.013, slope ±0.15°.
        let ad = decode_a(encode_a(a)).unwrap();
        assert!((ad - a).abs() <= 0.0128 + 1e-9);
        assert!(decode_a(MASKED).is_none());
        // Extreme values stay in range.
        let lo = static_part(-1.92, 0.0, -1.26);
        let hi = static_part(0.0, 19.0, 2.34);
        assert!(lo > A_LO && hi < A_HI, "{lo} {hi}");
        // A quarter not exceeding 2° becomes 0.
        assert_eq!(keep_slope(6), 0); // 1.8°
        assert_eq!(keep_slope(7), 7); // 2.1°
        close(slope_deg(250), 75.0, 1e-12);
    }

    #[test]
    fn cci_globcover_mapping() {
        use jessee2018::*;
        // Direct counterparts.
        assert_eq!(cci_land_cover_coef(10), land_cover_coef(14));
        assert_eq!(cci_land_cover_coef(20), Some(0.0));
        assert_eq!(cci_land_cover_coef(61), Some(0.30));
        assert_eq!(cci_land_cover_coef(62), Some(1.77));
        assert_eq!(cci_land_cover_coef(81), Some(-1.26));
        // Classes of ambiguous density: closed (chosen by validation).
        assert_eq!(cci_land_cover_coef(60), Some(0.30));
        assert_eq!(cci_land_cover_coef(70), Some(1.71));
        // Water and no data switch the model off.
        assert!(cci_land_cover_coef(210).is_none());
        assert!(cci_land_cover_coef(0).is_none());
        // Every land class of the CCI legend is mapped.
        for c in [
            10u8, 11, 12, 20, 30, 40, 50, 60, 61, 62, 70, 71, 72, 80, 81, 82, 90, 100, 110, 120,
            121, 122, 130, 140, 150, 151, 152, 153, 160, 170, 180, 190, 200, 201, 202, 220,
        ] {
            assert!(cci_land_cover_coef(c).is_some(), "CCI {c}");
        }
    }

    #[test]
    fn liquefaction_grid_check() {
        use crate::grid::{Base, Domain, GridSpec, ShakeGrid};
        use crate::raster::{LayerInfo, Scale};
        use liquefaction_grid::*;
        let lin = |hi: f32| LayerInfo {
            name: String::new(),
            scale: Scale::Linear,
            n_valid: 251,
            lo: 0.0,
            hi,
        };
        let (pr, dist, slope) = (lin(2500.0), lin(50.0), lin(75.0));
        // 2 × 1 domain, step 1: cell 0 is flat, 3 quarters of cell 1 are steep.
        let domain = Domain {
            base: Base::GLOBAL_30S,
            col0: 0,
            row0: 0,
            w: 2,
            h: 1,
        };
        let spec = GridSpec {
            west: -180.0,
            north: 90.0,
            cell: 1.0 / 120.0,
            width: 2,
            height: 1,
        };
        let shake = ShakeGrid {
            spec,
            class: vec![6, 6],
            jma: vec![5.6; 2],
            t_p: vec![1.0; 2],
            t_s: vec![2.0; 2],
            t_end: vec![30.0; 2],
            rise: vec![0.4; 2],
            pgv: vec![60.0; 2],
            pga: vec![0.4; 2],
            pgv_tau: vec![0.3; 2],
            pga_tau: vec![0.3; 2],
        };
        let code = |l: &LayerInfo, v: f32| l.quantize(v);
        let prc = [code(&pr, 800.0); 2];
        let dcc = [code(&dist, 3.0); 2];
        let drc = [code(&dist, 1.4); 2];
        let flat = [code(&slope, 0.3); 2];
        let steep = [code(&slope, 0.3), code(&slope, 12.0)];
        let vs30 = [250.0f32; 2];
        let inputs = Inputs::Raw(RawInputs {
            vs30: &vs30,
            precip_mm: Layer {
                codes: &prc,
                info: &pr,
            },
            dc_km: Layer {
                codes: &dcc,
                info: &dist,
            },
            dr_km: Layer {
                codes: &drc,
                info: &dist,
            },
            slope_q: [
                Layer {
                    codes: &flat,
                    info: &slope,
                },
                Layer {
                    codes: &steep,
                    info: &slope,
                },
                Layer {
                    codes: &steep,
                    info: &slope,
                },
                Layer {
                    codes: &steep,
                    info: &slope,
                },
            ],
            wtd_m: None,
        });
        let g = compute(
            &shake,
            &domain,
            1,
            7.4,
            &inputs,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();
        // Coastal model (no wtd); cell 1 is one quarter.
        let x = zhu2017::Inputs {
            pgv_cms: 60.0,
            pga_g: 0.4,
            mw: 7.4,
            vs30: 250.0,
            precip_mm: f64::from(pr.value(prc[0]).unwrap()),
            dc_km: f64::from(dist.value(dcc[0]).unwrap()),
            dr_km: f64::from(dist.value(drc[0]).unwrap()),
            wtd_m: 0.0,
        };
        let full = zhu2017::cell_coverage(zhu2017::Variant::Coastal, &x, 1.0);
        close(f64::from(g.coverage[0]), full, 1e-6);
        close(f64::from(g.coverage[1]), full / 4.0, 1e-6);
        assert_eq!((g.general, g.coastal), (0, 2));
        // Range: stronger shaking gives more liquefaction.
        assert!(g.coverage_lo[0] < g.coverage[0] && g.coverage[0] < g.coverage_hi[0]);
        let hi = zhu2017::cell_coverage(
            zhu2017::Variant::Coastal,
            &zhu2017::Inputs {
                pgv_cms: 60.0 * 0.3f64.exp(),
                pga_g: 0.4 * 0.3f64.exp(),
                ..x
            },
            1.0,
        );
        close(f64::from(g.coverage_hi[0]), hi, 1e-5);

        // The precomputed layer (16 bits) gives the same result as the raw
        // path; with the coarse code alone (X step 0.06) within 5% per cell.
        use crate::groundfailure::static_layer;
        let Inputs::Raw(raw) = &inputs else {
            unreachable!()
        };
        let enc: Vec<[u8; 3]> = (0..2)
            .map(|i| {
                let (x, flat, v) = raw_base(raw, i).unwrap();
                static_layer::encode(x, flat, v)
            })
            .collect();
        let (xs, fs, cs) = (
            enc.iter().map(|e| e[0]).collect::<Vec<_>>(),
            enc.iter().map(|e| e[1]).collect::<Vec<_>>(),
            enc.iter().map(|e| e[2]).collect::<Vec<_>>(),
        );
        for (fine, tol) in [(Some(&fs[..]), 1e-4), (None, 5e-2)] {
            let st = Inputs::Static(StaticInputs {
                x: &xs,
                fine,
                cls: &cs,
                vs30: None,
            });
            let h = compute(
                &shake,
                &domain,
                1,
                7.4,
                &st,
                &std::sync::atomic::AtomicBool::new(false),
            )
            .unwrap();
            for k in 0..2 {
                let rel = (h.coverage[k] / g.coverage[k] - 1.0).abs();
                assert!(rel < tol, "hücre {k}: göreli fark {rel}");
                let rel = (h.coverage_hi[k] / g.coverage_hi[k] - 1.0).abs();
                assert!(rel < tol, "hücre {k} (+1τ): göreli fark {rel}");
            }
            assert_eq!((h.general, h.coastal), (0, 2));
        }

        // Another Vs30 on top of the layer (250 → 180 m/s) gives the same
        // result as the raw path computed with 180 m/s; above 620 m/s the cell
        // is masked; the same Vs30 changes nothing.
        let run = |inputs: &Inputs| {
            let no = std::sync::atomic::AtomicBool::new(false);
            compute(&shake, &domain, 1, 7.4, inputs, &no).unwrap()
        };
        let changed = |new: &[f32]| {
            run(&Inputs::Static(StaticInputs {
                x: &xs,
                fine: Some(&fs),
                cls: &cs,
                vs30: Some(Vs30Change { base: &vs30, new }),
            }))
        };
        let soft = [180.0f32; 2];
        let want = run(&Inputs::Raw(RawInputs {
            vs30: &soft,
            ..*raw
        }));
        let got = changed(&soft);
        for k in 0..2 {
            assert!(got.coverage[k] > g.coverage[k]);
            let rel = (got.coverage[k] / want.coverage[k] - 1.0).abs();
            assert!(rel < 1e-4, "hücre {k}: göreli fark {rel}");
        }
        let mixed = changed(&[250.0, 621.0]);
        assert!((mixed.coverage[0] / g.coverage[0] - 1.0).abs() < 1e-4);
        assert_eq!(mixed.coverage[1], 0.0);
    }

    #[test]
    fn vs30_change_matches_static_logit() {
        use zhu2017::*;
        let i = zhu_in();
        let j = Inputs { vs30: 410.0, ..i };
        for v in [Variant::General, Variant::Coastal] {
            let dx = -vs30_coef(v) * (j.vs30 / i.vs30).ln();
            close(static_logit(v, &i) + dx, static_logit(v, &j), 1e-12);
        }
    }

    #[test]
    fn static_layer_codes() {
        use static_layer::*;
        use zhu2017::Variant;
        for x in [-9.0, -3.217, 0.0, 0.031, 4.99, 6.0] {
            for (flat, v) in [(1, Variant::General), (4, Variant::Coastal)] {
                let [c, f, cls] = encode(x, flat, v);
                let (y, fl, w) = decode(c, Some(f), cls).unwrap();
                close(y, x, 3e-4);
                assert_eq!((fl, w), (flat, v));
                let (y, ..) = decode(c, None, cls).unwrap();
                close(y, x, 0.031);
            }
        }
        // Clipping and mask.
        let [c, ..] = encode(-20.0, 2, Variant::General);
        close(decode(c, None, 1).unwrap().0, X_LO, 1e-12);
        assert!(decode(MASKED, Some(128), 0).is_none());
        assert!(decode(10, None, MASKED).is_none());
        // Static + PGV term = full logit.
        let i = zhu_in();
        for v in [Variant::General, Variant::Coastal] {
            let full = zhu2017::cell_coverage(v, &i, 0.5);
            let st = zhu2017::cell_coverage_static(
                v,
                zhu2017::static_logit(v, &i),
                i.pgv_cms,
                i.pga_g,
                i.mw,
                0.5,
            );
            close(st, full, 1e-12);
        }
    }
}
