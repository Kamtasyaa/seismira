//! Model average (logic tree) for shallow crust: by default the equally
//! weighted average of the four NGA-West2 models, ASK14, BSSA14, CB14, CY14
//! (CLAUDE.md Sections 7.4 and 15 on the model average; user decision
//! 2026-11-24, rationale in docs/dogrulama.md on the four NGA-West2 models).
//! The user can change the weights and add the Akkar, Sandıkkaya & Bommer
//! (2014) Europe–Middle East model ([`asb14`]) ([`Weights`]; its default weight
//! is 0, so the default results do not change).
//!
//! The models are averaged in ln space with the weights (the default equal
//! weights are a CHOICE; not tuned to data). The weights are renormalized among
//! the models valid at the site. Regional adjustments use the regions each
//! model defines ([`CrustRegion`]; ASB14 has no regional term).
//!
//! Standard deviation: variance of the mixture distribution, σ² = Σ wᵢ (σᵢ² +
//! (μᵢ − μ̄)²); likewise τ² = Σ wᵢ (τᵢ² + (μᵢ − μ̄)²). The difference between
//! models (epistemic) is common to all sites, so it is also added to the
//! between-event part (τ). CHOICE (no recipe in the sources); it widens the
//! uncertainty range slightly.
//!
//! Range: each model is called with its own published range; Vs30 is clamped to
//! each model's range (ASK14 uses 1000 above 1000 m/s). A model outside its
//! range (e.g. BSSA14 normal fault Mw > 7, CB14 hypocentre > 20 km or dip <
//! 15°, ASB14 Rjb > 200 km or Mw > 8) does not take part in the average; if
//! none is valid, `None`. When a model drops out, the average has a small jump
//! at that limit (docs/bilim.md 7.4).

use super::{CrustRegion, Imt, LnMotion, asb14, ask14, bssa14, cb14, cy14};
use crate::quake::FaultType;

/// Input for one site (the union needed by the four models).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Input {
    pub mw: f64,
    pub rrup: f64,
    pub rjb: f64,
    pub rx: f64,
    pub ztor: f64,
    /// Hypocentre depth (km), for CB14.
    pub zhyp: f64,
    pub dip: f64,
    /// Rupture width (km), for the hanging wall term of ASK14 and CB14.
    pub width: f64,
    pub fault: FaultType,
    pub vs30: f64,
    pub region: CrustRegion,
    /// Centred DPP (directivity; used only by CY14, the other three models have
    /// no directivity term). 0: average directivity.
    pub dpp: f64,
    /// Model weights (logic tree).
    pub weights: Weights,
}

/// Distance limit (km, Rrup): common limit of the four models (BSSA14 Rjb ≤
/// 400).
pub const MAX_RRUP_KM: f64 = 300.0;
/// Vs30 range (m/s): the map value is clamped to it (the lower limit of CY14
/// and ASK14 is 180; the upper limit is the 1500 of CY14 / BSSA14 / CB14).
pub const VS30_MIN: f64 = 180.0;
pub const VS30_MAX: f64 = 1500.0;

/// Models in the average.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    Ask14,
    Bssa14,
    Cb14,
    Cy14,
    Asb14,
}

pub const MODELS: [Model; 5] = [
    Model::Ask14,
    Model::Bssa14,
    Model::Cb14,
    Model::Cy14,
    Model::Asb14,
];

impl Model {
    /// Short name (code and export; not interface text).
    pub fn code(self) -> &'static str {
        match self {
            Model::Ask14 => "ASK14",
            Model::Bssa14 => "BSSA14",
            Model::Cb14 => "CB14",
            Model::Cy14 => "CY14",
            Model::Asb14 => "ASB14",
        }
    }

    fn index(self) -> usize {
        MODELS.iter().position(|&m| m == self).expect("model")
    }
}

/// Logic tree weights, in the order of [`MODELS`]. Cannot be negative; the sum
/// need not be one (normalized at each site among the valid models). Default:
/// the four NGA-West2 models equal, ASB14 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Weights(pub [f64; 5]);

impl Default for Weights {
    fn default() -> Self {
        Weights([1.0, 1.0, 1.0, 1.0, 0.0])
    }
}

impl Weights {
    pub fn get(&self, m: Model) -> f64 {
        self.0[m.index()].max(0.0)
    }

    pub fn set(&mut self, m: Model, w: f64) {
        self.0[m.index()] = w.max(0.0);
    }

    /// Does at least one model have a weight above zero?
    pub fn any(&self) -> bool {
        MODELS.iter().any(|&m| self.get(m) > 0.0)
    }

    /// Weight normalized to a sum of one (for display); 0 if all are zero.
    pub fn share(&self, m: Model) -> f64 {
        let sum: f64 = MODELS.iter().map(|&k| self.get(k)).sum();
        if sum > 0.0 { self.get(m) / sum } else { 0.0 }
    }
}

/// Prediction of a single model (Vs30 is clamped to the model's range).
pub fn predict_one(model: Model, imt: Imt, i: &Input) -> Option<LnMotion> {
    let vs = |lo: f64, hi: f64| i.vs30.clamp(lo, hi);
    match model {
        Model::Ask14 => ask14::predict(
            imt,
            &ask14::Input {
                mw: i.mw,
                rrup: i.rrup,
                rjb: i.rjb,
                rx: i.rx,
                ztor: i.ztor,
                dip: i.dip,
                width: i.width,
                fault: i.fault,
                vs30: vs(ask14::VS30_MIN, ask14::VS30_MAX),
                region: i.region,
            },
        ),
        Model::Bssa14 => bssa14::predict(
            imt,
            &bssa14::Input {
                mw: i.mw,
                rjb: i.rjb,
                fault: i.fault,
                vs30: vs(bssa14::VS30_MIN, bssa14::VS30_MAX),
                region: i.region,
            },
        ),
        Model::Cb14 => cb14::predict(
            imt,
            &cb14::Input {
                mw: i.mw,
                rrup: i.rrup,
                rjb: i.rjb,
                rx: i.rx,
                ztor: i.ztor,
                zhyp: i.zhyp,
                dip: i.dip,
                width: i.width,
                fault: i.fault,
                vs30: vs(cb14::VS30_MIN, cb14::VS30_MAX),
                region: i.region,
            },
        ),
        // CY14 regional branch: Japan / Italy / China (module notes of
        // cy14.rs).
        Model::Cy14 => cy14::predict(
            imt,
            &cy14::Input {
                mw: i.mw,
                rrup: i.rrup,
                rjb: i.rjb,
                rx: i.rx,
                ztor: i.ztor,
                dip: i.dip,
                fault: i.fault,
                vs30: vs(cy14::VS30_MIN, cy14::VS30_MAX),
                dpp: i.dpp,
                region: i.region,
            },
        ),
        Model::Asb14 => asb14::predict(
            imt,
            &asb14::Input {
                mw: i.mw,
                rjb: i.rjb,
                rrup: i.rrup,
                zhyp: i.zhyp,
                fault: i.fault,
                vs30: vs(asb14::VS30_MIN, asb14::VS30_MAX),
            },
        ),
    }
}

/// Weighted average (module notes). `None` if no model is valid.
pub fn predict(imt: Imt, i: &Input) -> Option<LnMotion> {
    if i.rrup > MAX_RRUP_KM {
        return None;
    }
    let mut ms = [(
        0.0,
        LnMotion {
            mean: 0.0,
            sigma: 0.0,
            tau: 0.0,
        },
    ); MODELS.len()];
    let mut n = 0;
    for m in MODELS {
        let w = i.weights.get(m);
        if w <= 0.0 {
            continue;
        }
        if let Some(p) = predict_one(m, imt, i) {
            ms[n] = (w, p);
            n += 1;
        }
    }
    combine(&ms[..n])
}

/// Mixture: weighted mean of the ln means and the mixture variance.
fn combine(ms: &[(f64, LnMotion)]) -> Option<LnMotion> {
    let total: f64 = ms.iter().map(|(w, _)| w).sum();
    if ms.is_empty() || total <= 0.0 {
        return None;
    }
    let avg = |f: &dyn Fn(&LnMotion) -> f64| ms.iter().map(|(w, m)| w * f(m)).sum::<f64>() / total;
    let mean = avg(&|m| m.mean);
    let spread = avg(&|m| (m.mean - mean).powi(2));
    let var = avg(&|m| m.sigma * m.sigma) + spread;
    let tau2 = avg(&|m| m.tau * m.tau) + spread;
    Some(LnMotion {
        mean,
        sigma: var.sqrt(),
        tau: tau2.sqrt(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> Input {
        Input {
            mw: 7.0,
            rrup: 20.0,
            rjb: 20.0,
            rx: -20.0,
            ztor: 0.0,
            zhyp: 10.0,
            dip: 90.0,
            width: 15.0,
            fault: FaultType::StrikeSlip,
            vs30: 400.0,
            region: CrustRegion::Global,
            dpp: 0.0,
            weights: Weights::default(),
        }
    }

    /// The average is the ln mean of the individual model predictions; σ cannot
    /// be smaller than the smallest model σ.
    #[test]
    fn equal_weight_mean() {
        let i = input();
        for imt in [Imt::Pga, Imt::Pgv, Imt::Sa(0.3), Imt::Sa(1.0)] {
            let each: Vec<LnMotion> = MODELS[..4]
                .iter()
                .map(|&m| predict_one(m, imt, &i).unwrap())
                .collect();
            let p = predict(imt, &i).unwrap();
            let mean = each.iter().map(|m| m.mean).sum::<f64>() / 4.0;
            assert!((p.mean - mean).abs() < 1e-12);
            let min_sigma = each.iter().map(|m| m.sigma).fold(f64::MAX, f64::min);
            assert!(p.sigma >= min_sigma, "{p:?} {each:?}");
            assert!(p.tau <= p.sigma);
        }
    }

    /// A model outside its range drops out: for a normal fault Mw 7.5, BSSA14
    /// (≤ 7) is absent and CB14 (≤ 7.5) is present; with the hypocentre at 25
    /// km CB14 is absent.
    #[test]
    fn out_of_range_model_is_dropped() {
        let i = Input {
            mw: 7.5,
            fault: FaultType::Normal,
            dip: 55.0,
            ..input()
        };
        let ok = |m, i: &Input| predict_one(m, Imt::Pgv, i).is_some();
        assert!(!ok(Model::Bssa14, &i));
        assert!(ok(Model::Cb14, &i));
        assert!(predict(Imt::Pgv, &i).is_some());
        let deep = Input {
            zhyp: 25.0,
            ..input()
        };
        assert!(!ok(Model::Cb14, &deep));
        assert!(predict(Imt::Pgv, &deep).is_some());
        assert!(
            predict(
                Imt::Pgv,
                &Input {
                    rrup: 301.0,
                    rjb: 301.0,
                    ..input()
                }
            )
            .is_none()
        );
    }

    /// Above 1000 m/s ASK14 takes part with Vs30 clamped to 1000.
    #[test]
    fn ask14_vs30_is_clamped() {
        let at = |vs30| predict_one(Model::Ask14, Imt::Pga, &Input { vs30, ..input() }).unwrap();
        assert_eq!(at(1400.0), at(1000.0));
        assert_ne!(at(900.0), at(1000.0));
    }

    /// Weights: full weight on one model gives that model; adding ASB14 shifts
    /// the average by its weight; beyond 200 km ASB14 drops out.
    #[test]
    fn weights_check() {
        let base = input();
        let only = |m: Model| {
            let mut w = Weights([0.0; 5]);
            w.set(m, 1.0);
            Input { weights: w, ..base }
        };
        for m in MODELS {
            let p = predict(Imt::Pga, &only(m)).unwrap();
            let one = predict_one(m, Imt::Pga, &base).unwrap();
            assert!((p.mean - one.mean).abs() < 1e-12, "{m:?}");
            assert!((p.sigma - one.sigma).abs() < 1e-12, "{m:?}");
        }
        let nga = predict(Imt::Pga, &base).unwrap();
        let asb = predict_one(Model::Asb14, Imt::Pga, &base).unwrap();
        let mut w = Weights::default();
        w.set(Model::Asb14, 4.0); // NGA total 4: half and half
        let mixed = predict(Imt::Pga, &Input { weights: w, ..base }).unwrap();
        assert!((mixed.mean - 0.5 * (nga.mean + asb.mean)).abs() < 1e-9);
        assert!((w.share(Model::Asb14) - 0.5).abs() < 1e-12);
        // No ASB14 at 250 km: only the four NGA-West2 models.
        let far = Input {
            rrup: 250.0,
            rjb: 250.0,
            rx: -250.0,
            weights: w,
            ..base
        };
        let far_nga = Input {
            weights: Weights::default(),
            ..far
        };
        assert_eq!(predict(Imt::Pga, &far), predict(Imt::Pga, &far_nga));
        // If only ASB14 is selected, 250 km is outside the model.
        assert!(
            predict(
                Imt::Pga,
                &Input {
                    rrup: 250.0,
                    rjb: 250.0,
                    ..only(Model::Asb14)
                }
            )
            .is_none()
        );
        // All zero: no prediction.
        assert!(
            predict(
                Imt::Pga,
                &Input {
                    weights: Weights([0.0; 5]),
                    ..base
                }
            )
            .is_none()
        );
        assert!(!Weights([0.0; 5]).any() && Weights::default().any());
    }
}
