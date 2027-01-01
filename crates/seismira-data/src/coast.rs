//! `seismira-data coast` / `lakes`: tiled high-resolution land or lake file
//! (`.scoast`, format: [`seismira_core::coast`]) from the OSM land polygons
//! (osmdata.openstreetmap.de `land-polygons-split-4326`, ODbL) or the HydroLAKES
//! v1.0 polygons (CC BY 4.0).
//!
//! At each level the polygons are projected to the Web Mercator unit square,
//! simplified with the tolerance of the level (Douglas–Peucker, per ring),
//! clipped to the tiles (Sutherland–Hodgman, axis-parallel rectangle) and
//! quantized to u16 coordinates within the tile. Tiles that are entirely land
//! are only marked in the index.

use anyhow::{Context, Result};
use rayon::prelude::*;
use seismira_core::coast::{self, Polygon as QPolygon, QMAX, Ring as QRing};
use seismira_core::mercator;
use shapefile::{Polygon, PolygonRing, ShapeReader};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Equator length (km): 1 unit of the Web Mercator unit square.
const EQUATOR_KM: f64 = 40_075.016_7;

/// A level of the file.
#[derive(Clone, Copy)]
pub struct Level {
    /// Tile level.
    z: u32,
    /// Simplification tolerance (unit square).
    tol: f64,
    /// Polygons with a smaller area (km²) are left out.
    min_km2: f64,
}

const fn level(z: u32, tol: f64, min_km2: f64) -> Level {
    Level { z, tol, min_km2 }
}

/// Levels of the land (at the equator 1 unit = 40,075 km). The tolerance is chosen to stay below half a
/// point at the closest scale at which the level is drawn (thresholds:
/// seismira-app map/coast.rs).
pub const LAND: [Level; 3] = [
    // ~400 m: scale 30,000 – 150,000 points
    level(6, 1.0e-5, 0.0),
    // ~60 m
    level(8, 1.5e-6, 0.0),
    // ~8 m: closest scale 2,097,152 points (1 point ≈ 19 m)
    level(10, 2.0e-7, 0.0),
];

/// Levels of the lakes. HydroLAKES shorelines come from rasters of tens of
/// metres (more in Mercator units at high latitudes, where most lakes are): a
/// third level finer than ~40 m would only store the raster steps and triple
/// the file, so the second one is also drawn at the closest scale. Lakes about a
/// point wide or less at the scale of the first level are left out of it.
pub const LAKES: [Level; 2] = [level(6, 1.0e-5, 1.0), level(8, 1.0e-6, 0.0)];

/// Number of shapes read at a time (to keep memory bounded).
const CHUNK: usize = 20_000;

type Pt = [f64; 2];

/// A piece that falls in a tile at a level.
enum Piece {
    Full,
    Poly(QPolygon),
}

pub fn run(shp: &Path, output: &Path, levels: &[Level]) -> Result<()> {
    let mut reader =
        ShapeReader::from_path(shp).with_context(|| format!("{} okunamadı", shp.display()))?;
    let total = reader.shape_count()?;
    println!("{total} şekil");
    let mut tiles: Vec<HashMap<u32, Vec<QPolygon>>> = vec![HashMap::new(); levels.len()];
    let mut full: Vec<HashSet<u32>> = vec![HashSet::new(); levels.len()];
    let mut stats = vec![[0usize; 2]; levels.len()];
    let mut input_pts = 0usize;
    let mut iter = reader.iter_shapes_as::<Polygon>();
    let mut done = 0usize;
    loop {
        let chunk: Vec<Polygon> = iter.by_ref().take(CHUNK).collect::<Result<_, _>>()?;
        if chunk.is_empty() {
            break;
        }
        done += chunk.len();
        input_pts += chunk
            .iter()
            .map(|p| p.rings().iter().map(|r| r.points().len()).sum::<usize>())
            .sum::<usize>();
        let pieces: Vec<(usize, u32, Piece)> = chunk
            .par_iter()
            .flat_map_iter(|s| shape_pieces(s, levels))
            .collect();
        for (level, key, piece) in pieces {
            match piece {
                Piece::Full => {
                    full[level].insert(key);
                }
                Piece::Poly(p) => {
                    stats[level][0] += 1;
                    stats[level][1] += p.iter().map(Vec::len).sum::<usize>();
                    tiles[level].entry(key).or_default().push(p);
                }
            }
        }
        eprint!("\r{done}/{total} şekil");
    }
    eprintln!();
    println!("girdi: {input_pts} köşe");

    let mut packed = Vec::new();
    for (level, &Level { z, tol, .. }) in levels.iter().enumerate() {
        let mut keys: Vec<u32> = tiles[level]
            .keys()
            .chain(full[level].iter())
            .copied()
            .collect();
        keys.sort_unstable();
        keys.dedup();
        let entries: Vec<(u32, Option<Vec<u8>>)> = keys
            .par_iter()
            .map(|&k| {
                if full[level].contains(&k) {
                    return Ok((k, None));
                }
                let raw = coast::encode_tile(&tiles[level][&k]);
                Ok((k, Some(zstd::bulk::compress(&raw, 19)?)))
            })
            .collect::<Result<_>>()?;
        let bytes: usize = entries
            .iter()
            .filter_map(|(_, d)| d.as_ref().map(Vec::len))
            .sum();
        println!(
            "z={z} tolerans {:.0} m: {} karo ({} tam kara), {} parça, {} köşe, {:.1} MB",
            tol * EQUATOR_KM * 1000.0,
            entries.len(),
            full[level].len(),
            stats[level][0],
            stats[level][1],
            bytes as f64 / 1e6
        );
        packed.push((z, entries));
        tiles[level] = HashMap::new();
    }
    if let Some(dir) = output.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut w = std::io::BufWriter::new(std::fs::File::create(output)?);
    coast::write_packed(&packed, &mut w)?;
    drop(w);
    let size = std::fs::metadata(output)?.len();
    println!("→ {} ({:.1} MB)", output.display(), size as f64 / 1e6);
    Ok(())
}

/// Tile pieces of a shape at all levels.
fn shape_pieces(shape: &Polygon, levels: &[Level]) -> Vec<(usize, u32, Piece)> {
    let mut out = Vec::new();
    for group in group_rings(shape) {
        let km2 = area_km2(&group[0]);
        for (level, &Level { z, tol, min_km2 }) in levels.iter().enumerate() {
            if km2 < min_km2 {
                continue;
            }
            let rings: Vec<Vec<Pt>> = group
                .iter()
                .map(|r| simplify_ring(r, tol))
                .enumerate()
                // If the outer ring disappears (small island below the
                // tolerance) the polygon is dropped.
                .take_while(|(i, r)| *i > 0 || r.len() >= 3)
                .map(|(_, r)| r)
                .filter(|r| r.len() >= 3)
                .collect();
            if rings.is_empty() {
                continue;
            }
            clip_to_tiles(&rings, z, |key, piece| out.push((level, key, piece)));
        }
    }
    out
}

/// Area of a ring in the unit square (km²), with the Mercator scale at its
/// middle latitude (enough for the small polygons the limit is about).
fn area_km2(ring: &[Pt]) -> f64 {
    let (mut s, mut y0, mut y1) = (0.0, f64::MAX, f64::MIN);
    let Some(mut prev) = ring.last() else {
        return 0.0;
    };
    for p in ring {
        s += prev[0] * p[1] - p[0] * prev[1];
        (y0, y1) = (y0.min(p[1]), y1.max(p[1]));
        prev = p;
    }
    let lat = mercator::from_unit(0.5, (y0 + y1) / 2.0).1;
    (s / 2.0).abs() * (EQUATOR_KM * lat.to_radians().cos()).powi(2)
}

/// Splits the rings into polygons (outer ring + the holes inside it), projected
/// to the unit square and with the closing vertex dropped.
fn group_rings(shape: &Polygon) -> Vec<Vec<Vec<Pt>>> {
    let mut groups: Vec<Vec<Vec<Pt>>> = Vec::new();
    let mut holes = Vec::new();
    for ring in shape.rings() {
        let mut pts: Vec<Pt> = ring
            .points()
            .iter()
            .map(|p| {
                let (x, y) = mercator::to_unit(p.x, p.y);
                [x, y]
            })
            .collect();
        if pts.len() > 1 && pts.first() == pts.last() {
            pts.pop();
        }
        match ring {
            PolygonRing::Outer(_) => groups.push(vec![pts]),
            PolygonRing::Inner(_) => holes.push(pts),
        }
    }
    for hole in holes {
        let Some(&probe) = hole.first() else { continue };
        if let Some(g) = groups.iter_mut().find(|g| point_in_ring(&g[0], probe)) {
            g.push(hole);
        }
    }
    groups
}

fn point_in_ring(ring: &[Pt], p: Pt) -> bool {
    let mut inside = false;
    let mut j = ring.len().wrapping_sub(1);
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[j]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Squared distance of a point to the segment [a, b].
fn seg_dist2(p: Pt, a: Pt, b: Pt) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (ex, ey) = (a[0] + t * dx - p[0], a[1] + t * dy - p[1]);
    ex * ex + ey * ey
}

/// Douglas–Peucker (Douglas & Peucker 1973), open path; the ends are kept.
fn dp_keep(pts: &[Pt], tol2: f64, keep: &mut [bool]) {
    let mut stack = vec![(0, pts.len() - 1)];
    while let Some((s, e)) = stack.pop() {
        if e <= s + 1 {
            continue;
        }
        let (mut best, mut at) = (0.0, 0);
        for i in s + 1..e {
            let d = seg_dist2(pts[i], pts[s], pts[e]);
            if d > best {
                best = d;
                at = i;
            }
        }
        if best > tol2 {
            keep[at] = true;
            stack.push((s, at));
            stack.push((at, e));
        }
    }
}

/// Simplifies a closed ring: the first vertex and the one farthest from it are
/// taken as anchors and the two halves are simplified separately. Returns empty
/// if fewer than 3 vertices remain.
fn simplify_ring(ring: &[Pt], tol: f64) -> Vec<Pt> {
    if ring.len() < 3 {
        return Vec::new();
    }
    let p0 = ring[0];
    let far = (1..ring.len())
        .max_by(|&a, &b| {
            let d = |i: usize| (ring[i][0] - p0[0]).powi(2) + (ring[i][1] - p0[1]).powi(2);
            d(a).total_cmp(&d(b))
        })
        .unwrap_or(0);
    let mut closed = ring.to_vec();
    closed.push(p0);
    let mut keep = vec![false; closed.len()];
    keep[0] = true;
    keep[far] = true;
    let tol2 = tol * tol;
    dp_keep(&closed[..=far], tol2, &mut keep[..=far]);
    dp_keep(&closed[far..], tol2, &mut keep[far..]);
    let out: Vec<Pt> = ring
        .iter()
        .zip(&keep)
        .filter(|(_, k)| **k)
        .map(|(p, _)| *p)
        .collect();
    if out.len() < 3 { Vec::new() } else { out }
}

/// Clips the ring to an axis-parallel half-plane (one Sutherland–Hodgman step).
/// `axis` 0: x, 1: y; `keep_greater`: the greater side of the boundary is kept.
fn clip_edge(ring: &[Pt], axis: usize, bound: f64, keep_greater: bool) -> Vec<Pt> {
    let inside = |p: &Pt| {
        if keep_greater {
            p[axis] >= bound
        } else {
            p[axis] <= bound
        }
    };
    let mut out = Vec::with_capacity(ring.len() + 4);
    let Some(mut prev) = ring.last() else {
        return out;
    };
    for cur in ring {
        let (pi, ci) = (inside(prev), inside(cur));
        if pi != ci {
            let t = (bound - prev[axis]) / (cur[axis] - prev[axis]);
            let mut p = [
                prev[0] + t * (cur[0] - prev[0]),
                prev[1] + t * (cur[1] - prev[1]),
            ];
            p[axis] = bound;
            out.push(p);
        }
        if ci {
            out.push(*cur);
        }
        prev = cur;
    }
    out
}

fn clip_rect(ring: &[Pt], r: [f64; 4]) -> Vec<Pt> {
    let a = clip_edge(ring, 0, r[0], true);
    let a = clip_edge(&a, 0, r[2], false);
    let a = clip_edge(&a, 1, r[1], true);
    clip_edge(&a, 1, r[3], false)
}

/// Converts a ring in the unit square to u16 coordinates within the tile; drops
/// consecutive identical vertices. Returns empty if its area is zero.
fn quantize(ring: &[Pt], x0: f64, y0: f64, n: f64) -> QRing {
    let q = |v: f64, o: f64| {
        ((v - o) * n * f64::from(QMAX))
            .round()
            .clamp(0.0, f64::from(QMAX)) as u16
    };
    let mut out: QRing = Vec::with_capacity(ring.len());
    for p in ring {
        let v = [q(p[0], x0), q(p[1], y0)];
        if out.last() != Some(&v) {
            out.push(v);
        }
    }
    while out.len() > 1 && out.first() == out.last() {
        out.pop();
    }
    if out.len() < 3 || area2(&out) == 0 {
        out.clear();
    }
    out
}

/// Twice the signed area (tile units²).
fn area2(ring: &[[u16; 2]]) -> i64 {
    let mut s = 0i64;
    let mut j = ring.len() - 1;
    for i in 0..ring.len() {
        let (a, b) = (ring[j], ring[i]);
        s += i64::from(a[0]) * i64::from(b[1]) - i64::from(b[0]) * i64::from(a[1]);
        j = i;
    }
    s
}

/// Clips the polygon (the first ring is the outer one) to the tiles of level z.
fn clip_to_tiles(rings: &[Vec<Pt>], z: u32, mut emit: impl FnMut(u32, Piece)) {
    let n = f64::from(1u32 << z);
    let nmax = (1u32 << z) - 1;
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in &rings[0] {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    let t = |v: f64| ((v * n).floor().max(0.0) as u32).min(nmax);
    let full = i64::from(QMAX) * i64::from(QMAX) * 2;
    for ty in t(y0)..=t(y1) {
        for tx in t(x0)..=t(x1) {
            let r = [
                f64::from(tx) / n,
                f64::from(ty) / n,
                f64::from(tx + 1) / n,
                f64::from(ty + 1) / n,
            ];
            let outer = quantize(&clip_rect(&rings[0], r), r[0], r[1], n);
            if outer.is_empty() {
                continue;
            }
            let holes: Vec<QRing> = rings[1..]
                .iter()
                .map(|h| quantize(&clip_rect(h, r), r[0], r[1], n))
                .filter(|h| !h.is_empty())
                .collect();
            let key = ty * (1 << z) + tx;
            if holes.is_empty() && area2(&outer).abs() == full {
                emit(key, Piece::Full);
            } else {
                let mut poly = vec![outer];
                poly.extend(holes);
                emit(key, Piece::Poly(poly));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertices_on_straight_line_are_dropped() {
        // Square with intermediate points on its sides: the corners remain.
        let ring = vec![
            [0.0, 0.0],
            [0.5, 0.0],
            [1.0, 0.0],
            [1.0, 0.5],
            [1.0, 1.0],
            [0.5, 1.0],
            [0.0, 1.0],
            [0.0, 0.5],
        ];
        let s = simplify_ring(&ring, 1e-6);
        assert_eq!(s.len(), 4);
        for c in [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]] {
            assert!(s.contains(&c), "{c:?} yok: {s:?}");
        }
        // An island smaller than the tolerance disappears.
        assert!(simplify_ring(&[[0.0, 0.0], [1e-9, 0.0], [0.0, 1e-9]], 1e-6).is_empty());
    }

    #[test]
    fn tile_clipping() {
        // z=1 (2×2 tiles): a rectangle covering the whole upper left tile and
        // half of the upper right one.
        let ring = vec![[0.0, 0.0], [0.75, 0.0], [0.75, 0.5], [0.0, 0.5]];
        let mut got = Vec::new();
        clip_to_tiles(&[ring], 1, |k, p| got.push((k, p)));
        assert_eq!(got.len(), 2);
        assert!(matches!(got[0], (0, Piece::Full)));
        let (k, Piece::Poly(p)) = &got[1] else {
            panic!("karışık karo bekleniyordu")
        };
        assert_eq!(*k, 1);
        // Half a tile (area2 is twice the area); the edge is rounded from
        // 32,767.5.
        let half = i64::from(QMAX) * i64::from(QMAX);
        assert!((area2(&p[0]).abs() - half).abs() <= 2 * i64::from(QMAX));
    }

    #[test]
    fn area_in_km2() {
        // 0.1° × 0.1° at 60° N: 111.3195² · 0.01 · cos 60° ≈ 61.96 km² (sphere
        // with the equator length above).
        let p = |lon, lat| {
            let (x, y) = mercator::to_unit(lon, lat);
            [x, y]
        };
        let ring = [
            p(30.0, 59.95),
            p(30.1, 59.95),
            p(30.1, 60.05),
            p(30.0, 60.05),
        ];
        let a = area_km2(&ring);
        assert!((a - 61.96).abs() < 0.1, "{a}");
    }

    #[test]
    fn hole_attaches_to_outer_ring() {
        let outer = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        assert!(point_in_ring(&outer, [0.5, 0.5]));
        assert!(!point_in_ring(&outer, [1.5, 0.5]));
    }
}
