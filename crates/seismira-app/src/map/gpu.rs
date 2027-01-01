//! Keeping the map geometry on the GPU and drawing it (egui-wgpu paint
//! callback).
//!
//! The geometry is uploaded once; in each frame only a small uniform buffer
//! (centre, scale, colour) is updated. Panning and zooming do not regenerate
//! the geometry (CLAUDE.md Section 11).

use eframe::egui;
use eframe::egui_wgpu::{self, CallbackResources, CallbackTrait, ScreenDescriptor};
use eframe::wgpu::{self, util::DeviceExt as _};
use seismira_core::mapfile::{Layer, LayerKind, MapFile};
use std::ops::Range;

use super::coast::Set;

/// Levels of detail (Natural Earth scales), coarse to fine.
pub const LOD_FILES: [&str; 3] = ["ne_110m", "ne_50m", "ne_10m"];

/// River centre lines (Natural Earth 1:10m), path in the data directory.
pub const RIVERS_FILE: &str = "lakes/rivers.smap";

/// Layers that are drawn; [`LayerId::name`] is the layer name in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerId {
    Land,
    /// Separate file ([`RIVERS_FILE`]), the same at every level of detail.
    Rivers,
    Lakes,
    Admin0,
    Admin1,
}

impl LayerId {
    /// Layers of the level of detail files.
    const LOD: [LayerId; 4] = [
        LayerId::Land,
        LayerId::Lakes,
        LayerId::Admin0,
        LayerId::Admin1,
    ];

    fn name(self) -> &'static str {
        match self {
            LayerId::Land => "land",
            LayerId::Rivers => "rivers",
            LayerId::Lakes => "lakes",
            LayerId::Admin0 => "admin0",
            LayerId::Admin1 => "admin1",
        }
    }
}

/// Uniform data of a draw command. Identical to `Uniforms` in WGSL.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Uniforms {
    pub scale: [f32; 2],
    pub center: [f32; 2],
    pub color: [f32; 4],
    pub first_copy: f32,
    pub _pad: [f32; 3],
}

/// Each draw command uses a separate slice of the uniform buffer. 256 bytes is
/// the upper limit of `min_uniform_buffer_offset_alignment` on all backends.
const SLOT: u64 = 256;
const MAX_DRAWS: usize = 16;

struct GpuLayer {
    kind: LayerKind,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
}

/// GPU resources; lives in egui-wgpu's `CallbackResources`.
pub struct MapGpu {
    fill: wgpu::RenderPipeline,
    line: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    lods: [Vec<(LayerId, GpuLayer)>; 3],
    rivers: Option<GpuLayer>,
}

impl MapGpu {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, msaa: u32) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("harita"),
            source: wgpu::ShaderSource::Wgsl(include_str!("map.wgsl").into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("harita"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(size_of::<Uniforms>() as u64),
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("harita"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = |topology, strip_index_format| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("harita"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: 8,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x2],
                    })],
                },
                primitive: wgpu::PrimitiveState {
                    topology,
                    strip_index_format,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState {
                    count: msaa,
                    ..Default::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let fill = pipeline(wgpu::PrimitiveTopology::TriangleList, None);
        // Line list (NOT strips + primitive restart): on wgpu's GL backend some
        // Windows drivers do not recognize the fixed restart index (u32::MAX),
        // and the strips were joined by lines going to a single point
        // (2026-11-30, real Windows, WGPU_BACKEND=gl). Strips are converted to
        // segment pairs on upload ([`strips_to_list`]).
        let line = pipeline(wgpu::PrimitiveTopology::LineList, None);
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("harita uniform"),
            size: SLOT * MAX_DRAWS as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("harita"),
            layout: &bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &uniforms,
                    offset: 0,
                    size: wgpu::BufferSize::new(size_of::<Uniforms>() as u64),
                }),
            }],
        });
        Self {
            fill,
            line,
            uniforms,
            bind_group,
            lods: Default::default(),
            rivers: None,
        }
    }

    /// Uploads the layers of a level of detail to the GPU.
    pub fn upload(&mut self, device: &wgpu::Device, lod: usize, map: &MapFile) {
        let mut layers = Vec::new();
        for id in LayerId::LOD {
            let Some(layer) = map.layer(id.name()) else {
                log::warn!("{}: '{}' katmanı yok", LOD_FILES[lod], id.name());
                continue;
            };
            if let Some(gpu) = upload_layer(device, layer) {
                layers.push((id, gpu));
            }
        }
        self.lods[lod] = layers;
    }

    pub fn upload_rivers(&mut self, device: &wgpu::Device, map: &MapFile) {
        self.rivers = map
            .layer(LayerId::Rivers.name())
            .and_then(|l| upload_layer(device, l));
    }

    pub fn has_lod(&self, lod: usize) -> bool {
        !self.lods[lod].is_empty()
    }
}

fn upload_layer(device: &wgpu::Device, layer: &Layer) -> Option<GpuLayer> {
    if layer.indices.is_empty() {
        return None;
    }
    let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(&layer.name),
        contents: bytemuck::cast_slice(&layer.vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let list;
    let idx: &[u32] = match layer.kind {
        LayerKind::Triangles => &layer.indices,
        LayerKind::LineStrips => {
            list = strips_to_list(&layer.indices);
            &list
        }
    };
    if idx.is_empty() {
        return None;
    }
    let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(&layer.name),
        contents: bytemuck::cast_slice(idx),
        usage: wgpu::BufferUsages::INDEX,
    });
    Some(GpuLayer {
        kind: layer.kind,
        vertices,
        indices,
        index_count: idx.len() as u32,
    })
}

/// Converts line strips separated by [`seismira_core::mapfile::RESTART`] to a
/// line list (consecutive vertex pairs).
fn strips_to_list(strips: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(strips.len() * 2);
    for w in strips.windows(2) {
        if w[0] != seismira_core::mapfile::RESTART && w[1] != seismira_core::mapfile::RESTART {
            out.extend_from_slice(w);
        }
    }
    out
}

/// A single layer draw.
#[derive(Clone, Debug)]
pub struct Draw {
    pub layer: LayerId,
    pub uniforms: Uniforms,
    /// Copies of the world (instance range; together with `first_copy`).
    pub copies: Range<u32>,
}

/// Callback that draws the map in one frame.
pub struct MapPaint {
    pub lod: usize,
    pub draws: Vec<Draw>,
    /// Shaking grid: uniform data and before which layer it is drawn (above
    /// land and lakes, below the borders).
    pub grid: Option<(super::grid_gpu::GridUniforms, usize)>,
    pub copies: Range<u32>,
    /// Highlighted region borders (above all layers).
    pub regions: Vec<super::region_lines::RegionDraw>,
    /// Region fills (above the grid, below the border layers).
    pub fills: Vec<super::region_lines::FillDraw>,
    /// Before which map layer the fill is drawn.
    pub fills_before: usize,
    pub region_copies: Range<u32>,
    /// Tsunami waves: drawn first, below the land.
    pub waves: Option<super::waves_gpu::WaveUniforms>,
    /// Land and lakes are drawn from these high-resolution tiles instead of
    /// Natural Earth (by [`super::coast::Set`]).
    pub tiles: [Option<Vec<super::coast::Key>>; Set::ALL.len()],
}

impl CallbackTrait for MapPaint {
    fn prepare(
        &self,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(gpu) = resources.get::<MapGpu>() {
            for (i, draw) in self.draws.iter().take(MAX_DRAWS).enumerate() {
                queue.write_buffer(
                    &gpu.uniforms,
                    i as u64 * SLOT,
                    bytemuck::bytes_of(&draw.uniforms),
                );
            }
        }
        if let (Some((u, _)), Some(grid)) =
            (&self.grid, resources.get::<super::grid_gpu::GridGpu>())
        {
            queue.write_buffer(&grid.uniforms, 0, bytemuck::bytes_of(u));
        }
        if let (Some(u), Some(waves)) = (&self.waves, resources.get::<super::waves_gpu::WavesGpu>())
        {
            queue.write_buffer(&waves.uniforms, 0, bytemuck::bytes_of(u));
        }
        if let Some(lines) = resources.get::<super::region_lines::RegionLinesGpu>() {
            lines.write_uniforms(queue, &self.regions);
            lines.write_fill_uniforms(queue, &self.fills);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &CallbackResources,
    ) {
        let Some(gpu) = resources.get::<MapGpu>() else {
            return;
        };
        let layers = &gpu.lods[self.lod];
        let grid = resources.get::<super::grid_gpu::GridGpu>();
        if self.waves.is_some()
            && let Some(waves) = resources.get::<super::waves_gpu::WavesGpu>()
        {
            // The window can extend outside [0, 1) like the grid.
            waves.draw(pass, self.region_copies.clone());
        }
        for (i, draw) in self.draws.iter().take(MAX_DRAWS).enumerate() {
            if let (Some((_, before)), Some(g)) = (&self.grid, grid)
                && *before == i
            {
                g.draw(pass, self.copies.clone());
            }
            if i == self.fills_before
                && !self.fills.is_empty()
                && let Some(lines) = resources.get::<super::region_lines::RegionLinesGpu>()
            {
                lines.draw_fills(pass, &self.fills, self.region_copies.clone());
            }
            let set = match draw.layer {
                LayerId::Land => Some(Set::Land),
                LayerId::Lakes => Some(Set::Lakes),
                LayerId::Rivers | LayerId::Admin0 | LayerId::Admin1 => None,
            };
            if let Some(set) = set
                && let Some(keys) = &self.tiles[set as usize]
                && let Some(coast) = resources.get::<super::coast::CoastGpu>()
            {
                pass.set_pipeline(&gpu.fill);
                pass.set_bind_group(0, &gpu.bind_group, &[(i as u64 * SLOT) as u32]);
                coast.draw(pass, set, keys, draw.copies.clone());
                continue;
            }
            let layer = match draw.layer {
                LayerId::Rivers => gpu.rivers.as_ref(),
                id => layers.iter().find(|(l, _)| *l == id).map(|(_, g)| g),
            };
            let Some(layer) = layer else { continue };
            pass.set_pipeline(match layer.kind {
                LayerKind::Triangles => &gpu.fill,
                LayerKind::LineStrips => &gpu.line,
            });
            pass.set_bind_group(0, &gpu.bind_group, &[(i as u64 * SLOT) as u32]);
            pass.set_vertex_buffer(0, layer.vertices.slice(..));
            pass.set_index_buffer(layer.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..layer.index_count, 0, draw.copies.clone());
        }
        if !self.regions.is_empty()
            && let Some(lines) = resources.get::<super::region_lines::RegionLinesGpu>()
        {
            // Region borders can extend outside [0, 1) like the grid: the same
            // copy range.
            lines.draw(pass, &self.regions, self.region_copies.clone());
        }
    }
}

/// Shortcut for `egui_wgpu::Callback`.
pub fn paint_callback(rect: egui::Rect, paint: MapPaint) -> egui::PaintCallback {
    egui_wgpu::Callback::new_paint_callback(rect, paint)
}

#[cfg(test)]
mod tests {
    use super::*;
    use seismira_core::mapfile::RESTART;

    #[test]
    fn strip_to_list() {
        assert_eq!(
            strips_to_list(&[0, 1, 2, RESTART, 3, 4, RESTART, 5, RESTART]),
            vec![0, 1, 1, 2, 3, 4]
        );
        assert!(strips_to_list(&[7]).is_empty());
        assert!(strips_to_list(&[]).is_empty());
    }
}
