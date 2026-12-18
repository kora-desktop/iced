//! Backdrop blur rendering support.
//!
//! This module provides the ability to blur content behind a widget,
//! similar to CSS backdrop-filter: blur().
//!
//! The implementation uses a two-pass Gaussian blur (horizontal + vertical)
//! for efficient O(n) blur instead of O(n²).

use crate::core::{Point, Rectangle, Size};
use crate::graphics::Viewport;
use wgpu::util::DeviceExt;

/// Configuration for a backdrop blur effect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackdropBlur {
    /// The bounds where the blur applies
    pub bounds: Rectangle,
    /// Blur radius in logical pixels
    pub radius: f32,
    /// Border radius [top_left, top_right, bottom_right, bottom_left] in logical pixels
    pub border_radius: [f32; 4],
    /// Fade direction, matching the gradient-fade renderer (0–5).
    pub fade_direction: u8,
    /// Fade stops as fractions (0.0–1.0) of the relevant dimension.
    /// Equal or reversed stops disable the fade.
    pub fade_start: f32,
    pub fade_end: f32,
    /// CSS `saturate()` amount applied to the blurred backdrop.
    /// 1.0 = unchanged (default), 0.0 = greyscale, above 1.0 = more saturated.
    /// Negative amounts are not legal in CSS and are clamped to 0.
    pub saturation: f32,
    /// Strength of the whole filter, 0.0–1.0.
    ///
    /// Scaled by any `with_opacity` group around the region, so it fades its
    /// backdrop blur along with everything else instead of popping in at full
    /// strength. 1.0 = full (default).
    pub alpha: f32,
    /// Whether the region's edges land on whole device pixels, as a snapped quad's do.
    pub snap: bool,
}

/// A backdrop blur region with layer indices for tracking which layers to render.
#[derive(Debug, Clone, PartialEq)]
pub struct BlurRegion {
    /// The blur configuration
    pub blur: BackdropBlur,
    /// The starting layer index (content BEFORE this is what gets blurred)
    pub layer_index: usize,
}

impl BackdropBlur {
    /// Creates a new backdrop blur with the given bounds and radius.
    pub fn new(bounds: Rectangle, radius: f32) -> Self {
        Self {
            bounds,
            radius: radius.max(0.0),
            border_radius: [0.0; 4],
            fade_direction: 0,
            fade_start: 1.0,
            fade_end: 1.0,
            saturation: 1.0,
            alpha: 1.0,
            snap: false,
        }
    }

    /// Creates a new backdrop blur with the given bounds, radius, and border radius.
    pub fn with_border_radius(
        bounds: Rectangle,
        radius: f32,
        border_radius: [f32; 4],
        fade_start: f32,
        saturation: f32,
    ) -> Self {
        Self::with_border_radius_and_fade(
            bounds,
            radius,
            border_radius,
            0,
            fade_start,
            1.0,
            saturation,
        )
    }

    /// Creates a backdrop blur with border radii and a directional fade.
    pub fn with_border_radius_and_fade(
        bounds: Rectangle,
        radius: f32,
        border_radius: [f32; 4],
        fade_direction: u8,
        fade_start: f32,
        fade_end: f32,
        saturation: f32,
    ) -> Self {
        Self {
            bounds,
            radius: radius.max(0.0),
            border_radius,
            fade_direction: fade_direction.min(5),
            fade_start: fade_start.clamp(0.0, 1.0),
            fade_end: fade_end.clamp(0.0, 1.0),
            saturation: saturation.max(0.0),
            alpha: 1.0,
            snap: false,
        }
    }

    /// Puts the region's edges on whole device pixels — see [`Self::snap`].
    #[must_use]
    pub fn snapped(mut self, snap: bool) -> Self {
        self.snap = snap;
        self
    }

    /// The region in device pixels at `scale_factor`.
    pub fn physical_bounds(&self, scale_factor: f32) -> Rectangle {
        let bounds = self.bounds * scale_factor;

        if self.snap {
            crate::graphics::snap_to_pixels(bounds)
        } else {
            bounds
        }
    }

    /// Scales the strength of the whole filter — see [`Self::alpha`].
    #[must_use]
    pub fn with_alpha(mut self, alpha: f32) -> Self {
        self.alpha = alpha.clamp(0.0, 1.0);
        self
    }
}

/// Uniform data for the blur shader. Every position is in pixels.
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Zeroable, bytemuck::Pod)]
#[repr(C)]
struct BlurUniforms {
    /// The rectangle drawn, in pixels of the target.
    quad_bounds: [f32; 4],
    /// The rectangle the corners and fades are measured on, in pixels of the target.
    clip_bounds: [f32; 4],
    /// params.x = blur radius in pixels of the source (0 copies, below 0 erases)
    /// params.y = direction (0 = horizontal, 1 = vertical)
    /// params.zw = the target's size in pixels
    params: [f32; 4],
    /// Border radius [top_left, top_right, bottom_right, bottom_left] in pixels
    border_radius: [f32; 4],
    /// fade_params.x = fade_start (0.0–1.0 fraction of the relevant dimension)
    /// fade_params.y = 1.0 on the restore pass (emit the complementary weight)
    /// fade_params.z = region alpha (1.0 = full strength). Must be 1.0 on any
    ///                 pass that is not part of the erase/restore/blur crossfade,
    ///                 or that pass renders nothing.
    /// fade_params.w = fade_end
    fade_params: [f32; 4],
    /// filter_params.x = CSS `saturate()` amount (1.0 = identity)
    /// filter_params.y = 1.0 when the render target format is `*Srgb`
    /// filter_params.z = fade direction, matching the gradient-fade renderer (0–5)
    /// filter_params.w = reserved
    ///
    /// Whole `vec4`s throughout: WGSL rounds a uniform struct up to a 16-byte multiple, and
    /// `min_binding_size` below is derived from the Rust size, so a mismatch is a wgpu
    /// validation panic on the first blurred frame rather than anything the compiler catches.
    filter_params: [f32; 4],
    /// The source pixel a target pixel reads: `xy * position + zw`.
    source: [f32; 4],
    /// The source's texel centres it may read: left, top, right, bottom.
    source_clamp: [f32; 4],
}

/// Whether a region needs the restore pass.
///
/// The erase pass always clears the whole region, and only the final pass puts
/// anything back. Any time that final pass writes at less than full weight —
/// a directional fade, a partial alpha, or both — the difference has to be made up
/// by additively restoring the original scene, or the region is a hole.
fn restores(fade_start: f32, fade_end: f32, alpha: f32) -> bool {
    fade_start < fade_end || alpha < 1.0
}

/// Resolves token-style radii such as `9999px` to a valid radius for the
/// rendered rectangle. Without this, the rounded-rectangle SDF is empty when
/// a pill radius is larger than half the rectangle's height.
fn clamp_border_radii(border_radius: [f32; 4], bounds_width: f32, bounds_height: f32) -> [f32; 4] {
    let maximum = (bounds_width.min(bounds_height) * 0.5).max(0.0);
    border_radius.map(|radius| radius.max(0.0).min(maximum))
}

/// A blur this many device pixels wide, or wider, is blurred on a halved backdrop.
const LEVEL_SIGMA: f32 = 8.0;

/// The most times a backdrop is halved.
const MAX_LEVELS: usize = 4;

/// How many times the backdrop of a blur of `sigma` device pixels is halved before it is
/// blurred: until halving again would leave less than [`LEVEL_SIGMA`].
///
/// A blur's cost grows with its radius and area, and a phone GPU spent ~100 ms a frame on one
/// toast at full resolution. Halving is what browsers do; the box passes then still span
/// enough texels to stay smooth when the result is scaled back up.
pub(crate) fn levels(sigma: f32) -> usize {
    let mut levels = 0;
    while levels < MAX_LEVELS && sigma / (2u32 << levels) as f32 >= LEVEL_SIGMA {
        levels += 1;
    }
    levels
}

/// Which blurs are drawn on a halved backdrop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Halving {
    /// None: each is blurred at full resolution.
    Never,
    /// One that a single halving is enough for, and that lies inside the window. The eye cannot
    /// tell it from full resolution, which it can from the others.
    Once,
    /// Each, as often as [`levels`] says.
    Fully,
}

impl Halving {
    /// How many times the backdrop of `blur` is halved.
    pub fn levels(self, blur: &BackdropBlur, viewport: &Viewport) -> usize {
        let scale_factor = viewport.scale_factor();
        let levels = levels(blur.radius * scale_factor);
        let inside = || {
            let window = Rectangle::with_size(viewport.physical_size());
            blur.physical_bounds(scale_factor)
                .is_within(&Rectangle::<f32>::from(window).expand(1.0))
        };

        match self {
            Self::Never => 0,
            Self::Once => usize::from(levels == 1 && inside()),
            Self::Fully => levels,
        }
    }
}

/// The size of a backdrop halved `level` times.
pub(crate) fn level_size(size: Size<u32>, level: usize) -> Size<u32> {
    Size::new(
        size.width.div_ceil(1 << level).max(1),
        size.height.div_ceil(1 << level).max(1),
    )
}

/// What the blur of `blur` reads, in whole physical pixels of the window, on the grid of its
/// backdrop halved `levels` times.
pub fn reads(blur: &BackdropBlur, levels: usize, viewport: &Viewport) -> Option<Rectangle<u32>> {
    let window = Rectangle::with_size(Size::new(
        viewport.physical_width() as f32,
        viewport.physical_height() as f32,
    ));
    // A halved copy averages texels that can lie past its edge.
    let edge = (2u32 << levels) as f32;
    let reach = blur.radius * viewport.scale_factor() * 3.0 + edge;
    let read = blur
        .physical_bounds(viewport.scale_factor())
        .expand(reach)
        .intersection(&window)?
        .snap()?;

    // Each halved texel covers the same window pixels as when the whole window was halved.
    let grid = 1u32 << levels;
    let (x, y) = (read.x / grid * grid, read.y / grid * grid);
    Some(Rectangle {
        x,
        y,
        width: read.x + read.width - x,
        height: read.y + read.height - y,
    })
}

/// A texture a blur's passes use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    /// The copy of the window the blurs read.
    Scene,
    /// The backdrops of every region of a batch, side by side, at one level.
    Level(usize),
    /// A texture laid out as the last level, which the box passes ping-pong with.
    Spare,
}

/// One pass: what it draws on, what it reads, and whether it blurs or copies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Step {
    pub to: Slot,
    pub from: Slot,
    /// Whether it blurs; a copy halves.
    pub blurs: bool,
    /// 0 horizontal, 1 vertical.
    pub direction: f32,
}

/// The passes of a blur on a backdrop halved `halvings` times, in order.
///
/// At full resolution, five box passes ping-pong and the sixth is drawn into the window. Halved,
/// each level is copied from the one above, the smallest is blurred six times, and the result is
/// scaled up into the window.
pub(crate) fn steps(halvings: usize) -> Vec<Step> {
    let step = |to, from, blurs, direction| Step {
        to,
        from,
        blurs,
        direction,
    };
    if halvings == 0 {
        let (level, spare) = (Slot::Level(0), Slot::Spare);
        return vec![
            step(level, Slot::Scene, true, 0.0),
            step(spare, level, true, 1.0),
            step(level, spare, true, 0.0),
            step(spare, level, true, 1.0),
            step(level, spare, true, 0.0),
        ];
    }

    let mut steps: Vec<_> = (0..halvings)
        .map(|level| {
            let from = level.checked_sub(1).map_or(Slot::Scene, Slot::Level);
            step(Slot::Level(level), from, false, 0.0)
        })
        .collect();
    let smallest = Slot::Level(halvings - 1);
    for direction in 0..6 {
        steps.push(if direction % 2 == 0 {
            step(Slot::Spare, smallest, true, 0.0)
        } else {
            step(smallest, Slot::Spare, true, 1.0)
        });
    }
    steps
}

/// Where the backdrop of each region of a batch lies on each texture its passes draw on.
///
/// Each region has a rectangle of its own at each level, its read area halved as often, and the
/// rectangles of a level are packed in one texture. A strip is blurred on textures the size of
/// the strip, and two bars far apart do not make one as large as the window between them.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Layout {
    /// What each region reads of the window, in physical pixels.
    pub reads: Vec<Rectangle<u32>>,
    /// How many times each level halves the window, largest first.
    pub shifts: Vec<usize>,
    /// Where each region lies on each level, by level then region.
    pub places: Vec<Vec<Rectangle<u32>>>,
    /// How large each level's texture must be.
    pub sizes: Vec<Size<u32>>,
}

impl Layout {
    /// Lays out `reads` halved `halvings` times on textures no wider or taller than `most`.
    pub fn new(reads: Vec<Rectangle<u32>>, halvings: usize, most: u32) -> Option<Self> {
        let shifts: Vec<usize> = if halvings == 0 {
            vec![0]
        } else {
            (1..=halvings).collect()
        };
        let mut places = Vec::with_capacity(shifts.len());
        let mut sizes = Vec::with_capacity(shifts.len());

        for &shift in &shifts {
            // Columns of regions, one under another, a new column when one is full.
            let (mut x, mut y, mut column) = (0, 0, 0);
            let mut size = Size::new(0, 0);
            let mut level = Vec::with_capacity(reads.len());
            for read in &reads {
                let region = level_size(Size::new(read.width, read.height), shift);
                if region.width > most || region.height > most {
                    return None;
                }
                if y + region.height > most {
                    x += column;
                    y = 0;
                    column = 0;
                }
                level.push(Rectangle {
                    x,
                    y,
                    width: region.width,
                    height: region.height,
                });
                y += region.height;
                column = column.max(region.width);
                size = Size::new(size.width.max(x + column), size.height.max(y));
            }
            if size.width > most {
                return None;
            }
            places.push(level);
            sizes.push(size);
        }

        Some(Self {
            reads,
            shifts,
            places,
            sizes,
        })
    }

    fn last(&self) -> usize {
        self.shifts.len() - 1
    }

    /// Where region `index` lies on `slot`.
    pub fn place(&self, slot: Slot, index: usize) -> Rectangle<u32> {
        match slot {
            Slot::Scene => self.reads[index],
            Slot::Level(level) => self.places[level][index],
            Slot::Spare => self.places[self.last()][index],
        }
    }

    /// How many times `slot` halves the window.
    pub fn shift(&self, slot: Slot) -> usize {
        match slot {
            Slot::Scene => 0,
            Slot::Level(level) => self.shifts[level],
            Slot::Spare => self.shifts[self.last()],
        }
    }

    /// How large `slot`'s texture must be. `None` for the scene, which is the window's size.
    pub fn size(&self, slot: Slot) -> Option<Size<u32>> {
        match slot {
            Slot::Scene => None,
            Slot::Level(level) => Some(self.sizes[level]),
            Slot::Spare => Some(self.sizes[self.last()]),
        }
    }

    /// The slot that holds the finished blur.
    pub fn result(&self) -> Slot {
        Slot::Level(self.last())
    }
}

/// How a pass reads its source: `scale` source pixels per target pixel, the target pixel `to`
/// landing on the source pixel `from`, and only texels `within`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Reading {
    scale: f32,
    offset: [f32; 2],
    within: Rectangle<u32>,
}

impl Reading {
    fn new(to: (f32, f32), from: (f32, f32), scale: f32, within: Rectangle<u32>) -> Self {
        Self {
            scale,
            offset: [from.0 - to.0 * scale, from.1 - to.1 * scale],
            within,
        }
    }

    fn source(&self) -> [f32; 4] {
        [self.scale, self.scale, self.offset[0], self.offset[1]]
    }

    fn clamp(&self) -> [f32; 4] {
        let Rectangle {
            x,
            y,
            width,
            height,
        } = self.within;
        [
            x as f32 + 0.5,
            y as f32 + 0.5,
            (x + width) as f32 - 0.5,
            (y + height) as f32 - 0.5,
        ]
    }
}

fn origin(rectangle: Rectangle<u32>) -> (f32, f32) {
    (rectangle.x as f32, rectangle.y as f32)
}

fn pixels(rectangle: Rectangle<u32>) -> [f32; 4] {
    [
        rectangle.x as f32,
        rectangle.y as f32,
        rectangle.width as f32,
        rectangle.height as f32,
    ]
}

/// The look of a region, in physical pixels.
#[derive(Debug, Clone, Copy)]
struct Look {
    bounds: Rectangle,
    border_radius: [f32; 4],
    /// The blur's standard deviation.
    radius: f32,
    fade_direction: u8,
    fade_start: f32,
    fade_end: f32,
    alpha: f32,
    saturation: f32,
}

impl Look {
    fn new(blur: &BackdropBlur, scale_factor: f32) -> Self {
        let bounds = blur.physical_bounds(scale_factor);
        Self {
            bounds,
            border_radius: clamp_border_radii(
                blur.border_radius.map(|radius| radius * scale_factor),
                bounds.width,
                bounds.height,
            ),
            radius: blur.radius * scale_factor,
            fade_direction: blur.fade_direction,
            fade_start: blur.fade_start,
            fade_end: blur.fade_end,
            alpha: blur.alpha.clamp(0.0, 1.0),
            saturation: blur.saturation.max(0.0),
        }
    }
}

/// Every uniform block region `index` of `layout` uses, in order: the erase, the restore when
/// there is one, and the pass that adds the blur, all drawn into the window, then one block per
/// step of [`steps`].
///
/// Saturation rides on the block that adds the blur alone: the box passes feed each other, so an
/// amount leaking into them would compound to its sixth power, a silent, plausible-looking bug.
fn region_blocks(
    layout: &Layout,
    steps: &[Step],
    index: usize,
    look: &Look,
    window: Size<u32>,
    srgb: f32,
) -> Vec<BlurUniforms> {
    let identity = [1.0, srgb, f32::from(look.fade_direction), 0.0];
    let (width, height) = (window.width as f32, window.height as f32);
    let read = layout.reads[index];
    let window_rect = Rectangle::new(Point::ORIGIN, Size::new(width, height));
    // A pixel whose centre lies just outside is still partly covered.
    let quad = look
        .bounds
        .expand(1.0)
        .intersection(&window_rect)
        .map_or([0.0; 4], |quad| [quad.x, quad.y, quad.width, quad.height]);
    let clip = [
        look.bounds.x,
        look.bounds.y,
        look.bounds.width,
        look.bounds.height,
    ];
    let scene = Reading::new((0.0, 0.0), (0.0, 0.0), 1.0, read);

    let mut all = Vec::with_capacity(3 + steps.len());

    // Erase.
    all.push(BlurUniforms {
        quad_bounds: quad,
        clip_bounds: clip,
        params: [-1.0, 0.0, width, height],
        border_radius: look.border_radius,
        fade_params: [1.0, 0.0, 1.0, 0.0],
        filter_params: identity,
        source: scene.source(),
        source_clamp: scene.clamp(),
    });

    // Restore. It carries the unfiltered original, so it stays at identity saturation:
    // saturating it would put saturated-but-unblurred pixels in the fade and seam against the
    // scene outside.
    if restores(look.fade_start, look.fade_end, look.alpha) {
        all.push(BlurUniforms {
            params: [0.0, 0.0, width, height],
            fade_params: [look.fade_start, 1.0, look.alpha, look.fade_end],
            ..all[0]
        });
    }

    // The blur, scaled up from where the last pass left it.
    let result = layout.result();
    let place = layout.place(result, index);
    let halved = layout.shift(result);
    let scale = 1.0 / (1u32 << halved) as f32;
    let blurred = Reading::new(origin(read), origin(place), scale, place);
    let (radius, direction) = if halved == 0 {
        (look.radius, 1.0)
    } else {
        (0.0, 0.0)
    };
    all.push(BlurUniforms {
        params: [radius, direction, width, height],
        fade_params: [look.fade_start, 0.0, look.alpha, look.fade_end],
        filter_params: [look.saturation, srgb, f32::from(look.fade_direction), 0.0],
        source: blurred.source(),
        source_clamp: blurred.clamp(),
        ..all[0]
    });

    let box_radius = look.radius / (1u32 << layout.shift(Slot::Spare)) as f32;
    for step in steps {
        let to = layout.place(step.to, index);
        let from = layout.place(step.from, index);
        let scale =
            (1u32 << layout.shift(step.to)) as f32 / (1u32 << layout.shift(step.from)) as f32;
        let reading = Reading::new(origin(to), origin(from), scale, from);
        let size = layout.size(step.to).unwrap_or(window);
        all.push(BlurUniforms {
            quad_bounds: pixels(to),
            clip_bounds: pixels(to),
            params: [
                if step.blurs { box_radius } else { 0.0 },
                step.direction,
                size.width as f32,
                size.height as f32,
            ],
            border_radius: [0.0; 4],
            fade_params: [1.0, 0.0, 1.0, 0.0],
            filter_params: [1.0, srgb, f32::from(look.fade_direction), 0.0],
            source: reading.source(),
            source_clamp: reading.clamp(),
        });
    }

    all
}

/// A region's blurred backdrop, ready for [`Pipeline::composite`].
#[derive(Debug)]
pub struct Composite {
    constants: wgpu::BindGroup,
    /// The offset of the region's first block.
    base: u32,
    stride: u32,
    /// Whether the second block puts back what the fades leave of the scene.
    restores: bool,
    scene: wgpu::BindGroup,
    blurred: wgpu::BindGroup,
}

fn begin_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'a> {
    #[cfg(test)]
    crate::pass_tests::began();
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("iced_wgpu.blur.render_pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// Pipeline for rendering blur effects.
#[derive(Debug, Clone)]
pub struct Pipeline {
    /// Pipeline without blending (for intermediate passes)
    pipeline: wgpu::RenderPipeline,
    /// Pipeline with destination-out blending (erases target content using src alpha)
    pipeline_erase: wgpu::RenderPipeline,
    /// Pipeline with additive blending (src + dst) for crossfade compositing
    pipeline_additive: wgpu::RenderPipeline,
    constant_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform_alignment: u32,
    /// Whether the render target decodes sRGB in hardware.
    ///
    /// Decides which space the shader sees: with an `*Srgb` format the sample
    /// arrives as linear light, otherwise it is still sRGB-encoded. CSS filter
    /// functions are defined on sRGB-encoded values, so saturation needs the
    /// transfer in the first case and must not apply it in the second.
    srgb_target: bool,
    /// The format the levels are made in.
    format: wgpu::TextureFormat,
}

impl Pipeline {
    /// Creates a new blur pipeline.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("iced_wgpu.blur.sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..wgpu::SamplerDescriptor::default()
        });

        let constant_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("iced_wgpu.blur.constant_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<BlurUniforms>() as u64,
                        ),
                    },
                    count: None,
                },
            ],
        });

        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("iced_wgpu.blur.texture_layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("iced_wgpu.blur.pipeline_layout"),
            bind_group_layouts: &[Some(&constant_layout), Some(&texture_layout)],
            immediate_size: 0,
        });

        let shader = crate::shader::BLUR.create(device, "iced_wgpu.blur.shader");

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("iced_wgpu.blur.pipeline"),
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
                    blend: None, // No blending for intermediate passes
                    write_mask: wgpu::ColorWrites::ALL,
                })],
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
        });

        // Pipeline with destination-out blending for erasing the target region.
        // Blend: src * 0 + dst * (1 - src_alpha)
        // This erases the target content within the SDF-clipped region,
        // so the subsequent blur pass can write without sharp content bleeding through.
        let pipeline_erase = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("iced_wgpu.blur.pipeline_erase"),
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
                    blend: Some(crate::blend::ERASE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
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
        });

        // Pipeline with additive blending (src + dst) for crossfade compositing.
        // Used for the restore pass (original * (1-fade) * sdf) and the final
        // blur draw pass (blurred * fade * sdf). The sum gives a perfect crossfade
        // without the alpha deficit that premultiplied blending causes on
        // semi-transparent content.
        let pipeline_additive = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("iced_wgpu.blur.pipeline_additive"),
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
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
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
        });

        let uniform_alignment = device.limits().min_uniform_buffer_offset_alignment;

        Self {
            pipeline,
            pipeline_erase,
            pipeline_additive,
            constant_layout,
            texture_layout,
            sampler,
            uniform_alignment,
            srgb_target: format.has_srgb_suffix(),
            format,
        }
    }

    /// `filter_params.y` for this target — see [`Self::srgb_target`].
    fn srgb_flag(&self) -> f32 {
        if self.srgb_target { 1.0 } else { 0.0 }
    }

    /// The distance between two uniform blocks in a buffer.
    fn stride(&self) -> u32 {
        let block = std::mem::size_of::<BlurUniforms>() as u32;
        block.div_ceil(self.uniform_alignment) * self.uniform_alignment
    }

    /// The bind group that gives the blocks of `buffer` to a pass.
    fn constants(&self, device: &wgpu::Device, buffer: &wgpu::Buffer) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("iced_wgpu.blur.constant_bind_group"),
            layout: &self.constant_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(std::mem::size_of::<BlurUniforms>() as u64),
                    }),
                },
            ],
        })
    }

    /// Creates a texture bind group for the given texture view.
    pub fn create_texture_bind_group(
        &self,
        device: &wgpu::Device,
        texture_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("iced_wgpu.blur.texture_bind_group"),
            layout: &self.texture_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(texture_view),
            }],
        })
    }

    /// A buffer of its own holding `uniforms`, for the blits.
    fn create_packed_uniforms(
        &self,
        device: &wgpu::Device,
        uniforms: &[BlurUniforms],
    ) -> wgpu::BindGroup {
        let stride = self.stride() as usize;
        let mut contents = vec![0u8; stride * uniforms.len()];
        for (block, uniforms) in contents.chunks_mut(stride).zip(uniforms) {
            block[..std::mem::size_of::<BlurUniforms>()]
                .copy_from_slice(bytemuck::bytes_of(uniforms));
        }
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("iced_wgpu.blur.uniform_buffer"),
            contents: &contents,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        self.constants(device, &buffer)
    }

    /// Blurs what `blurs` show of the scene, halved `halvings` times, all in the same passes: they
    /// must not reach each other. The scene is only read.
    ///
    /// Each region is copied, halved and blurred on a rectangle of its own as large as what it
    /// reads, on textures as large as those rectangles: never the window's size. Every pass
    /// clears what it draws on, so a tiled GPU loads nothing.
    pub fn blur(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        cache: &mut TextureCache,
        scene: &wgpu::BindGroup,
        blurs: &[&BackdropBlur],
        halvings: usize,
        viewport: &Viewport,
    ) -> Vec<Composite> {
        if blurs.is_empty() {
            return Vec::new();
        }
        let window = viewport.physical_size();
        let reads = blurs
            .iter()
            .map(|blur| {
                reads(blur, halvings, viewport).unwrap_or(Rectangle {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                })
            })
            .collect();
        let most = device.limits().max_texture_dimension_2d;
        let Some(layout) = Layout::new(reads, halvings, most) else {
            // Too many to lay out together: each on its own.
            return blurs
                .iter()
                .flat_map(|blur| {
                    self.blur(
                        device,
                        queue,
                        encoder,
                        cache,
                        scene,
                        &[*blur],
                        halvings,
                        viewport,
                    )
                })
                .collect();
        };
        let steps = steps(halvings);

        let mut blocks = Vec::new();
        let mut firsts = Vec::with_capacity(blurs.len());
        for (index, blur) in blurs.iter().enumerate() {
            let look = Look::new(blur, viewport.scale_factor());
            let region = region_blocks(&layout, &steps, index, &look, window, self.srgb_flag());
            firsts.push((blocks.len() as u32, region.len() - steps.len()));
            blocks.extend(region);
        }
        let (constants, base) = cache.uniforms(device, queue, self, &blocks);
        let stride = self.stride();
        let textures = cache.levels(device, self, &layout);
        let texture = |slot: Slot| match slot {
            Slot::Scene => None,
            Slot::Level(level) => Some(&textures[level]),
            Slot::Spare => textures.last(),
        };

        for (number, step) in steps.iter().enumerate() {
            let to = texture(step.to).expect("a pass draws on a level");
            let size = layout.size(step.to).expect("a level's size");
            let from = texture(step.from).map_or(scene, |level| &level.bind_group);

            #[cfg(test)]
            crate::pass_tests::drew_blur(to.size);
            let mut pass = begin_pass(
                encoder,
                &to.view,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            );
            pass.set_viewport(0.0, 0.0, size.width as f32, size.height as f32, 0.0, 1.0);
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(1, from, &[]);
            for (first, composite) in &firsts {
                let block = base + (first + *composite as u32 + number as u32) * stride;
                pass.set_bind_group(0, &constants, &[block]);
                pass.draw(0..6, 0..1);
            }
        }

        let blurred = texture(layout.result()).expect("a level holds the blur");
        firsts
            .into_iter()
            .map(|(first, composite)| Composite {
                constants: constants.clone(),
                base: base + first * stride,
                stride,
                restores: composite == 3,
                scene: scene.clone(),
                blurred: blurred.bind_group.clone(),
            })
            .collect()
    }

    /// Blurs what `blur` shows of the scene into `target`, in a pass of its own.
    pub fn render(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        cache: &mut TextureCache,
        scene: &wgpu::BindGroup,
        target: &wgpu::TextureView,
        blur: &BackdropBlur,
        halvings: usize,
        viewport: &Viewport,
    ) {
        let blurred = self.blur(
            device,
            queue,
            encoder,
            cache,
            scene,
            &[blur],
            halvings,
            viewport,
        );
        let mut pass = begin_pass(encoder, target, wgpu::LoadOp::Load);
        for composite in &blurred {
            self.composite(&mut pass, composite);
        }
    }

    /// Draws a blurred backdrop in place of what is under it: the region is erased, what its
    /// fades leave of the scene is put back, and the blur is added.
    pub fn composite(&self, pass: &mut wgpu::RenderPass<'_>, composite: &Composite) {
        let Composite {
            constants,
            base,
            stride,
            restores,
            scene,
            blurred,
        } = composite;
        let mut draw = |pipeline: &wgpu::RenderPipeline, index: u32, source: &wgpu::BindGroup| {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, constants, &[base + index * stride]);
            pass.set_bind_group(1, source, &[]);
            pass.draw(0..6, 0..1);
        };

        draw(&self.pipeline_erase, 0, scene);
        if *restores {
            draw(&self.pipeline_additive, 1, scene);
        }
        draw(&self.pipeline_additive, 1 + u32::from(*restores), blurred);
    }

    /// Copies all of `source` onto `target`, both of `physical_size`.
    pub fn blit_full(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source_texture: &wgpu::TextureView,
        target: &wgpu::TextureView,
        physical_size: Size<u32>,
    ) {
        self.blit_region(
            device,
            encoder,
            source_texture,
            target,
            Rectangle::with_size(physical_size),
            physical_size,
        );
    }

    /// Copies `bounds` of `source`, in physical pixels, to the same place on `target`, both of
    /// `physical_size`.
    fn blit_region(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source_texture: &wgpu::TextureView,
        target: &wgpu::TextureView,
        bounds: Rectangle<u32>,
        physical_size: Size<u32>,
    ) {
        let (width, height) = (physical_size.width as f32, physical_size.height as f32);
        let whole = Rectangle::with_size(physical_size);
        let reading = Reading::new((0.0, 0.0), (0.0, 0.0), 1.0, whole);

        // A plain copy: full weight, no filter. Both are load-bearing — an alpha of 0 here would
        // blit nothing, and a saturation other than 1 would tint the entire frame.
        let uniforms = BlurUniforms {
            quad_bounds: pixels(bounds),
            clip_bounds: pixels(bounds),
            params: [0.0, 0.0, width, height],
            border_radius: [0.0; 4],
            fade_params: [1.0, 0.0, 1.0, 0.0],
            filter_params: [1.0, self.srgb_flag(), 0.0, 0.0],
            source: reading.source(),
            source_clamp: reading.clamp(),
        };

        let constants = self.create_packed_uniforms(device, &[uniforms]);
        let source = self.create_texture_bind_group(device, source_texture);

        let mut pass = begin_pass(encoder, target, wgpu::LoadOp::Load);
        pass.set_viewport(0.0, 0.0, width, height, 0.0, 1.0);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &constants, &[0]);
        pass.set_bind_group(1, &source, &[]);
        pass.draw(0..6, 0..1);
    }
}

/// Represents content that should be rendered after blur effects.
#[derive(Debug, Clone, PartialEq)]
pub struct PostBlurContent {
    /// The bounds of this post-blur layer
    pub bounds: Rectangle,
    /// The layer index where this content starts
    pub start_layer: usize,
    /// The layer index where this content ends (exclusive)
    pub end_layer: Option<usize>,
}

/// The glass of a frame: what it blurs, and the layers drawn over that.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Glass {
    pub regions: Vec<BlurRegion>,
    pub content: Vec<PostBlurContent>,
}

impl Glass {
    /// Whether drawing `part` again, in physical pixels, changes what a blur reads or what is
    /// drawn over one. `levels` is how often a blur halves what it reads, and `reach` where a
    /// layer draws, in physical pixels.
    pub fn is_reached(
        &self,
        part: Rectangle,
        viewport: &Viewport,
        levels: impl Fn(&BackdropBlur) -> usize,
        reach: impl Fn(usize) -> Option<Rectangle>,
        layers: usize,
    ) -> bool {
        self.regions.iter().any(|region| {
            reads(&region.blur, levels(&region.blur), viewport)
                .is_some_and(|strip| Rectangle::<f32>::from(strip).intersects(&part))
        }) || self.content.iter().any(|content| {
            (content.start_layer..content.end_layer.unwrap_or(layers))
                .filter_map(&reach)
                .any(|reach| reach.intersects(&part))
        })
    }

    /// The glass each of `parts` lies on, and the layers drawn over that glass, when only
    /// those layers changed: no other glass reads a part, and nothing else covers it, as the
    /// last frame or this one drew it. `changed` are the layers that differ from the last
    /// frame's, and `reach` where a layer draws in either.
    pub fn holds(
        &self,
        parts: &[Rectangle],
        changed: &[usize],
        viewport: &Viewport,
        levels: impl Fn(&BackdropBlur) -> usize,
        reach: impl Fn(usize) -> Option<Rectangle>,
        layers: usize,
    ) -> Option<Over> {
        let range = |content: &PostBlurContent| {
            content.start_layer..content.end_layer.unwrap_or(layers).min(layers)
        };
        let own: Vec<Vec<_>> = if self.regions.len() == 1 {
            vec![self.content.iter().map(range).collect()]
        } else {
            self.regions
                .iter()
                .map(|region| {
                    crate::content_for_blur_region(region, &self.content, layers)
                        .iter()
                        .map(range)
                        .collect()
                })
                .collect()
        };
        let is_own = |index: usize, layer: &usize| own[index].iter().any(|own| own.contains(layer));
        let all: Vec<usize> = self.content.iter().flat_map(range).collect();

        let on = parts
            .iter()
            .map(|part| {
                self.regions.iter().enumerate().position(|(index, region)| {
                    part.is_within(&region.blur.physical_bounds(viewport.scale_factor()))
                        // A blur before this glass read the frame before what is over it.
                        && !self.regions.iter().enumerate().any(|(other, later)| {
                            other != index
                                && later.layer_index > region.layer_index
                                && reads(&later.blur, levels(&later.blur), viewport).is_some_and(
                                    |strip| Rectangle::<f32>::from(strip).intersects(part),
                                )
                        })
                        && !all
                            .iter()
                            .filter(|layer| !is_own(index, layer))
                            .filter_map(|layer| reach(*layer))
                            .any(|reach| reach.intersects(part))
                })
            })
            .collect::<Option<Vec<_>>>()?;

        changed
            .iter()
            .all(|layer| on.iter().any(|index| is_own(*index, layer)))
            .then(|| {
                let mut layers: Vec<_> = on.iter().flat_map(|index| own[*index].clone()).collect();
                layers.sort_by_key(|layers| layers.start);
                layers.dedup();
                Over { on, layers }
            })
    }
}

/// What a frame draws again over the glass kept from the last one.
#[derive(Debug, Clone, PartialEq)]
pub struct Over {
    /// The region each part of the frame lies on.
    pub on: Vec<usize>,
    /// The layers drawn over those regions.
    pub layers: Vec<std::ops::Range<usize>>,
}

/// Each bar of glass as a frame left it, before what goes over it was drawn, one under another
/// in a texture: a caret on the glass is drawn again over this, and nothing is blurred.
#[derive(Debug)]
pub struct Backdrops {
    texture: wgpu::Texture,
    /// Where each region is in the frame, and how far down the texture.
    strips: Vec<(Rectangle<u32>, u32)>,
}

impl Backdrops {
    /// Room for `regions` of a frame, in `last` when it fits. `None` without a region to keep, or
    /// with more of them than a texture holds.
    pub fn new(
        last: Option<Self>,
        regions: &[BlurRegion],
        frame: &wgpu::Texture,
        viewport: &Viewport,
        device: &wgpu::Device,
    ) -> Option<Self> {
        let window = Rectangle::<f32>::from(Rectangle::with_size(viewport.physical_size()));
        let mut size = Size::new(0, 0);
        let strips: Vec<_> = regions
            .iter()
            .map(|region| {
                let strip = region
                    .blur
                    .physical_bounds(viewport.scale_factor())
                    .intersection(&window)
                    .and_then(Rectangle::snap)
                    .unwrap_or_default();
                let down = size.height;
                size = Size::new(size.width.max(strip.width), down + strip.height);
                (strip, down)
            })
            .collect();
        let most = device.limits().max_texture_dimension_2d;
        if size.width == 0 || size.height == 0 || size.height > most {
            return None;
        }

        let texture = last
            .map(|last| last.texture)
            .filter(|texture| {
                texture.format() == frame.format()
                    && texture.width() == size.width
                    && texture.height() == size.height
            })
            .unwrap_or_else(|| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("iced_wgpu.blur.backdrops"),
                    size: wgpu::Extent3d {
                        width: size.width,
                        height: size.height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: frame.format(),
                    usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
            });

        Some(Self { texture, strips })
    }

    /// Keeps region `index` as `frame` has it now.
    pub fn keep(&self, index: usize, frame: &wgpu::Texture, encoder: &mut wgpu::CommandEncoder) {
        if let Some((strip, down)) = self.strips.get(index) {
            self.copy(
                frame,
                (strip.x, strip.y),
                &self.texture,
                (0, *down),
                strip,
                encoder,
            );
        }
    }

    /// Puts `part` of region `index` back into `frame`.
    pub fn put_back(
        &self,
        index: usize,
        part: Rectangle<u32>,
        frame: &wgpu::Texture,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        if let Some((strip, down)) = self.strips.get(index)
            && let Some(part) = Rectangle::<f32>::from(part)
                .intersection(&Rectangle::from(*strip))
                .and_then(Rectangle::snap)
        {
            let from = (part.x - strip.x, part.y - strip.y + down);
            self.copy(&self.texture, from, frame, (part.x, part.y), &part, encoder);
        }
    }

    fn copy(
        &self,
        from: &wgpu::Texture,
        (from_x, from_y): (u32, u32),
        to: &wgpu::Texture,
        (to_x, to_y): (u32, u32),
        size: &Rectangle<u32>,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        if size.width == 0 || size.height == 0 {
            return;
        }
        let at = |texture, x, y| wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x, y, z: 0 },
            aspect: wgpu::TextureAspect::All,
        };
        encoder.copy_texture_to_texture(
            at(from, from_x, from_y),
            at(to, to_x, to_y),
            wgpu::Extent3d {
                width: size.width,
                height: size.height,
                depth_or_array_layers: 1,
            },
        );
    }
}

/// State for managing blur rendering.
#[derive(Debug, Default)]
pub struct State {
    /// Pending blur regions to process
    regions: Vec<BlurRegion>,
    /// Content that should be rendered after blur
    post_blur_content: Vec<PostBlurContent>,
    /// Stack of in-progress post-blur regions, each `(bounds, start_layer)`.
    current_post_blur: Vec<(Rectangle, usize)>,
}

impl State {
    /// Scales the strength of the blurs recorded inside the group that held
    /// layers `start..end`. A blur records the layer count when it is drawn,
    /// so one drawn inside the group has an index in `start + 1..=end`.
    pub fn scale_regions(&mut self, start: usize, end: usize, opacity: f32) {
        for region in &mut self.regions {
            if (start + 1..=end).contains(&region.layer_index) {
                region.blur.alpha *= opacity;
            }
        }
    }

    /// Creates a new blur state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a blur region.
    pub fn add_region(&mut self, blur: BackdropBlur, layer_index: usize) {
        self.regions.push(BlurRegion { blur, layer_index });
    }

    /// Puts the region added last on whole device pixels — see [`BackdropBlur::snap`].
    pub fn snap_last(&mut self) {
        if let Some(region) = self.regions.last_mut() {
            region.blur.snap = true;
        }
    }

    /// Takes all pending regions, clearing the state.
    pub fn take_regions(&mut self) -> Vec<BlurRegion> {
        std::mem::take(&mut self.regions)
    }

    /// The pending blur regions, and the content that goes over them.
    pub fn glass(&self) -> Glass {
        Glass {
            regions: self.regions.clone(),
            content: self.post_blur_content.clone(),
        }
    }

    /// Returns true if there are pending blur regions.
    pub fn has_regions(&self) -> bool {
        !self.regions.is_empty()
    }

    /// Clears all pending blur state (called at the start of each frame).
    pub fn clear(&mut self) {
        self.regions.clear();
        self.post_blur_content.clear();
        self.current_post_blur.clear();
    }

    /// Begins recording a (possibly nested) post-blur region.
    pub fn start_post_blur(&mut self, bounds: Rectangle, layer_index: usize) {
        log::trace!(
            "start_post_blur: bounds={:?}, layer_index={}, depth={}",
            bounds,
            layer_index,
            self.current_post_blur.len() + 1
        );
        self.current_post_blur.push((bounds, layer_index));
    }

    /// Ends the innermost in-progress post-blur region, recording it.
    pub fn end_post_blur(&mut self, end_layer: usize) {
        log::trace!("end_post_blur: end_layer={}", end_layer);
        if let Some((bounds, start_layer)) = self.current_post_blur.pop() {
            log::trace!(
                "Recording post-blur content: start_layer={}, end_layer={}",
                start_layer,
                end_layer
            );
            self.record_pieces(bounds, start_layer, end_layer);
        }
    }

    /// Records the layers `start..end` as post-blur content, in pieces that end where a blur
    /// starts and leave out what is recorded already. A blur drawn inside other post-blur
    /// content must see only the part before it, or it blurs its own content too.
    fn record_pieces(&mut self, bounds: Rectangle, start: usize, end: usize) {
        let mut cuts = vec![start, end];
        cuts.extend(self.regions.iter().map(|region| region.layer_index));
        for content in &self.post_blur_content {
            cuts.push(content.start_layer);
            cuts.extend(content.end_layer);
        }
        cuts.retain(|cut| (start..=end).contains(cut));
        cuts.sort_unstable();
        cuts.dedup();

        for piece in cuts.windows(2) {
            let recorded = self.post_blur_content.iter().any(|content| {
                content.start_layer <= piece[0]
                    && content.end_layer.is_none_or(|end| piece[1] <= end)
            });
            if !recorded {
                self.post_blur_content.push(PostBlurContent {
                    bounds,
                    start_layer: piece[0],
                    end_layer: Some(piece[1]),
                });
            }
        }
    }

    /// Checks if a layer index is within any post-blur content region.
    /// Used to skip these layers in the first render pass.
    pub fn is_layer_in_post_blur(&self, layer_index: usize) -> bool {
        self.post_blur_content.iter().any(|content| {
            let end = content.end_layer.unwrap_or(usize::MAX);
            layer_index >= content.start_layer && layer_index < end
        }) || self
            .current_post_blur
            .iter()
            .any(|(_, start)| layer_index >= *start)
    }

    /// Takes all post-blur content, clearing the state.
    pub fn take_post_blur_content(&mut self) -> Vec<PostBlurContent> {
        std::mem::take(&mut self.post_blur_content)
    }

    /// Returns true if there is post-blur content to render.
    pub fn has_post_blur_content(&self) -> bool {
        !self.post_blur_content.is_empty()
    }

    /// Returns the post-blur content without taking ownership.
    pub fn post_blur_content(&self) -> &[PostBlurContent] {
        &self.post_blur_content
    }
}

/// A texture the blur passes draw on, with the bind group that reads it.
#[derive(Debug)]
pub struct Level {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    size: Size<u32>,
}

impl Level {
    fn new(
        device: &wgpu::Device,
        pipeline: &Pipeline,
        size: Size<u32>,
        format: wgpu::TextureFormat,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("iced_wgpu.blur.level_texture"),
            size: wgpu::Extent3d {
                width: size.width,
                height: size.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = pipeline.create_texture_bind_group(device, &view);

        Self {
            _texture: texture,
            view,
            bind_group,
            size,
        }
    }
}

/// Room for one kind of [`Level`]: kept from frame to frame, and made smaller once it has been
/// more than twice as large as needed for a while, since a tiled GPU stores all of it.
#[derive(Debug, Default)]
struct Room {
    level: Option<Level>,
    /// The most this frame needed.
    needed: Size<u32>,
    /// Frames in a row it was more than twice too large.
    idle: u32,
}

/// Frames a [`Room`] stays more than twice too large before it is made smaller.
const IDLE_FRAMES: u32 = 30;

/// Sizes are rounded up to this, so a region that moves or grows a little keeps its texture.
const ROUNDING: u32 = 32;

impl Room {
    fn fit(
        &mut self,
        device: &wgpu::Device,
        pipeline: &Pipeline,
        size: Size<u32>,
        format: wgpu::TextureFormat,
    ) -> &Level {
        self.needed = Size::new(
            self.needed.width.max(size.width),
            self.needed.height.max(size.height),
        );
        let fits = self.level.as_ref().is_some_and(|level| {
            level.size.width >= size.width && level.size.height >= size.height
        });
        if !fits {
            let kept = self
                .level
                .as_ref()
                .map_or(Size::new(0, 0), |level| level.size);
            let size = Size::new(
                size.width.max(kept.width).next_multiple_of(ROUNDING),
                size.height.max(kept.height).next_multiple_of(ROUNDING),
            );
            self.level = Some(Level::new(device, pipeline, size, format));
            self.idle = 0;
        }
        self.level.as_ref().expect("a level that fits")
    }

    fn end_frame(&mut self) {
        let needed = u64::from(self.needed.width) * u64::from(self.needed.height);
        let kept = self.level.as_ref().map_or(0, |level| {
            u64::from(level.size.width) * u64::from(level.size.height)
        });
        if kept > 2 * needed.max(1) {
            self.idle += 1;
            if self.idle >= IDLE_FRAMES {
                self.level = None;
                self.idle = 0;
            }
        } else {
            self.idle = 0;
        }
        self.needed = Size::new(0, 0);
    }
}

/// The uniform blocks of a frame's blurs, in one buffer kept from frame to frame.
#[derive(Debug)]
struct Blocks {
    buffer: wgpu::Buffer,
    constants: wgpu::BindGroup,
    used: u64,
}

/// The least a [`Blocks`] buffer holds.
const BLOCKS_SIZE: u64 = 16 * 1024;

/// A texture as large as the window, with the bind group that reads it.
#[derive(Debug)]
struct Window {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    size: Size<u32>,
}

impl Window {
    fn new(
        device: &wgpu::Device,
        pipeline: &Pipeline,
        label: &'static str,
        size: Size<u32>,
        format: wgpu::TextureFormat,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size.width,
                height: size.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = pipeline.create_texture_bind_group(device, &view);

        Self {
            texture,
            bind_group,
            size,
        }
    }

    fn fit<'a>(
        slot: &'a mut Option<Self>,
        device: &wgpu::Device,
        pipeline: &Pipeline,
        label: &'static str,
        size: Size<u32>,
        format: wgpu::TextureFormat,
    ) -> &'a Self {
        if slot
            .as_ref()
            .is_none_or(|window| window.size != size || window.texture.format() != format)
        {
            *slot = Some(Self::new(device, pipeline, label, size, format));
        }
        slot.as_ref().expect("a window texture")
    }
}

/// The textures and uniform blocks the blurs use, kept from frame to frame: a frame that blurs
/// what the last one did makes no texture, bind group or buffer.
#[derive(Debug, Default)]
pub struct TextureCache {
    /// Copy of the scene before blur regions
    scene_copy: Option<Window>,
    /// Ping-pong target used when blur surfaces stack.
    composite: Option<Window>,
    /// For each number of halvings, the levels of the batches blurred at it.
    levels: Vec<Room>,
    /// For each number of halvings, the spare its box passes ping-pong with.
    spares: Vec<Room>,
    blocks: Option<Blocks>,
}

impl TextureCache {
    /// Creates a new texture cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a frame: the uniform blocks of the last one are written over, and textures that
    /// have long been larger than needed are let go.
    pub fn begin_frame(&mut self) {
        for room in self.levels.iter_mut().chain(&mut self.spares) {
            room.end_frame();
        }
        if let Some(blocks) = &mut self.blocks {
            blocks.used = 0;
        }
    }

    /// The textures `layout` draws on: one per level, then the spare.
    fn levels(
        &mut self,
        device: &wgpu::Device,
        pipeline: &Pipeline,
        layout: &Layout,
    ) -> Vec<&Level> {
        let format = pipeline.format;
        let most = layout.shifts.iter().max().copied().unwrap_or(0) + 1;
        if self.levels.len() < most {
            self.levels.resize_with(most, Room::default);
            self.spares.resize_with(most, Room::default);
        }
        for (level, &shift) in layout.shifts.iter().enumerate() {
            let _ = self.levels[shift].fit(device, pipeline, layout.sizes[level], format);
        }
        let last = layout.shifts.len() - 1;
        let spare = layout.shifts[last];
        let _ = self.spares[spare].fit(device, pipeline, layout.sizes[last], format);

        layout
            .shifts
            .iter()
            .map(|&shift| self.levels[shift].level.as_ref().expect("a level"))
            .chain(self.spares[spare].level.as_ref())
            .collect()
    }

    /// Writes `blocks` after this frame's others, and returns the bind group that reads them
    /// with the offset of the first.
    fn uniforms(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &Pipeline,
        blocks: &[BlurUniforms],
    ) -> (wgpu::BindGroup, u32) {
        let stride = pipeline.stride() as usize;
        let mut contents = vec![0u8; stride * blocks.len()];
        for (block, uniforms) in contents.chunks_mut(stride).zip(blocks) {
            block[..std::mem::size_of::<BlurUniforms>()]
                .copy_from_slice(bytemuck::bytes_of(uniforms));
        }
        let size = contents.len() as u64;

        if self
            .blocks
            .as_ref()
            .is_none_or(|blocks| blocks.used + size > blocks.buffer.size())
        {
            // Blocks written this frame stay in the buffer they were written to, which the
            // passes that read them keep.
            let used = self.blocks.as_ref().map_or(0, |blocks| blocks.used);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("iced_wgpu.blur.uniform_buffer"),
                size: (used + size).next_power_of_two().max(BLOCKS_SIZE),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let constants = pipeline.constants(device, &buffer);
            self.blocks = Some(Blocks {
                buffer,
                constants,
                used: 0,
            });
        }

        let blocks = self.blocks.as_mut().expect("a uniform buffer");
        let offset = blocks.used;
        queue.write_buffer(&blocks.buffer, offset, &contents);
        blocks.used += size;
        (blocks.constants.clone(), offset as u32)
    }

    /// Gets or creates a texture to copy the scene for blurring, as large as the window.
    pub fn get_scene_copy(
        &mut self,
        device: &wgpu::Device,
        pipeline: &Pipeline,
        size: Size<u32>,
        format: wgpu::TextureFormat,
    ) -> &wgpu::Texture {
        let label = "iced_wgpu.blur.scene_copy_texture";
        &Window::fit(&mut self.scene_copy, device, pipeline, label, size, format).texture
    }

    /// Gets the raw scene copy texture for copy operations.
    pub fn get_scene_copy_texture(&self) -> Option<&wgpu::Texture> {
        self.scene_copy.as_ref().map(|window| &window.texture)
    }

    /// The bind group that reads the scene copy.
    pub fn scene_copy_bind_group(&self) -> Option<wgpu::BindGroup> {
        self.scene_copy
            .as_ref()
            .map(|window| window.bind_group.clone())
    }

    /// Gets or creates the second full-scene texture used for stacked blurs.
    pub fn get_composite(
        &mut self,
        device: &wgpu::Device,
        pipeline: &Pipeline,
        size: Size<u32>,
        format: wgpu::TextureFormat,
    ) -> &wgpu::Texture {
        let label = "iced_wgpu.blur.composite_texture";
        &Window::fit(&mut self.composite, device, pipeline, label, size, format).texture
    }

    /// Gets the raw stacked-blur composite texture.
    pub fn get_composite_texture(&self) -> Option<&wgpu::Texture> {
        self.composite.as_ref().map(|window| &window.texture)
    }

    /// The bind group that reads the stacked-blur composite texture.
    pub fn composite_bind_group(&self) -> Option<wgpu::BindGroup> {
        self.composite
            .as_ref()
            .map(|window| window.bind_group.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BackdropBlur, BlurUniforms, Halving, Layout, Look, State, clamp_border_radii, level_size,
        levels, reads, region_blocks, restores, steps,
    };
    use crate::core::{Point, Rectangle, Size};
    use crate::graphics::Viewport;

    #[test]
    fn content_around_a_nested_blur_is_recorded_in_pieces() {
        let mut state = State::new();
        let bounds = Rectangle::default();
        let blur = BackdropBlur::new(bounds, 8.0);

        state.add_region(blur, 1);
        state.start_post_blur(bounds, 1);
        state.add_region(blur, 3);
        state.start_post_blur(bounds, 3);
        state.end_post_blur(4);
        state.end_post_blur(6);

        let mut pieces: Vec<_> = state
            .take_post_blur_content()
            .into_iter()
            .map(|content| (content.start_layer, content.end_layer))
            .collect();
        pieces.sort_unstable();
        assert_eq!(pieces, [(1, Some(3)), (3, Some(4)), (4, Some(6))]);
    }

    fn bounds() -> Rectangle {
        Rectangle {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
        }
    }

    #[test]
    fn a_max_token_radius_resolves_to_the_pill_height() {
        assert_eq!(clamp_border_radii([9999.0; 4], 400.0, 31.0), [15.5; 4]);
        assert_eq!(
            clamp_border_radii([2.0, 4.0, 6.0, 8.0], 400.0, 31.0),
            [2.0, 4.0, 6.0, 8.0]
        );
    }

    fn look(alpha: f32, saturation: f32, fade: (u8, f32, f32)) -> Look {
        Look {
            bounds: Rectangle::new(Point::new(200.0, 300.0), Size::new(400.0, 120.0)),
            border_radius: [8.0; 4],
            radius: 40.0,
            fade_direction: fade.0,
            fade_start: fade.1,
            fade_end: fade.2,
            alpha,
            saturation,
        }
    }

    const WINDOW: Size<u32> = Size::new(1920, 1080);

    /// The blocks of one region at `look`, halved `halvings` times, and how many of them are
    /// drawn into the window.
    fn blocks(look: &Look, halvings: usize, srgb: f32) -> (Vec<BlurUniforms>, usize) {
        let read = Rectangle {
            x: 64,
            y: 160,
            width: 680,
            height: 400,
        };
        let layout = Layout::new(vec![read], halvings, 8192).expect("a layout");
        let steps = steps(halvings);
        let blocks = region_blocks(&layout, &steps, 0, look, WINDOW, srgb);
        let composite = blocks.len() - steps.len();
        (blocks, composite)
    }

    #[test]
    fn the_uniform_block_is_the_size_the_shader_reads() {
        // WGSL rounds a uniform struct up to a multiple of 16, and
        // `min_binding_size` is derived from the Rust size. A mismatch is not a
        // compile error — it is a wgpu validation panic on the first blurred
        // frame, which is why this is asserted rather than trusted.
        assert_eq!(std::mem::size_of::<BlurUniforms>(), 128);
        assert_eq!(std::mem::size_of::<BlurUniforms>() % 16, 0);
    }

    #[test]
    fn only_the_pass_that_adds_the_blur_saturates() {
        // The box passes feed each other, so an amount leaking into them compounds: 1.8 would
        // arrive as 1.8^6 ≈ 34.
        for halvings in [0, 2] {
            let (blocks, composite) = blocks(&look(1.0, 1.8, (0, 1.0, 1.0)), halvings, 0.0);
            for (index, block) in blocks.iter().enumerate() {
                let expected = if index == composite - 1 { 1.8 } else { 1.0 };
                assert_eq!(block.filter_params[0], expected, "block {index}");
            }
        }
    }

    #[test]
    fn the_srgb_flag_reaches_every_pass() {
        let (blocks, _) = blocks(&look(1.0, 1.0, (0, 1.0, 1.0)), 1, 1.0);
        assert!(blocks.iter().all(|block| block.filter_params[1] == 1.0));
    }

    #[test]
    fn a_fully_faded_region_still_restores_what_the_erase_took() {
        // Without the alpha term in `restores`, a region at partial opacity
        // with no directional fade would erase itself and put nothing back — a
        // transparent hole punched in the window.
        assert!(
            restores(1.0, 1.0, 0.5),
            "a partial alpha needs the restore pass"
        );
        assert!(
            restores(0.5, 1.0, 1.0),
            "a directional fade needs the restore pass"
        );
        assert!(
            !restores(1.0, 1.0, 1.0),
            "a full-strength region covers its own erase"
        );

        let (_, faded) = blocks(&look(0.5, 1.0, (0, 1.0, 1.0)), 0, 0.0);
        let (_, full) = blocks(&look(1.0, 1.0, (0, 1.0, 1.0)), 0, 0.0);
        assert_eq!((faded, full), (3, 2));
    }

    #[test]
    fn the_region_alpha_and_fades_ride_on_the_crossfade_pair_only() {
        // The erase and the box passes are not part of the crossfade; they must stay at full
        // weight or they render nothing at all.
        let (blocks, composite) = blocks(&look(0.25, 1.0, (1, 0.0, 0.68)), 1, 0.0);
        let (restore, last) = (&blocks[1], &blocks[2]);
        assert_eq!(composite, 3);
        assert_eq!(restore.fade_params, [0.0, 1.0, 0.25, 0.68], "inverted");
        assert_eq!(last.fade_params, [0.0, 0.0, 0.25, 0.68]);
        for pass in [restore, last] {
            assert_eq!(pass.filter_params[2], 1.0, "the fade's direction");
        }
        assert_eq!(blocks[0].fade_params[2], 1.0);
        for pass in &blocks[composite..] {
            assert_eq!(pass.fade_params, [1.0, 0.0, 1.0, 0.0]);
        }
    }

    #[test]
    fn a_halved_blur_copies_each_level_then_blurs_the_smallest_six_times() {
        let (blocks, composite) = blocks(&look(1.0, 1.0, (0, 1.0, 1.0)), 2, 0.0);
        let passes = &blocks[composite..];
        assert_eq!(passes.len(), 8);

        // Each copy halves: two source pixels per target pixel, from the level above.
        assert_eq!(passes[0].source, [2.0, 2.0, 64.0, 160.0], "from the window");
        assert_eq!(passes[0].quad_bounds, [0.0, 0.0, 340.0, 200.0]);
        assert_eq!(passes[0].params, [0.0, 0.0, 340.0, 200.0]);
        assert_eq!(passes[1].source, [2.0, 2.0, 0.0, 0.0]);
        assert_eq!(passes[1].quad_bounds, [0.0, 0.0, 170.0, 100.0]);
        assert_eq!(passes[1].source_clamp, [0.5, 0.5, 339.5, 199.5]);

        for (i, pass) in passes[2..].iter().enumerate() {
            assert_eq!(pass.params, [10.0, (i % 2) as f32, 170.0, 100.0]);
            assert_eq!(pass.source, [1.0, 1.0, 0.0, 0.0]);
        }

        // The pass that adds the blur scales the smallest level up into the window.
        let last = &blocks[composite - 1];
        assert_eq!(last.params, [0.0, 0.0, 1920.0, 1080.0]);
        assert_eq!(last.source, [0.25, 0.25, -16.0, -40.0]);
        assert_eq!(last.quad_bounds, [199.0, 299.0, 402.0, 122.0]);
        assert_eq!(last.clip_bounds, [200.0, 300.0, 400.0, 120.0]);
    }

    #[test]
    fn a_full_resolution_blur_takes_five_passes_and_adds_the_sixth() {
        let (blocks, composite) = blocks(&look(1.0, 1.0, (0, 1.0, 1.0)), 0, 0.0);
        let passes = &blocks[composite..];
        assert_eq!(passes.len(), 5);
        for (i, pass) in passes.iter().enumerate() {
            assert_eq!(pass.params, [40.0, (i % 2) as f32, 680.0, 400.0]);
        }
        assert_eq!(passes[0].source, [1.0, 1.0, 64.0, 160.0], "from the window");
        assert_eq!(blocks[composite - 1].params, [40.0, 1.0, 1920.0, 1080.0]);
    }

    /// An edge strip, a tab bar and a sheet on a phone's window: each is blurred on textures as
    /// small as what it reads, where every pass used to draw on the whole window, halved.
    #[test]
    fn a_strip_is_blurred_on_textures_the_size_of_the_strip() {
        let window = Size::new(1080, 2400);
        let viewport = Viewport::with_physical_size(window, 3.0);
        let strip = BackdropBlur::new(Rectangle::new(Point::ORIGIN, Size::new(360.0, 40.0)), 8.0);
        let tabs = BackdropBlur::new(
            Rectangle::new(Point::new(16.0, 730.0), Size::new(328.0, 56.0)),
            12.0,
        );
        let sheet = BackdropBlur::new(Rectangle::new(Point::ORIGIN, Size::new(360.0, 800.0)), 20.0);

        // What each pass draws on, in pixels, before: the window halved as often as the blur.
        let drawn = |blurs: &[&BackdropBlur]| {
            let halvings = Halving::Fully.levels(blurs[0], &viewport);
            let reads = blurs
                .iter()
                .map(|blur| reads(blur, halvings, &viewport).expect("on the window"))
                .collect();
            let layout = Layout::new(reads, halvings, 8192).expect("a layout");
            let now: u64 = steps(halvings)
                .iter()
                .map(|step| {
                    let size = layout.size(step.to).expect("a level");
                    u64::from(size.width) * u64::from(size.height)
                })
                .sum();
            let before: u64 = steps(halvings)
                .iter()
                .map(|step| {
                    let size = level_size(window, layout.shift(step.to));
                    u64::from(size.width) * u64::from(size.height)
                })
                .sum();
            (halvings, layout, now, before)
        };

        let (halvings, layout, now, before) = drawn(&[&strip]);
        assert_eq!(halvings, 1);
        assert_eq!(
            layout.reads[0],
            Rectangle {
                x: 0,
                y: 0,
                width: 1080,
                height: 196
            }
        );
        assert_eq!(layout.sizes, [Size::new(540, 98)]);
        assert_eq!((now, before), (7 * 540 * 98, 7 * 540 * 1200));

        let (_, layout, now, before) = drawn(&[&strip, &tabs]);
        assert_eq!(
            layout.places[0][1].y, 98,
            "the tab bar goes under the strip"
        );
        assert!(now * 4 < before, "{now} of {before}");

        let (halvings, _, now, before) = drawn(&[&sheet]);
        assert_eq!(halvings, 2);
        assert!(now <= before, "{now} of {before}");
    }

    #[test]
    fn what_a_halved_blur_reads_starts_on_the_grid_of_its_smallest_level() {
        let viewport = Viewport::with_physical_size(Size::new(1080, 2400), 3.0);
        let blur = BackdropBlur::new(
            Rectangle::new(Point::new(17.0, 101.0), Size::new(100.0, 50.0)),
            20.0,
        );
        for halvings in 0..=3 {
            let read = reads(&blur, halvings, &viewport).expect("on the window");
            assert_eq!(read.x % (1 << halvings), 0);
            assert_eq!(read.y % (1 << halvings), 0);
        }
    }

    #[test]
    fn regions_of_a_batch_never_share_a_texel() {
        let reads = vec![
            Rectangle {
                x: 0,
                y: 0,
                width: 1080,
                height: 300,
            },
            Rectangle {
                x: 40,
                y: 2000,
                width: 1000,
                height: 300,
            },
            Rectangle {
                x: 0,
                y: 0,
                width: 1080,
                height: 2400,
            },
        ];
        let layout = Layout::new(reads, 1, 2048).expect("a layout");
        let places = &layout.places[0];
        for (i, a) in places.iter().enumerate() {
            assert!(a.x + a.width <= layout.sizes[0].width);
            assert!(a.y + a.height <= layout.sizes[0].height);
            for b in &places[i + 1..] {
                let apart = a.x + a.width <= b.x
                    || b.x + b.width <= a.x
                    || a.y + a.height <= b.y
                    || b.y + b.height <= a.y;
                assert!(apart, "{a:?} and {b:?}");
            }
        }
        assert!(
            Layout::new(
                vec![Rectangle {
                    x: 0,
                    y: 0,
                    width: 4096,
                    height: 10
                }],
                0,
                2048
            )
            .is_none()
        );
    }

    #[test]
    fn out_of_range_inputs_are_brought_into_range() {
        let blur =
            BackdropBlur::with_border_radius_and_fade(bounds(), 10.0, [0.0; 4], 9, 2.0, -1.0, -1.0);
        assert_eq!(blur.fade_direction, 5);
        assert!((blur.fade_start - 1.0).abs() < f32::EPSILON);
        assert!(blur.fade_end.abs() < f32::EPSILON);
        assert!(
            blur.saturation.abs() < f32::EPSILON,
            "CSS has no negative saturation"
        );
        assert!((blur.alpha - 1.0).abs() < f32::EPSILON, "opaque by default");

        assert!((blur.with_alpha(2.0).alpha - 1.0).abs() < f32::EPSILON);
        assert!(blur.with_alpha(-1.0).alpha.abs() < f32::EPSILON);
    }

    /// A snapped region covers the device pixels a snapped quad at the same bounds does,
    /// so a blur under a crisp surface doesn't show half a pixel past its edge.
    #[test]
    fn a_snapped_region_lands_on_whole_device_pixels() {
        let bounds = Rectangle {
            x: 10.25,
            y: 4.5,
            width: 100.5,
            height: 31.75,
        };

        for scale in [1.0, 1.25, 1.5, 2.0] {
            let snapped = BackdropBlur::new(bounds, 10.0)
                .snapped(true)
                .physical_bounds(scale);
            let quad = crate::graphics::snap_to_pixels(bounds * scale);
            assert_eq!(snapped, quad, "at {scale}x");
            for edge in [
                snapped.x,
                snapped.y,
                snapped.x + snapped.width,
                snapped.y + snapped.height,
            ] {
                assert!((edge - edge.round()).abs() < 1e-4, "{edge} at {scale}x");
            }
        }

        let free = BackdropBlur::new(bounds, 10.0).physical_bounds(1.5);
        assert_eq!(free, bounds * 1.5, "an unsnapped region keeps its bounds");
    }

    #[test]
    fn a_wide_blur_is_halved_until_its_radius_would_drop_under_eight_pixels() {
        assert_eq!(levels(0.0), 0);
        assert_eq!(levels(15.9), 0);
        assert_eq!(levels(16.0), 1);
        assert_eq!(levels(40.0), 2);
        assert_eq!(levels(64.0), 3);
        assert_eq!(levels(1000.0), 4, "at most four halvings");
    }

    #[test]
    fn a_level_rounds_up_and_never_reaches_zero() {
        let size = Size::new(721, 1600);
        assert_eq!(level_size(size, 1), Size::new(361, 800));
        assert_eq!(level_size(size, 3), Size::new(91, 200));
        assert_eq!(level_size(Size::new(1, 1), 4), Size::new(1, 1));
    }
}

#[cfg(test)]
mod shader {
    /// The blur shader compiles.
    ///
    /// `cargo check` never looks at the WGSL — it is handed to
    /// `create_shader_module` at runtime, so a typo in it is a panic on the
    /// first blurred frame on a real GPU, which is the slowest possible place
    /// to find one. Parsing and validating it here moves that to `cargo test`.
    #[test]
    fn the_blur_shader_parses_and_validates() {
        use wgpu::naga::{front::wgsl, valid};

        let source = include_str!("shader/blur.wgsl");
        let module = wgsl::parse_str(source).expect("the shader parses");

        let _info =
            valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::empty())
                .validate(&module)
                .expect("the shader validates");
    }
}
