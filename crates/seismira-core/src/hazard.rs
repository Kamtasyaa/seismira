//! Probabilistic seismic hazard maps: ready-made ESHM20 results (README on
//! probabilistic hazard; user decision 2026-11-27: batch scenarios first, then
//! ESHM20; official maps instead of recomputing the model, docs/bilim.md on
//! ESHM20).
//!
//! Source: Danciu et al. (2021), The 2020 update of the European Seismic Hazard
//! Model (ESHM20), EFEHR Technical Report 001, doi:10.12686/a15; CC BY 4.0.
//! Values: reference rock (Vs30 800 m/s), arithmetic mean over the branches; g.
//! Production: `scripts/fetch_eshm20.py` → `seismira-data hazard`.
//!
//! Format (`.shaz`, little-endian): "SHAZ", version u32; grid: west longitude
//! f64, south latitude f64, step f64, nx u32, ny u32 (row 0 = south); layer
//! count u32; per layer: period f32 (0 = PGA), annual exceedance probability
//! f64, offset u64, compressed length u32; then the layers compressed with
//! zstd: nx·ny u16, value = code · [`SCALE_G`] g, 0 = no data (sea, outside the
//! model). Layers are decompressed on first use.

use std::io::{self, Write};
use std::sync::OnceLock;

const MAGIC: &[u8; 4] = b"SHAZ";
const VERSION: u32 = 1;
/// Encoding step (g): 0.0001 g; maximum ~6.55 g.
pub const SCALE_G: f64 = 1e-4;

/// A layer: intensity measure and probability.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerInfo {
    /// Spectral period (s); 0 for PGA.
    pub period: f64,
    /// Annual exceedance probability.
    pub annual_poe: f64,
}

impl LayerInfo {
    /// Exceedance probability within `years` years (Poisson): 1 − exp(−λ·t), λ
    /// = −ln(1 − p_annual).
    pub fn poe_in(&self, years: f64) -> f64 {
        let rate = -(1.0 - self.annual_poe).ln();
        1.0 - (-rate * years).exp()
    }

    /// Mean return period (years) ≈ 1 / λ.
    pub fn return_period(&self) -> f64 {
        1.0 / -(1.0 - self.annual_poe).ln()
    }
}

/// Grid geometry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub west: f64,
    pub south: f64,
    pub step: f64,
    pub nx: u32,
    pub ny: u32,
}

struct Layer {
    info: LayerInfo,
    offset: u64,
    len: u32,
    data: OnceLock<Vec<u16>>,
}

/// Hazard map file.
pub struct HazardMap<B> {
    bytes: B,
    pub grid: Grid,
    layers: Vec<Layer>,
}

impl<B: AsRef<[u8]>> HazardMap<B> {
    pub fn open(bytes: B) -> io::Result<Self> {
        let b = bytes.as_ref();
        let mut p = 0usize;
        let mut take = |n: usize| -> io::Result<&[u8]> {
            let s = b.get(p..p + n).ok_or_else(|| bad("SHAZ dosyası kesik"))?;
            p += n;
            Ok(s)
        };
        if take(4)? != MAGIC {
            return Err(bad("SHAZ dosyası değil"));
        }
        let u32_ = |s: &[u8]| u32::from_le_bytes(s.try_into().unwrap_or_default());
        let f64_ = |s: &[u8]| f64::from_le_bytes(s.try_into().unwrap_or_default());
        if u32_(take(4)?) != VERSION {
            return Err(bad("desteklenmeyen SHAZ sürümü"));
        }
        let grid = Grid {
            west: f64_(take(8)?),
            south: f64_(take(8)?),
            step: f64_(take(8)?),
            nx: u32_(take(4)?),
            ny: u32_(take(4)?),
        };
        if !(grid.step > 0.0 && grid.nx > 0 && grid.ny > 0) {
            return Err(bad("SHAZ ızgarası geçersiz"));
        }
        let n = u32_(take(4)?) as usize;
        let mut layers = Vec::with_capacity(n);
        for _ in 0..n {
            let f32_ = |s: &[u8]| f64::from(f32::from_le_bytes(s.try_into().unwrap_or_default()));
            let period = f32_(take(4)?);
            let annual_poe = f64_(take(8)?);
            let offset = u64::from_le_bytes(take(8)?.try_into().unwrap_or_default());
            let len = u32_(take(4)?);
            layers.push(Layer {
                info: LayerInfo { period, annual_poe },
                offset,
                len,
                data: OnceLock::new(),
            });
        }
        Ok(Self {
            bytes,
            grid,
            layers,
        })
    }

    pub fn layers(&self) -> Vec<LayerInfo> {
        self.layers.iter().map(|l| l.info).collect()
    }

    /// Decompressed codes of the layer (decompressed on the first call).
    pub fn codes(&self, layer: usize) -> io::Result<&[u16]> {
        let l = self.layers.get(layer).ok_or_else(|| bad("katman yok"))?;
        if let Some(d) = l.data.get() {
            return Ok(d);
        }
        let b = self.bytes.as_ref();
        let src = b
            .get(l.offset as usize..l.offset as usize + l.len as usize)
            .ok_or_else(|| bad("katman dosya dışında"))?;
        let n = self.grid.nx as usize * self.grid.ny as usize;
        let raw = crate::raster::decompress(src, n * 2)?;
        let codes: Vec<u16> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        Ok(l.data.get_or_init(|| codes))
    }

    /// Value at a point (g): bilinear interpolation of the four neighbouring
    /// nodes; if one is missing (coast), the weighted mean of those present.
    /// `None` outside the grid or if all four nodes are empty.
    pub fn value(&self, layer: usize, lon: f64, lat: f64) -> Option<f64> {
        let codes = self.codes(layer).ok()?;
        let g = self.grid;
        let fx = (lon - g.west) / g.step;
        let fy = (lat - g.south) / g.step;
        if fx < 0.0 || fy < 0.0 || fx > f64::from(g.nx - 1) || fy > f64::from(g.ny - 1) {
            return None;
        }
        let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
        let (x1, y1) = (
            (x0 + 1).min(g.nx as usize - 1),
            (y0 + 1).min(g.ny as usize - 1),
        );
        let (tx, ty) = (fx - x0 as f64, fy - y0 as f64);
        let mut sum = 0.0;
        let mut wsum = 0.0;
        for (x, y, w) in [
            (x0, y0, (1.0 - tx) * (1.0 - ty)),
            (x1, y0, tx * (1.0 - ty)),
            (x0, y1, (1.0 - tx) * ty),
            (x1, y1, tx * ty),
        ] {
            let c = codes[y * g.nx as usize + x];
            if c > 0 && w > 0.0 {
                sum += w * f64::from(c) * SCALE_G;
                wsum += w;
            }
        }
        (wsum > 1e-9).then_some(sum / wsum)
    }

    /// Uniform hazard spectrum (UHS) for one probability: (period, g), in
    /// increasing order of period; PGA at period 0. Empty if there is no data.
    pub fn uhs(&self, annual_poe: f64, lon: f64, lat: f64) -> Vec<(f64, f64)> {
        let mut out: Vec<(f64, f64)> = self
            .layers
            .iter()
            .enumerate()
            .filter(|(_, l)| (l.info.annual_poe - annual_poe).abs() < annual_poe * 1e-3)
            .filter_map(|(i, l)| Some((l.info.period, self.value(i, lon, lat)?)))
            .collect();
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }
}

/// Writes the file. `layers`: information and nx·ny values (g; NaN = no data).
/// `compress`: zstd (the data tool uses a high level, the tests ruzstd).
pub fn write(
    grid: Grid,
    layers: &[(LayerInfo, Vec<f32>)],
    compress: impl Fn(&[u8]) -> io::Result<Vec<u8>>,
    w: &mut impl Write,
) -> io::Result<()> {
    let n = grid.nx as usize * grid.ny as usize;
    let mut bodies = Vec::with_capacity(layers.len());
    for (_, vals) in layers {
        if vals.len() != n {
            return Err(bad("katman boyutu ızgarayla uyuşmuyor"));
        }
        let mut raw = Vec::with_capacity(n * 2);
        for &v in vals {
            let c = if v.is_finite() && v > 0.0 {
                ((f64::from(v) / SCALE_G).round()).clamp(1.0, f64::from(u16::MAX)) as u16
            } else {
                0
            };
            raw.extend_from_slice(&c.to_le_bytes());
        }
        bodies.push(compress(&raw)?);
    }
    w.write_all(MAGIC)?;
    w.write_all(&VERSION.to_le_bytes())?;
    w.write_all(&grid.west.to_le_bytes())?;
    w.write_all(&grid.south.to_le_bytes())?;
    w.write_all(&grid.step.to_le_bytes())?;
    w.write_all(&grid.nx.to_le_bytes())?;
    w.write_all(&grid.ny.to_le_bytes())?;
    w.write_all(&(layers.len() as u32).to_le_bytes())?;
    let header = 4 + 4 + 8 * 3 + 4 + 4 + 4 + layers.len() * (4 + 8 + 8 + 4);
    let mut offset = header as u64;
    for ((info, _), body) in layers.iter().zip(&bodies) {
        w.write_all(&(info.period as f32).to_le_bytes())?;
        w.write_all(&info.annual_poe.to_le_bytes())?;
        w.write_all(&offset.to_le_bytes())?;
        w.write_all(&(body.len() as u32).to_le_bytes())?;
        offset += body.len() as u64;
    }
    for b in &bodies {
        w.write_all(b)?;
    }
    Ok(())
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

    /// 10% in 50 years ↔ 0.002103 per year ↔ 475 years (ESHM20 / EC8
    /// convention).
    #[test]
    fn probability_conversion() {
        let l = LayerInfo {
            period: 0.0,
            annual_poe: 0.002103,
        };
        assert!((l.poe_in(50.0) - 0.10).abs() < 0.001);
        assert!((l.return_period() - 475.0).abs() < 1.0);
        let l2 = LayerInfo {
            period: 0.0,
            annual_poe: 0.000399999,
        };
        assert!((l2.poe_in(50.0) - 0.0198).abs() < 0.001);
    }

    /// GEM GSHM 2023.1 file in the repository (`seismira-data hazard-gem`):
    /// consistent with the values read from the source raster
    /// (v2023_1_pga_475_rock_3min.tif) and with known hazard levels
    /// (2026-12-11; ESHM20 comparison in docs/dogrulama.md on GEM global
    /// hazard).
    #[test]
    fn gem_global_map() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/gem/gshm2023.shaz");
        let m = HazardMap::open(std::fs::read(path).expect("data/gem/gshm2023.shaz")).unwrap();
        assert_eq!(
            m.layers(),
            vec![LayerInfo {
                period: 0.0,
                annual_poe: 0.002103
            }]
        );
        assert_eq!((m.grid.nx, m.grid.ny), (3600, 1500));
        let v = |lon, lat| m.value(0, lon, lat);
        // High hazard: Tokyo, Lima, İzmir; low: Paris; very low but covered:
        // Berlin; not covered: Greenland; sea: Atlantic.
        let near = |x: Option<f64>, want: f64| {
            let x = x.expect("değer yok");
            assert!((x - want).abs() < want * 0.1 + 0.005, "{x} ≠ {want}");
        };
        near(v(139.69, 35.69), 0.61);
        near(v(-77.04, -12.05), 0.58);
        near(v(27.14, 38.42), 0.63);
        near(v(28.98, 41.01), 0.38);
        assert!(v(2.35, 48.85).unwrap() < 0.02);
        assert!(v(13.4, 52.52).unwrap() < 0.002);
        assert!(v(-42.0, 72.0).is_none());
        assert!(v(-30.0, 30.0).is_none());
        // Both sides of the 180° meridian (Fiji, ~178°E / −178°).
        assert!(v(179.9, -17.0).is_some() || v(-179.9, -17.0).is_some());
    }

    #[test]
    fn write_read_interpolate() {
        let grid = Grid {
            west: 29.0,
            south: 40.0,
            step: 0.1,
            nx: 3,
            ny: 2,
        };
        // Row 0 is south: (29.0,40.0)=0.2, (29.1,40.0)=0.4, (29.2,40.0)=none;
        // row 1: 0.3, 0.5, 0.6.
        let a = vec![0.2, 0.4, f32::NAN, 0.3, 0.5, 0.6];
        let b: Vec<f32> = a.iter().map(|v| v * 2.0).collect();
        let pga = LayerInfo {
            period: 0.0,
            annual_poe: 0.002103,
        };
        let sa1 = LayerInfo {
            period: 1.0,
            annual_poe: 0.002103,
        };
        let mut buf = Vec::new();
        write(grid, &[(pga, a), (sa1, b)], zstd, &mut buf).unwrap();
        let m = HazardMap::open(buf).unwrap();
        assert_eq!(m.layers(), vec![pga, sa1]);
        let v = |l, lon, lat| m.value(l, lon, lat);
        assert!((v(0, 29.0, 40.0).unwrap() - 0.2).abs() < 1e-4);
        // Cell centre: mean of the four nodes.
        assert!((v(0, 29.05, 40.05).unwrap() - 0.35).abs() < 1e-4);
        // Missing node: with those present.
        let e = v(0, 29.15, 40.05).unwrap();
        assert!((e - (0.4 + 0.5 + 0.6) / 3.0).abs() < 1e-4, "{e}");
        assert!(v(0, 28.9, 40.0).is_none());
        let u = m.uhs(0.002103, 29.0, 40.0);
        assert_eq!(u.len(), 2);
        assert!((u[1].1 - 0.4).abs() < 1e-4 && u[1].0 == 1.0);
    }
}
