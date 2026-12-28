//! Backdrop blur rendering support.
//!
//! This module provides the ability to blur content behind a widget,
//! similar to CSS backdrop-filter: blur().
//!
//! The implementation uses a two-pass Gaussian blur (horizontal + vertical)
//! for efficient O(n) blur instead of O(n²).

use crate::core::{Rectangle, Size};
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
    /// What the blur may read: at its edges the backdrop is mirrored, so that nothing beside
    /// a clip the region stands in shows through its blur. `None` reads the whole window.
    pub within: Option<Rectangle>,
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
            within: None,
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
            within: None,
        }
    }

    /// Puts the region's edges on whole device pixels — see [`Self::snap`].
    #[must_use]
    pub fn snapped(mut self, snap: bool) -> Self {
        self.snap = snap;
        self
    }

    /// Limits what the blur reads — see [`Self::within`].
    #[must_use]
    pub fn within(mut self, within: Option<Rectangle>) -> Self {
        self.within = within;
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

/// Uniform data for the blur shader.
#[derive(Debug, Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
#[repr(C)]
struct BlurUniforms {
    /// Quad bounds in normalized device coordinates (x, y, width, height) - expanded for blur sampling
    quad_bounds: [f32; 4],
    /// Clip bounds in normalized device coordinates (x, y, width, height) - original widget bounds for SDF
    clip_bounds: [f32; 4],
    /// params.x = blur_radius, params.y = direction (0=horizontal, 1=vertical)
    /// params.z = texture_width, params.w = texture_height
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
    /// filter_params.w = 1.0 when `read_bounds` limits what the pass samples
    ///
    /// A whole `vec4` rather than a bare `f32`: WGSL rounds a uniform struct up
    /// to a 16-byte multiple, so a lone trailing scalar would make the Rust size
    /// 84 where the shader reads 96. `min_binding_size` below is derived from
    /// the Rust size, so that mismatch is a wgpu validation panic on the first
    /// blurred frame rather than anything the compiler would catch.
    filter_params: [f32; 4],
    /// What the pass may sample (left, top, right, bottom), normalized.
    read_bounds: [f32; 4],
}

/// Everything about a blur region's placement that every pass shares.
#[derive(Debug, Clone, Copy)]
struct PassGeometry {
    /// Region expanded by the sampling radius, normalized.
    quad_bounds: [f32; 4],
    /// The widget's own bounds, normalized — what the SDF clips to.
    clip_bounds: [f32; 4],
    /// Corner radii already scaled to physical pixels.
    border_radius: [f32; 4],
    tex_width: f32,
    tex_height: f32,
    /// Sampling radius in physical pixels.
    total_radius: f32,
    /// What the blur may sample (left, top, right, bottom), normalized, when not everything.
    read_bounds: Option<[f32; 4]>,
}

impl PassGeometry {
    fn new(blur: &BackdropBlur, viewport: &Viewport) -> Self {
        let physical_size = viewport.physical_size();
        let scale_factor = viewport.scale_factor();

        // Calculate normalized clip bounds (original widget bounds for SDF)
        let bounds = blur.physical_bounds(scale_factor);
        let clip_bounds = [
            bounds.x / physical_size.width as f32,
            bounds.y / physical_size.height as f32,
            bounds.width / physical_size.width as f32,
            bounds.height / physical_size.height as f32,
        ];

        let total_radius = blur.radius * scale_factor;
        let tex_width = physical_size.width as f32;
        let tex_height = physical_size.height as f32;

        // Calculate expanded quad bounds (add padding to sample beyond edges)
        // W3C box blur formula: d = floor(sigma * 1.88 + 0.5)
        // Each box blur pass samples ±(d-1)/2 ≈ ±sigma pixels
        // After 3 passes, the effective sampling range compounds slightly
        // Using 3*sigma as padding provides good coverage
        let padding = total_radius * 3.0;
        let expanded_x = (bounds.x - padding).max(0.0);
        let expanded_y = (bounds.y - padding).max(0.0);
        let expanded_right = (bounds.x + bounds.width + padding).min(tex_width);
        let expanded_bottom = (bounds.y + bounds.height + padding).min(tex_height);
        let quad_bounds = [
            expanded_x / tex_width,
            expanded_y / tex_height,
            (expanded_right - expanded_x) / tex_width,
            (expanded_bottom - expanded_y) / tex_height,
        ];

        log::trace!(
            "blur render: logical_bounds={:?}, physical_bounds=({:.1},{:.1},{:.1},{:.1}), \
             expanded_quad=({:.1},{:.1},{:.1},{:.1}), radius={:.1}",
            blur.bounds,
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            expanded_x,
            expanded_y,
            expanded_right - expanded_x,
            expanded_bottom - expanded_y,
            total_radius
        );

        // Only pixels wholly inside: one on the edge is part of what is beside it.
        let read_bounds = blur.within.and_then(|within| {
            let within = within * scale_factor;
            let left = within.x.max(0.0).ceil();
            let top = within.y.max(0.0).ceil();
            let right = (within.x + within.width).min(tex_width).floor();
            let bottom = (within.y + within.height).min(tex_height).floor();
            (left < right && top < bottom).then(|| {
                [
                    left / tex_width,
                    top / tex_height,
                    right / tex_width,
                    bottom / tex_height,
                ]
            })
        });

        // Scale border radius by scale factor
        let scaled_border_radius = clamp_border_radii(
            [
                blur.border_radius[0] * scale_factor,
                blur.border_radius[1] * scale_factor,
                blur.border_radius[2] * scale_factor,
                blur.border_radius[3] * scale_factor,
            ],
            bounds.width,
            bounds.height,
        );

        Self {
            quad_bounds,
            clip_bounds,
            border_radius: scaled_border_radius,
            tex_width,
            tex_height,
            total_radius,
            read_bounds,
        }
    }

    /// The last value of [`BlurUniforms::filter_params`], and what goes with it.
    fn reads(&self) -> (f32, [f32; 4]) {
        self.read_bounds
            .map_or((0.0, [0.0, 0.0, 1.0, 1.0]), |bounds| (1.0, bounds))
    }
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

/// Builds every uniform block for one blur region, in execution order.
///
/// Pure, and lifted out of [`Pipeline::render`] for one reason: the property
/// that makes saturation correct — that a non-identity amount appears on the
/// final block and on no other — is otherwise only observable on a GPU. The
/// five ping-pong passes feed each other, so an amount leaking into them would
/// compound to its sixth power, and that is a silent, plausible-looking bug.
fn build_uniforms(
    geo: &PassGeometry,
    fade_direction: u8,
    fade_start: f32,
    fade_end: f32,
    alpha: f32,
    saturation: f32,
    srgb: f32,
) -> Vec<BlurUniforms> {
    let PassGeometry {
        quad_bounds,
        clip_bounds,
        border_radius,
        tex_width,
        tex_height,
        total_radius,
        read_bounds: _,
    } = *geo;
    let (limited, read_bounds) = geo.reads();

    // Saturation rides on the final pass alone, so identity is what every other
    // block carries.
    let identity = [1.0, srgb, f32::from(fade_direction), limited];

    let mut all = Vec::with_capacity(8);

    // Pass 0: Erase.
    all.push(BlurUniforms {
        quad_bounds: clip_bounds,
        clip_bounds,
        params: [-1.0, 0.0, tex_width, tex_height],
        border_radius,
        fade_params: [1.0, 0.0, 1.0, 0.0],
        filter_params: identity,
        read_bounds,
    });

    // Pass 1: Restore.
    if restores(fade_start, fade_end, alpha) {
        all.push(BlurUniforms {
            quad_bounds: clip_bounds,
            clip_bounds,
            params: [0.0, 0.0, tex_width, tex_height],
            border_radius,
            // Carries the unfiltered original, so it stays at identity
            // saturation: saturating it would put saturated-but-unblurred
            // pixels in the fade region and seam against the scene outside.
            fade_params: [fade_start, 1.0, alpha, fade_end], // invert_fade
            // It puts back what is there, wherever that is.
            filter_params: [1.0, srgb, f32::from(fade_direction), 0.0],
            read_bounds,
        });
    }

    // Passes 2-6: H/V/H/V/H intermediate blur (ping-pong).
    for dir in [0.0f32, 1.0, 0.0, 1.0, 0.0] {
        all.push(BlurUniforms {
            quad_bounds,
            clip_bounds: quad_bounds,
            params: [total_radius, dir, tex_width, tex_height],
            border_radius: [0.0; 4],
            fade_params: [1.0, 0.0, 1.0, 0.0],
            filter_params: identity,
            read_bounds,
        });
    }

    // Pass 7: Final V blur → target (additive). The only pass that writes
    // filtered colour where anyone can see it, and so the only one that
    // saturates.
    all.push(BlurUniforms {
        quad_bounds,
        clip_bounds,
        params: [total_radius, 1.0, tex_width, tex_height],
        border_radius,
        fade_params: [fade_start, 0.0, alpha, fade_end],
        filter_params: [saturation, srgb, f32::from(fade_direction), limited],
        read_bounds,
    });

    all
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

/// Builds every uniform block for one region blurred on halved backdrops, in execution order:
/// erase, restore, one copy per level, six box passes on the smallest level, then the final
/// pass that scales the result up into the region.
fn build_level_uniforms(
    geo: &PassGeometry,
    levels: &[Size<u32>],
    fade_direction: u8,
    fade_start: f32,
    fade_end: f32,
    alpha: f32,
    saturation: f32,
    srgb: f32,
) -> Vec<BlurUniforms> {
    let full = build_uniforms(
        geo,
        fade_direction,
        fade_start,
        fade_end,
        alpha,
        saturation,
        srgb,
    );
    let (limited, read_bounds) = geo.reads();
    let identity = [1.0, srgb, f32::from(fade_direction), limited];
    let copy = |size: Size<u32>, radius: f32, direction: f32| BlurUniforms {
        quad_bounds: geo.quad_bounds,
        clip_bounds: geo.quad_bounds,
        params: [radius, direction, size.width as f32, size.height as f32],
        border_radius: [0.0; 4],
        fade_params: [1.0, 0.0, 1.0, 0.0],
        filter_params: identity,
        read_bounds,
    };

    // Erase, and restore when there is one.
    let mut all: Vec<BlurUniforms> = full[..full.len() - 6].to_vec();

    // A copy at radius 0 samples between four texels of the level above: a 2x2 average.
    all.extend(levels.iter().map(|&size| copy(size, 0.0, 0.0)));

    let smallest = *levels.last().expect("at least one level");
    let radius = geo.total_radius / (1u32 << levels.len()) as f32;
    all.extend([0.0, 1.0, 0.0, 1.0, 0.0, 1.0].map(|direction| copy(smallest, radius, direction)));

    // The final pass covers what the erase pass cleared and samples the smallest level once.
    let mut last = *full.last().expect("a final pass");
    last.quad_bounds = geo.clip_bounds;
    last.params = [0.0, 0.0, geo.tex_width, geo.tex_height];
    all.push(last);

    all
}

/// A region's blurred backdrop, ready for [`Pipeline::composite`].
#[derive(Debug)]
pub struct Composite {
    constants: wgpu::BindGroup,
    stride: u32,
    /// Whether the second block puts back what the fades leave of the scene.
    restores: bool,
    /// The block that adds the blur.
    last: u32,
    scene: wgpu::BindGroup,
    blurred: wgpu::BindGroup,
}

/// What the blur of `blur` reads, in whole physical pixels of the window.
pub fn reads(blur: &BackdropBlur, levels: usize, viewport: &Viewport) -> Option<Rectangle<u32>> {
    let window = Rectangle::with_size(Size::new(
        viewport.physical_width() as f32,
        viewport.physical_height() as f32,
    ));
    // A halved copy averages texels that can lie past its edge.
    let edge = (2u32 << levels) as f32;
    let reach = blur.radius * viewport.scale_factor() * 3.0 + edge;
    blur.physical_bounds(viewport.scale_factor())
        .expand(reach)
        .intersection(&window)?
        .snap()
}

fn begin_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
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
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: crate::profile::pass("iced_wgpu.blur.render_pass", target)
            .as_ref()
            .map(crate::profile::Writes::get),
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// Which pipeline/blend mode to use for a blur pass.
#[derive(Debug, Clone, Copy)]
enum BlurPassMode {
    /// No blending — intermediate ping-pong passes and blits
    Intermediate,
    /// Destination-out blending — erase pass before final draw
    Erase,
    /// Additive blending (One + One) — for crossfade restore and final blur draw
    Additive,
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

        let pipeline = crate::profile::render_pipeline(
            device,
            &wgpu::RenderPipelineDescriptor {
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
            },
        );

        // Pipeline with destination-out blending for erasing the target region.
        // Blend: src * 0 + dst * (1 - src_alpha)
        // This erases the target content within the SDF-clipped region,
        // so the subsequent blur pass can write without sharp content bleeding through.
        let pipeline_erase = crate::profile::render_pipeline(
            device,
            &wgpu::RenderPipelineDescriptor {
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
            },
        );

        // Pipeline with additive blending (src + dst) for crossfade compositing.
        // Used for the restore pass (original * (1-fade) * sdf) and the final
        // blur draw pass (blurred * fade * sdf). The sum gives a perfect crossfade
        // without the alpha deficit that premultiplied blending causes on
        // semi-transparent content.
        let pipeline_additive = crate::profile::render_pipeline(
            device,
            &wgpu::RenderPipelineDescriptor {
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
            },
        );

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
        }
    }

    /// `filter_params.y` for this target — see [`Self::srgb_target`].
    fn srgb_flag(&self) -> f32 {
        if self.srgb_target { 1.0 } else { 0.0 }
    }

    /// Performs a single blur pass (horizontal or vertical).
    fn blur_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        constant_bind_group: &wgpu::BindGroup,
        dynamic_offset: u32,
        source_bind_group: &wgpu::BindGroup,
        target: &wgpu::TextureView,
        target_width: f32,
        target_height: f32,
        mode: BlurPassMode,
    ) {
        #[cfg(test)]
        crate::pass_tests::began();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("iced_wgpu.blur.render_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: crate::profile::pass("iced_wgpu.blur.render_pass", target)
                .as_ref()
                .map(crate::profile::Writes::get),
            occlusion_query_set: None,
            multiview_mask: None,
        });

        // Set viewport to match actual content size (textures may be larger due to grow-only policy)
        pass.set_viewport(0.0, 0.0, target_width, target_height, 0.0, 1.0);

        // Select pipeline based on mode
        let pipeline = match mode {
            BlurPassMode::Intermediate => &self.pipeline,
            BlurPassMode::Erase => &self.pipeline_erase,
            BlurPassMode::Additive => &self.pipeline_additive,
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, constant_bind_group, &[dynamic_offset]);
        pass.set_bind_group(1, source_bind_group, &[]);
        crate::profile::draw_call();
        pass.draw(0..6, 0..1); // 6 vertices for bounds quad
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

    /// Packs multiple [`BlurUniforms`] into a single GPU buffer aligned to
    /// `minUniformBufferOffsetAlignment` and creates one constant bind group
    /// that uses dynamic offsets to index into it.
    ///
    /// Returns `(bind_group, aligned_stride)` where each pass uses
    /// `dynamic_offset = pass_index * aligned_stride`.
    fn create_packed_uniforms(
        &self,
        device: &wgpu::Device,
        uniforms: &[BlurUniforms],
    ) -> (wgpu::BindGroup, u32) {
        let block_size = std::mem::size_of::<BlurUniforms>();
        let alignment = self.uniform_alignment as usize;
        let aligned_stride = block_size.div_ceil(alignment) * alignment;
        let total_size = aligned_stride * uniforms.len();

        let mut buffer_data = vec![0u8; total_size];
        for (i, u) in uniforms.iter().enumerate() {
            let offset = i * aligned_stride;
            buffer_data[offset..offset + block_size].copy_from_slice(bytemuck::bytes_of(u));
        }

        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("iced_wgpu.blur.uniform_buffer"),
            contents: &buffer_data,
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let constant_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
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
                        buffer: &uniform_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(block_size as u64),
                    }),
                },
            ],
        });

        (constant_bind_group, aligned_stride as u32)
    }

    /// Renders the blur effect using two passes (horizontal + vertical).
    ///
    /// Requires an intermediate texture for the two-pass blur.
    /// Uses iterative passes for large blur radii to achieve smooth results.
    pub fn render(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source_texture: &wgpu::TextureView,
        scratch: Scratch<'_>,
        target: &wgpu::TextureView,
        blur: &BackdropBlur,
        viewport: &Viewport,
    ) {
        let scale = viewport.scale_factor();
        crate::profile::count(|counters| {
            counters.blurred_area +=
                (blur.bounds.width * scale * blur.bounds.height * scale).max(0.0) as u64;
        });
        let intermediate_texture = match scratch {
            Scratch::Full(intermediate) => intermediate,
            Scratch::Levels(levels) => {
                self.render_levels(
                    device,
                    encoder,
                    source_texture,
                    &levels,
                    target,
                    blur,
                    viewport,
                );
                return;
            }
        };
        let geometry = PassGeometry::new(blur, viewport);
        let PassGeometry {
            tex_width,
            tex_height,
            ..
        } = geometry;

        // Additive crossfade approach for semi-transparent windows:
        //
        // The problem: premultiplied alpha blending can't perfectly crossfade
        // between two semi-transparent contents. With window bg alpha=0.6,
        // erase + premultiplied-blend creates an alpha deficit (dark band).
        //
        // Solution: erase to transparent, then ADDITIVELY blend both the
        // original (with inverted fade) and the blurred content (with fade).
        // The sum original*(1-fade)*sdf + blurred*fade*sdf gives a perfect
        // crossfade with no alpha loss.
        //
        // Pass order:
        //   0. Erase target region to transparent
        //   1. Restore original scene additively with (1-weight)*sdf
        //      (must happen before blur passes destroy source_texture)
        //   2-6. Blur passes: ping-pong source ↔ intermediate
        //   7. Final V blur intermediate → target additively with weight*sdf
        //
        // `weight` is the directional fade scaled by the region's alpha, so
        // the same crossfade that handles the stops also handles a region inside
        // a `with_opacity` group: at alpha 0 the restore pass puts back exactly
        // what the erase took away and the region is a pixel-exact no-op.

        let fade_direction = blur.fade_direction;
        let fade_start = blur.fade_start;
        let fade_end = blur.fade_end;
        let alpha = blur.alpha.clamp(0.0, 1.0);
        let saturation = blur.saturation.max(0.0);

        // Create texture bind groups once for all passes in this render call.
        let source_bg = self.create_texture_bind_group(device, source_texture);
        let intermediate_bg = self.create_texture_bind_group(device, intermediate_texture);

        let all_uniforms = build_uniforms(
            &geometry,
            fade_direction,
            fade_start,
            fade_end,
            alpha,
            saturation,
            self.srgb_flag(),
        );
        let has_restore = restores(fade_start, fade_end, alpha);

        let (constant_bg, stride) = self.create_packed_uniforms(device, &all_uniforms);

        // Execute passes — each uses a dynamic offset into the packed buffer.
        let mut idx: u32 = 0;

        // Erase pass
        self.blur_pass(
            encoder,
            &constant_bg,
            idx * stride,
            &intermediate_bg,
            target,
            tex_width,
            tex_height,
            BlurPassMode::Erase,
        );
        idx += 1;

        // Restore pass
        if has_restore {
            self.blur_pass(
                encoder,
                &constant_bg,
                idx * stride,
                &source_bg,
                target,
                tex_width,
                tex_height,
                BlurPassMode::Additive,
            );
            idx += 1;
        }

        // Blur passes 1-5: ping-pong between source and intermediate
        // H: source→intermediate, V: inter→source, repeated, final H: source→inter
        let ping_pong: [(&wgpu::BindGroup, &wgpu::TextureView); 5] = [
            (&source_bg, intermediate_texture),
            (&intermediate_bg, source_texture),
            (&source_bg, intermediate_texture),
            (&intermediate_bg, source_texture),
            (&source_bg, intermediate_texture),
        ];
        for (src_bg, dst) in &ping_pong {
            self.blur_pass(
                encoder,
                &constant_bg,
                idx * stride,
                src_bg,
                dst,
                tex_width,
                tex_height,
                BlurPassMode::Intermediate,
            );
            idx += 1;
        }

        // Final V blur → target (additive)
        self.blur_pass(
            encoder,
            &constant_bg,
            idx * stride,
            &intermediate_bg,
            target,
            tex_width,
            tex_height,
            BlurPassMode::Additive,
        );
    }

    /// [`Self::render`] on halved copies of the backdrop: `levels` holds each level, smallest
    /// last, then a spare as large as the smallest. The source is only read, so the restore
    /// pass could run at any point.
    fn render_levels(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source_texture: &wgpu::TextureView,
        levels: &[&Level],
        target: &wgpu::TextureView,
        blur: &BackdropBlur,
        viewport: &Viewport,
    ) {
        let blurred = self.blur_levels(device, encoder, source_texture, levels, &[blur], viewport);

        let mut pass = begin_pass(encoder, target);
        for composite in &blurred {
            self.composite(&mut pass, composite);
        }
    }

    /// Blurs what `blurs` show of `source` on halved copies of it, all in the same passes: they
    /// must not reach each other, or be blurred as much.
    pub fn blur_levels(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        levels: &[&Level],
        blurs: &[&BackdropBlur],
        viewport: &Viewport,
    ) -> Vec<Composite> {
        let (chain, spare) = levels.split_at(levels.len() - 1);
        let sizes: Vec<_> = chain.iter().map(|level| level.size).collect();
        let source_bg = self.create_texture_bind_group(device, source);
        let level_bgs: Vec<_> = levels
            .iter()
            .map(|level| self.create_texture_bind_group(device, &level.view))
            .collect();
        let smallest = chain.len() - 1;

        // Each region's uniform blocks, and where its copies start among them.
        let regions: Vec<_> = blurs
            .iter()
            .map(|blur| {
                let uniforms = build_level_uniforms(
                    &PassGeometry::new(blur, viewport),
                    &sizes,
                    blur.fade_direction,
                    blur.fade_start,
                    blur.fade_end,
                    blur.alpha.clamp(0.0, 1.0),
                    blur.saturation.max(0.0),
                    self.srgb_flag(),
                );
                let copies = uniforms.len() - chain.len() - 7;
                let (constants, stride) = self.create_packed_uniforms(device, &uniforms);
                (constants, stride, copies as u32, uniforms.len() as u32)
            })
            .collect();

        let mut step = 0;
        let mut draw = |from: &wgpu::BindGroup, to: &Level| {
            let mut pass = begin_pass(encoder, &to.view);
            pass.set_viewport(
                0.0,
                0.0,
                to.size.width as f32,
                to.size.height as f32,
                0.0,
                1.0,
            );
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(1, from, &[]);
            for (constants, stride, copies, _) in &regions {
                pass.set_bind_group(0, constants, &[(copies + step) * stride]);
                crate::profile::draw_call();
                pass.draw(0..6, 0..1);
            }
            step += 1;
        };

        for (i, level) in chain.iter().enumerate() {
            let from = if i == 0 {
                &source_bg
            } else {
                &level_bgs[i - 1]
            };
            draw(from, level);
        }

        // Ping-pong between the smallest level and the spare, ending on the level.
        for direction in 0..6 {
            if direction % 2 == 0 {
                draw(&level_bgs[smallest], spare[0]);
            } else {
                draw(&level_bgs[chain.len()], chain[smallest]);
            }
        }

        regions
            .into_iter()
            .map(|(constants, stride, copies, count)| Composite {
                constants,
                stride,
                restores: copies == 2,
                last: count - 1,
                scene: source_bg.clone(),
                blurred: level_bgs[smallest].clone(),
            })
            .collect()
    }

    /// Draws a blurred backdrop in place of what is under it: the region is erased, what its
    /// fades leave of the scene is put back, and the blur is added.
    pub fn composite(&self, pass: &mut wgpu::RenderPass<'_>, composite: &Composite) {
        let Composite {
            constants,
            stride,
            restores,
            last,
            scene,
            blurred,
        } = composite;
        let mut draw = |pipeline: &wgpu::RenderPipeline, index: u32, source: &wgpu::BindGroup| {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, constants, &[index * stride]);
            pass.set_bind_group(1, source, &[]);
            crate::profile::draw_call();
            pass.draw(0..6, 0..1);
        };

        draw(&self.pipeline_erase, 0, scene);
        if *restores {
            draw(&self.pipeline_additive, 1, scene);
        }
        draw(&self.pipeline_additive, *last, blurred);
    }

    /// Copies (blits) content from source to destination using viewport.
    /// Uses the blur shader with radius=0 which acts as a simple copy.
    pub fn blit(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source_texture: &wgpu::TextureView,
        target: &wgpu::TextureView,
        viewport: &Viewport,
    ) {
        let physical_size = viewport.physical_size();
        self.blit_full(device, encoder, source_texture, target, physical_size);
    }

    /// Copies (blits) full content from source to destination.
    /// Uses the blur shader with radius=0 which acts as a simple copy.
    pub fn blit_full(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source_texture: &wgpu::TextureView,
        target: &wgpu::TextureView,
        physical_size: Size<u32>,
    ) {
        let tex_width = physical_size.width as f32;
        let tex_height = physical_size.height as f32;

        // Full screen bounds (normalized)
        let full_bounds = [0.0, 0.0, 1.0, 1.0];

        // A plain copy of the whole window: full weight, no filter. Both of
        // those are load-bearing — an alpha of 0 here would blit nothing, and a
        // saturation other than 1 would tint the entire frame.
        let uniforms = BlurUniforms {
            quad_bounds: full_bounds,
            clip_bounds: full_bounds,
            params: [0.0, 0.0, tex_width, tex_height],
            border_radius: [0.0; 4],
            fade_params: [1.0, 0.0, 1.0, 0.0],
            filter_params: [1.0, self.srgb_flag(), 0.0, 0.0],
            read_bounds: [0.0, 0.0, 1.0, 1.0],
        };

        let (constant_bg, _) = self.create_packed_uniforms(device, &[uniforms]);
        let source_bg = self.create_texture_bind_group(device, source_texture);

        self.blur_pass(
            encoder,
            &constant_bg,
            0,
            &source_bg,
            target,
            tex_width,
            tex_height,
            BlurPassMode::Intermediate,
        );
    }

    /// Copies (blits) a specific region from source to destination.
    /// Uses the blur shader with radius=0 which acts as a simple copy.
    pub fn blit_region(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source_texture: &wgpu::TextureView,
        target: &wgpu::TextureView,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        let physical_size = viewport.physical_size();
        let scale_factor = viewport.scale_factor();

        // Calculate normalized bounds
        let scaled_bounds = *bounds * scale_factor;
        let normalized_bounds = [
            scaled_bounds.x / physical_size.width as f32,
            scaled_bounds.y / physical_size.height as f32,
            scaled_bounds.width / physical_size.width as f32,
            scaled_bounds.height / physical_size.height as f32,
        ];

        let tex_width = physical_size.width as f32;
        let tex_height = physical_size.height as f32;

        log::debug!(
            "blit_region: bounds=({:.2}, {:.2}, {:.2}, {:.2})",
            normalized_bounds[0],
            normalized_bounds[1],
            normalized_bounds[2],
            normalized_bounds[3]
        );

        // Use blur pass with radius=0 to just copy the region
        let uniforms = BlurUniforms {
            quad_bounds: normalized_bounds,
            clip_bounds: normalized_bounds,
            params: [0.0, 0.0, tex_width, tex_height],
            border_radius: [0.0; 4],
            fade_params: [1.0, 0.0, 1.0, 0.0],
            filter_params: [1.0, self.srgb_flag(), 0.0, 0.0],
            read_bounds: [0.0, 0.0, 1.0, 1.0],
        };

        let (constant_bg, _) = self.create_packed_uniforms(device, &[uniforms]);
        let source_bg = self.create_texture_bind_group(device, source_texture);

        self.blur_pass(
            encoder,
            &constant_bg,
            0,
            &source_bg,
            target,
            tex_width,
            tex_height,
            BlurPassMode::Intermediate,
        );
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

    /// How many effects it recorded this frame.
    #[cfg(feature = "css")]
    pub(crate) fn recorded(&self) -> usize {
        self.regions.len() + self.post_blur_content.len()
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

/// Where [`Pipeline::render`] blurs a region.
#[derive(Debug)]
pub enum Scratch<'a> {
    /// A texture as large as the frame, which the passes ping-pong with the source.
    Full(&'a wgpu::TextureView),
    /// Halved copies of the backdrop, smallest last, then a spare as large as the smallest.
    Levels(Vec<&'a Level>),
}

/// A backdrop halved one or more times.
#[derive(Debug)]
pub struct Level {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: Size<u32>,
}

impl Level {
    fn new(device: &wgpu::Device, size: Size<u32>, format: wgpu::TextureFormat) -> Self {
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

        Self {
            _texture: texture,
            view,
            size,
        }
    }
}

/// Texture cache for blur operations.
///
/// Maintains intermediate textures needed for two-pass blur.
#[derive(Debug)]
pub struct TextureCache {
    /// Intermediate texture for blur passes
    intermediate: Option<(wgpu::Texture, wgpu::TextureView, Size<u32>)>,
    /// Copy of the scene before blur regions
    scene_copy: Option<(wgpu::Texture, wgpu::TextureView, Size<u32>)>,
    /// Ping-pong target used when blur surfaces stack.
    composite: Option<(wgpu::Texture, wgpu::TextureView, Size<u32>)>,
    /// The frame size the levels below were made for.
    levels_size: Size<u32>,
    /// The backdrop halved once, twice, and so on, made as blurs need them.
    levels: Vec<Level>,
    /// For each level, a spare of its size for the box passes, made as blurs need them.
    spares: Vec<Option<Level>>,
}

impl TextureCache {
    /// Creates a new texture cache.
    pub fn new() -> Self {
        Self {
            intermediate: None,
            scene_copy: None,
            composite: None,
            levels_size: Size::new(0, 0),
            levels: Vec::new(),
            spares: Vec::new(),
        }
    }

    /// Where a blur of a frame of `size` is drawn, halving its backdrop `levels` times
    /// (see [`levels`]).
    pub fn scratch(
        &mut self,
        device: &wgpu::Device,
        size: Size<u32>,
        format: wgpu::TextureFormat,
        levels: usize,
    ) -> Scratch<'_> {
        if levels == 0 {
            return Scratch::Full(self.get_intermediate(device, size, format));
        }

        if self.levels_size != size {
            self.levels.clear();
            self.spares.clear();
            self.levels_size = size;
        }
        while self.levels.len() < levels {
            let level = level_size(size, self.levels.len() + 1);
            self.levels.push(Level::new(device, level, format));
            self.spares.push(None);
        }
        let spare = self.spares[levels - 1]
            .get_or_insert_with(|| Level::new(device, level_size(size, levels), format));

        Scratch::Levels(
            self.levels[..levels]
                .iter()
                .chain(std::iter::once(&*spare))
                .collect(),
        )
    }

    /// Gets or creates the intermediate texture for blur passes.
    /// Texture is recreated if size doesn't match exactly (blur requires 1:1 pixel mapping).
    pub fn get_intermediate(
        &mut self,
        device: &wgpu::Device,
        size: Size<u32>,
        format: wgpu::TextureFormat,
    ) -> &wgpu::TextureView {
        // Blur requires exact 1:1 pixel mapping - recreate if size doesn't match
        let needs_resize = self
            .intermediate
            .as_ref()
            .is_none_or(|(_, _, s)| s.width != size.width || s.height != size.height);

        if needs_resize {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("iced_wgpu.blur.intermediate_texture"),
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
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });

            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.intermediate = Some((texture, view, size));
        }

        &self.intermediate.as_ref().unwrap().1
    }

    /// Gets or creates a texture to copy the scene for blurring.
    /// Texture is recreated if size doesn't match exactly (blur requires 1:1 pixel mapping).
    pub fn get_scene_copy(
        &mut self,
        device: &wgpu::Device,
        size: Size<u32>,
        format: wgpu::TextureFormat,
    ) -> &wgpu::TextureView {
        // Blur requires exact 1:1 pixel mapping - recreate if size doesn't match
        let needs_resize = self
            .scene_copy
            .as_ref()
            .is_none_or(|(_, _, s)| s.width != size.width || s.height != size.height);

        if needs_resize {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("iced_wgpu.blur.scene_copy_texture"),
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
            self.scene_copy = Some((texture, view, size));
        }

        &self.scene_copy.as_ref().unwrap().1
    }

    /// Gets the raw scene copy texture for copy operations.
    pub fn get_scene_copy_texture(&self) -> Option<&wgpu::Texture> {
        self.scene_copy.as_ref().map(|(t, _, _)| t)
    }

    /// Gets or creates the second full-scene texture used for stacked blurs.
    pub fn get_composite(
        &mut self,
        device: &wgpu::Device,
        size: Size<u32>,
        format: wgpu::TextureFormat,
    ) -> &wgpu::TextureView {
        let needs_resize = self
            .composite
            .as_ref()
            .is_none_or(|(_, _, s)| s.width != size.width || s.height != size.height);

        if needs_resize {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("iced_wgpu.blur.composite_texture"),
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
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });

            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.composite = Some((texture, view, size));
        }

        &self.composite.as_ref().unwrap().1
    }

    /// Gets the raw stacked-blur composite texture.
    pub fn get_composite_texture(&self) -> Option<&wgpu::Texture> {
        self.composite.as_ref().map(|(texture, _, _)| texture)
    }

    /// Gets or creates both intermediate and scene copy textures, returning their views.
    ///
    /// This method ensures both textures exist and returns their views together,
    /// avoiding borrow checker issues when both are needed simultaneously.
    pub fn get_blur_textures(
        &mut self,
        device: &wgpu::Device,
        size: Size<u32>,
        format: wgpu::TextureFormat,
    ) -> (&wgpu::TextureView, &wgpu::TextureView) {
        // Ensure intermediate texture exists (exact match required for blur)
        let needs_intermediate_resize = self
            .intermediate
            .as_ref()
            .is_none_or(|(_, _, s)| s.width != size.width || s.height != size.height);

        if needs_intermediate_resize {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("iced_wgpu.blur.intermediate_texture"),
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
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });

            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.intermediate = Some((texture, view, size));
        }

        // Ensure scene_copy texture exists (exact match required for blur)
        let needs_scene_copy_resize = self
            .scene_copy
            .as_ref()
            .is_none_or(|(_, _, s)| s.width != size.width || s.height != size.height);

        if needs_scene_copy_resize {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("iced_wgpu.blur.scene_copy_texture"),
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
            self.scene_copy = Some((texture, view, size));
        }

        // Now both are guaranteed to exist, return references
        (
            &self.scene_copy.as_ref().unwrap().1,
            &self.intermediate.as_ref().unwrap().1,
        )
    }
}

impl Default for TextureCache {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BackdropBlur, BlurUniforms, PassGeometry, State, build_level_uniforms, build_uniforms,
        clamp_border_radii, level_size, levels, restores,
    };
    use crate::core::{Rectangle, Size};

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

    fn geometry() -> PassGeometry {
        PassGeometry {
            quad_bounds: [0.1, 0.1, 0.4, 0.4],
            clip_bounds: [0.2, 0.2, 0.2, 0.2],
            border_radius: [8.0; 4],
            tex_width: 1920.0,
            tex_height: 1080.0,
            total_radius: 40.0,
            read_bounds: None,
        }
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

    #[test]
    fn the_uniform_block_is_the_size_the_shader_reads() {
        // WGSL rounds a uniform struct up to a multiple of 16, and
        // `min_binding_size` is derived from the Rust size. A mismatch is not a
        // compile error — it is a wgpu validation panic on the first blurred
        // frame, which is why this is asserted rather than trusted.
        assert_eq!(std::mem::size_of::<BlurUniforms>(), 112);
        assert_eq!(std::mem::size_of::<BlurUniforms>() % 16, 0);
    }

    #[test]
    fn only_the_final_pass_saturates() {
        // The property the whole design rests on. The five ping-pong passes
        // feed each other, so an amount leaking into them compounds: 1.8 would
        // arrive as 1.8^6 ≈ 34. Every block but the last must be exactly 1.0.
        let uniforms = build_uniforms(&geometry(), 0, 1.0, 1.0, 1.0, 1.8, 0.0);

        let (last, rest) = uniforms.split_last().expect("at least one pass");

        assert!(
            (last.filter_params[0] - 1.8).abs() < f32::EPSILON,
            "the final pass should carry the requested amount"
        );
        for (index, pass) in rest.iter().enumerate() {
            assert!(
                (pass.filter_params[0] - 1.0).abs() < f32::EPSILON,
                "pass {index} saturates, and it must not — it feeds a later pass"
            );
        }
    }

    #[test]
    fn an_untouched_saturation_leaves_every_pass_at_identity() {
        // The compatibility guarantee: with saturation defaulted, the uniform
        // stream is what it always was, so the frame is unchanged.
        let uniforms = build_uniforms(&geometry(), 0, 1.0, 1.0, 1.0, 1.0, 0.0);

        assert!(
            uniforms
                .iter()
                .all(|pass| (pass.filter_params[0] - 1.0).abs() < f32::EPSILON),
            "a default saturation must not perturb any pass"
        );
    }

    #[test]
    fn the_srgb_flag_reaches_every_pass() {
        // Whichever pass ends up filtering, it has to know which space it is
        // working in — so the flag is not something only the last block gets.
        let uniforms = build_uniforms(&geometry(), 0, 1.0, 1.0, 1.0, 1.0, 1.0);

        assert!(
            uniforms
                .iter()
                .all(|pass| (pass.filter_params[1] - 1.0).abs() < f32::EPSILON)
        );
    }

    #[test]
    fn a_fully_faded_region_still_restores_what_the_erase_took() {
        // Without the alpha term in `restores`, a region at partial opacity
        // with no directional fade would erase itself and put nothing back — a
        // transparent hole punched in the window, which is much worse than the
        // popping this fixes.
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

        let faded = build_uniforms(&geometry(), 0, 1.0, 1.0, 0.5, 1.0, 0.0);
        let full = build_uniforms(&geometry(), 0, 1.0, 1.0, 1.0, 1.0, 0.0);
        assert_eq!(faded.len(), full.len() + 1);
    }

    #[test]
    fn the_region_alpha_rides_on_the_crossfade_pair_only() {
        // The erase and the ping-pong passes are not part of the crossfade;
        // they must stay at full weight or they render nothing at all.
        let uniforms = build_uniforms(&geometry(), 0, 1.0, 1.0, 0.25, 1.0, 0.0);

        let restore = &uniforms[1];
        let final_pass = uniforms.last().expect("at least one pass");

        assert!((restore.fade_params[2] - 0.25).abs() < f32::EPSILON);
        assert!(
            (restore.fade_params[1] - 1.0).abs() < f32::EPSILON,
            "inverted"
        );
        assert!((final_pass.fade_params[2] - 0.25).abs() < f32::EPSILON);

        assert!((uniforms[0].fade_params[2] - 1.0).abs() < f32::EPSILON);
        for pass in &uniforms[2..uniforms.len() - 1] {
            assert!(
                (pass.fade_params[2] - 1.0).abs() < f32::EPSILON,
                "an intermediate pass at partial weight renders nothing"
            );
        }
    }

    #[test]
    fn directional_fade_parameters_reach_the_crossfade_pair() {
        let uniforms = build_uniforms(&geometry(), 1, 0.0, 0.68, 1.0, 1.0, 0.0);
        let restore = &uniforms[1];
        let final_pass = uniforms.last().expect("at least one pass");

        for pass in [restore, final_pass] {
            assert!((pass.fade_params[0] - 0.0).abs() < f32::EPSILON);
            assert!((pass.fade_params[3] - 0.68).abs() < f32::EPSILON);
            assert!((pass.filter_params[2] - 1.0).abs() < f32::EPSILON);
        }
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

    #[test]
    fn a_halved_blur_copies_each_level_then_blurs_the_smallest_six_times() {
        let geometry = geometry();
        let sizes = [Size::new(960, 540), Size::new(480, 270)];
        let uniforms = build_level_uniforms(&geometry, &sizes, 0, 1.0, 1.0, 0.5, 1.4, 0.0);

        // Erase, restore, two copies, six box passes, final.
        assert_eq!(uniforms.len(), 11);

        let copies = &uniforms[2..4];
        for (copy, size) in copies.iter().zip(sizes) {
            assert_eq!(
                copy.params,
                [0.0, 0.0, size.width as f32, size.height as f32]
            );
            assert_eq!(copy.quad_bounds, geometry.quad_bounds);
        }

        let boxes = &uniforms[4..10];
        for (i, pass) in boxes.iter().enumerate() {
            assert_eq!(pass.params, [10.0, (i % 2) as f32, 480.0, 270.0]);
        }

        let last = uniforms.last().unwrap();
        assert_eq!(
            last.quad_bounds, geometry.clip_bounds,
            "what the erase pass cleared"
        );
        assert_eq!(last.params, [0.0, 0.0, 1920.0, 1080.0]);
        assert_eq!(last.fade_params[2], 0.5);
    }

    #[test]
    fn a_halved_blur_saturates_once_on_the_final_pass() {
        let sizes = [Size::new(960, 540)];
        let uniforms = build_level_uniforms(&geometry(), &sizes, 0, 1.0, 1.0, 1.0, 1.4, 0.0);
        let (last, rest) = uniforms.split_last().unwrap();

        assert_eq!(last.filter_params[0], 1.4);
        assert!(rest.iter().all(|pass| pass.filter_params[0] == 1.0));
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
