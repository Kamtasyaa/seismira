//! Tsunami wave propagation in the background (docs/bilim.md 7.10, stage 3):
//! seismira-core `swe` planned for the scenario and stepped on the GPU
//! (waves.wgsl), or on the CPU if the device has no compute shaders.
//!
//! The computation runs once and records an image of the sea level every few
//! tens of simulated seconds; the map shows the two images around the clock
//! time. So what is seen is a pure function of the simulation time, and the
//! timeline can be moved back and forth.

use crate::compute::Quality;
use eframe::wgpu;
use seismira_core::quake::Quake;
use seismira_core::swe::{self, FrameSpec, Plan};
use seismira_core::tsunami::travel::G;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

/// Device shared with the drawing.
#[derive(Clone)]
pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

/// Storage buffers of waves.wgsl.
const STORAGE_BUFFERS: u32 = 5;

impl Gpu {
    /// `None` if the device cannot run the compute shader (OpenGL fallback:
    /// eframe asks for WebGL2 limits there).
    pub fn new(rs: &eframe::egui_wgpu::RenderState) -> Option<Self> {
        let compute = rs
            .adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::COMPUTE_SHADERS);
        let l = rs.device.limits();
        (compute
            && l.max_storage_buffers_per_shader_stage >= STORAGE_BUFFERS
            && l.max_compute_workgroup_size_x >= 64)
            .then(|| Self {
                device: rs.device.clone(),
                queue: rs.queue.clone(),
            })
    }
}

/// Recorded images; filled by the computation while the map reads them.
pub struct Waves {
    pub spec: FrameSpec,
    /// Number of images when finished (the first one is t = 0).
    pub total: usize,
    frames: RwLock<Vec<Arc<Vec<i8>>>>,
}

impl Waves {
    fn new(spec: FrameSpec, total: usize) -> Self {
        Self {
            spec,
            total,
            frames: RwLock::new(Vec::with_capacity(total)),
        }
    }

    fn push(&self, f: Vec<i8>) {
        if let Ok(mut v) = self.frames.write() {
            v.push(Arc::new(f));
        }
    }

    pub fn len(&self) -> usize {
        self.frames.read().map_or(0, |v| v.len())
    }

    pub fn frame(&self, k: usize) -> Option<Arc<Vec<i8>>> {
        self.frames.read().ok()?.get(k).cloned()
    }

    /// Images around time `t` (s) and the weight of the second; `None` if they
    /// are not computed yet. After the end: the last image.
    pub fn at(&self, t: f64) -> Option<(usize, usize, f32)> {
        let x = (t / self.spec.interval).clamp(0.0, (self.total - 1) as f64);
        let a = x.floor() as usize;
        let b = (a + 1).min(self.total - 1);
        (b < self.len()).then_some((a, b, (x - a as f64) as f32))
    }
}

/// Cell updates allowed per quality setting (on the CPU a third of it, so that
/// the shaking results are not delayed). Reference machine, Iris Xe: see
/// docs/bilim.md 7.10.
fn work_limit(q: Quality, gpu: bool) -> f64 {
    let w = match q {
        Quality::Low => 1.0e9,
        Quality::Medium => 3.0e9,
        Quality::High => 6.0e9,
        Quality::Ultra => 2.0e10,
    };
    if gpu { w } else { w / 3.0 }
}

/// Runs the propagation up to `t_end` (s). `start` receives the store as soon
/// as the first image is ready, `progress` is called after every image.
#[allow(clippy::too_many_arguments)]
pub fn run(
    q: &Quake,
    t_end: f64,
    quality: Quality,
    gpu: Option<&Gpu>,
    read: impl Fn(i64, i64, u32, u32, u32) -> Vec<f32>,
    cancel: &AtomicBool,
    start: impl FnOnce(Arc<Waves>),
    progress: impl Fn(),
) {
    let t0 = Instant::now();
    let Some(plan) = swe::plan(q, t_end, work_limit(quality, gpu.is_some()), read, cancel) else {
        return;
    };
    let waves = Arc::new(Waves::new(plan.frames, plan.n_frames + 1));
    waves.push(plan.frames.encode(&plan.domain, &plan.eta0));
    start(waves.clone());
    progress();
    let info = format!(
        "{} × {} ({:.0}′), Δt {:.1} s, {} görüntü ({:.0} s aralık), hazırlık {} ms",
        plan.domain.width,
        plan.domain.height,
        plan.domain.cell * 60.0,
        plan.dt,
        waves.total,
        plan.frames.interval,
        t0.elapsed().as_millis(),
    );
    let t1 = Instant::now();
    let done = match gpu {
        Some(g) => on_gpu(g, &plan, &waves, cancel, &progress),
        None => on_cpu(plan, &waves, cancel, &progress),
    };
    if done {
        log::info!(
            "tsunami dalgaları: {info}; {} {:.1} s",
            if gpu.is_some() { "GPU" } else { "işlemci" },
            t1.elapsed().as_secs_f64()
        );
    }
}

/// `false` if cancelled.
fn on_cpu(plan: Plan, waves: &Waves, cancel: &AtomicBool, progress: &impl Fn()) -> bool {
    let domain = plan.domain.clone();
    let mut s = swe::Solver::new(plan.domain, plan.dt, plan.eta0);
    for _ in 0..plan.n_frames {
        for _ in 0..plan.steps_per_frame {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            s.step();
        }
        waves.push(waves.spec.encode(&domain, s.eta()));
        progress();
    }
    true
}

/// Target duration of one submission: the drawing shares the queue, so the
/// steps are handed over in short pieces.
const SLICE_S: f64 = 0.004;

/// Waits for `flag` (set by a wgpu callback). Polls instead of a blocking wait:
/// that would hold the lock the drawing thread needs to submit.
fn wait(device: &wgpu::Device, flag: &AtomicBool) -> bool {
    let started = Instant::now();
    while !flag.load(Ordering::Acquire) {
        if device.poll(wgpu::PollType::Poll).is_err() || started.elapsed().as_secs() > 20 {
            return false;
        }
        std::thread::sleep(Duration::from_micros(200));
    }
    true
}

/// `false` if cancelled or the device failed.
fn on_gpu(
    gpu: &Gpu,
    plan: &Plan,
    waves: &Waves,
    cancel: &AtomicBool,
    progress: &impl Fn(),
) -> bool {
    use wgpu::util::DeviceExt;
    let (device, queue) = (&gpu.device, &gpu.queue);
    let d = &plan.domain;
    let bytes = (d.depth.len() * 4) as u64;
    let storage = wgpu::BufferUsages::STORAGE;
    let init = |label, contents: &[u8], usage| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents,
            usage,
        })
    };
    #[repr(C)]
    #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
    struct Params {
        width: u32,
        height: u32,
        r4: f32,
        g: f32,
    }
    let params = Params {
        width: d.width as u32,
        height: d.height as u32,
        r4: d.r4(plan.dt),
        g: G as f32,
    };
    let rows: Vec<[f32; 4]> = d
        .rows(plan.dt)
        .iter()
        .map(|r| [r.r1, r.r2, r.cos_n, r.cos_s])
        .collect();
    let eta0: Vec<f32> = plan
        .eta0
        .iter()
        .zip(&d.depth)
        .map(|(&e, &h)| if h > 0.0 { e } else { 0.0 })
        .collect();
    let uniform = init(
        "dalga ayarları",
        bytemuck::bytes_of(&params),
        wgpu::BufferUsages::UNIFORM,
    );
    let rows = init("dalga satırları", bytemuck::cast_slice(&rows), storage);
    let depth = init("dalga derinliği", bytemuck::cast_slice(&d.depth), storage);
    let eta = init(
        "dalga yüksekliği",
        bytemuck::cast_slice(&eta0),
        storage | wgpu::BufferUsages::COPY_SRC,
    );
    // wgpu fills new buffers with zeros.
    let empty = |label, usage| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: bytes,
            usage,
            mapped_at_creation: false,
        })
    };
    let flux_e = empty("dalga akısı D", storage);
    let flux_s = empty("dalga akısı G", storage);
    let staging = empty(
        "dalga görüntüsü",
        wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
    );
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let read = wgpu::BufferBindingType::Storage { read_only: true };
    let write = wgpu::BufferBindingType::Storage { read_only: false };
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("dalga"),
        entries: &[
            entry(0, wgpu::BufferBindingType::Uniform),
            entry(1, read),
            entry(2, read),
            entry(3, write),
            entry(4, write),
            entry(5, write),
        ],
    });
    let buffers = [&uniform, &rows, &depth, &eta, &flux_e, &flux_s];
    let entries: Vec<_> = buffers
        .iter()
        .enumerate()
        .map(|(k, b)| wgpu::BindGroupEntry {
            binding: k as u32,
            resource: b.as_entire_binding(),
        })
        .collect();
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("dalga"),
        layout: &layout,
        entries: &entries,
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("dalga"),
        source: wgpu::ShaderSource::Wgsl(include_str!("waves.wgsl").into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("dalga"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = |name| {
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(name),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some(name),
            compilation_options: Default::default(),
            cache: None,
        })
    };
    let (momentum, continuity) = (pipeline("momentum"), pipeline("continuity"));
    let groups = (params.width.div_ceil(64), params.height);

    let mut slice = 1usize;
    for _ in 0..plan.n_frames {
        let mut left = plan.steps_per_frame;
        while left > 0 {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            let n = slice.min(left);
            left -= n;
            let mut enc = device.create_command_encoder(&Default::default());
            {
                let mut pass = enc.begin_compute_pass(&Default::default());
                pass.set_bind_group(0, &group, &[]);
                for _ in 0..n {
                    pass.set_pipeline(&momentum);
                    pass.dispatch_workgroups(groups.0, groups.1, 1);
                    pass.set_pipeline(&continuity);
                    pass.dispatch_workgroups(groups.0, groups.1, 1);
                }
            }
            if left == 0 {
                enc.copy_buffer_to_buffer(&eta, 0, &staging, 0, bytes);
            }
            let started = Instant::now();
            queue.submit([enc.finish()]);
            let flag = Arc::new(AtomicBool::new(false));
            let f = flag.clone();
            queue.on_submitted_work_done(move || f.store(true, Ordering::Release));
            if !wait(device, &flag) {
                log::error!("tsunami dalgaları: GPU yanıt vermedi");
                return false;
            }
            // Follow the target duration (only from full slices).
            if n == slice {
                let per_step = started.elapsed().as_secs_f64() / n as f64;
                slice = ((SLICE_S / per_step) as usize).clamp(1, 2 * slice);
            }
        }
        let flag = Arc::new(AtomicBool::new(false));
        let ok = Arc::new(AtomicBool::new(false));
        let (f, o) = (flag.clone(), ok.clone());
        staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            o.store(r.is_ok(), Ordering::Release);
            f.store(true, Ordering::Release);
        });
        if !wait(device, &flag) || !ok.load(Ordering::Acquire) {
            log::error!("tsunami dalgaları: GPU sonucu okunamadı");
            return false;
        }
        match staging.slice(..).get_mapped_range() {
            Ok(view) => waves.push(waves.spec.encode(d, bytemuck::cast_slice(&view))),
            Err(e) => {
                log::error!("tsunami dalgaları: {e}");
                return false;
            }
        }
        staging.unmap();
        progress();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Device without a window; `None` where there is no GPU (CI).
    fn headless() -> Option<Gpu> {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).ok()?;
        Some(Gpu { device, queue })
    }

    #[test]
    fn gpu_matches_cpu() {
        let Some(gpu) = headless() else {
            eprintln!("GPU yok, atlandı");
            return;
        };
        let mut q = Quake::new((179.5, 38.0));
        q.mw = 8.0;
        q.depth_km = 20.0;
        q.dip = 15.0;
        q.rake = 90.0;
        // Sloping sea with a square island.
        let read = |c: i64, r: i64, w: u32, h: u32, k: u32| {
            (0..(w / k) * (h / k))
                .map(|i| {
                    let x = (c + i64::from(i % (w / k) * k)).rem_euclid(21_600);
                    let y = r + i64::from(i / (w / k) * k);
                    if (150..260).contains(&x) && (3000..3120).contains(&y) {
                        f32::NAN
                    } else {
                        1500.0 + (y % 3000) as f32
                    }
                })
                .collect()
        };
        let cancel = AtomicBool::new(false);
        let store = |gpu: Option<&Gpu>| {
            let plan = swe::plan(&q, 1800.0, 1e8, read, &cancel).unwrap();
            let w = Waves::new(plan.frames, plan.n_frames + 1);
            w.push(plan.frames.encode(&plan.domain, &plan.eta0));
            assert!(match gpu {
                Some(g) => on_gpu(g, &plan, &w, &cancel, &|| {}),
                None => on_cpu(plan, &w, &cancel, &|| {}),
            });
            w
        };
        let (a, b) = (store(Some(&gpu)), store(None));
        assert_eq!(a.len(), a.total);
        assert_eq!(a.len(), b.len());
        let (fa, fb) = (a.frame(a.len() - 1).unwrap(), b.frame(b.len() - 1).unwrap());
        assert!(fb.iter().any(|v| v.unsigned_abs() > 20), "dalga yok");
        for (x, y) in fa.iter().zip(fb.iter()) {
            assert!((i16::from(*x) - i16::from(*y)).abs() <= 1, "{x} {y}");
        }
    }

    #[test]
    fn images_around_a_time() {
        let spec = FrameSpec {
            west: 0.0,
            north: 0.0,
            cell: 1.0,
            width: 1,
            height: 1,
            merge: 1,
            interval: 30.0,
            scale: 1.0,
        };
        let w = Waves::new(spec, 4);
        w.push(vec![0]);
        assert_eq!(w.at(0.0), None);
        w.push(vec![1]);
        assert_eq!(w.at(15.0), Some((0, 1, 0.5)));
        assert_eq!(w.at(45.0), None);
        w.push(vec![2]);
        w.push(vec![3]);
        assert_eq!(w.at(45.0), Some((1, 2, 0.5)));
        assert_eq!(w.at(1e6), Some((3, 3, 0.0)));
    }
}
