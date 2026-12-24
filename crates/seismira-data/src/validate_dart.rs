//! Tsunami wave propagation against DART deep-ocean pressure records
//! (docs/dogrulama.md; seismira-core `swe`).
//!
//! `validate-dart <scenario> <origin time> <hours> <work> <lon,lat,file> ...`: runs the
//! built-in scenario with the planner of the application on the CPU and
//! compares the first wave at the buoys. Records: NOAA NDBC historical DART
//! files (`YY MM DD hh mm ss T HEIGHT`; T: 1 = 15 min, 2 = 1 min, 3 = 15 s).
//!
//! The tide is removed with its main constituents fitted to the days around the
//! earthquake, without the wave itself; the time until the seismic surface waves have passed
//! is skipped (they shake the pressure sensor).

use crate::tsunami_scenario::depth_window;
use anyhow::{Context, Result, ensure};
use seismira_core::geo;
use seismira_core::quake::{FaultType, Quake, Setting};
use seismira_core::raster::Raster;
use seismira_core::swe;
use seismira_core::tsunami::bathy;
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// The record is used after this time: at least 10 min, or the distance at
/// this speed (km/s), slower than the seismic surface waves and ten times
/// faster than the tsunami.
const SKIP_S: f64 = 600.0;
const SKIP_KM_S: f64 = 2.0;
const DAY: f64 = 86_400.0;
/// Record used for the tide: this many days before and after.
const FIT_DAYS: f64 = 7.0;

fn preset(id: &str) -> Result<Quake> {
    let text = std::fs::read_to_string("data/scenarios/scenarios.json")?;
    let v: serde_json::Value = serde_json::from_str(&text)?;
    let s = v["scenarios"]
        .as_array()
        .and_then(|l| l.iter().find(|s| s["id"] == id))
        .with_context(|| format!("senaryo yok: {id}"))?;
    ensure!(s["trace"].is_null(), "çok parçalı kırılma desteklenmiyor");
    let num = |k: &str| s[k].as_f64().with_context(|| format!("'{k}' yok"));
    let mut q = Quake::new((num("lon")?, num("lat")?));
    q.mw = num("mw")?;
    q.depth_km = num("depth_km")?;
    q.strike = num("strike")?;
    q.dip = num("dip")?;
    q.rake = num("rake")?;
    q.fault = FaultType::from_rake(q.rake);
    q.setting = match s["setting"].as_str() {
        Some("interface") => Setting::Interface,
        Some("intraslab") => Setting::Intraslab,
        _ => Setting::ShallowCrust,
    };
    q.hypo_along = num("hypo_along")?;
    q.hypo_down = num("hypo_down")?;
    q.rupture_km = Some([num("length_km")?, num("width_km")?]);
    Ok(q)
}

/// Seconds since 1970 (UTC; civil date algorithm for the Gregorian calendar).
fn unix(y: i64, m: i64, d: i64, sec: f64) -> f64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    ((era * 146_097 + doe - 719_468) * 86_400) as f64 + sec
}

/// "2011-03-11T05:46:24".
fn parse_time(s: &str) -> Result<f64> {
    let v: Vec<f64> = s
        .split(['-', 'T', ':'])
        .map(str::parse)
        .collect::<Result<_, _>>()?;
    ensure!(v.len() == 6, "zaman biçimi: 2011-03-11T05:46:24");
    Ok(unix(
        v[0] as i64,
        v[1] as i64,
        v[2] as i64,
        v[3] * 3600.0 + v[4] * 60.0 + v[5],
    ))
}

/// Record around the origin time: (s after origin, m).
fn read_record(path: &Path, origin: f64) -> Result<Vec<(f64, f64)>> {
    let text = std::fs::read_to_string(path)?;
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<f64> = line
            .split_whitespace()
            .filter_map(|x| x.parse().ok())
            .collect();
        if f.len() == 8 && f[7] < 9999.0 {
            let t = unix(
                f[0] as i64,
                f[1] as i64,
                f[2] as i64,
                f[3] * 3600.0 + f[4] * 60.0 + f[5],
            ) - origin;
            if t.abs() <= FIT_DAYS * DAY {
                out.push((t, f[7]));
            }
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(out)
}

/// Speeds (degrees per hour) of the main tidal constituents M2, S2, N2, K1, O1
/// (standard values; NOAA CO-OPS harmonic constituents table).
const TIDES: [f64; 5] = [28.984_104, 30.0, 28.439_73, 15.041_069, 13.943_035];
const TERMS: usize = 2 + 2 * TIDES.len();

/// Mean, trend and tidal terms at `t` (days after the origin time).
fn basis(t: f64) -> [f64; TERMS] {
    let mut b = [1.0; TERMS];
    b[1] = t;
    for (k, w) in TIDES.iter().enumerate() {
        let (sin, cos) = (w * t * 24.0).to_radians().sin_cos();
        b[2 + 2 * k] = cos;
        b[3 + 2 * k] = sin;
    }
    b
}

/// Least squares fit of [`basis`] (normal equations, Gaussian elimination).
fn tide(p: &[(f64, f64)]) -> [f64; TERMS] {
    let mut a = [[0.0f64; TERMS + 1]; TERMS];
    for &(x, y) in p {
        let b = basis(x);
        for i in 0..TERMS {
            for j in 0..TERMS {
                a[i][j] += b[i] * b[j];
            }
            a[i][TERMS] += b[i] * y;
        }
    }
    for i in 0..TERMS {
        let k = (i..TERMS)
            .max_by(|&x, &y| a[x][i].abs().total_cmp(&a[y][i].abs()))
            .unwrap_or(i);
        a.swap(i, k);
        let pivot = a[i];
        for (r, row) in a.iter_mut().enumerate() {
            if r != i {
                let f = row[i] / pivot[i];
                for (v, p) in row.iter_mut().zip(pivot) {
                    *v -= f * p;
                }
            }
        }
    }
    std::array::from_fn(|i| a[i][TERMS] / a[i][i])
}

/// Largest crest of the first wave: (time, height); the search starts where the
/// level first exceeds half of the overall maximum and ends 20 min later.
fn first_crest(p: &[(f64, f64)]) -> Option<(f64, f64)> {
    let max = p.iter().map(|v| v.1).fold(0.0, f64::max);
    let start = p.iter().find(|v| v.1 > 0.5 * max)?.0;
    p.iter()
        .filter(|v| v.0 >= start && v.0 <= start + 1200.0)
        .copied()
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

pub fn run(id: &str, origin: &str, hours: f64, work: f64, buoys: &[String]) -> Result<()> {
    let origin = parse_time(origin)?;
    let q = preset(id)?;
    let r = Raster::open(std::fs::read(Path::new("data/tsunami").join(bathy::FILE))?)?;
    let g = r.grid;
    let t0 = std::time::Instant::now();
    let t_end = hours * 3600.0;
    let read = |col: i64, row: i64, w: u32, h: u32, k: u32| {
        let west = g.west + col as f64 * g.cell;
        let north = g.north - row as f64 * g.cell;
        depth_window(&r, west, north, w, h, k as usize).unwrap_or_default()
    };
    let p = swe::plan(&q, t_end, work, read, &AtomicBool::new(false))
        .context("kaynak denizde değil")?;
    println!(
        "{id}: ızgara {} × {} ({:.0}′), Δt {:.2} s, kaynak en çok {:.2} m, hazırlık {:.1} s",
        p.domain.width,
        p.domain.height,
        p.domain.cell * 60.0,
        p.dt,
        p.eta0.iter().fold(0.0f32, |a, v| a.max(v.abs())),
        t0.elapsed().as_secs_f64(),
    );
    struct Buoy {
        name: String,
        cell: usize,
        obs: Vec<(f64, f64)>,
        sim: Vec<(f64, f64)>,
    }
    let mut list = Vec::new();
    for b in buoys {
        let f: Vec<&str> = b.splitn(3, ',').collect();
        ensure!(f.len() == 3, "şamandıra: boylam,enlem,dosya");
        let (lon, lat): (f64, f64) = (f[0].parse()?, f[1].parse()?);
        let x = ((lon - p.domain.west).rem_euclid(360.0) / p.domain.cell) as usize;
        let y = ((p.domain.north - lat) / p.domain.cell) as usize;
        let path = Path::new(f[2]);
        let rec = read_record(path, origin)?;
        // Tide: outside the wave (the days before, and from one day after).
        let quiet: Vec<_> = rec
            .iter()
            .filter(|v| v.0 < 0.0 || v.0 > DAY)
            .map(|&(t, h)| (t / DAY, h))
            .collect();
        ensure!(quiet.len() > 200, "kayıt gelgit için kısa: {b}");
        let base = quiet.iter().map(|v| v.1).sum::<f64>() / quiet.len() as f64;
        let quiet: Vec<_> = quiet.iter().map(|v| (v.0, v.1 - base)).collect();
        let c = tide(&quiet);
        let skip = SKIP_S.max(geo::distance_km(q.epicenter, (lon, lat)) / SKIP_KM_S);
        let obs = rec
            .iter()
            .filter(|v| v.0 >= skip && v.0 <= t_end)
            .map(|&(t, h)| {
                let level: f64 = basis(t / DAY).iter().zip(c).map(|(b, c)| b * c).sum();
                (t, h - base - level)
            })
            .collect();
        ensure!(
            x < p.domain.width && y < p.domain.height,
            "pencere dışında: {b}"
        );
        list.push(Buoy {
            name: path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            cell: y * p.domain.width + x,
            obs,
            sim: Vec::new(),
        });
    }
    let t1 = std::time::Instant::now();
    let steps = p.steps_per_frame * p.n_frames;
    let (dt, cells) = (p.dt, p.domain.depth.len());
    let mut s = swe::Solver::new(p.domain, dt, p.eta0);
    for k in 1..=steps {
        s.step();
        for b in &mut list {
            b.sim.push((k as f64 * dt, f64::from(s.eta()[b.cell])));
        }
    }
    let sec = t1.elapsed().as_secs_f64();
    println!(
        "{steps} adım, {sec:.1} s ({:.0} milyon hücre/s, işlemci)",
        steps as f64 * cells as f64 / sec / 1e6
    );
    println!("şamandıra  gözlem (dk, m)   model (dk, m)   fark (dk)  oran");
    for b in &list {
        if let (Some(o), Some(m)) = (first_crest(&b.obs), first_crest(&b.sim)) {
            println!(
                "{:9}  {:6.1} {:6.2}    {:6.1} {:6.2}    {:+6.1}   {:.2}",
                b.name,
                o.0 / 60.0,
                o.1,
                m.0 / 60.0,
                m.1,
                (m.0 - o.0) / 60.0,
                m.1 / o.1
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_and_tide() {
        assert_eq!(parse_time("1970-01-02T00:00:01").unwrap(), 86_401.0);
        // 2011-03-11 05:46:24 UTC (date -u +%s).
        assert_eq!(parse_time("2011-03-11T05:46:24").unwrap(), 1_299_822_384.0);
        // Known mean, trend and M2 + K1 are found again.
        let mut want = [0.0; TERMS];
        (want[0], want[1], want[2], want[9]) = (0.3, -0.01, 0.5, 0.2);
        let p: Vec<_> = (0..1000)
            .map(|k| f64::from(k) * 0.014 - 7.0)
            .map(|t| (t, basis(t).iter().zip(want).map(|(b, c)| b * c).sum()))
            .collect();
        for (a, b) in tide(&p).iter().zip(want) {
            assert!((a - b).abs() < 1e-6, "{a} {b}");
        }
    }
}
