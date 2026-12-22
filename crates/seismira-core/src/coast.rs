//! High-resolution land polygons (`.scoast`; land polygons derived from the
//! OpenStreetMap coastline, ODbL; produced by `seismira-data coast`).
//!
//! The Natural Earth 1:10m coast is coarse at close range (docs/arayuz.md
//! Section 8); this file is drawn instead of it when zoomed in. The data is not
//! loaded into memory as a whole: the Web Mercator unit square is divided into
//! 2^z × 2^z tiles at each level, and only the visible tiles are read and
//! triangulated.
//!
//! Format (little-endian):
//! ```text
//! "SCST"  u32 version  u32 level count
//! per level: u32 z, u32 tile count, u64 index position
//! index (sorted by key): u32 key (ty · 2^z + tx), u32 length,
//!        u64 position; if the length is 0 the tile is entirely land
//! tile data: a single zstd frame; decompressed: varint polygon count, per
//!        polygon varint ring count (the first is the outer ring, the rest
//!        are holes), per ring varint vertex count and the vertices: zigzag
//!        varint differences of the tile-local u16 coordinates (0..=65535
//!        from one edge of the tile to the other)
//! ```
//! A tile not in the index is sea.

use std::io::{self, Read, Write};

const MAGIC: &[u8; 4] = b"SCST";
pub const VERSION: u32 = 1;

/// Upper limit of the tile-local coordinate (opposite edge of the tile).
pub const QMAX: u16 = u16::MAX;

/// A tile-local ring (the closing vertex is not repeated).
pub type Ring = Vec<[u16; 2]>;
/// A polygon: the first ring is the outer boundary, the rest are holes.
pub type Polygon = Vec<Ring>;

/// State of a tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile<'a> {
    Sea,
    Land,
    /// Compressed tile data.
    Mixed(&'a [u8]),
}

/// Content of a tile during production.
#[derive(Clone, Debug, PartialEq)]
pub enum TileData {
    Land,
    Mixed(Vec<Polygon>),
}

/// Location of a level in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LevelInfo {
    pub z: u32,
    count: u32,
    index: u64,
}

/// File opened for reading (on top of a memory-mapped byte array).
pub struct CoastFile<B> {
    bytes: B,
    levels: Vec<LevelInfo>,
}

/// Triangle mesh ready to upload to the GPU (Web Mercator unit square).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    pub vertices: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

fn u32_at(b: &[u8], at: usize) -> io::Result<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
        .ok_or_else(|| bad("dosya kısa"))
}

fn u64_at(b: &[u8], at: usize) -> io::Result<u64> {
    b.get(at..at + 8)
        .map(|s| u64::from_le_bytes(s.try_into().unwrap()))
        .ok_or_else(|| bad("dosya kısa"))
}

const ENTRY: usize = 16;

impl<B: AsRef<[u8]>> CoastFile<B> {
    pub fn open(bytes: B) -> io::Result<Self> {
        let b = bytes.as_ref();
        if b.get(0..4) != Some(MAGIC.as_slice()) {
            return Err(bad("SCST dosyası değil"));
        }
        let version = u32_at(b, 4)?;
        if version != VERSION {
            return Err(bad(&format!("desteklenmeyen sürüm {version}")));
        }
        let n = u32_at(b, 8)? as usize;
        let mut levels = Vec::with_capacity(n);
        for i in 0..n {
            let at = 12 + i * 16;
            let level = LevelInfo {
                z: u32_at(b, at)?,
                count: u32_at(b, at + 4)?,
                index: u64_at(b, at + 8)?,
            };
            if level.z > 15 {
                return Err(bad("karo düzeyi çok büyük"));
            }
            let end = level.index as usize + level.count as usize * ENTRY;
            if end > b.len() {
                return Err(bad("dizin dosyanın dışında"));
            }
            levels.push(level);
        }
        Ok(Self { bytes, levels })
    }

    pub fn levels(&self) -> &[LevelInfo] {
        &self.levels
    }

    /// Tile (tx, ty) at `level`. A coordinate outside the tiles is sea.
    pub fn tile(&self, level: usize, tx: u32, ty: u32) -> Tile<'_> {
        let Some(l) = self.levels.get(level) else {
            return Tile::Sea;
        };
        let n = 1u32 << l.z;
        if tx >= n || ty >= n {
            return Tile::Sea;
        }
        let key = ty * n + tx;
        let b = self.bytes.as_ref();
        let index = &b[l.index as usize..l.index as usize + l.count as usize * ENTRY];
        let (entries, _) = index.as_chunks::<ENTRY>();
        let Ok(i) =
            entries.binary_search_by_key(&key, |e| u32::from_le_bytes(e[0..4].try_into().unwrap()))
        else {
            return Tile::Sea;
        };
        let e = &entries[i];
        let len = u32::from_le_bytes(e[4..8].try_into().unwrap()) as usize;
        if len == 0 {
            return Tile::Land;
        }
        let at = u64::from_le_bytes(e[8..16].try_into().unwrap()) as usize;
        match b.get(at..at + len) {
            Some(s) => Tile::Mixed(s),
            None => Tile::Sea,
        }
    }

    /// Decodes and triangulates the tile (`None`: sea).
    pub fn mesh(&self, level: usize, tx: u32, ty: u32) -> io::Result<Option<Mesh>> {
        let z = match self.levels.get(level) {
            Some(l) => l.z,
            None => return Ok(None),
        };
        match self.tile(level, tx, ty) {
            Tile::Sea => Ok(None),
            Tile::Land => Ok(Some(triangulate(
                &[vec![vec![[0, 0], [QMAX, 0], [QMAX, QMAX], [0, QMAX]]]],
                z,
                tx,
                ty,
            ))),
            Tile::Mixed(packed) => {
                let mut raw = Vec::new();
                ruzstd::decoding::StreamingDecoder::new(packed)
                    .map_err(|e| bad(&format!("zstd: {e}")))?
                    .read_to_end(&mut raw)?;
                let polys = decode_tile(&raw)?;
                Ok(Some(triangulate(&polys, z, tx, ty)))
            }
        }
    }
}

/// Converts a tile-local coordinate to the unit square. The shared edge of
/// neighbouring tiles (`QMAX` in this one, 0 in the next) maps to the same f32
/// value: no seam.
fn to_unit(q: u16, t: u32, n: f64) -> f32 {
    ((f64::from(t) + f64::from(q) / f64::from(QMAX)) / n) as f32
}

/// Turns polygons (tile-local coordinates) into a triangle mesh in the unit
/// square.
pub fn triangulate(polys: &[Polygon], z: u32, tx: u32, ty: u32) -> Mesh {
    let n = f64::from(1u32 << z);
    let mut mesh = Mesh::default();
    let mut earcut = earcut::Earcut::new();
    let mut flat: Vec<[f64; 2]> = Vec::new();
    let mut holes: Vec<u32> = Vec::new();
    let mut tris: Vec<u32> = Vec::new();
    for poly in polys {
        flat.clear();
        holes.clear();
        for (i, ring) in poly.iter().enumerate() {
            if i > 0 {
                holes.push(flat.len() as u32);
            }
            flat.extend(ring.iter().map(|p| [f64::from(p[0]), f64::from(p[1])]));
        }
        if flat.len() < 3 {
            continue;
        }
        earcut.earcut(flat.iter().copied(), &holes, &mut tris);
        let base = mesh.vertices.len() as u32;
        let rings = poly.iter().flatten();
        mesh.vertices
            .extend(rings.map(|p| [to_unit(p[0], tx, n), to_unit(p[1], ty, n)]));
        mesh.indices.extend(tris.iter().map(|&i| base + i));
    }
    mesh
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn get_varint(b: &[u8], at: &mut usize) -> io::Result<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *b.get(*at).ok_or_else(|| bad("karo verisi kısa"))?;
        *at += 1;
        v |= u64::from(byte & 0x7F) << shift;
        if byte < 0x80 {
            return Ok(v);
        }
    }
    Err(bad("varint çok uzun"))
}

fn zigzag(d: i32) -> u64 {
    u64::from(((d << 1) ^ (d >> 31)) as u32)
}

fn unzigzag(v: u64) -> io::Result<i32> {
    let v = u32::try_from(v).map_err(|_| bad("fark çok büyük"))?;
    Ok(((v >> 1) as i32) ^ -((v & 1) as i32))
}

/// Encodes tile data (before compression).
pub fn encode_tile(polys: &[Polygon]) -> Vec<u8> {
    let mut out = Vec::new();
    put_varint(&mut out, polys.len() as u64);
    for poly in polys {
        put_varint(&mut out, poly.len() as u64);
        for ring in poly {
            put_varint(&mut out, ring.len() as u64);
            let mut prev = [0i32; 2];
            for p in ring {
                for k in 0..2 {
                    let v = i32::from(p[k]);
                    put_varint(&mut out, zigzag(v - prev[k]));
                    prev[k] = v;
                }
            }
        }
    }
    out
}

/// Inverse of [`encode_tile`].
pub fn decode_tile(b: &[u8]) -> io::Result<Vec<Polygon>> {
    let mut at = 0;
    let n = get_varint(b, &mut at)? as usize;
    // Capacity is not reserved from the count in the file (a corrupt file must
    // not exhaust memory).
    let mut polys = Vec::new();
    for _ in 0..n {
        let rings = get_varint(b, &mut at)? as usize;
        let mut poly = Vec::new();
        for _ in 0..rings {
            let m = get_varint(b, &mut at)? as usize;
            let mut ring = Vec::new();
            let mut prev = [0i32; 2];
            for _ in 0..m {
                let mut p = [0u16; 2];
                for k in 0..2 {
                    prev[k] += unzigzag(get_varint(b, &mut at)?)?;
                    p[k] = u16::try_from(prev[k]).map_err(|_| bad("koordinat karo dışında"))?;
                }
                ring.push(p);
            }
            poly.push(ring);
        }
        polys.push(poly);
    }
    if at != b.len() {
        return Err(bad("karo verisinin sonunda fazlalık"));
    }
    Ok(polys)
}

/// A level: z and the tiles (key ty · 2^z + tx → content).
pub struct LevelData {
    pub z: u32,
    pub tiles: std::collections::BTreeMap<u32, TileData>,
}

/// Writes the file. `compress` compresses tile data into a zstd frame (there is
/// no encoder in the core). To compress tiles in parallel for a large file:
/// [`write_packed`].
pub fn write(
    levels: &[LevelData],
    compress: impl Fn(&[u8]) -> io::Result<Vec<u8>>,
    w: &mut impl Write,
) -> io::Result<()> {
    let packed: Vec<PackedLevel> = levels
        .iter()
        .map(|l| {
            let tiles = l
                .tiles
                .iter()
                .map(|(&k, t)| {
                    Ok((
                        k,
                        match t {
                            TileData::Land => None,
                            TileData::Mixed(p) => Some(compress(&encode_tile(p))?),
                        },
                    ))
                })
                .collect::<io::Result<_>>()?;
            Ok((l.z, tiles))
        })
        .collect::<io::Result<_>>()?;
    write_packed(&packed, w)
}

/// A compressed level: z and a list of (key, data); if the data is `None` the
/// tile is entirely land.
pub type PackedLevel = (u32, Vec<(u32, Option<Vec<u8>>)>);

/// Writes with compressed tiles: (z, [(key, data)]) per level; if the data is
/// `None` the tile is entirely land. The keys must be in increasing order.
pub fn write_packed(levels: &[PackedLevel], w: &mut impl Write) -> io::Result<()> {
    let header = 12 + levels.len() * 16;
    let index_bytes: usize = levels.iter().map(|(_, t)| t.len() * ENTRY).sum();
    let mut index_at = header as u64;
    let mut data_at = (header + index_bytes) as u64;
    w.write_all(MAGIC)?;
    w.write_all(&VERSION.to_le_bytes())?;
    w.write_all(&(levels.len() as u32).to_le_bytes())?;
    for (z, tiles) in levels {
        if *z > 15 {
            return Err(bad("karo düzeyi çok büyük"));
        }
        if !tiles.windows(2).all(|p| p[0].0 < p[1].0) {
            return Err(bad("karo anahtarları sıralı değil"));
        }
        w.write_all(&z.to_le_bytes())?;
        w.write_all(&(tiles.len() as u32).to_le_bytes())?;
        w.write_all(&index_at.to_le_bytes())?;
        index_at += (tiles.len() * ENTRY) as u64;
    }
    for (_, tiles) in levels {
        for (key, data) in tiles {
            let len = data.as_ref().map_or(0, Vec::len);
            if data.is_some() && len == 0 {
                return Err(bad("boş karo verisi"));
            }
            w.write_all(&key.to_le_bytes())?;
            w.write_all(
                &u32::try_from(len)
                    .map_err(|_| bad("karo çok büyük"))?
                    .to_le_bytes(),
            )?;
            w.write_all(&data_at.to_le_bytes())?;
            data_at += len as u64;
        }
    }
    for (_, tiles) in levels {
        for (_, data) in tiles {
            if let Some(d) = data {
                w.write_all(d)?;
            }
        }
    }
    Ok(())
}

/// Visible tiles: tiles intersecting [x0, x1) × [y0, y1) in the unit square (x
/// is wrapped with 2^z for horizontal repetition; y outside the square is
/// dropped). A tile is returned once even if it falls in several copies of the
/// world.
pub fn tiles_in(z: u32, x0: f64, x1: f64, y0: f64, y1: f64) -> Vec<(u32, u32)> {
    let n = 1i64 << z;
    let nf = n as f64;
    let ty0 = ((y0 * nf).floor() as i64).max(0);
    let ty1 = ((y1 * nf).ceil() as i64).min(n);
    let tx0 = (x0 * nf).floor() as i64;
    let tx1 = ((x1 * nf).ceil() as i64).min(tx0 + n);
    let mut out = Vec::new();
    for ty in ty0..ty1 {
        for tx in tx0..tx1 {
            out.push((tx.rem_euclid(n) as u32, ty as u32));
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn sample() -> Vec<Polygon> {
        vec![
            vec![
                vec![[0, 0], [QMAX, 0], [QMAX, 40_000], [0, 40_000]],
                vec![[100, 100], [200, 100], [150, 300]],
            ],
            vec![vec![[60_000, 60_000], [65_000, 61_000], [62_000, 65_535]]],
        ]
    }

    #[test]
    fn tile_encoding_round_trip() {
        let p = sample();
        assert_eq!(decode_tile(&encode_tile(&p)).unwrap(), p);
        assert_eq!(
            decode_tile(&encode_tile(&[])).unwrap(),
            Vec::<Polygon>::new()
        );
        // Excess and short data are rejected.
        let mut b = encode_tile(&p);
        b.push(0);
        assert!(decode_tile(&b).is_err());
        let b = encode_tile(&p);
        assert!(decode_tile(&b[..b.len() - 1]).is_err());
    }

    #[test]
    fn zigzag_round_trip() {
        for d in [0, 1, -1, 65_535, -65_535, 12_345, -54_321] {
            assert_eq!(unzigzag(zigzag(d)).unwrap(), d);
        }
    }

    /// A plain copy instead of compressed "zstd": the reading side decodes
    /// zstd, so the test produces a raw zstd frame (raw block).
    fn raw_zstd(data: &[u8]) -> io::Result<Vec<u8>> {
        // Frame header: magic number, FHD = 0x20 (single segment, 1-byte
        // content size) only for < 256 bytes; for the general case FHD = 0xA0
        // (single segment, 4-byte content size).
        let mut out = vec![0x28, 0xB5, 0x2F, 0xFD, 0xA0];
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        // A single raw block (last block flag 1, type 0); size < 128 KiB.
        assert!(data.len() < 1 << 17);
        let h = ((data.len() as u32) << 3) | 1;
        out.extend_from_slice(&h.to_le_bytes()[..3]);
        out.extend_from_slice(data);
        Ok(out)
    }

    #[test]
    fn file_round_trip_and_triangulation() {
        let mut tiles = BTreeMap::new();
        tiles.insert(4 + 2, TileData::Mixed(sample())); // z=2: ty·4 + tx; tx=2, ty=1
        tiles.insert(3 * 4, TileData::Land); // tx=0, ty=3
        let levels = [
            LevelData { z: 2, tiles },
            LevelData {
                z: 3,
                tiles: BTreeMap::new(),
            },
        ];
        let mut buf = Vec::new();
        write(&levels, raw_zstd, &mut buf).unwrap();
        let f = CoastFile::open(buf).unwrap();
        assert_eq!(f.levels().len(), 2);
        assert_eq!(f.levels()[0].z, 2);
        assert_eq!(f.tile(0, 0, 3), Tile::Land);
        assert_eq!(f.tile(0, 1, 1), Tile::Sea);
        assert_eq!(f.tile(0, 9, 1), Tile::Sea);
        assert_eq!(f.tile(1, 0, 0), Tile::Sea);
        assert_eq!(f.tile(5, 0, 0), Tile::Sea);
        assert!(matches!(f.tile(0, 2, 1), Tile::Mixed(_)));

        // Entirely land tile: two triangles, the corners of the tile.
        let land = f.mesh(0, 0, 3).unwrap().unwrap();
        assert_eq!(land.indices.len(), 6);
        assert!(land.vertices.contains(&[0.0, 0.75]));
        assert!(land.vertices.contains(&[0.25, 1.0]));

        // Mixed tile: rectangle with a hole + triangle. The area is preserved.
        let m = f.mesh(0, 2, 1).unwrap().unwrap();
        let area: f64 = m
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| m.vertices[i as usize].map(f64::from));
                ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs() / 2.0
            })
            .sum();
        let q = 1.0 / f64::from(QMAX) / 4.0; // tile-local unit → unit square
        let rect = f64::from(QMAX) * 40_000.0;
        let hole = 100.0 * 200.0 / 2.0;
        let tri = (5_000.0f64 * 5_535.0 - 1_000.0 * 2_000.0).abs() / 2.0;
        let want = (rect - hole + tri) * q * q;
        assert!((area - want).abs() < want * 1e-4, "{area} ≠ {want}");
        assert!(m.vertices.iter().all(|v| (0.5..=0.75).contains(&v[0])));
        assert!(m.vertices.iter().all(|v| (0.25..=0.5).contains(&v[1])));
        assert!(f.mesh(0, 1, 1).unwrap().is_none());
    }

    #[test]
    fn shared_edge_of_neighbouring_tiles_matches() {
        // No seam: right edge of tile 3 = left edge of tile 4.
        assert_eq!(to_unit(QMAX, 3, 1024.0), to_unit(0, 4, 1024.0));
        assert_eq!(to_unit(QMAX, 1023, 1024.0), 1.0);
    }

    #[test]
    fn corrupt_header_is_rejected() {
        assert!(CoastFile::open(b"XXXX".to_vec()).is_err());
        let mut b = Vec::new();
        write_packed(&[(4, vec![(5, None)])], &mut b).unwrap();
        assert!(CoastFile::open(b[..b.len() - 1].to_vec()).is_err());
        assert!(write_packed(&[(4, vec![(5, None), (5, None)])], &mut Vec::new()).is_err());
        assert!(write_packed(&[(16, vec![])], &mut Vec::new()).is_err());
    }

    #[test]
    fn visible_tiles() {
        assert_eq!(tiles_in(1, 0.1, 0.4, 0.1, 0.6), vec![(0, 0), (0, 1)]);
        // Horizontal repetition: 0.9 … 1.1 → tile 1 and (wrapped) tile 0.
        assert_eq!(tiles_in(1, 0.9, 1.1, 0.0, 0.4), vec![(0, 0), (1, 0)]);
        // Above/below the square is dropped; a very wide range does not repeat
        // tiles.
        assert_eq!(tiles_in(1, -3.0, 3.0, -1.0, 0.2).len(), 2);
    }
}
