//! Annual mean water table depth of Fan et al. (2017) → `.sras` (single layer
//! `wtd_m`, Vs30 grid). Input: raw int16 output of scripts/gen_fan_wtd.py
//! (centimetres, -32768 no data).
//!
//! LICENCE: free for research purposes only; while the redistribution
//! permission is awaited the output is used only locally (docs/veri.md). It is
//! therefore a file SEPARATE from the other inputs.
//!
//! Quantization: logarithmic 0.1–1000 m (relative step 3.7%). −0.0333/m in Zhu
//! 2017: at 10 m the step is 0.37 m (logit 0.012); below 0.1 m it is clipped to
//! 0.1 (logit difference ≤ 0.003).

use crate::ground_inputs::encode_full;
use crate::vs30::{CODE_LAKE, CODE_NODATA, CODE_OCEAN};
use anyhow::{Result, ensure};
use rayon::prelude::*;
use seismira_core::raster::{self, LayerInfo, Raster, Scale};
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

pub fn layers() -> Vec<LayerInfo> {
    vec![LayerInfo {
        name: "wtd_m".into(),
        scale: Scale::Log,
        n_valid: 251,
        lo: 0.1,
        hi: 1000.0,
    }]
}

pub fn run(raw: &Path, vs30: &Path, output: &Path) -> Result<()> {
    let vs = Raster::open(std::fs::read(vs30)?)?;
    let grid = vs.grid;
    let (w, h) = (grid.width as usize, grid.height as usize);
    let bytes = std::fs::read(raw)?;
    ensure!(
        bytes.len() == 2 * w * h,
        "ham WTD boyutu ızgarayla uyuşmuyor"
    );
    let info = &layers()[0];
    let t = grid.tile as usize;
    let mut water = vec![0u8; w * h];
    for ty in 0..grid.tiles_y() as usize {
        for tx in 0..grid.tiles_x() as usize {
            let tile = vs.tile(0, tx as u32, ty as u32)?;
            for y in 0..t.min(h - ty * t) {
                for x in 0..t.min(w - tx * t) {
                    water[(ty * t + y) * w + tx * t + x] = tile.get(grid.tile, x as u32, y as u32);
                }
            }
        }
    }
    let codes: Vec<u8> = (0..w * h)
        .into_par_iter()
        .map(|i| match water[i] {
            c @ (CODE_OCEAN | CODE_LAKE) => c,
            _ => {
                let v = i16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]]);
                if v == i16::MIN {
                    CODE_NODATA
                } else {
                    info.quantize(f32::from(v) / 100.0)
                }
            }
        })
        .collect();
    let land_missing = (0..w * h)
        .filter(|&i| water[i] < CODE_OCEAN && codes[i] == CODE_NODATA)
        .count();
    println!("WTD'si olmayan kara hücresi (Vs30'da kara): {land_missing}");
    let enc = encode_full(&codes, &grid)?;
    let mut out = BufWriter::new(File::create(output)?);
    raster::write(&mut out, &grid, &layers(), &[enc])?;
    drop(out);
    println!(
        "{}: {:.1} MB",
        output.display(),
        std::fs::metadata(output)?.len() as f64 / 1e6
    );
    Ok(())
}
