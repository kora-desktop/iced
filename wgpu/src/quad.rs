mod gradient;
mod panel;
mod solid;

use gradient::Gradient;
use renderer::Panel;
use solid::Solid;

use crate::core::css;
use crate::core::renderer;
use crate::core::{Background, Color, Rectangle, Transformation};
use crate::graphics;
use crate::graphics::{Shell, color};

use bytemuck::{Pod, Zeroable};

use std::mem;
use std::sync::{Arc, OnceLock};

const INITIAL_INSTANCES: usize = 2_000;

/// A rounded clip region applied to a whole quad layer, in physical pixels.
///
/// Trims the layer's quads to a rounded rectangle (on top of the rectangular
/// scissor) so first/last items follow the card's rounded corners, like CSS
/// `overflow: hidden`.
#[derive(Debug, Clone, Copy)]
pub struct Clip {
    /// `[x, y, width, height]` of the clip rectangle.
    pub bounds: [f32; 4],
    /// Per-corner radii `[top_left, top_right, bottom_right, bottom_left]`.
    pub radius: [f32; 4],
}

impl Clip {
    /// A clip that never discards anything: a rectangle far larger than any
    /// viewport, with no corner radius. The shader keeps every fragment.
    pub const NONE: Clip = Clip {
        bounds: [-1.0e8, -1.0e8, 2.0e8, 2.0e8],
        radius: [0.0; 4],
    };
}

/// The properties of a quad.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct Quad {
    /// The position of the [`Quad`].
    pub position: [f32; 2],

    /// The size of the [`Quad`].
    pub size: [f32; 2],

    /// The border color of the [`Quad`], in __linear RGB__.
    pub border_color: color::Packed,

    /// The border radii of the [`Quad`].
    pub border_radius: [f32; 4],

    /// The border widths of the [`Quad`] [top, right, bottom, left].
    pub border_widths: [f32; 4],

    /// The shadow color of the [`Quad`].
    pub shadow_color: color::Packed,

    /// The shadow offset of the [`Quad`].
    pub shadow_offset: [f32; 2],

    /// The shadow blur radius of the [`Quad`].
    pub shadow_blur_radius: f32,

    /// Whether the shadow is inset (1) or outset (0).
    pub shadow_inset: u32,

    /// The shadow spread radius of the [`Quad`].
    pub shadow_spread_radius: f32,

    /// Whether the [`Quad`] should be snapped to the pixel grid.
    pub snap: u32,

    /// Whether only the border should be rendered (gradient fills border only, not interior).
    /// Only applies to gradient quads.
    pub border_only: u32,

    /// The border's dash pattern [on, off]; zero draws it solid.
    pub border_dash: [f32; 2],
}

#[derive(Debug, Clone)]
pub struct Pipeline {
    solid: solid::Pipeline,
    /// Built when a gradient is first drawn: its shader is the costliest to compile, and most
    /// first frames have none.
    gradient: Arc<OnceLock<gradient::Pipeline>>,
    css_gradient: css::Only<Arc<OnceLock<gradient::Pipeline>>>,
    panel: css::Only<Arc<OnceLock<panel::Pipeline>>>,
    constant_layout: wgpu::BindGroupLayout,
    device: wgpu::Device,
    format: wgpu::TextureFormat,
}

#[derive(Default)]
pub struct State {
    layers: Vec<Layer>,
    prepare_layer: usize,
}

impl State {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn prepare(
        &mut self,
        pipeline: &Pipeline,
        device: &wgpu::Device,
        belt: &mut wgpu::util::StagingBelt,
        encoder: &mut wgpu::CommandEncoder,
        quads: &Batch,
        transformation: Transformation,
        scale: f32,
        clip: Clip,
    ) {
        if self.layers.len() <= self.prepare_layer {
            self.layers
                .push(Layer::new(device, &pipeline.constant_layout));
        }

        for (kind, _) in &quads.order {
            match kind {
                Kind::Gradient => {
                    let _ = pipeline.gradient();
                }
                Kind::CssGradient => {
                    let _ = pipeline.css_gradient();
                }
                Kind::Panel => {
                    let _ = pipeline.panel();
                }
                Kind::Solid => {}
            }
        }
        if quads.effects {
            let _ = pipeline.solid.effects();
        }

        let layer = &mut self.layers[self.prepare_layer];
        layer.prepare(device, encoder, belt, quads, transformation, scale, clip);

        self.prepare_layer += 1;
    }

    pub fn render<'a>(
        &'a self,
        pipeline: &'a Pipeline,
        layer: usize,
        bounds: Rectangle<u32>,
        quads: &Batch,
        render_pass: &mut wgpu::RenderPass<'a>,
    ) {
        if let Some(layer) = self.layers.get(layer) {
            render_pass.set_scissor_rect(bounds.x, bounds.y, bounds.width, bounds.height);

            let mut solid_offset = 0;
            let mut gradient_offset = 0;
            let mut panel_offset = 0;

            for (kind, count) in &quads.order {
                match kind {
                    Kind::Solid if layer.unclipped => {
                        let solids = &quads.solids[solid_offset..solid_offset + count];
                        let mut start = 0;

                        // Quads with a shadow or a dash keep the full shader, in order.
                        for piece in solids.chunk_by(|a, b| a.has_effects() == b.has_effects()) {
                            let offset = solid_offset + start;
                            if piece[0].has_effects() {
                                pipeline.solid.render(
                                    render_pass,
                                    &layer.constants,
                                    &layer.solid,
                                    offset..offset + piece.len(),
                                    true,
                                );
                            } else {
                                pipeline.solid.render_split(
                                    render_pass,
                                    &layer.constants,
                                    &layer.solid,
                                    piece,
                                    offset,
                                    layer.scale,
                                );
                            }
                            start += piece.len();
                        }

                        solid_offset += count;
                    }
                    Kind::Solid => {
                        pipeline.solid.render(
                            render_pass,
                            &layer.constants,
                            &layer.solid,
                            solid_offset..(solid_offset + count),
                            quads.effects,
                        );

                        solid_offset += count;
                    }
                    Kind::Gradient => {
                        pipeline.gradient().render(
                            render_pass,
                            &layer.constants,
                            &layer.gradient,
                            gradient_offset..(gradient_offset + count),
                        );

                        gradient_offset += count;
                    }
                    Kind::CssGradient => {
                        if let Some(pipeline) = pipeline.css_gradient() {
                            pipeline.render(
                                render_pass,
                                &layer.constants,
                                &layer.gradient,
                                gradient_offset..(gradient_offset + count),
                            );
                        }
                        gradient_offset += count;
                    }
                    Kind::Panel => {
                        if let Some(pipeline) = pipeline.panel()
                            && let Some(Some(panels)) = layer.panel.get()
                        {
                            pipeline.render(
                                render_pass,
                                &layer.constants,
                                panels,
                                panel_offset..(panel_offset + count),
                            );
                        }
                        panel_offset += count;
                    }
                }
            }
        }
    }

    pub fn trim(&mut self) {
        self.prepare_layer = 0;
    }
}

impl Pipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, shell: Shell) -> Pipeline {
        let constant_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("iced_wgpu::quad uniforms layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                // The fragment stage now reads `globals` too (rounded-clip SDF).
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(
                        mem::size_of::<Uniforms>() as wgpu::BufferAddress
                    ),
                },
                count: None,
            }],
        });

        Self {
            solid: solid::Pipeline::new(device, format, &constant_layout, shell),
            gradient: Arc::default(),
            css_gradient: css::Only::default(),
            panel: css::Only::default(),
            constant_layout,
            device: device.clone(),
            format,
        }
    }

    pub(crate) fn gradient(&self) -> &gradient::Pipeline {
        crate::pipeline_cache::used(crate::pipeline_cache::QUAD_GRADIENT);
        self.gradient.get_or_init(|| {
            let pipeline = crate::debug::trace::with("quad gradient pipeline", || {
                gradient::Pipeline::new(
                    &self.device,
                    self.format,
                    &self.constant_layout,
                    crate::shader::QUAD_GRADIENT,
                )
            });
            crate::pipeline_cache::built(&self.device);
            pipeline
        })
    }

    pub(crate) fn css_gradient(&self) -> Option<&gradient::Pipeline> {
        let pipeline = self.css_gradient.get()?;
        crate::pipeline_cache::used(crate::pipeline_cache::QUAD_GRADIENT_CSS);
        Some(pipeline.get_or_init(|| {
            let pipeline = crate::debug::trace::with("quad CSS gradient pipeline", || {
                gradient::Pipeline::new(
                    &self.device,
                    self.format,
                    &self.constant_layout,
                    crate::shader::QUAD_GRADIENT_CSS,
                )
            });
            crate::pipeline_cache::built(&self.device);
            pipeline
        }))
    }

    fn panel(&self) -> Option<&panel::Pipeline> {
        Some(
            self.panel.get()?.get_or_init(|| {
                panel::Pipeline::new(&self.device, self.format, &self.constant_layout)
            }),
        )
    }

    #[cfg(any(
        target_os = "android",
        target_os = "ios",
        all(test, target_os = "macos")
    ))]
    pub(crate) fn full(&self) -> &wgpu::RenderPipeline {
        self.solid.full()
    }
}

#[derive(Debug)]
pub struct Layer {
    constants: wgpu::BindGroup,
    /// The scale factor of the quads, in physical pixels per logical one.
    scale: f32,
    /// Whether the layer has no rounded clip, so its quads can draw split.
    unclipped: bool,
    constants_buffer: wgpu::Buffer,
    solid: solid::Layer,
    gradient: gradient::Layer,
    panel: css::Only<Option<panel::Layer>>,
}

impl Layer {
    pub fn new(device: &wgpu::Device, constant_layout: &wgpu::BindGroupLayout) -> Self {
        let constants_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("iced_wgpu::quad uniforms buffer"),
            size: mem::size_of::<Uniforms>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let constants = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("iced_wgpu::quad uniforms bind group"),
            layout: constant_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: constants_buffer.as_entire_binding(),
            }],
        });

        Self {
            constants,
            scale: 1.0,
            unclipped: true,
            constants_buffer,
            solid: solid::Layer::new(device),
            gradient: gradient::Layer::new(device),
            panel: css::Only::default(),
        }
    }

    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        quads: &Batch,
        transformation: Transformation,
        scale: f32,
        clip: Clip,
    ) {
        self.update(encoder, belt, transformation, scale, clip);

        if !quads.solids.is_empty() {
            self.solid.prepare(device, encoder, belt, &quads.solids);
        }

        if !quads.gradients.is_empty() {
            self.gradient
                .prepare(device, encoder, belt, &quads.gradients);
        }

        if let Some(panels) = quads.panels.get()
            && !panels.is_empty()
            && let Some(layer) = self.panel.get_mut()
        {
            layer
                .get_or_insert_with(|| panel::Layer::new(device))
                .prepare(device, encoder, belt, panels, scale);
        }
    }

    pub fn update(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        transformation: Transformation,
        scale: f32,
        clip: Clip,
    ) {
        self.scale = scale;
        self.unclipped = clip.bounds == Clip::NONE.bounds && clip.radius == Clip::NONE.radius;

        let uniforms = Uniforms::new(transformation, scale, clip);
        let bytes = bytemuck::bytes_of(&uniforms);

        belt.write_buffer(
            encoder,
            &self.constants_buffer,
            0,
            (bytes.len() as u64).try_into().expect("Sized uniforms"),
        )
        .copy_from_slice(bytes);
    }
}

/// A group of [`Quad`]s rendered together.
#[derive(Default, Debug)]
pub struct Batch {
    /// The solid quads of the [`Layer`].
    solids: Vec<Solid>,

    /// The gradient quads of the [`Layer`].
    gradients: Vec<Gradient>,

    /// The panels of the [`Layer`].
    panels: css::Only<Vec<Panel>>,

    /// The quad order of the [`Layer`].
    order: Order,

    /// Whether a solid quad has a shadow or a dashed border, which only the full solid
    /// pipeline draws.
    effects: bool,
}

/// The quad order of a [`Layer`]; stored as a tuple of the quad type & its count.
type Order = Vec<(Kind, usize)>;

impl Batch {
    /// Scales the backgrounds and borders by `opacity`, as recording them
    /// inside a scaled opacity group does.
    pub fn scale_opacity(&mut self, opacity: f32) {
        for solid in &mut self.solids {
            solid.color = solid.color.scale_alpha(opacity);
            solid.quad.border_color = solid.quad.border_color.scale_alpha(opacity);
        }
        for gradient in &mut self.gradients {
            gradient.gradient.scale_alpha(opacity);
            gradient.quad.border_color = gradient.quad.border_color.scale_alpha(opacity);
        }
        for panel in self.panels.get_mut().into_iter().flatten() {
            panel.color.a *= opacity;
            for side in &mut panel.sides {
                side.color.a *= opacity;
            }
        }
    }

    /// Returns true if there are no quads of any type in [`Quads`].
    pub fn is_empty(&self) -> bool {
        self.solids.is_empty()
            && self.gradients.is_empty()
            && self.panels.get().is_none_or(Vec::is_empty)
    }

    /// Adds a [`Quad`] with the provided `Background` type to the quad [`Layer`].
    pub fn add(&mut self, mut quad: Quad, background: &Background) {
        let kind = match background {
            Background::Color(color) => {
                self.effects |=
                    quad.shadow_color.components()[3] > 0.0 || quad.border_dash[0] > 0.0;
                self.solids.push(Solid {
                    color: color::pack(*color),
                    quad,
                });

                Kind::Solid
            }
            Background::Gradient(gradient) => {
                let mut bounds = Rectangle::new(quad.position.into(), quad.size.into());
                if css::ENABLED
                    && let Some(tile) = gradient.mode().tile
                {
                    // It has no shadow, so the tile goes where one would.
                    bounds = tile.bounds;
                    quad.shadow_color = color::pack(Color::TRANSPARENT);
                    quad.shadow_inset = 1;
                    quad.shadow_offset = bounds.position().into();
                    quad.shadow_blur_radius = bounds.width;
                    quad.shadow_spread_radius = bounds.height;
                    quad.border_dash = tile.step.into();
                }
                let area = Rectangle::new(quad.position.into(), quad.size.into());
                let copies = graphics::gradient::copies(gradient, area);
                let mut gradient = graphics::gradient::pack(gradient, bounds);
                gradient.repeats(copies);
                let is_css = gradient.is_css();
                self.gradients.push(Gradient { gradient, quad });

                if is_css {
                    Kind::CssGradient
                } else {
                    Kind::Gradient
                }
            }
        };

        self.push(kind);
    }

    /// Adds a [`renderer::Panel`] to the quad [`Layer`].
    pub fn add_panel(&mut self, panel: renderer::Panel) {
        if let Some(panels) = self.panels.get_mut() {
            panels.push(panel);
            self.push(Kind::Panel);
        }
    }

    fn push(&mut self, kind: Kind) {
        match self.order.last_mut() {
            Some((last_kind, count)) if kind == *last_kind => {
                *count += 1;
            }
            _ => {
                self.order.push((kind, 1));
            }
        }
    }

    pub fn clear(&mut self) {
        self.solids.clear();
        self.gradients.clear();
        if let Some(panels) = self.panels.get_mut() {
            panels.clear();
        }
        self.order.clear();
        self.effects = false;
    }

    pub fn append(&mut self, batch: &mut Batch) {
        self.solids.append(&mut batch.solids);
        self.gradients.append(&mut batch.gradients);
        if let Some(panels) = self.panels.get_mut()
            && let Some(added) = batch.panels.get_mut()
        {
            panels.append(added);
        }
        self.order.append(&mut batch.order);
        self.effects |= batch.effects;
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
/// The kind of a quad.
enum Kind {
    /// A solid quad
    Solid,
    /// A gradient quad
    Gradient,
    /// A panel
    Panel,
    /// A gradient quad only the `css` feature draws
    CssGradient,
}

fn color_target_state(format: wgpu::TextureFormat) -> [Option<wgpu::ColorTargetState>; 1] {
    [Some(wgpu::ColorTargetState {
        format,
        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        write_mask: wgpu::ColorWrites::ALL,
    })]
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
struct Uniforms {
    transform: [f32; 16],
    scale: f32,
    // `scale` is followed by 3 floats of padding so the `vec4`-aligned clip
    // fields below land on a 16-byte boundary (matching `Globals` in the WGSL).
    _padding: [f32; 3],
    // Rounded clip region (physical px): `[x, y, w, h]` and per-corner radii.
    clip_bounds: [f32; 4],
    clip_radius: [f32; 4],
}

impl Uniforms {
    fn new(transformation: Transformation, scale: f32, clip: Clip) -> Uniforms {
        Self {
            transform: *transformation.as_ref(),
            scale,
            _padding: [0.0; 3],
            clip_bounds: clip.bounds,
            clip_radius: clip.radius,
        }
    }
}

impl Default for Uniforms {
    fn default() -> Self {
        Self {
            transform: *Transformation::IDENTITY.as_ref(),
            scale: 1.0,
            _padding: [0.0; 3],
            clip_bounds: Clip::NONE.bounds,
            clip_radius: Clip::NONE.radius,
        }
    }
}
