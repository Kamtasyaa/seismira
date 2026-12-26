//! Road network, post-earthquake road closure and access to hospitals (v0.1.5).
//!
//! Data: OpenStreetMap (© OpenStreetMap contributors, ODbL 1.0), a SEPARATE
//! file (`data/roads/roads.sroad`) inside the main data package (same decision
//! as for critical facilities, docs/veri.md). Production:
//! `scripts/fetch_roads.py` → `scripts/gen_roads.py` → `seismira-data roads`.
//!
//! Closure model (docs/bilim.md 7.11):
//! Source: Hazus Earthquake Model Technical Manual, Hazus 4.2 SP3 (FEMA,
//! October 2020), Section 7.1; the curve values were verified from Tables 7-5,
//! 7-6 and 7-9 (2026-11-30). SimCenter DLML's "Hazus v5.1" copy gives the same
//! values; the 5.1 earthquake manual itself was not seen.
//! - Closed = Hazus "moderate" or worse damage. Rationale: functionality
//!   percentages in Table 7-4 on day 1: with moderate damage a bridge is 30%, a
//!   road 25% and a tunnel 25% usable; with slight damage 70–90%. For access in
//!   the first days moderate damage counts as closed and slight damage as open
//!   (CHOICE).
//! - Bridge (≥ [`MIN_BRIDGE_M`]): Hazus HWB28 ("bridges other than HWB1–HWB27";
//!   the bridge class is unknown in OSM), SA(1.0 s) moderate damage median 1.0
//!   g, β 0.6 (Table 7-6). The K_skew / K_3D corrections are 1 for unknown
//!   geometry.
//! - Tunnel: Hazus HTU1 (bored / drilled tunnel), PGA moderate damage median
//!   0.8 g, β 0.6 (Table 7-9).
//! - Ground failure: the areal coverage c of liquefaction / landslide is the
//!   probability that a point lies on failed ground. A road on a landslide
//!   counts as closed (ASSUMPTION); on liquefied ground it closes with the
//!   probability [`liquefied_p_closed`] of the Hazus settlement. One
//!   independent chance per [`GF_STEP_KM`] of road, in proportion to the
//!   length: P = 1 − Π(1 − p)^(Δs / 1 km), so the result does not depend on how
//!   OSM splits the road. Checked against observed closures (Kumamoto 2026,
//!   Noto 2024; docs/dogrulama.md).
//! - Surface faulting: if the top edge of the rupture is at the surface (ztor ≤
//!   [`SURFACE_ZTOR_KM`], CHOICE; Mw ≥ [`SURFACE_MIN_MW`]), the permanent
//!   displacement on edges crossing the trace = average displacement (Wells &
//!   Coppersmith 1994, Table 2B, log AD = a + b·M), with the Hazus PGD curves:
//!   major road HRD1 (moderate 24 inches), other road HRD2 (moderate 12
//!   inches), β 0.7 (Table 7-5); bridge (moderate = extensive 3.9 inches, β
//!   0.2; Table 7-6); tunnel HTU1 (moderate 12 inches, β 0.5; Table 7-9).
//!   Dispersion √(β² + σ_ln AD²).
//! - Edge: P = 1 − (1 − P_structure)(1 − P_ground)(1 − P_fault).
//!
//! Access: multi-source Dijkstra (time) from the hospitals, first with all
//! roads open, then with edges of P ≥ [`CLOSED_P`] closed. Speed: OSRM car
//! profile (gen_roads.py). One-way roads count as two-way (emergency vehicle).
//!
//! Format (`.sroad`, little-endian): "SROD", version u32, tile size (degrees)
//! f32; then an index for the 360/size × 180/size tiles (offset u64, compressed
//! length u32, uncompressed length u32; row by row, from the north, from the
//! west); then the zstd tile bodies. Body: edge count u32; per edge: class u8,
//! flags u8, speed u8 (km/h), length f32 (m), vertex count (varint), vertices
//! in microdegrees; the first vertex relative to the first vertex of the
//! previous edge (for the first edge of the body, to the north-west corner of
//! the tile), the others relative to the previous one, as zigzag varint
//! differences. An edge belongs to the tile of its first vertex.

use crate::exposure::normal_cdf;
use crate::gmpe::Imt;
use crate::shaking::Scenario;
use crate::site::Site;
use std::collections::{BinaryHeap, HashMap};
use std::io::{self, Write};

const MAGIC: &[u8; 4] = b"SROD";
const VERSION: u32 = 1;
/// Short bridges (culvert, short overpass) are not given structural damage
/// (same as the 20 m filter for critical facilities).
pub const MIN_BRIDGE_M: f32 = 20.0;
/// Length of road with one independent chance of ground failure (km): a 30″
/// ground cell is ~0.9 km.
pub const GF_STEP_KM: f64 = 1.0;
/// Probability counted as closed in the access computation (median damage
/// state).
pub const CLOSED_P: f32 = 0.5;
/// A city / hospital may be at most this far from the nearest road vertex (km).
pub const SNAP_KM: f64 = 5.0;
/// Query margin for the longest possible edge (degrees): gen_roads splits edges
/// at junctions; very long edges (desert roads) may start outside the box and
/// still reach into it.
pub const EDGE_MARGIN_DEG: f64 = 0.5;

/// Hazus 4.2 SP3 Table 7-6, HWB28 moderate damage median, SA(1.0 s) (g) and β.
pub const HWB28_MODERATE_SA10_G: f64 = 1.0;
pub const HWB28_BETA: f64 = 0.6;
/// Hazus 4.2 SP3 Table 7-9, HTU1 moderate damage median, PGA (g) and β.
pub const HTU1_MODERATE_PGA_G: f64 = 0.8;
pub const HTU1_BETA: f64 = 0.6;

/// Rupture reaching the surface: segment top edge at most at this depth (km).
/// CHOICE (not a sourced threshold): the rupture geometry derives the top edge
/// from the hypocentre depth (ztor = depth − ½·width·sin dip); the 2023
/// Kahramanmaraş Mw 7.8 earthquake broke the surface, yet ztor ≈ 1 km in the
/// model. Through a shallow cover of a few km the slip is assumed to reach the
/// surface.
pub const SURFACE_ZTOR_KM: f64 = 2.0;
/// Lower end of the data range of the Wells & Coppersmith (1994) average
/// displacement relation (Table 2B, M 5.6): no surface faulting is computed for
/// smaller earthquakes (no extrapolation).
pub const SURFACE_MIN_MW: f64 = 5.6;
/// Hazus 4.2 SP3 PGD moderate damage medians (m; inches × 0.0254) and β: roads
/// Table 7-5, bridge Table 7-6 (for ground failure only extensive and complete
/// are defined; moderate = extensive 3.9 inches, β 0.2 in the text), tunnel
/// Table 7-9.
pub const HRD_MAJOR_MODERATE_M: f64 = 24.0 * 0.0254;
pub const HRD_URBAN_MODERATE_M: f64 = 12.0 * 0.0254;
pub const HRD_BETA: f64 = 0.7;
pub const HWB_GF_MODERATE_M: f64 = 3.9 * 0.0254;
pub const HWB_GF_BETA: f64 = 0.2;
pub const HTU_GF_MODERATE_M: f64 = 12.0 * 0.0254;
pub const HTU_GF_BETA: f64 = 0.5;

/// Settlement of liquefied ground (m): Hazus 4.2 SP3 Table 4-13, "very high"
/// susceptibility, 12 inches (high 6, moderate 2, low 1, very low 0); uniform
/// between half and twice the value (Section 4.2.2.1.3.2). The highest class is
/// used everywhere (ASSUMPTION, upper estimate): Zhu et al. (2017) gives no
/// Hazus class. Lateral spreading is not included.
pub const LIQ_SETTLEMENT_M: f64 = 12.0 * 0.0254;

/// Wells & Coppersmith (1994) Table 2B, log10 AD (m) = a + b·M, s (log10).
/// Strike-slip: a −6.32, b 0.90, s 0.28 (29 earthquakes, M 5.6–8.1); normal:
/// −4.45, 0.63, 0.33; the reverse fault relation is not significant at the 95%
/// level → "All": −4.80, 0.69, 0.36.
pub fn wc94_average_displacement(fault: crate::quake::FaultType, mw: f64) -> (f64, f64) {
    use crate::quake::FaultType;
    let (a, b, s) = match fault {
        FaultType::StrikeSlip => (-6.32, 0.90, 0.28),
        FaultType::Normal => (-4.45, 0.63, 0.33),
        FaultType::Reverse => (-4.80, 0.69, 0.36),
    };
    (10f64.powf(a + b * mw), s * std::f64::consts::LN_10)
}

/// Hazus moderate damage curve of an edge for permanent ground displacement:
/// (median in m, β).
fn pgd_curve(e: &Edge) -> (f64, f64) {
    if e.is_bridge() && e.length_m >= MIN_BRIDGE_M {
        (HWB_GF_MODERATE_M, HWB_GF_BETA)
    } else if e.is_tunnel() {
        (HTU_GF_MODERATE_M, HTU_GF_BETA)
    } else if matches!(e.class, Class::Motorway | Class::Trunk | Class::Primary) {
        (HRD_MAJOR_MODERATE_M, HRD_BETA)
    } else {
        (HRD_URBAN_MODERATE_M, HRD_BETA)
    }
}

/// Closure probability of an edge on liquefied ground: mean of the Hazus curve
/// over the settlement distribution ([`LIQ_SETTLEMENT_M`]).
pub fn liquefied_p_closed(e: &Edge) -> f64 {
    let (median, beta) = pgd_curve(e);
    let n = 32;
    let sum: f64 = (0..n)
        .map(|k| LIQ_SETTLEMENT_M * (0.5 + 1.5 * (f64::from(k) + 0.5) / f64::from(n)))
        .map(|s| normal_cdf((s / median).ln() / beta))
        .sum();
    sum / f64::from(n)
}

/// Closure probability of an edge crossing the fault trace (Hazus PGD curve,
/// with the median displacement and its dispersion).
pub fn fault_crossing_p_closed(e: &Edge, ad_m: f64, ln_sd: f64) -> f64 {
    let (median, beta) = pgd_curve(e);
    if ad_m <= 0.0 {
        return 0.0;
    }
    normal_cdf((ad_m / median).ln() / (beta * beta + ln_sd * ln_sd).sqrt())
}

/// Do two line segments intersect (in the plane; longitude and latitude suffice
/// for short segments).
fn segments_cross(a: (f64, f64), b: (f64, f64), c: (f64, f64), d: (f64, f64)) -> bool {
    let o = |p: (f64, f64), q: (f64, f64), r: (f64, f64)| {
        (q.0 - p.0) * (r.1 - p.1) - (q.1 - p.1) * (r.0 - p.0)
    };
    let (d1, d2) = (o(c, d, a), o(c, d, b));
    let (d3, d4) = (o(a, b, c), o(a, b, d));
    d1 * d2 < 0.0 && d3 * d4 < 0.0
}

/// Flags.
pub const FLAG_LINK: u8 = 1;
pub const FLAG_BRIDGE: u8 = 2;
pub const FLAG_TUNNEL: u8 = 4;

/// Road class (OSM highway).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Class {
    Motorway = 0,
    Trunk = 1,
    Primary = 2,
    Secondary = 3,
    Tertiary = 4,
    Unclassified = 5,
}

impl Class {
    pub const ALL: [Class; 6] = [
        Class::Motorway,
        Class::Trunk,
        Class::Primary,
        Class::Secondary,
        Class::Tertiary,
        Class::Unclassified,
    ];

    pub fn from_u8(v: u8) -> Option<Class> {
        Class::ALL.get(usize::from(v)).copied()
    }

    /// Short code (for export; not interface text).
    pub fn code(self) -> &'static str {
        match self {
            Class::Motorway => "motorway",
            Class::Trunk => "trunk",
            Class::Primary => "primary",
            Class::Secondary => "secondary",
            Class::Tertiary => "tertiary",
            Class::Unclassified => "unclassified",
        }
    }
}

/// A road edge (the piece of road between two vertices).
#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub class: Class,
    pub flags: u8,
    pub speed_kmh: u8,
    /// Length before simplification (m).
    pub length_m: f32,
    /// Vertices (longitude, latitude; microdegrees). The first and last are the
    /// graph nodes (same microdegrees = same node).
    pub pts: Vec<[i32; 2]>,
}

impl Edge {
    pub fn is_bridge(&self) -> bool {
        self.flags & FLAG_BRIDGE != 0
    }
    pub fn is_tunnel(&self) -> bool {
        self.flags & FLAG_TUNNEL != 0
    }
    /// Traversal time (s).
    pub fn travel_s(&self) -> f64 {
        f64::from(self.length_m) / (f64::from(self.speed_kmh.max(1)) / 3.6)
    }
    pub fn lonlat(p: [i32; 2]) -> (f64, f64) {
        (f64::from(p[0]) * 1e-6, f64::from(p[1]) * 1e-6)
    }
    /// Point at half the length of the polyline.
    pub fn midpoint(&self) -> (f64, f64) {
        let pts: Vec<(f64, f64)> = self.pts.iter().map(|&p| Self::lonlat(p)).collect();
        let seg: Vec<f64> = pts.windows(2).map(|w| approx_km(w[0], w[1])).collect();
        let half = seg.iter().sum::<f64>() / 2.0;
        let mut acc = 0.0;
        for (i, &s) in seg.iter().enumerate() {
            if acc + s >= half && s > 0.0 {
                let t = (half - acc) / s;
                let (a, b) = (pts[i], pts[i + 1]);
                return (a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1));
            }
            acc += s;
        }
        pts[0]
    }
}

/// Equirectangular approximation for short distances (km); sufficient for
/// sampling and snapping.
fn approx_km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let k = 111.194_93; // km/degree, R = 6371.0088 km
    let mut dx = b.0 - a.0;
    if dx > 180.0 {
        dx -= 360.0;
    } else if dx < -180.0 {
        dx += 360.0;
    }
    let dx = dx * ((a.1 + b.1) / 2.0).to_radians().cos();
    (dx * dx + (b.1 - a.1) * (b.1 - a.1)).sqrt() * k
}

#[derive(Clone, Copy, Debug, Default)]
struct Entry {
    offset: u64,
    len: u32,
    raw_len: u32,
}

/// An `.sroad` file in memory or memory-mapped; only the requested tiles are
/// decompressed (CLAUDE.md Section 11).
pub struct RoadFile<B> {
    bytes: B,
    tile_deg: f64,
    cols: usize,
    rows: usize,
    index: Vec<Entry>,
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

impl<B: AsRef<[u8]>> RoadFile<B> {
    pub fn open(bytes: B) -> io::Result<Self> {
        let b = bytes.as_ref();
        if b.len() < 12 || &b[..4] != MAGIC {
            return Err(bad("SROD dosyası değil"));
        }
        if u32::from_le_bytes(b[4..8].try_into().unwrap_or_default()) != VERSION {
            return Err(bad("desteklenmeyen SROD sürümü"));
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

    fn tile(&self, col: usize, row: usize) -> io::Result<Vec<Edge>> {
        let e = self.index[row * self.cols + col];
        if e.len == 0 {
            return Ok(Vec::new());
        }
        let src = self
            .bytes
            .as_ref()
            .get(e.offset as usize..e.offset as usize + e.len as usize)
            .ok_or_else(|| bad("döşeme dosya dışında"))?;
        let raw = crate::raster::decompress(src, e.raw_len as usize)?;
        let west = -180.0 + col as f64 * self.tile_deg;
        let north = 90.0 - row as f64 * self.tile_deg;
        parse_tile(
            &raw,
            [(west * 1e6).round() as i32, (north * 1e6).round() as i32],
        )
    }

    /// Edges in the box (west, south, east, north; degrees; west > east means a
    /// box crossing the 180° meridian): those with at least one vertex in the
    /// box. The box is read expanded by [`EDGE_MARGIN_DEG`].
    pub fn query(&self, west: f64, south: f64, east: f64, north: f64) -> io::Result<Vec<Edge>> {
        let ranges: Vec<(f64, f64)> = if west <= east {
            vec![(west, east)]
        } else {
            vec![(west, 180.0), (-180.0, east)]
        };
        let m = EDGE_MARGIN_DEG;
        let row_of = |lat: f64| {
            (((90.0 - lat) / self.tile_deg).floor().max(0.0) as usize).min(self.rows - 1)
        };
        let col_of = |lon: f64| {
            (((lon + 180.0) / self.tile_deg).floor().max(0.0) as usize).min(self.cols - 1)
        };
        let inside = |p: [i32; 2]| {
            let (x, y) = Edge::lonlat(p);
            y >= south && y <= north && ranges.iter().any(|&(w, e)| x >= w && x <= e)
        };
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for &(w, e) in &ranges {
            for row in row_of(north + m)..=row_of(south - m) {
                for col in col_of(w - m)..=col_of(e + m) {
                    if !seen.insert((col, row)) {
                        continue;
                    }
                    out.extend(
                        self.tile(col, row)?
                            .into_iter()
                            .filter(|ed| ed.pts.iter().any(|&p| inside(p))),
                    );
                }
            }
        }
        Ok(out)
    }
}

fn read_varint(b: &[u8], p: &mut usize) -> io::Result<u64> {
    let mut v = 0u64;
    let mut shift = 0;
    loop {
        let byte = *b.get(*p).ok_or_else(|| bad("döşeme kesik"))?;
        *p += 1;
        v |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(v);
        }
        shift += 7;
        if shift > 63 {
            return Err(bad("varint taşması"));
        }
    }
}

fn write_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

fn unzigzag(v: u64) -> i64 {
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

fn parse_tile(b: &[u8], origin: [i32; 2]) -> io::Result<Vec<Edge>> {
    let n = u32::from_le_bytes(
        b.get(..4)
            .ok_or_else(|| bad("döşeme kesik"))?
            .try_into()
            .unwrap_or_default(),
    ) as usize;
    let mut p = 4usize;
    let mut out = Vec::with_capacity(n);
    let mut first = origin;
    for _ in 0..n {
        let h = b.get(p..p + 7).ok_or_else(|| bad("döşeme kesik"))?;
        let class = Class::from_u8(h[0]).ok_or_else(|| bad("yol sınıfı"))?;
        let (flags, speed_kmh) = (h[1], h[2]);
        let length_m = f32::from_le_bytes(h[3..7].try_into().unwrap_or_default());
        p += 7;
        let nv = read_varint(b, &mut p)? as usize;
        if nv < 2 {
            return Err(bad("kenarda < 2 köşe"));
        }
        let mut pts = Vec::with_capacity(nv);
        let mut cur = first;
        for k in 0..nv {
            let dx = unzigzag(read_varint(b, &mut p)?);
            let dy = unzigzag(read_varint(b, &mut p)?);
            cur = [
                (i64::from(cur[0]) + dx) as i32,
                (i64::from(cur[1]) + dy) as i32,
            ];
            if k == 0 {
                first = cur;
            }
            pts.push(cur);
        }
        out.push(Edge {
            class,
            flags,
            speed_kmh,
            length_m,
            pts,
        });
    }
    Ok(out)
}

/// Writes the file. `compress`: function that compresses a tile body with zstd.
pub fn write(
    edges: &[Edge],
    tile_deg: f64,
    compress: impl Fn(&[u8]) -> io::Result<Vec<u8>>,
    w: &mut impl Write,
) -> io::Result<()> {
    let cols = (360.0 / tile_deg) as usize;
    let rows = (180.0 / tile_deg) as usize;
    let mut tiles: Vec<Vec<&Edge>> = vec![Vec::new(); cols * rows];
    for e in edges {
        let (x, y) = Edge::lonlat(e.pts[0]);
        let col = (((x + 180.0) / tile_deg).floor().max(0.0) as usize).min(cols - 1);
        let row = (((90.0 - y) / tile_deg).floor().max(0.0) as usize).min(rows - 1);
        tiles[row * cols + col].push(e);
    }
    let mut bodies = Vec::with_capacity(tiles.len());
    for (i, t) in tiles.iter().enumerate() {
        if t.is_empty() {
            bodies.push((Vec::new(), 0u32));
            continue;
        }
        let (col, row) = (i % cols, i / cols);
        let west = -180.0 + col as f64 * tile_deg;
        let north = 90.0 - row as f64 * tile_deg;
        let mut first = [(west * 1e6).round() as i32, (north * 1e6).round() as i32];
        let mut raw = Vec::new();
        raw.extend_from_slice(&(t.len() as u32).to_le_bytes());
        for e in t {
            raw.extend_from_slice(&[e.class as u8, e.flags, e.speed_kmh]);
            raw.extend_from_slice(&e.length_m.to_le_bytes());
            write_varint(&mut raw, e.pts.len() as u64);
            let mut prev = first;
            for &pt in &e.pts {
                write_varint(&mut raw, zigzag(i64::from(pt[0]) - i64::from(prev[0])));
                write_varint(&mut raw, zigzag(i64::from(pt[1]) - i64::from(prev[1])));
                prev = pt;
            }
            first = e.pts[0];
        }
        let len = raw.len() as u32;
        bodies.push((compress(&raw)?, len));
    }
    w.write_all(MAGIC)?;
    w.write_all(&VERSION.to_le_bytes())?;
    w.write_all(&(tile_deg as f32).to_le_bytes())?;
    let mut offset = (12 + 16 * bodies.len()) as u64;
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

/// Bridge: Hazus HWB28, P(moderate or worse | SA(1.0 s)).
pub fn bridge_p_closed(sa10_g: f64) -> f64 {
    if sa10_g <= 0.0 {
        return 0.0;
    }
    normal_cdf((sa10_g / HWB28_MODERATE_SA10_G).ln() / HWB28_BETA)
}

/// Tunnel: Hazus HTU1, P(moderate or worse | PGA).
pub fn tunnel_p_closed(pga_g: f64) -> f64 {
    if pga_g <= 0.0 {
        return 0.0;
    }
    normal_cdf((pga_g / HTU1_MODERATE_PGA_G).ln() / HTU1_BETA)
}

/// Evaluation of one edge.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EdgeState {
    /// Closure probability (0–1).
    pub p_closed: f32,
    /// Structural (bridge / tunnel), ground failure and surface faulting parts.
    pub p_struct: f32,
    pub p_ground: f32,
    pub p_fault: f32,
    /// Median SA(1.0) or PGA (g) for a bridge / tunnel; 0 for the others.
    pub im_g: f32,
    /// First S arrival (s) at the middle of the edge; the edge appears on the
    /// map at that moment.
    pub t_s: f32,
}

/// Ground failure along an edge: 1 − Π(1 − p)^(Δs / [`GF_STEP_KM`]) over
/// pieces of at most half a step, evaluated at their middle; p from the
/// coverage of liquefaction (closing with probability `on_liquefied`) and of
/// landslides.
fn ground_p_closed(
    pts: &[(f64, f64)],
    on_liquefied: f64,
    coverage: impl Fn(f64, f64) -> [f32; 2],
) -> f64 {
    let mut ln_keep = 0.0;
    for w in pts.windows(2) {
        let d = approx_km(w[0], w[1]);
        let n = (d / (GF_STEP_KM / 2.0)).ceil().max(1.0);
        for k in 0..n as u32 {
            let t = (f64::from(k) + 0.5) / n;
            let [liq, slide] = coverage(
                w[0].0 + t * (w[1].0 - w[0].0),
                w[0].1 + t * (w[1].1 - w[0].1),
            )
            .map(|c| f64::from(c.clamp(0.0, 1.0)));
            let keep = (1.0 - on_liquefied * liq) * (1.0 - slide);
            ln_keep += keep.max(1e-9).ln() * d / n / GF_STEP_KM;
        }
    }
    1.0 - ln_keep.exp()
}

/// Evaluates the edges. `site`: ground (in the application user Vs30 → map →
/// reference). `coverage(longitude, latitude)`: areal coverage of ground
/// failure (liquefaction, landslide; 0–1, 0 if unknown). Parallel.
pub fn assess(
    sc: &Scenario,
    edges: &[Edge],
    site: impl Fn((f64, f64)) -> Site + Sync,
    coverage: impl Fn(f64, f64) -> [f32; 2] + Sync,
) -> Vec<EdgeState> {
    use rayon::prelude::*;
    let max = sc.max_rrup_km();
    // Trace of the rupture segments that reach the surface.
    let ends = sc.fault.traces_lonlat();
    let ends = ends.iter().flat_map(|t| t.windows(2).map(|w| (w[0], w[1])));
    let surface: Vec<((f64, f64), (f64, f64))> = sc
        .fault
        .segments
        .iter()
        .zip(ends)
        .filter(|(f, _)| f.ztor <= SURFACE_ZTOR_KM && sc.quake.mw >= SURFACE_MIN_MW)
        .map(|(_, e)| e)
        .collect();
    let (ad, ad_sd) = wc94_average_displacement(sc.quake.fault, sc.quake.mw);
    edges
        .par_iter()
        .map(|e| {
            let mid = e.midpoint();
            let r = sc.site(mid, || site(mid));
            let t_s = r.t_s.unwrap_or(f64::INFINITY) as f32;
            if max.is_none_or(|m| r.dist.rrup > m) {
                return EdgeState {
                    t_s,
                    ..Default::default()
                };
            }
            let (mut p_struct, mut im_g) = (0.0, 0.0);
            if e.is_bridge() && e.length_m >= MIN_BRIDGE_M {
                if let Some(m) = sc.ln_motion(Imt::Sa(1.0), &r.dist, r.vs30_used) {
                    im_g = m.median();
                    p_struct = bridge_p_closed(im_g);
                }
            } else if e.is_tunnel()
                && let Some(m) = r.motion
            {
                im_g = m.pga.median();
                p_struct = tunnel_p_closed(im_g);
            }
            let pts: Vec<(f64, f64)> = e.pts.iter().map(|&p| Edge::lonlat(p)).collect();
            let p_ground = ground_p_closed(&pts, liquefied_p_closed(e), &coverage);
            let crosses = surface
                .iter()
                .any(|&(c, d)| pts.windows(2).any(|w| segments_cross(w[0], w[1], c, d)));
            let p_fault = if crosses {
                fault_crossing_p_closed(e, ad, ad_sd)
            } else {
                0.0
            };
            let p = 1.0 - (1.0 - p_struct) * (1.0 - p_ground) * (1.0 - p_fault);
            EdgeState {
                p_closed: p as f32,
                p_struct: p_struct as f32,
                p_ground: p_ground as f32,
                p_fault: p_fault as f32,
                im_g: im_g as f32,
                t_s,
            }
        })
        .collect()
}

/// Road graph: nodes are identified by their microdegree position.
pub struct Graph {
    pub nodes: Vec<[i32; 2]>,
    /// End nodes of the edge.
    pub ends: Vec<(u32, u32)>,
    adj_start: Vec<u32>,
    adj: Vec<(u32, u32)>,
}

impl Graph {
    pub fn build(edges: &[Edge]) -> Self {
        let mut id: HashMap<[i32; 2], u32> = HashMap::with_capacity(edges.len());
        let mut nodes = Vec::new();
        let mut node = |p: [i32; 2], nodes: &mut Vec<[i32; 2]>| {
            *id.entry(p).or_insert_with(|| {
                nodes.push(p);
                (nodes.len() - 1) as u32
            })
        };
        let ends: Vec<(u32, u32)> = edges
            .iter()
            .map(|e| {
                let a = node(e.pts[0], &mut nodes);
                let b = node(*e.pts.last().unwrap_or(&e.pts[0]), &mut nodes);
                (a, b)
            })
            .collect();
        let mut deg = vec![0u32; nodes.len() + 1];
        for &(a, b) in &ends {
            deg[a as usize] += 1;
            deg[b as usize] += 1;
        }
        let mut adj_start = vec![0u32; nodes.len() + 1];
        for i in 0..nodes.len() {
            adj_start[i + 1] = adj_start[i] + deg[i];
        }
        let mut fill = adj_start.clone();
        let mut adj = vec![(0u32, 0u32); adj_start[nodes.len()] as usize];
        for (ei, &(a, b)) in ends.iter().enumerate() {
            adj[fill[a as usize] as usize] = (b, ei as u32);
            fill[a as usize] += 1;
            adj[fill[b as usize] as usize] = (a, ei as u32);
            fill[b as usize] += 1;
        }
        Self {
            nodes,
            ends,
            adj_start,
            adj,
        }
    }

    fn neighbors(&self, v: u32) -> &[(u32, u32)] {
        &self.adj[self.adj_start[v as usize] as usize..self.adj_start[v as usize + 1] as usize]
    }

    /// Multi-source Dijkstra: time (s) from every node to the nearest source.
    /// `open(edge)`: can the edge be traversed. `sources`: (node, start time).
    pub fn travel_times(
        &self,
        edges: &[Edge],
        sources: &[(u32, f64)],
        open: impl Fn(usize) -> bool,
    ) -> Vec<f64> {
        #[derive(PartialEq)]
        struct Item(f64, u32);
        impl Eq for Item {}
        impl PartialOrd for Item {
            fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(o))
            }
        }
        impl Ord for Item {
            fn cmp(&self, o: &Self) -> std::cmp::Ordering {
                o.0.total_cmp(&self.0)
            }
        }
        let mut dist = vec![f64::INFINITY; self.nodes.len()];
        let mut heap = BinaryHeap::new();
        for &(v, t0) in sources {
            if t0 < dist[v as usize] {
                dist[v as usize] = t0;
                heap.push(Item(t0, v));
            }
        }
        while let Some(Item(d, v)) = heap.pop() {
            if d > dist[v as usize] {
                continue;
            }
            for &(u, ei) in self.neighbors(v) {
                if !open(ei as usize) {
                    continue;
                }
                let nd = d + edges[ei as usize].travel_s();
                if nd < dist[u as usize] {
                    dist[u as usize] = nd;
                    heap.push(Item(nd, u));
                }
            }
        }
        dist
    }
}

/// Coarse grid index of the nodes (nearest node query).
pub struct SnapIndex {
    cell_deg: f64,
    cells: HashMap<(i32, i32), Vec<u32>>,
}

impl SnapIndex {
    pub fn new(g: &Graph) -> Self {
        let cell_deg = 0.05;
        let mut cells: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (i, &p) in g.nodes.iter().enumerate() {
            let (x, y) = Edge::lonlat(p);
            cells
                .entry(((x / cell_deg).floor() as i32, (y / cell_deg).floor() as i32))
                .or_default()
                .push(i as u32);
        }
        Self { cell_deg, cells }
    }

    /// Nearest node and its distance (km), within [`SNAP_KM`].
    pub fn nearest(&self, g: &Graph, lonlat: (f64, f64)) -> Option<(u32, f64)> {
        let reach = (crate::geo::km_to_deg(SNAP_KM) / self.cell_deg).ceil() as i32 + 1;
        let cx = (lonlat.0 / self.cell_deg).floor() as i32;
        let cy = (lonlat.1 / self.cell_deg).floor() as i32;
        let mut best: Option<(u32, f64)> = None;
        // Longitude cells get narrower at high latitudes: the search width
        // follows.
        let kx = (1.0 / lonlat.1.to_radians().cos().max(0.05)).ceil() as i32;
        for dy in -reach..=reach {
            for dx in -reach * kx..=reach * kx {
                if let Some(v) = self.cells.get(&(cx + dx, cy + dy)) {
                    for &i in v {
                        let d = approx_km(lonlat, Edge::lonlat(g.nodes[i as usize]));
                        if d <= SNAP_KM && best.is_none_or(|b| d < b.1) {
                            best = Some((i, d));
                        }
                    }
                }
            }
        }
        best
    }
}

/// Time (s) from a point to the nearest hospital: before (all roads open) and
/// after (edges with P ≥ [`CLOSED_P`] closed). `None` for a point that cannot
/// be snapped to a road; infinite if unreachable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Access {
    pub before_s: f64,
    pub after_s: f64,
}

/// Result of the hospital access computation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccessResult {
    /// In the order of `origins`; `None` for a point that cannot be snapped to
    /// a road.
    pub origins: Vec<Option<Access>>,
    /// Road network measure (km): roads that reach a hospital before the
    /// earthquake; of these, those whose time grows by at least [`DELAY_S`] and
    /// those cut off from hospitals. Half of each edge counts towards the state
    /// of one of its ends.
    pub km_reachable: f64,
    pub km_delayed: f64,
    pub km_cut: f64,
}

/// Threshold for a road with "increased travel time" (s).
pub const DELAY_S: f64 = 600.0;

/// Access to hospitals. `hospitals` and `origins`: (longitude, latitude). The
/// approach (point → nearest node) is added at [`APPROACH_KMH`].
pub fn access(
    edges: &[Edge],
    states: &[EdgeState],
    hospitals: &[(f64, f64)],
    origins: &[(f64, f64)],
) -> AccessResult {
    let g = Graph::build(edges);
    let snap = SnapIndex::new(&g);
    let approach = |km: f64| km / APPROACH_KMH * 3600.0;
    let sources: Vec<(u32, f64)> = hospitals
        .iter()
        .filter_map(|&h| snap.nearest(&g, h).map(|(v, d)| (v, approach(d))))
        .collect();
    let before = g.travel_times(edges, &sources, |_| true);
    let after = g.travel_times(edges, &sources, |i| {
        states.get(i).is_none_or(|s| s.p_closed < CLOSED_P)
    });
    let (mut km_reachable, mut km_delayed, mut km_cut) = (0.0, 0.0, 0.0);
    for (e, &(a, b)) in edges.iter().zip(&g.ends) {
        let km = f64::from(e.length_m) / 2000.0;
        for v in [a as usize, b as usize] {
            let (t0, t1) = (before[v], after[v]);
            if !t0.is_finite() {
                continue;
            }
            km_reachable += km;
            if !t1.is_finite() {
                km_cut += km;
            } else if t1 - t0 >= DELAY_S {
                km_delayed += km;
            }
        }
    }
    AccessResult {
        origins: origins
            .iter()
            .map(|&o| {
                snap.nearest(&g, o).map(|(v, d)| Access {
                    before_s: before[v as usize] + approach(d),
                    after_s: after[v as usize] + approach(d),
                })
            })
            .collect(),
        km_reachable,
        km_delayed,
        km_cut,
    }
}

/// Approach speed between a point and the road node (km/h; OSRM's unclassified
/// / residential road speed is 25).
pub const APPROACH_KMH: f64 = 25.0;

/// Road query box of the earthquake: same as for critical facilities (distance
/// limit of the model) plus a margin for hospital access (degrees).
pub const ACCESS_MARGIN_DEG: f64 = 0.5;

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(pts: &[(f64, f64)], flags: u8, speed: u8) -> Edge {
        let pts: Vec<[i32; 2]> = pts
            .iter()
            .map(|&(x, y)| [(x * 1e6).round() as i32, (y * 1e6).round() as i32])
            .collect();
        let len: f64 = pts
            .windows(2)
            .map(|w| approx_km(Edge::lonlat(w[0]), Edge::lonlat(w[1])) * 1000.0)
            .sum();
        Edge {
            class: Class::Primary,
            flags,
            speed_kmh: speed,
            length_m: len as f32,
            pts,
        }
    }

    fn zstd_store(b: &[u8]) -> io::Result<Vec<u8>> {
        // Test: uncompressed frame with ruzstd.
        let mut out = Vec::new();
        ruzstd::encoding::compress(
            b,
            &mut out,
            ruzstd::encoding::CompressionLevel::Uncompressed,
        );
        Ok(out)
    }

    /// Ground failure is in proportion to the length: a road gives the same
    /// probability however it is split, and a short edge is not left out.
    #[test]
    fn ground_failure_does_not_depend_on_splitting() {
        let deg = |km: f64| crate::geo::km_to_deg(km);
        let p = |a: f64, b: f64| {
            ground_p_closed(&[(deg(a), 0.0), (deg(b), 0.0)], 0.5, |_, _| [0.4, 0.1])
        };
        // One km: (1 − 0.5 · 0.4)(1 − 0.1) = 0.72 stays open.
        let close = |a: f64, b: f64| (a - b).abs() < 1e-3;
        assert!(close(p(0.0, 1.0), 0.28), "{}", p(0.0, 1.0));
        assert!(close(p(0.0, 2.0), 1.0 - 0.72 * 0.72));
        let parts: f64 = (0..20)
            .map(|k| 1.0 - p(0.1 * f64::from(k), 0.1 * f64::from(k + 1)))
            .product();
        assert!(close(1.0 - parts, p(0.0, 2.0)));
        assert!(p(0.0, 0.1) > 0.03);
        // Coverage only on the last of six pieces (0.48 km) is found.
        let at = |x: f64, _: f64| [0.0, if x > deg(2.4) { 0.5 } else { 0.0 }];
        let q = ground_p_closed(&[(0.0, 0.0), (deg(2.88), 0.0)], 0.5, at);
        assert!(close(q, 1.0 - 0.5f64.powf(0.48)), "{q}");
    }

    /// Hazus 4.2 SP3: 12 inches (uniform 6–24) against the medians 24 inches
    /// (major road), 12 inches (other road) and 3.9 inches (bridge).
    #[test]
    fn closure_on_liquefied_ground() {
        let mut e = edge(&[(0.0, 0.0), (0.01, 0.0)], 0, 50);
        e.class = Class::Trunk;
        let major = liquefied_p_closed(&e);
        e.class = Class::Tertiary;
        let other = liquefied_p_closed(&e);
        e.flags = FLAG_BRIDGE;
        let bridge = liquefied_p_closed(&e);
        assert!((0.20..0.28).contains(&major), "{major}");
        assert!((0.52..0.62).contains(&other), "{other}");
        assert!(bridge > 0.98, "{bridge}");
    }

    #[test]
    fn file_round_trip() {
        let edges = vec![
            edge(
                &[(32.85, 39.93), (32.86, 39.94), (32.9, 39.95)],
                FLAG_BRIDGE,
                65,
            ),
            edge(&[(32.9, 39.95), (33.2, 40.1)], 0, 90),
            edge(&[(-179.9, -16.5), (179.95, -16.6)], FLAG_TUNNEL, 40),
        ];
        let mut buf = Vec::new();
        write(&edges, 1.0, zstd_store, &mut buf).unwrap();
        let f = RoadFile::open(buf).unwrap();
        let got = f.query(32.0, 39.0, 34.0, 41.0).unwrap();
        assert_eq!(got.len(), 2);
        assert!(got.contains(&edges[0]) && got.contains(&edges[1]));
        // Box crossing the 180° meridian.
        let got = f.query(179.0, -17.0, -179.0, -16.0).unwrap();
        assert_eq!(got, vec![edges[2].clone()]);
        assert!(f.query(10.0, 10.0, 11.0, 11.0).unwrap().is_empty());
    }

    /// Hazus 4.2 SP3 Table 7-6 HWB28 moderate damage median 1.0 g: 50% at the
    /// median; β 0.6: at SA = 1.0·e^0.6 ≈ 1.822 g Φ(1) ≈ 0.8413. Table 7-9 HTU1
    /// median 0.8 g. (normal_cdf comes from an approximate erfc, error ~1e−7.)
    #[test]
    fn hazus_curves() {
        assert!((bridge_p_closed(1.0) - 0.5).abs() < 1e-6);
        assert!((bridge_p_closed(0.6f64.exp()) - 0.841_344_7).abs() < 1e-6);
        assert!((tunnel_p_closed(0.8) - 0.5).abs() < 1e-6);
        assert_eq!(bridge_p_closed(0.0), 0.0);
        assert!(bridge_p_closed(0.3) < 0.03);
    }

    /// Square network: short path A–B–C and long path A–D–C; when B–C closes
    /// the time switches to the long path; when the only connection closes it
    /// is unreachable.
    #[test]
    fn access_gets_longer_over_closed_edge() {
        let a = (30.0, 40.0);
        let b = (30.1, 40.0);
        let c = (30.2, 40.0);
        let d = (30.1, 40.2);
        let e = (30.3, 40.0);
        let edges = vec![
            edge(&[a, b], 0, 60),
            edge(&[b, c], 0, 60),
            edge(&[a, d], 0, 60),
            edge(&[d, c], 0, 60),
            edge(&[c, e], 0, 60),
        ];
        let mut st = vec![EdgeState::default(); edges.len()];
        let r = access(&edges, &st, &[a], &[c, e]).origins;
        let short = r[0].unwrap();
        assert!((short.before_s - short.after_s).abs() < 1e-9);
        st[1].p_closed = 0.9;
        let r2 = access(&edges, &st, &[a], &[c, e]).origins;
        assert!(r2[0].unwrap().after_s > short.after_s * 1.5);
        assert!((r2[0].unwrap().before_s - short.before_s).abs() < 1e-9);
        st[4].p_closed = 0.6;
        let full = access(&edges, &st, &[a], &[c, e]);
        let r3 = &full.origins;
        assert!(r3[1].unwrap().after_s.is_infinite());
        // End E is cut off: half of edge C–E; the total network is what was
        // reachable before.
        assert!((full.km_cut - f64::from(edges[4].length_m) / 2000.0).abs() < 1e-9);
        let total: f64 = edges.iter().map(|e| f64::from(e.length_m) / 1000.0).sum();
        assert!((full.km_reachable - total).abs() < 1e-9);
        // A point farther than 5 km is not snapped to a road.
        assert!(access(&edges, &st, &[a], &[(31.0, 41.0)]).origins[0].is_none());
    }

    /// WC94 Table 2B strike-slip: at M 7.8 log AD = −6.32 + 0.90·7.8 = 0.70 →
    /// 5.01 m; Hazus major road moderate damage median 0.61 m, dispersion
    /// √(0.7² + 0.645²): Φ(2.24) ≈ 0.987. M 6.0: AD 0.12 m → ≈ 0.044 on a major
    /// road, ≈ 0.164 on an urban road (0.30 m) (independent computation,
    /// Python).
    #[test]
    fn road_crossing_fault() {
        use crate::quake::FaultType;
        let (ad, sd) = wc94_average_displacement(FaultType::StrikeSlip, 7.8);
        assert!((ad - 10f64.powf(0.70)).abs() < 1e-9);
        assert!((sd - 0.28 * std::f64::consts::LN_10).abs() < 1e-12);
        let mut e = edge(&[(30.0, 40.0), (30.1, 40.0)], 0, 60);
        assert!((fault_crossing_p_closed(&e, ad, sd) - 0.986_577).abs() < 1e-5);
        let (ad6, sd6) = wc94_average_displacement(FaultType::StrikeSlip, 6.0);
        assert!((fault_crossing_p_closed(&e, ad6, sd6) - 0.044_015).abs() < 1e-5);
        // An urban road has a lower threshold (12 inches).
        e.class = Class::Tertiary;
        assert!((fault_crossing_p_closed(&e, ad6, sd6) - 0.164_154).abs() < 1e-5);
        // Tunnel (Hazus 4.2 SP3 Table 7-9 HTU1: moderate 12 inches, β 0.5):
        // √(0.5² + 0.645²); M 7.8 Φ(3.43) ≈ 0.99970, M 6.0 ≈ 0.12710 (Python).
        e.flags |= FLAG_TUNNEL;
        assert!(e.is_tunnel());
        assert!((fault_crossing_p_closed(&e, ad, sd) - 0.999_700).abs() < 1e-5);
        assert!((fault_crossing_p_closed(&e, ad6, sd6) - 0.127_100).abs() < 1e-5);
        assert!(segments_cross(
            (0.0, 0.0),
            (1.0, 1.0),
            (0.0, 1.0),
            (1.0, 0.0)
        ));
        assert!(!segments_cross(
            (0.0, 0.0),
            (1.0, 0.0),
            (0.0, 1.0),
            (1.0, 1.0)
        ));
    }

    #[test]
    fn midpoint_at_half_length() {
        let e = edge(&[(30.0, 0.0), (30.1, 0.0), (30.4, 0.0)], 0, 50);
        let m = e.midpoint();
        assert!((m.0 - 30.2).abs() < 1e-6 && m.1.abs() < 1e-9);
    }
}
