//! Türkiye ilçeleri (geoBoundaries gbOpen TUR ADM2, kaynağı OpenStreetMap,
//! ODbL 1.0) → ikinci düzey bölge dosyaları (`districts_tr.sras` / `.sreg` /
//! `.sout`; il dosyalarıyla aynı biçim ve ızgara, [`crate::regions::build`]).
//!
//! İlçenin bağlı olduğu il: ilçenin içinde bir noktanın il rasterındaki
//! (`admin1.sras`) kimliği; `.sreg`'de `iso` alanına ilin ISO 3166-2 kodu
//! (ör. "TR-41") yazılır, ad alanlarına ilçe adı. Nokta: en büyük dış
//! halkanın alan ağırlık merkezi; halkanın içinde değilse kutusunda
//! 24 × 24 örnek ızgaranın halka içindeki ilk noktası. Nokta il rasterında
//! denize düşerse (kıyı / ada ilçeleri) köşelerde en sık görülen il; o da
//! yoksa (Natural Earth'te olmayan adalar) ~20 km içinde en yakın il hücresi.

use crate::regions::{Feature, LonLatRing, build};
use anyhow::{Context, Result, bail};
use seismira_core::region::{RegionInfo, RegionMap, read_infos};
use std::path::Path;

fn ring(v: &serde_json::Value) -> Result<Vec<(f64, f64)>> {
    v.as_array()
        .context("halka")?
        .iter()
        .map(|p| {
            let p = p.as_array().context("nokta")?;
            Ok((
                p[0].as_f64().context("boylam")?,
                p[1].as_f64().context("enlem")?,
            ))
        })
        .collect()
}

/// GeoJSON Polygon / MultiPolygon → (delik mi, köşeler). GeoJSON'da her
/// çokgenin ilk halkası dış, sonrakiler delik.
fn rings(geom: &serde_json::Value) -> Result<Vec<LonLatRing>> {
    let polys: Vec<&serde_json::Value> = match geom["type"].as_str() {
        Some("Polygon") => vec![&geom["coordinates"]],
        Some("MultiPolygon") => geom["coordinates"]
            .as_array()
            .context("MultiPolygon")?
            .iter()
            .collect(),
        t => bail!("beklenmeyen geometri: {t:?}"),
    };
    let mut out = Vec::new();
    for poly in polys {
        for (k, r) in poly.as_array().context("çokgen")?.iter().enumerate() {
            out.push((k > 0, ring(r)?));
        }
    }
    Ok(out)
}

fn inside(pts: &[(f64, f64)], (x, y): (f64, f64)) -> bool {
    let mut c = false;
    let n = pts.len();
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let ((xi, yi), (xj, yj)) = (pts[i], pts[j]);
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            c = !c;
        }
        j = i;
    }
    c
}

/// Halkanın içinde bir nokta (modül belgesindeki kural).
fn interior_point(pts: &[(f64, f64)]) -> Option<(f64, f64)> {
    let (mut a, mut cx, mut cy) = (0.0, 0.0, 0.0);
    for w in pts.windows(2) {
        let ((x0, y0), (x1, y1)) = (w[0], w[1]);
        let cr = x0 * y1 - x1 * y0;
        a += cr;
        cx += (x0 + x1) * cr;
        cy += (y0 + y1) * cr;
    }
    if a.abs() > 0.0 {
        let c = (cx / (3.0 * a), cy / (3.0 * a));
        if inside(pts, c) {
            return Some(c);
        }
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for &(x, y) in pts {
        x0 = x0.min(x);
        x1 = x1.max(x);
        y0 = y0.min(y);
        y1 = y1.max(y);
    }
    const N: usize = 24;
    for i in 0..N {
        for j in 0..N {
            let p = (
                x0 + (x1 - x0) * (i as f64 + 0.5) / N as f64,
                y0 + (y1 - y0) * (j as f64 + 0.5) / N as f64,
            );
            if inside(pts, p) {
                return Some(p);
            }
        }
    }
    None
}

pub fn run(
    geojson: &Path,
    admin1: &Path,
    vs30: &Path,
    ghsl: &Path,
    out_raster: &Path,
    out_info: &Path,
) -> Result<()> {
    let json: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(geojson).with_context(|| geojson.display().to_string())?,
    )?;
    let provinces = RegionMap::open(std::fs::read(admin1)?)?;
    let pinfos = read_infos(&mut std::io::BufReader::new(std::fs::File::open(
        admin1.with_extension("sreg"),
    )?))?;
    let mut feats = Vec::new();
    let mut no_parent = Vec::new();
    for f in json["features"].as_array().context("features")? {
        let raw = f["properties"]["shapeName"]
            .as_str()
            .context("shapeName")?
            .trim();
        // Kaynakta İngilizce gelen ad (OSM name:en): resmi Türkçe adı.
        let name = match raw {
            "Prince Islands" => "Adalar",
            n => n,
        }
        .to_string();
        let rings = rings(&f["geometry"]).with_context(|| name.clone())?;
        let largest = rings
            .iter()
            .filter(|(hole, _)| !hole)
            .max_by_key(|(_, p)| p.len())
            .context("dış halka yok")?;
        let mut pid = interior_point(&largest.1)
            .map(|(lon, lat)| provinces.id_at(lon, lat))
            .transpose()?
            .unwrap_or(0);
        if pid == 0 {
            // Kıyı / ada ilçesi: iç nokta il rasterında denize düşebilir
            // (Adalar, Kuşadası). Tüm köşelerde en sık görülen il.
            let mut votes = std::collections::HashMap::<u16, usize>::new();
            for (_, pts) in &rings {
                for &(lon, lat) in pts {
                    let id = provinces.id_at(lon, lat)?;
                    if id != 0 {
                        *votes.entry(id).or_default() += 1;
                    }
                }
            }
            pid = votes
                .into_iter()
                .max_by_key(|&(id, n)| (n, id))
                .map_or(0, |v| v.0);
        }
        if pid == 0
            && let Some((lon, lat)) = interior_point(&largest.1)
        {
            // Hiçbir köşesi il çokgeninde değil (Natural Earth'te olmayan
            // adalar: Adalar): ~20 km'ye kadar en yakın il hücresi.
            let cell = provinces.grid().cell;
            'search: for r in 1..=22i32 {
                for dy in -r..=r {
                    for dx in -r..=r {
                        if dx.abs() != r && dy.abs() != r {
                            continue;
                        }
                        let id = provinces
                            .id_at(lon + f64::from(dx) * cell, lat + f64::from(dy) * cell)?;
                        if id != 0 {
                            pid = id;
                            break 'search;
                        }
                    }
                }
            }
        }
        let parent = Some(pid)
            .filter(|&id| id != 0)
            .and_then(|id| pinfos.get(usize::from(id) - 1))
            .filter(|p| &p.country == b"TR");
        let iso = match parent {
            Some(p) => p.iso.clone(),
            None => {
                no_parent.push(name.clone());
                String::new()
            }
        };
        feats.push(Feature {
            info: RegionInfo {
                country: *b"TR",
                iso,
                name_en: name.clone(),
                name_tr: name,
            },
            rings,
        });
    }
    // Ad sırası: aynı girdiyle aynı kimlikler (kaynak sırası değişebilir).
    feats.sort_by(|a, b| (&a.info.iso, &a.info.name_tr).cmp(&(&b.info.iso, &b.info.name_tr)));
    println!(
        "{} ilçe; ili bulunamayan {}: {:?}",
        feats.len(),
        no_parent.len(),
        no_parent
    );
    build(&feats, vs30, ghsl, out_raster, out_info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ic_nokta() {
        // İçbükey "U": ağırlık merkezi boşlukta kalır, örnek ızgara içeride bulur.
        let u = [
            (0.0, 0.0),
            (3.0, 0.0),
            (3.0, 3.0),
            (2.0, 3.0),
            (2.0, 1.0),
            (1.0, 1.0),
            (1.0, 3.0),
            (0.0, 3.0),
            (0.0, 0.0),
        ];
        let p = interior_point(&u).unwrap();
        assert!(inside(&u, p));
        let sq = [(0.0, 0.0), (2.0, 0.0), (2.0, 2.0), (0.0, 2.0), (0.0, 0.0)];
        let c = interior_point(&sq).unwrap();
        assert!((c.0 - 1.0).abs() < 1e-12 && (c.1 - 1.0).abs() < 1e-12);
    }
}
