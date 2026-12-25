//! `validate-damage` command: compares the estimated fraction of extensive
//! damage / collapse per province in the 2023 Kahramanmaraş earthquakes with
//! the official damage assessment (Phase 6, CLAUDE.md Section 14).
//!
//! The same as the application's chain: our fault geometry, the Vs30 map, the
//! ESRM20 building stock, `damage::regions` (step = twice the fine step). The
//! two mainshocks (USGS: Mw 7.8 Pazarcık, Mw 7.5 Elbistan) are computed
//! separately and the FRACTIONS of extensive damage per province are combined
//! assuming independence: f = 1 − (1 − f₁)(1 − f₂). No aftershocks (e.g. 20
//! February Mw 6.4 Hatay).
//!
//! Observation: SBB (March 2023) Table 20, ÇŞİDB damage assessment, number of
//! DWELLINGS (to be demolished urgently + heavily damaged + collapsed). The
//! denominator of the fraction is the ESRM20 number of dwellings (housing stock
//! of the same province; the report does not give the official total number of
//! dwellings). Comparison of building counts: SBB Table 11 (MAKS) with the
//! ESRM20 building total.
//!
//! Dwelling-weighted model (2026-11-24): the observation is a number of
//! DWELLINGS (flats), the application's model a number of BUILDINGS
//! (residential + commercial + industrial). To put both on the same scale, the
//! DWELLINGS column of the ESRM20 residential inventory of Türkiye
//! (`Exposure_Model_Turkey_Res.csv`) is distributed over the fragility types
//! with the ESRM20 type mapping (`esrm20_exposure_vulnerability_mapping.csv`),
//! and the same damage chain is also run with this "dwelling stock": fraction =
//! heavily damaged dwellings / dwellings. The built-up cells (built_cells) are
//! the same as for the stock in the application.

use anyhow::{Context, Result};
use seismira_core::damage::{self, RegionDamage};
use seismira_core::exposure::{Exposure, RegionStock};
use seismira_core::grid::{Base, Domain};
use seismira_core::quake::{FaultType, Quake};
use seismira_core::region::RegionMap;
use seismira_core::shaking::Scenario;
use seismira_core::site::Vs30Map;
use seismira_core::traveltime::TravelTimes;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// USGS event pages (us6000jllz, us6000jlqa): epicentre, depth, Mww nodal plane
/// (the one matching the fault trace).
///
/// Pazarcık (2026-11-24): the application's built-in scenario (268 × 15 km from
/// the ShakeMap rupture model, hypocentre at 57% along strike), because the
/// automatic size (234 km with TMG17, hypocentre in the middle) does not cover
/// the southern end of the actual rupture (Hatay). Elbistan with the automatic
/// size (146 km; observed ~150 km).
fn events() -> Result<Vec<(&'static str, Quake)>> {
    let mk = |lon, lat, depth, mw, strike, dip| {
        let mut q = Quake::new((lon, lat));
        q.depth_km = depth;
        q.mw = mw;
        q.strike = strike;
        q.dip = dip;
        q.fault = FaultType::StrikeSlip;
        q.rake = 0.0;
        q
    };
    Ok(vec![
        (
            "Mw 7,8 Pazarcık (hazır senaryo)",
            crate::scenario_quake("kahramanmaras2023")?,
        ),
        (
            "Mw 7,5 Elbistan",
            mk(37.1962, 38.0106, 7.4, 7.5, 277.2, 77.9),
        ),
    ])
}

/// GHSL weight experiment (`SEISMIRA_GHSL=<GHS_BUILT_S…tif>`): the province stock is distributed over
/// the built-up cells of the province in proportion to the GHSL built-up area
/// of the cell instead of equally. `quant`: the weight is rounded to 3-bit
/// logarithmic levels (trial to fit it into the two spare bits of the region
/// raster).
struct Ghsl {
    tif: std::sync::Mutex<crate::geotiff::GeoTiff>,
    totals: HashMap<u16, f64>,
    quant: bool,
}

impl Ghsl {
    fn weight(&self, v: f32) -> f32 {
        if v.is_nan() || v <= 0.0 {
            return 0.0;
        }
        if !self.quant {
            return v;
        }
        // Cell area ~0.64 km² (30″, 37° N): share = v / 640,000 m². Levels
        // (upper limit of the share): 2, 4, 8, 16, 32, 64%, above; the
        // representative of a level is the geometric mean of the interval.
        let f = f64::from(v) / 640_000.0;
        let edges = [0.02, 0.04, 0.08, 0.16, 0.32, 0.64];
        let k = edges.iter().position(|&e| f < e).unwrap_or(edges.len());
        let lo = if k == 0 { 0.01 } else { edges[k - 1] };
        let hi = if k < edges.len() { edges[k] } else { 1.0 };
        ((lo * hi).sqrt() * 640_000.0) as f32
    }

    fn load(path: &Path, regions: &RegionMap<Vec<u8>>, base: Base, quant: bool) -> Result<Self> {
        use seismira_core::region::{BUILT_BIT, ID_MASK};
        let mut g = Ghsl {
            tif: std::sync::Mutex::new(crate::geotiff::GeoTiff::open(path)?),
            totals: HashMap::new(),
            quant,
        };
        // Türkiye and its neighbours: all of the provinces are in this box.
        let (w0, e0, s0, n0) = (25.0, 46.0, 35.0, 43.0);
        let col0 = ((w0 - base.west) / base.cell).floor() as i64;
        let row0 = ((base.north - n0) / base.cell).floor() as i64;
        let w = ((e0 - w0) / base.cell).ceil() as u32;
        let h = ((n0 - s0) / base.cell).ceil() as u32;
        let ids = regions.window(col0, row0, w, h)?;
        let mut totals: HashMap<u16, f64> = HashMap::new();
        for r in 0..h {
            for c in 0..w {
                let raw = ids[(r * w + c) as usize];
                if raw & BUILT_BIT == 0 {
                    continue;
                }
                let lon = base.west + (col0 as f64 + f64::from(c) + 0.5) * base.cell;
                let lat = base.north - (row0 as f64 + f64::from(r) + 0.5) * base.cell;
                let raw_v = g.tif.get_mut().expect("kilit").value_at(lon, lat)?;
                let v = g.weight(raw_v);
                *totals.entry(raw & ID_MASK).or_default() += f64::from(v);
            }
        }
        g.totals = totals;
        Ok(g)
    }

    fn window(&self, domain: &Domain, ids: &[u16]) -> Result<Vec<f32>> {
        use seismira_core::region::BUILT_BIT;
        let b = domain.base;
        let mut out = vec![0.0f32; ids.len()];
        let mut tif = self.tif.lock().expect("kilit");
        for r in 0..domain.h {
            for c in 0..domain.w {
                let k = (r * domain.w + c) as usize;
                if ids[k] & BUILT_BIT == 0 {
                    continue;
                }
                let lon = b.west + (domain.col0 as f64 + f64::from(c) + 0.5) * b.cell;
                let lat = b.north - (domain.row0 as f64 + f64::from(r) + 0.5) * b.cell;
                out[k] = self.weight(tif.value_at(lon, lat)?);
            }
        }
        Ok(out)
    }
}

/// (region id → damage) for an earthquake.
fn run_event(
    q: Quake,
    tt: &TravelTimes,
    vs30: &Vs30Map<Vec<u8>>,
    regions: &RegionMap<Vec<u8>>,
    exposure: &Exposure,
    ghsl: Option<&Ghsl>,
) -> Result<HashMap<u16, RegionDamage>> {
    let scenario = Scenario::new(q, tt).with_crust_region(crate::crust_region_at(q.epicenter)?);
    let g = vs30.grid();
    let base = Base {
        west: g.west,
        north: g.north,
        cell: g.cell,
    };
    let domain = Domain::for_scenario(&scenario, base);
    let win = vs30.window(domain.col0, domain.row0, domain.w, domain.h)?;
    let ids = regions.window(domain.col0, domain.row0, domain.w, domain.h)?;
    let step = (domain.fine_step() * 2).max(2);
    let cancel = AtomicBool::new(false);
    let cells = ghsl.map(|g| g.window(&domain, &ids)).transpose()?;
    let tot = ghsl.map(|g| &g.totals);
    let totals = move |id: u16| tot.and_then(|t| t.get(&id).copied());
    let weights = cells.as_deref().map(|c| damage::CellWeights {
        cells: c,
        totals: &totals,
    });
    let out = damage::regions_weighted(
        &scenario,
        exposure,
        &domain,
        step,
        &ids,
        Some(&win),
        weights.as_ref(),
        &cancel,
    )
    .context("iptal")?;
    Ok(out.into_iter().map(|d| (d.id, d)).collect())
}

pub fn run(sbb_csv: &Path, esrm20_turkey_res: &Path) -> Result<()> {
    let data = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../data"));
    let tt = TravelTimes::load(&data.join("traveltime/ak135.ttt"))?;
    let vs30 = Vs30Map::open(std::fs::read(data.join("vs30/vs30.sras"))?)?;
    let regions = RegionMap::open(std::fs::read(data.join("regions/admin1.sras"))?)?;
    let infos = seismira_core::region::read_infos(&mut std::io::BufReader::new(
        std::fs::File::open(data.join("regions/admin1.sreg"))?,
    ))?;
    let exposure = Exposure::read(&mut std::io::BufReader::new(std::fs::File::open(
        data.join("exposure/esrm20.sexp"),
    )?))?;
    let iso_to_id: HashMap<&str, u16> = infos
        .iter()
        .enumerate()
        .map(|(i, r)| (r.iso.as_str(), (i + 1) as u16))
        .collect();

    // ESRM20 number of dwellings (per province; since the spelling of NAME_1
    // may differ they are assigned to the region by coordinates, as in the
    // `exposure` command). In the same pass the housing stock (dwellings and
    // residential buildings, distributed over fragility types).
    let mapping = read_mapping(esrm20_turkey_res, &exposure)?;
    let mut dwellings: HashMap<u16, f64> = HashMap::new();
    let mut res_dw: HashMap<u16, HashMap<u16, f64>> = HashMap::new();
    let mut res_bl: HashMap<u16, HashMap<u16, f64>> = HashMap::new();
    let mut rdr = csv::Reader::from_path(esrm20_turkey_res)?;
    let h = rdr.headers()?.clone();
    let col = |n: &str| h.iter().position(|x| x == n).context(n.to_string());
    let (c_lon, c_lat, c_dw, c_tax, c_b) = (
        col("LONGITUDE")?,
        col("LATITUDE")?,
        col("DWELLINGS")?,
        col("TAXONOMY")?,
        col("BUILDINGS")?,
    );
    for rec in rdr.records() {
        let rec = rec?;
        // Coastal units whose point falls in the sea: nearest province within
        // 0.5°, as in the `exposure` command.
        let id = regions
            .id_near(rec[c_lon].parse()?, rec[c_lat].parse()?, 55.0, |r| {
                infos[usize::from(r) - 1].country == *b"TR"
            })
            .unwrap_or(0);
        let dw = rec[c_dw].parse::<f64>()?;
        let bl = rec[c_b].parse::<f64>()?;
        *dwellings.entry(id).or_default() += dw;
        let types = mapping
            .get(&rec[c_tax])
            .with_context(|| format!("eşlemede yok: {}", &rec[c_tax]))?;
        for &(t, w) in types {
            *res_dw.entry(id).or_default().entry(t).or_default() += dw * w;
            *res_bl.entry(id).or_default().entry(t).or_default() += bl * w;
        }
    }
    let stock_of = |m: &HashMap<u16, HashMap<u16, f64>>| Exposure {
        fragility: exposure.fragility.clone(),
        regions: {
            let mut v: Vec<RegionStock> = m
                .iter()
                .filter(|(id, _)| **id != 0)
                .map(|(&id, types)| RegionStock {
                    id,
                    built_cells: exposure.region(id).map_or(0, |r| r.built_cells),
                    entries: types.iter().map(|(&t, &n)| (t, n as f32)).collect(),
                })
                .collect();
            v.sort_by_key(|r| r.id);
            v
        },
    };
    let dw_exposure = stock_of(&res_dw);
    let bl_exposure = stock_of(&res_bl);

    // Fraction of extensive damage per event (median, −1τ, +1τ) with three
    // stocks: all buildings (application), residential buildings, dwellings.
    let stocks = [&exposure, &bl_exposure, &dw_exposure];
    let ghsl = match std::env::var_os("SEISMIRA_GHSL") {
        Some(p) => {
            let g = vs30.grid();
            let quant = std::env::var("SEISMIRA_GHSL_QUANT").is_ok_and(|v| v == "1");
            let t = std::time::Instant::now();
            let gh = Ghsl::load(
                Path::new(&p),
                &regions,
                Base {
                    west: g.west,
                    north: g.north,
                    cell: g.cell,
                },
                quant,
            )?;
            println!(
                "GHSL ağırlığı (deney{}): {} bölge, {} ms",
                if quant { ", 3 bit düzey" } else { "" },
                gh.totals.len(),
                t.elapsed().as_millis()
            );
            Some(gh)
        }
        None => None,
    };
    let mut per_event: Vec<[HashMap<u16, [f64; 3]>; 3]> = Vec::new();
    for (name, q) in events()? {
        let t = std::time::Instant::now();
        let mut three: [HashMap<u16, [f64; 3]>; 3] = Default::default();
        for (k, ex) in stocks.iter().enumerate() {
            let d = run_event(q, &tt, &vs30, &regions, ex, ghsl.as_ref())?;
            three[k] = d
                .into_iter()
                .filter(|(_, r)| r.buildings > 0.0)
                .map(|(id, r)| {
                    let f = |x: &[f64; 4]| RegionDamage::heavy(x) / r.buildings;
                    (id, [f(&r.median), f(&r.low), f(&r.high)])
                })
                .collect();
        }
        println!(
            "{name}: {} bölge ({} ms)",
            three[0].len(),
            t.elapsed().as_millis()
        );
        per_event.push(three);
    }
    let combined_k = |k: usize, id: u16| -> [f64; 3] {
        let mut keep = [1.0; 3];
        for e in &per_event {
            if let Some(f) = e[k].get(&id) {
                for j in 0..3 {
                    keep[j] *= 1.0 - f[j];
                }
            }
        }
        keep.map(|x| 1.0 - x)
    };
    let combined = |id: u16| combined_k(0, id);

    println!(
        "\n| İl | ESRM20 bina | MAKS bina | model ağır+göçme % (olası) | gözlenen konut % | model / gözlenen | konut binası % | konut ağırlıklı % | konut ağ. / gözlenen |"
    );
    println!("|---|---|---|---|---|---|---|---|---|");
    let mut log_dw = Vec::new();
    let (mut mdw_sum, mut dw_tot) = (0.0, 0.0);
    let (mut m_sum, mut b_sum, mut maks_sum, mut obs_sum, mut dw_sum) = (0.0, 0.0, 0.0, 0.0, 0.0);
    let mut log_ratios = Vec::new();
    let mut rdr = csv::ReaderBuilder::new()
        .comment(Some(b'#'))
        .from_path(sbb_csv)?;
    for rec in rdr.deserialize::<(String, String, f64, f64, f64)>() {
        let (iso, il, maks, obs_dw, _middle) = rec?;
        let id = *iso_to_id
            .get(iso.as_str())
            .with_context(|| format!("{iso} bölgesi yok"))?;
        let stock = exposure.region(id).context("stok yok")?;
        let b = stock.buildings();
        let dw = dwellings.get(&id).copied().unwrap_or(f64::NAN);
        let [m, lo, hi] = combined(id);
        let obs = obs_dw / dw;
        m_sum += m * b;
        b_sum += b;
        maks_sum += maks;
        obs_sum += obs_dw;
        dw_sum += dw;
        log_ratios.push((m / obs).ln());
        let rb = combined_k(1, id)[0];
        let rd = combined_k(2, id)[0];
        log_dw.push((rd / obs).ln());
        mdw_sum += rd * dw;
        dw_tot += dw;
        println!(
            "| {il} | {b:.0} | {maks:.0} | {:.1} ({:.1}–{:.1}) | {:.1} | {:.2} | {:.1} | {:.1} | {:.2} |",
            m * 100.0,
            lo * 100.0,
            hi * 100.0,
            obs * 100.0,
            m / obs,
            rb * 100.0,
            rd * 100.0,
            rd / obs
        );
    }
    let n = log_ratios.len() as f64;
    let mean = log_ratios.iter().sum::<f64>() / n;
    let sd = (log_ratios.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
    println!(
        "\n11 il: model {:.1} % ({:.0} bina / {:.0} ESRM20 bina); gözlenen konut {:.1} % \
         ({:.0} / {:.0} ESRM20 konut); gözlenen bina (ülke toplamı, SBB Tablo 12) 232632 / {:.0} \
         MAKS bina = {:.1} %",
        m_sum / b_sum * 100.0,
        m_sum,
        b_sum,
        obs_sum / dw_sum * 100.0,
        obs_sum,
        dw_sum,
        maks_sum,
        232_632.0 / maks_sum * 100.0
    );
    println!(
        "il başına ln(model / gözlenen): ortalama {mean:+.2} (×{:.2}), std {sd:.2}",
        mean.exp()
    );
    let md = log_dw.iter().sum::<f64>() / n;
    let sdd = (log_dw.iter().map(|x| (x - md).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
    println!(
        "konut ağırlıklı: 11 il model {:.1} % konut (gözlenen {:.1} %); il başına ln(model / gözlenen) \
         ortalama {md:+.2} (×{:.2}), std {sdd:.2}",
        mdw_sum / dw_tot * 100.0,
        obs_sum / dw_sum * 100.0,
        md.exp()
    );
    Ok(())
}

/// ESRM20 type mapping (GEM taxonomy string → (fragility type index, weight)),
/// the same file as the `exposure` command. The file is looked for in the
/// repository snapshot under `data/raw/esrm20/` that contains the residential
/// inventory of Türkiye.
fn read_mapping(
    esrm20_turkey_res: &Path,
    exposure: &Exposure,
) -> Result<HashMap<String, Vec<(u16, f64)>>> {
    let root = esrm20_turkey_res
        .parent()
        .and_then(Path::parent)
        .context("esrm20 klasörü")?;
    let path = std::fs::read_dir(root)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .map(|p| p.join("Vulnerability/esrm20_exposure_vulnerability_mapping.csv"))
        .find(|p| p.exists())
        .context("esrm20_exposure_vulnerability_mapping.csv bulunamadı")?;
    let index: HashMap<&str, u16> = exposure
        .fragility
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name.as_str(), i as u16))
        .collect();
    let mut out: HashMap<String, Vec<(u16, f64)>> = HashMap::new();
    for rec in csv::Reader::from_path(&path)?.records() {
        let rec = rec?;
        let t = *index
            .get(&rec[1])
            .with_context(|| format!("bilinmeyen tip {}", &rec[1]))?;
        out.entry(rec[0].to_string())
            .or_default()
            .push((t, rec[2].parse()?));
    }
    Ok(out)
}
