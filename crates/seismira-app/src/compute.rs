//! Arka plan hesabı: şehir başına sarsıntı ve varış zamanları, ardından
//! sarsıntı ızgarası (önce kaba, sonra ince; CLAUDE.md Bölüm 11).
//!
//! Arayüz iş parçacığı beklemez (CLAUDE.md Bölüm 11): hesap ayrı bir iş
//! parçacığında yapılır, sonuç kanalla gelir. Parametre değişince eski iş
//! `cancel` bayrağıyla anında durdurulur.

use seismira_core::cities::City;
use seismira_core::exposure::Exposure;
use seismira_core::quake::Quake;
use seismira_core::shaking::{Scenario, SiteResult};
use seismira_core::site::{Site, Vs30Map};
use seismira_core::slab::Slab2;
use seismira_core::traveltime::TravelTimes;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// Vs30 haritası (dosya belleğe eşlenir; yalnızca gereken döşemeler okunur).
pub type Vs30 = Vs30Map<memmap2::Mmap>;

/// Kritik tesis dosyası (OSM, ODbL; [`seismira_core::infra`]), belleğe eşli.
pub type InfraMap = seismira_core::infra::InfraFile<memmap2::Mmap>;

/// `data/infra/infra.sinf`'i belleğe eşler (yalnızca dizin okunur).
pub fn load_infra(path: &std::path::Path) -> Result<Arc<InfraMap>, String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(err)?;
    // SAFETY: load_vs30 ile aynı (salt okunur veri dosyası).
    #[allow(unsafe_code)]
    let map = unsafe { memmap2::Mmap::map(&file) }.map_err(err)?;
    seismira_core::infra::InfraFile::open(map)
        .map(Arc::new)
        .map_err(err)
}

/// Depremin çevresindeki kritik tesisler ve tahminleri (en yüksek PGA'dan).
pub struct InfraResults {
    pub facilities: Vec<seismira_core::infra::Facility>,
    /// Model sınırı içindekiler; `index` `facilities`'e gösterir.
    pub assessed: Vec<seismira_core::infra::Assessed>,
}

/// Yol ağı dosyası (OSM, ODbL; [`seismira_core::roads`]), belleğe eşli.
pub type RoadMap = seismira_core::roads::RoadFile<memmap2::Mmap>;

/// `data/roads/roads.sroad`'u belleğe eşler (yalnızca dizin okunur).
pub fn load_roads(path: &std::path::Path) -> Result<Arc<RoadMap>, String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(err)?;
    // SAFETY: load_vs30 ile aynı (salt okunur veri dosyası).
    #[allow(unsafe_code)]
    let map = unsafe { memmap2::Mmap::map(&file) }.map_err(err)?;
    seismira_core::roads::RoadFile::open(map)
        .map(Arc::new)
        .map_err(err)
}

/// Bir şehrin en yakın hastaneye süresi (önce / sonra).
#[derive(Clone, Copy, Debug)]
pub struct CityAccess {
    /// `Datasets::cities` sırası.
    pub city: usize,
    pub access: seismira_core::roads::Access,
}

/// Yol kapanması ve hastaneye erişim ([`seismira_core::roads`]).
pub struct RoadResults {
    /// Depremin çevresindeki yol kenarları ve değerlendirmeleri (aynı sıra).
    pub edges: Vec<seismira_core::roads::Edge>,
    pub states: Vec<seismira_core::roads::EdgeState>,
    /// Model sınırı içindeki, yola bağlanabilen şehirler.
    pub cities: Vec<CityAccess>,
    /// Hesaba giren hastane sayısı (yola bağlanabilen).
    pub hospitals: usize,
    /// Yol ağı ölçüsü (km): hastaneye ulaşan, süresi uzayan, kopan.
    pub km_reachable: f64,
    pub km_delayed: f64,
    pub km_cut: f64,
    /// Zemin yenilmesi hesaba girdi mi (zemin verisi yoksa yalnızca köprü /
    /// tünel).
    pub ground: bool,
}

/// GEM kırılganlık eğrileri. Hazırlanması ~1,7 s sürdüğü için açılışta arka
/// planda yüklenir (docs/inceleme bulgu 4; CLAUDE.md Bölüm 11). İç değer
/// `None`: GEM paketi yok ya da okunamadı. Hesap iş parçacığı gerekirse
/// dolmasını bekler ([`std::sync::OnceLock::wait`]); arayüz beklemez.
pub type GemSlot = Arc<std::sync::OnceLock<Option<Arc<seismira_core::damage::VulnCurves>>>>;

/// GEM verisi olmayan (dolu, boş) yuva.
#[cfg(test)]
pub fn gem_none() -> GemSlot {
    Arc::new(std::sync::OnceLock::from(None))
}

/// GEM eğrilerini arka planda yükler; dosya yoksa yuva hemen `None` ile dolar.
pub fn load_gem(path: std::path::PathBuf) -> GemSlot {
    let slot: GemSlot = Arc::new(std::sync::OnceLock::new());
    let s = slot.clone();
    let spawned = std::thread::Builder::new()
        .name("gem-eğrileri".into())
        .spawn(move || {
            let started = std::time::Instant::now();
            let v = std::fs::File::open(&path)
                .and_then(|f| {
                    seismira_core::vulnerability::VulnModel::read(&mut std::io::BufReader::new(f))
                })
                .map(|m| Arc::new(seismira_core::damage::VulnCurves::new(&m)))
                .inspect(|_| log::info!("GEM eğrileri hazır ({:.0?})", started.elapsed()))
                .inspect_err(|e| {
                    log::info!(
                        "{}: {e} (GEM paketi yok; Avrupa dışı hasar gösterilmez)",
                        path.display()
                    )
                })
                .ok();
            let _ = s.set(v);
        });
    if spawned.is_err() {
        let _ = slot.set(None);
    }
    slot
}

/// Bölge kimliği rasterı ve bölge bilgileri (Natural Earth Admin-1).
pub struct Regions {
    pub map: seismira_core::region::RegionMap<Vec<u8>>,
    pub infos: Vec<seismira_core::region::RegionInfo>,
    /// Sınır halkaları (`admin1.sout`, ~6 MB): ilk gerektiğinde arka
    /// planda açılır.
    outlines_path: std::path::PathBuf,
    outlines: std::sync::OnceLock<Option<seismira_core::region::Outlines>>,
    /// İkinci düzey: Türkiye ilçeleri (`data/districts/`, geoBoundaries / OSM,
    /// ODbL; yoksa `None`). `.sreg`'de `iso` bağlı olduğu ilin kodudur.
    pub districts: Option<Arc<Regions>>,
}

impl Regions {
    /// `data/regions/admin1.sras` + `.sreg` (küçük: ~3,5 MB, belleğe alınır)
    /// ve varsa ilçeler (`data/districts/districts_tr.*`, ~1 MB; ODbL, ayrı
    /// klasör).
    pub fn load(dir: &std::path::Path) -> Result<Arc<Self>, String> {
        let mut r = Self::load_named(dir, "admin1")?;
        r.districts = Self::load_named(&dir.with_file_name("districts"), "districts_tr")
            .inspect_err(|e| log::info!("ilçe verisi yok: {e}"))
            .ok()
            .map(Arc::new);
        Ok(Arc::new(r))
    }

    fn load_named(dir: &std::path::Path, stem: &str) -> Result<Self, String> {
        let raster = dir.join(format!("{stem}.sras"));
        let info = dir.join(format!("{stem}.sreg"));
        let err = |p: &std::path::Path, e: std::io::Error| format!("{}: {e}", p.display());
        let map = std::fs::read(&raster)
            .and_then(seismira_core::region::RegionMap::open)
            .map_err(|e| err(&raster, e))?;
        let infos = std::fs::File::open(&info)
            .and_then(|f| seismira_core::region::read_infos(&mut std::io::BufReader::new(f)))
            .map_err(|e| err(&info, e))?;
        Ok(Self {
            map,
            infos,
            outlines_path: dir.join(format!("{stem}.sout")),
            outlines: std::sync::OnceLock::new(),
            districts: None,
        })
    }

    /// Sınır halkaları (ilk çağrıda dosyadan okunur; arayüz iş parçacığında
    /// çağrılmamalı).
    pub fn outlines(&self) -> Option<&seismira_core::region::Outlines> {
        self.outlines
            .get_or_init(|| {
                let started = std::time::Instant::now();
                let r = std::fs::File::open(&self.outlines_path)
                    .and_then(|f| {
                        seismira_core::region::read_outlines(&mut std::io::BufReader::new(f))
                    })
                    .inspect_err(|e| log::error!("{}: {e}", self.outlines_path.display()))
                    .ok();
                log::info!(
                    "bölge sınırları okundu ({} ms)",
                    started.elapsed().as_millis()
                );
                r
            })
            .as_ref()
    }

    pub fn info(
        &self,
        id: seismira_core::region::RegionId,
    ) -> Option<&seismira_core::region::RegionInfo> {
        self.infos.get(usize::from(id).checked_sub(1)?)
    }
}

/// Belleğe eşlenmiş bir `.sras` rasterı.
pub type MappedRaster = seismira_core::raster::Raster<memmap2::Mmap>;

pub(crate) fn map_raster(path: &std::path::Path) -> Result<MappedRaster, String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(err)?;
    // SAFETY: load_vs30 ile aynı (salt okunur veri dosyası).
    #[allow(unsafe_code)]
    let map = unsafe { memmap2::Mmap::map(&file) }.map_err(err)?;
    MappedRaster::open(map).map_err(err)
}

/// Zemin yenilmesi girdileri (Faz 7; docs/bilim.md 7.9): sıvılaşmanın
/// önceden hesaplanmış zemin kısmı (`data/ground/liq_static.sras`,
/// `seismira-data liq-static`) belleğe eşlenir, yalnızca deprem alanının
/// döşemeleri okunur.
///
/// Heyelan (`ls_static.sras`, `seismira-data ls-static`) isteğe bağlıdır:
/// yoksa (ör. litoloji izni gelmediği için dağıtılan pakette) heyelan
/// katmanı gösterilmez.
pub struct Ground {
    liq: MappedRaster,
    /// liq_x, liq_xf (yoksa `None`: yalnızca kaba kod), liq_cls.
    layers: (usize, Option<usize>, usize),
    /// Heyelan: raster ve ls_a, ls_q0–3 katmanları.
    landslide: Option<(MappedRaster, [usize; 5])>,
}

/// İki rasterın ızgarası aynı mı (pencereler hizalı olmalı)?
fn same_grid(r: &seismira_core::raster::Grid, g: &seismira_core::raster::Grid) -> bool {
    r.west == g.west
        && r.north == g.north
        && r.cell == g.cell
        && r.width == g.width
        && r.height == g.height
}

impl Ground {
    /// `vs30`: ızgaraların aynı olduğu denetlenir (pencereler hizalı olmalı).
    pub fn load(dir: &std::path::Path, vs30: &Vs30) -> Result<Arc<Self>, String> {
        use seismira_core::groundfailure::static_layer;
        let liq = map_raster(&dir.join(static_layer::FILE))?;
        let (r, g) = (liq.grid, vs30.grid());
        if !same_grid(&r, &g) {
            return Err(format!(
                "{} Vs30 ızgarasıyla aynı değil",
                static_layer::FILE
            ));
        }
        let need = |n: &str| {
            liq.layer(n)
                .ok_or_else(|| format!("{}: '{n}' katmanı yok", static_layer::FILE))
        };
        let layers = (need("liq_x")?, liq.layer("liq_xf"), need("liq_cls")?);
        let landslide = match Self::load_landslide(dir, &g) {
            Ok(l) => Some(l),
            Err(e) => {
                log::warn!("heyelan katmanı yok: {e}");
                None
            }
        };
        Ok(Arc::new(Self {
            liq,
            layers,
            landslide,
        }))
    }

    fn load_landslide(
        dir: &std::path::Path,
        g: &seismira_core::raster::Grid,
    ) -> Result<(MappedRaster, [usize; 5]), String> {
        use seismira_core::groundfailure::landslide_static as ls;
        let r = map_raster(&dir.join(ls::FILE))?;
        if !same_grid(&r.grid, g) {
            return Err(format!("{} Vs30 ızgarasıyla aynı değil", ls::FILE));
        }
        let want = ls::layers();
        let mut idx = [0usize; 5];
        for (k, info) in want.iter().enumerate() {
            let li = r
                .layer(&info.name)
                .ok_or_else(|| format!("{}: '{}' katmanı yok", ls::FILE, info.name))?;
            if r.layers[li] != *info {
                return Err(format!("{}: '{}' kodlaması farklı", ls::FILE, info.name));
            }
            idx[k] = li;
        }
        Ok((r, idx))
    }

    pub fn has_landslide(&self) -> bool {
        self.landslide.is_some()
    }

    /// Alan penceresinde heyelan kaplaması; katman yoksa ya da okuma
    /// hatasında `None`.
    fn landslide(
        &self,
        shake: &seismira_core::grid::ShakeGrid,
        domain: &seismira_core::grid::Domain,
        step: u32,
        cancel: &AtomicBool,
    ) -> Option<seismira_core::groundfailure::landslide_grid::LandslideGrid> {
        use seismira_core::groundfailure::landslide_grid::{StaticInputs, compute};
        use seismira_core::groundfailure::landslide_static::MASKED;
        let (r, idx) = self.landslide.as_ref()?;
        let read = |li: usize| -> Option<Vec<u8>> {
            r.window(li, domain.col0, domain.row0, domain.w, domain.h, MASKED)
                .inspect_err(|e| log::error!("heyelan katmanı okunamadı: {e}"))
                .ok()
        };
        let a = read(idx[0])?;
        let q: Vec<Vec<u8>> = idx[1..].iter().map(|&li| read(li)).collect::<Option<_>>()?;
        let inputs = StaticInputs {
            a: &a,
            q: [&q[0], &q[1], &q[2], &q[3]],
        };
        compute(shake, domain, step, &inputs, cancel)
    }

    /// Alan penceresinde sıvılaşma kaplaması; okuma hatasında `None`
    /// (günlüğe yazılır).
    fn liquefaction(
        &self,
        shake: &seismira_core::grid::ShakeGrid,
        domain: &seismira_core::grid::Domain,
        step: u32,
        mw: f64,
        cancel: &AtomicBool,
    ) -> Option<seismira_core::groundfailure::liquefaction_grid::LiquefactionGrid> {
        use seismira_core::groundfailure::liquefaction_grid::{Inputs, StaticInputs, compute};
        use seismira_core::groundfailure::static_layer::MASKED;
        let read = |li: usize| -> Option<Vec<u8>> {
            self.liq
                .window(li, domain.col0, domain.row0, domain.w, domain.h, MASKED)
                .inspect_err(|e| log::error!("sıvılaşma katmanı okunamadı: {e}"))
                .ok()
        };
        let (ix, ifine, icls) = self.layers;
        let x = read(ix)?;
        let fine = match ifine {
            Some(li) => Some(read(li)?),
            None => None,
        };
        let cls = read(icls)?;
        let inputs = Inputs::Static(StaticInputs {
            x: &x,
            fine: fine.as_deref(),
            cls: &cls,
        });
        compute(shake, domain, step, mw, &inputs, cancel)
    }
}

/// Bir bölgenin sonucu: ızgara özeti ve bölgedeki en güçlü sarsılan şehir.
#[derive(Clone, Copy, Debug)]
pub struct RegionResult {
    pub summary: seismira_core::region::RegionSummary,
    pub best_city: Option<usize>,
}

/// `data/vs30/vs30.sras` dosyasını açar.
pub fn load_vs30(path: &std::path::Path) -> Result<Arc<Vs30>, String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(err)?;
    // SAFETY: dosya yalnızca okunur ve uygulama çalışırken değiştirilmesi
    // beklenmez (veri klasörü). Değişirse en kötü durumda okunan döşeme
    // bozuk görünür; zstd çözümü ve boyut denetimi bunu hata olarak döndürür.
    #[allow(unsafe_code)]
    let map = unsafe { memmap2::Mmap::map(&file) }.map_err(err)?;
    Vs30Map::open(map).map(Arc::new).map_err(err)
}

/// Bir depremin tüm şehirler için sonuçları (şehir listesiyle aynı sıra).
pub struct CityResults {
    pub sites: Vec<SiteResult>,
    /// Hissedilme sınırı (derece); halkalar ötesinde soluk çizilir.
    pub felt_radius_deg: Option<f64>,
    /// Varsayımsal erken uyarının ilk istasyon uzaklığı (km): açık denizde
    /// en yakın kara ([`seismira_core::warning::first_station_km`]).
    pub station_km: f64,
    /// Yer hareketi modelinin mesafe sınırı (Rrup eş-uzaklık eğrisi);
    /// ötesinde şiddet gösterilmez (Bölüm 7.4 "model dışı").
    pub model_limit: Option<Vec<(f64, f64)>>,
}

/// Tahmini bina hasarı (Faz 6): bölgeler (kimliğe göre sıralı) ve
/// şehirler (şehir listesiyle aynı sıra; bulunduğu bölgenin bina karışımıyla
/// hasar durumu ORANLARI: medyan, −1τ, +1τ).
pub struct DamageResults {
    pub regions: Vec<seismira_core::damage::RegionDamage>,
    pub cities: Vec<Option<[seismira_core::exposure::Damage; 3]>>,
    /// GEM ortalama kayıp oranı (Faz 9; ESRM20 stoku OLMAYAN bölgeler,
    /// kimliğe göre sıralı).
    pub losses: Vec<seismira_core::damage::RegionLoss>,
}

impl DamageResults {
    pub fn region(
        &self,
        id: seismira_core::region::RegionId,
    ) -> Option<&seismira_core::damage::RegionDamage> {
        self.regions
            .binary_search_by_key(&id, |r| r.id)
            .ok()
            .map(|i| &self.regions[i])
    }

    pub fn loss(
        &self,
        id: seismira_core::region::RegionId,
    ) -> Option<&seismira_core::damage::RegionLoss> {
        self.losses
            .binary_search_by_key(&id, |r| r.id)
            .ok()
            .map(|i| &self.losses[i])
    }
}

/// Arka plan işinin ürettiği sonuçlar (geliş sırasıyla).
pub enum JobMsg {
    Cities(CityResults),
    /// Sarsıntı ızgarası (önce kaba ön sonuç, sonra ince; sonraki öncekinin yerine geçer).
    /// İlçe sonuçları (ince geçişte, `Regions`'tan önce gelir).
    Districts(Vec<RegionResult>),
    /// Izgara ve ince mi (false: kaba ön sonuç).
    Grid(Arc<seismira_core::grid::ShakeGrid>, bool),
    /// İnce ızgaradan bölge özetleri (kimliğe göre sıralı) ve bu
    /// bölgelerin sınır geometrisi.
    Regions(Vec<RegionResult>, Option<Arc<crate::map::RegionLines>>),
    /// Bölge özetlerinden sonra gelir (hesap daha uzun).
    Damage(DamageResults),
    /// Zemin yenilmesi (önce sıvılaşma, sonra heyelan): bölge özetleri ve
    /// haritadaki kırmızı kareler.
    GroundFailure {
        kind: GroundKind,
        regions: Vec<RegionGroundFailure>,
        boxes: Vec<GroundBox>,
    },
    /// Tsunami tahmini (ayrı iş parçacığından).
    Tsunami(crate::tsunami::TsunamiResult),
    /// Kullanıcının bina envanteri (hasardan sonra).
    Inventory(InventoryResults),
    /// Kritik tesisler (şehirlerden hemen sonra).
    Infra(Arc<InfraResults>),
    /// Yol kapanması ve hastaneye erişim (zemin yenilmesinden sonra).
    Roads(Arc<RoadResults>),
}

/// Zemin yenilmesi türü.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroundKind {
    Liquefaction = 0,
    Landslide = 1,
}

impl GroundKind {
    pub const ALL: [GroundKind; 2] = [GroundKind::Liquefaction, GroundKind::Landslide];

    /// Çizimde hücrenin sayıldığı en küçük kaplama (USGS görüntüleme
    /// ayarının ilk sınıf sınırı: `zhu_2017_general.ini` 0,005,
    /// `jessee_2018.ini` 0,002). Bölge kartında ilk karenin anı için.
    pub fn min_coverage(self) -> f32 {
        match self {
            GroundKind::Liquefaction => 0.005,
            GroundKind::Landslide => 0.002,
        }
    }

    /// Bir kutunun kare olarak gösterileceği toplam etkilenen alan (km²):
    /// USGS Ground Failure'ın olay düzeyi SARI uyarı eşiği
    /// (groundfailure `utilities.py::get_alert`, main dalı, 2026-11-23
    /// okundu: hazbinLQ = 10, 100, 1000; hazbinLS = 1, 10, 100 km²). Yani
    /// kutu tek başına USGS'te sarı uyarı düzeyine ulaşıyorsa kare çıkar.
    pub fn box_threshold_km2(self) -> f64 {
        match self {
            GroundKind::Liquefaction => 10.0,
            GroundKind::Landslide => 1.0,
        }
    }
}

/// Kutunun kenarı (km; Bölüm 2.6, docs/arayuz.md "kırmızı kareler").
pub const BOX_KM: f64 = 25.0;

/// Tür başına en çok bu kadar kare (eşiği geçenlerin en riskli olanları).
/// Sabit eşik depreme göre ya halı gibi onlarca kare ya da hiç kare
/// veriyordu (2026-11-23 ölçümü, docs/arayuz.md).
pub const MAX_BOXES: usize = 6;

/// Haritadaki bir kırmızı kare: sabit kutu ızgarasının bir kutusu.
#[derive(Clone, Copy, Debug)]
pub struct GroundBox {
    /// Batı, kuzey, doğu, güney (derece).
    pub bounds: [f64; 4],
    /// Kutuda kaplaması çizim eşiğini geçen hücrelerde sarsıntının ilk
    /// bittiği an (s): kare bu anda belirir.
    pub t: f64,
    /// Kutudaki en yüksek kaplamalı hücrenin bölgesi (0: bilinmiyor).
    pub region: seismira_core::region::RegionId,
}

/// Bir bölgenin zemin yenilmesi (sıvılaşma ya da heyelan) özeti: toplam
/// tehlike (Σ kaplama × alan, km²; USGS Ground Failure'ın "aggregate
/// hazard" ölçüsü) ve bölgede ilk karenin belirdiği an (s). Kimliğe göre
/// sıralı.
#[derive(Clone, Copy, Debug)]
pub struct RegionGroundFailure {
    pub id: seismira_core::region::RegionId,
    /// [medyan, −1τ, +1τ].
    pub km2: [f64; 3],
    pub t_first: f64,
}

/// Bölge toplamları (ince ızgaranın temsilci taban hücresinin bölgesine).
/// `cov`: [medyan, −1τ, +1τ] kaplama; `min`: çizilen en küçük oran (ilk
/// karenin anı için).
fn ground_by_region(
    cov: [&[f32]; 3],
    min: f32,
    shake: &seismira_core::grid::ShakeGrid,
    domain: &seismira_core::grid::Domain,
    step: u32,
    ids: &[seismira_core::region::RegionId],
) -> Vec<RegionGroundFailure> {
    use std::collections::BTreeMap;
    const R_KM: f64 = 6371.0088;
    let spec = shake.spec;
    let mut by: BTreeMap<seismira_core::region::RegionId, ([f64; 3], f64)> = BTreeMap::new();
    for row in 0..spec.height {
        let (_, lat) = spec.center(0, row);
        let area = (R_KM * spec.cell.to_radians()).powi(2) * lat.to_radians().cos();
        for col in 0..spec.width {
            let i = (row * spec.width + col) as usize;
            let c = f64::from(cov[0][i]);
            let hi = f64::from(cov[2][i]);
            if hi <= 0.0 {
                continue;
            }
            let bx = (col * step + step / 2).min(domain.w - 1) as usize;
            let by_ = (row * step + step / 2).min(domain.h - 1) as usize;
            // Pencere ham kimlik döndürür: yerleşim biti (BUILT_BIT) atılır.
            let id = ids[by_ * domain.w as usize + bx] & seismira_core::region::ID_MASK;
            if id == 0 {
                continue;
            }
            let e = by.entry(id).or_insert(([0.0; 3], f64::INFINITY));
            e.0[0] += c * area;
            e.0[1] += f64::from(cov[1][i]) * area;
            e.0[2] += hi * area;
            if c >= f64::from(min) {
                e.1 = e.1.min(f64::from(shake.t_end[i]));
            }
        }
    }
    by.into_iter()
        .filter(|(_, (_, t))| t.is_finite())
        .map(|(id, (km2, t_first))| RegionGroundFailure { id, km2, t_first })
        .collect()
}

/// Kaplamayı ~[`BOX_KM`]'lik kutulara toplar; eşiği geçen kutuların en
/// çok etkilenen alanlı [`MAX_BOXES`] tanesi döner (belirme anına göre
/// sıralı). Kutular boylamda Δλ, enlemde Δφ = Δλ·cos φ₀
/// (φ₀: alanın orta enlemi): Web Mercator'da o enlemde kare görünür.
fn ground_boxes(
    kind: GroundKind,
    cov: &[f32],
    shake: &seismira_core::grid::ShakeGrid,
    domain: &seismira_core::grid::Domain,
    step: u32,
    ids: Option<&[seismira_core::region::RegionId]>,
) -> Vec<GroundBox> {
    use std::collections::HashMap;
    const R_KM: f64 = 6371.0088;
    let spec = shake.spec;
    let lat0 = spec.north - f64::from(spec.height) * spec.cell / 2.0;
    let dlat = (BOX_KM / R_KM).to_degrees();
    let dlon = dlat / lat0.to_radians().cos().max(0.05);
    // Kutu dizinleri dünya ızgarasına bağlı (alan kaysa da kutular aynı yerde).
    struct Acc {
        km2: f64,
        t: f64,
        best: (f32, seismira_core::region::RegionId),
    }
    let mut boxes: HashMap<(i64, i64), Acc> = HashMap::new();
    let min = kind.min_coverage();
    for row in 0..spec.height {
        let (_, lat) = spec.center(0, row);
        let area = (R_KM * spec.cell.to_radians()).powi(2) * lat.to_radians().cos();
        for col in 0..spec.width {
            let i = (row * spec.width + col) as usize;
            let c = cov[i];
            if c <= 0.0 {
                continue;
            }
            let (lon, lat) = spec.center(col, row);
            let key = ((lon / dlon).floor() as i64, (lat / dlat).floor() as i64);
            let region = ids.map_or(0, |ids| {
                let bx = (col * step + step / 2).min(domain.w - 1) as usize;
                let by = (row * step + step / 2).min(domain.h - 1) as usize;
                ids[by * domain.w as usize + bx] & seismira_core::region::ID_MASK
            });
            let e = boxes.entry(key).or_insert(Acc {
                km2: 0.0,
                t: f64::INFINITY,
                best: (0.0, 0),
            });
            e.km2 += f64::from(c) * area;
            if c >= min {
                e.t = e.t.min(f64::from(shake.t_end[i]));
            }
            if c > e.best.0 && region != 0 {
                e.best = (c, region);
            }
        }
    }
    let mut top: Vec<((i64, i64), Acc)> = boxes
        .into_iter()
        .filter(|(_, a)| a.km2 >= kind.box_threshold_km2() && a.t.is_finite())
        .collect();
    top.sort_by(|a, b| b.1.km2.total_cmp(&a.1.km2));
    top.truncate(MAX_BOXES);
    let mut out: Vec<GroundBox> = top
        .into_iter()
        .map(|((kx, ky), a)| GroundBox {
            bounds: [
                kx as f64 * dlon,
                (ky + 1) as f64 * dlat,
                (kx + 1) as f64 * dlon,
                ky as f64 * dlat,
            ],
            t: a.t,
            region: a.best.1,
        })
        .collect();
    out.sort_by(|a, b| a.t.total_cmp(&b.t));
    out
}

pub struct Job {
    cancel: Arc<AtomicBool>,
    rx: Receiver<JobMsg>,
}

/// Hesabın okuduğu, açılışta yüklenen veri (paylaşılır, kopyalanmaz).
pub struct Datasets {
    pub cities: Arc<Vec<City>>,
    pub city_sites: Option<Arc<Vec<Site>>>,
    pub tt: Arc<TravelTimes>,
    pub vs30: Option<Arc<Vs30>>,
    pub regions: Option<Arc<Regions>>,
    pub slab: Option<Arc<Slab2>>,
    pub exposure: Option<Arc<Exposure>>,
    /// GEM paketi (isteğe bağlı): bölge başına birleşik zafiyet eğrileri.
    /// GEM kırılganlık eğrileri ([`GemSlot`]).
    pub vuln: GemSlot,
    /// Kritik tesisler (yoksa `None`).
    pub infra: Option<Arc<InfraMap>>,
    /// Yol ağı (yoksa `None`).
    pub roads: Option<Arc<RoadMap>>,
    pub ground: Option<Arc<Ground>>,
    pub tsunami: Option<Arc<crate::tsunami::TsunamiData>>,
    pub quality: Quality,
    /// Kullanıcının Vs30 haritası: kapsadığı kara hücrelerinde ve şehirlerde
    /// uygulamanın Vs30'u yerine.
    pub user_vs30: Option<Arc<crate::userdata::UserVs30>>,
    /// Kullanıcının bina envanteri (noktalar).
    pub inventory: Option<Arc<crate::userdata::Inventory>>,
}

/// Envanter noktasının sonucu.
#[derive(Clone, Copy, Debug, Default)]
pub struct InventoryRow {
    /// Yer hareketi (model içindeyse).
    pub motion: Option<seismira_core::shaking::Motion>,
    /// Kullanılan Vs30 (m/s) ve kaynağı.
    pub vs30: f64,
    pub vs30_user: bool,
    /// Beklenen ağır hasarlı + göçen bina sayısı [medyan, −1τ, +1τ];
    /// bölgede ESRM20 bina karışımı yoksa `None`.
    pub heavy: Option<[f64; 3]>,
}

/// Envanter sonucu (noktalarla aynı sıra).
pub struct InventoryResults {
    pub rows: Vec<InventoryRow>,
}

impl InventoryResults {
    /// Toplam beklenen ağır hasarlı bina [medyan, −1τ, +1τ] ve hasarı
    /// hesaplanabilen bina sayısı.
    pub fn totals(&self, inv: &crate::userdata::Inventory) -> ([f64; 3], f64) {
        let mut t = [0.0; 3];
        let mut covered = 0.0;
        for (r, p) in self.rows.iter().zip(&inv.points) {
            if let Some(h) = r.heavy {
                covered += p.buildings;
                for (a, b) in t.iter_mut().zip(h) {
                    *a += b;
                }
            }
        }
        (t, covered)
    }
}

/// Kalite ayarı (docs/arayuz.md): ince ızgaranın en büyük kenarı ve hasar
/// örnekleme adımı. Hesap arka planda olduğundan hiçbir ayar arayüzü
/// yavaşlatmaz; düşük ayar sonucu daha çabuk ve daha kaba verir.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quality {
    Low,
    Medium,
    #[default]
    High,
    Ultra,
}

impl Quality {
    pub const ALL: [Quality; 4] = [Self::Low, Self::Medium, Self::High, Self::Ultra];

    /// İnce ızgaranın en büyük kenarı (hücre). Yüksek ve Ultra: GPU doku
    /// sınırı ([`seismira_core::grid::MAX_DIM`]).
    pub fn max_dim(self) -> u32 {
        match self {
            Self::Low => 512,
            Self::Medium => 1024,
            Self::High | Self::Ultra => seismira_core::grid::MAX_DIM,
        }
    }

    /// Bina hasarı örnekleme adımı, ince adımın katı (bölge toplamı).
    pub fn damage_factor(self) -> u32 {
        match self {
            Self::Low => 4,
            Self::Medium | Self::High => 2,
            Self::Ultra => 1,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Ultra => "ultra",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|q| q.code() == s)
    }

    /// Çeviri anahtarı.
    pub fn key(self) -> &'static str {
        match self {
            Self::Low => "quality-low",
            Self::Medium => "quality-medium",
            Self::High => "quality-high",
            Self::Ultra => "quality-ultra",
        }
    }
}

impl Job {
    pub fn spawn(quake: Quake, data: Datasets, ctx: eframe::egui::Context) -> Self {
        let Datasets {
            cities,
            city_sites,
            tt,
            vs30,
            regions,
            slab,
            exposure,
            vuln,
            ground,
            tsunami,
            quality,
            user_vs30,
            inventory,
            infra,
            roads,
        } = data;
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        // Tsunami ayrı iş parçacığında (küresel varış hesabı saniyeler
        // sürebilir; sarsıntı sonuçlarını bekletmesin).
        if let Some(td) = tsunami {
            let (tx, flag, ctx, cities) = (tx.clone(), cancel.clone(), ctx.clone(), cities.clone());
            let _ = std::thread::Builder::new()
                .name("tsunami-hesabı".into())
                .spawn(move || {
                    if let Some(r) = crate::tsunami::run(&quake, &td, &cities, &flag)
                        && tx.send(JobMsg::Tsunami(r)).is_ok()
                    {
                        ctx.request_repaint();
                    }
                });
        }
        let flag = cancel.clone();
        std::thread::Builder::new()
            .name("sarsıntı-hesabı".into())
            .spawn(move || {
                let started = std::time::Instant::now();
                // Kabuk modellerinin bölgesi: merkez üssünün ülkesi (denizdeyse
                // 100 km içindeki en yakın kara).
                let country = regions.as_deref().and_then(|r| {
                    seismira_core::region::country_near(&r.map, &r.infos, quake.epicenter, 100.0)
                });
                let crust_region = country.as_deref().map_or(
                    seismira_core::gmpe::CrustRegion::Global,
                    seismira_core::gmpe::CrustRegion::from_iso,
                );
                let scenario = Scenario::with_slab(quake, &tt, slab.as_deref())
                    .with_crust_region(crust_region);
                log::info!(
                    "kabuk bölgesi: {crust_region:?} (ülke {})",
                    country.as_deref().unwrap_or("bulunamadı")
                );
                if let Some(z) = scenario.slab_zone {
                    log::info!(
                        "Slab2 zonu {}, Parker bölgesi {}",
                        slab.as_deref().map_or("?", |m| m.code(z)),
                        scenario.region.key()
                    );
                }
                let mut sites = Vec::with_capacity(cities.len());
                for (i, c) in cities.iter().enumerate() {
                    if i % 1024 == 0 && flag.load(Ordering::Relaxed) {
                        return; // iptal edildi
                    }
                    sites.push(scenario.site((c.lon, c.lat), || {
                        if let Some(v) = user_vs30.as_ref().and_then(|u| u.sample(c.lon, c.lat)) {
                            return Site {
                                vs30: v,
                                vs30_ln_sd: None,
                                source: seismira_core::site::Vs30Source::User,
                            };
                        }
                        if let Some(cs) = &city_sites {
                            return cs[i];
                        }
                        let Some(map) = &vs30 else {
                            return Site::reference();
                        };
                        map.site(c.lon, c.lat).unwrap_or_else(|e| {
                            log::error!("Vs30 okunamadı ({}, {}): {e}", c.lon, c.lat);
                            Site::reference()
                        })
                    }));
                }
                let felt_radius_deg = scenario.felt_radius_deg();
                let station_km =
                    seismira_core::warning::first_station_km(regions.as_deref().and_then(|r| {
                        seismira_core::region::nearest_land_km(
                            &r.map,
                            quake.epicenter,
                            seismira_core::warning::MAX_STATION_KM,
                        )
                    }));
                let model_limit = scenario
                    .max_rrup_km()
                    .map(|max| scenario.fault.rrup_contour(max, 180));
                log::info!(
                    "{} şehir hesaplandı ({} ms)",
                    sites.len(),
                    started.elapsed().as_millis()
                );
                let sites_for_regions = sites.clone();
                if tx
                    .send(JobMsg::Cities(CityResults {
                        sites,
                        felt_radius_deg,
                        station_km,
                        model_limit,
                    }))
                    .is_err()
                {
                    return;
                }
                ctx.request_repaint();
                // Kritik tesisler: modelin mesafe sınırı içindekiler.
                if let (Some(inf), Some(max)) = (&infra, scenario.max_rrup_km()) {
                    let t = std::time::Instant::now();
                    let (w, s, e, n) = seismira_core::infra::query_box(&scenario, max);
                    match inf.query(w, s, e, n) {
                        Ok(facilities) => {
                            let mut assessed = seismira_core::infra::assess(
                                &scenario,
                                &facilities,
                                |(lon, lat)| {
                                    if let Some(v) =
                                        user_vs30.as_ref().and_then(|u| u.sample(lon, lat))
                                    {
                                        return Site {
                                            vs30: v,
                                            vs30_ln_sd: None,
                                            source: seismira_core::site::Vs30Source::User,
                                        };
                                    }
                                    vs30.as_ref()
                                        .and_then(|m| m.site(lon, lat).ok())
                                        .unwrap_or_else(Site::reference)
                                },
                            );
                            assessed.sort_by(|a, b| b.pga_g.total_cmp(&a.pga_g));
                            log::info!(
                                "kritik tesis: {} sorgu, {} model içinde ({} ms)",
                                facilities.len(),
                                assessed.len(),
                                t.elapsed().as_millis()
                            );
                            if flag.load(Ordering::Relaxed)
                                || tx
                                    .send(JobMsg::Infra(Arc::new(InfraResults {
                                        facilities,
                                        assessed,
                                    })))
                                    .is_err()
                            {
                                return;
                            }
                            ctx.request_repaint();
                        }
                        Err(e) => log::error!("kritik tesis okunamadı: {e}"),
                    }
                }
                if scenario.gmm.is_some() {
                    // GEM eğrileri açılışta arka planda hazırlanıyor olabilir.
                    let vuln = vuln.wait().clone();
                    shake_grid(
                        &scenario,
                        vs30.as_deref(),
                        (
                            regions.as_deref(),
                            exposure.as_deref(),
                            vuln.as_deref(),
                            ground.as_deref(),
                        ),
                        (&cities, &sites_for_regions),
                        (user_vs30.as_deref(), inventory.as_deref()),
                        (infra.as_deref(), roads.as_deref()),
                        quality,
                        &flag,
                        &tx,
                        &ctx,
                    );
                }
            })
            .expect("iş parçacığı başlatılamadı");
        Self { cancel, rx }
    }

    /// Gelen sonuçlar ve iş bitti mi (kanal kapandı).
    pub fn poll(&self) -> (Vec<JobMsg>, bool) {
        let mut out = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok(m) => out.push(m),
                Err(TryRecvError::Empty) => return (out, false),
                Err(TryRecvError::Disconnected) => return (out, true),
            }
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Alanın Vs30 penceresi (taban çözünürlük; deniz NaN): harita, üstüne
/// kullanıcının Vs30'u (kapsadığı kara hücrelerinde). Harita da kullanıcı
/// verisi de yoksa `None` (her yerde referans zemin).
pub fn vs30_window(
    vs30: Option<&Vs30>,
    user_vs30: Option<&crate::userdata::UserVs30>,
    domain: &seismira_core::grid::Domain,
) -> Option<Vec<f32>> {
    let base = domain.base;
    let mut window = match vs30.map(|m| m.window(domain.col0, domain.row0, domain.w, domain.h)) {
        Some(Ok(w)) => Some(w),
        Some(Err(e)) => {
            log::error!("Vs30 penceresi okunamadı: {e}");
            None
        }
        None => None,
    };
    // Kullanıcının Vs30 haritası: kapsadığı kara hücrelerinde (deniz NaN
    // kalır; harita yoksa her yer referans zeminden başlar).
    if let Some(u) = user_vs30 {
        let win = window.get_or_insert_with(|| {
            vec![seismira_core::site::REFERENCE_VS30 as f32; domain.w as usize * domain.h as usize]
        });
        let mut n = 0usize;
        for r in 0..domain.h as usize {
            let lat = base.north - (domain.row0 as f64 + r as f64 + 0.5) * base.cell;
            for c in 0..domain.w as usize {
                let k = r * domain.w as usize + c;
                if win[k].is_nan() {
                    continue;
                }
                let lon = base.west + (domain.col0 as f64 + c as f64 + 0.5) * base.cell;
                if let Some(v) = u.sample(lon, lat) {
                    win[k] = v as f32;
                    n += 1;
                }
            }
        }
        log::info!("kullanıcı Vs30: {n} hücre ({})", u.name);
    }
    window
}

/// Sarsıntı ızgarası: Vs30 penceresi bir kez okunur, önce kaba sonra ince
/// geçiş gönderilir. Referans makinede Mw 8 için ince geçiş ~0,2 s.
#[allow(clippy::too_many_arguments)]
fn shake_grid(
    scenario: &Scenario,
    vs30: Option<&Vs30>,
    (regions, exposure, vuln, ground): (
        Option<&Regions>,
        Option<&Exposure>,
        Option<&seismira_core::damage::VulnCurves>,
        Option<&Ground>,
    ),
    (cities, sites): (&[City], &[SiteResult]),
    (user_vs30, inventory): (
        Option<&crate::userdata::UserVs30>,
        Option<&crate::userdata::Inventory>,
    ),
    (infra, roads): (Option<&InfraMap>, Option<&RoadMap>),
    quality: Quality,
    cancel: &AtomicBool,
    tx: &std::sync::mpsc::Sender<JobMsg>,
    ctx: &eframe::egui::Context,
) {
    use seismira_core::grid::{self, Base, COARSE_FACTOR, Domain};
    let started = std::time::Instant::now();
    let base = vs30.map_or(Base::GLOBAL_30S, |m| {
        let g = m.grid();
        Base {
            west: g.west,
            north: g.north,
            cell: g.cell,
        }
    });
    let domain = Domain::for_scenario(scenario, base);
    let window = vs30_window(vs30, user_vs30, &domain);
    let step = domain.fine_step_for(quality.max_dim());
    // Zemin yenilmesi birleşik kaplaması (sıvılaşma + heyelan; yol kapanması
    // için): ızgara ve 1 − (1 − c_sıv)(1 − c_hey).
    let mut gf_cov: Option<(seismira_core::grid::GridSpec, Vec<f32>)> = None;
    for (s, fine) in [(step * COARSE_FACTOR, false), (step, true)] {
        let Some(g) = grid::compute(scenario, &domain, s, window.as_deref(), cancel) else {
            return; // iptal
        };
        let g = Arc::new(g);
        let summaries = if fine {
            regions.and_then(|r| region_results(r, &g, &domain, s, cities, sites))
        } else {
            None
        };
        let districts = regions
            .and_then(|r| r.districts.as_deref())
            .filter(|_| fine)
            .and_then(|d| region_results(d, &g, &domain, s, cities, sites).map(|x| (d, x)));
        log::info!(
            "sarsıntı ızgarası {}×{} ({}) {} ms",
            g.spec.width,
            g.spec.height,
            if fine { "ince" } else { "kaba" },
            started.elapsed().as_millis()
        );
        if tx.send(JobMsg::Grid(g.clone(), fine)).is_err() {
            return;
        }
        if let Some(r) = summaries {
            let lines = regions.and_then(|reg| reg.outlines()).map(|o| {
                let sp = &g.spec;
                let east = sp.west + sp.cell * f64::from(sp.width);
                let south = sp.north - sp.cell * f64::from(sp.height);
                let (x0, y0) = seismira_core::mercator::to_unit(sp.west, sp.north);
                let (_, y1) = seismira_core::mercator::to_unit(sp.west, south);
                let x1 = x0 + (east - sp.west) / 360.0;
                let near = Some([x0, y0, x1, y1]);
                let mut lines =
                    crate::map::RegionLines::build(o, r.iter().map(|x| x.summary.id), near);
                // İlçe sınırları aynı çizim kaynağında, kimlikleri kaydırılmış.
                if crate::map::SHOW_DISTRICTS
                    && let Some((d, dr)) = &districts
                    && let Some(dout) = d.outlines()
                {
                    lines.append(
                        crate::map::RegionLines::build(dout, dr.iter().map(|x| x.summary.id), near),
                        crate::map::DISTRICT_ID_OFFSET,
                    );
                }
                Arc::new(lines)
            });
            if let Some((_, dr)) = districts
                && tx.send(JobMsg::Districts(dr)).is_err()
            {
                return;
            }
            if tx.send(JobMsg::Regions(r, lines)).is_err() {
                return;
            }
        }
        ctx.request_repaint();
        // `SEISMIRA_COARSE_ONLY=1`: yalnızca kaba ön sonuç (çizimini ekran
        // görüntüsüyle denetlemek için; geliştirme).
        if !fine && std::env::var("SEISMIRA_COARSE_ONLY").is_ok_and(|v| v == "1") {
            return;
        }
        if fine && let Some(gr) = ground {
            let t0 = std::time::Instant::now();
            let Some(liq) = gr.liquefaction(&g, &domain, s, scenario.quake.mw, cancel) else {
                return; // iptal ya da okuma hatası (günlükte)
            };
            log::info!(
                "sıvılaşma: {} hücre (genel {}, kıyı {}), {} ms",
                liq.general + liq.coastal,
                liq.general,
                liq.coastal,
                t0.elapsed().as_millis()
            );
            let ids = regions.and_then(|r| {
                r.map
                    .window(domain.col0, domain.row0, domain.w, domain.h)
                    .inspect_err(|e| log::error!("bölge penceresi okunamadı: {e}"))
                    .ok()
            });
            let msg = |kind: GroundKind, cov: [&[f32]; 3]| {
                let regions = ids
                    .as_ref()
                    .map(|ids| ground_by_region(cov, kind.min_coverage(), &g, &domain, s, ids))
                    .unwrap_or_default();
                let boxes = ground_boxes(kind, cov[0], &g, &domain, s, ids.as_deref());
                log::info!(
                    "{kind:?}: {} kare (kutu {BOX_KM} km, eşik {} km²)",
                    boxes.len(),
                    kind.box_threshold_km2()
                );
                JobMsg::GroundFailure {
                    kind,
                    regions,
                    boxes,
                }
            };
            if tx
                .send(msg(
                    GroundKind::Liquefaction,
                    [&liq.coverage, &liq.coverage_lo, &liq.coverage_hi],
                ))
                .is_err()
            {
                return;
            }
            gf_cov = Some((liq.spec, liq.coverage.clone()));
            ctx.request_repaint();
            if gr.has_landslide() {
                let t0 = std::time::Instant::now();
                let Some(ls) = gr.landslide(&g, &domain, s, cancel) else {
                    return; // iptal ya da okuma hatası (günlükte)
                };
                log::info!(
                    "heyelan: {} hücre > 0, {} ms",
                    ls.coverage.iter().filter(|&&c| c > 0.0).count(),
                    t0.elapsed().as_millis()
                );
                if tx
                    .send(msg(
                        GroundKind::Landslide,
                        [&ls.coverage, &ls.coverage_lo, &ls.coverage_hi],
                    ))
                    .is_err()
                {
                    return;
                }
                if let Some((spec, cov)) = &mut gf_cov
                    && spec.width == ls.spec.width
                    && spec.height == ls.spec.height
                {
                    for (c, &l) in cov.iter_mut().zip(&ls.coverage) {
                        *c = 1.0 - (1.0 - *c) * (1.0 - l);
                    }
                } else if gf_cov.is_none() {
                    gf_cov = Some((ls.spec, ls.coverage.clone()));
                }
                ctx.request_repaint();
            }
        }
    }
    if let Some(rm) = roads {
        let site = |p: (f64, f64)| {
            if let Some(v) = user_vs30.and_then(|u| u.sample(p.0, p.1)) {
                return Site {
                    vs30: v,
                    vs30_ln_sd: None,
                    source: seismira_core::site::Vs30Source::User,
                };
            }
            vs30.and_then(|m| m.site(p.0, p.1).ok())
                .unwrap_or_else(Site::reference)
        };
        if let Some(r) = road_results(scenario, rm, infra, cities, sites, gf_cov.as_ref(), site) {
            if cancel.load(Ordering::Relaxed) || tx.send(JobMsg::Roads(Arc::new(r))).is_err() {
                return;
            }
            ctx.request_repaint();
        }
    }
    if let Some(reg) = regions
        && (exposure.is_some() || vuln.is_some())
    {
        let started = std::time::Instant::now();
        let ids = match reg.map.window(domain.col0, domain.row0, domain.w, domain.h) {
            Ok(ids) => ids,
            Err(e) => {
                log::error!("bölge penceresi okunamadı: {e}");
                return;
            }
        };
        // Hasar için ince adımın katı (kaliteye göre 1–4; bölge toplamı,
        // her örnek hücre adım² hücreyi temsil eder).
        let f = quality.damage_factor();
        let dstep = (step * f).max(f);
        let (mut by_region, mut city) = (Vec::new(), Vec::new());
        if let Some(exp) = exposure {
            let Some(r) = seismira_core::damage::regions(
                scenario,
                exp,
                &domain,
                dstep,
                &ids,
                window.as_deref(),
                cancel,
            ) else {
                return; // iptal
            };
            by_region = r;
            city = cities
                .iter()
                .zip(sites)
                .map(|(c, r)| {
                    r.motion?;
                    let id = reg.map.id_at(c.lon, c.lat).ok().filter(|&id| id != 0)?;
                    seismira_core::damage::city_fractions(
                        scenario,
                        exp,
                        id,
                        (c.lon, c.lat),
                        r.vs30_used,
                    )
                })
                .collect();
        }
        // GEM: ESRM20 stoku olan bölgeler atlanır (Avrupa ve Türkiye'de
        // ESRM20 hasar durumları gösterilir).
        let losses = match vuln {
            Some(v) => {
                let Some(l) = seismira_core::damage::loss_regions(
                    scenario,
                    v,
                    &domain,
                    dstep,
                    &ids,
                    window.as_deref(),
                    cancel,
                    |id| exposure.is_some_and(|e| e.region(id).is_some()),
                ) else {
                    return; // iptal
                };
                l
            }
            None => Vec::new(),
        };
        log::info!(
            "bina hasarı: {} bölge ESRM20, {} şehir, {} bölge GEM ({} ms)",
            by_region.len(),
            city.iter().filter(|c| c.is_some()).count(),
            losses.len(),
            started.elapsed().as_millis()
        );
        if tx
            .send(JobMsg::Damage(DamageResults {
                regions: by_region,
                cities: city,
                losses,
            }))
            .is_ok()
        {
            ctx.request_repaint();
        }
    }
    if let Some(inv) = inventory {
        let rows = inventory_rows(scenario, inv, vs30, user_vs30, regions, exposure);
        if tx
            .send(JobMsg::Inventory(InventoryResults { rows }))
            .is_ok()
        {
            ctx.request_repaint();
        }
    }
}

/// Envanter noktaları: şiddet ve (ESRM20 bina karışımı olan bölgede)
/// beklenen ağır hasarlı bina sayısı = bina sayısı × bölge karışımının ağır
/// hasar + göçme oranı ([`seismira_core::damage::city_fractions`], şehirlerle
/// aynı yöntem). Zemin: kullanıcı Vs30 → USGS haritası → referans.
/// Yol kapanması ve hastaneye erişim: modelin mesafe sınırı kutusu + erişim
/// payı içindeki yollar, aynı kutudaki hastaneler (kritik tesis dosyası),
/// model içindeki şehirler.
fn road_results(
    scenario: &Scenario,
    roads: &RoadMap,
    infra: Option<&InfraMap>,
    cities: &[City],
    sites: &[SiteResult],
    gf: Option<&(seismira_core::grid::GridSpec, Vec<f32>)>,
    site: impl Fn((f64, f64)) -> Site + Sync,
) -> Option<RoadResults> {
    use seismira_core::roads::{self, ACCESS_MARGIN_DEG};
    let t = std::time::Instant::now();
    let max = scenario.max_rrup_km()?;
    let (w, s, e, n) = seismira_core::infra::query_box(scenario, max);
    let m = ACCESS_MARGIN_DEG;
    let wrap = |x: f64| (x + 540.0).rem_euclid(360.0) - 180.0;
    let (w, s, e, n) = (
        wrap(w - m),
        (s - m).max(-90.0),
        wrap(e + m),
        (n + m).min(90.0),
    );
    let edges = roads
        .query(w, s, e, n)
        .inspect_err(|err| log::error!("yol ağı okunamadı: {err}"))
        .ok()?;
    let coverage = |lon: f64, lat: f64| -> f32 {
        let Some((spec, cov)) = gf else {
            return 0.0;
        };
        let col = ((lon - spec.west).rem_euclid(360.0) / spec.cell).floor();
        let row = ((spec.north - lat) / spec.cell).floor();
        if col < 0.0 || row < 0.0 || col >= f64::from(spec.width) || row >= f64::from(spec.height) {
            return 0.0;
        }
        cov[row as usize * spec.width as usize + col as usize]
    };
    let states = roads::assess(scenario, &edges, site, coverage);
    let hospitals: Vec<(f64, f64)> = infra
        .and_then(|i| {
            i.query(w, s, e, n)
                .inspect_err(|err| log::error!("hastaneler okunamadı: {err}"))
                .ok()
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|f| f.kind == seismira_core::infra::Kind::Hospital)
        .map(|f| f.lonlat)
        .collect();
    let idx: Vec<usize> = (0..cities.len())
        .filter(|&i| sites.get(i).is_some_and(|r| r.motion.is_some()))
        .collect();
    let origins: Vec<(f64, f64)> = idx
        .iter()
        .map(|&i| (cities[i].lon, cities[i].lat))
        .collect();
    let acc = roads::access(&edges, &states, &hospitals, &origins);
    let city_access: Vec<CityAccess> = idx
        .iter()
        .zip(acc.origins)
        .filter_map(|(&city, a)| a.map(|access| CityAccess { city, access }))
        .collect();
    let closed = states
        .iter()
        .filter(|s| s.p_closed >= roads::CLOSED_P)
        .count();

    {
        let mut sa: Vec<f32> = edges
            .iter()
            .zip(&states)
            .filter(|(e, _)| e.is_bridge() && e.length_m >= roads::MIN_BRIDGE_M)
            .map(|(_, s)| s.im_g)
            .filter(|&v| v > 0.0)
            .collect();
        sa.sort_by(f32::total_cmp);
        if let Some(&max) = sa.last() {
            log::info!(
                "köprü SA(1,0): {} köprü model içinde, medyan {:.2} g, %90 {:.2} g, en yüksek {:.2} g",
                sa.len(),
                sa[sa.len() / 2],
                sa[sa.len() * 9 / 10],
                max
            );
        }
    }
    log::info!(
        "yollar: {} kenar, {} kapalı (P ≥ {}), erişim uzayan {:.0} km, kopan {:.0} km, {} hastane, {} şehir, {} ms",
        edges.len(),
        closed,
        roads::CLOSED_P,
        acc.km_delayed,
        acc.km_cut,
        hospitals.len(),
        city_access.len(),
        t.elapsed().as_millis()
    );
    Some(RoadResults {
        edges,
        states,
        cities: city_access,
        hospitals: hospitals.len(),
        km_reachable: acc.km_reachable,
        km_delayed: acc.km_delayed,
        km_cut: acc.km_cut,
        ground: gf.is_some(),
    })
}

fn inventory_rows(
    scenario: &Scenario,
    inv: &crate::userdata::Inventory,
    vs30: Option<&Vs30>,
    user_vs30: Option<&crate::userdata::UserVs30>,
    regions: Option<&Regions>,
    exposure: Option<&Exposure>,
) -> Vec<InventoryRow> {
    use rayon::prelude::*;
    inv.points
        .par_iter()
        .map(|p| {
            let user = user_vs30.and_then(|u| u.sample(p.lon, p.lat));
            let site = match user {
                Some(v) => Site {
                    vs30: v,
                    vs30_ln_sd: None,
                    source: seismira_core::site::Vs30Source::User,
                },
                None => vs30
                    .and_then(|m| m.site(p.lon, p.lat).ok())
                    .unwrap_or_else(Site::reference),
            };
            let r = scenario.site((p.lon, p.lat), || site);
            let heavy = (|| {
                r.motion?;
                let (reg, exp) = (regions?, exposure?);
                let id = reg.map.id_at(p.lon, p.lat).ok().filter(|&id| id != 0)?;
                let f = seismira_core::damage::city_fractions(
                    scenario,
                    exp,
                    id,
                    (p.lon, p.lat),
                    r.vs30_used,
                )?;
                Some(f.map(|d| p.buildings * seismira_core::damage::RegionDamage::heavy(&d)))
            })();
            InventoryRow {
                motion: r.motion,
                vs30: r.site.vs30,
                vs30_user: user.is_some(),
                heavy,
            }
        })
        .collect()
}

/// İnce ızgarayı bölgelere göre toplar; her bölgenin en güçlü sarsılan
/// şehrini (model içindeki şehirler arasından) ekler.
fn region_results(
    regions: &Regions,
    grid: &seismira_core::grid::ShakeGrid,
    domain: &seismira_core::grid::Domain,
    step: u32,
    cities: &[City],
    sites: &[SiteResult],
) -> Option<Vec<RegionResult>> {
    use std::collections::HashMap;
    // Bölge rasterı Vs30 ile aynı ızgarada olmalı; değilse toplanamaz.
    let rg = regions.map.grid();
    let b = domain.base;
    if (rg.west - b.west).abs() > 1e-9
        || (rg.north - b.north).abs() > 1e-9
        || (rg.cell - b.cell).abs() > 1e-12
    {
        log::error!("bölge rasterı sarsıntı ızgarasıyla hizalı değil");
        return None;
    }
    let ids = match regions
        .map
        .window(domain.col0, domain.row0, domain.w, domain.h)
    {
        Ok(ids) => ids,
        Err(e) => {
            log::error!("bölge penceresi okunamadı: {e}");
            return None;
        }
    };
    let summaries = seismira_core::region::summarize(grid, domain, step, &ids);
    let mut best: HashMap<u16, (usize, f64)> = HashMap::new();
    for (i, r) in sites.iter().enumerate() {
        let Some(m) = r.motion else { continue };
        let c = &cities[i];
        let Ok(id) = regions.map.id_at(c.lon, c.lat) else {
            continue;
        };
        if id != 0 && best.get(&id).is_none_or(|&(_, j)| m.jma > j) {
            best.insert(id, (i, m.jma));
        }
    }
    Some(
        summaries
            .into_iter()
            .map(|summary| RegionResult {
                best_city: best.get(&summary.id).map(|&(i, _)| i),
                summary,
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use seismira_core::grid::{Base, Domain, GridSpec, ShakeGrid};
    use seismira_core::region::BUILT_BIT;

    /// Kullanıcı verisi hesaba girer (uçtan uca, pencere açmadan): gerçek
    /// Kahramanmaraş senaryosu, Antakya'yı kapsayan 180 m/s'lik kullanıcı
    /// Vs30 haritası ve üç envanter noktası. Depodaki veriyle (bölgeler,
    /// ESRM20, ak135); USGS Vs30 haritası kullanılmaz (depoda yok).
    #[test]
    fn kullanici_verisi_hesaba_girer() {
        use crate::userdata::{Inventory, InventoryPoint, UserVs30};
        let data = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../data"));
        let tt = Arc::new(TravelTimes::load(&data.join("traveltime/ak135.ttt")).unwrap());
        let regions = Regions::load(&data.join("regions")).unwrap();
        let exposure = Arc::new(
            Exposure::read(&mut std::io::BufReader::new(
                std::fs::File::open(data.join("exposure/esrm20.sexp")).unwrap(),
            ))
            .unwrap(),
        );
        let presets = crate::scenarios::load(&data.join("scenarios/scenarios.json")).unwrap();
        let q = presets
            .iter()
            .find(|p| p.id == "kahramanmaras2023")
            .unwrap()
            .quake;
        let user = Arc::new(UserVs30 {
            name: "test".into(),
            west: 35.7,
            north: 36.6,
            cell: (0.01, 0.01),
            width: 100,
            height: 100,
            data: vec![180.0; 10_000],
            valid: 10_000,
        });
        let pt = |lon, lat, n| InventoryPoint {
            lon,
            lat,
            buildings: n,
            label: String::new(),
        };
        let inv = Arc::new(Inventory {
            name: "test".into(),
            points: vec![
                pt(36.16, 36.20, 100.0), // Antakya (kullanıcı Vs30 içinde)
                pt(37.30, 37.49, 100.0), // Pazarcık (dışında)
                pt(32.85, 39.93, 50.0),  // Ankara (model sınırı dışında)
            ],
            skipped: 0,
        });
        let run = |user_vs30: Option<Arc<UserVs30>>| {
            let ds = Datasets {
                cities: Arc::new(Vec::new()),
                city_sites: None,
                tt: tt.clone(),
                vs30: None,
                regions: Some(regions.clone()),
                slab: None,
                exposure: Some(exposure.clone()),
                vuln: gem_none(),
                infra: None,
                roads: None,
                ground: None,
                tsunami: None,
                quality: Quality::Low,
                user_vs30,
                inventory: Some(inv.clone()),
            };
            let job = Job::spawn(q, ds, eframe::egui::Context::default());
            let started = std::time::Instant::now();
            let mut res = None;
            loop {
                let (msgs, done) = job.poll();
                for m in msgs {
                    if let JobMsg::Inventory(r) = m {
                        res = Some(r);
                    }
                }
                if done || started.elapsed().as_secs() > 180 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            res.expect("envanter sonucu gelmedi")
        };
        let with = run(Some(user));
        let without = run(None);
        let [a, b, c] = &with.rows[..] else {
            panic!("3 satır bekleniyordu");
        };
        assert!(a.vs30_user && (a.vs30 - 180.0).abs() < 1e-6, "{a:?}");
        assert!(!b.vs30_user, "{b:?}");
        assert!(c.motion.is_none() && c.heavy.is_none(), "Ankara: {c:?}");
        let h_user = a.heavy.expect("Antakya hasarı")[0];
        let h_ref = without.rows[0].heavy.expect("Antakya hasarı (referans)")[0];
        assert!(
            h_user > h_ref && h_user > 0.0,
            "180 m/s {h_user} ≤ 400 m/s {h_ref}"
        );
        // Pazarcık iki hesapta aynı (kullanıcı haritası dışında).
        assert_eq!(b.heavy, without.rows[1].heavy);
        let (tot, covered) = with.totals(&inv);
        assert_eq!(covered, 200.0);
        assert!(tot[1] <= tot[0] && tot[0] <= tot[2], "{tot:?}");
    }

    /// 2×2 ızgara, adım 1; tüm hücreler bölge 7'de, ikisi yerleşim bitli.
    fn fixture() -> (ShakeGrid, Domain, Vec<seismira_core::region::RegionId>) {
        let n = 4;
        let nan = vec![f32::NAN; n];
        let g = ShakeGrid {
            spec: GridSpec {
                west: 30.0,
                north: 40.0,
                cell: 0.1,
                width: 2,
                height: 2,
            },
            class: vec![0; n],
            jma: nan.clone(),
            t_p: nan.clone(),
            t_s: nan.clone(),
            t_end: vec![10.0; n],
            rise: nan.clone(),
            pgv: nan.clone(),
            pga: nan.clone(),
            pgv_tau: nan.clone(),
            pga_tau: nan,
        };
        let d = Domain {
            base: Base::GLOBAL_30S,
            col0: 0,
            row0: 0,
            w: 2,
            h: 2,
        };
        let ids = vec![7 | BUILT_BIT, 7, 7 | BUILT_BIT, 7];
        (g, d, ids)
    }

    #[test]
    fn bolge_toplami_yerlesim_hucrelerini_sayar() {
        let (g, d, ids) = fixture();
        let cov = vec![0.5_f32; 4];
        let r = ground_by_region([&cov, &cov, &cov], 0.01, &g, &d, 1, &ids);
        assert_eq!(r.len(), 1, "tek bölge (7) beklenir: {r:?}");
        assert_eq!(r[0].id, 7);
        // Dört hücrenin hepsi sayılır (yalnızca yerleşim dışı ikisi değil).
        let cell_km2: f64 = (0..2)
            .map(|row| {
                let (_, lat) = g.spec.center(0, row);
                2.0 * (6371.0088 * 0.1_f64.to_radians()).powi(2) * lat.to_radians().cos()
            })
            .sum();
        assert!((r[0].km2[0] - 0.5 * cell_km2).abs() < 1e-6 * cell_km2);
    }

    #[test]
    fn kutu_bolgesi_yerlesim_bitini_tasimaz() {
        let (g, d, ids) = fixture();
        let mut cov = vec![0.1_f32; 4];
        cov[0] = 0.9; // en yüksek kaplama yerleşim bitli hücrede
        let b = ground_boxes(GroundKind::Landslide, &cov, &g, &d, 1, Some(&ids));
        assert!(!b.is_empty());
        assert!(b.iter().all(|b| b.region == 7), "{b:?}");
    }
}
