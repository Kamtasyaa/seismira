//! `validate-roads` command: road closure probabilities
//! ([`seismira_core::roads`]) against observed closures (docs/dogrulama.md).
//!
//! Observations (scripts/fetch_road_closures.py; MLIT, Public Data License 1.0):
//! - `kumamoto2026` (Mw 6.8, 2026-07-28): closed sections as lines with road
//!   type and reason (道路規制情報). Used: start of the closure within two days,
//!   not a precautionary inspection (点検).
//! - `noto2024` (Mw 7.5): the published lines are the PASSABLE sections, so
//!   only the damage locations (points) are used; the number of closures on
//!   national and prefectural roads just after the earthquake is 87.
//!
//! Only motorways, national and prefectural roads (OSM motorway, trunk,
//! primary, secondary) inside the prefecture are compared; municipal roads are
//! not reported completely.
//!
//! A closure covers the road between two junctions while the damage is at a
//! point, so the observed closed LENGTH is an upper limit of the damaged length
//! and the observed COUNT a lower limit of the damage sites.
//!
//! Three rules for ground failure along an edge are compared: v0.3.0 (samples
//! 1 km apart, 0 below 0.5 km), v0.3.1 (a short edge gets the full coverage at
//! its middle; both close the road wherever the ground fails) and the current
//! one (in proportion to the length, Hazus settlement on liquefied ground).

use anyhow::{Context, Result, bail};
use seismira_core::geo::distance_km;
use seismira_core::grid::{self, Base, Domain, GridSpec};
use seismira_core::groundfailure::{landslide_grid, landslide_static, liquefaction_grid};
use seismira_core::quake::{FaultType, Quake};
use seismira_core::raster::Raster;
use seismira_core::region::RegionMap;
use seismira_core::roads::{self, Class, Edge, RoadFile};
use seismira_core::shaking::Scenario;
use seismira_core::site::{Site, Vs30Map};
use seismira_core::traveltime::TravelTimes;
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// Largest distance (km) between a road and an observed line / point.
const MATCH_KM: f64 = 0.06;
const POINT_KM: f64 = 0.15;
/// Spacing (km) of the samples along the roads.
const DS_KM: f64 = 0.1;

type P2 = (f64, f64);

/// Road groups of the comparison.
const GROUPS: [&str; 3] = ["otoyol", "ulusal", "il"];
fn group(c: Class) -> Option<usize> {
    match c {
        Class::Motorway => Some(0),
        Class::Trunk => Some(1),
        Class::Primary | Class::Secondary => Some(2),
        _ => None,
    }
}

struct Closure {
    group: usize,
    name: String,
    reason: String,
    line: Vec<P2>,
}

fn read_json(p: &Path) -> Result<serde_json::Value> {
    let t = std::fs::read_to_string(p).with_context(|| p.display().to_string())?;
    Ok(serde_json::from_str(&t)?)
}

fn point(c: &serde_json::Value) -> Option<P2> {
    Some((c[0].as_f64()?, c[1].as_f64()?))
}

/// Closed sections of the snapshots, without repetitions (same line).
fn read_closures(files: &[&Path]) -> Result<Vec<Closure>> {
    let mut out: Vec<Closure> = Vec::new();
    for f in files {
        let v = read_json(f)?;
        for x in v["features"].as_array().context("features")? {
            let p = &x["properties"];
            let s = |k: &str| p[k].as_str().unwrap_or("").trim().to_owned();
            let kind = s("道路種別");
            let group = match kind.as_str() {
                "高速道路" => 0,
                "直轄国道" | "補助国道" => 1,
                "都道府県道" => 2,
                _ => continue,
            };
            // "2026/7/28 19:00" or "2026/7/28/17:23"; motorways have no time.
            let start = s("規制開始_日時");
            let early = start.is_empty()
                || ["2026/7/28", "2026/7/29", "2026/7/30"]
                    .iter()
                    .any(|d| start.starts_with(d));
            if !early || s("規制種別") == "点検" {
                continue;
            }
            let line: Vec<P2> = x["geometry"]["coordinates"]
                .as_array()
                .context("coordinates")?
                .iter()
                .filter_map(point)
                .collect();
            if line.len() < 2 || out.iter().any(|c| c.line == line) {
                continue;
            }
            out.push(Closure {
                group,
                name: s("路線名"),
                reason: s("規制理由"),
                line,
            });
        }
    }
    Ok(out)
}

/// Distance (km) from a point to a line (local plane).
fn to_line_km(p: P2, line: &[P2]) -> f64 {
    let k = 111.195;
    let c = p.1.to_radians().cos();
    let xy = |q: P2| ((q.0 - p.0) * k * c, (q.1 - p.1) * k);
    line.windows(2)
        .map(|w| {
            let (a, b) = (xy(w[0]), xy(w[1]));
            let d = (b.0 - a.0, b.1 - a.1);
            let l2 = d.0 * d.0 + d.1 * d.1;
            let t = if l2 > 0.0 {
                (-(a.0 * d.0 + a.1 * d.1) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (a.0 + t * d.0).hypot(a.1 + t * d.1)
        })
        .fold(f64::INFINITY, f64::min)
}

/// Middle points of ~[`DS_KM`] long pieces of an edge and the piece length.
fn samples(e: &Edge) -> (Vec<P2>, f64) {
    let pts: Vec<P2> = e.pts.iter().map(|&p| Edge::lonlat(p)).collect();
    let len: Vec<f64> = pts.windows(2).map(|w| distance_km(w[0], w[1])).collect();
    let total: f64 = len.iter().sum();
    let n = (total / DS_KM).round().max(1.0) as usize;
    let ds = total / n as f64;
    let (mut out, mut i, mut acc) = (Vec::with_capacity(n), 0, 0.0);
    for k in 0..n {
        let s = (k as f64 + 0.5) * ds;
        while i + 1 < len.len() && acc + len[i] < s {
            acc += len[i];
            i += 1;
        }
        let t = if len[i] > 0.0 {
            ((s - acc) / len[i]).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (a, b) = (pts[i], pts[i + 1]);
        out.push((a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1)));
    }
    (out, ds)
}

/// Ground failure coverage (liquefaction and landslide combined) as in the
/// application; `ground`: folder with the two static layers.
fn coverage(
    sc: &Scenario,
    vs30: &Vs30Map<Vec<u8>>,
    ground: &Path,
) -> Result<(GridSpec, Vec<f32>, Vec<f32>)> {
    let g = vs30.grid();
    let base = Base {
        west: g.west,
        north: g.north,
        cell: g.cell,
    };
    let d = Domain::for_scenario(sc, base);
    let step = d.fine_step();
    let win = vs30.window(d.col0, d.row0, d.w, d.h)?;
    let no = AtomicBool::new(false);
    let shake = grid::compute(sc, &d, step, Some(&win), &no).context("iptal")?;
    let read = |r: &Raster<Vec<u8>>, name: &str, fill: u8| -> Result<Vec<u8>> {
        let li = r.layer(name).with_context(|| format!("'{name}' yok"))?;
        Ok(r.window(li, d.col0, d.row0, d.w, d.h, fill)?)
    };
    let lq = Raster::open(std::fs::read(ground.join("liq_static.sras"))?)?;
    let (x, cls) = (read(&lq, "liq_x", u8::MAX)?, read(&lq, "liq_cls", u8::MAX)?);
    let fine = match lq.layer("liq_xf") {
        Some(_) => Some(read(&lq, "liq_xf", u8::MAX)?),
        None => None,
    };
    drop(lq);
    let liq = liquefaction_grid::compute(
        &shake,
        &d,
        step,
        sc.quake.mw,
        &liquefaction_grid::Inputs::Static(liquefaction_grid::StaticInputs {
            x: &x,
            fine: fine.as_deref(),
            cls: &cls,
            vs30: None,
        }),
        &no,
    )
    .context("iptal")?;
    let st = Raster::open(std::fs::read(ground.join(landslide_static::FILE))?)?;
    let a = read(&st, "ls_a", landslide_static::MASKED)?;
    let q: Vec<Vec<u8>> = (0..4)
        .map(|k| read(&st, &format!("ls_q{k}"), landslide_static::MASKED))
        .collect::<Result<_>>()?;
    let ls = landslide_grid::compute(
        &shake,
        &d,
        step,
        &landslide_grid::StaticInputs {
            a: &a,
            q: [&q[0], &q[1], &q[2], &q[3]],
        },
        &no,
    )
    .context("iptal")?;
    Ok((liq.spec, liq.coverage, ls.coverage))
}

/// Ground failure rule up to v0.3.1: 1 − Π(1 − c) at samples 1 km apart, the
/// first one at 0.5 km; `None` if there is no sample.
fn km_samples(e: &Edge, cov: impl Fn(P2) -> f64) -> Option<f64> {
    let pts: Vec<P2> = e.pts.iter().map(|&p| Edge::lonlat(p)).collect();
    let (mut keep, mut next, mut any) = (1.0, 0.5, false);
    for w in pts.windows(2) {
        let d = distance_km(w[0], w[1]);
        while next <= d {
            let t = next / d;
            let p = (
                w[0].0 + t * (w[1].0 - w[0].0),
                w[0].1 + t * (w[1].1 - w[0].1),
            );
            keep *= 1.0 - cov(p);
            any = true;
            next += 1.0;
        }
        next -= d;
    }
    any.then_some(1.0 - keep)
}

/// Area under the ROC curve of `(score, weight, positive)`.
fn auc(v: &mut [(f64, f64, bool)]) -> f64 {
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut below, mut sum, mut pos) = (0.0, 0.0, 0.0);
    let mut i = 0;
    while i < v.len() {
        let mut j = i;
        let (mut p, mut n) = (0.0, 0.0);
        while j < v.len() && v[j].0 == v[i].0 {
            if v[j].2 {
                p += v[j].1;
            } else {
                n += v[j].1;
            }
            j += 1;
        }
        sum += p * (below + n / 2.0);
        below += n;
        pos += p;
        i = j;
    }
    sum / (pos * below)
}

fn scenario(id: &str) -> Result<Quake> {
    if id != "kumamoto2026" {
        return crate::scenario_quake(id);
    }
    let v = read_json(Path::new("data/validation/kumamoto2026/scenario.json"))?;
    let num = |k: &str| v[k].as_f64().with_context(|| k.to_owned());
    let mut q = Quake::new((num("lon")?, num("lat")?));
    q.mw = num("mw")?;
    q.depth_km = num("depth_km")?;
    q.strike = num("strike")?;
    q.dip = num("dip")?;
    q.rake = num("rake")?;
    q.fault = FaultType::from_rake(q.rake);
    q.hypo_along = num("hypo_along")?;
    q.hypo_down = num("hypo_down")?;
    q.rupture_km = Some([num("length_km")?, num("width_km")?]);
    Ok(q)
}

pub fn run(id: &str, ground: &Path, obs: &[&Path]) -> Result<()> {
    let iso = match id {
        "kumamoto2026" => "JP-43",
        "noto2024" => "JP-17",
        _ => bail!("kumamoto2026 ya da noto2024"),
    };
    let data = Path::new("data");
    let tt = TravelTimes::load(&data.join("traveltime/ak135.ttt"))?;
    let vs30 = Vs30Map::open(std::fs::read(data.join("vs30/vs30.sras"))?)?;
    let q = scenario(id)?;
    let sc = Scenario::new(q, &tt).with_crust_region(crate::crust_region_at(q.epicenter)?);
    let (spec, liq, ls) = coverage(&sc, &vs30, ground)?;
    let cell = |c: &[f32], p: P2| -> f64 {
        let x = ((p.0 - spec.west) / spec.cell).floor();
        let y = ((spec.north - p.1) / spec.cell).floor();
        if x < 0.0 || y < 0.0 || x >= f64::from(spec.width) || y >= f64::from(spec.height) {
            return 0.0;
        }
        f64::from(c[y as usize * spec.width as usize + x as usize])
    };
    let cov = |p: P2| 1.0 - (1.0 - cell(&liq, p)) * (1.0 - cell(&ls, p));

    let regions = RegionMap::open(std::fs::read(data.join("regions/admin1.sras"))?)?;
    let infos = seismira_core::region::read_infos(&mut std::io::BufReader::new(
        std::fs::File::open(data.join("regions/admin1.sreg"))?,
    ))?;
    let rid = infos.iter().position(|r| r.iso == iso).context("bölge")? as u16 + 1;
    let map = std::fs::read(data.join("roads/roads.sroad"))?;
    let (x, y) = q.epicenter;
    let edges: Vec<Edge> = RoadFile::open(map)?
        .query(x - 2.0, y - 1.7, x + 2.0, y + 1.7)?
        .into_iter()
        .filter(|e| group(e.class).is_some())
        .filter(|e| {
            let m = e.midpoint();
            regions
                .id_near(m.0, m.1, 1.0, |_| true)
                .is_some_and(|r| r == rid)
        })
        .collect();
    let site = |p: P2| vs30.site(p.0, p.1).unwrap_or_else(|_| Site::reference());
    let states = roads::assess(&sc, &edges, site, |a, b| {
        [cell(&liq, (a, b)) as f32, cell(&ls, (a, b)) as f32]
    });

    let (closures, points) = if id == "kumamoto2026" {
        (read_closures(obs)?, Vec::new())
    } else {
        let mut pts: Vec<P2> = Vec::new();
        for f in obs {
            for x in read_json(f)?["features"].as_array().context("features")? {
                if let Some(p) = point(&x["geometry"]["coordinates"])
                    && pts.iter().all(|&o| distance_km(o, p) > 0.2)
                {
                    pts.push(p);
                }
            }
        }
        (Vec::new(), pts)
    };

    // Edge results: probability with the three rules, observed closed length.
    struct Row {
        group: usize,
        km: f64,
        p: [f64; 3],
        rate: f64,
        /// Expected closures by cause: structure, liquefaction, landslide,
        /// surface faulting.
        parts: [f64; 4],
        closed_km: f64,
    }
    let mut rows = Vec::with_capacity(edges.len());
    let mut hit = vec![Vec::<usize>::new(); closures.len()];
    let mut at_point: Vec<Option<(f64, usize)>> = vec![None; points.len()];
    for (i, (e, s)) in edges.iter().zip(&states).enumerate() {
        let Some(gr) = group(e.class) else { continue };
        let (pts, ds) = samples(e);
        let mut by = [0.0; 2];
        let on_liquefied = roads::liquefied_p_closed(e);
        let mut closed_km = 0.0;
        for &p in &pts {
            let c = [on_liquefied * cell(&liq, p), cell(&ls, p)];
            for (h, c) in by.iter_mut().zip(c) {
                *h -= (1.0 - c).max(1e-9).ln() * ds / roads::GF_STEP_KM;
            }
            let mut any = false;
            for (k, c) in closures.iter().enumerate() {
                if c.group == gr && to_line_km(p, &c.line) <= MATCH_KM {
                    any = true;
                    if hit[k].last() != Some(&i) {
                        hit[k].push(i);
                    }
                }
            }
            if any {
                closed_km += ds;
            }
        }
        let line: Vec<P2> = e.pts.iter().map(|&p| Edge::lonlat(p)).collect();
        for (k, &p) in points.iter().enumerate() {
            let d = to_line_km(p, &line);
            if d <= POINT_KM && at_point[k].is_none_or(|b| d < b.0) {
                at_point[k] = Some((d, rows.len()));
            }
        }
        let km = f64::from(e.length_m) / 1000.0;
        let keep = (1.0 - f64::from(s.p_struct)) * (1.0 - f64::from(s.p_fault));
        let sampled = km_samples(e, cov);
        let old = sampled.unwrap_or(0.0);
        let mid = sampled.unwrap_or_else(|| cov(e.midpoint()));
        let now = f64::from(s.p_ground);
        rows.push(Row {
            group: gr,
            km,
            p: [old, mid, now].map(|g| 1.0 - keep * (1.0 - g)),
            rate: -(keep * (1.0 - now)).max(1e-9).ln() / km.max(0.01),
            parts: [
                f64::from(s.p_struct),
                1.0 - (-by[0]).exp(),
                1.0 - (-by[1]).exp(),
                f64::from(s.p_fault),
            ],
            closed_km,
        });
    }

    println!("{id}: {} kenar, zemin {}", rows.len(), ground.display());
    println!(
        "| yol | km | gözlenen kapalı kesim | gözlenen km | ΣP v0.3.0 / v0.3.1 / şimdi | P≥0,5 kenar v0.3.0 / v0.3.1 / şimdi | beklenen km v0.3.0 / v0.3.1 / şimdi |"
    );
    println!("|---|---|---|---|---|---|---|");
    for g in 0..4 {
        let sel: Vec<&Row> = rows.iter().filter(|r| g == 3 || r.group == g).collect();
        let n = closures
            .iter()
            .zip(&hit)
            .filter(|(c, h)| (g == 3 || c.group == g) && !h.is_empty())
            .count();
        let f = |k: usize| {
            (
                sel.iter().map(|r| r.p[k]).sum::<f64>(),
                sel.iter().filter(|r| r.p[k] >= 0.5).count(),
                sel.iter().map(|r| r.p[k] * r.km).sum::<f64>(),
            )
        };
        let (a, b, c) = (f(0), f(1), f(2));
        println!(
            "| {} | {:.0} | {n} | {:.0} | {:.0} / {:.0} / {:.0} | {} / {} / {} | {:.0} / {:.0} / {:.0} |",
            GROUPS.get(g).unwrap_or(&"toplam"),
            sel.iter().map(|r| r.km).sum::<f64>(),
            sel.iter().map(|r| r.closed_km).sum::<f64>(),
            a.0,
            b.0,
            c.0,
            a.1,
            b.1,
            c.1,
            a.2,
            b.2,
            c.2
        );
    }
    println!("\n| yol | ΣP yapı | sıvılaşma | heyelan | fay |\n|---|---|---|---|---|");
    for (g, name) in GROUPS.iter().enumerate() {
        let s = |k: usize| {
            let v = rows.iter().filter(|r| r.group == g).map(|r| r.parts[k]);
            v.sum::<f64>()
        };
        println!(
            "| {name} | {:.1} | {:.1} | {:.1} | {:.1} |",
            s(0),
            s(1),
            s(2),
            s(3)
        );
    }
    // Discrimination of each cause alone, without motorways (closed as a whole).
    for (k, name) in ["yapı", "sıvılaşma", "heyelan", "fay"].iter().enumerate() {
        let rate = |r: &Row| -(1.0 - r.parts[k]).max(1e-9).ln() / r.km.max(0.01);
        let mut v: Vec<(f64, f64, bool)> = Vec::new();
        for r in rows.iter().filter(|r| r.group > 0) {
            v.push((rate(r), r.km - r.closed_km.min(r.km), false));
            v.push((rate(r), r.closed_km, true));
        }
        for &(_, i) in at_point.iter().flatten().filter(|x| rows[x.1].group > 0) {
            v.push((rate(&rows[i]), 1.0, true));
        }
        println!("AUC, otoyol dışı, yalnızca {name}: {:.2}", auc(&mut v));
    }

    if !closures.is_empty() {
        // Per kilometre rate at closed and open road; calibration per P bin.
        let mut v: Vec<(f64, f64, bool)> = Vec::new();
        for r in &rows {
            if r.closed_km > 0.0 {
                v.push((r.rate, r.closed_km, true));
            }
            if r.km > r.closed_km {
                v.push((r.rate, r.km - r.closed_km, false));
            }
        }
        println!("AUC (km ağırlıklı, km başına tehlike): {:.2}", auc(&mut v));
        println!("| P | km | ort. P | gözlenen kapalı pay |\n|---|---|---|---|");
        for (lo, hi) in [
            (0.0, 0.01),
            (0.01, 0.05),
            (0.05, 0.2),
            (0.2, 0.5),
            (0.5, 1.01),
        ] {
            let s: Vec<&Row> = rows
                .iter()
                .filter(|r| r.p[2] >= lo && r.p[2] < hi)
                .collect();
            let km: f64 = s.iter().map(|r| r.km).sum();
            println!(
                "| {lo}–{hi} | {km:.0} | {:.3} | {:.3} |",
                s.iter().map(|r| r.p[2] * r.km).sum::<f64>() / km,
                s.iter().map(|r| r.closed_km).sum::<f64>() / km
            );
        }
        println!(
            "| gözlenen kapalı kesim | neden | yol | kesim boyunca P v0.3.1 / şimdi |\n|---|---|---|---|"
        );
        for (c, h) in closures.iter().zip(&hit) {
            let p = |k: usize| 1.0 - h.iter().map(|&i| 1.0 - rows[i].p[k]).product::<f64>();
            println!(
                "| {} | {} | {} | {} |",
                c.name,
                c.reason,
                GROUPS[c.group],
                if h.is_empty() {
                    "eşleşmedi".to_owned()
                } else {
                    format!("{:.2} / {:.2}", p(1), p(2))
                }
            );
        }
    }
    if !points.is_empty() {
        let found: Vec<usize> = at_point.iter().filter_map(|x| x.map(|v| v.1)).collect();
        let mut v: Vec<(f64, f64, bool)> = rows.iter().map(|r| (r.rate, r.km, false)).collect();
        v.extend(found.iter().map(|&i| (rows[i].rate, 1.0, true)));
        println!(
            "hasar noktası {} / {} yola eşlendi; AUC {:.2}",
            found.len(),
            points.len(),
            auc(&mut v)
        );
        let mut order: Vec<&Row> = rows.iter().collect();
        order.sort_by(|a, b| b.rate.total_cmp(&a.rate));
        let total: f64 = order.iter().map(|r| r.km).sum();
        for share in [0.1, 0.2, 0.5] {
            let mut km = 0.0;
            let thr = order
                .iter()
                .find(|r| {
                    km += r.km;
                    km >= share * total
                })
                .map_or(0.0, |r| r.rate);
            let n = found.iter().filter(|&&i| rows[i].rate >= thr).count();
            println!(
                "  en tehlikeli %{:.0} yolda hasar noktalarının %{:.0}'i",
                share * 100.0,
                100.0 * n as f64 / found.len() as f64
            );
        }
    }
    Ok(())
}
