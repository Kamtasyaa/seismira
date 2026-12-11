//! `hazard` komutu: `scripts/fetch_eshm20.py`'nin CSV'sinden tehlike haritası
//! dosyası (`.shaz`, [`seismira_core::hazard`]). Izgara verinin kendisinden:
//! ana bölgenin kafesi (boylam 0,0821339 + k·0,1, enlem j·0,1; 2026-11-27
//! denetlendi). ESHM20'nin ayrı alt modelleri (İspanya'nın güney ve
//! batısındaki adalar, İzlanda) farklı ızgaralarda: kafese ±0,001° içinde
//! oturmayan noktalar atlanır ve sayılır (docs/veri.md "ESHM20").

use anyhow::{Context, Result, bail};
use seismira_core::hazard::{self, Grid, LayerInfo};
use std::collections::BTreeMap;
use std::path::Path;

const STEP: f64 = 0.1;
/// (yıllık olasılık bitleri, periyot bitleri) → (boylam, enlem, g) noktaları.
type Layers = BTreeMap<(u64, u64), Vec<(f64, f64, f32)>>;
/// Ana bölge kafesinin boylam kayması.
const LON_ORIGIN: f64 = 0.0821339;

fn period_of(imt: &str) -> Result<f64> {
    if imt == "PGA" {
        return Ok(0.0);
    }
    let p = imt
        .strip_prefix("SA[")
        .and_then(|s| s.strip_suffix("s]"))
        .with_context(|| format!("şiddet ölçüsü {imt}"))?;
    Ok(p.parse()?)
}

pub fn run(csv_path: &Path, out: &Path) -> Result<()> {
    let mut rdr = csv::Reader::from_path(csv_path)?;
    let mut layers: Layers = BTreeMap::new();
    let (mut w, mut s, mut e, mut n) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    let on_lattice = |lon: f64, lat: f64| {
        let fx = (lon - LON_ORIGIN) / STEP;
        let fy = lat / STEP;
        (fx - fx.round()).abs() < 0.01 && (fy - fy.round()).abs() < 0.01
    };
    let mut off = 0usize;
    for rec in rdr.records() {
        let r = rec?;
        let period = period_of(&r[0])?;
        let poe: f64 = r[1].parse()?;
        let (lon, lat, v): (f64, f64, f32) = (r[2].parse()?, r[3].parse()?, r[4].parse()?);
        if !on_lattice(lon, lat) {
            off += 1;
            continue;
        }
        w = w.min(lon);
        s = s.min(lat);
        e = e.max(lon);
        n = n.max(lat);
        layers
            .entry((poe.to_bits(), period.to_bits()))
            .or_default()
            .push((lon, lat, v));
    }
    if layers.is_empty() {
        bail!("veri yok");
    }
    let grid = Grid {
        west: w,
        south: s,
        step: STEP,
        nx: ((e - w) / STEP).round() as u32 + 1,
        ny: ((n - s) / STEP).round() as u32 + 1,
    };
    let cells = grid.nx as usize * grid.ny as usize;
    let mut out_layers = Vec::new();
    let mut ordered: Vec<_> = layers.into_iter().collect();
    // Önce olasılık (büyükten küçüğe: %10, %2), sonra periyot.
    ordered.sort_by(|a, b| {
        f64::from_bits(b.0.0)
            .total_cmp(&f64::from_bits(a.0.0))
            .then(f64::from_bits(a.0.1).total_cmp(&f64::from_bits(b.0.1)))
    });
    for ((poe, period), pts) in ordered {
        let mut vals = vec![f32::NAN; cells];
        for (lon, lat, v) in pts {
            let fx = (lon - grid.west) / STEP;
            let fy = (lat - grid.south) / STEP;
            if (fx - fx.round()).abs() > 0.01 || (fy - fy.round()).abs() > 0.01 {
                bail!("düzensiz ızgara: {lon} {lat}");
            }
            vals[fy.round() as usize * grid.nx as usize + fx.round() as usize] = v;
        }
        out_layers.push((
            LayerInfo {
                period: f64::from_bits(period),
                annual_poe: f64::from_bits(poe),
            },
            vals,
        ));
    }
    let mut f = std::io::BufWriter::new(std::fs::File::create(out)?);
    hazard::write(
        grid,
        &out_layers,
        |raw| zstd::bulk::compress(raw, 19),
        &mut f,
    )?;
    drop(f);
    println!(
        "{} katman, ızgara {}×{} ({:.3}…{:.3} D, {:.1}…{:.1} K); kafes dışı {off} nokta atlandı; {} ({} bayt)",
        out_layers.len(),
        grid.nx,
        grid.ny,
        w,
        e,
        s,
        n,
        out.display(),
        std::fs::metadata(out)?.len()
    );
    Ok(())
}

/// `hazard-gem` komutu: GEM Küresel Sismik Tehlike Haritası 2023.1
/// (PGA, 50 yılda %10, referans kaya Vs30 760–800 m/s; Zenodo
/// doi:10.5281/zenodo.8409647, CC BY-NC-SA 4.0) GeoTIFF'inden tek katmanlı
/// `.shaz`. Kaynak 3′ (0,05°) ızgara; 2×2 blokların ortalamasıyla 0,1°'ye
/// indirilir (ESHM20 ile aynı adım; GEM README'sine göre raster zaten ~6 km
/// aralıklı noktalardan ters uzaklık ağırlıklı ara değerle üretilmiş).
/// Düğüm = blok merkezi. Kaynağın dikey adımı 0,0499967° (89,99°K…60°G,
/// 3000 satır): düğüm enlemleri tekdüze 0,1° varsayıldığında kayma en çok
/// 0,01° (~1 km; docs/veri.md "GEM küresel tehlike"). Kaynakta nodata =
/// deniz ya da model dışı (ör. Grönland); 0 = karada çok düşük tehlike
/// (Berlin, Moskova, Sahra; poster rengi "0,00–0,01"). Nodata hücreler
/// ortalamaya girmez; dördü de nodata ise düğüm boş. Ortalaması 0 olan dolu
/// düğüm en küçük koda (0,0001 g) yazılır: "kapsamda, çok düşük" ile
/// "veri yok" ayrı kalır.
pub fn run_gem(tif: &Path, out: &Path) -> Result<()> {
    use crate::geotiff::GeoTiff;
    let mut src = GeoTiff::open(tif)?;
    let (w, h) = src.size();
    anyhow::ensure!(
        w % 2 == 0 && h % 2 == 0,
        "ızgara 2×2 bloklara bölünmüyor: {w} × {h}"
    );
    let step = src.cell * 2.0;
    let (nx, ny) = (w / 2, h / 2);
    let grid = Grid {
        west: src.west + step / 2.0,
        south: src.north - f64::from(h) * src.cell_y + step / 2.0,
        step,
        nx,
        ny,
    };
    let mut vals = vec![f32::NAN; nx as usize * ny as usize];
    let mut rows = vec![f32::NAN; w as usize * 2];
    let (mut filled, mut max, mut zero) = (0usize, 0f32, 0usize);
    for by in 0..ny {
        src.rows(by * 2, 2, &mut rows)?;
        // Kaynak satır 0 kuzey; ızgara satırı 0 güney.
        let gy = (ny - 1 - by) as usize;
        for bx in 0..nx as usize {
            let (mut s, mut n) = (0f32, 0u32);
            for v in [
                rows[bx * 2],
                rows[bx * 2 + 1],
                rows[w as usize + bx * 2],
                rows[w as usize + bx * 2 + 1],
            ] {
                if v.is_finite() && v >= 0.0 {
                    s += v;
                    n += 1;
                    if v == 0.0 {
                        zero += 1;
                    }
                }
            }
            if n > 0 {
                let m = s / n as f32;
                vals[gy * nx as usize + bx] = m.max(f32::MIN_POSITIVE);
                filled += 1;
                max = max.max(m);
            }
        }
    }
    let info = LayerInfo {
        period: 0.0,
        annual_poe: 0.002103,
    };
    let mut f = std::io::BufWriter::new(std::fs::File::create(out)?);
    hazard::write(
        grid,
        &[(info, vals)],
        |raw| zstd::bulk::compress(raw, 19),
        &mut f,
    )?;
    drop(f);
    println!(
        "ızgara {nx}×{ny} (adım {step}°, batı {:.3}, güney {:.3}); dolu düğüm {filled}, \
         en büyük {max:.3} g, sıfır kaynak hücre {zero}; {} ({} bayt)",
        grid.west,
        grid.south,
        out.display(),
        std::fs::metadata(out)?.len()
    );
    Ok(())
}
