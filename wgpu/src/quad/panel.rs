use crate::Buffer;
use crate::core::renderer::{self, SideStyle as Style};
use crate::graphics::color;
use crate::graphics::panel::{Mark, Shape};
use crate::quad;

use bytemuck::{Pod, Zeroable};
use half::f16;
use std::ops::Range;

/// A [`renderer::Panel`], or a dot or a dash of one, as its shader takes it.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct Instance {
    edges: [f32; 4],
    radii_x: [f32; 4],
    radii_y: [f32; 4],
    widths: [f32; 4],
    shades: [[u32; 4]; 4],
    color: [u32; 2],
    flags: u32,
    mark: [f32; 8],
}

impl Instance {
    fn new(shape: &Shape) -> Self {
        let flags = shape.styles.iter().rev().fold(0, |styles, style| {
            let style = match style {
                Style::None | Style::Solid | Style::Inset | Style::Outset => 0,
                Style::Double => 1,
                Style::Dashed => 2,
                Style::Dotted => 3,
                Style::Wavy => 4,
                Style::Groove | Style::Ridge => 5,
                Style::LineDashed => 6,
                Style::LineDotted => 7,
            };
            styles << 4 | style
        });

        Self {
            edges: [shape.lo[0], shape.lo[1], shape.hi[0], shape.hi[1]],
            radii_x: shape.radii.map(|radius| radius[0]),
            radii_y: shape.radii.map(|radius| radius[1]),
            widths: shape.widths,
            shades: shape.shades.map(|[outer, inner]| {
                let [a, b] = pack(color::pack(outer));
                let [c, d] = pack(color::pack(inner));
                [a, b, c, d]
            }),
            color: pack(color::pack(shape.fill)),
            flags,
            mark: [0.0; 8],
        }
    }

    /// Adds what draws a panel, its edges smoothed when off the pixel grid.
    fn add(shape: &Shape, snap: bool, to: &mut Vec<Self>) {
        let mut panel = Self::new(shape);
        if !snap {
            panel.flags |= 1 << 24;
        }
        let first = to.len();
        to.push(panel);
        for corner in 0..4 {
            let marks = shape.marks(corner);
            if !marks.is_empty() {
                panel.flags |= 1 << (16 + corner);
            }
            for mark in marks {
                let (kind, mark) = match mark {
                    Mark::Dot {
                        center: [x, y],
                        radius,
                    } => (1, [x, y, radius, 0.0, 0.0, 0.0, 0.0, 0.0]),
                    Mark::Dash {
                        ends: [([x0, y0], [u0, v0]), ([x1, y1], [u1, v1])],
                    } => (2, [x0, y0, u0, v0, x1, y1, u1, v1]),
                };
                to.push(Self {
                    flags: panel.flags | kind << 20 | (corner as u32) << 22,
                    mark,
                    ..panel
                });
            }
        }
        to[first] = panel;
    }
}

fn join(high: f16, low: f16) -> u32 {
    u32::from(high.to_bits()) << 16 | u32::from(low.to_bits())
}

/// Packs a color as `unpack_color` reads it.
fn pack(color: color::Packed) -> [u32; 2] {
    let [r, g, b, a] = color.components().map(f16::from_f32);
    [join(r, g), join(b, a)]
}

/// The panels of every layer.
#[derive(Debug)]
pub struct Instances {
    buffer: Buffer<Instance>,
    instances: Vec<Instance>,
    /// How many instances are drawn before each panel, and in all.
    starts: Vec<u32>,
}

impl Instances {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            buffer: Buffer::new(
                device,
                "iced_wgpu.quad.panel.buffer",
                32,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            ),
            instances: Vec::new(),
            starts: vec![0],
        }
    }

    /// Adds the panels of a layer. Returns which its first one is.
    pub fn extend(
        &mut self,
        panels: &[(renderer::Panel, bool)],
        scale: f32,
        warp: Option<&super::Warp>,
    ) -> usize {
        let first = self.starts.len() - 1;
        for &(panel, snap) in panels {
            let shape = match warp {
                Some(warp) => warp.panel(panel, snap),
                None => Shape::placed(panel, scale, snap),
            };
            if let Some(shape) = shape {
                Instance::add(&shape, snap, &mut self.instances);
            }
            self.starts.push(self.instances.len() as u32);
        }
        first
    }

    pub fn clear(&mut self) {
        self.instances.clear();
        self.starts.truncate(1);
    }

    #[cfg(test)]
    pub fn bytes(&self) -> u64 {
        self.buffer.size()
    }

    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
    ) {
        let _ = self.buffer.hold(device, self.instances.len());
        if !self.instances.is_empty() {
            let _ = self.buffer.write(encoder, belt, 0, &self.instances);
        }
    }
}

#[derive(Debug, Clone)]
pub struct Pipeline(wgpu::RenderPipeline);

impl Pipeline {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        constants_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("iced_wgpu.quad.panel.pipeline"),
            bind_group_layouts: &[Some(constants_layout)],
            immediate_size: 0,
        });
        let shader = crate::shader::QUAD_PANEL.create(device, "iced_wgpu.quad.panel.shader");

        Self(crate::profile::render_pipeline(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some("iced_wgpu.quad.panel.pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("panel_vs_main"),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Instance>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x4,
                            1 => Float32x4,
                            2 => Float32x4,
                            3 => Float32x4,
                            4 => Uint32x4,
                            5 => Uint32x4,
                            6 => Uint32x4,
                            7 => Uint32x4,
                            8 => Uint32x3,
                            9 => Float32x4,
                            10 => Float32x4,
                        ],
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("panel_fs_main"),
                    targets: &quad::color_target_state(format),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Cw,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: crate::pipeline_cache::get(device).as_ref(),
            },
        ))
    }

    pub fn render<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        (constants, offset): (&'a wgpu::BindGroup, u32),
        layer: &'a Instances,
        range: Range<usize>,
    ) {
        let (Some(start), Some(end)) = (layer.starts.get(range.start), layer.starts.get(range.end))
        else {
            return;
        };
        if start == end {
            return;
        }
        render_pass.set_pipeline(&self.0);
        render_pass.set_bind_group(0, constants, &[offset]);
        render_pass.set_vertex_buffer(0, layer.buffer.slice(..));
        crate::profile::draw_call();
        render_pass.draw(0..6, *start..*end);
    }
}
