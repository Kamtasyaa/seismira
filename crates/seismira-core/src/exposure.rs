//! Building stock and fragility: estimated building damage (CLAUDE.md Section
//! 7.8, Phase 6).
//!
//! Source: ESRM20, European Seismic Risk Model (Crowley et al. 2021, EFEHR
//! Technical Report 002, doi:10.7414/EUC-EFEHR-TR002-ESRM20; CC BY 4.0).
//! Building stock: per country at administrative unit level, aggregated by
//! coordinates to Natural Earth Admin-1 regions (`seismira-data exposure`).
//! Fragility: `fragility_ESRM20_Various_IM.xml`, four limit states (slight,
//! moderate, extensive, complete), lognormal; each building class has its own
//! intensity measure (PGA, SA 0.3 / 0.6 / 1.0 s), in g.
//!
//! Computation (Section 7.8): at a site the intensity measure is lognormally
//! distributed (median of the GMPE and within-event deviation φ = √(σ² − τ²));
//! the fragility curve is lognormal too. Their combination has a closed form:
//! P(DS ≥ k) = Φ((ln IM_med − ln θ_k) / √(β² + φ²)). The "likely range" comes
//! from shifting the between-event term by ±1τ (ln IM_med ± τ).
//!
//! Format (`.sexp`, little-endian):
//! ```text
//! "SEXP" u32 version  u32 class count
//! per class: u16 name length, name (UTF-8), u8 intensity measure (0 PGA,
//!          1 SA0.3, 2 SA0.6, 3 SA1.0), 3 bytes padding, f32 median ×4 (g),
//!          f32 β, f32 no-damage limit (g)
//! u32 region count
//! per region: u16 region id, u32 built-up cell count (30″ cells with
//!            BUILT_BIT in the region raster), u16 record count,
//!            records: u16 class index, f32 building count (residential +
//!            commercial + industrial)
//! ```

use crate::gmpe::Imt;
use std::io::{self, Read, Write};

const MAGIC: &[u8; 4] = b"SEXP";
const VERSION: u32 = 2;

/// Damage states (ESRM20 limit states): slight, moderate, extensive, complete.
pub const N_DS: usize = 4;

/// Intensity measure of the fragility curve.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FragImt {
    Pga = 0,
    Sa03 = 1,
    Sa06 = 2,
    Sa10 = 3,
}

impl FragImt {
    pub const ALL: [FragImt; 4] = [FragImt::Pga, FragImt::Sa03, FragImt::Sa06, FragImt::Sa10];

    pub fn imt(self) -> Imt {
        match self {
            FragImt::Pga => Imt::Pga,
            FragImt::Sa03 => Imt::Sa(0.3),
            FragImt::Sa06 => Imt::Sa(0.6),
            FragImt::Sa10 => Imt::Sa(1.0),
        }
    }

    /// ESRM20 / OpenQuake name ("PGA", "SA(0.3)" ...).
    pub fn parse(s: &str) -> Option<FragImt> {
        match s {
            "PGA" => Some(FragImt::Pga),
            "SA(0.3)" => Some(FragImt::Sa03),
            "SA(0.6)" => Some(FragImt::Sa06),
            "SA(1.0)" => Some(FragImt::Sa10),
            _ => None,
        }
    }

    fn from_u8(v: u8) -> Option<FragImt> {
        FragImt::ALL.get(usize::from(v)).copied()
    }
}

/// Fragility curve of a building class.
#[derive(Clone, Debug, PartialEq)]
pub struct Fragility {
    /// ESRM20 class name (e.g. "CR_LFINF-CDM-15_H4").
    pub name: String,
    pub imt: FragImt,
    /// Median per damage state (g).
    pub median: [f32; N_DS],
    /// Log standard deviation.
    pub beta: f32,
    /// No damage below this value (g; OpenQuake `noDamageLimit`).
    pub no_damage: f32,
}

impl Fragility {
    /// Median and β from OpenQuake `logncdf` parameters (linear mean and
    /// standard deviation): β² = ln(1 + (s/m)²), median = m / √(1 + (s/m)²).
    pub fn from_mean_stddev(mean: f64, stddev: f64) -> (f64, f64) {
        let v = 1.0 + (stddev / mean).powi(2);
        (mean / v.sqrt(), v.ln().sqrt())
    }

    /// P(DS ≥ k), k = slight..complete; the intensity measure is lognormal (ln
    /// of the median `ln_im`, within-event deviation `phi`).
    ///
    /// No-damage limit L (`noDamageLimit`): by the NRML definition the damage
    /// probability is zero if the intensity is below L; OpenQuake applies this
    /// to every ground motion value. The analytic counterpart (over the
    /// distribution of the intensity):
    ///
    /// ```text
    /// P(DS ≥ k) = ∫_{ln L}^{∞} Φ((x − ln m_k) / β) · N(x; μ, φ²) dx
    /// ```
    /// If L is far below the distribution (z = (ln L − μ)/φ < −4.5) this equals
    /// the closed form Φ((μ − ln m_k) / √(β² + φ²)); if far above (z > 4.5) it
    /// is zero (error ≤ 1 − Φ(4.5) = 3.4·10⁻⁶ in both cases); in between the
    /// bivariate normal distribution is used ([`truncated_exceedance`]). Until
    /// 2026-11-27 the limit was applied to the median (zero if μ < ln L): for
    /// classes whose L is close to the median, P(slight+) jumped 0 ↔ 0.15 at
    /// the limit (docs/bilim.md 7.8).
    pub fn exceedance(&self, ln_im: f64, phi: f64) -> [f64; N_DS] {
        let a = f64::from(self.no_damage).ln();
        let beta = f64::from(self.beta);
        if phi <= 0.0 {
            if ln_im < a {
                return [0.0; N_DS];
            }
            return self
                .median
                .map(|m| normal_cdf((ln_im - f64::from(m).ln()) / beta));
        }
        let za = (a - ln_im) / phi;
        if za > ZA_CUT {
            return [0.0; N_DS];
        }
        if za < -ZA_CUT {
            let s = (beta * beta + phi * phi).sqrt();
            return self
                .median
                .map(|m| normal_cdf((ln_im - f64::from(m).ln()) / s));
        }
        truncated_exceedance(
            za,
            self.median.map(|m| (ln_im - f64::from(m).ln()) / beta),
            phi / beta,
        )
    }
}

/// Building mix of a region: (class index, building count).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RegionStock {
    pub id: u16,
    /// All built-up cells of the region (30″). The building stock is assumed to
    /// be evenly distributed over these cells; if the shaking domain covers
    /// only part of the region, the remaining cells count as undamaged.
    pub built_cells: u32,
    pub entries: Vec<(u16, f32)>,
}

impl RegionStock {
    pub fn buildings(&self) -> f64 {
        self.entries.iter().map(|e| f64::from(e.1)).sum()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Exposure {
    pub fragility: Vec<Fragility>,
    /// Sorted by id.
    pub regions: Vec<RegionStock>,
}

/// Expected number of buildings by damage state (EXACTLY that state, not DS ≥
/// k: slight, moderate, extensive, complete).
pub type Damage = [f64; N_DS];

impl Exposure {
    pub fn region(&self, id: u16) -> Option<&RegionStock> {
        self.regions
            .binary_search_by_key(&id, |r| r.id)
            .ok()
            .map(|i| &self.regions[i])
    }

    /// Damage distribution of the region (number of buildings). `ln_im(imt)`:
    /// ln median and within-event deviation of the intensity measure at the
    /// site; `None` means that measure is unavailable (outside the model) and
    /// those classes count as undamaged.
    pub fn damage(
        &self,
        stock: &RegionStock,
        ln_im: impl Fn(FragImt) -> Option<(f64, f64)>,
    ) -> Damage {
        let ims = FragImt::ALL.map(&ln_im);
        let mut out = [0.0; N_DS];
        for &(t, n) in &stock.entries {
            let f = &self.fragility[usize::from(t)];
            let Some((mu, phi)) = ims[f.imt as usize] else {
                continue;
            };
            let p = f.exceedance(mu, phi);
            for k in 0..N_DS {
                let next = if k + 1 < N_DS { p[k + 1] } else { 0.0 };
                out[k] += f64::from(n) * (p[k] - next).max(0.0);
            }
        }
        out
    }

    pub fn write(&self, w: &mut impl Write) -> io::Result<()> {
        w.write_all(MAGIC)?;
        w.write_all(&VERSION.to_le_bytes())?;
        w.write_all(&(self.fragility.len() as u32).to_le_bytes())?;
        for f in &self.fragility {
            let b = f.name.as_bytes();
            w.write_all(
                &u16::try_from(b.len())
                    .map_err(|_| bad("ad uzun"))?
                    .to_le_bytes(),
            )?;
            w.write_all(b)?;
            w.write_all(&[f.imt as u8, 0, 0, 0])?;
            for v in f.median.iter().chain([&f.beta, &f.no_damage]) {
                w.write_all(&v.to_le_bytes())?;
            }
        }
        w.write_all(&(self.regions.len() as u32).to_le_bytes())?;
        for r in &self.regions {
            w.write_all(&r.id.to_le_bytes())?;
            w.write_all(&r.built_cells.to_le_bytes())?;
            let n = u16::try_from(r.entries.len()).map_err(|_| bad("kayıt çok"))?;
            w.write_all(&n.to_le_bytes())?;
            for &(t, b) in &r.entries {
                w.write_all(&t.to_le_bytes())?;
                w.write_all(&b.to_le_bytes())?;
            }
        }
        Ok(())
    }

    pub fn read(r: &mut impl Read) -> io::Result<Self> {
        let mut b4 = [0u8; 4];
        r.read_exact(&mut b4)?;
        if &b4 != MAGIC {
            return Err(bad("başlık yok"));
        }
        let u32_ = |r: &mut dyn Read| -> io::Result<u32> {
            let mut b = [0u8; 4];
            r.read_exact(&mut b)?;
            Ok(u32::from_le_bytes(b))
        };
        let u16_ = |r: &mut dyn Read| -> io::Result<u16> {
            let mut b = [0u8; 2];
            r.read_exact(&mut b)?;
            Ok(u16::from_le_bytes(b))
        };
        let f32_ = |r: &mut dyn Read| -> io::Result<f32> {
            let mut b = [0u8; 4];
            r.read_exact(&mut b)?;
            Ok(f32::from_le_bytes(b))
        };
        if u32_(r)? != VERSION {
            return Err(bad("desteklenmeyen sürüm"));
        }
        let n = u32_(r)? as usize;
        let mut fragility = Vec::with_capacity(n);
        for _ in 0..n {
            let len = usize::from(u16_(r)?);
            let mut name = vec![0u8; len];
            r.read_exact(&mut name)?;
            r.read_exact(&mut b4)?;
            let imt = FragImt::from_u8(b4[0]).ok_or_else(|| bad("şiddet ölçüsü"))?;
            let mut median = [0f32; N_DS];
            for m in &mut median {
                *m = f32_(r)?;
            }
            fragility.push(Fragility {
                name: String::from_utf8(name).map_err(|_| bad("ad UTF-8 değil"))?,
                imt,
                median,
                beta: f32_(r)?,
                no_damage: f32_(r)?,
            });
        }
        let n = u32_(r)? as usize;
        let mut regions = Vec::with_capacity(n);
        for _ in 0..n {
            let id = u16_(r)?;
            let built_cells = u32_(r)?;
            let k = usize::from(u16_(r)?);
            let mut entries = Vec::with_capacity(k);
            for _ in 0..k {
                let t = u16_(r)?;
                if usize::from(t) >= fragility.len() {
                    return Err(bad("tip sırası dışarıda"));
                }
                entries.push((t, f32_(r)?));
            }
            regions.push(RegionStock {
                id,
                built_cells,
                entries,
            });
        }
        if !regions.is_sorted_by_key(|r: &RegionStock| r.id) {
            return Err(bad("bölgeler sıralı değil"));
        }
        Ok(Self { fragility, regions })
    }
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("sexp: {msg}"))
}

/// Threshold (standard deviations) at which the truncated integral is skipped;
/// error ≤ 1 − Φ(4.5).
const ZA_CUT: f64 = 4.5;

/// ∫_{za}^{∞} n(z) · Φ(c + r·z) dz (n: standard normal density): the truncated
/// integral of [`Fragility::exceedance`] (z = (x − μ)/φ, c = (μ − ln m)/β, r =
/// φ/β).
///
/// If Z₁, Z₂ are independent standard normals, Φ(c + r·z) = P(Z₂ ≤ c + r·z), so
/// the integral is P(Z₁ ≥ za, Z₂ − r·Z₁ ≤ c) = Φ₂(h, k; ρ) with h = −za, k =
/// c/√(1 + r²), ρ = r/√(1 + r²). The bivariate normal distribution uses the
/// standard identity obtained by differentiating with respect to ρ (the form
/// used by Drezner & Wesolowsky 1990 and Genz 2004; the papers were NOT SEEN in
/// this session, the identity is verified against direct numerical integration
/// in the test `no_damage_limit_integral`):
///
/// ```text
/// Φ₂(h, k; ρ) = Φ(h)·Φ(k) + (1/2π) ∫₀^{asin ρ} exp(−(h² + k² − 2hk·sin θ) / (2cos² θ)) dθ
/// ```
/// The θ integral uses 8-point Gauss–Legendre. In ESRM20 β is 0.32–0.74 and φ ≈
/// 0.6 → ρ ≤ 0.9; the test `no_damage_limit_integral` compares with a fine
/// Simpson integral for β 0.25–0.9 (difference < 2·10⁻⁵).
fn truncated_exceedance(za: f64, c: [f64; N_DS], r: f64) -> [f64; N_DS] {
    static GL: std::sync::LazyLock<Vec<(f64, f64)>> =
        std::sync::LazyLock::new(|| gauss_legendre(8));
    let q = (1.0 + r * r).sqrt();
    let (h, rho) = (-za, r / q);
    let top = rho.asin();
    // The θ nodes are shared by all damage states: sin θ and 1/(2cos²θ) are
    // computed once.
    let mut nodes = [(0.0, 0.0, 0.0); 8];
    for (n, &(x, w)) in nodes.iter_mut().zip(GL.iter()) {
        let (sn, cs) = (0.5 * top * (x + 1.0)).sin_cos();
        *n = (w, sn, 0.5 / (cs * cs));
    }
    let ph = normal_cdf(h);
    let scale = 0.5 * top / (2.0 * std::f64::consts::PI);
    c.map(|c| {
        let k = c / q;
        let hk = h * h + k * k;
        let sum: f64 = nodes
            .iter()
            .map(|&(w, sn, inv)| w * (-(hk - 2.0 * h * k * sn) * inv).exp())
            .sum();
        (ph * normal_cdf(k) + scale * sum).clamp(0.0, 1.0)
    })
}

/// n-point Gauss–Legendre nodes and weights, [−1, 1]: roots of the Legendre
/// polynomial by Newton's method (start cos(π(i − ¼)/(n + ½))), weight 2 / ((1
/// − x²) P'ₙ(x)²) (Press et al. 1992, Section 4.5, `gauleg`).
fn gauss_legendre(n: usize) -> Vec<(f64, f64)> {
    let mut out = Vec::with_capacity(n);
    for i in 1..=n {
        let mut x = (std::f64::consts::PI * (i as f64 - 0.25) / (n as f64 + 0.5)).cos();
        let mut dp = 0.0;
        for _ in 0..100 {
            // Three-term recurrence: P_k.
            let (mut p0, mut p1) = (1.0, x);
            for k in 2..=n {
                let k = k as f64;
                let p2 = ((2.0 * k - 1.0) * x * p1 - (k - 1.0) * p0) / k;
                p0 = p1;
                p1 = p2;
            }
            let pn = if n == 1 { x } else { p1 };
            let pm = if n == 1 { 1.0 } else { p0 };
            dp = n as f64 * (x * pn - pm) / (x * x - 1.0);
            let dx = pn / dp;
            x -= dx;
            if dx.abs() < 1e-15 {
                break;
            }
        }
        out.push((x, 2.0 / ((1.0 - x * x) * dp * dp)));
    }
    out
}

/// Standard normal distribution function Φ(x) = ½·erfc(−x/√2). erfc: Numerical
/// Recipes in C, 2nd edition (Press et al. 1992), Section 6.2, `erfcc`
/// (Chebyshev approximation): erfc(z) ≈ t·exp(−z² − 1.26551223 +
/// t·(1.00002368 + …)), t = 1/(1 + z/2); according to the book the relative error is <
/// 1.2·10⁻⁷ for every z. The coefficients are checked in the test
/// `normal_distribution` against the values of Abramowitz & Stegun (1964) Table
/// 26.1. More than sufficient for damage probabilities.
pub fn normal_cdf(x: f64) -> f64 {
    0.5 * erfc(-x / std::f64::consts::SQRT_2)
}

fn erfc(x: f64) -> f64 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.5 * z);
    let poly = -z * z - 1.265_512_23
        + t * (1.000_023_68
            + t * (0.374_091_96
                + t * (0.096_784_18
                    + t * (-0.186_288_06
                        + t * (0.278_868_07
                            + t * (-1.135_203_98
                                + t * (1.488_515_87 + t * (-0.822_152_23 + t * 0.170_872_77))))))));
    let r = t * poly.exp();
    if x >= 0.0 { r } else { 2.0 - r }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gauss–Legendre: the weights sum to 2, the integral of x⁴ is 2/5 (8
    /// points are exact up to degree 15).
    #[test]
    fn gauss_legendre_nodes() {
        let gl = gauss_legendre(8);
        assert_eq!(gl.len(), 8);
        let sum: f64 = gl.iter().map(|p| p.1).sum();
        assert!((sum - 2.0).abs() < 1e-13);
        let x4: f64 = gl.iter().map(|&(x, w)| w * x.powi(4)).sum();
        assert!((x4 - 0.4).abs() < 1e-13);
        let x15: f64 = gl.iter().map(|&(x, w)| w * x.powi(14)).sum();
        assert!((x15 - 2.0 / 15.0).abs() < 1e-12);
    }

    /// Truncated integral: same as fine Simpson; joins the closed form
    /// continuously when the limit is far below the distribution and zero when
    /// far above; no jump at the limit.
    #[test]
    fn no_damage_limit_integral() {
        let phi = 0.6;
        let simpson = |mu: f64, m: f64, beta: f64| {
            let (a, b, n) = ((0.05f64).ln(), mu + 10.0 * phi, 20_000);
            if b <= a {
                return 0.0;
            }
            let h = (b - a) / n as f64;
            let g = |x: f64| {
                normal_cdf((x - m.ln()) / beta) * (-0.5 * ((x - mu) / phi).powi(2)).exp()
                    / (phi * (2.0 * std::f64::consts::PI).sqrt())
            };
            (0..=n)
                .map(|i| {
                    let w = if i == 0 || i == n {
                        1.0
                    } else if i % 2 == 1 {
                        4.0
                    } else {
                        2.0
                    };
                    w * g(a + i as f64 * h)
                })
                .sum::<f64>()
                * h
                / 3.0
        };
        // β: between ~0.3, the smallest in ESRM20 (ρ = r/√(1+r²) ≈ 0.89), and
        // 0.9.
        for beta in [0.25, 0.3, 0.586, 0.9] {
            let f = Fragility {
                name: "T".into(),
                imt: FragImt::Pga,
                median: [0.105, 0.2, 0.35, 0.6],
                beta,
                no_damage: 0.05,
            };
            for k in -30..=40 {
                let mu = (0.05f64).ln() + 0.1 * k as f64;
                let p = f.exceedance(mu, phi);
                for (d, &m) in f.median.iter().enumerate() {
                    let want = simpson(mu, f64::from(m), f64::from(beta));
                    assert!(
                        (p[d] - want).abs() < 2e-5,
                        "β {beta} μ {mu} DS{d}: {} {want}",
                        p[d]
                    );
                }
            }
        }
        let f = Fragility {
            name: "T".into(),
            imt: FragImt::Pga,
            median: [0.105, 0.2, 0.35, 0.6],
            beta: 0.586,
            no_damage: 0.05,
        };
        // Continuity between branches (z = ±4.5 thresholds; jump ≤ 3.4·10⁻⁶).
        let at = |z: f64| f.exceedance((0.05f64).ln() - z * phi, phi)[0];
        assert!((at(-ZA_CUT + 1e-9) - at(-ZA_CUT - 1e-9)).abs() < 3.5e-6);
        assert!(at(ZA_CUT - 1e-9) < 3.5e-6 && at(ZA_CUT + 1e-9) == 0.0);
        // Former jump: no longer zero when the median is just below the limit.
        assert!(f.exceedance((0.0499f64).ln(), phi)[0] > 0.1);
        // φ = 0: the limit is applied directly.
        assert_eq!(f.exceedance((0.049f64).ln(), 0.0), [0.0; N_DS]);
        assert!(f.exceedance((0.2f64).ln(), 0.0)[1] > 0.49);
    }

    #[test]
    fn normal_distribution() {
        // Table values (Abramowitz & Stegun 1964, Table 26.1).
        for (x, want) in [
            (0.0, 0.5),
            (1.0, 0.841_344_746),
            (-1.0, 0.158_655_254),
            (1.96, 0.975_002_105),
            (-2.5, 0.006_209_665),
            (3.0, 0.998_650_102),
        ] {
            assert!(
                (normal_cdf(x) - want).abs() < 2e-7,
                "Φ({x}) = {}",
                normal_cdf(x)
            );
        }
    }

    /// XML (linear mean, standard deviation) → median, β; against the values in
    /// the "Final" sheet of the ESRM20 xlsx (CR_LDUAL-DUH_H1, PGA, DS1: median
    /// 1.388092683636863, β 0.3594254642489141).
    #[test]
    fn median_beta_from_mean_stddev() {
        let (m, b) = Fragility::from_mean_stddev(1.481, 0.55);
        assert!((m - 1.388_092_683_6).abs() < 2e-3, "{m}");
        assert!((b - 0.359_425_464_2).abs() < 2e-3, "{b}");
    }

    fn sample() -> Exposure {
        Exposure {
            fragility: vec![Fragility {
                name: "T".into(),
                imt: FragImt::Sa03,
                median: [0.2, 0.4, 0.8, 1.6],
                beta: 0.5,
                no_damage: 0.05,
            }],
            regions: vec![RegionStock {
                id: 7,
                built_cells: 10,
                entries: vec![(0, 1000.0)],
            }],
        }
    }

    #[test]
    fn damage_distribution() {
        let e = sample();
        let s = e.region(7).unwrap();
        // IM exactly at the extensive damage median, no uncertainty: 50% for
        // extensive or worse.
        let d = e.damage(s, |imt| {
            (imt == FragImt::Sa03).then_some((0.8f64.ln(), 0.0))
        });
        let heavy_plus = d[2] + d[3];
        assert!((heavy_plus - 500.0).abs() < 1e-3, "{d:?}");
        // Total: probability of DS ≥ slight × number of buildings.
        let p1 = normal_cdf((0.8f64 / 0.2).ln() / 0.5);
        assert!((d.iter().sum::<f64>() - 1000.0 * p1).abs() < 1e-6);
        // Below the no-damage limit it is zero without uncertainty; with
        // uncertainty only the tail of the intensity above the limit
        // contributes (< 0.1 in 1000 buildings); zero if the intensity measure
        // is unavailable.
        let none = e.damage(s, |_| Some((0.01f64.ln(), 0.0)));
        assert_eq!(none, [0.0; N_DS]);
        let tail = e.damage(s, |_| Some((0.01f64.ln(), 0.6)));
        assert!(tail.iter().sum::<f64>() < 0.1, "{tail:?}");
        assert_eq!(e.damage(s, |_| None), [0.0; N_DS]);
        // Extensive damage increases with intensity.
        let lo = e.damage(s, |_| Some((0.3f64.ln(), 0.6)));
        let hi = e.damage(s, |_| Some((0.6f64.ln(), 0.6)));
        assert!(hi[2] + hi[3] > lo[2] + lo[3]);
    }

    /// The actual file in the repository (`seismira-data exposure`): 44
    /// countries, 1570 regions, 142.6 million buildings; Türkiye 9.16 million
    /// (81 provinces).
    #[test]
    fn esrm20_file() {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/exposure/esrm20.sexp"
        );
        let e = Exposure::read(&mut std::io::BufReader::new(
            std::fs::File::open(p).unwrap(),
        ))
        .unwrap();
        assert_eq!((e.regions.len(), e.fragility.len()), (1570, 511));
        let total: f64 = e.regions.iter().map(RegionStock::buildings).sum();
        assert!((total - 142_569_004.0).abs() < 2e3, "{total}");
        for f in &e.fragility {
            assert!(
                f.median.is_sorted() && f.beta > 0.0 && f.no_damage > 0.0,
                "{f:?}"
            );
        }
    }

    #[test]
    fn write_read() {
        let e = sample();
        let mut buf = Vec::new();
        e.write(&mut buf).unwrap();
        assert_eq!(Exposure::read(&mut buf.as_slice()).unwrap(), e);
    }
}
