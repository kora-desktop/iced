//! Shadows drawn once and kept.
//!
//! The blur of an outset shadow adds up sixteen slices per pixel, and is the same picture in
//! every frame that draws the same box. So it is drawn into a mask: how much of the shadow covers
//! each pixel, sampled from then on. A mask does not depend on where the box is or on the
//! shadow's color, so what moves or fades keeps it. Past the reach of its corners a shadow does
//! not change along a side, so the mask leaves out the middle of a long box, and boxes of every
//! such size share one. A small box that changes its size gets another mask, never a stretched
//! one.
//!
//! Every frame draws with the mask, the first one too: a frame drawn again in part matches one
//! drawn whole to the last bit.
use crate::buffer::CALM;
use crate::quad::Quad;
use crate::quad::solid::{Instances, Solid};

use bytemuck::{Pod, Zeroable};
use rustc_hash::FxHashMap;
use wgpu::util::DeviceExt;

#[cfg(test)]
mod tests;

/// The most pixels all masks hold, a byte each. Past them, shadows blur in every pixel.
const MOST_PIXELS: u32 = 4 * 1024 * 1024;

/// What a mask holds: the same shape has the same mask. Its numbers are bits of `f32`s in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Shape {
    /// The size of the shadow's box, without what is left out of its middle.
    size: [u32; 2],
    radii: [u32; 4],
    sigma: u32,
}

impl Shape {
    /// How far the box stands from the edges of the mask: the blur ends there.
    fn margin(&self) -> u32 {
        (3.0 * f32::from_bits(self.sigma)).ceil() as u32 + 1
    }

    fn mask_size(&self) -> [u32; 2] {
        self.size
            .map(|side| f32::from_bits(side).ceil() as u32 + 2 * self.margin())
    }

    fn pixels(&self) -> u32 {
        let [width, height] = self.mask_size();
        width.saturating_mul(height)
    }
}

/// The shadow of a quad, if a mask can draw it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    pub shape: Shape,
    /// The size of its box in the mask along each side whose middle is left out, else 0.
    ends: [u32; 2],
}

impl Shadow {
    pub fn of(solid: &Solid, scale: f32) -> Option<Self> {
        let quad = &solid.quad;
        let alpha = quad.shadow_color.components()[3];
        let sigma = quad.shadow_blur_radius * scale * 0.5;
        // A CSS box has corners of its own.
        if alpha <= 0.0 || quad.shadow_inset != 0 || quad.border_dash[0] > 0.0 || quad.snap > 1 {
            return None;
        }

        let mut position = quad.position.map(|at| at * scale);
        let mut size = quad.size.map(|side| side * scale);
        if quad.snap == 1 {
            let start = position.map(|at| (at + 0.001).round_ties_even());
            for axis in 0..2 {
                let end = (position[axis] + size[axis] + 0.001).round_ties_even();
                size[axis] = end - start[axis];
            }
            position = start;
        }
        let spread = quad.shadow_spread_radius * scale;
        let smallest = quad.size[0].min(quad.size[1]) / 2.0;
        let radii = spread_radii(quad.border_radius.map(|r| r.min(smallest) * scale), spread);
        let size = size.map(|side| side + 2.0 * spread);
        if size.iter().any(|side| *side <= 0.0) {
            return None;
        }

        // A mask is read between its pixels where the box is between the target's. A sharp
        // shadow bends too much from one pixel to the next for that.
        let bends = 30.0 * alpha > sigma * sigma;
        let between = (0..2).any(|axis| {
            let start = position[axis] + quad.shadow_offset[axis] * scale - spread;
            [start, start + size[axis]]
                .iter()
                .any(|edge| (edge - edge.round()).abs() > 0.01)
        });
        if sigma < 0.25 || (bends && between) {
            return None;
        }

        let corner = radii.into_iter().fold(0.0, f32::max) + 4.0 * sigma;
        // No mask of such a box fits, and its numbers may be endless.
        if corner > 1024.0 {
            return None;
        }
        let most = 2 * corner.ceil() as u32 + 2;
        let ends = size.map(|side| if side > most as f32 { most } else { 0 });
        let shape = Shape {
            size: size.map(|side| side.min(most as f32).to_bits()),
            radii: radii.map(f32::to_bits),
            sigma: sigma.to_bits(),
        };

        // So no side is longer than 1500 pixels, which every GPU takes.
        let fits = shape.margin() < 256 && shape.pixels() <= MOST_PIXELS / 4;

        fits.then_some(Self { shape, ends })
    }

    /// `solid` as the shader that reads a mask takes it: solid quads leave `border_only` unused.
    pub fn place(&self, solid: &Solid) -> Solid {
        let [across, down] = self.ends;
        Solid {
            quad: Quad {
                border_only: across | down << 12 | self.shape.margin() << 24,
                ..solid.quad
            },
            ..*solid
        }
    }
}

/// As `spread_radii` in `quad.wgsl`.
fn spread_radii(radii: [f32; 4], outset: f32) -> [f32; 4] {
    radii.map(|radius| {
        if outset <= 0.0 {
            return (radius + outset).max(0.0);
        }
        let r = (radius / outset).min(1.0) - 1.0;
        radius + outset * (1.0 + r * r * r)
    })
}

#[derive(Debug)]
struct Mask {
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    drawn: bool,
    /// Whether this frame draws with it.
    used: bool,
    /// How many frames it may go unused: one for each that used it, [`CALM`] at most. So the
    /// masks of a box on its way to another size go at once.
    rest: u8,
}

/// The masks a renderer keeps.
#[derive(Debug, Default)]
pub struct Shadows {
    masks: FxHashMap<Shape, Mask>,
    pixels: u32,
}

impl Shadows {
    /// Whether this frame draws the shadow of `shape` with its mask.
    pub fn keeps<'a>(
        &mut self,
        device: &wgpu::Device,
        pipeline: impl FnOnce() -> Option<&'a Pipeline>,
        shape: Shape,
    ) -> bool {
        if let Some(mask) = self.masks.get_mut(&shape) {
            mask.used = true;
            return true;
        }
        let pixels = shape.pixels();
        if self.pixels + pixels > MOST_PIXELS {
            return false;
        }
        let Some(pipeline) = pipeline() else {
            return false;
        };

        self.pixels += pixels;
        let _ = self.masks.insert(shape, pipeline.mask(device, shape));
        true
    }

    /// Draws the masks this frame is the first to need.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &Pipeline,
    ) {
        for (shape, mask) in self.masks.iter_mut().filter(|(_, mask)| !mask.drawn) {
            pipeline.draw_mask(device, encoder, shape, &mask.view);
            mask.drawn = true;
        }
    }

    pub fn bind_group(&self, shape: &Shape) -> Option<&wgpu::BindGroup> {
        self.masks.get(shape).map(|mask| &mask.bind_group)
    }

    /// How many bytes the masks take.
    #[cfg(test)]
    pub fn bytes(&self) -> u64 {
        u64::from(self.pixels)
    }

    /// Ends a frame: masks that went unused for as long as they may go.
    pub fn trim(&mut self) {
        self.masks.retain(|shape, mask| {
            mask.rest = if std::mem::take(&mut mask.used) {
                (mask.rest + 1).min(CALM)
            } else {
                mask.rest.saturating_sub(1)
            };
            let keep = mask.drawn && mask.rest > 0;
            if !keep {
                self.pixels -= shape.pixels();
            }
            keep
        });
    }
}

/// A mask's shape as its shader takes it.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Instance {
    radii: [f32; 4],
    /// The size of the box, the margin around it and the blur's deviation.
    shape: [f32; 4],
}

/// Draws the masks, and quads with them.
#[derive(Debug, Clone)]
pub struct Pipeline {
    mask: wgpu::RenderPipeline,
    kept: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

impl Pipeline {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        constants_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let shader = crate::shader::QUAD_SHADOW.create(device, "iced_wgpu.quad.shadow.shader");
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("iced_wgpu.quad.shadow.mask layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("iced_wgpu.quad.shadow.sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        let build = |entries: [&str; 2],
                     groups: &[Option<&wgpu::BindGroupLayout>],
                     vertices: wgpu::VertexBufferLayout<'_>,
                     targets: &[Option<wgpu::ColorTargetState>]| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("iced_wgpu.quad.shadow.pipeline"),
                bind_group_layouts: groups,
                immediate_size: 0,
            });
            crate::profile::render_pipeline(
                device,
                &wgpu::RenderPipelineDescriptor {
                    label: Some("iced_wgpu.quad.shadow.pipeline"),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some(entries[0]),
                        buffers: &[Some(vertices)],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some(entries[1]),
                        targets,
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        front_face: wgpu::FrontFace::Cw,
                        ..wgpu::PrimitiveState::default()
                    },
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: crate::pipeline_cache::get(device).as_ref(),
                },
            )
        };
        let mask = build(
            ["mask_vs_main", "mask_fs_main"],
            &[],
            wgpu::VertexBufferLayout {
                array_stride: size_of::<Instance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array!(0 => Float32x4, 1 => Float32x4),
            },
            &[Some(wgpu::TextureFormat::R8Unorm.into())],
        );
        let kept = build(
            ["kept_vs_main", "kept_fs_main"],
            &[Some(constants_layout), Some(&layout)],
            Solid::layout(),
            &super::color_target_state(format),
        );

        Self {
            mask,
            kept,
            layout,
            sampler,
        }
    }

    /// Draws `solid`, the instance `index` of `instances`, with the `mask` of its shadow.
    pub fn render<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        (constants, offset): (&'a wgpu::BindGroup, u32),
        mask: &'a wgpu::BindGroup,
        instances: &'a Instances,
        index: usize,
        solid: &Solid,
    ) {
        // Without a fill, nothing shows inside the box.
        let vertices = if solid.color.components()[3] > 0.0 {
            30
        } else {
            24
        };
        render_pass.set_pipeline(&self.kept);
        render_pass.set_bind_group(0, constants, &[offset]);
        render_pass.set_bind_group(1, mask, &[]);
        render_pass.set_vertex_buffer(0, instances.slice());

        crate::profile::draw_call();

        render_pass.draw(0..vertices, index as u32..index as u32 + 1);
    }

    fn mask(&self, device: &wgpu::Device, shape: Shape) -> Mask {
        let [width, height] = shape.mask_size();
        let view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("iced_wgpu.quad.shadow.mask"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("iced_wgpu.quad.shadow.mask"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });

        Mask {
            view,
            bind_group,
            drawn: false,
            used: true,
            rest: 0,
        }
    }

    fn draw_mask(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        shape: &Shape,
        view: &wgpu::TextureView,
    ) {
        let [width, height] = shape.size.map(f32::from_bits);
        let instance = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("iced_wgpu.quad.shadow.instance"),
            contents: bytemuck::bytes_of(&Instance {
                radii: shape.radii.map(f32::from_bits),
                shape: [
                    width,
                    height,
                    shape.margin() as f32,
                    f32::from_bits(shape.sigma),
                ],
            }),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("iced_wgpu.quad.shadow.mask"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            timestamp_writes: crate::profile::pass("iced_wgpu.quad.shadow.mask", view)
                .as_ref()
                .map(crate::profile::Writes::get),
            ..wgpu::RenderPassDescriptor::default()
        });
        pass.set_pipeline(&self.mask);
        pass.set_vertex_buffer(0, instance.slice(..));

        crate::profile::draw_call();

        pass.draw(0..3, 0..1);
    }
}
