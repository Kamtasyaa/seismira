//! Map widget: panning, zooming, horizontal repetition, epicentre selection.

mod coast;
mod gpu;
mod grid_gpu;
mod region_lines;
pub mod view;
mod waves_gpu;

pub use region_lines::RegionLines;

/// Offset of the district ids in the shared drawing source (province ids go up
/// to 4,596; [`seismira_core::region::ID_MASK`] 0x7FFF).
pub const DISTRICT_ID_OFFSET: seismira_core::region::RegionId = 0x4000;

/// Are district borders drawn on the map. User decision 2026-11-30: OFF ("çok
/// göz yoruyor", too tiring for the eyes); districts appear only on the region
/// card (district of the clicked point). The data and the code remain.
pub const SHOW_DISTRICTS: bool = false;

/// District borders are drawn from this zoom onwards: the visible width is at
/// most this many degrees of longitude (~650 km; only provinces from afar, to
/// avoid clutter).
pub const DISTRICT_MAX_VIEW_DEG: f64 = 8.0;

use crate::waves::Waves;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use seismira_core::grid::{GridSpec, ShakeGrid};

use seismira_core::mapfile::MapFile;
use seismira_core::mercator;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use gpu::{Draw, LOD_FILES, LayerId, MapGpu, MapPaint, Uniforms};
use view::MapView;

/// Map colours (dark theme). The ocean is darker than the panel background.
mod colors {
    pub use crate::theme::{
        admin0 as ADMIN0, admin1 as ADMIN1, map_bg as OCEAN, map_land as LAND, map_river as RIVER,
    };
    use eframe::egui::Color32;
    pub const EPICENTER: Color32 = Color32::from_rgb(0xFF, 0x4D, 0x4D);
}

/// Level of detail thresholds (world width, points). The Natural Earth scales
/// are designed for maps of about 1:110M, 1:50M and 1:10M; the thresholds were
/// tuned visually.
const LOD_50M_FROM: f64 = 1_500.0;
const LOD_10M_FROM: f64 = 5_000.0;
/// Province/state borders are drawn from this scale onwards (at world scale
/// only the affected regions are drawn, CLAUDE.md Section 9).
const ADMIN1_FROM: f64 = 5_000.0;
/// Rivers are drawn from this scale onwards (visual setting: farther out the
/// 1:10m network is a tangle).
const RIVERS_FROM: f64 = 9_000.0;

/// A file read by the loader thread.
#[derive(Clone, Copy)]
enum Part {
    Lod(usize),
    Rivers,
}

enum Load {
    /// A background thread is reading the files.
    Loading(Receiver<(Part, Result<MapFile, String>)>),
    Done,
}

/// Output of the map for one frame.
pub struct MapOutput {
    /// Point under the cursor (longitude, latitude).
    pub hover: Option<(f64, f64)>,
    /// Point selected with a click in this frame (longitude, latitude).
    pub clicked: Option<(f64, f64)>,
    /// Double-clicked in this frame (finishes drawing the fault trace).
    pub double_clicked: bool,
    /// Right-clicked point (response spectrum point).
    pub secondary_clicked: Option<(f64, f64)>,
}

/// Conversion of scrolling in fractional "line" units to points (close to
/// egui's line height).
const LINE_POINTS: f32 = 40.0;
/// Zoom exponent per point when dragging with the right button (100 points ≈
/// ×2.7).
const DRAG_ZOOM_PER_POINT: f64 = 0.01;
/// The same for raw (unaccelerated) motion units while the cursor is locked.
/// The raw unit of a touchpad is larger than a screen point; the user found it
/// too much for the finger movement (2026-11-27): 0.01 → 0.004 → 0.002
/// (consistent with the user's GNOME scroll / pinch factor of 0.20; that factor
/// is not applied to raw motion).
const RAW_DRAG_ZOOM_PER_UNIT: f64 = 0.002;
/// Zoom exponent for one notch of the mouse wheel (previous behaviour: 50
/// points × 0.0025 ≈ 0.125).
const WHEEL_ZOOM_PER_LINE: f64 = 0.125;

pub struct MapWidget {
    view: MapView,
    /// Anchor of zooming by dragging with the right button (the point where the
    /// drag started; Google Earth behaviour).
    zoom_anchor: Option<Pos2>,
    load: Load,
    /// Which levels of detail are in memory, waiting to be uploaded to the GPU.
    pending: Vec<(Part, MapFile)>,
    loaded: [bool; 3],
    errors: Vec<String>,
    gpu_ready: bool,
    /// Shaking grid waiting to be uploaded to the GPU (`Some(None)`: remove).
    grid_pending: Option<Option<Arc<ShakeGrid>>>,
    /// The last grid given (to upload it again when the scale changes).
    grid_current: Option<Arc<ShakeGrid>>,
    /// Is the uploaded grid the coarse preliminary result (drawn smoothed).
    grid_smooth: bool,
    /// Intensity scale and (for MMI) Mw.
    scale: (crate::mmi_style::Scale, f64),
    /// Geometry of the uploaded grid.
    grid_spec: Option<GridSpec>,
    /// Simulation time if the grid is to be shown in this frame.
    grid_time: Option<f64>,
    /// Region borders waiting to be uploaded to the GPU (`Some(None)`: remove).
    lines_pending: Option<Option<Arc<RegionLines>>>,
    /// Region → vertex range of the uploaded borders.
    line_ranges: std::collections::HashMap<seismira_core::region::RegionId, std::ops::Range<u32>>,
    /// Region → index range of the uploaded fills.
    fill_ranges: std::collections::HashMap<seismira_core::region::RegionId, std::ops::Range<u32>>,
    /// Regions to highlight in this frame (in drawing order).
    region_styles: Vec<RegionStyle>,
    /// High-resolution land and lake tiles (`None` if the file is absent).
    tiles: [Option<coast::CoastTiles>; coast::Set::ALL.len()],
    /// Tsunami waves; `waves_pending`: to be handed to the GPU.
    waves: Option<Arc<Waves>>,
    waves_pending: bool,
    /// Simulation time if the waves are to be shown in this frame.
    waves_time: Option<f64>,
    /// Smooth movement in progress (buttons, keys, "go to").
    flight: Option<view::Flight>,
    /// "Reduce motion": the map jumps instead.
    pub reduce_motion: bool,
    /// View width of the last frame (points).
    width: f32,
}

/// Appearance of a region in this frame: border (with a dark outline, high
/// contrast) and fill (low contrast; the blinking is usually here).
#[derive(Clone, Copy, Debug)]
pub struct RegionStyle {
    pub id: seismira_core::region::RegionId,
    /// Border colour (including opacity).
    pub line: Color32,
    /// Border width (points); if 0 no border is drawn.
    pub line_width: f32,
    /// Fill colour (including opacity); no fill is drawn if fully transparent.
    pub fill: Color32,
    /// Extra width of the dark outline beneath (points; 0: no outline).
    /// [`HALO_EXTRA`] for province borders, less for the thin district lines.
    pub halo: f32,
}

/// Dark outline beneath the border (for contrast): colour and extra width.
pub const HALO_EXTRA: f32 = 2.5;

/// Opacity of the shaking grid layer (visual setting): borders and city boxes
/// must stay readable.
const GRID_OPACITY: f32 = 0.7;

/// Tsunami waves: opacity, and the levels (m) at which the colour starts and is
/// full (logarithmic in between; also written in the legend).
const WAVE_OPACITY: f32 = 0.85;
pub const WAVE_LOW_M: f32 = 0.01;
pub const WAVE_HIGH_M: f32 = 2.0;

impl MapWidget {
    pub fn new(data_dir: PathBuf, view: MapView) -> Self {
        let tiles = coast::Set::ALL.map(|s| coast::CoastTiles::open(&data_dir, s));
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("harita-yükle".into())
            .spawn(move || {
                // Coarse to fine: the world view should be ready first.
                let read = |path: &std::path::Path| {
                    std::fs::File::open(path)
                        .map(std::io::BufReader::new)
                        .and_then(|mut f| MapFile::read(&mut f))
                        .map_err(|e| format!("{}: {e}", path.display()))
                };
                for (lod, name) in LOD_FILES.iter().enumerate() {
                    let path = data_dir.join("map").join(format!("{name}.smap"));
                    if tx.send((Part::Lod(lod), read(&path))).is_err() {
                        return;
                    }
                }
                // Optional: without it the map has no rivers.
                let path = data_dir.join(gpu::RIVERS_FILE);
                if path.exists() {
                    let _ = tx.send((Part::Rivers, read(&path)));
                }
            })
            .expect("iş parçacığı başlatılamadı");
        Self {
            view,
            load: Load::Loading(rx),
            pending: Vec::new(),
            loaded: [false; 3],
            zoom_anchor: None,
            errors: Vec::new(),
            gpu_ready: false,
            grid_pending: None,
            grid_current: None,
            grid_smooth: false,
            scale: (crate::mmi_style::Scale::Shindo, 0.0),
            grid_spec: None,
            grid_time: None,
            lines_pending: None,
            line_ranges: Default::default(),
            fill_ranges: Default::default(),
            region_styles: Vec::new(),
            tiles,
            waves: None,
            waves_pending: false,
            waves_time: None,
            flight: None,
            reduce_motion: false,
            width: 0.0,
        }
    }

    /// Tsunami waves of the scenario (or `None`: remove).
    pub fn set_waves(&mut self, waves: Option<Arc<Waves>>) {
        self.waves_pending |= waves.is_some() || self.waves.is_some();
        self.waves = waves;
    }

    /// Simulation time if the waves are to be shown in this frame.
    pub fn set_waves_time(&mut self, t: Option<f64>) {
        self.waves_time = t;
    }

    /// Borders of the affected regions (or `None`: remove).
    pub fn set_region_lines(&mut self, lines: Option<Arc<RegionLines>>) {
        self.lines_pending = Some(lines);
    }

    /// Regions to highlight in this frame (later ones are drawn on top).
    pub fn set_region_styles(&mut self, styles: Vec<RegionStyle>) {
        self.region_styles = styles;
    }

    /// New shaking grid (or `None`: remove). Uploaded to the GPU in the next
    /// frame.
    pub fn set_grid(&mut self, grid: Option<Arc<ShakeGrid>>) {
        self.set_grid_smooth(grid, false);
    }

    /// `smooth`: coarse preliminary result (drawn by blending neighbouring
    /// cells; it sharpens when the fine grid arrives).
    pub fn set_grid_smooth(&mut self, grid: Option<Arc<ShakeGrid>>, smooth: bool) {
        self.grid_smooth = smooth;
        self.grid_current.clone_from(&grid);
        self.grid_pending = Some(grid);
    }

    /// Intensity scale in which the grid is shown; for MMI, the Mw of the
    /// earthquake (magnitude term of Worden et al. 2012). When it changes the
    /// grid is uploaded again.
    pub fn set_intensity_scale(&mut self, scale: crate::mmi_style::Scale, mw: f64) {
        if self.scale != (scale, mw) {
            self.scale = (scale, mw);
            if self.grid_current.is_some() {
                self.grid_pending = Some(self.grid_current.clone());
            }
        }
    }

    /// Simulation time if the grid is to be shown in this frame.
    pub fn set_grid_time(&mut self, t: Option<f64>) {
        self.grid_time = t;
    }

    /// Has the coarse map been loaded (is there something on screen)?
    pub fn is_ready(&self) -> bool {
        self.loaded.iter().any(|&l| l)
    }

    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    fn poll_loader(&mut self) {
        if let Load::Loading(rx) = &self.load {
            loop {
                match rx.try_recv() {
                    Ok((part, Ok(map))) => self.pending.push((part, map)),
                    Ok((_, Err(e))) => {
                        log::error!("harita verisi okunamadı: {e}");
                        self.errors.push(e);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.load = Load::Done;
                        break;
                    }
                }
            }
        }
    }

    /// Sets up the GPU resources and uploads the pending levels of detail.
    fn sync_gpu(&mut self, frame: &eframe::Frame, msaa: u32) {
        let Some(rs) = frame.wgpu_render_state() else {
            return;
        };
        let mut renderer = rs.renderer.write();
        let resources = &mut renderer.callback_resources;
        if resources.get::<MapGpu>().is_none() {
            resources.insert(MapGpu::new(&rs.device, rs.target_format, msaa));
        }
        self.gpu_ready = true;
        let gpu = resources.get_mut::<MapGpu>().expect("az önce eklendi");
        for (part, map) in self.pending.drain(..) {
            match part {
                Part::Lod(lod) => {
                    gpu.upload(&rs.device, lod, &map);
                    self.loaded[lod] = gpu.has_lod(lod);
                    log::info!("harita yüklendi: {}", LOD_FILES[lod]);
                }
                Part::Rivers => {
                    gpu.upload_rivers(&rs.device, &map);
                    log::info!("nehirler yüklendi");
                }
            }
        }
        if let Some(grid) = self.grid_pending.take() {
            if resources.get::<grid_gpu::GridGpu>().is_none() {
                resources.insert(grid_gpu::GridGpu::new(&rs.device, rs.target_format, msaa));
            }
            let g = resources
                .get_mut::<grid_gpu::GridGpu>()
                .expect("az önce eklendi");
            match grid {
                Some(grid) => g.upload(&rs.device, &rs.queue, &grid, self.scale),
                None => g.loaded = None,
            }
            self.grid_spec = g.loaded.as_ref().map(|(_, s)| *s);
        }
        if std::mem::take(&mut self.waves_pending) {
            if resources.get::<waves_gpu::WavesGpu>().is_none() {
                resources.insert(waves_gpu::WavesGpu::new(&rs.device, rs.target_format, msaa));
            }
            let g = resources
                .get_mut::<waves_gpu::WavesGpu>()
                .expect("az önce eklendi");
            g.set(&rs.device, self.waves.clone());
        }
        if let (Some(w), Some(t)) = (&self.waves, self.waves_time)
            && let Some((a, b, _)) = w.at(t)
            && let Some(g) = resources.get_mut::<waves_gpu::WavesGpu>()
        {
            g.show(&rs.queue, a, b);
        }
        for c in self.tiles.iter_mut().flatten() {
            if resources.get::<coast::CoastGpu>().is_none() {
                resources.insert(coast::CoastGpu::default());
            }
            let g = resources
                .get_mut::<coast::CoastGpu>()
                .expect("az önce eklendi");
            c.upload(&rs.device, g);
        }
        if let Some(lines) = self.lines_pending.take() {
            if resources.get::<region_lines::RegionLinesGpu>().is_none() {
                resources.insert(region_lines::RegionLinesGpu::new(
                    &rs.device,
                    rs.target_format,
                    msaa,
                ));
            }
            let g = resources
                .get_mut::<region_lines::RegionLinesGpu>()
                .expect("az önce eklendi");
            g.upload(&rs.device, lines.as_deref());
            self.line_ranges = lines.as_ref().map(|l| l.ranges.clone()).unwrap_or_default();
            self.fill_ranges = lines.map(|l| l.fill_ranges.clone()).unwrap_or_default();
        }
    }

    /// Best loaded level of detail for the scale.
    fn pick_lod(&self) -> Option<usize> {
        let wanted = if self.view.scale >= LOD_10M_FROM {
            2
        } else if self.view.scale >= LOD_50M_FROM {
            1
        } else {
            0
        };
        // If the desired one is not loaded, use the nearest loaded one.
        (0..=wanted)
            .rev()
            .chain(wanted + 1..3)
            .find(|&l| self.loaded[l])
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame, msaa: u32) -> MapOutput {
        self.poll_loader();
        self.sync_gpu(frame, msaa);
        if matches!(self.load, Load::Loading(_)) {
            // Keep checking the channel until loading ends.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }

        let rect = ui.max_rect();
        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        self.width = rect.width();
        self.fly(ui.ctx());
        self.view.normalize(rect);
        let before_input = self.view;
        crate::clip::set_map_rect(ui.ctx(), rect);

        // Input (laptop / touchpad support, user request 2026-11-26): drag =
        // pan; mouse wheel = zoom; two-finger scroll on a touchpad = pan in
        // every direction; two-finger pinch (macOS) or Ctrl + two fingers /
        // wheel = zoom. Telling the wheel from the touchpad: winit 0.30 states
        // the source only on macOS; on Wayland the wheel comes in "line" units
        // and the touchpad in "point" units; on Windows the touchpad gives
        // fractional lines (whole lines = wheel). On Linux winit 0.30 does not
        // deliver pinching: on Wayland touchpad_wayland.rs receives it
        // (2026-12-02); on X11 Ctrl + two fingers or the + / − buttons. On
        // Windows the wheel emulation locked the motion to one axis and
        // pinching did not arrive (user report 2026-12-01): touchpad motion
        // over the map is received with DirectManipulation (touchpad.rs); free
        // panning + pinching around the cursor. Dragging with the left button
        // (or one finger pressed) = pan; dragging with the right button (two
        // fingers pressed on a touchpad) = zoom: up is in, down is out,
        // anchored at the point where the drag started (Google Earth; user
        // request 2026-11-26). The cursor stays in place during the drag (user
        // request 2026-11-27): it is locked (Wayland: pointer-constraints) and
        // the zoom is computed from raw mouse motion (Event::MouseMoved). If
        // locking is not supported (e.g. X11) or no raw motion arrives, the
        // cursor moves and the drag delta is used. On a touch screen,
        // right-button dragging is NOT zooming (Windows report of 2026-12-02:
        // after a pinch the screen behaved like a touchpad). Windows also
        // translates touches into mouse messages (winit does not filter this
        // emulation for WM_TOUCH); long presses and some two-finger motions
        // become the right button. As a result the cursor was locked and
        // dragging with one finger zoomed. A right-button drag that starts
        // during a touch counts as panning.
        let touching = ui.input(|i| i.any_touches());
        if response.drag_started_by(egui::PointerButton::Secondary) && !touching {
            self.zoom_anchor = response.interact_pointer_pos();
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CursorGrab(egui::CursorGrab::Locked));
        }
        if self.zoom_anchor.is_some()
            && !touching
            && response.dragged_by(egui::PointerButton::Secondary)
        {
            let raw: Option<f32> = ui.input(|i| {
                i.raw
                    .events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::MouseMoved(d) => Some(d.y),
                        _ => None,
                    })
                    .reduce(|a, b| a + b)
                    .map(|y| y / i.pixels_per_point)
            });
            let k = match raw {
                Some(y) => f64::from(y) * RAW_DRAG_ZOOM_PER_UNIT,
                None => f64::from(response.drag_delta().y) * DRAG_ZOOM_PER_POINT,
            };
            let at = self.zoom_anchor.unwrap_or(rect.center());
            self.view.zoom_at(rect, at, (-k).exp());
        } else if response.dragged() {
            self.view.pan(rect, response.drag_delta());
        }
        // The lock is released at once however the right-button drag ends and
        // whenever the screen is touched (the cursor must not stay locked even
        // if the end event is lost; while locked, buttons could not be pressed
        // on the touch screen either, report of 2026-12-02).
        if self.zoom_anchor.is_some()
            && (touching || !response.dragged_by(egui::PointerButton::Secondary))
        {
            self.zoom_anchor = None;
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CursorGrab(egui::CursorGrab::None));
        }
        crate::touchpad::set_map_hovered(response.hovered());
        if let Some(g) = crate::touchpad::poll(ui.ctx()) {
            if g.pan != egui::Vec2::ZERO {
                self.view.pan(rect, g.pan);
            }
            if (g.zoom - 1.0).abs() > 1e-6 {
                let at = response
                    .hover_pos()
                    .or_else(|| ui.ctx().pointer_latest_pos())
                    .unwrap_or(rect.center());
                self.view.zoom_at(rect, at, f64::from(g.zoom));
            }
        }
        if let Some(p) = response.hover_pos() {
            let (wheel, pan, zoom) = ui.input(|i| {
                let (mut wheel, mut pan) = (0.0f64, egui::Vec2::ZERO);
                for e in &i.raw.events {
                    if let egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                        ..
                    } = e
                    {
                        if modifiers.command || modifiers.ctrl {
                            continue; // egui converts this to zoom_delta
                        }
                        let integral = delta.x.fract() == 0.0 && delta.y.fract() == 0.0;
                        match unit {
                            egui::MouseWheelUnit::Line if integral => {
                                wheel += f64::from(delta.y);
                            }
                            egui::MouseWheelUnit::Line => pan += *delta * LINE_POINTS,
                            egui::MouseWheelUnit::Point => pan += *delta,
                            egui::MouseWheelUnit::Page => wheel += f64::from(delta.y) * 3.0,
                        }
                    }
                }
                (wheel, pan, i.zoom_delta())
            });
            // Two-finger scrolling that arrives during a pinch is ignored
            // (Linux, 2026-12-03: the map drifted while zooming).
            if pan != egui::Vec2::ZERO && !crate::touchpad::pinch_active() {
                self.view.pan(rect, pan);
            }
            let factor = f64::from(zoom) * (wheel * WHEEL_ZOOM_PER_LINE).exp();
            if (factor - 1.0).abs() > 1e-6 {
                self.view.zoom_at(rect, p, factor);
            }
        }

        // The hand has priority over a movement in progress.
        if self.view != before_input || response.dragged() {
            self.flight = None;
        }

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, colors::OCEAN());
        if let Some(lod) = self.pick_lod() {
            let (center, scale) = (self.view.center, self.view.scale);
            let tiles = self.tiles.each_mut().map(|t| {
                t.as_mut()
                    .and_then(|c| c.plan(ui.ctx(), center, scale, rect.size()))
            });
            painter.add(gpu::paint_callback(rect, self.paint(rect, lod, tiles)));
        }

        let to_lonlat = |p: Pos2| {
            let w = self.view.screen_to_world(rect, p);
            mercator::from_unit(w[0], w[1])
        };
        MapOutput {
            hover: response.hover_pos().map(to_lonlat),
            clicked: if response.clicked() {
                response.interact_pointer_pos().map(to_lonlat)
            } else {
                None
            },
            double_clicked: response.double_clicked(),
            secondary_clicked: if response.secondary_clicked() {
                response.interact_pointer_pos().map(to_lonlat)
            } else {
                None
            },
        }
    }

    fn paint(
        &self,
        rect: Rect,
        lod: usize,
        tiles: [Option<Vec<coast::Key>>; coast::Set::ALL.len()],
    ) -> MapPaint {
        let v = &self.view;
        let (first_copy, n_copies) = v.copies(rect);
        let uniforms = |color: Color32| Uniforms {
            scale: [
                (2.0 * v.scale / f64::from(rect.width())) as f32,
                (-2.0 * v.scale / f64::from(rect.height())) as f32,
            ],
            center: [v.center[0] as f32, v.center[1] as f32],
            color: color.to_normalized_gamma_f32(),
            first_copy: first_copy as f32,
            _pad: [0.0; 3],
        };
        let mut layers = vec![(LayerId::Land, colors::LAND())];
        if v.scale >= RIVERS_FROM {
            layers.push((LayerId::Rivers, colors::RIVER()));
        }
        layers.push((LayerId::Lakes, colors::OCEAN()));
        // The grid and the region fill come after the ground layers.
        let ground = layers.len();
        if v.scale >= ADMIN1_FROM {
            layers.push((LayerId::Admin1, colors::ADMIN1()));
        }
        layers.push((LayerId::Admin0, colors::ADMIN0()));
        let grid = self
            .grid_spec
            .zip(self.grid_time)
            .map(|(spec, t)| (self.grid_uniforms(rect, &spec, t), ground));
        let (regions, fills) = self.region_draws(rect);
        MapPaint {
            lod,
            waves: self.wave_uniforms(rect),
            tiles,
            regions,
            fills,
            // Order: land, rivers, lakes, grid, fill, borders.
            fills_before: ground,
            region_copies: 0..n_copies + 2,
            grid,
            // The grid can extend outside [0, 1): also one copy before and
            // after.
            copies: if self.grid_spec.is_some() {
                0..n_copies + 2
            } else {
                0..0
            },
            draws: layers
                .into_iter()
                .map(|(layer, color)| Draw {
                    layer,
                    uniforms: uniforms(color),
                    copies: 0..n_copies,
                })
                .collect(),
        }
    }

    fn region_draws(
        &self,
        rect: Rect,
    ) -> (Vec<region_lines::RegionDraw>, Vec<region_lines::FillDraw>) {
        let v = &self.view;
        let (first_copy, _) = v.copies(rect);
        let scale = [
            (2.0 * v.scale / f64::from(rect.width())) as f32,
            (-2.0 * v.scale / f64::from(rect.height())) as f32,
        ];
        let center = [v.center[0] as f32, v.center[1] as f32];
        let line =
            |range: std::ops::Range<u32>, color: Color32, width: f32| region_lines::RegionDraw {
                range,
                uniforms: region_lines::LineUniforms {
                    scale,
                    center,
                    viewport: [rect.width(), rect.height()],
                    half_width: width / 2.0,
                    first_copy: (first_copy - 1) as f32,
                    color: color.to_normalized_gamma_f32(),
                },
            };
        // The styles are sorted from weak to strong (the strong ones are drawn
        // on top). If the limit is exceeded the WEAKEST regions are skipped;
        // the draw list used to be cut from the end, so the coloured borders of
        // the strongest regions disappeared.
        let skip = self
            .region_styles
            .len()
            .saturating_sub(region_lines::MAX_REGIONS);
        let styles = &self.region_styles[skip..];
        let mut lines = Vec::new();
        let mut fills = Vec::new();
        for st in styles {
            if st.fill.a() > 0
                && let Some(r) = self.fill_ranges.get(&st.id)
            {
                fills.push(region_lines::FillDraw {
                    range: r.clone(),
                    uniforms: region_lines::FillUniforms {
                        scale,
                        center,
                        color: st.fill.to_normalized_gamma_f32(),
                        first_copy: (first_copy - 1) as f32,
                        _pad: [0.0; 3],
                    },
                });
            }
        }
        // All outlines first, then the coloured lines: the outline of a
        // neighbouring region must not cover the colour of the previous one.
        for st in styles.iter().filter(|s| s.line_width > 0.0 && s.halo > 0.0) {
            if let Some(r) = self.line_ranges.get(&st.id) {
                lines.push(line(
                    r.clone(),
                    crate::theme::halo(),
                    st.line_width + st.halo,
                ));
            }
        }
        for st in styles.iter().filter(|s| s.line_width > 0.0) {
            if let Some(r) = self.line_ranges.get(&st.id) {
                lines.push(line(r.clone(), st.line, st.line_width));
            }
        }
        (lines, fills)
    }

    fn grid_uniforms(&self, rect: Rect, spec: &GridSpec, t: f64) -> grid_gpu::GridUniforms {
        use seismira_core::intensity::Shindo;
        let v = &self.view;
        let (first_copy, _) = v.copies(rect);
        let east = spec.west + spec.cell * f64::from(spec.width);
        let south = spec.north - spec.cell * f64::from(spec.height);
        let (x0, y0) = mercator::to_unit(spec.west, spec.north);
        // Keep the east edge unwrapped relative to the west (180° meridian).
        let (x1, y1) = mercator::to_unit(spec.west, south);
        let x1 = x1 + (east - spec.west) / 360.0;
        let mut colors = [[0.0; 4]; 10];
        match self.scale.0 {
            crate::mmi_style::Scale::Shindo => {
                for (k, s) in Shindo::ALL.iter().enumerate() {
                    colors[k] = crate::shindo_style::color(*s).to_normalized_gamma_f32();
                }
            }
            // Texture class = MMI − 1 (I → 0, not drawn).
            crate::mmi_style::Scale::Mmi => {
                for (k, c) in colors.iter_mut().enumerate() {
                    if let Some(col) = crate::mmi_style::color(k as u8 + 1) {
                        *c = col.to_normalized_gamma_f32();
                    }
                }
            }
        }
        grid_gpu::GridUniforms {
            scale: [
                (2.0 * v.scale / f64::from(rect.width())) as f32,
                (-2.0 * v.scale / f64::from(rect.height())) as f32,
            ],
            center: [v.center[0] as f32, v.center[1] as f32],
            bbox: [x0 as f32, y0 as f32, x1 as f32, y1 as f32],
            north: spec.north as f32,
            cell: spec.cell as f32,
            // The grid may start one copy earlier (west edge < −180°).
            first_copy: (first_copy - 1) as f32,
            t: t as f32,
            opacity: GRID_OPACITY,
            smooth: if self.grid_smooth { 1.0 } else { 0.0 },
            _pad: [0.0; 2],
            colors,
        }
    }

    fn wave_uniforms(&self, rect: Rect) -> Option<waves_gpu::WaveUniforms> {
        let (w, t) = (self.waves.as_ref()?, self.waves_time?);
        let (_, _, mix) = w.at(t)?;
        let v = &self.view;
        let s = &w.spec;
        let (size_lon, size_lat) = (s.cell * s.width as f64, s.cell * s.height as f64);
        let (x0, y0) = mercator::to_unit(s.west, s.north);
        let (_, y1) = mercator::to_unit(s.west, s.north - size_lat);
        let [crest, trough] = crate::theme::wave_colors()
            .map(|c| c.gamma_multiply(WAVE_OPACITY).to_normalized_gamma_f32());
        // The shader multiplies by the opacity itself.
        let straight = |[r, g, b, a]: [f32; 4]| [r / a, g / a, b / a, a];
        Some(waves_gpu::WaveUniforms {
            scale: [
                (2.0 * v.scale / f64::from(rect.width())) as f32,
                (-2.0 * v.scale / f64::from(rect.height())) as f32,
            ],
            center: [v.center[0] as f32, v.center[1] as f32],
            bbox: [
                x0 as f32,
                y0 as f32,
                (x0 + size_lon / 360.0) as f32,
                y1 as f32,
            ],
            north: s.north as f32,
            size_lon: size_lon as f32,
            size_lat: size_lat as f32,
            first_copy: (v.copies(rect).0 - 1) as f32,
            mix,
            level: s.scale,
            low: WAVE_LOW_M,
            high: WAVE_HIGH_M,
            crest: straight(crest),
            trough: straight(trough),
        })
    }

    /// Epicentre marker (×), in all visible copies of the world.
    pub fn draw_epicenter(&self, ui: &egui::Ui, rect: Rect, lonlat: (f64, f64)) {
        let (x, y) = mercator::to_unit(lonlat.0, lonlat.1);
        let (first, n) = self.view.copies(rect);
        let painter = ui.painter_at(rect);
        let r = 7.0;
        for k in first..first + n as i32 {
            let c = self.view.world_to_screen(rect, [x + f64::from(k), y]);
            for (a, b) in [
                (Vec2::new(-r, -r), Vec2::new(r, r)),
                (Vec2::new(-r, r), Vec2::new(r, -r)),
            ] {
                painter.line_segment(
                    [c + a, c + b],
                    Stroke::new(5.0, Color32::from_black_alpha(160)),
                );
                painter.line_segment([c + a, c + b], Stroke::new(2.5, colors::EPICENTER));
            }
        }
    }

    /// Screen positions of a point in all visible copies of the world.
    pub fn screen_positions(&self, rect: Rect, lonlat: (f64, f64)) -> Vec<Pos2> {
        let (x, y) = mercator::to_unit(lonlat.0, lonlat.1);
        let (first, n) = self.view.copies(rect);
        (first..first + n as i32)
            .map(|k| self.view.world_to_screen(rect, [x + f64::from(k), y]))
            .filter(|p| rect.contains(*p))
            .collect()
    }

    /// Screen ends of a short (longitude, latitude) piece in the visible copies
    /// of the world. A piece crossing the 180° meridian is drawn the short way
    /// (continuous x).
    pub fn segment_positions(&self, rect: Rect, a: (f64, f64), b: (f64, f64)) -> Vec<[Pos2; 2]> {
        let (xa, ya) = mercator::to_unit(a.0, a.1);
        let (xb, yb) = mercator::to_unit(b.0, b.1);
        let xb = xb + (xa - xb).round();
        let (first, n) = self.view.copies(rect);
        (first..first + n as i32)
            .map(|k| {
                let dx = f64::from(k);
                [
                    self.view.world_to_screen(rect, [xa + dx, ya]),
                    self.view.world_to_screen(rect, [xb + dx, yb]),
                ]
            })
            .filter(|[p, q]| Rect::from_two_pos(*p, *q).intersects(rect))
            .collect()
    }

    /// Ground failure squares (Section 2.6): a hollow red frame with the letter
    /// of its kind in the corner. `boxes`: (west, north, east, south) degrees,
    /// opacity 0–1, letter, is the letter in the right corner.
    pub fn draw_ground_boxes(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        boxes: &[([f64; 4], f32, &str, bool)],
    ) {
        let (first, n) = self.view.copies(rect);
        let painter = ui.painter_at(rect);
        for &([w, nlat, e, slat], alpha, letter, right) in boxes {
            let (x0, y0) = mercator::to_unit(w, nlat);
            let (x1, y1) = mercator::to_unit(e, slat);
            for k in first..first + n as i32 {
                let dx = f64::from(k);
                let r = Rect::from_two_pos(
                    self.view.world_to_screen(rect, [x0 + dx, y0]),
                    self.view.world_to_screen(rect, [x1 + dx, y1]),
                );
                if !r.intersects(rect) {
                    continue;
                }
                crate::ground_style::draw_box(&painter, r, alpha, letter, right);
            }
        }
    }
}

impl MapWidget {
    /// Zoom buttons (+, −) at the right edge of the map (for systems without
    /// touchpad pinching) and the same keys on the keyboard (when no text box
    /// has focus). Called after the layers on top of the map.
    pub fn zoom_buttons(&mut self, ui: &mut egui::Ui, rect: Rect, labels: (&str, &str)) {
        let size = egui::vec2(30.0, 30.0);
        let x = rect.right() - size.x - 10.0;
        let y = rect.center().y - size.y - 3.0;
        let step = 1.6;
        let mut factor = 1.0;
        for (i, (text, tip, f)) in [("+", labels.0, step), ("−", labels.1, 1.0 / step)]
            .into_iter()
            .enumerate()
        {
            let r = Rect::from_min_size(egui::pos2(x, y + i as f32 * (size.y + 6.0)), size);
            let b = ui.put(r, egui::Button::new(egui::RichText::new(text).size(18.0)));
            if b.on_hover_text(tip).clicked() {
                factor *= f;
            }
        }
        let typing = ui.ctx().memory(|m| m.focused().is_some());
        if !typing {
            let (plus, minus) = ui.input(|i| {
                // Ctrl + / − is eframe's interface zoom: not the map.
                let plain = !i.modifiers.command;
                (
                    plain && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)),
                    plain && i.key_pressed(egui::Key::Minus),
                )
            });
            if plus {
                factor *= step;
            }
            if minus {
                factor /= step;
            }
        }
        // Repeated presses add up on the target, not on the moving view.
        let mut target = self.flight.map_or(self.view, |f| f.to);
        let start = target;
        if factor != 1.0 {
            target.zoom_at(rect, rect.center(), factor);
        }
        // Ctrl + arrow keys: pan the map by 1/8 of the view (navigation without
        // a mouse / touchpad; accessibility).
        if !typing {
            let step = rect.size() / 8.0;
            let mut d = egui::Vec2::ZERO;
            ui.input_mut(|i| {
                for (key, v) in [
                    (egui::Key::ArrowLeft, egui::vec2(step.x, 0.0)),
                    (egui::Key::ArrowRight, egui::vec2(-step.x, 0.0)),
                    (egui::Key::ArrowUp, egui::vec2(0.0, step.y)),
                    (egui::Key::ArrowDown, egui::vec2(0.0, -step.y)),
                ] {
                    if i.consume_key(egui::Modifiers::COMMAND, key) {
                        d += v;
                    }
                }
            });
            if d != egui::Vec2::ZERO {
                target.pan(rect, d);
            }
        }
        if target != start {
            self.move_to(target);
            ui.ctx().request_repaint();
        }
    }

    /// Centres the map on a point (the scale does not change).
    pub fn center_on(&mut self, lonlat: (f64, f64)) {
        let (x, y) = mercator::to_unit(lonlat.0, lonlat.1);
        let scale = self.flight.map_or(self.view, |f| f.to).scale;
        self.move_to(MapView::new([x, y], scale));
    }

    fn move_to(&mut self, to: MapView) {
        if self.reduce_motion || self.width <= 0.0 {
            self.view = to;
            self.flight = None;
        } else {
            self.flight = Some(view::Flight::new(self.view, to, self.width));
        }
    }

    /// One frame of the smooth movement.
    fn fly(&mut self, ctx: &egui::Context) {
        let Some(f) = &mut self.flight else {
            return;
        };
        // A frozen window must not skip the movement.
        let dt = ctx.input(|i| i.unstable_dt).min(0.05);
        match f.advance(f64::from(dt)) {
            Some(v) => {
                self.view = v;
                ctx.request_repaint();
            }
            None => {
                self.view = f.to;
                self.flight = None;
            }
        }
    }

    /// Draws a (longitude, latitude) line. The 180° jump between consecutive
    /// points is unwrapped (x is kept continuous) and the line is repeated in
    /// all visible copies of the world. A ring around the pole does not close
    /// in Mercator; since the ends spilling into the neighbouring copy are
    /// drawn too, it looks uninterrupted.
    pub fn draw_lonlat_line(&self, ui: &egui::Ui, rect: Rect, pts: &[(f64, f64)], stroke: Stroke) {
        self.draw_lonlat_impl(ui, rect, pts, stroke, false);
    }

    /// Dashed line (e.g. the model validity limit).
    pub fn draw_lonlat_dashed(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        pts: &[(f64, f64)],
        stroke: Stroke,
    ) {
        self.draw_lonlat_impl(ui, rect, pts, stroke, true);
    }

    fn draw_lonlat_impl(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        pts: &[(f64, f64)],
        stroke: Stroke,
        dashed: bool,
    ) {
        if pts.len() < 2 {
            return;
        }
        let mut world: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
        for &(lon, lat) in pts {
            let (mut x, y) = mercator::to_unit(lon, lat);
            if let Some(prev) = world.last() {
                x += (prev[0] - x).round();
            }
            world.push([x, y]);
        }
        let (first, n) = self.view.copies(rect);
        // The unwrapped line can extend outside [0, 1): also one copy
        // before/after.
        let min_x = world.iter().map(|w| w[0]).fold(f64::INFINITY, f64::min);
        let max_x = world.iter().map(|w| w[0]).fold(f64::NEG_INFINITY, f64::max);
        let painter = ui.painter_at(rect);
        let from = first - max_x.ceil() as i32;
        let to = first + n as i32 - min_x.floor() as i32;
        for k in from..=to {
            let screen: Vec<Pos2> = world
                .iter()
                .map(|w| self.view.world_to_screen(rect, [w[0] + f64::from(k), w[1]]))
                .collect();
            let bb = Rect::from_points(&screen);
            if bb.intersects(rect) {
                if dashed {
                    painter.extend(egui::Shape::dashed_line(&screen, stroke, 7.0, 5.0));
                } else {
                    painter.add(egui::Shape::line(screen, stroke));
                }
            }
        }
    }
}

impl MapWidget {
    /// World width (points); for level of detail and label density decisions.
    pub fn scale(&self) -> f64 {
        self.view.scale
    }

    /// Screen → (longitude, latitude); the longitude is in the copy of the view
    /// centre (may be outside −180°…180°).
    pub fn to_lonlat(&self, rect: Rect, p: Pos2) -> (f64, f64) {
        let w = self.view.screen_to_world(rect, p);
        let (_, lat) = mercator::from_unit(w[0], w[1]);
        (w[0] * 360.0 - 180.0, lat)
    }

    /// Screen → Mercator unit square (x in the copy of the view centre).
    pub fn to_unit(&self, rect: Rect, p: Pos2) -> (f64, f64) {
        let w = self.view.screen_to_world(rect, p);
        (w[0], w[1])
    }

    /// Mercator unit square → screen; in the copy nearest the view centre.
    pub fn unit_to_screen(&self, rect: Rect, p: [f64; 2]) -> Pos2 {
        let x = p[0] + (self.view.center[0] - p[0]).round();
        self.view.world_to_screen(rect, [x, p[1]])
    }

    /// Visible copies of the world: (first copy, number of copies); see
    /// [`Self::to_screen_in_copy`].
    pub fn world_copies(&self, rect: Rect) -> (i32, u32) {
        self.view.copies(rect)
    }

    /// (longitude, latitude) → screen, in the `k`-th copy of the world
    /// (longitude is continuous starting from −180°; longitudes outside
    /// −180…180 are valid too).
    pub fn to_screen_in_copy(&self, rect: Rect, lonlat: (f64, f64), k: i32) -> Pos2 {
        let (x, y) = mercator::to_unit(lonlat.0, lonlat.1);
        self.view.world_to_screen(rect, [x + f64::from(k), y])
    }

    /// (longitude, latitude) → screen; in the copy of the world nearest the
    /// view centre.
    pub fn to_screen(&self, rect: Rect, lonlat: (f64, f64)) -> Pos2 {
        let (x, y) = mercator::to_unit(lonlat.0, lonlat.1);
        let x = x + (self.view.center[0] - x).round();
        self.view.world_to_screen(rect, [x, y])
    }
}

#[cfg(test)]
mod shader_tests {
    use eframe::wgpu::naga;

    /// All WGSL shaders are parsed and validated (reserved words, type errors,
    /// etc. should be caught without a GPU, in CI; on 2026-11-30 the field name
    /// `smooth` only panicked at run time).
    #[test]
    fn wgsl_is_valid() {
        for (name, src) in [
            ("map.wgsl", include_str!("map.wgsl")),
            ("grid.wgsl", include_str!("grid.wgsl")),
            ("region_lines.wgsl", include_str!("region_lines.wgsl")),
            ("map/waves.wgsl", include_str!("waves.wgsl")),
            ("waves.wgsl", include_str!("../waves.wgsl")),
        ] {
            let module = naga::front::wgsl::parse_str(src)
                .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(src)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::default(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        }
    }
}
