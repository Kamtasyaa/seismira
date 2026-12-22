//! `roads` command: road network file (`.sroad`, [`seismira_core::roads`]) from
//! the intermediate edge files per continent of `scripts/gen_roads.py`.
//!
//! The continental extracts overlap at the borders (a road crossing the border
//! is complete in both extracts): if a road id was seen in an earlier file, all
//! its pieces are skipped.

use anyhow::{Context, Result, ensure};
use seismira_core::roads::{self, Class, Edge};
use std::collections::HashSet;
use std::path::Path;

/// Tile size (degrees): regional queries should open few tiles.
const TILE_DEG: f64 = 1.0;

pub fn run(inputs: &[&Path], out: &Path) -> Result<()> {
    let mut seen_ways: HashSet<i64> = HashSet::new();
    let mut edges: Vec<Edge> = Vec::new();
    let (mut n_dup, mut km) = (0usize, [0f64; 6]);
    for path in inputs {
        let b = std::fs::read(path).with_context(|| path.display().to_string())?;
        let mut here: HashSet<i64> = HashSet::new();
        let mut p = 0usize;
        while p < b.len() {
            ensure!(p + 17 <= b.len(), "{}: kayıt kesik", path.display());
            let way = i64::from_le_bytes(b[p..p + 8].try_into()?);
            let class = Class::from_u8(b[p + 8]).context("sınıf")?;
            let (flags, speed_kmh) = (b[p + 9], b[p + 10]);
            let length_m = f32::from_le_bytes(b[p + 11..p + 15].try_into()?);
            let n = usize::from(u16::from_le_bytes(b[p + 15..p + 17].try_into()?));
            p += 17;
            ensure!(
                p + 8 * n <= b.len() && n >= 2,
                "{}: köşeler kesik",
                path.display()
            );
            let pts: Vec<[i32; 2]> = (0..n)
                .map(|k| {
                    let q = p + 8 * k;
                    [
                        i32::from_le_bytes(b[q..q + 4].try_into().unwrap_or_default()),
                        i32::from_le_bytes(b[q + 4..q + 8].try_into().unwrap_or_default()),
                    ]
                })
                .collect();
            p += 8 * n;
            if seen_ways.contains(&way) {
                n_dup += 1;
                continue;
            }
            here.insert(way);
            km[class as usize] += f64::from(length_m) / 1000.0;
            edges.push(Edge {
                class,
                flags,
                speed_kmh,
                length_m,
                pts,
            });
        }
        seen_ways.extend(here);
        println!("{}: toplam {} kenar", path.display(), edges.len());
    }
    let mut w = std::io::BufWriter::new(std::fs::File::create(out)?);
    roads::write(
        &edges,
        TILE_DEG,
        |raw| zstd::bulk::compress(raw, 19),
        &mut w,
    )?;
    drop(w);
    let bridges = edges
        .iter()
        .filter(|e| e.is_bridge() && e.length_m >= roads::MIN_BRIDGE_M)
        .count();
    println!(
        "{} kenar (sınırda tekrar {n_dup} atlandı), köprü ≥ {} m: {bridges}; km sınıfa göre {:?}; {} ({} bayt)",
        edges.len(),
        roads::MIN_BRIDGE_M,
        km.map(|k| k.round() as i64),
        out.display(),
        std::fs::metadata(out)?.len()
    );
    Ok(())
}
