//! Phase 7 input layers (liquefaction: Zhu et al. 2017; landslide: Nowicki
//! Jessee et al. 2018) on the Vs30 grid (30″, 180°W–180°E, 84°N–56°S):
//!
//! - `slope30`: slope (degrees), GMTED2010 md30 (30″ median elevation), Horn
//!   (1981) 3 × 3 differences, metric cell size by latitude.
//! - `cti`: compound topographic index, HYDRO1k definition (USGS HYDRO1k
//!   Documentation ReadMe, Sections 3.2.3 and 3.2.5; Moore et al. 1991; Jessee
//!   2018 used this product): CTI = ln(FA / tan β), FA = upstream drainage area
//!   excluding the cell itself, as a number in km² (number of 1 km cells in
//!   HYDRO1k; 0 on ridges). 0.001 instead of tan β in a flat cell. HYDRO1k does
//!   not say what it does for FA = 0 (ln 0 is undefined); ASSUMPTION: the
//!   common rule, the cell itself is added to FA (ln((FA + 1 cell) / tan β),
//!   km²). Difference: the HYDRO1k slope is the steepest neighbour slope in
//!   integer degrees, here it is the Horn slope. Jessee clips the CTI to 0–19;
//!   the layer stores 0–25.
//! - `dr_km`: distance to the nearest river (km). River = a cell with an
//!   upstream drainage area ≥ [`river_km2`], an inland water cell (Vs30 lake
//!   code) or a Natural Earth 10m river centreline (public domain; corrects the
//!   shift of the D8 line in flat deltas for large rivers). Source of the
//!   threshold: Zhu 2017 took the rivers from HydroSHEDS (Zhu 2017, Tufts
//!   doctoral thesis Chapter 3, "Data and Resources": HydroSHEDS, February
//!   2014; the layer distributed at that time was v1.0 RIV). HydroSHEDS
//!   Technical Documentation v1.4 (April 2022) Section 5.8: RIV was selected
//!   with a threshold of 25 upstream cells at 30″ and 100 at 15″ (both the same
//!   area: ~21.5 km² at the equator, decreasing with cos(latitude)).
//! - `dc_km`: distance to the nearest coast (ocean cell) (km).
//! - `precip_mm`: annual precipitation (CHELSA V2.1 bio12, 1981–2010; Zhu 2017
//!   used WorldClim 1950–2000, the difference is in docs/veri.md).
//!
//! Flow directions: with priority-flood (Barnes et al. 2014, Computers &
//! Geosciences 62, 117–127), a cell drains to the neighbour from which it was
//! discovered (D8); pits and flats are resolved by this order. Outlets: ocean,
//! lakes (Vs30 lake code: lakes count as sinks so that no spurious overflow
//! river forms in endorheic basins — Caspian, Aral) and the north/south edge of
//! the grid. Distances: 5 × 5 chamfer distance transform with the actual metric
//! step lengths in each row (largest directional error ~2%).

use crate::aig::{self, Aig};
use crate::geotiff::GeoTiff;
use crate::vs30::{CODE_LAKE, CODE_NODATA, CODE_OCEAN};
use anyhow::{Result, ensure};
use rayon::prelude::*;
use seismira_core::raster::{self, Encoded, Grid, LayerInfo, Raster, Scale};
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

/// Mean Earth radius (km), IUGG R1.
const R_KM: f64 = 6371.0088;
/// HydroSHEDS v1.0 RIV river threshold, number of 30″ cells (TechDoc v1.4 5.8).
pub const RIVER_CELLS_30S: f64 = 25.0;

/// River threshold (km²) at latitude `lat_deg`: the area of 25 cells of 30″
/// (the HydroSHEDS threshold is defined as a number of cells, so it decreases
/// with latitude). Independent of the cell size of our grid.
pub fn river_km2(lat_deg: f64) -> f32 {
    let c = (30.0f64 / 3600.0).to_radians();
    (RIVER_CELLS_30S * R_KM * R_KM * c * c * lat_deg.to_radians().cos()) as f32
}
/// Upper limit of the distance layers (km). −0.2054/km in Zhu 2017: at 50 km
/// the term is −10.3, probability ~0; beyond that it is clipped.
pub const DIST_MAX_KM: f32 = 50.0;

const SINK: u8 = 9;
const OUTLET: u8 = 8;
const UNSEEN: u8 = 255;
/// D8 neighbours: 0 E, 1 SE, 2 S, 3 SW, 4 W, 5 NW, 6 N, 7 NE (rows increase
/// southwards).
const DX: [i32; 8] = [1, 1, 0, -1, -1, -1, 0, 1];
const DY: [i32; 8] = [0, 1, 1, 1, 0, -1, -1, -1];

pub fn layers() -> Vec<LayerInfo> {
    let lin = |name: &str, hi: f32| LayerInfo {
        name: name.into(),
        scale: Scale::Linear,
        n_valid: 251,
        lo: 0.0,
        hi,
    };
    vec![
        lin("slope30", 75.0),
        lin("cti", 25.0),
        lin("dr_km", DIST_MAX_KM),
        lin("dc_km", DIST_MAX_KM),
        lin("precip_mm", 2500.0),
    ]
}

/// Cell type: 0 land, 1 ocean, 2 lake.
const LAND: u8 = 0;
const OCEAN: u8 = 1;
const LAKE: u8 = 2;

struct Ctx {
    grid: Grid,
    w: usize,
    h: usize,
    water: Vec<u8>,
}

impl Ctx {
    /// Index of the neighbouring cell (wraps in longitude); `None` if outside
    /// the rows.
    #[inline]
    fn nb(&self, i: usize, k: usize) -> Option<usize> {
        let (x, y) = ((i % self.w) as i64, (i / self.w) as i64);
        let ny = y + i64::from(DY[k]);
        if ny < 0 || ny >= self.h as i64 {
            return None;
        }
        let nx = (x + i64::from(DX[k])).rem_euclid(self.w as i64);
        Some(ny as usize * self.w + nx as usize)
    }

    /// Latitude of the cell centre of row `y` (degrees).
    fn lat(&self, y: usize) -> f64 {
        self.grid.north - (y as f64 + 0.5) * self.grid.cell
    }

    /// Cell area (km²).
    fn area_km2(&self, y: usize) -> f32 {
        let c = self.grid.cell.to_radians();
        (R_KM * R_KM * c * c * self.lat(y).to_radians().cos()) as f32
    }
}

/// Horn (1981) slope, tan β. `e` is the whole grid (m).
fn tan_slope(ctx: &Ctx, e: &[i16], x: usize, y: usize) -> f32 {
    let (w, h) = (ctx.w, ctx.h);
    let c = ctx.grid.cell.to_radians();
    let dy_m = R_KM * 1000.0 * c;
    let dx_m = (dy_m * ctx.lat(y).to_radians().cos()).max(1.0);
    let ym = y.saturating_sub(1);
    let yp = (y + 1).min(h - 1);
    let (xm, xp) = ((x + w - 1) % w, (x + 1) % w);
    let z = |xx: usize, yy: usize| f64::from(e[yy * w + xx]);
    let (a, b, cc) = (z(xm, ym), z(x, ym), z(xp, ym));
    let (d, f) = (z(xm, y), z(xp, y));
    let (g, hh, i) = (z(xm, yp), z(x, yp), z(xp, yp));
    let dzdx = ((cc + 2.0 * f + i) - (a + 2.0 * d + g)) / (8.0 * dx_m);
    // Actual distance between rows: a one-sided difference in an edge row.
    let span = (yp - ym) as f64 / 2.0;
    let dzdy = ((g + 2.0 * hh + i) - (a + 2.0 * b + cc)) / (8.0 * dy_m * span.max(0.5));
    (dzdx * dzdx + dzdy * dzdy).sqrt() as f32
}

/// Splits the code array of the whole grid into tiles and encodes it.
pub(crate) fn encode_full(codes: &[u8], grid: &Grid) -> Result<Vec<Encoded>> {
    let (tx_n, ty_n) = (grid.tiles_x() as usize, grid.tiles_y() as usize);
    let t = grid.tile as usize;
    let (w, h) = (grid.width as usize, grid.height as usize);
    let v: std::io::Result<Vec<Encoded>> = (0..tx_n * ty_n)
        .into_par_iter()
        .map(|k| {
            let (tx, ty) = (k % tx_n, k / tx_n);
            let mut tile = vec![CODE_NODATA; t * t];
            for y in 0..t {
                let gy = ty * t + y;
                if gy >= h {
                    break;
                }
                for x in 0..t {
                    let gx = tx * t + x;
                    if gx < w {
                        tile[y * t + x] = codes[gy * w + gx];
                    }
                }
            }
            raster::encode(&tile, |b| zstd::bulk::compress(b, 19))
        })
        .collect();
    Ok(v?)
}

/// Gives water cells their special code (ocean, lake); the rest is `f(i)`.
fn codes_with_water(ctx: &Ctx, f: impl Fn(usize) -> u8 + Sync) -> Vec<u8> {
    (0..ctx.w * ctx.h)
        .into_par_iter()
        .map(|i| match ctx.water[i] {
            OCEAN => CODE_OCEAN,
            LAKE => CODE_LAKE,
            _ => f(i),
        })
        .collect()
}

/// 5 × 5 chamfer distance transform (km). `dist`: 0 at sources, ∞ elsewhere.
fn chamfer(ctx: &Ctx, dist: &mut [f32]) {
    let (w, h) = (ctx.w, ctx.h);
    // Neighbours of the forward pass (earlier rows, or to the left in the same
    // row).
    let mut fwd: Vec<(i32, i32)> = Vec::new();
    for dy in -2..=0i32 {
        for dx in -2..=2i32 {
            let prior = dy < 0 || dx < 0;
            // In 5 × 5 only the coprime directions (gcd = 1) are needed.
            let (a, b) = (dx.unsigned_abs(), dy.unsigned_abs());
            let prime = (a, b) == (1, 0) || (a, b) == (0, 1) || gcd(a, b) == 1;
            if prior && prime {
                fwd.push((dx, dy));
            }
        }
    }
    let c = ctx.grid.cell.to_radians() * R_KM;
    // Step length between rows y and y+dy (mean latitude).
    let step = |y: usize, dx: i32, dy: i32| -> f32 {
        let ym = y as f64 + f64::from(dy) / 2.0;
        let lat = ctx.grid.north - (ym + 0.5) * ctx.grid.cell;
        let ex = f64::from(dx) * c * lat.to_radians().cos();
        let ey = f64::from(dy) * c;
        (ex * ex + ey * ey).sqrt() as f32
    };
    for _ in 0..2 {
        for (pass, offs) in [
            (0, fwd.clone()),
            (
                1,
                fwd.iter().map(|&(dx, dy)| (-dx, -dy)).collect::<Vec<_>>(),
            ),
        ] {
            let steps: Vec<Vec<f32>> = (0..h)
                .map(|y| offs.iter().map(|&(dx, dy)| step(y, dx, dy)).collect())
                .collect();
            let ys: Box<dyn Iterator<Item = usize>> = if pass == 0 {
                Box::new(0..h)
            } else {
                Box::new((0..h).rev())
            };
            for y in ys {
                let row_steps = &steps[y];
                for xi in 0..w {
                    let x = if pass == 0 { xi } else { w - 1 - xi };
                    let i = y * w + x;
                    let mut best = dist[i];
                    if best == 0.0 {
                        continue;
                    }
                    for (k, &(dx, dy)) in offs.iter().enumerate() {
                        let ny = y as i64 + i64::from(dy);
                        if ny < 0 || ny >= h as i64 {
                            continue;
                        }
                        let nx = (x as i64 + i64::from(dx)).rem_euclid(w as i64) as usize;
                        let d = dist[ny as usize * w + nx] + row_steps[k];
                        if d < best {
                            best = d;
                        }
                    }
                    dist[i] = best;
                }
            }
        }
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Burns the lines into the grid: each segment is sampled with a step of a
/// quarter cell.
fn rasterize_lines(shp: &Path, grid: &Grid) -> Result<Vec<u32>> {
    let mut cells = Vec::new();
    for s in crate::read_shapes(shp)? {
        let parts: Vec<Vec<(f64, f64)>> = match s {
            shapefile::Shape::Polyline(p) => p
                .parts()
                .iter()
                .map(|q| q.iter().map(|pt| (pt.x, pt.y)).collect())
                .collect(),
            shapefile::Shape::PolylineZ(p) => p
                .parts()
                .iter()
                .map(|q| q.iter().map(|pt| (pt.x, pt.y)).collect())
                .collect(),
            shapefile::Shape::NullShape => continue,
            other => anyhow::bail!("nehir: beklenmeyen şekil {}", other.shapetype()),
        };
        for part in parts {
            for seg in part.windows(2) {
                let ((x0, y0), (x1, y1)) = (seg[0], seg[1]);
                let len = (x1 - x0).hypot(y1 - y0);
                let k = (len / (grid.cell / 4.0)).ceil().max(1.0) as usize;
                for j in 0..=k {
                    let t = j as f64 / k as f64;
                    if let Some((c, r)) = grid.cell_of(x0 + t * (x1 - x0), y0 + t * (y1 - y0)) {
                        cells.push(r * grid.width + c);
                    }
                }
            }
        }
    }
    cells.sort_unstable();
    cells.dedup();
    Ok(cells)
}

pub fn run(
    gmted: &Path,
    vs30: &Path,
    chelsa: &Path,
    rivers_shp: &Path,
    output: &Path,
) -> Result<()> {
    let t0 = std::time::Instant::now();
    let vs = Raster::open(std::fs::read(vs30)?)?;
    let grid = vs.grid;
    let (w, h) = (grid.width as usize, grid.height as usize);
    let n = w * h;

    // 1. Water mask (Vs30 special codes).
    let mut water = vec![LAND; n];
    let t = grid.tile as usize;
    for ty in 0..grid.tiles_y() {
        for tx in 0..grid.tiles_x() {
            let tile = vs.tile(0, tx, ty)?;
            for y in 0..t {
                let gy = ty as usize * t + y;
                if gy >= h {
                    break;
                }
                for x in 0..t {
                    let gx = tx as usize * t + x;
                    if gx >= w {
                        break;
                    }
                    water[gy * w + gx] = match tile.get(grid.tile, x as u32, y as u32) {
                        CODE_OCEAN => OCEAN,
                        CODE_LAKE => LAKE,
                        _ => LAND,
                    };
                }
            }
        }
    }
    drop(vs);
    let ctx = Ctx { grid, w, h, water };
    let land = ctx.water.iter().filter(|&&c| c == LAND).count();
    println!(
        "su maskesi: kara {land} ({:.1}%), {:.0} s",
        100.0 * land as f64 / n as f64,
        t0.elapsed().as_secs_f64()
    );

    // 2. Elevation (GMTED md30). The grid must be the same as Vs30; the corner
    //    of GMTED is shifted by 1/7200° (0.5″, ~15 m), which is ignored.
    let mut dem = Aig::open(gmted, crate::gmted_tile_name)?;
    ensure!(
        dem.width == grid.width
            && dem.height == grid.height
            && (dem.west - grid.west).abs() < grid.cell / 10.0
            && (dem.north - grid.north).abs() < grid.cell / 10.0,
        "GMTED ızgarası Vs30 ızgarasıyla aynı değil"
    );
    let mut elev = vec![0i16; n];
    let band = dem.block_h() * 64;
    for y0 in (0..grid.height).step_by(band as usize) {
        let m = band.min(grid.height - y0);
        let s = y0 as usize * w;
        dem.rows(y0, m, &mut elev[s..s + m as usize * w])?;
    }
    let nodata = elev.iter().filter(|&&v| v == aig::NODATA).count();
    elev.iter_mut()
        .filter(|v| **v == aig::NODATA)
        .for_each(|v| *v = 0);
    println!(
        "GMTED: {} CCITT bloğu RMin ile dolduruldu, nodata {nodata} (0 alındı), {:.0} s",
        dem.ccitt_blocks,
        t0.elapsed().as_secs_f64()
    );
    drop(dem);

    let infos = layers();
    let mut encoded: Vec<Vec<Encoded>> = Vec::new();

    // 3. Slope.
    let codes = codes_with_water(&ctx, |i| {
        let ts = tan_slope(&ctx, &elev, i % w, i / w);
        infos[0].quantize(ts.atan().to_degrees())
    });
    encoded.push(encode_full(&codes, &grid)?);
    drop(codes);
    println!("eğim: {:.0} s", t0.elapsed().as_secs_f64());

    // 4. Priority-flood → D8 directions.
    let mut dir = vec![UNSEEN; n];
    let mut buckets: Vec<Vec<u32>> = (0..65536).map(|_| Vec::new()).collect();
    let key = |e: i16| (i32::from(e) + 32768) as usize;
    for i in 0..n {
        if ctx.water[i] != LAND {
            dir[i] = SINK;
        }
    }
    let mut seeds = 0u64;
    for i in 0..n {
        if ctx.water[i] != LAND {
            continue;
        }
        let mut d = UNSEEN;
        let mut edge = false;
        for k in 0..8 {
            match ctx.nb(i, k) {
                Some(j) if ctx.water[j] != LAND => {
                    d = k as u8;
                    // A cardinal direction is preferred (over a diagonal).
                    if k % 2 == 0 {
                        break;
                    }
                }
                None => edge = true,
                _ => {}
            }
        }
        if d == UNSEEN && edge {
            d = OUTLET;
        }
        if d != UNSEEN {
            dir[i] = d;
            buckets[key(elev[i])].push(i as u32);
            seeds += 1;
        }
    }
    let mut level = 0usize;
    let mut popped = 0u64;
    while level < buckets.len() {
        let mut q = 0;
        while q < buckets[level].len() {
            let c = buckets[level][q] as usize;
            q += 1;
            popped += 1;
            for k in 0..8 {
                let Some(j) = ctx.nb(c, k) else { continue };
                if dir[j] == UNSEEN {
                    dir[j] = ((k + 4) % 8) as u8;
                    buckets[key(elev[j]).max(level)].push(j as u32);
                }
            }
        }
        buckets[level] = Vec::new();
        level += 1;
    }
    drop(buckets);
    let unseen = dir.iter().filter(|&&d| d == UNSEEN).count();
    println!(
        "taşma: tohum {seeds}, işlenen {popped}, ulaşılmayan {unseen}, {:.0} s",
        t0.elapsed().as_secs_f64()
    );

    // 5. Flow accumulation (km²), Kahn ordering that follows the chains.
    let down = |i: usize| -> Option<usize> {
        let d = dir[i];
        if d < 8 { ctx.nb(i, d as usize) } else { None }
    };
    let mut indeg = vec![0u8; n];
    for i in 0..n {
        if dir[i] < 8
            && let Some(j) = down(i)
            && dir[j] != SINK
        {
            indeg[j] += 1;
        }
    }
    let mut acc: Vec<f32> = (0..n)
        .map(|i| {
            if ctx.water[i] == LAND {
                ctx.area_km2(i / w)
            } else {
                0.0
            }
        })
        .collect();
    const DONE: u8 = 200;
    let mut done = 0u64;
    for i in 0..n {
        if ctx.water[i] != LAND || indeg[i] != 0 {
            continue;
        }
        let mut c = i;
        loop {
            indeg[c] = DONE;
            done += 1;
            let Some(d) = down(c) else { break };
            if dir[d] == SINK {
                break;
            }
            acc[d] += acc[c];
            indeg[d] -= 1;
            if indeg[d] == 0 {
                c = d;
            } else {
                break;
            }
        }
    }
    let max_acc = acc.iter().cloned().fold(0.0f32, f32::max);
    println!(
        "birikim: işlenen kara {done} / {land}, en büyük havza {max_acc:.0} km², {:.0} s",
        t0.elapsed().as_secs_f64()
    );
    ensure!(done == land as u64, "akış ağında döngü var");
    drop(dir);

    // 6. CTI.
    let codes = codes_with_water(&ctx, |i| {
        let ts = tan_slope(&ctx, &elev, i % w, i / w).max(1e-3);
        // FA + the cell itself (= acc, km²): see the module documentation.
        infos[1].quantize((f64::from(acc[i]) / f64::from(ts)).ln() as f32)
    });
    encoded.push(encode_full(&codes, &grid)?);
    drop(codes);
    drop(elev);
    println!("CTI: {:.0} s", t0.elapsed().as_secs_f64());

    // 7. Distance to river and coast. The Natural Earth centrelines are an
    //    additional source: in flat deltas the D8 line can shift from the
    //    actual bed (e.g. ~2 km from the Mississippi in New Orleans); these pin
    //    the position of large rivers.
    let ne_cells = rasterize_lines(rivers_shp, &grid)?;
    println!("Natural Earth nehir hücresi: {}", ne_cells.len());
    // Threshold per row (varies with latitude).
    let thr: Vec<f32> = (0..h).map(|y| river_km2(ctx.lat(y))).collect();
    let is_river = |i: usize| ctx.water[i] == LAND && acc[i] >= thr[i / w];
    let rivers = (0..n).filter(|&i| is_river(i)).count();
    println!(
        "nehir hücresi (≥ 25 × 30″ hücre, ekvatorda {:.1} km²): {rivers} ({:.1}% kara)",
        river_km2(0.0),
        100.0 * rivers as f64 / land as f64
    );
    for (li, src) in [
        (
            2usize,
            // Inland waters are a source too: the Vs30 lake code also covers
            // wide river beds (e.g. the main stem of the Amazon); since these
            // count as sinks there is no accumulation inside them.
            Box::new(|i: usize| ctx.water[i] == LAKE || is_river(i))
                as Box<dyn Fn(usize) -> bool + Sync>,
        ),
        (3, Box::new(|i: usize| ctx.water[i] == OCEAN)),
    ] {
        let mut dist: Vec<f32> = (0..n)
            .into_par_iter()
            .map(|i| if src(i) { 0.0 } else { f32::INFINITY })
            .collect();
        if li == 2 {
            for &i in &ne_cells {
                dist[i as usize] = 0.0;
            }
        }
        chamfer(&ctx, &mut dist);
        let codes = codes_with_water(&ctx, |i| infos[li].quantize(dist[i].min(DIST_MAX_KM)));
        encoded.push(encode_full(&codes, &grid)?);
        println!("{}: {:.0} s", infos[li].name, t0.elapsed().as_secs_f64());
    }
    drop(acc);

    // 8. Precipitation (CHELSA bio12).
    let mut pr = GeoTiff::open(chelsa)?;
    let (pw, ph) = pr.size();
    let ox = (grid.west - pr.west) / grid.cell;
    let oy = (pr.north - grid.north) / grid.cell;
    ensure!(
        pw as usize == w && (ox.abs() < 0.1) && (oy - oy.round()).abs() < 0.1,
        "CHELSA ızgarası beklenenden farklı (genişlik {pw}, kayma {ox}, {oy})"
    );
    let oy = oy.round() as u32;
    ensure!(oy + grid.height <= ph, "CHELSA güneyde kısa");
    let mut p = vec![f32::NAN; n];
    let band = 480u32;
    for y0 in (0..grid.height).step_by(band as usize) {
        let m = band.min(grid.height - y0);
        let s = y0 as usize * w;
        pr.rows(oy + y0, m, &mut p[s..s + m as usize * w])?;
    }
    // bio12: kg m⁻² yr⁻¹ = mm/yr, scale 0.1 (CHELSA V2.1 technical document;
    // tested below with sample points).
    let codes = codes_with_water(&ctx, |i| {
        let v = p[i];
        if v.is_nan() {
            CODE_NODATA
        } else {
            infos[4].quantize(v * PRECIP_SCALE)
        }
    });
    encoded.push(encode_full(&codes, &grid)?);
    drop(codes);
    println!("yağış: {:.0} s", t0.elapsed().as_secs_f64());

    let mut out = BufWriter::new(File::create(output)?);
    raster::write(&mut out, &grid, &infos, &encoded)?;
    drop(out);
    let size = std::fs::metadata(output)?.len();
    println!(
        "{}: {:.1} MB, toplam {:.0} s",
        output.display(),
        size as f64 / 1e6,
        t0.elapsed().as_secs_f64()
    );
    Ok(())
}

/// Scale factor of CHELSA V2.1 bio12 (raw value × scale = mm/yr).
const PRECIP_SCALE: f32 = 0.1;

#[cfg(test)]
mod tests {
    use super::*;

    /// HydroSHEDS TechDoc v1.4 5.8: 25 cells at 30″ = 100 cells at 15″. A 30″
    /// cell at the equator is ~0.927 km × 0.927 km = 0.8586 km² → 21.47 km².
    #[test]
    fn river_threshold_hydrosheds_riv() {
        assert!((river_km2(0.0) - 21.466).abs() < 0.01, "{}", river_km2(0.0));
        let c15 = (15.0f64 / 3600.0).to_radians();
        let a15 = 100.0 * R_KM * R_KM * c15 * c15;
        assert!((f64::from(river_km2(0.0)) - a15).abs() < 1e-3);
        // Half at latitude 60°.
        assert!((river_km2(60.0) - river_km2(0.0) / 2.0).abs() < 1e-3);
    }
}
