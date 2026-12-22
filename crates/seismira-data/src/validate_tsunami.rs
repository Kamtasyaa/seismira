//! Tsunami validation (Phase 8 step 7; docs/dogrulama.md) with the observations
//! of the NOAA NCEI Global Historical Tsunami Database
//! (scripts/fetch_tsunami_validation.py).
//!
//! Measurement type (typeMeasurementId; inferred from the record names, the API
//! gives no definition): 2 tide gauge, 3 DART (BPR), 4 / 5 field survey, 1
//! eyewitness.
//!
//! - Arrival: types 2 and 3, records with `travHours` / `travMins`. Model: the
//!   arrival time at the nearest sea cell within 15 km of the observation
//!   point, in the regional 1′ window (the same radius rule as the application)
//!   or, if Mw ≥ 7.9, on the global 4′ grid.
//! - Height: types 2 and 4 (`runupHt`), those ≤ 20 km from a coastal point for
//!   which the model has a near-field runup; agreement of the JMA category and
//!   ln(model / observation).

use crate::tsunami_scenario::depth_window;
use anyhow::{Context, Result};
use seismira_core::geo;
use seismira_core::quake::{FaultType, Quake, Setting};
use seismira_core::raster::Raster;
use seismira_core::tsunami::{bathy, coast, forecast, trigger};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::atomic::AtomicBool;

fn category(h: f64) -> u8 {
    if h > 3.0 {
        3
    } else if h > 1.0 {
        2
    } else if h >= 0.2 {
        1
    } else {
        0
    }
}

struct Win {
    west: f64,
    north: f64,
    cell: f64,
    width: usize,
    height: usize,
    wrap: bool,
    eta: Vec<f32>,
    depth: Vec<f32>,
}

impl Win {
    fn dw(&self) -> forecast::Depth<'_> {
        forecast::Depth {
            west: self.west,
            north: self.north,
            cell: self.cell,
            width: self.width,
            height: self.height,
            depth: &self.depth,
            wrap: self.wrap,
        }
    }

    /// Nearest arrival at sea within 15 km of a point (s).
    fn eta_near(&self, lon: f64, lat: f64) -> Option<f64> {
        let d = self.dw();
        let step = (15.0 / 111.0 / self.cell).ceil() as i64;
        let mut best: Option<(f64, f64)> = None;
        for dy in -step..=step {
            for dx in -step..=step {
                let (x, y) = (
                    lon + dx as f64 * self.cell / lat.to_radians().cos().max(0.2),
                    lat + dy as f64 * self.cell,
                );
                let Some(i) = d.index(x, y) else {
                    continue;
                };
                let t = f64::from(*self.eta.get(i)?);
                if !self.depth[i].is_finite() || !t.is_finite() {
                    continue;
                }
                let km = geo::distance_azimuth((lon, lat), d.center(i)).0;
                if km <= 15.0 && best.is_none_or(|(bk, _)| km < bk) {
                    best = Some((km, t));
                }
            }
        }
        best.map(|b| b.1)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run(
    obs: &Path,
    epi: (f64, f64),
    mw: f64,
    depth_km: f64,
    strike: f64,
    dip: f64,
    rake: f64,
    setting: &str,
) -> Result<()> {
    let data = Path::new("data");
    let mut q = Quake::new(epi);
    q.mw = mw;
    q.depth_km = depth_km;
    q.strike = strike;
    q.dip = dip;
    q.rake = rake;
    q.fault = FaultType::from_rake(rake);
    q.setting = match setting {
        "interface" => Setting::Interface,
        "intraslab" => Setting::Intraslab,
        _ => Setting::ShallowCrust,
    };
    let r = Raster::open(std::fs::read(data.join("tsunami").join(bathy::FILE))?)?;
    let g = r.grid;
    let pts = coast::read(&mut BufReader::new(File::open(
        data.join("tsunami").join(coast::FILE),
    )?))?;
    let cancel = AtomicBool::new(false);
    // Regional window: the rule in the application
    // (crates/seismira-app/src/tsunami.rs).
    let pre = trigger::assess(mw, depth_km, true, epi);
    let rad = match pre {
        trigger::Assessment::Threat {
            radius_km: Some(rk),
        } => (rk / 111.0 + 2.0).min(14.0),
        _ => 8.0,
    };
    let cell = g.cell;
    let west = ((epi.0 - rad / epi.1.to_radians().cos().max(0.2)) / cell).floor() * cell;
    let north = ((epi.1 + rad).min(90.0) / cell).ceil() * cell;
    let south = ((epi.1 - rad).max(-90.0) / cell).floor() * cell;
    let w1 = ((2.0 * (epi.0 - west) / cell).ceil() as u32).min(g.width);
    let h1 = ((north - south) / cell).round() as u32;
    let mut reg = Win {
        west,
        north,
        cell,
        width: w1 as usize,
        height: h1 as usize,
        wrap: false,
        eta: Vec::new(),
        depth: depth_window(&r, west, north, w1, h1, 1)?,
    };
    let f = forecast::compute(&q, &reg.dw(), &pts, 6.0 * 3600.0, &cancel).context("iptal")?;
    println!(
        "{:?}; H {:.2} m, d {:.0} m, eğim {:.4}, R0 {:.1} m",
        f.assessment, f.h_max, f.d, f.slope, f.r0
    );
    reg.eta = f.eta.clone();
    let mut glob = None;
    if matches!(
        f.assessment,
        trigger::Assessment::Threat { radius_km: None }
    ) {
        let k = 4;
        let mut w = Win {
            west: g.west,
            north: g.north,
            cell: cell * k as f64,
            width: (g.width as usize) / k,
            height: (g.height as usize) / k,
            wrap: true,
            eta: Vec::new(),
            depth: depth_window(&r, g.west, g.north, g.width, g.height, k)?,
        };
        let fg = forecast::compute(&q, &w.dw(), &pts, 24.0 * 3600.0, &cancel).context("iptal")?;
        w.eta = fg.eta;
        glob = Some(w);
    }
    let items: Vec<serde_json::Value> = serde_json::from_reader(BufReader::new(File::open(obs)?))?;
    // Arrival times.
    let mut rows = Vec::new();
    for it in &items {
        let ty = it["typeMeasurementId"].as_i64().unwrap_or(0);
        if ty != 2 && ty != 3 {
            continue;
        }
        let (Some(lon), Some(lat)) = (it["longitude"].as_f64(), it["latitude"].as_f64()) else {
            continue;
        };
        let (h, m) = (it["travHours"].as_f64(), it["travMins"].as_f64());
        if h.is_none() && m.is_none() {
            continue;
        }
        let t_obs = h.unwrap_or(0.0) * 3600.0 + m.unwrap_or(0.0) * 60.0;
        if t_obs <= 0.0 {
            continue;
        }
        let model = reg
            .eta_near(lon, lat)
            .or_else(|| glob.as_ref().and_then(|w| w.eta_near(lon, lat)));
        let km = geo::distance_azimuth(epi, (lon, lat)).0;
        rows.push((
            it["locationName"].as_str().unwrap_or("?").to_owned(),
            ty,
            km,
            t_obs,
            model,
        ));
    }
    rows.sort_by(|a, b| a.2.total_cmp(&b.2));
    let summarize = |name: &str, sel: &dyn Fn(f64) -> bool| {
        let v: Vec<f64> = rows
            .iter()
            .filter(|r| sel(r.2))
            .filter_map(|r| r.4.map(|m| m / r.3))
            .collect();
        let n_all = rows.iter().filter(|r| sel(r.2)).count();
        if v.is_empty() {
            println!("varış {name}: gözlem {n_all}, modelde karşılığı yok");
            return;
        }
        let mut s = v.clone();
        s.sort_by(f64::total_cmp);
        let within = v.iter().filter(|x| (*x - 1.0).abs() < 0.2).count();
        println!(
            "varış {name}: {} / {n_all} gözlem; model/gözlem medyan {:.2} (çeyrekler {:.2}–{:.2}); ±%20 içinde %{:.0}",
            v.len(),
            s[s.len() / 2],
            s[s.len() / 4],
            s[3 * s.len() / 4],
            100.0 * within as f64 / v.len() as f64
        );
    };
    summarize("< 1000 km", &|km| km < 1000.0);
    summarize("≥ 1000 km", &|km| km >= 1000.0);
    for r in rows.iter().filter(|r| r.2 < 1000.0).take(12) {
        println!(
            "  {:<40} tür {} {:>6.0} km: gözlem {:>5.0} dk, model {}",
            r.0,
            r.1,
            r.2,
            r.3 / 60.0,
            r.4.map_or("-".into(), |m| format!("{:.0} dk", m / 60.0))
        );
    }
    // Heights (near field). Sheltered coasts (no height given): as in the
    // application "yellow" (category 1) if in the threat area, otherwise 0;
    // they do not enter the ratio per point but do enter the category
    // comparison.
    let near: Vec<(f64, f64, Option<f64>, u8)> = f
        .coast
        .iter()
        .filter(|c| c.runup_m.is_some() || c.sheltered || c.small_island)
        .map(|c| {
            let p = &pts[c.point];
            // Application (crates/seismira-app/src/tsunami.rs): category from
            // the height; below 0.2 m or without a height, threat → yellow.
            let from_h = c.runup_m.map_or(0, category);
            let cat = if from_h > 0 {
                from_h
            } else {
                u8::from(c.threat)
            };
            (f64::from(p.lon), f64::from(p.lat), c.runup_m, cat)
        })
        .collect();
    let sheltered = f.coast.iter().filter(|c| c.sheltered).count();
    let islands = f.coast.iter().filter(|c| c.small_island).count();
    println!(
        "yakın alanda yükseklik verilmeyen kıyı noktası: korunaklı {sheltered}, küçük ada {islands}"
    );
    let (mut n, mut same, mut lnsum, mut obs_max) = (0usize, 0usize, 0.0, 0.0f64);
    let mut n_h = 0usize;
    let mut confusion = [[0usize; 4]; 4];
    for it in &items {
        let ty = it["typeMeasurementId"].as_i64().unwrap_or(0);
        if ty != 2 && ty != 4 {
            continue;
        }
        let (Some(lon), Some(lat), Some(ho)) = (
            it["longitude"].as_f64(),
            it["latitude"].as_f64(),
            it["runupHt"].as_f64(),
        ) else {
            continue;
        };
        if ho <= 0.0 {
            continue;
        }
        let best = near
            .iter()
            .map(|&(x, y, h, c)| (geo::distance_azimuth((lon, lat), (x, y)).0, h, c))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((km, hm, cm)) = best else {
            continue;
        };
        if km > 20.0 {
            continue;
        }
        n += 1;
        obs_max = obs_max.max(ho);
        let co = category(ho);
        confusion[co as usize][cm as usize] += 1;
        same += usize::from(co == cm);
        if let Some(hm) = hm {
            n_h += 1;
            lnsum += (hm.max(0.01) / ho).ln();
        }
    }
    // Per region (NCEI `area`, the prefecture in Japan): the JMA category is
    // given by the HIGHEST value in the forecast region ("高いところで"); the highest
    // observation is compared with the highest model value at coastal points ≤
    // 20 km from the observations in the region. Value: (highest observed,
    // highest model category, highest model height (NaN if sheltered)).
    let mut areas: std::collections::BTreeMap<String, (f64, u8, f64)> = Default::default();
    for it in &items {
        let ty = it["typeMeasurementId"].as_i64().unwrap_or(0);
        if ty != 2 && ty != 4 {
            continue;
        }
        // Without `area` (e.g. Samos 2020, event 5757) the country: coarser,
        // but the same "highest / highest" measure.
        let (Some(lon), Some(lat), Some(ho), Some(area)) = (
            it["longitude"].as_f64(),
            it["latitude"].as_f64(),
            it["runupHt"].as_f64(),
            it["area"].as_str().or_else(|| it["country"].as_str()),
        ) else {
            continue;
        };
        let close: Vec<_> = near
            .iter()
            .filter(|&&(x, y, _, _)| geo::distance_azimuth((lon, lat), (x, y)).0 <= 20.0)
            .collect();
        if close.is_empty() {
            continue;
        }
        let cm = close.iter().map(|c| c.3).max().unwrap_or(0);
        let hm = close.iter().filter_map(|c| c.2).fold(f64::NAN, f64::max);
        let e = areas.entry(area.to_owned()).or_insert((0.0, 0, f64::NAN));
        e.0 = e.0.max(ho);
        e.1 = e.1.max(cm);
        e.2 = e.2.max(hm);
    }
    if !areas.is_empty() {
        let same = areas
            .values()
            .filter(|(o, m, _)| category(*o) == *m)
            .count();
        println!(
            "bölge bazında (en yüksek / en yüksek): {} bölge, aynı JMA kategorisi {} (%{:.0})",
            areas.len(),
            same,
            100.0 * same as f64 / areas.len() as f64
        );
        for (a, (o, cm, m)) in &areas {
            let model = if m.is_finite() {
                format!("{m:>5.1} m")
            } else {
                "yok".to_owned()
            };
            println!(
                "    {a:<28} gözlem {o:>5.1} m, model {model:>9}  ({} / {cm})",
                category(*o),
            );
        }
    }
    if n > 0 {
        println!(
            "yükseklik (yakın alan, tür 2 + 4, ≤ 20 km): {n} gözlem, aynı JMA kategorisi %{:.0}, \
             ortalama ln(model/gözlem) (yükseklikli {n_h}) {:+.2} (oran {:.2}); gözlenen en yüksek {obs_max:.1} m, R0 {:.1} m",
            100.0 * same as f64 / n as f64,
            lnsum / n_h.max(1) as f64,
            (lnsum / n_h.max(1) as f64).exp(),
            f.r0
        );
        println!("  karışıklık (satır gözlem, sütun model; 0 yok, 1 sarı, 2 kırmızı, 3 mor):");
        for (k, row) in confusion.iter().enumerate() {
            println!("    {k}: {row:?}");
        }
    } else {
        println!("yükseklik: yakın alanda eşlenen gözlem yok");
    }
    Ok(())
}
