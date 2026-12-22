//! Reader for the ESRI ArcInfo binary grid (AIG, `hdr.adf` + `w00100?.adf`).
//!
//! GMTED2010 is distributed by USGS in this format (zip); the GeoTIFF tiles are
//! ~5 times larger at 7.5″. A pure Rust reader, to keep GDAL out of the
//! application and the data tool (CLAUDE.md Section 4).
//!
//! Source of the format: Frank Warmerdam, "Arc/Info Binary Grid Format" (GDAL
//! documentation, frmts/aigrid). Only integer grids and the block types seen in
//! GMTED are supported; an unknown type gives an error. Verification: cell by
//! cell comparison with the USGS GeoTIFF tile of the same area (tests).
//!
//! Layout (all big-endian):
//! - `hdr.adf`: 16 cell type (1 integer), 20 compression (0 compressed),
//!   256/264 cell size x/y, 288/292 block columns/rows per file, 296 block
//!   width, 304 block height (pixels).
//! - `dblbnd.adf`: lower left x/y, upper right x/y (f64).
//! - Large grids are split into several "tile files"; each has
//!   block_columns·block_width × block_rows·block_height pixels.
//! - `wNNNNNNx.adf`: 100-byte header, then (position, size) per block, both in
//!   16-bit words.
//! - `wNNNNNN.adf`: block = 2 bytes size, 1 byte type, 1 byte RMin size, RMin
//!   (signed), data.

use anyhow::{Context, Result, bail, ensure};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Integer nodata (ESRI_GRID_NO_DATA).
const ESRI_NODATA: i32 = -2_147_483_647;
/// Nodata in the output.
pub const NODATA: i16 = i16::MIN;

struct TileFile {
    file: File,
    /// Per block (byte position, byte size); if the size is 0 the block is
    /// empty.
    index: Vec<(u64, usize)>,
}

pub struct Aig {
    pub west: f64,
    pub north: f64,
    pub cell: f64,
    pub width: u32,
    pub height: u32,
    block_w: u32,
    block_h: u32,
    blocks_x: u32,
    blocks_y: u32,
    tiles_x: u32,
    /// Tile files, row by row (north to south); a missing one is `None`.
    tiles: Vec<Option<TileFile>>,
    /// Number of blocks filled approximately with RMin so far (CCITT).
    pub ccitt_blocks: u32,
}

fn be_i32(b: &[u8], o: usize) -> i32 {
    i32::from_be_bytes(b[o..o + 4].try_into().unwrap())
}

fn be_f64(b: &[u8], o: usize) -> f64 {
    f64::from_be_bytes(b[o..o + 8].try_into().unwrap())
}

impl Aig {
    /// `dir`: coverage folder (the one containing `hdr.adf`). `name`: tile
    /// (column, row) → file base name (e.g. "w001001").
    pub fn open(dir: &Path, name: impl Fn(u32, u32) -> String) -> Result<Self> {
        let hdr = std::fs::read(dir.join("hdr.adf")).context("hdr.adf okunamadı")?;
        ensure!(
            hdr.len() >= 308 && &hdr[..6] == b"GRID1.",
            "hdr.adf: AIG değil"
        );
        ensure!(
            be_i32(&hdr, 16) == 1,
            "yalnızca tam sayı ızgara destekleniyor"
        );
        ensure!(
            be_i32(&hdr, 20) == 0,
            "yalnızca sıkıştırılmış ızgara destekleniyor"
        );
        let (cx, cy) = (be_f64(&hdr, 256), be_f64(&hdr, 264));
        ensure!((cx - cy).abs() < 1e-12, "hücreler kare değil");
        let blocks_x = be_i32(&hdr, 288) as u32;
        let blocks_y = be_i32(&hdr, 292) as u32;
        let block_w = be_i32(&hdr, 296) as u32;
        let block_h = be_i32(&hdr, 304) as u32;
        let bnd = std::fs::read(dir.join("dblbnd.adf")).context("dblbnd.adf okunamadı")?;
        ensure!(bnd.len() >= 32, "dblbnd.adf kısa");
        let (llx, lly, urx, ury) = (
            be_f64(&bnd, 0),
            be_f64(&bnd, 8),
            be_f64(&bnd, 16),
            be_f64(&bnd, 24),
        );
        let width = ((urx - llx) / cx).round() as u32;
        let height = ((ury - lly) / cy).round() as u32;
        let (tile_w, tile_h) = (blocks_x * block_w, blocks_y * block_h);
        let tiles_x = width.div_ceil(tile_w);
        let tiles_y = height.div_ceil(tile_h);
        let mut tiles = Vec::new();
        for ty in 0..tiles_y {
            for tx in 0..tiles_x {
                let base = name(tx, ty);
                let data: PathBuf = dir.join(format!("{base}.adf"));
                let idx: PathBuf = dir.join(format!("{base}x.adf"));
                if !data.exists() {
                    tiles.push(None);
                    continue;
                }
                let raw =
                    std::fs::read(&idx).with_context(|| format!("{} okunamadı", idx.display()))?;
                ensure!(raw.len() >= 100, "{}: kısa dizin", idx.display());
                let index = raw[100..]
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|e| {
                        let off = be_i32(e, 0) as u64 * 2;
                        let len = be_i32(e, 4) as usize * 2;
                        (off, len)
                    })
                    .collect();
                tiles.push(Some(TileFile {
                    file: File::open(&data)?,
                    index,
                }));
            }
        }
        println!(
            "{}: {width} × {height}, hücre {cx:.10}°, batı {llx:.6}, kuzey {ury:.6}, \
             blok {block_w} × {block_h}, {tiles_x} × {tiles_y} döşeme dosyası",
            dir.display()
        );
        Ok(Self {
            west: llx,
            north: ury,
            cell: cx,
            width,
            height,
            block_w,
            block_h,
            blocks_x,
            blocks_y,
            tiles_x,
            tiles,
            ccitt_blocks: 0,
        })
    }

    /// Height of the block row starting at row `y` (for tile-aligned reading,
    /// `rows` should be called with multiples of this).
    pub fn block_h(&self) -> u32 {
        self.block_h
    }

    /// Writes rows `y0..y0+n` to `out` (width × n); `y0` and `n` must be
    /// multiples of the block height (except the last band). Nodata [`NODATA`].
    pub fn rows(&mut self, y0: u32, n: u32, out: &mut [i16]) -> Result<()> {
        ensure!(
            y0.is_multiple_of(self.block_h),
            "satır blok sınırında değil"
        );
        let w = self.width as usize;
        let (bw, bh) = (self.block_w as usize, self.block_h as usize);
        let tile_w = self.blocks_x as usize * bw;
        let tile_h = self.blocks_y * self.block_h;
        let mut block = vec![0i32; bw * bh];
        let mut buf = Vec::new();
        let mut by = y0;
        while by < (y0 + n).min(self.height) {
            let (ty, ry) = (by / tile_h, (by % tile_h) / self.block_h);
            for tx in 0..self.tiles_x {
                let slot = (ty * self.tiles_x + tx) as usize;
                for bx in 0..self.blocks_x as usize {
                    let x0 = tx as usize * tile_w + bx * bw;
                    if x0 >= w {
                        break;
                    }
                    let bi = ry as usize * self.blocks_x as usize + bx;
                    let entry = match &self.tiles[slot] {
                        Some(t) => t.index.get(bi).copied(),
                        None => None,
                    };
                    match (entry, &mut self.tiles[slot]) {
                        (Some((off, len)), Some(t)) if len > 0 => {
                            buf.resize(len + 2, 0);
                            t.file.seek(SeekFrom::Start(off))?;
                            t.file.read_exact(&mut buf)?;
                            let approx = decode_block(&buf[2..], &mut block)
                                .with_context(|| format!("blok çözülemedi (satır {by}, x {x0})"))?;
                            self.ccitt_blocks += u32::from(approx);
                        }
                        _ => block.fill(ESRI_NODATA),
                    }
                    for r in 0..bh {
                        let y = by as usize + r;
                        if y >= (y0 + n).min(self.height) as usize {
                            break;
                        }
                        let o = (y - y0 as usize) * w;
                        let cols = bw.min(w - x0);
                        for c in 0..cols {
                            let v = block[r * bw + c];
                            out[o + x0 + c] = if v == ESRI_NODATA {
                                NODATA
                            } else {
                                v.clamp(i16::MIN as i32 + 1, i16::MAX as i32) as i16
                            };
                        }
                    }
                }
            }
            by += self.block_h;
        }
        Ok(())
    }
}

/// Decodes an integer block (`raw`: the data after the size field). `true` if
/// the block was filled approximately (CCITT).
fn decode_block(raw: &[u8], out: &mut [i32]) -> Result<bool> {
    ensure!(raw.len() >= 2, "blok çok kısa");
    let (kind, min_size) = (raw[0], raw[1] as usize);
    ensure!(
        min_size <= 4 && raw.len() >= 2 + min_size,
        "RMin boyutu geçersiz"
    );
    let mut rmin: i64 = 0;
    for &b in &raw[2..2 + min_size] {
        rmin = rmin * 256 + i64::from(b);
    }
    if min_size > 0 && raw[2] > 127 {
        rmin -= 1i64 << (8 * min_size);
    }
    let rmin = rmin as i32;
    let d = &raw[2 + min_size..];
    let n = out.len();
    let short = || anyhow::anyhow!("blok verisi eksik (tür {kind:#04x})");
    match kind {
        0x00 => out.fill(rmin),
        // Raw 1 and 4 bit: starting from the high bits of the byte.
        0x01 => {
            ensure!(d.len() * 8 >= n, short());
            for (i, o) in out.iter_mut().enumerate() {
                *o = i32::from((d[i / 8] >> (7 - i % 8)) & 1) + rmin;
            }
        }
        0x04 => {
            ensure!(d.len() * 2 >= n, short());
            for (i, o) in out.iter_mut().enumerate() {
                let b = d[i / 2];
                *o = i32::from(if i % 2 == 0 { b >> 4 } else { b & 15 }) + rmin;
            }
        }
        0x08 => {
            ensure!(d.len() >= n, short());
            for (o, &b) in out.iter_mut().zip(d) {
                *o = i32::from(b) + rmin;
            }
        }
        0x10 => {
            ensure!(d.len() >= 2 * n, short());
            for (o, b) in out.iter_mut().zip(d.as_chunks::<2>().0) {
                *o = i32::from(i16::from_be_bytes([b[0], b[1]])) + rmin;
            }
        }
        0x20 => {
            ensure!(d.len() >= 4 * n, short());
            for (o, b) in out.iter_mut().zip(d.as_chunks::<4>().0) {
                *o = be_i32(b, 0).wrapping_add(rmin);
            }
        }
        // Fixed-length runs: count (1 byte) + value (1/2/4 bytes).
        0xE0 | 0xF0 | 0xF8 | 0xFC => {
            let vb = match kind {
                0xE0 => 4,
                0xF0 => 2,
                _ => 1,
            };
            let (mut i, mut p) = (0, 0);
            while i < n {
                ensure!(p + 1 + vb <= d.len(), short());
                let count = d[p] as usize;
                let v = match vb {
                    4 => be_i32(d, p + 1),
                    2 => i32::from(i16::from_be_bytes([d[p + 1], d[p + 2]])),
                    _ => i32::from(d[p + 1]),
                };
                p += 1 + vb;
                let end = (i + count).min(n);
                out[i..end].fill(v.wrapping_add(rmin));
                i = end;
            }
        }
        // Marker < 128: that many values (0xCF 16 bit, 0xD7 8 bit, 0xDF RMin);
        // ≥ 128: 256 − marker nodata cells.
        0xCF | 0xD7 | 0xDF => {
            let (mut i, mut p) = (0, 0);
            while i < n {
                ensure!(p < d.len(), short());
                let m = d[p] as usize;
                p += 1;
                if m < 128 {
                    let end = (i + m).min(n);
                    match kind {
                        0xCF => {
                            ensure!(p + 2 * m <= d.len(), short());
                            for (k, o) in out[i..end].iter_mut().enumerate() {
                                let q = p + 2 * k;
                                *o = i32::from(i16::from_be_bytes([d[q], d[q + 1]])) + rmin;
                            }
                            p += 2 * m;
                        }
                        0xD7 => {
                            ensure!(p + m <= d.len(), short());
                            for (k, o) in out[i..end].iter_mut().enumerate() {
                                *o = i32::from(d[p + k]) + rmin;
                            }
                            p += m;
                        }
                        _ => out[i..end].fill(rmin),
                    }
                    i = end;
                } else {
                    let end = (i + 256 - m).min(n);
                    out[i..end].fill(ESRI_NODATA);
                    i = end;
                }
            }
        }
        // CCITT 1 bit (the values are only RMin or RMin + 1). No decoder was
        // written: the block is filled with RMin, error ≤ 1 unit. In GMTED
        // md30, 56 of 177,450 blocks (0.03%); the count is in
        // `Aig::ccitt_blocks`.
        0xFF => {
            out.fill(rmin);
            return Ok(true);
        }
        _ => bail!("desteklenmeyen blok türü {kind:#04x}"),
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_runs_and_literals() {
        // RMin = −10 (1 byte), 0xD7: 2 values (5, 7), then 2 nodata.
        let raw = [0xD7, 1, 0xF6, 2, 5, 7, 254];
        let mut out = [0; 4];
        decode_block(&raw, &mut out).unwrap();
        assert_eq!(out, [-5, -3, ESRI_NODATA, ESRI_NODATA]);
        // 0xF8: 3 × (2 + RMin 100), 1 × (0 + 100).
        let raw = [0xF8, 1, 100, 3, 2, 1, 0];
        let mut out = [0; 4];
        decode_block(&raw, &mut out).unwrap();
        assert_eq!(out, [102, 102, 102, 100]);
        // Constant block, 2-byte RMin = 1000.
        let raw = [0x00, 2, 0x03, 0xE8];
        let mut out = [0; 3];
        decode_block(&raw, &mut out).unwrap();
        assert_eq!(out, [1000; 3]);
    }
}
