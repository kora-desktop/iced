//! The filters of a group (see [`crate::graphics::filter`]).
use crate::core::{Rectangle, Size};
use crate::graphics::filter::Step;
use crate::graphics::{self, color};
use crate::group::{Compositor, Pool, Target};

use wgpu::util::DeviceExt;

/// The largest standard deviation blurred at full size, in pixels.
const MAX_SIGMA: f32 = 4.0;

#[derive(Debug, Clone, Copy, Default, bytemuck::Zeroable, bytemuck::Pod)]
#[repr(C)]
struct Uniforms {
    matrix: [[f32; 4]; 4],
    add: [f32; 4],
    color: [f32; 4],
    source: [f32; 4],
    params: [f32; 4],
    within: [f32; 4],
    edge: [f32; 4],
}

const COPY: f32 = 0.0;
const COLOR: f32 = 1.0;
const BLUR: f32 = 2.0;
const SHADOW: f32 = 3.0;

/// The pipeline of every filter.
#[derive(Debug, Clone)]
pub struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

impl Pipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("iced_wgpu.filter.sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });

        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("iced_wgpu.filter.layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture(2),
                texture(3),
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("iced_wgpu.filter.pipeline_layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });

        let shader = crate::shader::FILTER.create(device, "iced_wgpu.filter.shader");

        let pipeline = crate::profile::render_pipeline(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some("iced_wgpu.filter.pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: crate::pipeline_cache::get(device).as_ref(),
            },
        );

        Self {
            pipeline,
            layout,
            sampler,
        }
    }
}

/// The passes of one group.
pub struct Filters<'a, 'b> {
    pub pool: &'a mut Pool,
    pub compositor: Compositor<'b>,
    pub encoder: &'a mut wgpu::CommandEncoder,
    /// Whether the edge pixels repeat past the source, rather than nothing.
    pub repeats: bool,
}

impl Filters<'_, '_> {
    /// Runs `steps` on the top left corner of a target, around whose
    /// `content` a sharp shadow is cut (see [`graphics::filter::shadow_box`]).
    /// Returns where the result is.
    pub fn run(
        &mut self,
        mut source: Target,
        size: Size<u32>,
        steps: &[Step],
        content: Option<Rectangle>,
    ) -> Target {
        // Without its pipeline a filter leaves the picture as it is.
        if self.compositor.engine.filter_pipeline().is_none() {
            return source;
        }
        let scale = self.compositor.viewport.scale_factor();

        for step in steps {
            match *step {
                Step::Color(matrix) => {
                    let rows = matrix.0;
                    let uniforms = Uniforms {
                        matrix: rows.map(|row| [row[0], row[1], row[2], row[3]]),
                        add: [rows[0][4], rows[1][4], rows[2][4], rows[3][4]],
                        params: [
                            COLOR,
                            1.0,
                            0.0,
                            f32::from(self.compositor.format.has_srgb_suffix()),
                        ],
                        ..Uniforms::default()
                    };
                    source = self.replace(source, size, size, uniforms);
                }
                Step::Blur(sigma) => source = self.blur(source, size, sigma * scale),
                Step::Shadow {
                    color,
                    offset,
                    sigma,
                } => {
                    let copy = self.pass(source.view(), source.view(), size, size, copy(1.0));
                    let cast = self.blur(copy, size, sigma * scale);
                    let [r, g, b, a] = color::pack(color).components();
                    let offset = offset * scale;
                    let within = graphics::filter::shadow_box(offset, sigma, content);
                    let offset = match within {
                        Some(_) => offset,
                        None => graphics::filter::shadow_offset(offset, sigma),
                    };
                    let uniforms = Uniforms {
                        color: [r * a, g * a, b * a, a],
                        source: [0.0, 0.0, offset.x, offset.y],
                        params: [SHADOW, 1.0, 0.0, 0.0],
                        within: within.map_or([0.0; 4], |within| {
                            [
                                within.x,
                                within.y,
                                within.x + within.width,
                                within.y + within.height,
                            ]
                        }),
                        ..Uniforms::default()
                    };
                    let out = self.pass(source.view(), cast.view(), size, size, uniforms);
                    self.pool.release(cast);
                    self.pool.release(source);
                    source = out;
                }
            }
        }

        source
    }

    /// Copies the top left corner of a texture.
    pub fn copy(&mut self, source: &wgpu::TextureView, size: Size<u32>) -> Target {
        self.pass(source, source, size, size, copy(1.0))
    }

    /// Blurs by a Gaussian. A large one is blurred at a smaller size.
    fn blur(&mut self, mut source: Target, size: Size<u32>, sigma: f32) -> Target {
        if sigma < 0.05 {
            return source;
        }

        let mut sizes = vec![size];
        let mut scale = 1.0;
        let mut left = sigma;
        while left > MAX_SIGMA && sizes.len() < 8 {
            let last = sizes[sizes.len() - 1];
            let half = Size::new(last.width.div_ceil(2), last.height.div_ceil(2));
            source = self.replace(source, last, half, copy(2.0));
            sizes.push(half);
            scale *= 2.0;

            // Shrinking and enlarging blur a little themselves.
            let resized = (scale * scale - 1.0) / 12.0 + scale * scale / 6.0;
            left = ((sigma * sigma - resized).max(0.01)).sqrt() / scale;
        }

        let small = sizes[sizes.len() - 1];
        for direction in [[1.0, 0.0], [0.0, 1.0]] {
            let uniforms = Uniforms {
                source: [0.0, 0.0, direction[0], direction[1]],
                params: [BLUR, 1.0, left, 0.0],
                ..Uniforms::default()
            };
            source = self.replace(source, small, small, uniforms);
        }

        if scale > 1.0 {
            source = self.replace(source, small, size, copy(1.0 / scale));
        }
        source
    }

    fn replace(
        &mut self,
        source: Target,
        source_size: Size<u32>,
        size: Size<u32>,
        uniforms: Uniforms,
    ) -> Target {
        let out = self.pass(source.view(), source.view(), source_size, size, uniforms);
        self.pool.release(source);
        out
    }

    fn pass(
        &mut self,
        source: &wgpu::TextureView,
        shadow: &wgpu::TextureView,
        source_size: Size<u32>,
        size: Size<u32>,
        mut uniforms: Uniforms,
    ) -> Target {
        let device = self.compositor.device;
        let target = self.pool.acquire(self.compositor, size, false, true);
        let Some(pipeline) = self.compositor.engine.filter_pipeline() else {
            return target;
        };

        uniforms.edge[0] = f32::from(u8::from(self.repeats));
        uniforms.source[0] = source_size.width as f32;
        uniforms.source[1] = source_size.height as f32;
        let uniforms = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("iced_wgpu.filter.uniforms"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("iced_wgpu.filter.bindings"),
            layout: &pipeline.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&pipeline.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(shadow),
                },
            ],
        });

        let mut pass = self.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("iced_wgpu.filter.pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target.view(),
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: crate::profile::pass("iced_wgpu.filter.pass", target.view())
                .as_ref()
                .map(crate::profile::Writes::get),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let area = target.clip(size);
        pass.set_scissor_rect(0, 0, area.width, area.height);
        pass.set_pipeline(&pipeline.pipeline);
        pass.set_bind_group(0, &bindings, &[]);
        crate::profile::draw_call();
        pass.draw(0..3, 0..1);
        drop(pass);

        target
    }
}

fn copy(scale: f32) -> Uniforms {
    Uniforms {
        params: [COPY, scale, 0.0, 0.0],
        ..Uniforms::default()
    }
}
