//! The filters of a group (see [`crate::graphics::filter`]).
use crate::commands::Commands;
use crate::core::{Rectangle, Size};
use crate::graphics::filter::Step;
use crate::graphics::{self, color};
use crate::group::{Compositor, Pool, Target};
use crate::ink::Part;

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
    /// Fills parts of a target instead of all of it.
    parts: wgpu::RenderPipeline,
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

        let sheet = crate::shader::SHEET.create(device, "iced_wgpu.sheet.shader");

        let pipeline = |vertex, topology| {
            crate::profile::render_pipeline(
                device,
                &wgpu::RenderPipelineDescriptor {
                    label: Some("iced_wgpu.filter.pipeline"),
                    layout: Some(&pipeline_layout),
                    vertex,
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
                    primitive: wgpu::PrimitiveState {
                        topology,
                        ..wgpu::PrimitiveState::default()
                    },
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: crate::pipeline_cache::get(device).as_ref(),
                },
            )
        };

        Self {
            pipeline: pipeline(
                wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                wgpu::PrimitiveTopology::TriangleList,
            ),
            parts: pipeline(
                wgpu::VertexState {
                    module: &sheet,
                    entry_point: Some("vs_part"),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<[f32; 4]>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x4],
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                wgpu::PrimitiveTopology::TriangleStrip,
            ),
            layout,
            sampler,
        }
    }
}

/// The passes of one group.
pub struct Filters<'a, 'b> {
    pub pool: &'a mut Pool,
    pub compositor: Compositor<'b>,
    pub encoder: &'a mut Commands,
    /// Where the blurred picture holds anything, when that is known. The rest is left empty.
    pub parts: Option<&'a [Part]>,
    /// Whether the edge pixels repeat past the source, rather than nothing.
    pub repeats: bool,
}

/// How many times a picture is halved before it is blurred by `sigma` pixels, and by how much it
/// is blurred then.
pub fn shrink(sigma: f32) -> (u32, f32) {
    let mut halvings = 0;
    let mut scale = 1.0;
    let mut left = sigma;
    while left > MAX_SIGMA && halvings < 7 {
        halvings += 1;
        scale *= 2.0;

        // Shrinking and enlarging blur a little themselves.
        let resized = (scale * scale - 1.0) / 12.0 + scale * scale / 6.0;
        left = ((sigma * sigma - resized).max(0.01)).sqrt() / scale;
    }

    (halvings, left)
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
                    source = self.replace(source, size, size, 0, uniforms);
                }
                Step::Blur(sigma) => source = self.blur(source, size, sigma * scale),
                Step::Shadow {
                    color,
                    offset,
                    sigma,
                } => {
                    let copy = self.pass(source.view(), source.view(), size, size, 0, copy(1.0));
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
                    let out = self.pass(source.view(), cast.view(), size, size, 0, uniforms);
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
        self.pass(source, source, size, size, 0, copy(1.0))
    }

    /// Blurs by a Gaussian. A large one is blurred at a smaller size.
    fn blur(&mut self, mut source: Target, size: Size<u32>, sigma: f32) -> Target {
        if sigma < 0.05 {
            return source;
        }

        let (halvings, left) = shrink(sigma);
        let scale = (1u32 << halvings) as f32;
        let mut sizes = vec![size];
        for halved in 1..=halvings {
            let last = sizes[sizes.len() - 1];
            let half = Size::new(last.width.div_ceil(2), last.height.div_ceil(2));
            source = self.replace(source, last, half, halved, copy(2.0));
            sizes.push(half);
        }

        let small = sizes[sizes.len() - 1];
        for direction in [[1.0, 0.0], [0.0, 1.0]] {
            let uniforms = Uniforms {
                source: [0.0, 0.0, direction[0], direction[1]],
                params: [BLUR, 1.0, left, 0.0],
                ..Uniforms::default()
            };
            source = self.replace(source, small, small, halvings, uniforms);
        }

        if scale > 1.0 {
            source = self.replace(source, small, size, 0, copy(1.0 / scale));
        }
        source
    }

    fn replace(
        &mut self,
        source: Target,
        source_size: Size<u32>,
        size: Size<u32>,
        halvings: u32,
        uniforms: Uniforms,
    ) -> Target {
        let (view, shadow) = (source.view(), source.view());
        let out = self.pass(view, shadow, source_size, size, halvings, uniforms);
        self.pool.release(source);
        out
    }

    /// Draws a picture halved `halvings` times.
    fn pass(
        &mut self,
        source: &wgpu::TextureView,
        shadow: &wgpu::TextureView,
        source_size: Size<u32>,
        size: Size<u32>,
        halvings: u32,
        mut uniforms: Uniforms,
    ) -> Target {
        let device = self.compositor.device;
        // A halved picture is enlarged again, which reads half a pixel past its edge. It finds nothing
        // there only while its texture is larger than it.
        let room = u32::from(halvings > 0);
        let wanted = Size::new(size.width + room, size.height + room);
        let target = self.pool.acquire(self.compositor, wanted, false, true);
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

        let parts = self.parts.map(|parts| {
            let texture = target.view().texture().size();
            let parts: Vec<[f32; 4]> = parts
                .iter()
                .map(|[left, top, right, bottom]| {
                    let x = |at: i32| 2.0 * at as f32 / texture.width as f32 - 1.0;
                    let y = |at: i32| 1.0 - 2.0 * at as f32 / texture.height as f32;
                    let up = (1 << halvings) - 1;

                    [
                        x(left >> halvings),
                        y(top >> halvings),
                        x((right + up) >> halvings),
                        y((bottom + up) >> halvings),
                    ]
                })
                .collect();

            let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("iced_wgpu.filter.parts"),
                contents: bytemuck::cast_slice(&parts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            (buffer, parts.len() as u32)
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
        pass.set_bind_group(0, &bindings, &[]);
        match &parts {
            Some((_, 0)) => {}
            Some((parts, count)) => {
                pass.set_pipeline(&pipeline.parts);
                pass.set_vertex_buffer(0, parts.slice(..));
                crate::profile::draw_call();
                pass.draw(0..4, 0..*count);
            }
            None => {
                pass.set_pipeline(&pipeline.pipeline);
                crate::profile::draw_call();
                pass.draw(0..3, 0..1);
            }
        }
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
