//! Critical facilities (README, "Important"): hospital, bridge / viaduct, dam,
//! substation, natural gas pipeline, and the estimated ground motion at each.
//!
//! Data: OpenStreetMap (© OpenStreetMap contributors, ODbL 1.0), a SEPARATE
//! file (`data/infra/infra.sinf`; ODbL data is not combined with other data in
//! one database, CLAUDE.md Section 12) inside the main data package (user
//! decision 2026-11-27). Production: `scripts/gen_infra.py` → `seismira-data
//! infra`.
//!
//! Format (`.sinf`, little-endian): "SINF", version u32, tile size (degrees)
//! f32; then an index for the 360/size × 180/size tiles (offset u64, compressed
//! length u32, uncompressed length u32; row by row, from the north, from the
//! west); then the tile bodies compressed with zstd. Body: count u32; per
//! facility: kind u8, longitude f32, latitude f32, attribute u16, name length
//! u8, name (UTF-8), vertex count u16, vertices (longitude f32, latitude f32).
//! A facility belongs to the tile of its first vertex / position; lines are
//! pieces of ≤ 50 km, and the query area is expanded accordingly
//! ([`LINE_MARGIN_DEG`]).

use crate::shaking::Scenario;
use crate::site::Site;
use std::io::{self, Write};

const MAGIC: &[u8; 4] = b"SINF";
const VERSION: u32 = 1;
/// Query margin for the longest line piece (≤ 50 km) (degrees).
pub const LINE_MARGIN_DEG: f64 = 0.6;

/// Facility kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Hospital = 0,
    Bridge = 1,
    Viaduct = 2,
    Dam = 3,
    Substation = 4,
    GasPipeline = 5,
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Kind::Hospital,
        Kind::Bridge,
        Kind::Viaduct,
        Kind::Dam,
        Kind::Substation,
        Kind::GasPipeline,
    ];

    /// Name in the intermediate TSV (`scripts/gen_infra.py`).
    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "hospital" => Kind::Hospital,
            "bridge" => Kind::Bridge,
            "viaduct" => Kind::Viaduct,
            "dam" => Kind::Dam,
            "substation" => Kind::Substation,
            "gas" => Kind::GasPipeline,
            _ => return None,
        })
    }

    /// Short code (export; not interface text).
    pub fn code(self) -> &'static str {
        match self {
            Kind::Hospital => "hospital",
            Kind::Bridge => "bridge",
            Kind::Viaduct => "viaduct",
            Kind::Dam => "dam",
            Kind::Substation => "substation",
            Kind::GasPipeline => "gas",
        }
    }

    fn from_u8(v: u8) -> Option<Kind> {
        Kind::ALL.get(usize::from(v)).copied()
    }
}

/// A facility.
#[derive(Clone, Debug, PartialEq)]
pub struct Facility {
    pub kind: Kind,
    /// Representative point (longitude, latitude): centre of the bounding box
    /// for an area / line, middle node for a bridge, first vertex for a
    /// pipeline piece.
    pub lonlat: (f64, f64),
    /// Bridge / viaduct: length (m); substation: highest voltage (kV);
    /// others: 0.
    pub attr: u16,
    pub name: String,
    /// Vertices of a pipeline piece; empty for point facilities.
    pub line: Vec<(f32, f32)>,
}

/// Tile index record.
#[derive(Clone, Copy, Debug, Default)]
struct Entry {
    offset: u64,
    len: u32,
    raw_len: u32,
}

/// An `.sinf` file in memory or memory-mapped; only the requested tiles are
/// decompressed (CLAUDE.md Section 11).
pub struct InfraFile<B> {
    bytes: B,
    tile_deg: f64,
    cols: usize,
    rows: usize,
    index: Vec<Entry>,
}

impl<B: AsRef<[u8]>> InfraFile<B> {
    pub fn open(bytes: B) -> io::Result<Self> {
        let b = bytes.as_ref();
        if b.len() < 12 || &b[..4] != MAGIC {
            return Err(bad("SINF dosyası değil"));
        }
        let version = u32::from_le_bytes(b[4..8].try_into().unwrap_or_default());
        if version != VERSION {
            return Err(bad("desteklenmeyen SINF sürümü"));
        }
        let tile_deg = f64::from(f32::from_le_bytes(b[8..12].try_into().unwrap_or_default()));
        if !(tile_deg > 0.0 && (360.0 / tile_deg).fract() == 0.0) {
            return Err(bad("döşeme boyu geçersiz"));
        }
        let cols = (360.0 / tile_deg) as usize;
        let rows = (180.0 / tile_deg) as usize;
        let mut index = Vec::with_capacity(cols * rows);
        let mut p = 12;
        for _ in 0..cols * rows {
            let e = b.get(p..p + 16).ok_or_else(|| bad("dizin kesik"))?;
            index.push(Entry {
                offset: u64::from_le_bytes(e[..8].try_into().unwrap_or_default()),
                len: u32::from_le_bytes(e[8..12].try_into().unwrap_or_default()),
                raw_len: u32::from_le_bytes(e[12..16].try_into().unwrap_or_default()),
            });
            p += 16;
        }
        Ok(Self {
            bytes,
            tile_deg,
            cols,
            rows,
            index,
        })
    }

    /// Number of tiles, for estimating the total number of facilities
    /// (information).
    pub fn tile_count(&self) -> usize {
        self.index.iter().filter(|e| e.len > 0).count()
    }

    fn tile(&self, col: usize, row: usize) -> io::Result<Vec<Facility>> {
        let e = self.index[row * self.cols + col];
        if e.len == 0 {
            return Ok(Vec::new());
        }
        let b = self.bytes.as_ref();
        let src = b
            .get(e.offset as usize..e.offset as usize + e.len as usize)
            .ok_or_else(|| bad("döşeme dosya dışında"))?;
        let raw = crate::raster::decompress(src, e.raw_len as usize)?;
        parse_tile(&raw)
    }

    /// Facilities in the box (west, south, east, north; degrees). West > east
    /// means a box crossing the 180° meridian. For line pieces the box is read
    /// expanded by [`LINE_MARGIN_DEG`]; the point facilities returned are
    /// inside the box, the lines are those with at least one vertex inside.
    pub fn query(&self, west: f64, south: f64, east: f64, north: f64) -> io::Result<Vec<Facility>> {
        let ranges: Vec<(f64, f64)> = if west <= east {
            vec![(west, east)]
        } else {
            vec![(west, 180.0), (-180.0, east)]
        };
        let m = LINE_MARGIN_DEG;
        let row_of = |lat: f64| {
            (((90.0 - lat) / self.tile_deg).floor().max(0.0) as usize).min(self.rows - 1)
        };
        let col_of = |lon: f64| {
            (((lon + 180.0) / self.tile_deg).floor().max(0.0) as usize).min(self.cols - 1)
        };
        let inside = |p: (f64, f64)| {
            p.1 >= south && p.1 <= north && ranges.iter().any(|&(w, e)| p.0 >= w && p.0 <= e)
        };
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for &(w, e) in &ranges {
            for row in row_of(north + m)..=row_of(south - m) {
                for col in col_of(w - m)..=col_of(e + m) {
                    if !seen.insert((col, row)) {
                        continue;
                    }
                    for f in self.tile(col, row)? {
                        let keep = if f.line.is_empty() {
                            inside(f.lonlat)
                        } else {
                            f.line
                                .iter()
                                .any(|&(x, y)| inside((f64::from(x), f64::from(y))))
                        };
                        if keep {
                            out.push(f);
                        }
                    }
                }
            }
        }
        Ok(out)
    }
}

fn parse_tile(b: &[u8]) -> io::Result<Vec<Facility>> {
    let mut p = 0usize;
    let mut take = |n: usize| -> io::Result<&[u8]> {
        let s = b.get(p..p + n).ok_or_else(|| bad("döşeme kesik"))?;
        p += n;
        Ok(s)
    };
    let n = u32::from_le_bytes(take(4)?.try_into().unwrap_or_default()) as usize;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let kind = Kind::from_u8(take(1)?[0]).ok_or_else(|| bad("tesis türü"))?;
        let f32_ = |s: &[u8]| f32::from_le_bytes(s.try_into().unwrap_or_default());
        let lon = f32_(take(4)?);
        let lat = f32_(take(4)?);
        let attr = u16::from_le_bytes(take(2)?.try_into().unwrap_or_default());
        let nl = usize::from(take(1)?[0]);
        let name = String::from_utf8_lossy(take(nl)?).into_owned();
        let nv = usize::from(u16::from_le_bytes(take(2)?.try_into().unwrap_or_default()));
        let mut line = Vec::with_capacity(nv);
        for _ in 0..nv {
            let x = f32_(take(4)?);
            let y = f32_(take(4)?);
            line.push((x, y));
        }
        out.push(Facility {
            kind,
            lonlat: (f64::from(lon), f64::from(lat)),
            attr,
            name,
            line,
        });
    }
    Ok(out)
}

/// Writes the file. `compress`: function that compresses a tile body with zstd
/// (the data tool uses a high level, the tests use ruzstd). The name is cut at
/// 255 bytes and the vertex count at 65,535.
pub fn write(
    facilities: &[Facility],
    tile_deg: f64,
    compress: impl Fn(&[u8]) -> io::Result<Vec<u8>>,
    w: &mut impl Write,
) -> io::Result<()> {
    let cols = (360.0 / tile_deg) as usize;
    let rows = (180.0 / tile_deg) as usize;
    let mut tiles: Vec<Vec<&Facility>> = vec![Vec::new(); cols * rows];
    for f in facilities {
        let (lon, lat) = f.lonlat;
        let col = (((lon + 180.0) / tile_deg).floor().max(0.0) as usize).min(cols - 1);
        let row = (((90.0 - lat) / tile_deg).floor().max(0.0) as usize).min(rows - 1);
        tiles[row * cols + col].push(f);
    }
    let mut bodies = Vec::with_capacity(tiles.len());
    for t in &tiles {
        if t.is_empty() {
            bodies.push((Vec::new(), 0u32));
            continue;
        }
        let mut raw = Vec::new();
        raw.extend_from_slice(&(t.len() as u32).to_le_bytes());
        for f in t {
            raw.push(f.kind as u8);
            raw.extend_from_slice(&(f.lonlat.0 as f32).to_le_bytes());
            raw.extend_from_slice(&(f.lonlat.1 as f32).to_le_bytes());
            raw.extend_from_slice(&f.attr.to_le_bytes());
            let mut name = f.name.as_bytes();
            if name.len() > 255 {
                let mut cut = 255;
                while !f.name.is_char_boundary(cut) {
                    cut -= 1;
                }
                name = &name[..cut];
            }
            raw.push(name.len() as u8);
            raw.extend_from_slice(name);
            let nv = f.line.len().min(usize::from(u16::MAX));
            raw.extend_from_slice(&(nv as u16).to_le_bytes());
            for &(x, y) in &f.line[..nv] {
                raw.extend_from_slice(&x.to_le_bytes());
                raw.extend_from_slice(&y.to_le_bytes());
            }
        }
        let raw_len = raw.len() as u32;
        bodies.push((compress(&raw)?, raw_len));
    }
    w.write_all(MAGIC)?;
    w.write_all(&VERSION.to_le_bytes())?;
    w.write_all(&(tile_deg as f32).to_le_bytes())?;
    let mut offset = (12 + 16 * tiles.len()) as u64;
    for (body, raw_len) in &bodies {
        w.write_all(&offset.to_le_bytes())?;
        w.write_all(&(body.len() as u32).to_le_bytes())?;
        w.write_all(&raw_len.to_le_bytes())?;
        offset += body.len() as u64;
    }
    for (body, _) in &bodies {
        w.write_all(body)?;
    }
    Ok(())
}

/// Estimated ground motion at a facility.
#[derive(Clone, Debug, PartialEq)]
pub struct Assessed {
    /// Index of the facility in the query result.
    pub index: usize,
    /// Evaluated point (for a pipeline, the vertex that shakes most).
    pub at: (f64, f64),
    pub rrup: f64,
    /// Median PGA (g) and PGV (cm/s), RotD50.
    pub pga_g: f64,
    pub pgv: f64,
    /// JMA instrumental intensity and MMI (median).
    pub jma: f64,
    pub mmi: f64,
    /// Vs30 (used in the computation, clamped to the model).
    pub vs30: f64,
    /// First S arrival (s); the marker appears on the map at that moment.
    pub t_s: Option<f64>,
}

/// Estimate at the facilities: the representative point for point facilities,
/// all vertices for a pipeline (the vertex with the highest PGV is reported).
/// Facilities outside the model (distance, setting) are skipped. If
/// neighbouring pieces of the same line shake most at their shared vertex, a
/// single record with the same name and point is kept (2026-11-27, duplicate
/// CSV rows). `site`: ground (in the application user Vs30 → map → reference).
/// Parallel (rayon).
pub fn assess(
    sc: &Scenario,
    facilities: &[Facility],
    site: impl Fn((f64, f64)) -> Site + Sync,
) -> Vec<Assessed> {
    use rayon::prelude::*;
    let mut seen = std::collections::HashSet::new();
    facilities
        .par_iter()
        .enumerate()
        .filter_map(|(index, f)| {
            let pts: Vec<(f64, f64)> = if f.line.is_empty() {
                vec![f.lonlat]
            } else {
                f.line
                    .iter()
                    .map(|&(x, y)| (f64::from(x), f64::from(y)))
                    .collect()
            };
            pts.into_iter()
                .filter_map(|p| {
                    let r = sc.site(p, || site(p));
                    let m = r.motion?;
                    Some(Assessed {
                        index,
                        at: p,
                        rrup: r.dist.rrup,
                        pga_g: m.pga.median(),
                        pgv: m.pgv.median(),
                        jma: m.jma,
                        mmi: m.mmi,
                        vs30: r.vs30_used,
                        t_s: r.t_s,
                    })
                })
                .max_by(|a, b| a.pgv.total_cmp(&b.pgv))
        })
        .collect::<Vec<_>>()
        .into_iter()
        .filter(|a| {
            let f = &facilities[a.index];
            f.line.is_empty() || seen.insert((f.name.clone(), a.at.0.to_bits(), a.at.1.to_bits()))
        })
        .collect()
}

/// Facility query box of the earthquake (west, south, east, north): bounding
/// box of the model's distance limit curve
/// ([`crate::rupture::Rupture::rrup_contour`]). West > east if it crosses the
/// 180° meridian.
pub fn query_box(sc: &Scenario, max_rrup_km: f64) -> (f64, f64, f64, f64) {
    let pts = sc.fault.rrup_contour(max_rrup_km, 144);
    let lon0 = sc.quake.epicenter.0;
    // Longitudes are unwrapped relative to the epicentre (meridian crossing).
    let rel = |x: f64| (x - lon0 + 540.0).rem_euclid(360.0) - 180.0;
    let (mut w, mut e, mut s, mut n) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for &(x, y) in &pts {
        let dx = rel(x);
        w = w.min(dx);
        e = e.max(dx);
        s = s.min(y);
        n = n.max(y);
    }
    let wrap = |x: f64| (x + 540.0).rem_euclid(360.0) - 180.0;
    (wrap(lon0 + w), s.max(-90.0), wrap(lon0 + e), n.min(90.0))
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zstd(b: &[u8]) -> io::Result<Vec<u8>> {
        Ok(ruzstd::encoding::compress_to_vec(
            b,
            ruzstd::encoding::CompressionLevel::Fastest,
        ))
    }

    fn sample() -> Vec<Facility> {
        let f = |kind, lon, lat, attr, name: &str| Facility {
            kind,
            lonlat: (lon, lat),
            attr,
            name: name.into(),
            line: Vec::new(),
        };
        vec![
            f(Kind::Hospital, 36.16, 36.20, 0, "Antakya Devlet Hastanesi"),
            f(Kind::Bridge, 37.10, 37.30, 120, "O-52"),
            f(Kind::Substation, 179.9, -17.0, 132, ""),
            f(Kind::Dam, -179.9, -17.1, 0, "Baraj"),
            Facility {
                kind: Kind::GasPipeline,
                lonlat: (35.95, 37.0),
                attr: 0,
                name: "BOTAŞ".into(),
                line: vec![(35.95, 37.0), (36.05, 37.0), (36.3, 37.05)],
            },
        ]
    }

    /// Write and read; box query; 180° meridian; a line piece that starts
    /// outside the box is still found through its vertex inside.
    #[test]
    fn write_read_query() {
        let mut buf = Vec::new();
        write(&sample(), 10.0, zstd, &mut buf).unwrap();
        let file = InfraFile::open(buf).unwrap();
        let all = file.query(-180.0, -90.0, 180.0, 90.0).unwrap();
        assert_eq!(all.len(), 5);
        let tr = file.query(36.0, 36.0, 38.0, 38.0).unwrap();
        let kinds: Vec<Kind> = tr.iter().map(|f| f.kind).collect();
        assert!(kinds.contains(&Kind::Hospital) && kinds.contains(&Kind::Bridge));
        assert!(kinds.contains(&Kind::GasPipeline), "{kinds:?}");
        let h = tr.iter().find(|f| f.kind == Kind::Hospital).unwrap();
        assert_eq!(h.name, "Antakya Devlet Hastanesi");
        assert!((h.lonlat.0 - 36.16).abs() < 1e-5);
        // Box crossing the 180° meridian.
        let fiji = file.query(179.0, -18.0, -179.0, -16.0).unwrap();
        assert_eq!(fiji.len(), 2);
        // Empty region.
        assert!(file.query(0.0, 0.0, 1.0, 1.0).unwrap().is_empty());
    }

    #[test]
    fn corrupt_file() {
        assert!(InfraFile::open(b"XXXX0000".to_vec()).is_err());
    }

    /// Evaluation: a nearer facility is stronger; for a pipeline the vertex
    /// nearest the fault is chosen; beyond 300 km is skipped; the query box
    /// covers the fault.
    #[test]
    fn evaluation() {
        let tt = crate::traveltime::TravelTimes::load(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/traveltime/ak135.ttt"
        )))
        .unwrap();
        let q = crate::quake::Quake::new((36.5, 37.0));
        let sc = Scenario::new(q, &tt);
        let mk = |lon: f64, line: Vec<(f32, f32)>| Facility {
            kind: if line.is_empty() {
                Kind::Hospital
            } else {
                Kind::GasPipeline
            },
            lonlat: (lon, 37.0),
            attr: 0,
            name: String::new(),
            line,
        };
        let fs = vec![
            mk(36.6, vec![]),
            mk(37.5, vec![]),
            mk(42.0, vec![]), // ~490 km
            mk(37.2, vec![(37.2, 37.0), (36.55, 37.0), (37.4, 37.0)]),
            // Neighbouring piece of the same line: the strongest vertex is
            // shared → not counted twice.
            mk(36.55, vec![(36.55, 37.0), (36.0, 37.0)]),
        ];
        let a = assess(&sc, &fs, |_| Site::reference());
        assert_eq!(a.len(), 3, "{a:?}");
        let by = |i: usize| a.iter().find(|x| x.index == i).unwrap();
        assert!(by(0).pga_g > by(1).pga_g && by(0).jma > by(1).jma);
        assert!((by(3).at.0 - 36.55).abs() < 1e-6, "{:?}", by(3).at);
        let (w, s0, e, n) = query_box(&sc, 300.0);
        assert!(
            w < 33.5 && e > 39.5 && s0 < 34.5 && n > 39.5,
            "{w} {s0} {e} {n}"
        );
    }
}
