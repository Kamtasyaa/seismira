//! Background computation: shaking and arrival times per city, then the shaking
//! grid (first coarse, then fine; CLAUDE.md Section 11).
//!
//! The interface thread does not wait (CLAUDE.md Section 11): the computation
//! runs in a separate thread and the result arrives through a channel. When a
//! parameter changes the old job is stopped at once with the `cancel` flag.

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

/// Vs30 map (the file is memory-mapped; only the needed tiles are read).
pub type Vs30 = Vs30Map<memmap2::Mmap>;

/// Critical facility file (OSM, ODbL; [`seismira_core::infra`]), memory-mapped.
pub type InfraMap = seismira_core::infra::InfraFile<memmap2::Mmap>;

/// Memory-maps `data/infra/infra.sinf` (only the index is read).
pub fn load_infra(path: &std::path::Path) -> Result<Arc<InfraMap>, String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(err)?;
    // SAFETY: same as load_vs30 (read-only data file).
    #[allow(unsafe_code)]
    let map = unsafe { memmap2::Mmap::map(&file) }.map_err(err)?;
    seismira_core::infra::InfraFile::open(map)
        .map(Arc::new)
        .map_err(err)
}

/// Critical facilities around the earthquake and their estimates (highest PGA
/// first).
pub struct InfraResults {
    pub facilities: Vec<seismira_core::infra::Facility>,
    /// Those within the model limit; `index` points into `facilities`.
    pub assessed: Vec<seismira_core::infra::Assessed>,
}

/// Road network file (OSM, ODbL; [`seismira_core::roads`]), memory-mapped.
pub type RoadMap = seismira_core::roads::RoadFile<memmap2::Mmap>;

/// Coverage of liquefaction and landslides on the shaking grid (0–1).
type GroundCoverage = (seismira_core::grid::GridSpec, Vec<[f32; 2]>);

/// Memory-maps `data/roads/roads.sroad` (only the index is read).
pub fn load_roads(path: &std::path::Path) -> Result<Arc<RoadMap>, String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(err)?;
    // SAFETY: same as load_vs30 (read-only data file).
    #[allow(unsafe_code)]
    let map = unsafe { memmap2::Mmap::map(&file) }.map_err(err)?;
    seismira_core::roads::RoadFile::open(map)
        .map(Arc::new)
        .map_err(err)
}

/// Time from a city to the nearest hospital (before / after).
#[derive(Clone, Copy, Debug)]
pub struct CityAccess {
    /// Index in `Datasets::cities`.
    pub city: usize,
    pub access: seismira_core::roads::Access,
}

/// Smallest road closure probability drawn on the map.
pub const ROAD_MAP_MIN_P: f32 = 0.2;

/// Indices of the edges to draw, in drawing order: the possible ones first,
/// the closed ones on top. Chosen once: a large earthquake has millions of
/// edges and the map is drawn 60 times a second.
pub fn drawn_edges(states: &[seismira_core::roads::EdgeState]) -> Vec<u32> {
    let mut v: Vec<u32> = (0u32..)
        .zip(states)
        .filter(|(_, s)| s.p_closed >= ROAD_MAP_MIN_P)
        .map(|(i, _)| i)
        .collect();
    v.sort_by_key(|&i| states[i as usize].p_closed >= seismira_core::roads::CLOSED_P);
    v
}

/// Road closure and hospital access ([`seismira_core::roads`]).
pub struct RoadResults {
    /// Road edges around the earthquake and their evaluations (same order).
    pub edges: Vec<seismira_core::roads::Edge>,
    pub states: Vec<seismira_core::roads::EdgeState>,
    /// Edges drawn on the map ([`drawn_edges`]).
    pub drawn: Vec<u32>,
    /// Cities within the model limit that can be snapped to a road.
    pub cities: Vec<CityAccess>,
    /// Number of hospitals in the computation (those that can be snapped to a
    /// road).
    pub hospitals: usize,
    /// Road network measure (km): reaching a hospital, with increased travel
    /// time, cut off.
    pub km_reachable: f64,
    pub km_delayed: f64,
    pub km_cut: f64,
    /// Was ground failure included (without ground data only bridges /
    /// tunnels).
    pub ground: bool,
}

/// GEM vulnerability curves. Preparing them takes ~1.7 s, so they are loaded in
/// the background at startup (docs/inceleme finding 4; CLAUDE.md Section 11).
/// Inner value `None`: the GEM package is absent or could not be read. The
/// computation thread waits for it if necessary
/// ([`std::sync::OnceLock::wait`]); the interface does not wait.
pub type GemSlot = Arc<std::sync::OnceLock<Option<Arc<seismira_core::damage::VulnCurves>>>>;

/// A slot without GEM data (filled, empty).
#[cfg(test)]
pub fn gem_none() -> GemSlot {
    Arc::new(std::sync::OnceLock::from(None))
}

/// Loads the GEM curves in the background; if the file is absent the slot is
/// filled with `None` at once.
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

/// Region identity raster and region information (Natural Earth Admin-1).
pub struct Regions {
    pub map: seismira_core::region::RegionMap<Vec<u8>>,
    pub infos: Vec<seismira_core::region::RegionInfo>,
    /// Border rings (`admin1.sout`, ~6 MB): opened in the background when first
    /// needed.
    outlines_path: std::path::PathBuf,
    outlines: std::sync::OnceLock<Option<seismira_core::region::Outlines>>,
    /// Second level: districts of Türkiye (`data/districts/`, geoBoundaries /
    /// OSM, ODbL; `None` if absent). `iso` in the `.sreg` is the code of the
    /// province it belongs to.
    pub districts: Option<Arc<Regions>>,
}

impl Regions {
    /// Region of a city; for a coastal city whose point falls in the sea in the
    /// raster, the nearest region of its country.
    pub fn of_city(&self, c: &City) -> Option<seismira_core::region::RegionId> {
        let near = seismira_core::region::CITY_REGION_KM;
        self.map.id_near(c.lon, c.lat, near, |id| {
            self.info(id).is_some_and(|i| i.country == c.country)
        })
    }

    /// `data/regions/admin1.sras` + `.sreg` (small: ~3.5 MB, loaded into
    /// memory) and the districts if present (`data/districts/districts_tr.*`,
    /// ~1 MB; ODbL, separate folder).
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

    /// Border rings (read from the file on the first call; must not be called
    /// on the interface thread).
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

/// A memory-mapped `.sras` raster.
pub type MappedRaster = seismira_core::raster::Raster<memmap2::Mmap>;

pub(crate) fn map_raster(path: &std::path::Path) -> Result<MappedRaster, String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(err)?;
    // SAFETY: same as load_vs30 (read-only data file).
    #[allow(unsafe_code)]
    let map = unsafe { memmap2::Mmap::map(&file) }.map_err(err)?;
    MappedRaster::open(map).map_err(err)
}

/// Ground failure inputs (Phase 7; docs/bilim.md 7.9): the precomputed soil
/// part of liquefaction (`data/ground/liq_static.sras`, `seismira-data
/// liq-static`) is memory-mapped, only the tiles of the earthquake domain are
/// read.
///
/// Landslide (`ls_static.sras`, `seismira-data ls-static`) is optional: if
/// absent (e.g. in the distributed package because the lithology permission has
/// not arrived) the landslide layer is not shown.
pub struct Ground {
    liq: MappedRaster,
    /// liq_x, liq_xf (`None` if absent: coarse code only), liq_cls.
    layers: (usize, Option<usize>, usize),
    /// Landslide: raster and the layers ls_a, ls_q0–3.
    landslide: Option<(MappedRaster, [usize; 5])>,
}

/// Do two rasters have the same grid (the windows must be aligned)?
fn same_grid(r: &seismira_core::raster::Grid, g: &seismira_core::raster::Grid) -> bool {
    r.west == g.west
        && r.north == g.north
        && r.cell == g.cell
        && r.width == g.width
        && r.height == g.height
}

impl Ground {
    /// `vs30`: the grids are checked to be the same (the windows must be
    /// aligned).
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

    /// Landslide coverage in the domain window; `None` if the layer is absent
    /// or on a read error.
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

    /// Liquefaction coverage in the domain window; `None` on a read error
    /// (logged). `vs30`: given if the user's Vs30 map replaces the Vs30 the
    /// layer was computed with.
    fn liquefaction(
        &self,
        shake: &seismira_core::grid::ShakeGrid,
        domain: &seismira_core::grid::Domain,
        step: u32,
        mw: f64,
        vs30: Option<seismira_core::groundfailure::liquefaction_grid::Vs30Change>,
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
            vs30,
        });
        compute(shake, domain, step, mw, &inputs, cancel)
    }
}

/// Result of a region: grid summary and the city that shakes most in the
/// region.
#[derive(Clone, Copy, Debug)]
pub struct RegionResult {
    pub summary: seismira_core::region::RegionSummary,
    pub best_city: Option<usize>,
}

/// Opens the file `data/vs30/vs30.sras`.
pub fn load_vs30(path: &std::path::Path) -> Result<Arc<Vs30>, String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(err)?;
    // SAFETY: the file is only read and is not expected to change while the
    // application runs (data folder). If it does change, in the worst case the
    // tile being read looks corrupt; the zstd decoding and the size check
    // return this as an error.
    #[allow(unsafe_code)]
    let map = unsafe { memmap2::Mmap::map(&file) }.map_err(err)?;
    Vs30Map::open(map).map(Arc::new).map_err(err)
}

/// Results of an earthquake for all cities (in the order of the city list).
pub struct CityResults {
    pub sites: Vec<SiteResult>,
    /// Felt limit (degrees); the rings are drawn faint beyond it.
    pub felt_radius_deg: Option<f64>,
    /// Distance from the epicentre to the nearest land (km; `None`: none within
    /// the search radius), for the hypothetical early warning's first station
    /// ([`seismira_core::warning::Network::first_station_km`]).
    pub land_km: Option<f64>,
    /// Distance limit of the ground motion model (Rrup equidistance curve); no
    /// intensity is shown beyond it (Section 7.4 "outside the model").
    pub model_limit: Option<Vec<(f64, f64)>>,
}

/// Estimated building damage (Phase 6): regions (sorted by id) and cities (in
/// the order of the city list; damage state FRACTIONS with the building mix of
/// its region: median, −1τ, +1τ).
pub struct DamageResults {
    pub regions: Vec<seismira_core::damage::RegionDamage>,
    pub cities: Vec<Option<[seismira_core::exposure::Damage; 3]>>,
    /// GEM mean loss ratio (Phase 9; regions WITHOUT an ESRM20 stock, sorted by
    /// id).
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

/// Results produced by the background job (in order of arrival).
pub enum JobMsg {
    Cities(CityResults),
    /// Shaking grid (first the coarse preliminary result, then the fine one;
    /// the later replaces the earlier). District results (in the fine pass,
    /// arriving before `Regions`).
    Districts(Vec<RegionResult>),
    /// The grid and whether it is fine (false: coarse preliminary result).
    Grid(Arc<seismira_core::grid::ShakeGrid>, bool),
    /// Region summaries from the fine grid (sorted by id) and the border
    /// geometry of these regions.
    Regions(Vec<RegionResult>, Option<Arc<crate::map::RegionLines>>),
    /// Comes after the region summaries (the computation takes longer).
    Damage(DamageResults),
    /// Ground failure (first liquefaction, then landslide): region summaries
    /// and the red squares on the map.
    GroundFailure {
        kind: GroundKind,
        regions: Vec<RegionGroundFailure>,
        boxes: Vec<GroundBox>,
    },
    /// Tsunami forecast (from a separate thread).
    Tsunami(crate::tsunami::TsunamiResult),
    /// Tsunami waves at sea (filled further while the computation runs).
    Waves(Arc<crate::waves::Waves>),
    /// The user's building inventory (after the damage).
    Inventory(InventoryResults),
    /// Critical facilities (right after the cities).
    Infra(Arc<InfraResults>),
    /// Road closure and hospital access (after ground failure).
    Roads(Arc<RoadResults>),
}

/// Kind of ground failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroundKind {
    Liquefaction = 0,
    Landslide = 1,
}

impl GroundKind {
    pub const ALL: [GroundKind; 2] = [GroundKind::Liquefaction, GroundKind::Landslide];

    /// Smallest coverage at which a cell counts in the drawing (first class
    /// boundary of the USGS display settings: `zhu_2017_general.ini` 0.005,
    /// `jessee_2018.ini` 0.002). Used for the time of the first square on the
    /// region card.
    pub fn min_coverage(self) -> f32 {
        match self {
            GroundKind::Liquefaction => 0.005,
            GroundKind::Landslide => 0.002,
        }
    }

    /// Total affected area (km²) for a box to be shown as a square: the
    /// event-level YELLOW alert threshold of USGS Ground Failure (groundfailure
    /// `utilities.py::get_alert`, main branch, read 2026-11-23: hazbinLQ = 10,
    /// 100, 1000; hazbinLS = 1, 10, 100 km²). In other words, a square appears
    /// if the box alone would reach the yellow alert level at USGS.
    pub fn box_threshold_km2(self) -> f64 {
        match self {
            GroundKind::Liquefaction => 10.0,
            GroundKind::Landslide => 1.0,
        }
    }
}

/// Side of a box (km; Section 2.6, docs/arayuz.md on red squares).
pub const BOX_KM: f64 = 25.0;

/// At most this many squares per kind (the riskiest of those above the
/// threshold). A constant threshold gave, depending on the earthquake, either
/// dozens of squares like a carpet or none at all (measurement of 2026-11-23,
/// docs/arayuz.md).
pub const MAX_BOXES: usize = 6;

/// A red square on the map: one box of a fixed box grid.
#[derive(Clone, Copy, Debug)]
pub struct GroundBox {
    /// West, north, east, south (degrees).
    pub bounds: [f64; 4],
    /// Moment (s) at which shaking first ends in the cells of the box whose
    /// coverage exceeds the drawing threshold: the square appears then.
    pub t: f64,
    /// Region of the cell with the highest coverage in the box (0: unknown).
    pub region: seismira_core::region::RegionId,
}

/// Ground failure (liquefaction or landslide) summary of a region: total hazard
/// (Σ coverage × area, km²; the "aggregate hazard" measure of USGS Ground
/// Failure) and the moment the first square appears in the region (s). Sorted
/// by id.
#[derive(Clone, Copy, Debug)]
pub struct RegionGroundFailure {
    pub id: seismira_core::region::RegionId,
    /// [medyan, −1τ, +1τ].
    pub km2: [f64; 3],
    pub t_first: f64,
}

/// Region totals (to the region of the fine grid's representative base cell).
/// `cov`: [median, −1τ, +1τ] coverage; `min`: smallest fraction drawn (for the
/// time of the first square).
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
            // The window returns raw ids: the built-up bit (BUILT_BIT) is
            // dropped.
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

/// Sums the coverage into boxes of ~[`BOX_KM`]; returns the [`MAX_BOXES`] boxes
/// with the largest affected area among those above the threshold (sorted by
/// appearance time). The boxes are Δλ in longitude and Δφ = Δλ·cos φ₀ in
/// latitude (φ₀: middle latitude of the domain): they look square in Web
/// Mercator at that latitude.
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
    // Box indices are tied to the world grid (the boxes stay in place even if
    // the domain shifts).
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

/// Data loaded at startup and read by the computation (shared, not copied).
pub struct Datasets {
    pub cities: Arc<Vec<City>>,
    pub city_sites: Option<Arc<Vec<Site>>>,
    pub tt: Arc<TravelTimes>,
    pub vs30: Option<Arc<Vs30>>,
    pub regions: Option<Arc<Regions>>,
    pub slab: Option<Arc<Slab2>>,
    pub exposure: Option<Arc<Exposure>>,
    /// GEM package (optional): combined vulnerability curves per region
    /// ([`GemSlot`]).
    pub vuln: GemSlot,
    /// Critical facilities (`None` if absent).
    pub infra: Option<Arc<InfraMap>>,
    /// Road network (`None` if absent).
    pub roads: Option<Arc<RoadMap>>,
    pub ground: Option<Arc<Ground>>,
    pub tsunami: Option<Arc<crate::tsunami::TsunamiData>>,
    /// Device for the wave propagation; `None`: on the CPU.
    pub gpu: Option<crate::waves::Gpu>,
    /// Are the waves shown (otherwise they are not computed).
    pub waves: bool,
    pub quality: Quality,
    /// The user's Vs30 map: replaces the application's Vs30 in the land cells
    /// and cities it covers.
    pub user_vs30: Option<Arc<crate::userdata::UserVs30>>,
    /// The user's building inventory (points).
    pub inventory: Option<Arc<crate::userdata::Inventory>>,
}

/// Result of an inventory point.
#[derive(Clone, Copy, Debug, Default)]
pub struct InventoryRow {
    /// Ground motion (if within the model).
    pub motion: Option<seismira_core::shaking::Motion>,
    /// Vs30 used (m/s) and its source.
    pub vs30: f64,
    pub vs30_user: bool,
    /// Expected number of buildings with extensive damage + complete [median,
    /// −1τ, +1τ]; `None` if the region has no ESRM20 building mix.
    pub heavy: Option<[f64; 3]>,
}

/// Inventory result (in the order of the points).
pub struct InventoryResults {
    pub rows: Vec<InventoryRow>,
}

impl InventoryResults {
    /// Total expected buildings with extensive damage [median, −1τ, +1τ] and
    /// the number of buildings whose damage could be computed.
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

/// Quality setting (docs/arayuz.md): largest side of the fine grid and the
/// damage sampling step. The computation is in the background, so no setting
/// slows the interface; a low setting gives the result sooner and coarser.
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

    /// Largest side of the fine grid (cells). High and Ultra: the GPU texture
    /// limit ([`seismira_core::grid::MAX_DIM`]).
    pub fn max_dim(self) -> u32 {
        match self {
            Self::Low => 512,
            Self::Medium => 1024,
            Self::High | Self::Ultra => seismira_core::grid::MAX_DIM,
        }
    }

    /// Building damage sampling step, a multiple of the fine step (region
    /// total).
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

    /// Translation key.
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
            gpu,
            waves,
            quality,
            user_vs30,
            inventory,
            infra,
            roads,
        } = data;
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        // Tsunami in a separate thread (the global arrival computation can take
        // seconds; it must not delay the shaking results).
        if let Some(td) = tsunami {
            let (tx, flag, ctx, cities) = (tx.clone(), cancel.clone(), ctx.clone(), cities.clone());
            let _ = std::thread::Builder::new()
                .name("tsunami-hesabı".into())
                .spawn(move || {
                    let Some(r) = crate::tsunami::run(&quake, &td, &cities, &flag) else {
                        return;
                    };
                    let t_end = r.end_time();
                    if tx.send(JobMsg::Tsunami(r)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                    if let Some(t_end) = t_end.filter(|_| waves) {
                        crate::waves::run(
                            &quake,
                            t_end,
                            quality,
                            gpu.as_ref(),
                            |col, row, w, h, k| td.depth(col, row, w, h, k),
                            &flag,
                            |w| {
                                let _ = tx.send(JobMsg::Waves(w));
                            },
                            || ctx.request_repaint(),
                        );
                    }
                });
        }
        let flag = cancel.clone();
        std::thread::Builder::new()
            .name("sarsıntı-hesabı".into())
            .spawn(move || {
                let started = std::time::Instant::now();
                // Region of the crustal models: country of the epicentre (if at
                // sea, the nearest land within 100 km).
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
                        return; // cancelled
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
                let land_km = regions.as_deref().and_then(|r| {
                    seismira_core::region::nearest_land_km(
                        &r.map,
                        quake.epicenter,
                        seismira_core::warning::MAX_STATION_KM,
                    )
                });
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
                        land_km,
                        model_limit,
                    }))
                    .is_err()
                {
                    return;
                }
                ctx.request_repaint();
                // Critical facilities: those within the model's distance limit.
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
                    // The GEM curves may still be being prepared in the
                    // background at startup.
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

    /// Results received, and whether the job has ended (channel closed).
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

/// Vs30 window of the domain (base resolution; sea NaN): the map, overlaid with
/// the user's Vs30 (in the land cells it covers). `None` if there is neither a
/// map nor user data (reference soil everywhere).
pub fn vs30_window(
    vs30: Option<&Vs30>,
    user_vs30: Option<&crate::userdata::UserVs30>,
    domain: &seismira_core::grid::Domain,
) -> Option<Vec<f32>> {
    let map = map_window(vs30, domain);
    match user_vs30 {
        Some(u) => Some(overlay_user(map, u, domain)),
        None => map,
    }
}

/// Vs30 window of the application's own map.
fn map_window(vs30: Option<&Vs30>, domain: &seismira_core::grid::Domain) -> Option<Vec<f32>> {
    vs30?
        .window(domain.col0, domain.row0, domain.w, domain.h)
        .inspect_err(|e| log::error!("Vs30 penceresi okunamadı: {e}"))
        .ok()
}

/// The user's Vs30 over the map window.
fn overlay_user(
    window: Option<Vec<f32>>,
    u: &crate::userdata::UserVs30,
    domain: &seismira_core::grid::Domain,
) -> Vec<f32> {
    let base = domain.base;
    // The user's Vs30 map: in the land cells it covers (sea stays NaN; without
    // a map everything starts from the reference soil).
    let mut win = window.unwrap_or_else(|| {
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
    win
}

/// Shaking grid: the Vs30 window is read once, then the coarse pass and the
/// fine pass are sent. On the reference machine the fine pass takes ~0.2 s for
/// Mw 8.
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
    // With a user Vs30 map the map's own window is kept too: the precomputed
    // liquefaction layer contains that Vs30 and is moved to the user's.
    let (map_vs30, window) = match user_vs30 {
        Some(u) => {
            let map = map_window(vs30, &domain);
            (map.clone(), Some(overlay_user(map, u, &domain)))
        }
        None => (None, map_window(vs30, &domain)),
    };
    let step = domain.fine_step_for(quality.max_dim());
    // Combined ground failure coverage (liquefaction + landslide; for road
    // closure): grid and 1 − (1 − c_liq)(1 − c_ls).
    let mut gf_cov: Option<GroundCoverage> = None;
    for (s, fine) in [(step * COARSE_FACTOR, false), (step, true)] {
        let Some(g) = grid::compute(scenario, &domain, s, window.as_deref(), cancel) else {
            return; // cancelled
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
                // District borders are in the same drawing source, with shifted
                // ids.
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
        // `SEISMIRA_COARSE_ONLY=1`: only the coarse preliminary result (to
        // check its drawing with a screenshot; development).
        if !fine && std::env::var("SEISMIRA_COARSE_ONLY").is_ok_and(|v| v == "1") {
            return;
        }
        if fine && let Some(gr) = ground {
            let t0 = std::time::Instant::now();
            let change =
                map_vs30
                    .as_deref()
                    .zip(window.as_deref())
                    .map(|(base, new)| {
                        seismira_core::groundfailure::liquefaction_grid::Vs30Change { base, new }
                    });
            let Some(liq) = gr.liquefaction(&g, &domain, s, scenario.quake.mw, change, cancel)
            else {
                return; // cancelled or read error (logged)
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
            gf_cov = Some((liq.spec, liq.coverage.iter().map(|&c| [c, 0.0]).collect()));
            ctx.request_repaint();
            if gr.has_landslide() {
                let t0 = std::time::Instant::now();
                let Some(ls) = gr.landslide(&g, &domain, s, cancel) else {
                    return; // cancelled or read error (logged)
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
                        c[1] = l;
                    }
                } else if gf_cov.is_none() {
                    gf_cov = Some((ls.spec, ls.coverage.iter().map(|&c| [0.0, c]).collect()));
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
        // Multiple of the fine step for damage (1–4 depending on quality;
        // region total, each sampled cell represents step² cells).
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
                return; // cancelled
            };
            by_region = r;
            city = cities
                .iter()
                .zip(sites)
                .map(|(c, r)| {
                    r.motion?;
                    let id = reg.of_city(c)?;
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
        // GEM: regions with an ESRM20 stock are skipped (in Europe and Türkiye
        // the ESRM20 damage states are shown).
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
                    return; // cancelled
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

/// Road closure and hospital access:
/// roads inside the model's distance limit box + access margin, hospitals in
/// the same box (critical facility file), cities within the model.
fn road_results(
    scenario: &Scenario,
    roads: &RoadMap,
    infra: Option<&InfraMap>,
    cities: &[City],
    sites: &[SiteResult],
    gf: Option<&GroundCoverage>,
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
    let coverage = |lon: f64, lat: f64| -> [f32; 2] {
        let Some((spec, cov)) = gf else {
            return [0.0; 2];
        };
        let col = ((lon - spec.west).rem_euclid(360.0) / spec.cell).floor();
        let row = ((spec.north - lat) / spec.cell).floor();
        if col < 0.0 || row < 0.0 || col >= f64::from(spec.width) || row >= f64::from(spec.height) {
            return [0.0; 2];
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
        drawn: drawn_edges(&states),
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

/// Inventory points: intensity and (in a region with an ESRM20 building mix)
/// expected number of buildings with extensive damage = building count × the
/// extensive + complete fraction of the regional mix
/// ([`seismira_core::damage::city_fractions`], same method as for cities).
/// Ground: user Vs30 → USGS map → reference.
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
                let near = seismira_core::region::CITY_REGION_KM;
                let id = reg.map.id_near(p.lon, p.lat, near, |_| true)?;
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

/// Aggregates the fine grid by region; adds the city that shakes most in each
/// region (among the cities within the model).
fn region_results(
    regions: &Regions,
    grid: &seismira_core::grid::ShakeGrid,
    domain: &seismira_core::grid::Domain,
    step: u32,
    cities: &[City],
    sites: &[SiteResult],
) -> Option<Vec<RegionResult>> {
    use std::collections::HashMap;
    // The region raster must be on the same grid as Vs30; otherwise it cannot
    // be aggregated.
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
        let Some(id) = regions.of_city(c) else {
            continue;
        };
        if best.get(&id).is_none_or(|&(_, j)| m.jma > j) {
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

    #[test]
    fn closed_roads_are_drawn_last() {
        let st = |p_closed| seismira_core::roads::EdgeState {
            p_closed,
            ..Default::default()
        };
        let v = drawn_edges(&[st(0.9), st(0.1), st(0.3), st(0.5), st(0.2)]);
        assert_eq!(v, [2, 4, 0, 3]);
    }

    /// The user's Vs30 on the real liquefaction layer (data/ground and
    /// data/vs30 are not in the repository: skipped if absent), with the same
    /// shaking in every run.
    #[test]
    fn user_vs30_changes_liquefaction() {
        use seismira_core::groundfailure::liquefaction_grid::Vs30Change;
        let data = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../data"));
        let Ok(vs30) = load_vs30(&data.join("vs30/vs30.sras")) else {
            eprintln!("vs30.sras yok, atlandı");
            return;
        };
        let Ok(ground) = Ground::load(&data.join("ground"), &vs30) else {
            eprintln!("zemin katmanı yok, atlandı");
            return;
        };
        let g = vs30.grid();
        // Amik plain and Antakya: 1° × 1°, step 1.
        let domain = Domain {
            base: Base {
                west: g.west,
                north: g.north,
                cell: g.cell,
            },
            col0: ((35.9 - g.west) / g.cell) as i64,
            row0: ((g.north - 36.8) / g.cell) as i64,
            w: 120,
            h: 120,
        };
        let n = 120 * 120;
        let shake = ShakeGrid {
            spec: GridSpec {
                west: 35.9,
                north: 36.8,
                cell: g.cell,
                width: 120,
                height: 120,
            },
            class: vec![6; n],
            jma: vec![5.6; n],
            t_p: vec![1.0; n],
            t_s: vec![2.0; n],
            t_end: vec![30.0; n],
            rise: vec![0.4; n],
            pgv: vec![60.0; n],
            pga: vec![0.4; n],
            pgv_tau: vec![0.3; n],
            pga_tau: vec![0.3; n],
        };
        let base = map_window(Some(&vs30), &domain).unwrap();
        let run = |new: Option<&[f32]>| {
            let change = new.map(|new| Vs30Change { base: &base, new });
            ground
                .liquefaction(&shake, &domain, 1, 7.8, change, &AtomicBool::new(false))
                .unwrap()
                .coverage
        };
        let sum = |c: &[f32]| c.iter().map(|&x| f64::from(x)).sum::<f64>();
        let plain = run(None);
        assert!(sum(&plain) > 0.0);
        // The same Vs30: nothing changes.
        assert_eq!(run(Some(&base)), plain);
        // 20% softer: every computed cell rises; 700 m/s: nothing is left.
        let soft: Vec<f32> = base.iter().map(|v| v * 0.8).collect();
        let soft = run(Some(&soft));
        for (a, b) in soft.iter().zip(&plain) {
            assert!(if *b > 0.0 { a > b } else { *a == 0.0 }, "{a} {b}");
        }
        eprintln!("kaplama toplamı: {:.1} → {:.1}", sum(&plain), sum(&soft));
        assert_eq!(sum(&run(Some(&vec![700.0; n]))), 0.0);
    }

    /// User data enters the computation (end to end, without opening a window):
    /// the actual Kahramanmaraş scenario, a user Vs30 map of 180 m/s covering
    /// Antakya and three inventory points. Uses the data in the repository
    /// (regions, ESRM20, ak135); the USGS Vs30 map is not used (it is not in
    /// the repository).
    #[test]
    fn user_data_enters_computation() {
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
                pt(36.16, 36.20, 100.0), // Antakya (inside the user Vs30)
                pt(37.30, 37.49, 100.0), // Pazarcık (outside it)
                pt(32.85, 39.93, 50.0),  // Ankara (outside the model limit)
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
                gpu: None,
                waves: false,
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
        // Pazarcık is the same in both computations (outside the user map).
        assert_eq!(b.heavy, without.rows[1].heavy);
        let (tot, covered) = with.totals(&inv);
        assert_eq!(covered, 200.0);
        assert!(tot[1] <= tot[0] && tot[0] <= tot[2], "{tot:?}");
    }

    /// 2×2 grid, step 1; all cells in region 7, two of them with the built-up
    /// bit.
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
    fn region_total_counts_built_up_cells() {
        let (g, d, ids) = fixture();
        let cov = vec![0.5_f32; 4];
        let r = ground_by_region([&cov, &cov, &cov], 0.01, &g, &d, 1, &ids);
        assert_eq!(r.len(), 1, "tek bölge (7) beklenir: {r:?}");
        assert_eq!(r[0].id, 7);
        // All four cells are counted (not only the two that are not built-up).
        let cell_km2: f64 = (0..2)
            .map(|row| {
                let (_, lat) = g.spec.center(0, row);
                2.0 * (6371.0088 * 0.1_f64.to_radians()).powi(2) * lat.to_radians().cos()
            })
            .sum();
        assert!((r[0].km2[0] - 0.5 * cell_km2).abs() < 1e-6 * cell_km2);
    }

    #[test]
    fn box_region_drops_built_up_bit() {
        let (g, d, ids) = fixture();
        let mut cov = vec![0.1_f32; 4];
        cov[0] = 0.9; // highest coverage in the built-up cell
        let b = ground_boxes(GroundKind::Landslide, &cov, &g, &d, 1, Some(&ids));
        assert!(!b.is_empty());
        assert!(b.iter().all(|b| b.region == 7), "{b:?}");
    }
}
