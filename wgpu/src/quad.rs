#[cfg(not(target_arch = "wasm32"))]
mod fade;
mod gradient;
mod panel;
mod shadow;
mod solid;

use gradient::Gradient;
use renderer::Panel;
use shadow::{Shadow, Shadows, Shape};
use solid::Solid;

use crate::Buffer;
use crate::core::css;
use crate::core::renderer;
use crate::core::{Background, Color, Rectangle, Transformation};
use crate::graphics;
#[cfg(feature = "css")]
use crate::graphics::group;
use crate::graphics::group::Homography;
use crate::graphics::{Shell, color};

use bytemuck::{Pod, Zeroable};

use std::mem;
use std::sync::{Arc, OnceLock};

const INITIAL_INSTANCES: usize = 64;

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

/// A layer drawn straight through a transformed group's matrix onto the
/// target below, as a browser draws a transformed box, instead of into the
/// group's picture.
#[cfg(feature = "css")]
#[derive(Debug, Clone)]
pub struct Warp {
    /// From the pixels of the lengths the boxes were laid out in to the
    /// target's, which may have perspective.
    pub map: Homography,
    /// What clips it, the layer's own bounds first.
    pub clips: Vec<WarpClip>,
    /// From the layer's lengths to the lengths its boxes were laid out in.
    pub layout: Transformation,
    /// The scale factor.
    pub scale_factor: f32,
    /// How many times larger than on the frame the layer is drawn.
    pub enlarged: f32,
    /// The opacity of the groups folded into what it draws.
    pub opacity: f32,
}

/// A rounded rectangle clipping a [`Warp`], in the pixels `back` takes the
/// target's to.
#[derive(Debug, Clone, Copy)]
pub struct WarpClip {
    pub back: Homography,
    pub bounds: [f32; 4],
    pub radius: [f32; 4],
}

/// How many clips the shaders keep for a [`Warp`].
pub const WARP_CLIPS: usize = 4;

/// A layer drawn straight through a matrix, which needs `css`: without it
/// none can exist.
#[cfg(not(feature = "css"))]
#[derive(Debug, Clone)]
pub enum Warp {}

#[cfg(not(feature = "css"))]
impl Warp {
    pub fn forward(&self) -> Homography {
        match *self {}
    }

    pub fn clips(&self) -> &[WarpClip] {
        match *self {}
    }

    fn stretch(&self) -> f32 {
        match *self {}
    }

    fn opacity(&self) -> f32 {
        match *self {}
    }

    fn quad(&self, _quad: Quad) -> Quad {
        match *self {}
    }

    fn panel(&self, _panel: Panel, _snap: bool) -> Option<graphics::panel::Shape> {
        match *self {}
    }
}

#[cfg(feature = "css")]
impl Warp {
    /// What clips it, the layer's own bounds first.
    pub fn clips(&self) -> &[WarpClip] {
        &self.clips
    }

    /// How the layer's boxes are moved and stretched, in pixels, when that
    /// is all: `[sx, sy, tx, ty]` from the lengths they were laid out in.
    fn upright(&self) -> Option<[f32; 4]> {
        let m = &self.map.0;
        (self.map.is_flat() && m[1] == 0.0 && m[3] == 0.0 && m[0] != 0.0 && m[4] != 0.0)
            .then(|| [m[0], m[4], m[2], m[5]])
    }

    /// How much its layout stretches the layer's lengths.
    fn stretch(&self) -> f32 {
        self.layout.scale_factor()
    }

    /// The opacity its draws are multiplied by.
    fn opacity(&self) -> f32 {
        self.opacity
    }

    /// From the layer's pixels to the target's.
    pub fn forward(&self) -> Homography {
        let (k, t) = (self.layout.scale_factor(), self.layout.translation());
        let s = self.scale_factor;
        self.map.after(&Homography([
            k,
            0.0,
            t.x * s,
            0.0,
            k,
            t.y * s,
            0.0,
            0.0,
            1.0,
        ]))
    }

    /// A quad as a browser lays it out under the warp: off the pixel grid,
    /// its border widths on whole pixels, and its edges on whole pixels too
    /// when it is only moved and stretched.
    fn quad(&self, mut quad: Quad) -> Quad {
        let (layout, scale_factor) = (self.layout, self.scale_factor);
        let core = renderer::Quad {
            bounds: Rectangle::new(quad.position.into(), quad.size.into()),
            border: crate::core::Border {
                sides: Some(quad.border_widths),
                ..crate::core::Border::default()
            },
            ..renderer::Quad::default()
        };
        let upright = self.upright();
        let (sx, sy) = match upright {
            Some(t) => (t[0], t[1]),
            // A browser lands a CSS box's widths on the pixels each axis
            // stretches to, under a skew too.
            None if quad.snap & 2 != 0 && self.map.is_flat() => {
                let m = &self.map.0;
                group::axis_scales([m[0], m[3]], [m[1], m[4]])
            }
            None => (1.0, 1.0),
        };
        // On whole pixels of the frame.
        quad.border_widths =
            group::landed_border(core.border, layout, scale_factor / self.enlarged, sx, sy)
                .widths();
        // Its corners land on whole pixels of the target in the shaders.
        if let Some(t) = upright {
            let bounds = group::upright_quad(group::laid(core, layout), t, scale_factor).bounds
                * layout.inverse();
            quad.position = [bounds.x, bounds.y];
            quad.size = [bounds.width, bounds.height];
        } else if quad.snap & 2 != 0 {
            // A CSS box keeps the edges its skew leaves level on whole pixels.
            let landed = group::levelled_quad(
                renderer::Quad {
                    border: crate::core::Border {
                        sides: Some(quad.border_widths),
                        ..crate::core::Border::default()
                    },
                    ..core
                },
                self.map.rows(),
                Transformation::scale(scale_factor) * layout,
            );
            quad.position = [landed.bounds.x, landed.bounds.y];
            quad.size = [landed.bounds.width, landed.bounds.height];
            quad.border_widths = landed.border.widths();
        }
        quad.snap = 0;
        quad
    }

    /// Around everything the quads of a layer draw, in its lengths, when the
    /// warp has perspective: a browser draws such a box as a picture of what
    /// it holds and smooths only that picture's outline, on the target's
    /// pixels. `None` with panels.
    pub fn outline(&self, quads: &Batch) -> Option<Rectangle> {
        if self.map.is_flat() || quads.panels.get().is_some_and(|panels| !panels.is_empty()) {
            return None;
        }
        let bounds = |quad: Quad| {
            let quad = self.quad(quad);
            Rectangle::new(quad.position.into(), quad.size.into())
        };
        quads
            .solids
            .iter()
            .map(|solid| bounds(solid.quad))
            .chain(
                quads
                    .gradients
                    .iter()
                    .map(|gradient| bounds(gradient.settled().quad)),
            )
            .reduce(|a, b| a.union(&b))
    }

    /// A panel in the layer's pixels, as a browser lays it out under the
    /// warp.
    fn panel(&self, panel: Panel, snap: bool) -> Option<graphics::panel::Shape> {
        let s = self.scale_factor;
        match self.upright().filter(|t| t[0] > 0.0 && t[1] > 0.0) {
            Some(t) => {
                // On whole pixels of the target, then back in the layer's.
                let shape = graphics::panel::Shape::placed(
                    group::upright_panel(panel * self.layout, t, s, self.enlarged),
                    s,
                    snap,
                )?;
                let (k, at) = (self.layout.scale_factor(), self.layout.translation());
                let (sx, sy) = (t[0] * k, t[1] * k);
                let (tx, ty) = (t[0] * at.x * s + t[2], t[1] * at.y * s + t[3]);
                Some(shape.map([1.0 / sx, 1.0 / sy], [-tx / sx, -ty / sy]))
            }
            // Laid out in the pixels of its own lengths, then back in the
            // layer's.
            None => {
                let (k, at) = (self.layout.scale_factor(), self.layout.translation());
                let panel = group::enlarged_panel(panel * self.layout, s, self.enlarged);
                let shape = graphics::panel::Shape::unsnapped(panel, s)?.levelled(self.map.rows());
                Some(shape.map([1.0 / k, 1.0 / k], [-at.x * s / k, -at.y * s / k]))
            }
        }
    }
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
    gradient: Arc<OnceLock<Option<gradient::Pipeline>>>,
    css_gradient: css::Only<Arc<OnceLock<Option<gradient::Pipeline>>>>,
    panel: css::Only<Arc<OnceLock<Option<panel::Pipeline>>>>,
    constant_layout: wgpu::BindGroupLayout,
    device: wgpu::Device,
    format: wgpu::TextureFormat,
}

#[derive(Default)]
pub struct State {
    layers: Vec<Layer>,
    shared: Option<Shared>,
}

impl State {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn prepare(
        &mut self,
        pipeline: &Pipeline,
        device: &wgpu::Device,
        quads: &Batch,
        transformation: Transformation,
        scale: f32,
        clip: Clip,
        warp: Option<&Warp>,
    ) {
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

        let shared = self.shared.get_or_insert_with(|| Shared {
            constants: Constants::new(device, &pipeline.constant_layout),
            solid: solid::Instances::new(device),
            gradient: None,
            panel: css::Only::default(),
            shadows: Shadows::default(),
        });
        let unclipped =
            warp.is_none() && clip.bounds == Clip::NONE.bounds && clip.radius == Clip::NONE.radius;

        let solid = shared.solid.len();
        let mut kept = Vec::new();
        match warp {
            Some(warp) => shared.solid.extend(quads.solids.iter().map(|solid| Solid {
                quad: warp.quad(solid.quad),
                ..*solid
            })),
            None if unclipped && quads.effects => {
                let shadows = &mut shared.shadows;
                shared
                    .solid
                    .extend(quads.solids.iter().enumerate().map(|(index, solid)| {
                        let shadow = Shadow::of(solid, scale).filter(|shadow| {
                            shadows.keeps(device, || pipeline.solid.kept(), shadow.shape)
                        });
                        match shadow {
                            Some(shadow) => {
                                kept.push((index, shadow.shape));
                                shadow.place(solid)
                            }
                            None => *solid,
                        }
                    }));
            }
            None => shared.solid.extend(quads.solids.iter().copied()),
        }

        let mut gradient = 0;
        if !quads.gradients.is_empty() {
            let gradients = shared
                .gradient
                .get_or_insert_with(|| gradient::Instances::new(device));
            gradient = gradients.len();
            match warp {
                Some(warp) => gradients.extend(quads.gradients.iter().map(|gradient| {
                    let gradient = gradient.settled();
                    Gradient::new(gradient.gradient, warp.quad(gradient.quad))
                })),
                None => gradients.extend(quads.gradients.iter().copied()),
            }
        }

        let mut panel = 0;
        if let Some(panels) = quads.panels.get()
            && !panels.is_empty()
            && let Some(shared) = shared.panel.get_mut()
        {
            panel = shared
                .get_or_insert_with(|| panel::Instances::new(device))
                .extend(panels, scale, warp);
        }

        self.layers.push(Layer {
            constants: shared
                .constants
                .push(&Uniforms::new(transformation, scale, clip, warp)),
            scale,
            unclipped,
            solid,
            kept,
            gradient,
            panel,
        });
    }

    /// Sends what the layers prepared to the GPU, once for all of them.
    pub fn upload(
        &mut self,
        pipeline: &Pipeline,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
    ) {
        let Some(shared) = &mut self.shared else {
            return;
        };
        shared.constants.upload(device, encoder, belt);
        shared.solid.upload(device, encoder, belt);
        if let Some(shadow) = pipeline.solid.built_shadow() {
            shared.shadows.draw(device, encoder, shadow);
        }
        if let Some(gradient) = &mut shared.gradient {
            gradient.upload(device, encoder, belt);
        }
        if let Some(Some(panel)) = shared.panel.get_mut() {
            panel.upload(device, encoder, belt);
        }
    }

    pub fn render<'a>(
        &'a self,
        pipeline: &'a Pipeline,
        layer: usize,
        bounds: Rectangle<u32>,
        quads: &Batch,
        skip: usize,
        render_pass: &mut wgpu::RenderPass<'a>,
    ) {
        if let (Some(layer), Some(shared)) = (self.layers.get(layer), &self.shared) {
            let constants = (&shared.constants.bind_group, layer.constants);
            render_pass.set_scissor_rect(bounds.x, bounds.y, bounds.width, bounds.height);

            // The first `skip` solids lead the order (see `Batch::ground`), so dropping them
            // only shortens the first run.
            let mut skip = skip;
            let mut solid_offset = 0;
            let mut gradient_offset = 0;
            let mut panel_offset = 0;

            for &(kind, count) in &quads.order {
                let mut count = count;
                if kind == Kind::Solid && skip > 0 {
                    let dropped = skip.min(count);
                    skip -= dropped;
                    solid_offset += dropped;
                    count -= dropped;
                    if count == 0 {
                        continue;
                    }
                }
                match kind {
                    Kind::Solid if layer.unclipped => {
                        let solids = &quads.solids[solid_offset..solid_offset + count];
                        let mut start = 0;

                        // Quads with a shadow or a dash keep the full shader, in order, but for
                        // the shadows that are kept.
                        let mask = |index: usize| {
                            let at = layer.kept.binary_search_by_key(&index, |kept| kept.0);
                            shared.shadows.bind_group(&layer.kept[at.ok()?].1)
                        };
                        for piece in solids.chunk_by(|a, b| {
                            !a.has_effects() && !b.has_effects()
                                || layer.kept.is_empty() && a.has_effects() == b.has_effects()
                        }) {
                            let offset = solid_offset + start;
                            if let Some(mask) = mask(offset)
                                && let Some(shadow) = pipeline.solid.built_shadow()
                            {
                                shadow.render(
                                    render_pass,
                                    constants,
                                    mask,
                                    &shared.solid,
                                    layer.solid + offset,
                                    &piece[0],
                                );
                            } else if piece[0].has_effects() {
                                pipeline.solid.render(
                                    render_pass,
                                    constants,
                                    &shared.solid,
                                    layer.solid + offset..layer.solid + offset + piece.len(),
                                    true,
                                );
                            } else {
                                pipeline.solid.render_split(
                                    render_pass,
                                    constants,
                                    &shared.solid,
                                    piece,
                                    layer.solid + offset,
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
                            constants,
                            &shared.solid,
                            layer.solid + solid_offset..(layer.solid + solid_offset + count),
                            quads.effects,
                        );

                        solid_offset += count;
                    }
                    Kind::Gradient => {
                        if let Some(instances) = &shared.gradient
                            && let Some(pipeline) = pipeline.gradient()
                        {
                            let gradients =
                                &quads.gradients[gradient_offset..gradient_offset + count];
                            let fades = |gradient: &Gradient| layer.unclipped && gradient.is_fade();
                            let mut start = layer.gradient + gradient_offset;

                            for piece in gradients.chunk_by(|a, b| fades(a) == fades(b)) {
                                let range = start..start + piece.len();
                                start = range.end;

                                #[cfg(not(target_arch = "wasm32"))]
                                if fades(&piece[0]) {
                                    pipeline.render_fades(render_pass, constants, instances, range);
                                    continue;
                                }
                                pipeline.render(render_pass, constants, instances, range);
                            }
                        }

                        gradient_offset += count;
                    }
                    Kind::CssGradient => {
                        if let Some(pipeline) = pipeline.css_gradient()
                            && let Some(gradients) = &shared.gradient
                        {
                            pipeline.render(
                                render_pass,
                                constants,
                                gradients,
                                layer.gradient + gradient_offset
                                    ..(layer.gradient + gradient_offset + count),
                            );
                        }
                        gradient_offset += count;
                    }
                    Kind::Panel => {
                        if let Some(pipeline) = pipeline.panel()
                            && let Some(Some(panels)) = shared.panel.get()
                        {
                            pipeline.render(
                                render_pass,
                                constants,
                                panels,
                                layer.panel + panel_offset..(layer.panel + panel_offset + count),
                            );
                        }
                        panel_offset += count;
                    }
                }
            }
        }
    }

    /// The bytes its buffers take on the GPU.
    #[cfg(test)]
    pub fn bytes(&self) -> u64 {
        self.shared.as_ref().map_or(0, |shared| {
            let panel = shared.panel.get().and_then(Option::as_ref);
            shared.constants.buffer.size()
                + shared.solid.bytes()
                + shared.shadows.bytes()
                + shared
                    .gradient
                    .as_ref()
                    .map_or(0, gradient::Instances::bytes)
                + panel.map_or(0, panel::Instances::bytes)
        })
    }

    /// Frees the shadows it keeps.
    pub fn release_memory(&mut self) {
        if let Some(shared) = &mut self.shared {
            shared.shadows = Shadows::default();
        }
    }

    pub fn trim(&mut self) {
        self.layers.clear();
        if let Some(shared) = &mut self.shared {
            shared.constants.bytes.clear();
            shared.solid.clear();
            shared.shadows.trim();
            if let Some(gradient) = &mut shared.gradient {
                gradient.clear();
            }
            if let Some(Some(panel)) = shared.panel.get_mut() {
                panel.clear();
            }
        }
    }
}

impl Pipeline {
    /// The quad pipeline, with the lazy ones `ahead` names already built, all at once on
    /// Android.
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        shell: Shell,
        ahead: &[String],
    ) -> Pipeline {
        let constant_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("iced_wgpu::quad uniforms layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                // The fragment stage now reads `globals` too (rounded-clip SDF).
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(
                        mem::size_of::<Uniforms>() as wgpu::BufferAddress
                    ),
                },
                count: None,
            }],
        });

        let named = |name: &str| ahead.iter().any(|ahead| ahead == name);
        let full = named(crate::pipeline_cache::QUAD_FULL);
        let (solid, gradient) = crate::engine::both(
            || solid::Pipeline::new(device, format, &constant_layout, shell, full),
            || {
                named(crate::pipeline_cache::QUAD_GRADIENT).then(|| {
                    crate::debug::trace::with("quad gradient pipeline", || {
                        gradient::Pipeline::plain(device, format, &constant_layout)
                    })
                })
            },
        );

        Self {
            solid,
            gradient: Arc::new(
                gradient
                    .map(|gradient| OnceLock::from(Some(gradient)))
                    .unwrap_or_default(),
            ),
            css_gradient: css::Only::default(),
            panel: css::Only::default(),
            constant_layout,
            device: device.clone(),
            format,
        }
    }

    pub(crate) fn gradient(&self) -> Option<&gradient::Pipeline> {
        crate::pipeline_cache::used(crate::pipeline_cache::QUAD_GRADIENT);
        self.gradient
            .get_or_init(|| {
                let name = "quad gradient pipeline";
                let pipeline = crate::debug::trace::with(name, || {
                    crate::engine::refusable(&self.device, name, || {
                        gradient::Pipeline::plain(&self.device, self.format, &self.constant_layout)
                    })
                });
                crate::pipeline_cache::built(&self.device);
                pipeline
            })
            .as_ref()
    }

    pub(crate) fn shadow(&self) -> Option<&shadow::Pipeline> {
        self.solid.shadow()
    }

    pub(crate) fn css_gradient(&self) -> Option<&gradient::Pipeline> {
        let pipeline = self.css_gradient.get()?;
        crate::pipeline_cache::used(crate::pipeline_cache::QUAD_GRADIENT_CSS);
        pipeline
            .get_or_init(|| {
                let name = "quad CSS gradient pipeline";
                let pipeline = crate::debug::trace::with(name, || {
                    crate::engine::refusable(&self.device, name, || {
                        gradient::Pipeline::new(
                            &self.device,
                            self.format,
                            &self.constant_layout,
                            crate::shader::QUAD_GRADIENT_CSS,
                        )
                    })
                });
                crate::pipeline_cache::built(&self.device);
                pipeline
            })
            .as_ref()
    }

    pub(crate) fn panel(&self) -> Option<&panel::Pipeline> {
        self.panel
            .get()?
            .get_or_init(|| {
                crate::engine::refusable(&self.device, "quad panel pipeline", || {
                    panel::Pipeline::new(&self.device, self.format, &self.constant_layout)
                })
            })
            .as_ref()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn full(&self) -> Option<&wgpu::RenderPipeline> {
        self.solid.full()
    }
}

/// Where the quads of a layer are in the buffers all layers share.
#[derive(Debug)]
struct Layer {
    /// Where its constants are, in bytes.
    constants: u32,
    /// The scale factor of the quads, in physical pixels per logical one.
    scale: f32,
    /// Whether the layer has no rounded clip, so its quads can draw split.
    unclipped: bool,
    solid: usize,
    /// Its solid quads whose shadow is kept, by their place among them.
    kept: Vec<(usize, Shape)>,
    gradient: usize,
    panel: usize,
}

/// The constants of every layer, one after the other.
#[derive(Debug)]
struct Constants {
    buffer: Buffer<u8>,
    bind_group: wgpu::BindGroup,
    layout: wgpu::BindGroupLayout,
    /// The bytes from the constants of one layer to those of the next.
    step: usize,
    bytes: Vec<u8>,
}

impl Constants {
    fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout) -> Self {
        let step = mem::size_of::<Uniforms>()
            .next_multiple_of(device.limits().min_uniform_buffer_offset_alignment as usize);
        let buffer = Buffer::new(
            device,
            "iced_wgpu::quad uniforms buffer",
            step,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        Self {
            bind_group: Self::bind(device, layout, &buffer),
            buffer,
            layout: layout.clone(),
            step,
            bytes: Vec::new(),
        }
    }

    fn bind(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        buffer: &Buffer<u8>,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("iced_wgpu::quad uniforms bind group"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buffer.raw,
                    offset: 0,
                    size: wgpu::BufferSize::new(mem::size_of::<Uniforms>() as u64),
                }),
            }],
        })
    }

    /// Adds the constants of a layer, unless they are those of the last one. Returns where
    /// they are.
    fn push(&mut self, uniforms: &Uniforms) -> u32 {
        let new = bytemuck::bytes_of(uniforms);
        let last = self.bytes.len().checked_sub(self.step);
        if let Some(last) = last
            && &self.bytes[last..last + new.len()] == new
        {
            return last as u32;
        }
        let at = self.bytes.len();
        self.bytes.extend_from_slice(new);
        self.bytes.resize(at + self.step, 0);
        at as u32
    }

    fn upload(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
    ) {
        if self.buffer.hold(device, self.bytes.len().max(self.step)) {
            self.bind_group = Self::bind(device, &self.layout, &self.buffer);
        }
        if !self.bytes.is_empty() {
            let _ = self.buffer.write(encoder, belt, 0, &self.bytes);
        }
    }
}

/// What every layer draws from.
#[derive(Debug)]
struct Shared {
    constants: Constants,
    solid: solid::Instances,
    gradient: Option<gradient::Instances>,
    panel: css::Only<Option<panel::Instances>>,
    shadows: Shadows,
}

/// What a [`Batch`] draws, for folding a group's opacity into it.
#[cfg(feature = "css")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lone {
    /// Nothing.
    None,
    /// One solid or gradient quad without a border.
    Borderless,
    /// More, or a quad with a border, or a panel.
    Other,
}

/// Where a quad can draw: its bounds, its shadow, and a pixel around them that
/// antialiasing and snapping can reach.
fn area(quad: &Quad) -> Rectangle {
    let at = Rectangle::new(quad.position.into(), quad.size.into());
    let at = if quad.shadow_color.components()[3] > 0.0 && quad.shadow_inset == 0 {
        let reach = 1.5 * quad.shadow_blur_radius.max(0.0) + quad.shadow_spread_radius.max(0.0);
        at.union(&Rectangle {
            x: at.x + quad.shadow_offset[0] - reach,
            y: at.y + quad.shadow_offset[1] - reach,
            width: at.width + 2.0 * reach,
            height: at.height + 2.0 * reach,
        })
    } else {
        at
    };
    at.expand(1.0)
}

/// A quad of a [`Batch`].
#[derive(Clone, Copy)]
enum Drawn<'a> {
    Solid(&'a Solid),
    Gradient(Kind, &'a Gradient),
    Panel(&'a (Panel, bool)),
}

impl Drawn<'_> {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Solid(a), Self::Solid(b)) => bytemuck::bytes_of(*a) == bytemuck::bytes_of(*b),
            (Self::Gradient(kind_a, a), Self::Gradient(kind_b, b)) => {
                kind_a == kind_b
                    && a.gradient == b.gradient
                    && bytemuck::bytes_of(&a.quad) == bytemuck::bytes_of(&b.quad)
            }
            (Self::Panel(a), Self::Panel(b)) => a == b,
            _ => false,
        }
    }

    fn area(&self) -> Rectangle {
        match self {
            Self::Solid(solid) => area(&solid.quad),
            Self::Gradient(_, gradient) => area(&gradient.settled().quad),
            Self::Panel((panel, _)) => panel.bounds.expand(1.0),
        }
    }
}

/// A group of [`Quad`]s rendered together.
#[derive(Default, Debug, Clone)]
pub struct Batch {
    /// The solid quads of the [`Layer`].
    solids: Vec<Solid>,

    /// The gradient quads of the [`Layer`].
    gradients: Vec<Gradient>,

    /// The panels of the [`Layer`], each with whether it lands on whole
    /// pixels.
    panels: css::Only<Vec<(Panel, bool)>>,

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
    /// Its solids and gradients, panels counted as solids.
    pub fn counts(&self) -> (usize, usize) {
        (self.solids.len() + self.panel_count(), self.gradients.len())
    }

    fn panel_count(&self) -> usize {
        self.panels.get().map_or(0, Vec::len)
    }

    pub fn scale_opacity(&mut self, opacity: f32) {
        for solid in &mut self.solids {
            solid.color = solid.color.scale_alpha(opacity);
            solid.quad.border_color = solid.quad.border_color.scale_alpha(opacity);
        }
        for gradient in &mut self.gradients {
            gradient.gradient.scale_alpha(opacity);
            gradient.quad.border_color = gradient.quad.border_color.scale_alpha(opacity);
        }
        for (panel, _) in self.panels.get_mut().into_iter().flatten() {
            panel.color.a *= opacity;
            for side in &mut panel.sides {
                side.color.a *= opacity;
            }
        }
    }

    /// Moves every quad by whole pixels, each `pixel` long.
    #[cfg(feature = "css")]
    pub fn shift(&mut self, pixels: crate::core::Vector, pixel: f32) {
        let by = pixels * pixel;
        let moved = |quad: &mut Quad| {
            quad.position[0] += by.x;
            quad.position[1] += by.y;
        };
        for solid in &mut self.solids {
            moved(&mut solid.quad);
        }
        for gradient in &mut self.gradients {
            gradient.gradient.shift([pixels.x, pixels.y], pixel);
        }
        for (panel, _) in self.panels.get_mut().into_iter().flatten() {
            *panel = *panel * Transformation::translate(by.x, by.y);
        }
    }

    /// Whether every quad can be drawn through a map with perspective: none
    /// has a shadow, which reaches past it.
    pub fn projectable(&self) -> bool {
        let shadowless = |quad: &Quad| quad.shadow_color.components()[3] <= 0.0;
        self.solids.iter().all(|solid| shadowless(&solid.quad))
            && self
                .gradients
                .iter()
                .all(|gradient| shadowless(&gradient.quad))
    }

    /// Whether the batch holds no quad, one solid or gradient quad without a
    /// border, or anything else.
    #[cfg(feature = "css")]
    pub fn lone(&self) -> Lone {
        let panels = self.panels.get().map_or(0, Vec::len);
        let quad = match (self.solids.as_slice(), self.gradients.as_slice()) {
            _ if panels > 0 => return Lone::Other,
            ([], []) => return Lone::None,
            ([solid], []) => &solid.quad,
            ([], [gradient]) => &gradient.quad,
            _ => return Lone::Other,
        };
        if quad.border_widths.iter().all(|width| *width == 0.0) {
            Lone::Borderless
        } else {
            Lone::Other
        }
    }

    /// Returns true if there are no quads of any type in [`Quads`].
    /// Around everything the quads draw, their shadows too.
    #[cfg(feature = "css")]
    pub fn bounds(&self) -> Option<Rectangle> {
        let bounds = |quad: &Quad, shadow: bool| {
            let at = Rectangle::new(quad.position.into(), quad.size.into());
            if !shadow || quad.shadow_inset != 0 {
                return at;
            }
            let reach = 1.5 * quad.shadow_blur_radius.max(0.0) + quad.shadow_spread_radius.max(0.0);
            at.union(&Rectangle {
                x: at.x + quad.shadow_offset[0] - reach,
                y: at.y + quad.shadow_offset[1] - reach,
                width: at.width + 2.0 * reach,
                height: at.height + 2.0 * reach,
            })
        };
        self.solids
            .iter()
            .map(|solid| bounds(&solid.quad, solid.quad.shadow_color.components()[3] > 0.0))
            .chain(self.gradients.iter().map(|gradient| {
                let quad = gradient.settled().quad;
                bounds(&quad, quad.shadow_color.components()[3] > 0.0)
            }))
            .chain(
                self.panels
                    .get()
                    .into_iter()
                    .flatten()
                    .map(|(panel, _)| panel.bounds),
            )
            .reduce(|a, b| a.union(&b))
    }

    /// How many leading solids a frame can leave out because the last of them covers
    /// `target` (physical pixels) with an opaque plain color, and that color: clearing to it
    /// draws the same pixels without shading them.
    pub fn ground(&self, scale: f32, target: Rectangle) -> Option<(usize, color::Packed)> {
        let &(Kind::Solid, count) = self.order.first()? else {
            return None;
        };

        let last = self.solids[..count]
            .iter()
            .rposition(|solid| solid.covers(scale, target))?;

        Some((last + 1, self.solids[last].color))
    }

    /// Draws the [`ground`](Self::ground) of `target` in the color a clear to it leaves.
    pub fn store_ground(&mut self, scale: f32, target: Rectangle) {
        if let Some((count, color)) = self.ground(scale, target) {
            self.solids[count - 1].color = crate::stored(color);
        }
    }

    /// Puts a solid of `color` over `bounds` under all the quads: inside it, drawing the
    /// batch then draws what clearing to an opaque `color` and drawing the batch would.
    pub fn underlay(&mut self, color: Color, bounds: Rectangle) {
        let mut quad = Quad::zeroed();
        quad.position = [bounds.x, bounds.y];
        quad.size = [bounds.width, bounds.height];
        self.solids.insert(
            0,
            Solid {
                color: crate::stored(color::pack(color)),
                quad,
            },
        );
        match self.order.first_mut() {
            Some((Kind::Solid, count)) => *count += 1,
            _ => self.order.insert(0, (Kind::Solid, 1)),
        }
    }

    /// Adds where the quads that differ between `previous` and `current` draw, in the
    /// layer's lengths, to `damage`.
    pub fn damage(previous: &Self, current: &Self, damage: &mut Vec<Rectangle>) {
        crate::graphics::damage::changes(
            &previous.drawn().collect::<Vec<_>>(),
            &current.drawn().collect::<Vec<_>>(),
            Drawn::same,
            |drawn| damage.push(drawn.area()),
        );
    }

    /// Each quad, in the order they are drawn.
    fn drawn(&self) -> impl Iterator<Item = Drawn<'_>> {
        let mut solids = self.solids.iter();
        let mut gradients = self.gradients.iter();
        let mut panels = self.panels.get().into_iter().flatten();

        self.order
            .iter()
            .flat_map(|&(kind, count)| std::iter::repeat_n(kind, count))
            .filter_map(move |kind| match kind {
                Kind::Solid => solids.next().map(Drawn::Solid),
                Kind::Gradient | Kind::CssGradient => gradients
                    .next()
                    .map(|gradient| Drawn::Gradient(kind, gradient)),
                Kind::Panel => panels.next().map(Drawn::Panel),
            })
    }

    /// Where each quad can draw, in the layer's lengths.
    pub fn areas(&self) -> impl Iterator<Item = Rectangle> + '_ {
        self.solids
            .iter()
            .map(|solid| area(&solid.quad))
            .chain(
                self.gradients
                    .iter()
                    .map(|gradient| area(&gradient.settled().quad)),
            )
            .chain(
                self.panels
                    .get()
                    .into_iter()
                    .flatten()
                    .map(|(panel, _)| panel.bounds.expand(1.0)),
            )
    }

    /// Its gradients.
    #[cfg(feature = "css")]
    pub fn gradients(&self) -> &[Gradient] {
        &self.gradients
    }

    pub fn is_empty(&self) -> bool {
        self.solids.is_empty()
            && self.gradients.is_empty()
            && self.panels.get().is_none_or(Vec::is_empty)
    }

    /// How many quads the [`Layer`] holds.
    pub fn len(&self) -> usize {
        self.order.iter().map(|(_, count)| count).sum()
    }

    /// Whether [`Self::scale_opacity`] fades all the quads draw: it leaves a shadow as it
    /// is, a faded fill shows through a faded border, and a panel's sides overlap.
    pub fn fades(&self) -> bool {
        let fades = |quad: &Quad, filled: bool| {
            let bordered = quad.border_widths.iter().any(|width| *width > 0.0)
                && quad.border_color.components()[3] > 0.0;

            !(bordered && filled) && quad.shadow_color.components()[3] <= 0.0
        };
        self.solids
            .iter()
            .all(|solid| fades(&solid.quad, solid.color.components()[3] > 0.0))
            && self
                .gradients
                .iter()
                .all(|gradient| fades(&gradient.quad, true))
            && self.panels.get().is_none_or(Vec::is_empty)
    }

    /// The box the quads draw in, in the coordinates of their positions, or None when a
    /// shadow or a panel may draw outside their boxes.
    pub fn boxes(&self) -> Option<Rectangle> {
        let boxed = |quad: &Quad| {
            (quad.shadow_color.components()[3] <= 0.0)
                .then(|| Rectangle::new(quad.position.into(), quad.size.into()))
        };

        if self.panels.get().is_some_and(|panels| !panels.is_empty()) {
            return None;
        }

        self.solids
            .iter()
            .map(|solid| boxed(&solid.quad))
            .chain(
                self.gradients
                    .iter()
                    .map(|gradient| boxed(&gradient.settled().quad)),
            )
            .reduce(|all, quad| Some(all?.union(&quad?)))
            .flatten()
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
                self.gradients.push(Gradient::new(gradient, quad));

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
    pub fn add_panel(&mut self, panel: renderer::Panel, snap: bool) {
        if let Some(panels) = self.panels.get_mut() {
            panels.push((panel, snap));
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
        blend: Some(crate::blend::OVER),
        write_mask: wgpu::ColorWrites::ALL,
    })]
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
struct Uniforms {
    transform: [f32; 16],
    scale: f32,
    // How much a `Warp`'s layout stretches its lengths, one otherwise.
    layout: f32,
    // The opacity a `Warp` folds into every draw, one otherwise.
    opacity: f32,
    // Padding so the `vec4`-aligned clip fields below land on a 16-byte
    // boundary (matching `Globals` in the WGSL).
    _padding: f32,
    // Rounded clip region (physical px): `[x, y, w, h]` and per-corner radii.
    clip_bounds: [f32; 4],
    clip_radius: [f32; 4],
    // A `Warp`'s maps, as the columns of a `mat3x3`, and its clips.
    forward: [[f32; 4]; 3],
    back: [[f32; 4]; 3],
    clip_count: u32,
    _clip_padding: [u32; 3],
    clips: [[f32; 20]; WARP_CLIPS],
}

/// A map as the columns of a `mat3x3`.
fn columns(map: &Homography) -> [[f32; 4]; 3] {
    let m = &map.0;
    std::array::from_fn(|column| [m[column], m[3 + column], m[6 + column], 0.0])
}

const IDENTITY: Homography = Homography([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);

impl Uniforms {
    fn new(
        transformation: Transformation,
        scale: f32,
        clip: Clip,
        warp: Option<&Warp>,
    ) -> Uniforms {
        let forward = warp.map_or(IDENTITY, Warp::forward);
        let back = warp.map_or(IDENTITY, |warp| {
            warp.forward().inverse().unwrap_or(IDENTITY)
        });
        let mut clips = [[0.0; 20]; WARP_CLIPS];
        let mut clip_count = 0;
        for (slot, clip) in clips
            .iter_mut()
            .zip(warp.iter().flat_map(|warp| warp.clips()))
        {
            let [a, b, c] = columns(&clip.back);
            slot[..4].copy_from_slice(&a);
            slot[4..8].copy_from_slice(&b);
            slot[8..12].copy_from_slice(&c);
            slot[12..16].copy_from_slice(&clip.bounds);
            slot[16..].copy_from_slice(&clip.radius);
            clip_count += 1;
        }
        Self {
            transform: *transformation.as_ref(),
            scale,
            layout: warp.map_or(1.0, Warp::stretch),
            opacity: warp.map_or(1.0, Warp::opacity),
            _padding: 0.0,
            clip_bounds: clip.bounds,
            clip_radius: clip.radius,
            forward: columns(&forward),
            back: columns(&back),
            clip_count,
            _clip_padding: [0; 3],
            clips,
        }
    }
}

impl Default for Uniforms {
    fn default() -> Self {
        Self {
            transform: *Transformation::IDENTITY.as_ref(),
            scale: 1.0,
            layout: 1.0,
            opacity: 1.0,
            _padding: 0.0,
            clip_bounds: Clip::NONE.bounds,
            clip_radius: Clip::NONE.radius,
            forward: columns(&IDENTITY),
            back: columns(&IDENTITY),
            clip_count: 0,
            _clip_padding: [0; 3],
            clips: [[0.0; 20]; WARP_CLIPS],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rectangle = Rectangle {
        x: 0.0,
        y: 0.0,
        width: 360.0,
        height: 800.0,
    };

    fn solid(batch: &mut Batch, bounds: Rectangle, color: Color, change: impl FnOnce(&mut Quad)) {
        let mut quad = Quad::zeroed();
        quad.position = [bounds.x, bounds.y];
        quad.size = [bounds.width, bounds.height];
        change(&mut quad);
        batch.add(quad, &Background::Color(color));
    }

    fn ground(batch: &mut Batch) {
        solid(batch, SCREEN, Color::from_rgb(0.1, 0.1, 0.1), |_| {});
    }

    /// The window's and the chat pane's grounds, then bubbles and a translucent bar.
    fn chat() -> Batch {
        let mut batch = Batch::default();
        ground(&mut batch);
        ground(&mut batch);
        for row in 0..6 {
            let y = 60.0 + row as f32 * 110.0;
            solid(
                &mut batch,
                Rectangle::new([16.0, y].into(), [280.0, 90.0].into()),
                Color::from_rgb(0.15, 0.15, 0.15),
                |quad| {
                    quad.border_radius = [16.0; 4];
                },
            );
        }
        solid(
            &mut batch,
            Rectangle::new([0.0, 0.0].into(), [360.0, 48.0].into()),
            Color::from_rgba(0.0, 0.0, 0.0, 0.5),
            |_| {},
        );
        batch
    }

    fn area(solid: &Solid, scale: f32) -> f32 {
        solid.quad.size[0] * solid.quad.size[1] * scale * scale
    }

    #[test]
    fn a_chat_clears_to_its_grounds_and_shades_under_half_the_screen() {
        let scale = 2.0;
        let batch = chat();
        let target = SCREEN * scale;

        let (skipped, color) = batch.ground(scale, target).expect("a ground");
        assert_eq!(skipped, 2);
        assert_eq!(
            color.components(),
            color::pack(Color::from_rgb(0.1, 0.1, 0.1)).components()
        );

        let screen = target.width * target.height;
        let all: f32 = batch.solids.iter().map(|solid| area(solid, scale)).sum();
        let drawn: f32 = batch.solids[skipped..]
            .iter()
            .map(|solid| area(solid, scale))
            .sum();
        assert!(
            all / screen > 2.0,
            "the scene stacks two grounds: {}",
            all / screen
        );
        assert!(
            drawn / screen < 0.6,
            "shaded {} of the screen",
            drawn / screen
        );
    }

    #[test]
    fn only_a_plain_opaque_quad_over_the_whole_target_is_a_ground() {
        let target = SCREEN;
        let cases: [(&str, Box<dyn Fn(&mut Batch)>); 6] = [
            (
                "translucent",
                Box::new(|b| solid(b, SCREEN, Color::from_rgba(0.1, 0.1, 0.1, 0.9), |_| {})),
            ),
            (
                "rounded",
                Box::new(|b| solid(b, SCREEN, Color::BLACK, |q| q.border_radius = [4.0; 4])),
            ),
            (
                "bordered",
                Box::new(|b| {
                    solid(b, SCREEN, Color::BLACK, |q| {
                        q.border_widths = [1.0; 4];
                        q.border_color = color::pack(Color::WHITE);
                    });
                }),
            ),
            (
                "shadowed",
                Box::new(|b| {
                    solid(b, SCREEN, Color::BLACK, |q| {
                        q.shadow_color = color::pack(Color::BLACK);
                        q.shadow_blur_radius = 4.0;
                    });
                }),
            ),
            (
                "short",
                Box::new(|b| {
                    solid(
                        b,
                        Rectangle {
                            height: 799.0,
                            ..SCREEN
                        },
                        Color::BLACK,
                        |_| {},
                    );
                }),
            ),
            (
                "moved",
                Box::new(|b| solid(b, Rectangle { x: 0.5, ..SCREEN }, Color::BLACK, |_| {})),
            ),
        ];

        for (name, add) in cases {
            let mut batch = Batch::default();
            add(&mut batch);
            assert!(batch.ground(1.0, target).is_none(), "{name}");
        }
    }

    #[test]
    fn a_snapped_edge_on_a_half_pixel_rounds_as_the_shader_does() {
        // The shader snaps an edge to round(edge + 0.001), and WGSL rounds a half to even.
        let landing_on = |half: f32| {
            (-8..=8)
                .map(|step| f32::from_bits((half - 0.001).to_bits().wrapping_add_signed(step)))
                .find(|edge| edge + 0.001 == half)
                .expect("an edge that lands on the half")
        };
        let cases = [
            // 2.5 rounds to 2: the third column is left unpainted.
            (2.5, 3.0, false),
            // 3.5 rounds to 4: the fourth column is painted.
            (3.5, 4.0, true),
        ];

        for (half, width, covers) in cases {
            let mut batch = Batch::default();
            let size = Rectangle::new([0.0, 0.0].into(), [landing_on(half), 4.0].into());
            solid(&mut batch, size, Color::BLACK, |quad| quad.snap = 1);
            let target = Rectangle::new([0.0, 0.0].into(), [width, 4.0].into());

            assert_eq!(batch.ground(1.0, target).is_some(), covers, "{half}");
        }
    }

    #[test]
    fn a_ground_after_other_kinds_is_drawn() {
        let mut batch = Batch::default();
        let gradient = crate::core::gradient::Linear::new(0.0)
            .add_stop(0.0, Color::BLACK)
            .add_stop(1.0, Color::WHITE);
        batch.add(Quad::zeroed(), &Background::Gradient(gradient.into()));
        ground(&mut batch);
        assert!(batch.ground(1.0, SCREEN).is_none());
    }

    #[test]
    fn the_last_covering_quad_of_the_leading_run_is_the_ground() {
        let mut batch = Batch::default();
        ground(&mut batch);
        solid(&mut batch, SCREEN, Color::from_rgb(0.3, 0.2, 0.1), |_| {});
        solid(
            &mut batch,
            Rectangle::new([10.0, 10.0].into(), [20.0, 20.0].into()),
            Color::WHITE,
            |_| {},
        );
        let (skipped, color) = batch.ground(1.0, SCREEN).expect("a ground");
        assert_eq!(skipped, 2);
        assert_eq!(
            color.components(),
            color::pack(Color::from_rgb(0.3, 0.2, 0.1)).components()
        );
    }

    /// What the strips of a fade cannot draw stays with the general shader.
    #[test]
    fn only_a_straight_gradient_on_a_plain_box_is_a_fade() {
        use crate::core::gradient::{Gradient, Linear, Radial};
        use crate::core::renderer::Quad;
        use crate::core::{Border, Point, Radians, Shadow, Size, Vector};
        use std::f32::consts::{FRAC_PI_2, PI};

        let plain = Quad {
            bounds: Rectangle::new(Point::new(10.0, 20.0), Size::new(300.0, 100.0)),
            ..Quad::default()
        };
        let linear = |angle: f32| {
            Linear::new(Radians(angle))
                .add_stop(0.2, Color::BLACK)
                .add_stop(1.0, Color::TRANSPARENT)
        };
        let is_fade = |quad: Quad, gradient: Gradient| {
            let mut layer = crate::layer::Layer::default();
            layer.draw_quad(
                quad,
                Background::Gradient(gradient),
                Transformation::IDENTITY,
                css::Only::default(),
            );
            layer.quads.gradients[0].is_fade()
        };

        for angle in [0.0, FRAC_PI_2, PI, -FRAC_PI_2, 2.0 * PI] {
            assert!(is_fade(plain, linear(angle).into()), "at {angle}");
        }
        assert!(!is_fade(plain, linear(0.3).into()), "slanted");
        let round = Radial::new(Point::new(0.5, 0.5), 0.5).add_stop(0.0, Color::WHITE);
        assert!(!is_fade(plain, round.into()), "round");

        let rounded = Quad {
            border: Border::default().rounded(4.0),
            ..plain
        };
        let bordered = Quad {
            border: Border::default().width(1.0).color(Color::WHITE),
            ..plain
        };
        let shaded = Quad {
            shadow: Shadow::new(Color::BLACK, Vector::ZERO, 8.0),
            ..plain
        };
        let border_only = Quad {
            border_only: true,
            ..plain
        };
        for quad in [rounded, bordered, shaded, border_only] {
            assert!(!is_fade(quad, linear(PI).into()), "{quad:?}");
        }
    }
}
