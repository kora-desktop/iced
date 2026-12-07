use crate::Buffer;
use crate::core::renderer::{self, SideStyle as Style};
use crate::graphics::color;
use crate::quad;

use bytemuck::{Pod, Zeroable};
use half::f16;
use std::ops::Range;

/// A [`renderer::Panel`], as its shader takes it.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct Panel {
    bounds: [f32; 4],
    radii_x: [f32; 4],
    radii_y: [f32; 4],
    widths: [f32; 4],
    shades: [[u32; 4]; 4],
    color: [u32; 2],
    styles: u32,
}

impl Panel {
    pub fn new(panel: renderer::Panel) -> Self {
        let panel = panel.fitted();
        let bounds = panel.bounds;
        let styles = panel.sides.iter().rev().fold(0, |styles, side| {
            let style = match side.style {
                Style::Solid | Style::Groove | Style::Ridge | Style::Inset | Style::Outset => 0,
                Style::Double => 1,
                Style::Dashed => 2,
                Style::Dotted => 3,
                Style::Wavy => 4,
            };
            styles << 4 | style
        });

        Self {
            bounds: [bounds.x, bounds.y, bounds.width, bounds.height],
            radii_x: panel.radii.map(|radius| radius.width),
            radii_y: panel.radii.map(|radius| radius.height),
            widths: panel.sides.map(|side| side.width),
            shades: panel.shades().map(|[outer, inner]| {
                let [a, b] = pack(color::pack(outer));
                let [c, d] = pack(color::pack(inner));
                [a, b, c, d]
            }),
            color: pack(color::pack(panel.color)),
            styles,
        }
    }

    pub fn scale_opacity(&mut self, opacity: f32) {
        let scale = |alpha: u32| {
            let [blue, alpha] =
                [alpha >> 16, alpha & 0xFFFF].map(|bits| f16::from_bits(bits as u16));
            join(blue, f16::from_f32(alpha.to_f32() * opacity))
        };
        self.color[1] = scale(self.color[1]);
        for shades in &mut self.shades {
            shades[1] = scale(shades[1]);
            shades[3] = scale(shades[3]);
        }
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

#[derive(Debug)]
pub struct Layer {
    instances: Buffer<Panel>,
}

impl Layer {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            instances: Buffer::new(
                device,
                "iced_wgpu.quad.panel.buffer",
                32,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            ),
        }
    }

    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        instances: &[Panel],
    ) {
        let _ = self.instances.resize(device, instances.len());
        let _ = self.instances.write(encoder, belt, 0, instances);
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
            bind_group_layouts: &[constants_layout],
            immediate_size: 0,
        });
        let shader = crate::shader::QUAD_PANEL.create(device, "iced_wgpu.quad.panel.shader");

        Self(
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("iced_wgpu.quad.panel.pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("panel_vs_main"),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Panel>() as u64,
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
                        ],
                    }],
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
            }),
        )
    }

    pub fn render<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        constants: &'a wgpu::BindGroup,
        layer: &'a Layer,
        range: Range<usize>,
    ) {
        render_pass.set_pipeline(&self.0);
        render_pass.set_bind_group(0, constants, &[]);
        render_pass.set_vertex_buffer(0, layer.instances.slice(..));
        render_pass.draw(0..6, range.start as u32..range.end as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Color;

    #[test]
    fn opacity_scales_only_the_alpha() {
        let mut panel = Panel::new(renderer::Panel {
            color: Color::from_rgba(1.0, 1.0, 0.5, 1.0),
            ..renderer::Panel::default()
        });
        let faded = Panel::new(renderer::Panel {
            color: Color::from_rgba(1.0, 1.0, 0.5, 0.5),
            ..renderer::Panel::default()
        });
        panel.scale_opacity(0.5);
        assert_eq!(panel.color, faded.color);
    }
}
