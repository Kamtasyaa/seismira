//! Tsunami hesabı (Faz 8; docs/bilim.md 7.10): veri yükleme, derinlik
//! pencereleri ve arka plan işi. Bilim seismira-core `tsunami`'de.
//!
//! - Bölgesel pencere (1′, merkez üssü çevresinde): yakın alan tırmanması ve
//!   bölgesel varış süreleri.
//! - Mw ≥ 7,9 (PTWC "okyanus ölçeği"; Akdeniz'de de, docs/bilim.md 7.10): ek olarak küresel 4′ ızgarada varış
//!   süreleri (bölgesel pencere dışındaki kıyı noktaları için).

use crate::compute::MappedRaster;
use seismira_core::cities::City;
use seismira_core::quake::Quake;
use seismira_core::tsunami::{bathy, coast, forecast, trigger};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// İlk uyarının (ve kıyı vurgusunun) başladığı an: JMA hedefi "depremden
/// yaklaşık 3 dakika sonra" (気象庁「津波警報・注意報、津波情報、津波予報に
/// ついて」, 2026-11-23 okundu; PTWC ilk ürünü 3–10 dk, IOC TS 135 Tablo 1).
pub const ISSUE_S: f64 = 180.0;

/// JMA kategorileri (aynı sayfa): 大津波警報 > 3 m, 津波警報 1–3 m,
/// 津波注意報 0,2–1 m.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Category {
    Advisory,
    Warning,
    Major,
}

impl Category {
    /// Renkler: JMA HPColorGuide (2020) Tablo 1-2: 大津波警報 (200,0,255),
    /// 津波警報 (255,40,0), 津波注意報 (250,245,0) (docs/bilim.md 7.2 notu).
    pub fn color(self) -> eframe::egui::Color32 {
        use eframe::egui::Color32;
        match self {
            Self::Major => Color32::from_rgb(200, 0, 255),
            Self::Warning => Color32::from_rgb(255, 40, 0),
            Self::Advisory => Color32::from_rgb(250, 245, 0),
        }
    }

    /// Çeviri anahtarı.
    pub fn key(self) -> &'static str {
        match self {
            Self::Major => "tsunami-cat-major",
            Self::Warning => "tsunami-cat-warning",
            Self::Advisory => "tsunami-cat-advisory",
        }
    }

    pub fn from_height(h: f64) -> Option<Self> {
        if h > 3.0 {
            Some(Self::Major)
        } else if h > 1.0 {
            Some(Self::Warning)
        } else if h >= 0.2 {
            Some(Self::Advisory)
        } else {
            None
        }
    }
}

/// Uygulamayla gelen tsunami verisi.
pub struct TsunamiData {
    bathy: MappedRaster,
    layer: usize,
    pub coast: Vec<coast::CoastPoint>,
}

impl TsunamiData {
    pub fn load(dir: &std::path::Path) -> Result<Arc<Self>, String> {
        let bathy = crate::compute::map_raster(&dir.join(bathy::FILE))?;
        let layer = bathy
            .layer("depth_m")
            .ok_or_else(|| format!("{}: 'depth_m' yok", bathy::FILE))?;
        let path = dir.join(coast::FILE);
        let coast = std::fs::File::open(&path)
            .and_then(|f| coast::read(&mut std::io::BufReader::new(f)))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Arc::new(Self {
            bathy,
            layer,
            coast,
        }))
    }

    /// 1′ pencereyi k × k birleştirerek derinlik (m; NaN kara). Boylamda
    /// sarmal okunur (pencere 180°'yi aşabilir).
    fn window(&self, west: f64, north: f64, w1: u32, h1: u32, k: u32) -> Vec<f32> {
        let g = self.bathy.grid;
        let col0 = ((west - g.west) / g.cell).round() as i64;
        let row0 = ((g.north - north) / g.cell).round() as i64;
        let info = &self.bathy.layers[self.layer];
        let codes = match self
            .bathy
            .window(self.layer, col0, row0, w1, h1, bathy::LAND)
        {
            Ok(c) => c,
            Err(e) => {
                log::error!("derinlik penceresi okunamadı: {e}");
                return Vec::new();
            }
        };
        let (w, h) = ((w1 / k) as usize, (h1 / k) as usize);
        let k = k as usize;
        let mut out = vec![f32::NAN; w * h];
        for y in 0..h {
            for x in 0..w {
                let (mut s, mut n) = (0.0f32, 0u32);
                for dy in 0..k {
                    for dx in 0..k {
                        if let Some(v) = info.value(codes[(y * k + dy) * w1 as usize + x * k + dx])
                        {
                            s += v;
                            n += 1;
                        }
                    }
                }
                if n > 0 {
                    out[y * w + x] = s / n as f32;
                }
            }
        }
        out
    }
}

/// Bir kıyı noktasının gösterilecek sonucu.
#[derive(Clone, Debug)]
pub struct CoastNote {
    pub lon: f64,
    pub lat: f64,
    pub category: Category,
    /// Tahmini en yüksek tırmanma (m); uzak alanda / doğrultu atımlıda `None`
    /// (PTWC tehdit bölgesi, yükseklik tahmin edilmedi).
    pub height: Option<f64>,
    pub eta_s: f64,
    /// En yakın şehir (≤ 50 km) ve ili.
    pub place: Option<(String, String)>,
}

impl TsunamiResult {
    /// Son varış (s; kategorili noktalar).
    pub fn last_eta(&self) -> Option<f64> {
        self.coast
            .iter()
            .map(|c| c.eta_s)
            .filter(|t| t.is_finite())
            .max_by(f64::total_cmp)
    }

    /// İl başına ilk varış (ana göre sıralı). Adsız noktalar atlanır.
    pub fn region_arrivals(&self) -> Vec<RegionArrival> {
        let mut by: std::collections::HashMap<&str, RegionArrival> =
            std::collections::HashMap::new();
        for c in &self.coast {
            let Some((_, region)) = &c.place else {
                continue;
            };
            let e = by.entry(region.as_str()).or_insert(RegionArrival {
                region: region.clone(),
                t: c.eta_s,
                height: c.height,
                category: c.category,
                at: (c.lon, c.lat),
            });
            if c.eta_s < e.t {
                e.t = c.eta_s;
                e.at = (c.lon, c.lat);
            }
            e.height = match (e.height, c.height) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
            e.category = e.category.max(c.category);
        }
        let mut v: Vec<RegionArrival> = by.into_values().collect();
        // Eşit varışta ada göre: HashMap sırası her çağrıda değişir ve
        // bildirim metni her karede yeniden kurulduğu için liste titriyordu
        // (2026-11-23, kullanıcı ekran kaydı).
        v.sort_by(|a, b| a.t.total_cmp(&b.t).then_with(|| a.region.cmp(&b.region)));
        v
    }
}

/// Bir ilin tsunami özeti: ilk varış (s), en yüksek tahmin (m), en yüksek
/// kategori, ilk varışın konumu.
#[derive(Clone, Debug)]
pub struct RegionArrival {
    pub region: String,
    pub t: f64,
    pub height: Option<f64>,
    pub category: Category,
    pub at: (f64, f64),
}

pub struct TsunamiResult {
    pub assessment: trigger::Assessment,
    /// Kategorisi olan kıyı noktaları (varış sırasıyla).
    pub coast: Vec<CoastNote>,
    /// Kıyı şeridi parçaları (`coast` indeksleri): haritada noktalar yerine
    /// kesintisiz bant çizilir ([`coast_links`]).
    pub links: Vec<(u32, u32)>,
}

/// Bant parçası en uzun bu kadar olabilir (km): nokta aralığı ~10 km
/// (kutu seyreltmesi, komşular 5–20 km); daha uzun boşluk açık kalır.
pub const LINK_KM: f64 = 2.2 * coast::SPACING_KM;

/// Kıyı noktalarını şerit parçalarına bağlar: her nokta en yakın iki
/// komşusuna (≤ [`LINK_KM`]). Noktalar kıyı boyunca sıralı olmadığından
/// (kutu seyreltmesi) sıra yerine komşuluk kullanılır; kıyı boyunca iki
/// komşu çoğunlukla en yakın ikisidir. Dar körfezde karşı kıyıya bağlanma
/// olabilir (görsel; hesaba etkisi yok).
pub fn coast_links(coast: &[CoastNote]) -> Vec<(u32, u32)> {
    const CELL: f64 = 0.25; // derece; ≥ LINK_KM enlemde (27,8 km)
    let nx = (360.0 / CELL) as i64;
    // Boylam kovası 360°'de sarmal (180° meridyeni).
    let key = |lon: f64, lat: f64| {
        (
            ((lon / CELL).floor() as i64).rem_euclid(nx),
            (lat / CELL).floor() as i64,
        )
    };
    let mut buckets: std::collections::HashMap<(i64, i64), Vec<u32>> = Default::default();
    for (i, c) in coast.iter().enumerate() {
        buckets.entry(key(c.lon, c.lat)).or_default().push(i as u32);
    }
    let mut out = std::collections::BTreeSet::new();
    for (i, c) in coast.iter().enumerate() {
        let (kx, ky) = key(c.lon, c.lat);
        // Boylam kovası enlemle daralır: LINK_KM'yi kapsayacak kadar komşu.
        let span = (LINK_KM / (111.2 * CELL * c.lat.to_radians().cos().max(0.05))).ceil() as i64;
        let mut near: Vec<(f64, u32)> = Vec::new();
        for dy in -1..=1 {
            for dx in -span..=span {
                let Some(list) = buckets.get(&((kx + dx).rem_euclid(nx), ky + dy)) else {
                    continue;
                };
                for &j in list {
                    if j as usize == i || near.iter().any(|n| n.1 == j) {
                        continue;
                    }
                    let o = &coast[j as usize];
                    let d = seismira_core::geo::distance_km((c.lon, c.lat), (o.lon, o.lat));
                    if d <= LINK_KM {
                        near.push((d, j));
                    }
                }
            }
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        for &(_, j) in near.iter().take(2) {
            let i = i as u32;
            out.insert((i.min(j), i.max(j)));
        }
    }
    out.into_iter().collect()
}

/// Bölgesel pencere yarıçapı (derece): PTWC / NEAMTWS tehdit yarıçapını kapsar.
fn regional_radius_deg(a: trigger::Assessment) -> f64 {
    match a {
        trigger::Assessment::Threat { radius_km: Some(r) } => (r / 111.0 + 2.0).min(14.0),
        _ => 8.0,
    }
}

pub fn run(
    q: &Quake,
    data: &TsunamiData,
    cities: &[City],
    cancel: &AtomicBool,
) -> Option<TsunamiResult> {
    let t0 = std::time::Instant::now();
    let g = data.bathy.grid;
    // Önce kaba değerlendirme (pencere boyutu için): Mw ve derinlikten; deniz
    // denetimi asıl hesapta.
    let pre = trigger::assess(q.mw, q.depth_km, true, q.epicenter);
    let r = regional_radius_deg(pre);
    let cell = g.cell;
    let west =
        ((q.epicenter.0 - r / q.epicenter.1.to_radians().cos().max(0.2)) / cell).floor() * cell;
    let north = ((q.epicenter.1 + r).min(90.0) / cell).ceil() * cell;
    let south = ((q.epicenter.1 - r).max(-90.0) / cell).floor() * cell;
    let w1 = (((2.0 * (q.epicenter.0 - west)) / cell).ceil() as u32).min(g.width);
    let h1 = ((north - south) / cell).round() as u32;
    let depth = data.window(west, north, w1, h1, 1);
    if depth.is_empty() {
        return None;
    }
    let dw = forecast::Depth {
        west,
        north,
        cell,
        width: w1 as usize,
        height: h1 as usize,
        depth: &depth,
        wrap: false,
    };
    let regional = forecast::compute(q, &dw, &data.coast, 6.0 * 3600.0, cancel)?;
    log::info!(
        "tsunami: {:?}, H {:.2} m, d {:.0} m, eğim {:.4}, R0 {:.1} m; bölgesel {} × {} ({} ms)",
        regional.assessment,
        regional.h_max,
        regional.d,
        regional.slope,
        regional.r0,
        w1,
        h1,
        t0.elapsed().as_millis()
    );
    let mut results = regional.coast.clone();
    // Okyanus ölçeği: küresel 4′ varış süreleri, bölgesel pencere dışı.
    if matches!(
        regional.assessment,
        trigger::Assessment::Threat { radius_km: None }
    ) {
        let k = 4;
        let depth4 = data.window(g.west, g.north, g.width, g.height, k);
        if !depth4.is_empty() {
            let dg = forecast::Depth {
                west: g.west,
                north: g.north,
                cell: cell * f64::from(k),
                width: (g.width / k) as usize,
                height: (g.height / k) as usize,
                depth: &depth4,
                wrap: true,
            };
            let global = forecast::compute(q, &dg, &data.coast, 24.0 * 3600.0, cancel)?;
            let have: std::collections::HashSet<usize> = results.iter().map(|c| c.point).collect();
            for c in global.coast {
                if !have.contains(&c.point) {
                    // Uzak alanda yükseklik yok (yakın alan formülü yalnızca
                    // bölgesel pencerede).
                    results.push(forecast::CoastResult { runup_m: None, ..c });
                }
            }
            log::info!(
                "tsunami: küresel 4′ varış ({} ms)",
                t0.elapsed().as_millis()
            );
        }
    }
    let mut coast: Vec<CoastNote> = results
        .iter()
        .filter_map(|c| {
            let category = match c.runup_m {
                Some(h) => Category::from_height(h).or(c.threat.then_some(Category::Advisory)),
                None => c.threat.then_some(Category::Advisory),
            }?;
            if !c.threat && c.runup_m.is_none() {
                return None;
            }
            let p = &data.coast[c.point];
            let place = (p.city_km <= 50.0)
                .then(|| cities.get(p.city as usize))
                .flatten()
                .map(|city| (city.name.clone(), city.admin1.clone()));
            Some(CoastNote {
                lon: f64::from(p.lon),
                lat: f64::from(p.lat),
                category,
                height: c.runup_m.filter(|&h| h >= 0.2),
                eta_s: c.eta_s,
                place,
            })
        })
        .collect();
    coast.sort_by(|a, b| a.eta_s.total_cmp(&b.eta_s));
    let links = coast_links(&coast);
    Some(TsunamiResult {
        assessment: regional.assessment,
        coast,
        links,
    })
}

/// Kıyı noktalarını bölgelere dağıtır: nokta denizde olduğu için çevresinde
/// (≈2, 5, 10 km, 8 yön) ilk kimlikli kara hücresinin bölgesi. Bölge başına
/// (en yüksek kategori, en yüksek tahmin, ilk varış).
pub fn by_region(
    r: &TsunamiResult,
    map: &seismira_core::region::RegionMap<Vec<u8>>,
) -> std::collections::HashMap<seismira_core::region::RegionId, (Category, Option<f64>, f64)> {
    let mut out: std::collections::HashMap<_, (Category, Option<f64>, f64)> = Default::default();
    for c in &r.coast {
        let mut id = 0;
        'search: for km in [0.0, 2.0, 5.0, 10.0] {
            for k in 0..8 {
                let az = f64::from(k) * 45.0;
                let p = seismira_core::geo::destination((c.lon, c.lat), az, km);
                if let Ok(v) = map.id_at(p.0, p.1)
                    && v != 0
                {
                    id = v;
                    break 'search;
                }
                if km == 0.0 {
                    break;
                }
            }
        }
        if id == 0 {
            continue;
        }
        let e = out.entry(id).or_insert((c.category, c.height, c.eta_s));
        e.0 = e.0.max(c.category);
        e.1 = match (e.1, c.height) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        e.2 = e.2.min(c.eta_s);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(lon: f64, lat: f64) -> CoastNote {
        CoastNote {
            lon,
            lat,
            category: Category::Advisory,
            height: None,
            eta_s: 0.0,
            place: None,
        }
    }

    #[test]
    fn il_varislari_sirasi_kararli() {
        let mut coast: Vec<CoastNote> = ["Maule", "Biobío", "Ñuble", "Araucanía", "Valparaíso"]
            .iter()
            .map(|r| CoastNote {
                place: Some(("x".into(), (*r).into())),
                eta_s: 600.0,
                ..note(0.0, 0.0)
            })
            .collect();
        coast[0].eta_s = 300.0;
        let r = TsunamiResult {
            assessment: trigger::Assessment::Threat { radius_km: None },
            coast,
            links: Vec::new(),
        };
        let names = |r: &TsunamiResult| -> Vec<String> {
            r.region_arrivals().into_iter().map(|a| a.region).collect()
        };
        let first = names(&r);
        assert_eq!(
            first,
            ["Maule", "Araucanía", "Biobío", "Valparaíso", "Ñuble"]
        );
        for _ in 0..20 {
            assert_eq!(names(&r), first);
        }
    }

    #[test]
    fn kiyi_seridi_komsulari_baglar() {
        // Doğu–batı kıyı, ~9 km aralık (karışık sırada) + 40 km ötede tek
        // nokta + 180° meridyeninin iki yanı.
        let mut c: Vec<CoastNote> = [3, 0, 2, 1, 4]
            .iter()
            .map(|&k| note(30.0 + 0.1 * f64::from(k), 40.0))
            .collect();
        c.push(note(31.0, 40.0));
        c.push(note(179.95, 0.0));
        c.push(note(-179.95, 0.0));
        let l = coast_links(&c);
        let has = |a: u32, b: u32| l.contains(&(a.min(b), a.max(b)));
        // Kıyı sırası: 1 (30.0), 3 (30.1), 2 (30.2), 0 (30.3), 4 (30.4).
        assert!(has(1, 3) && has(3, 2) && has(2, 0) && has(0, 4));
        assert!(!l.iter().any(|&(a, b)| a == 5 || b == 5), "{l:?}");
        assert!(has(6, 7));
        // Her nokta en çok 2 komşu seçer; seçilen olarak 4'e kadar çıkabilir.
        assert!(l.len() <= 2 * c.len());
    }

    #[test]
    fn jma_kategorileri() {
        assert_eq!(Category::from_height(0.19), None);
        assert_eq!(Category::from_height(0.2), Some(Category::Advisory));
        assert_eq!(Category::from_height(1.0), Some(Category::Advisory));
        assert_eq!(Category::from_height(1.01), Some(Category::Warning));
        assert_eq!(Category::from_height(3.0), Some(Category::Warning));
        assert_eq!(Category::from_height(3.1), Some(Category::Major));
    }
}
