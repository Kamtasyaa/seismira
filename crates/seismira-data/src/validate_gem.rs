//! `validate-gem` command: compares the mean loss ratio per region (Adm1) of
//! the GEM vulnerability model with observations (Phase 9, CLAUDE.md Section
//! 14).
//!
//! The chain is the same as in the application: our fault geometry, the Vs30
//! map, the region raster, `damage::loss_regions` (step = twice the fine step),
//! Slab2 (Parker region for an intraslab earthquake). The earthquakes of a
//! sequence are computed separately and the loss ratios are combined assuming
//! independence: r = 1 − (1 − r₁)(1 − r₂) (as in validate-damage; no damage
//! accumulation).
//!
//! Event parameters: USGS ComCat (epicentre, depth, Mww nodal plane; the one
//! matching the fault trace), queried 2026-11-23.
//!
//! Observations: Kumamoto (below) and the states of Puebla 2017 (CENAPRED 2018,
//! [`observed_counts`]); for Ridgecrest only the model is printed:
//! - Damage to housing in Kumamoto prefecture, Kumamoto Prefecture Crisis
//!   Management and Disaster Prevention Division, "平成28年熊本地震等に係る被害状況について 第253報"
//!   (2017-08-10): totally destroyed (全壊) 8,648, half (半壊) 34,186, partial
//!   (一部破損) 153,557 buildings (棟). Note: some municipalities count applications
//!   for damage certificates; apartment buildings may have been counted twice.
//! - Class → loss ratio range: Cabinet Office damage assessment guideline
//!   (平成13年 府政防第518号; 2021 edition r303shishin_1.pdf): 全壊 ≥ 50%, 半壊 20–50%, in
//!   2016 一部破損 < 20% (the 準半壊 distinction came in 2020). Lower limit: 0.5·全壊 +
//!   0.2·半壊; upper limit: 1·全壊 + 0.5·半壊 + 0.2·一部.
//! - Denominator: number of GEM residential (RES) buildings, JP-43 (Adm1
//!   summary; 563,634).
//!
//! The comparison is rough: the observation is a ratio of the NUMBER of
//! dwellings, the model a VALUE-weighted ratio over all occupancies.

use anyhow::{Context, Result};
use seismira_core::damage::{self, VulnCurves};
use seismira_core::grid::{Base, Domain};
use seismira_core::quake::{FaultType, Quake, Setting};
use seismira_core::region::RegionMap;
use seismira_core::shaking::Scenario;
use seismira_core::site::Vs30Map;
use seismira_core::slab::Slab2;
use seismira_core::traveltime::TravelTimes;
use seismira_core::vulnerability::VulnModel;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

#[allow(clippy::too_many_arguments)]
fn quake(
    lon: f64,
    lat: f64,
    depth: f64,
    mw: f64,
    strike: f64,
    dip: f64,
    rake: f64,
    setting: Setting,
) -> Quake {
    let mut q = Quake::new((lon, lat));
    q.depth_km = depth;
    q.mw = mw;
    q.strike = strike;
    q.dip = dip;
    q.rake = rake;
    q.fault = FaultType::from_rake(rake);
    q.setting = setting;
    q
}

struct Sequence {
    name: &'static str,
    events: Vec<(&'static str, Quake)>,
    /// Regions to print (ISO 3166-2, Natural Earth code).
    regions: &'static [&'static str],
}

fn sequences() -> Vec<Sequence> {
    use Setting::{Intraslab, ShallowCrust as Crust};
    vec![
        Sequence {
            name: "2016 Kumamoto",
            events: vec![
                (
                    "us20005hzn Mw 6,2 öncü",
                    quake(130.7042, 32.788, 9.0, 6.2, 210.0, 81.0, 164.0, Crust),
                ),
                (
                    "us20005iis Mw 7,0 ana şok",
                    quake(130.7543, 32.7906, 10.0, 7.0, 224.0, 66.0, -151.0, Crust),
                ),
            ],
            regions: &["JP-43", "JP-44", "JP-42", "JP-45", "JP-41", "JP-40"],
        },
        Sequence {
            name: "2019 Ridgecrest",
            events: vec![
                (
                    "ci38443183 Mw 6,4 öncü",
                    quake(-117.5038, 35.7053, 10.5, 6.4, 226.25, 81.76, 1.21, Crust),
                ),
                (
                    "ci38457511 Mw 7,1 ana şok",
                    quake(-117.5993, 35.7695, 8.0, 7.1, 320.79, 83.91, -171.28, Crust),
                ),
            ],
            regions: &["US-CA", "US-NV"],
        },
        Sequence {
            name: "2017 Puebla",
            events: vec![(
                "us2000ar20 Mw 7,1",
                quake(
                    -98.4887, 18.5499, 48.0, 7.1, 299.27, 43.98, -82.1, Intraslab,
                ),
            )],
            regions: &[
                "MX-MOR", "MX-PUE", "MX-DIF", "MX-MEX", "MX-GRO", "MX-OAX", "MX-TLA",
            ],
        },
    ]
}

/// Observed damage counts: (total, partial, minor, denominator). The class →
/// loss ratio range comes from the Japanese assessment thresholds as for
/// Kumamoto (total ≥ 50%, partial 20–50%, minor < 20%): lower = 0.5·total +
/// 0.2·partial, upper = total + 0.5·partial + 0.2·minor. In Mexico the classes
/// have no percentage definition; ASSUMPTION: the same bands (consistent with
/// the FONDEN support amounts partial / total = 28,000 / 120,000 ≈ 0.23;
/// CENAPRED 2018, text).
fn observed_counts(iso: &str) -> Option<(f64, f64, f64, f64)> {
    Some(match iso {
        // Kumamoto Prefecture 第253報 (2017-08-10): 全壊 / 半壊 / 一部破損 buildings; the
        // denominator is the number of GEM residential BUILDINGS (JP-43).
        "JP-43" => (8_648.0, 34_186.0, 153_557.0, 563_634.0),
        // CENAPRED (2018), "Impacto socioeconómico de los principales desastres
        // ocurridos en México 2017", 19 September earthquake, dwellings
        // (vivienda); denominator GEM dwellings (DWELLINGS). Morelos: Table
        // 3.108 (SEDATU), partial 9,697, total 6,104.
        "MX-MOR" => (6_104.0, 9_697.0, 0.0, 824_111.0),
        // Puebla: Table 3.135 (FONDEN), partial 22,707, total 5,638.
        "MX-PUE" => (5_638.0, 22_707.0, 0.0, 2_204_238.0),
        // Edo. de México: Table 3.151 (SEDATU), total 2,494 + relocation 208,
        // partial 2,109, minor 1,249.
        "MX-MEX" => (2_702.0, 2_109.0, 1_249.0, 5_525_475.0),
        // Guerrero (19 September, 19 municipalities): 3,928 damaged; partial
        // 1,443, total 2,047, the remaining 438 counted as minor (text).
        "MX-GRO" => (2_047.0, 1_443.0, 438.0, 1_231_314.0),
        // Tlaxcala: 34 dwellings, 23 partial, 11 minor (text).
        "MX-TLA" => (0.0, 23.0, 11.0, 436_069.0),
        // Ciudad de México: Table 3.71 (Plataforma CDMX, June 2018), BUILDINGS
        // (inmueble): red (demolition) 529 → total, green (repairable
        // structural) 10,531 → partial, yellow (minor) 3,752. The denominator
        // is the number of GEM residential BUILDINGS (345,336; the GEM building
        // count for CDMX may be low).
        "MX-DIF" => (529.0, 10_531.0, 3_752.0, 345_336.0),
        _ => return None,
    })
}

/// Observed loss ratio range (the rule above).
fn observed(iso: &str) -> Option<(f64, f64)> {
    let (total, partial, minor, n) = observed_counts(iso)?;
    Some((
        (0.5 * total + 0.2 * partial) / n,
        (total + 0.5 * partial + 0.2 * minor) / n,
    ))
}

pub fn run(slab_path: &Path) -> Result<()> {
    let data = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../data"));
    let tt = TravelTimes::load(&data.join("traveltime/ak135.ttt"))?;
    let vs30 = Vs30Map::open(std::fs::read(data.join("vs30/vs30.sras"))?)?;
    let regions = RegionMap::open(std::fs::read(data.join("regions/admin1.sras"))?)?;
    let infos = seismira_core::region::read_infos(&mut std::io::BufReader::new(
        std::fs::File::open(data.join("regions/admin1.sreg"))?,
    ))?;
    let model = VulnModel::read(&mut std::io::BufReader::new(
        std::fs::File::open(data.join("gem/gem.svul")).context("data/gem/gem.svul")?,
    ))?;
    let curves = VulnCurves::new(&model);
    let slab = Slab2::load(slab_path).with_context(|| slab_path.display().to_string())?;
    let iso_to_id: HashMap<&str, u16> = infos
        .iter()
        .enumerate()
        .map(|(i, r)| (r.iso.as_str(), (i + 1) as u16))
        .collect();
    let g = vs30.grid();
    let base = Base {
        west: g.west,
        north: g.north,
        cell: g.cell,
    };

    for seq in sequences() {
        println!("\n## {}", seq.name);
        let mut per_event: Vec<HashMap<u16, [f64; 3]>> = Vec::new();
        for (name, q) in seq.events {
            let t = std::time::Instant::now();
            let scenario = Scenario::with_slab(q, &tt, Some(&slab))
                .with_crust_region(crate::crust_region_at(q.epicenter)?);
            let domain = Domain::for_scenario(&scenario, base);
            let win = vs30.window(domain.col0, domain.row0, domain.w, domain.h)?;
            let ids = regions.window(domain.col0, domain.row0, domain.w, domain.h)?;
            let step = (domain.fine_step() * 2).max(2);
            let cancel = AtomicBool::new(false);
            let l = damage::loss_regions(
                &scenario,
                &curves,
                &domain,
                step,
                &ids,
                Some(&win),
                &cancel,
                |_| false,
            )
            .context("iptal")?;
            println!("{name}: {} bölge ({} ms)", l.len(), t.elapsed().as_millis());
            per_event.push(l.into_iter().map(|r| (r.id, r.ratio)).collect());
        }
        println!(
            "\n| Bölge | model ortalama kayıp oranı % (olası) | gözlenen % | model / gözlenen |"
        );
        println!("|---|---|---|---|");
        for iso in seq.regions {
            let id = *iso_to_id
                .get(iso)
                .with_context(|| format!("{iso} bölgesi yok"))?;
            let mut keep = [1.0; 3];
            for e in &per_event {
                if let Some(r) = e.get(&id) {
                    for k in 0..3 {
                        keep[k] *= 1.0 - r[k];
                    }
                }
            }
            let [m, lo, hi] = keep.map(|k| (1.0 - k) * 100.0);
            let (obs, ratio) = match observed(iso) {
                Some((a, b)) => (
                    format!("{:.3}–{:.3}", a * 100.0, b * 100.0),
                    format!("×{:.1}–{:.1}", m / (b * 100.0), m / (a * 100.0)),
                ),
                None => ("—".into(), "—".into()),
            };
            let name = &infos[id as usize - 1].name_en;
            println!("| {iso} {name} | {m:.2} ({lo:.2}–{hi:.2}) | {obs} | {ratio} |");
        }
    }
    Ok(())
}
