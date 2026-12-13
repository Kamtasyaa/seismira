//! Yüksek çözünürlüklü kara karoları (`data/coast/osm_land.scoast`;
//! OpenStreetMap kıyı çizgisinden kara çokgenleri, ODbL; biçim
//! [`seismira_core::coast`]).
//!
//! Natural Earth 1:10m yakın ölçekte kaba kalır; ölçek [`FROM_SCALE`]
//! eşiklerini geçince kara dolgusu bu karolardan çizilir. Yalnızca görünen
//! karolar (ve çevresinde ince bir pay) arka planda çözülüp üçgenlenir,
//! GPU'ya yüklenir; kullanılmayanlar bellek bütçesi aşılınca atılır
//! (CLAUDE.md Bölüm 11: veri topyekün belleğe alınmaz, arayüz bloklanmaz).
//! Görünen düzeyin karoları tamamlanmadıysa bir kaba düzey, o da yoksa
//! Natural Earth çizilir (yarım kıyı görünmez).

use eframe::egui;
use eframe::wgpu::{self, util::DeviceExt as _};
use seismira_core::coast::{CoastFile, Mesh, tiles_in};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

pub const FILE: &str = "osm_land.scoast";

/// Dosyadaki her düzey bu ölçekten (dünya genişliği, point) itibaren
/// çizilir. Düzey toleransı (seismira-data coast.rs `LEVELS`) bir sonraki
/// eşikte ~0,7 point'e ulaşır; ilk eşik Natural Earth 1:10m'in kabalaştığı
/// ölçektir (görsel ayar).
const FROM_SCALE: [f64; 3] = [25_000.0, 70_000.0, 470_000.0];

/// GPU'da tutulan karoların bellek bütçesi (bayt).
const GPU_BUDGET: usize = 256 << 20;

/// Arka plan çözücü iş parçacığı sayısı.
const WORKERS: usize = 3;

/// Karo anahtarı: (dosyadaki düzey, tx, ty).
pub type Key = (u8, u32, u32);

type Queue = Arc<(Mutex<Vec<Key>>, Condvar)>;

enum Slot {
    /// Kuyrukta ya da çözülüyor.
    Requested,
    Sea,
    /// GPU'da; son kullanıldığı kare.
    Gpu(u64),
}

/// Karoların CPU tarafı: dosya, iş kuyruğu, durumlar.
pub struct CoastTiles {
    file: Arc<CoastFile<memmap2::Mmap>>,
    queue: Queue,
    results: Option<Receiver<(Key, Option<Mesh>)>>,
    slots: HashMap<Key, Slot>,
    frame: u64,
    gpu_bytes: usize,
}

/// GPU'daki karolar; egui-wgpu `CallbackResources` içinde yaşar.
#[derive(Default)]
pub struct CoastGpu {
    tiles: HashMap<Key, GpuTile>,
}

struct GpuTile {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
    bytes: usize,
}

impl CoastGpu {
    /// Karoları `pipeline` (harita dolgusu) ve bağlı uniform dilimiyle çizer.
    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'static>,
        keys: &[Key],
        copies: std::ops::Range<u32>,
    ) {
        for k in keys {
            if let Some(t) = self.tiles.get(k) {
                pass.set_vertex_buffer(0, t.vertices.slice(..));
                pass.set_index_buffer(t.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..t.count, 0, copies.clone());
            }
        }
    }
}

impl CoastTiles {
    /// Dosyayı açar (yoksa `None`: Natural Earth ile devam).
    pub fn open(data_dir: &Path) -> Option<Self> {
        let path = data_dir.join("coast").join(FILE);
        let file = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) => {
                log::info!("yüksek çözünürlüklü kıyı yok ({}): {e}", path.display());
                return None;
            }
        };
        // SAFETY: compute::load_vs30 ile aynı (salt okunur veri dosyası).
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
                log::info!("yüksek çözünürlüklü kıyı: {} düzey", f.levels().len());
                Some(Self {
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

    /// Çözücüleri ilk kullanımda başlatır (sonuç gelince yeniden çizim
    /// istemek için bağlam gerekir).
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
                .name(format!("kıyı-{i}"))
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
                                log::error!("kıyı karosu {key:?}: {e}");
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
                log::error!("kıyı çözücüsü başlatılamadı: {e}");
            }
        }
        self.results = Some(rx);
    }

    /// Bu karede çizilecek karolar (`None`: Natural Earth karası çizilsin).
    /// Eksik karoları kuyruğa koyar; önceki görünümden kalan, henüz
    /// başlanmamış istekler atılır.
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

        // İstekler: görünen karolar (merkeze yakın önce) + çevresinde pay.
        let visible = keys(wanted, 1.0);
        let mut want: Vec<Key> = visible.clone();
        let near: HashSet<Key> = visible.iter().copied().collect();
        want.extend(keys(wanted, 1.5).into_iter().filter(|k| !near.contains(k)));
        self.request(&want, center);

        // En ince tamamlanmış düzey.
        for level in (0..=wanted).rev() {
            let ks = if level == wanted {
                visible.clone()
            } else {
                keys(level, 1.0)
            };
            let complete = ks
                .iter()
                .all(|k| matches!(self.slots.get(k), Some(Slot::Sea | Slot::Gpu(_))));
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
        // Başlanmamış eski istekler atılır.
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
        // Kuyruğun sonu önce alınır: merkeze en yakın karo sona.
        let file = &self.file;
        let dist = |k: &Key| {
            let n = f64::from(1u32 << file.levels()[usize::from(k.0)].z);
            let dx = (f64::from(k.1) + 0.5) / n - center[0];
            let dx = dx - dx.round(); // yatay tekrar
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

    /// Gelen karoları GPU'ya yükler, bütçe aşılınca eski karoları atar.
    pub fn upload(&mut self, device: &wgpu::Device, gpu: &mut CoastGpu) {
        let Some(rx) = &self.results else { return };
        while let Ok((key, mesh)) = rx.try_recv() {
            // Bu arada istek atıldıysa da sonuç kullanılır (bedeli ödendi).
            let Some(mesh) = mesh else {
                self.slots.insert(key, Slot::Sea);
                continue;
            };
            let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("kıyı karosu"),
                contents: bytemuck::cast_slice(&mesh.vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("kıyı karosu"),
                contents: bytemuck::cast_slice(&mesh.indices),
                usage: wgpu::BufferUsages::INDEX,
            });
            let bytes = mesh.vertices.len() * 8 + mesh.indices.len() * 4;
            self.gpu_bytes += bytes;
            if let Some(old) = gpu.tiles.insert(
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
                if let Some(t) = gpu.tiles.remove(&k) {
                    self.gpu_bytes -= t.bytes;
                }
                self.slots.remove(&k);
            }
        }
        // Deniz karoları ucuzdur ama sınırsız birikmesin.
        if self.slots.len() > 200_000 {
            self.slots.retain(|_, s| !matches!(s, Slot::Sea));
        }
    }
}
