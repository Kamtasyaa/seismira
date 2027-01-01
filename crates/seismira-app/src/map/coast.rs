//! High-resolution land and lake tiles (`data/coast/osm_land.scoast`: land
//! polygons from the OpenStreetMap coastline, ODbL; `data/lakes/lakes.scoast`:
//! HydroLAKES, CC BY 4.0; both in the format [`seismira_core::coast`]).
//!
//! Natural Earth 1:10m is coarse at close range; once the scale passes the
//! [`FROM_SCALE`] thresholds the land and lake fills are drawn from these tiles. Only the
//! visible tiles (and a thin margin around them) are decoded and triangulated
//! in the background and uploaded to the GPU; unused ones are dropped when the
//! memory budget is exceeded (CLAUDE.md Section 11: data is not loaded as a
//! whole, the interface is not blocked). If the tiles of the visible level are
//! not complete, the next coarser level is drawn, and failing that Natural
//! Earth (a half-finished coast is never shown).

use eframe::egui;
use eframe::wgpu::{self, util::DeviceExt as _};
use seismira_core::coast::{CoastFile, Mesh, tiles_in};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

/// The tile sets: one file each, drawn instead of the Natural Earth layer of
/// the same kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Set {
    Land,
    Lakes,
}

impl Set {
    pub const ALL: [Set; 2] = [Set::Land, Set::Lakes];

    /// Path in the data directory.
    fn file(self) -> &'static str {
        match self {
            Set::Land => "coast/osm_land.scoast",
            Set::Lakes => "lakes/lakes.scoast",
        }
    }
}

/// Each level in the file (the lake file has only the first two) is drawn from
/// this scale (world width, points)
/// onwards. The land tolerance (seismira-data coast.rs `LAND`) reaches ~0.7
/// points at the next threshold; the first threshold is the scale at which
/// Natural Earth 1:10m becomes coarse (visual setting).
const FROM_SCALE: [f64; 3] = [25_000.0, 70_000.0, 470_000.0];

/// Memory budget of the tiles of a set kept on the GPU (bytes).
const GPU_BUDGET: usize = 256 << 20;

/// Number of background decoder threads of a set.
const WORKERS: usize = 2;

/// Tile key: (level in the file, tx, ty).
pub type Key = (u8, u32, u32);

type Queue = Arc<(Mutex<Vec<Key>>, Condvar)>;

enum Slot {
    /// Queued or being decoded.
    Requested,
    /// Nothing to draw (all sea, or no lake).
    Empty,
    /// On the GPU; frame in which it was last used.
    Gpu(u64),
}

/// CPU side of the tiles: file, job queue, states.
pub struct CoastTiles {
    set: Set,
    file: Arc<CoastFile<memmap2::Mmap>>,
    queue: Queue,
    results: Option<Receiver<(Key, Option<Mesh>)>>,
    slots: HashMap<Key, Slot>,
    frame: u64,
    gpu_bytes: usize,
}

/// Tiles of all sets on the GPU; lives in egui-wgpu's `CallbackResources`.
#[derive(Default)]
pub struct CoastGpu {
    tiles: [HashMap<Key, GpuTile>; Set::ALL.len()],
}

struct GpuTile {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
    bytes: usize,
}

impl CoastGpu {
    /// Draws the tiles with `pipeline` (map fill) and the bound uniform slice.
    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'static>,
        set: Set,
        keys: &[Key],
        copies: std::ops::Range<u32>,
    ) {
        for k in keys {
            if let Some(t) = self.tiles[set as usize].get(k) {
                pass.set_vertex_buffer(0, t.vertices.slice(..));
                pass.set_index_buffer(t.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..t.count, 0, copies.clone());
            }
        }
    }
}

impl CoastTiles {
    /// Opens the file (`None` if absent: continue with Natural Earth).
    pub fn open(data_dir: &Path, set: Set) -> Option<Self> {
        let path = data_dir.join(set.file());
        let file = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) => {
                log::info!("yüksek çözünürlüklü karolar yok ({}): {e}", path.display());
                return None;
            }
        };
        // SAFETY: same as compute::load_vs30 (read-only data file).
        #[allow(unsafe_code)]
        let map = match unsafe { memmap2::Mmap::map(&file) } {
            Ok(m) => m,
            Err(e) => {
                log::error!("{}: {e}", path.display());
                return None;
            }
        };
        match CoastFile::open(map) {
            Ok(f) => {
                log::info!("{}: {} düzey", path.display(), f.levels().len());
                Some(Self {
                    set,
                    file: Arc::new(f),
                    queue: Arc::new((Mutex::new(Vec::new()), Condvar::new())),
                    results: None,
                    slots: HashMap::new(),
                    frame: 0,
                    gpu_bytes: 0,
                })
            }
            Err(e) => {
                log::error!("{}: {e}", path.display());
                None
            }
        }
    }

    /// Starts the decoders on first use (the context is needed to request a
    /// redraw when a result arrives).
    fn start_workers(&mut self, ctx: &egui::Context) {
        let (tx, rx) = channel();
        for i in 0..WORKERS {
            let (file, queue, tx, ctx): (_, _, Sender<_>, _) = (
                self.file.clone(),
                self.queue.clone(),
                tx.clone(),
                ctx.clone(),
            );
            let spawned = std::thread::Builder::new()
                .name(format!("karo-{:?}-{i}", self.set))
                .spawn(move || {
                    loop {
                        let key = {
                            let (lock, cv) = &*queue;
                            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
                            loop {
                                if let Some(k) = q.pop() {
                                    break k;
                                }
                                q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
                            }
                        };
                        let mesh = match file.mesh(usize::from(key.0), key.1, key.2) {
                            Ok(m) => m.filter(|m| !m.indices.is_empty()),
                            Err(e) => {
                                log::error!("karo {key:?}: {e}");
                                None
                            }
                        };
                        if tx.send((key, mesh)).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                    }
                });
            if let Err(e) = spawned {
                log::error!("karo çözücüsü başlatılamadı: {e}");
            }
        }
        self.results = Some(rx);
    }

    /// Tiles to draw in this frame (`None`: draw the Natural Earth layer).
    /// Queues the missing tiles; requests left over from the previous view that
    /// have not started are dropped.
    pub fn plan(
        &mut self,
        ctx: &egui::Context,
        center: [f64; 2],
        scale: f64,
        size: egui::Vec2,
    ) -> Option<Vec<Key>> {
        self.frame += 1;
        let levels = self.file.levels().len().min(FROM_SCALE.len());
        let wanted = (0..levels).rev().find(|&l| scale >= FROM_SCALE[l])?;
        if self.results.is_none() {
            self.start_workers(ctx);
        }
        let half = [
            f64::from(size.x) / 2.0 / scale,
            f64::from(size.y) / 2.0 / scale,
        ];
        let range = |m: f64| {
            (
                center[0] - half[0] * m,
                center[0] + half[0] * m,
                center[1] - half[1] * m,
                center[1] + half[1] * m,
            )
        };
        let file = self.file.clone();
        let keys = |level: usize, m: f64| -> Vec<Key> {
            let (x0, x1, y0, y1) = range(m);
            tiles_in(file.levels()[level].z, x0, x1, y0, y1)
                .into_iter()
                .map(|(tx, ty)| (level as u8, tx, ty))
                .collect()
        };

        // Requests: visible tiles (closest to the centre first) + a margin
        // around them.
        let visible = keys(wanted, 1.0);
        let mut want: Vec<Key> = visible.clone();
        let near: HashSet<Key> = visible.iter().copied().collect();
        want.extend(keys(wanted, 1.5).into_iter().filter(|k| !near.contains(k)));
        self.request(&want, center);

        // Finest complete level.
        for level in (0..=wanted).rev() {
            let ks = if level == wanted {
                visible.clone()
            } else {
                keys(level, 1.0)
            };
            let complete = ks
                .iter()
                .all(|k| matches!(self.slots.get(k), Some(Slot::Empty | Slot::Gpu(_))));
            if complete {
                let frame = self.frame;
                let mut draw = Vec::new();
                for k in ks {
                    if let Some(Slot::Gpu(used)) = self.slots.get_mut(&k) {
                        *used = frame;
                        draw.push(k);
                    }
                }
                return Some(draw);
            }
        }
        None
    }

    fn request(&mut self, want: &[Key], center: [f64; 2]) {
        let (lock, cv) = &*self.queue;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        // Old requests that have not started are dropped.
        for k in q.drain(..) {
            if matches!(self.slots.get(&k), Some(Slot::Requested)) {
                self.slots.remove(&k);
            }
        }
        let mut new: Vec<Key> = want
            .iter()
            .copied()
            .filter(|k| !self.slots.contains_key(k))
            .collect();
        if new.is_empty() {
            return;
        }
        // The end of the queue is taken first: the tile nearest the centre goes
        // last.
        let file = &self.file;
        let dist = |k: &Key| {
            let n = f64::from(1u32 << file.levels()[usize::from(k.0)].z);
            let dx = (f64::from(k.1) + 0.5) / n - center[0];
            let dx = dx - dx.round(); // horizontal repetition
            let dy = (f64::from(k.2) + 0.5) / n - center[1];
            dx * dx + dy * dy
        };
        new.sort_by(|a, b| dist(b).total_cmp(&dist(a)));
        for k in &new {
            self.slots.insert(*k, Slot::Requested);
        }
        q.extend(new);
        cv.notify_all();
    }

    /// Uploads the tiles that have arrived to the GPU and drops old ones when
    /// the budget is exceeded.
    pub fn upload(&mut self, device: &wgpu::Device, gpu: &mut CoastGpu) {
        let Some(rx) = &self.results else { return };
        let tiles = &mut gpu.tiles[self.set as usize];
        while let Ok((key, mesh)) = rx.try_recv() {
            // Even if the request was dropped in the meantime the result is
            // used (its cost has been paid).
            let Some(mesh) = mesh else {
                self.slots.insert(key, Slot::Empty);
                continue;
            };
            let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("harita karosu"),
                contents: bytemuck::cast_slice(&mesh.vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("harita karosu"),
                contents: bytemuck::cast_slice(&mesh.indices),
                usage: wgpu::BufferUsages::INDEX,
            });
            let bytes = mesh.vertices.len() * 8 + mesh.indices.len() * 4;
            self.gpu_bytes += bytes;
            if let Some(old) = tiles.insert(
                key,
                GpuTile {
                    vertices,
                    indices,
                    count: mesh.indices.len() as u32,
                    bytes,
                },
            ) {
                self.gpu_bytes -= old.bytes;
            }
            self.slots.insert(key, Slot::Gpu(self.frame));
        }
        if self.gpu_bytes > GPU_BUDGET {
            let mut old: Vec<(u64, Key)> = self
                .slots
                .iter()
                .filter_map(|(k, s)| match s {
                    Slot::Gpu(used) if *used + 1 < self.frame => Some((*used, *k)),
                    _ => None,
                })
                .collect();
            old.sort_unstable();
            for (_, k) in old {
                if self.gpu_bytes <= GPU_BUDGET * 3 / 4 {
                    break;
                }
                if let Some(t) = tiles.remove(&k) {
                    self.gpu_bytes -= t.bytes;
                }
                self.slots.remove(&k);
            }
        }
        // Empty tiles are cheap but must not accumulate without limit.
        if self.slots.len() > 200_000 {
            self.slots.retain(|_, s| !matches!(s, Slot::Empty));
        }
    }
}
