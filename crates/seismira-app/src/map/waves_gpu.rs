//! GPU resources of the tsunami wave layer (waves.wgsl): two textures with the
//! images around the clock time; only a changed image is uploaded.

use crate::waves::Waves;
use eframe::wgpu;
use std::sync::Arc;

/// Identical to `WaveUniforms` in WGSL.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct WaveUniforms {
    pub scale: [f32; 2],
    pub center: [f32; 2],
    pub bbox: [f32; 4],
    pub north: f32,
    pub size_lon: f32,
    pub size_lat: f32,
    pub first_copy: f32,
    pub mix: f32,
    pub level: f32,
    pub low: f32,
    pub high: f32,
    pub crest: [f32; 4],
    pub trough: [f32; 4],
}

struct Loaded {
    waves: Arc<Waves>,
    textures: [wgpu::Texture; 2],
    /// Image in each texture.
    held: [Option<usize>; 2],
    /// Texture 0 as the first image, and the other way round.
    groups: [wgpu::BindGroup; 2],
    /// Which of [`Self::groups`] to draw with.
    order: usize,
}

pub struct WavesGpu {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    pub uniforms: wgpu::Buffer,
    loaded: Option<Loaded>,
}

impl WavesGpu {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, msaa: u32) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tsunami dalgaları"),
            source: wgpu::ShaderSource::Wgsl(include_str!("waves.wgsl").into()),
        });
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        };
        let texture = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tsunami dalgaları"),
            entries: &[
                entry(
                    0,
                    wgpu::ShaderStages::VERTEX_FRAGMENT,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(size_of::<WaveUniforms>() as u64),
                    },
                ),
                entry(1, wgpu::ShaderStages::FRAGMENT, texture),
                entry(2, wgpu::ShaderStages::FRAGMENT, texture),
                entry(
                    3,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tsunami dalgaları"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tsunami dalgaları"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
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
        });
        Self {
            pipeline,
            layout,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("tsunami dalgaları"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            uniforms: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("tsunami dalgaları uniform"),
                size: size_of::<WaveUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            loaded: None,
        }
    }

    /// New scenario (or `None`: remove).
    pub fn set(&mut self, device: &wgpu::Device, waves: Option<Arc<Waves>>) {
        self.loaded = waves.map(|waves| {
            let textures = [0, 1].map(|_| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("tsunami dalgaları"),
                    size: wgpu::Extent3d {
                        width: waves.spec.width as u32,
                        height: waves.spec.height as u32,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::R8Snorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                })
            });
            let views = [0, 1].map(|k: usize| textures[k].create_view(&Default::default()));
            let groups = [(0, 1), (1, 0)].map(|(a, b): (usize, usize)| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("tsunami dalgaları"),
                    layout: &self.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.uniforms.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&views[a]),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&views[b]),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                    ],
                })
            });
            Loaded {
                waves,
                textures,
                held: [None; 2],
                groups,
                order: 0,
            }
        });
    }

    /// Makes images `a` and `b` available for this frame.
    pub fn show(&mut self, queue: &wgpu::Queue, a: usize, b: usize) {
        let Some(l) = &mut self.loaded else {
            return;
        };
        // While playing, the second image becomes the first one: only one
        // upload.
        l.order = usize::from(l.held[1] == Some(a) || l.held[0] == Some(b));
        for (slot, k) in [(l.order, a), (1 - l.order, b)] {
            if l.held[slot] == Some(k) {
                continue;
            }
            let Some(img) = l.waves.frame(k) else {
                continue;
            };
            let spec = &l.waves.spec;
            queue.write_texture(
                l.textures[slot].as_image_copy(),
                bytemuck::cast_slice(&img),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(spec.width as u32),
                    rows_per_image: Some(spec.height as u32),
                },
                l.textures[slot].size(),
            );
            l.held[slot] = Some(k);
        }
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'static>, copies: std::ops::Range<u32>) {
        if let Some(l) = &self.loaded {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &l.groups[l.order], &[]);
            pass.draw(0..6, copies);
        }
    }
}
