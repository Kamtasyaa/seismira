//! Ground motion prediction equations (GMPE), CLAUDE.md Section 7.4.

pub mod asb14;
pub mod ask14;
pub mod bssa14;
pub mod cb14;
pub mod cy14;
pub mod ngaw2;
pub mod psbah20;

/// Region for the regional adjustments of the shallow crustal NGA-West2 models
/// (from the country of the epicentre, [`CrustRegion::from_iso`]). Each model
/// distinguishes only the regions it defines; the others use the base model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CrustRegion {
    /// Base model (global / California; the "default" branch of the models).
    #[default]
    Global,
    California,
    Japan,
    Taiwan,
    China,
    Turkey,
    Italy,
    NewZealand,
}

impl CrustRegion {
    /// From an ISO 3166-1 alpha-2 country code. California is not distinguished
    /// (for the USA the global / California branch is the same: BSSA14 Δc3
    /// "global/CATW", ASK14 and CB14 California = base model).
    pub fn from_iso(code: &str) -> CrustRegion {
        match code {
            "JP" => CrustRegion::Japan,
            "TW" => CrustRegion::Taiwan,
            "CN" => CrustRegion::China,
            "TR" => CrustRegion::Turkey,
            "IT" => CrustRegion::Italy,
            "NZ" => CrustRegion::NewZealand,
            _ => CrustRegion::Global,
        }
    }
}

/// Ground motion measure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Imt {
    /// Peak ground acceleration (g).
    Pga,
    /// Peak ground velocity (cm/s).
    Pgv,
    /// 5%-damped spectral acceleration (g), period (s).
    Sa(f64),
}

/// Lognormal prediction: mean and standard deviations in natural logarithm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LnMotion {
    /// ln(value); units: g for PGA and SA, cm/s for PGV.
    pub mean: f64,
    /// Total standard deviation (ln).
    pub sigma: f64,
    /// Between-event standard deviation (ln); for the range in Section 7.8.
    pub tau: f64,
}

impl LnMotion {
    pub fn median(&self) -> f64 {
        self.mean.exp()
    }
}

/// Log-log interpolation from the neighbouring periods for an SA period not in
/// the table (Section 7.4): ln y is linear in the logarithm of the period.
/// `periods` in increasing order; `at(k)` is the prediction at the k-th period.
/// `None` outside the table.
pub(crate) fn interp_period(
    periods: &[f64],
    period: f64,
    at: impl Fn(usize) -> LnMotion,
) -> Option<LnMotion> {
    if !(*periods.first()?..=*periods.last()?).contains(&period) {
        return None;
    }
    let k = periods.partition_point(|&p| p < period);
    if (periods[k] - period).abs() < 1e-9 {
        return Some(at(k));
    }
    let (a, b) = (at(k - 1), at(k));
    let f = (period / periods[k - 1]).ln() / (periods[k] / periods[k - 1]).ln();
    let lerp = |x: f64, y: f64| x + f * (y - x);
    Some(LnMotion {
        mean: lerp(a.mean, b.mean),
        sigma: lerp(a.sigma, b.sigma),
        tau: lerp(a.tau, b.tau),
    })
}
