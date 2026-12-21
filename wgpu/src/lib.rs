//! A [`wgpu`] renderer for [Iced].
//!
//! ![The native path of the Iced ecosystem](https://github.com/iced-rs/iced/blob/0525d76ff94e828b7b21634fa94a747022001c83/docs/graphs/native.png?raw=true)
//!
//! [`wgpu`] supports most modern graphics backends: Vulkan, Metal, DX11, and
//! DX12 (OpenGL and WebGL are still WIP). Additionally, it will support the
//! incoming [WebGPU API].
//!
//! Currently, `iced_wgpu` supports the following primitives:
//! - Text, which is rendered using [`glyphon`].
//! - Quads or rectangles, with rounded borders and a solid background color.
//! - Clip areas, useful to implement scrollables or hide overflowing content.
//! - Images and SVG, loaded from memory or the file system.
//! - Meshes of triangles, useful to draw geometry freely.
//!
//! [Iced]: https://github.com/iced-rs/iced
//! [`wgpu`]: https://github.com/gfx-rs/wgpu-rs
//! [WebGPU API]: https://gpuweb.github.io/gpuweb/
//! [`glyphon`]: https://github.com/grovesNL/glyphon
#![doc(
    html_logo_url = "https://raw.githubusercontent.com/iced-rs/iced/9ab6923e943f784985e9ef9ca28b10278297225d/docs/logo.svg"
)]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![allow(missing_docs)]
pub mod blur;
pub mod cached_draw;
pub mod cached_scale;
pub mod gradient_fade;
pub mod health;
pub mod layer;
pub mod primitive;
pub mod profile;
pub mod settings;
pub mod window;

#[cfg(feature = "geometry")]
pub mod geometry;

mod blend;
mod buffer;
mod color;
#[cfg(feature = "css")]
mod direct;
#[cfg(not(feature = "css"))]
mod direct {
    //! Without `css` no group is drawn straight through its matrix.
    impl crate::Renderer {
        pub(crate) fn warps(
            &mut self,
            _tracks_layers: bool,
            _viewport: &crate::graphics::Viewport,
        ) -> Vec<Option<crate::quad::Warp>> {
            Vec::new()
        }
    }
}
mod damage;
mod engine;
mod filter;
mod glass;
mod group;
#[cfg(feature = "css")]
mod in_place;
mod ink;
mod metal;
mod pipeline_cache;
mod quad;
mod raster;
mod shader;
mod sheet;
mod text;
mod triangle;

#[cfg(any(feature = "image", feature = "svg"))]
#[path = "image/mod.rs"]
mod image;

#[cfg(not(any(feature = "image", feature = "svg")))]
#[path = "image/null.rs"]
mod image;

#[cfg(test)]
mod blur_tests;
#[cfg(test)]
mod cached_tests;
#[cfg(test)]
mod capture_tests;
#[cfg(test)]
mod damage_tests;
#[cfg(test)]
mod glass_tests;
#[cfg(test)]
mod ground_tests;
#[cfg(test)]
mod health_tests;
#[cfg(all(test, feature = "image"))]
mod image_edge_tests;
#[cfg(all(test, feature = "image", feature = "svg"))]
mod image_order_tests;
#[cfg(all(test, feature = "image"))]
mod image_rotation_tests;
#[cfg(all(test, feature = "image"))]
mod image_turn_tests;
#[cfg(all(test, feature = "css", feature = "image"))]
mod in_place_tests;
#[cfg(test)]
mod mesh_tests;
#[cfg(test)]
mod opacity_tests;
#[cfg(test)]
mod pass_tests;
#[cfg(all(test, feature = "profile"))]
mod profile_tests;
#[cfg(test)]
mod quad_buffer_tests;
#[cfg(test)]
mod refused_tests;
#[cfg(test)]
mod text_clip_tests;
#[cfg(test)]
mod warm_tests;

use buffer::Buffer;

use iced_debug as debug;
pub use iced_graphics as graphics;
pub use iced_graphics::core;

pub use wgpu;

pub use engine::Engine;
pub use health::Health;
pub use layer::Layer;
pub use primitive::Primitive;
pub use settings::Settings;

#[cfg(feature = "geometry")]
pub use geometry::Geometry;

use crate::core::renderer;
use crate::core::{
    Background, Color, Font, Pixels, Point, Rectangle, Size, Transformation, Vector,
};
use crate::graphics::cached::{self, Take};
use crate::graphics::mesh;
use crate::graphics::text::{Editor, Paragraph};
use crate::graphics::{Shell, Viewport};

/// A [`wgpu`] graphics renderer for [`iced`].
///
/// [`wgpu`]: https://github.com/gfx-rs/wgpu-rs
/// [`iced`]: https://github.com/iced-rs/iced
pub struct Renderer {
    engine: Engine,
    /// The labels pushed and not popped yet, for the frame profiler.
    #[cfg(feature = "profile")]
    labels: Vec<core::profile::Label>,

    default_font: Font,
    default_text_size: Pixels,
    layers: layer::Stack,
    scale_factor: Option<f32>,
    /// The leading solids of the first layer that the next frame clears to instead of
    /// drawing, and their color; see `quad::Batch::ground`.
    ground: Option<(usize, graphics::color::Packed)>,
    /// Draws the ground as quads, for tests that compare.
    #[cfg(test)]
    keep_ground: bool,
    /// Composites every group where its layers come, for tests that compare.
    #[cfg(test)]
    keep_groups: bool,
    /// How many solids the last frame left out for its ground.
    #[cfg(test)]
    ground_skipped: usize,
    /// Where the last frame was drawn again, when not all of it was.
    #[cfg(test)]
    drawn_region: Option<Rectangle>,
    /// Whether this frame holds nothing that keeps it from being drawn in part.
    plain: bool,
    /// How many CSS scopes the quads drawn now are in.
    css: core::css::Only<usize>,
    groups: graphics::opacity::Groups,
    /// How many effects were recorded when each open group started.
    #[cfg(feature = "css")]
    effects_before: Vec<usize>,
    group_pool: group::Pool,
    /// For each picture drawn straight onto the target below, where it can
    /// draw there.
    direct: Vec<Option<Rectangle<u32>>>,
    /// For each picture, around what its layers draw, in its lengths.
    outlines: Vec<Option<Rectangle>>,
    /// The glass of the frame, and what the next ones reuse of it.
    glass: glass::State,
    /// The layouts of cached text the outlines measure.
    #[cfg(feature = "css")]
    outline_text: graphics::text::Cache,

    quad: quad::State,
    /// Quads rendered after text (e.g. strikethrough), kept in a separate
    /// accumulator so they can be drawn in a post-text pass.
    overlay_quad: quad::State,
    triangle: triangle::State,
    text: text::State,
    text_viewport: text::Viewport,

    #[cfg(any(feature = "svg", feature = "image"))]
    image: image::State,

    // TODO: Centralize all the image feature handling
    #[cfg(any(feature = "svg", feature = "image"))]
    image_cache: std::cell::RefCell<image::Cache>,

    /// Gradient fade state for offscreen rendering
    gradient_fade: gradient_fade::State,

    /// Cached scale state for GPU-accelerated scale animations
    cached_scale_state: cached_scale::State,

    /// Cached draw state for persistent offscreen texture caching
    cached_draw_state: cached_draw::State,
    /// For each open group while groups cannot be composited, whether it is too faded to see.
    unseen: Vec<bool>,

    /// Backdrop blur state
    blur_state: blur::State,
    /// Backdrop blur texture cache
    blur_cache: blur::TextureCache,
    /// Whether wide blurs run on a halved backdrop (see [`blur::levels`]).
    blur_halving: blur::Halving,

    staging_belt: wgpu::util::StagingBelt,
    /// The belt's chunks went out with a frame the raster thread submits, and are recalled
    /// once it has.
    recall_belt: bool,
    /// What [`Renderer::render_offscreen`] draws into, kept while the size stays.
    offscreen: Option<wgpu::Texture>,
    /// The frame [`Renderer::submit_offscreen`] last handed to the GPU, until it is waited for.
    in_flight: Option<wgpu::SubmissionIndex>,
    /// What a window's frames are drawn into and copied from, kept while the size stays,
    /// so a frame draws again only what changed.
    kept: Option<wgpu::Texture>,
    /// The kept texture the next frame is drawn into.
    keep: Option<damage::Target>,
    /// What the frame in a kept texture was drawn from.
    history: Option<damage::History>,
    /// The glass of the kept frame without what is over it, while that frame stays.
    backdrops: Option<blur::Backdrops>,
    /// Whether this frame is drawn whole and kept, with its glass.
    keeps_backdrops: bool,
    /// The region whose content alone this frame draws again, and its layers.
    over_glass: Option<blur::Over>,
    /// Around where the frame being drawn is drawn again, in physical pixels; all of it
    /// when `None`.
    region: Option<Rectangle>,
    /// The parts of the frame drawn again inside `region`, which do not overlap.
    parts: Vec<Rectangle>,
    /// For each layer, around what it draws, in physical pixels: the parts it is drawn in.
    reach: Vec<Option<Rectangle>>,
}

/// How many textures a frame draws groups on ahead of itself: each is the size of the frame
/// and lives until the frame is drawn. Groups that do not overlap on the frame share one.
const MAX_LIFTED: usize = 4;

/// A group drawn on a texture ahead of the frame.
struct Lifted {
    region: graphics::opacity::Region,
    /// Where its layers draw on the frame, in physical pixels; the whole frame when it is
    /// stretched.
    extent: Rectangle<u32>,
    /// The texture it is drawn on; None when it draws nothing on the frame.
    target: Option<usize>,
}

/// What composites a group onto the target below it.
fn compositor<'a>(
    engine: &'a Engine,
    groups: &'a graphics::opacity::Groups,
    direct: &'a [Option<Rectangle<u32>>],
    outlines: &'a [Option<Rectangle>],
    glass: &'a glass::State,
    viewport: &'a Viewport,
) -> group::Compositor<'a> {
    group::Compositor {
        device: &engine.device,
        format: engine.format,
        engine,
        pictures: groups.pictures(),
        direct,
        outlines,
        glass,
        viewport,
    }
}

fn content_for_blur_region(
    region: &blur::BlurRegion,
    content: &[blur::PostBlurContent],
    layer_count: usize,
) -> Option<blur::PostBlurContent> {
    content
        .iter()
        .filter(|content| content.start_layer == region.layer_index)
        .min_by_key(|content| {
            content
                .end_layer
                .unwrap_or(layer_count)
                .saturating_sub(content.start_layer)
        })
        .cloned()
}

/// The parts of `content` drawn before layer `below`.
fn post_blur_below(content: &[blur::PostBlurContent], below: usize) -> Vec<blur::PostBlurContent> {
    content
        .iter()
        .filter(|content| content.start_layer < below)
        .map(|content| blur::PostBlurContent {
            end_layer: Some(content.end_layer.map_or(below, |end| end.min(below))),
            ..content.clone()
        })
        .collect()
}

fn mark_post_blur_layers(
    content: &blur::PostBlurContent,
    layer_count: usize,
    rendered: &mut [bool],
) {
    let tracked_layer_count = layer_count.min(rendered.len());
    let end = content
        .end_layer
        .unwrap_or(tracked_layer_count)
        .min(tracked_layer_count);
    rendered[content.start_layer.min(end)..end].fill(true);
}

/// An opaque `color` as an 8-bit target stores it. A GPU rounds a color between two levels
/// one way when it clears to it and the other when it draws it.
fn stored(color: graphics::color::Packed) -> graphics::color::Packed {
    let [r, g, b, a] = color.components();
    if a < 1.0 {
        return color;
    }
    let color = if graphics::color::GAMMA_CORRECTION {
        Color::from_linear_rgba(r, g, b, 1.0)
    } else {
        Color::from_rgb(r, g, b)
    };
    let [r, g, b, _] = color.into_rgba8();

    graphics::color::pack(Color::from_rgb8(r, g, b))
}

impl Renderer {
    pub fn new(engine: Engine, default_font: Font, default_text_size: Pixels) -> Self {
        Self {
            #[cfg(feature = "profile")]
            labels: Vec::new(),
            default_font,
            default_text_size,
            layers: layer::Stack::new(),
            scale_factor: None,
            css: core::css::Only::default(),
            groups: graphics::opacity::Groups::new(),
            #[cfg(feature = "css")]
            effects_before: Vec::new(),
            group_pool: group::Pool::default(),
            direct: Vec::new(),
            outlines: Vec::new(),
            glass: glass::State::default(),
            #[cfg(feature = "css")]
            outline_text: graphics::text::Cache::new(),

            quad: quad::State::new(),
            overlay_quad: quad::State::new(),
            triangle: triangle::State::new(&engine.device, &engine.triangle_pipeline),
            text: text::State::new(),
            text_viewport: engine.text_pipeline.create_viewport(&engine.device),

            #[cfg(any(feature = "svg", feature = "image"))]
            image: image::State::new(),

            #[cfg(any(feature = "svg", feature = "image"))]
            image_cache: std::cell::RefCell::new(engine.create_image_cache()),

            gradient_fade: gradient_fade::State::new(),

            cached_scale_state: cached_scale::State::new(),

            cached_draw_state: cached_draw::State::default(),
            unseen: Vec::new(),

            blur_state: blur::State::new(),
            blur_cache: blur::TextureCache::new(),
            // Only where a full-resolution blur was measured too slow: on a phone.
            blur_halving: if cfg!(target_os = "android") {
                blur::Halving::Fully
            } else if cfg!(target_os = "ios") {
                blur::Halving::Once
            } else {
                blur::Halving::Never
            },

            // TODO: Resize belt smartly (?)
            // It would be great if the `StagingBelt` API exposed methods
            // for introspection to detect when a resize may be worth it.
            staging_belt: wgpu::util::StagingBelt::new(
                engine.device.clone(),
                buffer::MAX_WRITE_SIZE as u64,
            ),
            recall_belt: false,
            offscreen: None,
            in_flight: None,
            kept: None,
            keep: None,
            history: None,
            backdrops: None,
            keeps_backdrops: false,
            over_glass: None,
            region: None,
            parts: Vec::new(),
            reach: Vec::new(),
            ground: None,
            #[cfg(test)]
            keep_ground: false,
            #[cfg(test)]
            keep_groups: false,
            #[cfg(test)]
            ground_skipped: 0,
            #[cfg(test)]
            drawn_region: None,
            plain: false,

            engine,
        }
    }

    /// Gives the layer just started the innermost label, for the frame profiler.
    #[inline]
    fn label_layer(&mut self) {
        #[cfg(feature = "profile")]
        if let Some(label) = self.labels.last().copied() {
            self.layers.current_mut().0.label = Some(label);
        }
    }

    /// The errors and loss of this renderer's device.
    pub fn health(&self) -> &std::sync::Arc<Health> {
        self.engine.health()
    }

    /// Frees the GPU memory kept between frames for effects, after the device ran out.
    ///
    /// Blur and opacity group textures and upload chunks are allocated again by
    /// the frames that need them. Cached content has to be captured again.
    pub fn release_memory(&mut self) {
        self.engine.raster.wait();
        self.recall_belt = false;
        self.blur_cache = blur::TextureCache::new();
        self.group_pool = group::Pool::default();
        self.glass = glass::State::default();
        self.cached_draw_state.release();
        self.forget_frame();
        self.kept = None;
        self.backdrops = None;
        self.offscreen = None;
        self.staging_belt =
            wgpu::util::StagingBelt::new(self.engine.device.clone(), buffer::MAX_WRITE_SIZE as u64);
        self.engine.trim();

        #[cfg(any(feature = "svg", feature = "image"))]
        self.image_cache.borrow_mut().trim();
    }

    /// Draws the next frame whole: the last one may not have reached the kept texture.
    pub(crate) fn forget_frame(&mut self) {
        self.history = None;
    }

    /// Scales each primitive of a group that held a backdrop and so could not
    /// be composited.
    fn scale_group(&mut self, scaled: graphics::opacity::Scaled) {
        let layers = self.layers.as_mut_slice();
        let end = scaled.end.min(layers.len());
        let start = scaled.start.min(end);

        for (index, layer) in layers.iter_mut().enumerate().take(end).skip(start) {
            // The capture stays as it is, and its place fades.
            if self.cached_draw_state.holds_apart(0, index) {
                continue;
            }
            if let Some(cached) = &mut layer.cached {
                cached.opacity *= scaled.opacity;
            }
            layer.quads.scale_opacity(scaled.opacity);
            layer.overlay_quads.scale_opacity(scaled.opacity);
            for item in &mut layer.text {
                if let text::Item::Group { text, .. } = item {
                    for text in text {
                        text.scale_opacity(scaled.opacity);
                    }
                }
            }
            #[cfg(any(feature = "svg", feature = "image"))]
            for image in &mut layer.images {
                image.scale_opacity(scaled.opacity);
            }
        }

        self.blur_state
            .scale_regions(scaled.start, scaled.end, scaled.opacity);
    }

    #[allow(unused_variables)]
    fn draw(
        &mut self,
        clear_color: Option<Color>,
        target: &wgpu::TextureView,
        target_texture: Option<&wgpu::Texture>,
        viewport: &Viewport,
    ) -> wgpu::CommandEncoder {
        // Writes to the queue now would go out with the frame in flight.
        self.engine.raster.wait();
        self.group_pool.trim(self.glass.held());
        self.cached_draw_state.trim();

        if std::mem::take(&mut self.recall_belt) {
            self.staging_belt.recall();
        }

        let mut encoder =
            self.engine
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("iced_wgpu encoder"),
                });
        profile::begin(&self.engine.device, &self.engine.queue);

        let keep = self.keep.take();
        if keep == Some(damage::Target::Window) {
            self.keep_window_texture(target_texture.expect("Window frame"));
        }

        self.prepare(&mut encoder, viewport, keep, clear_color);
        #[cfg(test)]
        {
            self.drawn_region = self.region;
        }

        // Nothing changed: the kept texture holds this frame already.
        if self
            .region
            .is_some_and(|region| region.width < 1.0 || region.height < 1.0)
        {
            if keep == Some(damage::Target::Window) {
                self.copy_kept(&mut encoder, target_texture.expect("Window frame"));
            }
            self.region = None;
            self.trim_frame();
            profile::damaged(0);
            profile::end(&mut encoder);
            return encoder;
        }

        // A frame kept for the next one is drawn into the kept texture, and copied onto
        // the window's.
        let window = (keep == Some(damage::Target::Window)
            && self.history.as_ref().is_some_and(|history| history.held))
        .then(|| self.kept.clone())
        .flatten();
        let window_view = window
            .as_ref()
            .map(|texture| texture.create_view(&wgpu::TextureViewDescriptor::default()));
        let window_frame = target_texture;
        let (target, target_texture) = match (&window, &window_view) {
            (Some(texture), Some(view)) => (view, Some(texture)),
            _ => (target, target_texture),
        };
        profile::target(target_texture);
        profile::damaged(self.region.map_or_else(
            || u64::from(viewport.physical_width()) * u64::from(viewport.physical_height()),
            |region| (region.width.max(0.0) * region.height.max(0.0)) as u64,
        ));

        // Platform-specific blur handling:
        // - Native: render to swapchain, copy from swapchain, blur (COPY_SRC supported)
        // - WASM: render to offscreen texture, blur from that (no COPY_SRC on swapchain)
        // Without its pipeline a backdrop blur draws plain, and nothing can be copied offscreen.
        let needs_blur = self.blur_state.has_regions() || self.groups.reads_frame();
        let blurs = needs_blur && self.engine.blur_pipeline().is_some();
        if needs_blur && !blurs {
            self.blur_state.clear();
        }

        #[cfg(target_arch = "wasm32")]
        {
            if blurs {
                // WASM path: render background to scene_copy, blur, then render to swapchain
                self.draw_with_offscreen_blur(&mut encoder, target, clear_color, viewport);
            } else {
                // No blur needed, render directly to swapchain
                self.render(&mut encoder, target, clear_color, viewport);
            }
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            // A frame that cannot be a copy source (any GL surface) is blurred
            // offscreen, as on WebGL; copying from it is a validation error.
            // So is one that a group blends with, which is sampled too.
            let blends = blurs && self.groups.reads_frame();
            let copyable = target_texture
                .is_some_and(|texture| texture.usage().contains(wgpu::TextureUsages::COPY_SRC));
            if (self.blur_state.has_regions() && !copyable) || blends {
                self.draw_with_offscreen_blur(&mut encoder, target, clear_color, viewport);
            } else {
                // Render to the swapchain (gradient fades applied inline at
                // the correct z-position during render), then blur.
                if let Some(over) = &self.over_glass
                    && let Some((backdrops, texture)) = self.backdrops.as_ref().zip(target_texture)
                {
                    for (part, region) in self.parts.iter().zip(&over.on) {
                        if let Some(part) = part.snap() {
                            backdrops.put_back(*region, part, texture, &mut encoder);
                        }
                    }
                }
                self.render(&mut encoder, target, clear_color, viewport);
                self.apply_backdrop_blurs(&mut encoder, target, target_texture, viewport);
            }
        }

        // Process gradient fade regions after main render (WASM no-blur path only;
        // blur path handles gradient fades inside draw_with_offscreen_blur)
        #[cfg(target_arch = "wasm32")]
        self.apply_gradient_fades(&mut encoder, target, viewport);

        if window.is_some() {
            self.copy_kept(&mut encoder, window_frame.expect("Window frame"));
        }
        self.region = None;
        self.trim_frame();
        profile::end(&mut encoder);

        encoder
    }

    /// Keeps a texture like the window's `frame` to draw its frames into.
    fn keep_window_texture(&mut self, frame: &wgpu::Texture) {
        if self
            .kept
            .as_ref()
            .is_some_and(|kept| kept.size() == frame.size() && kept.format() == frame.format())
        {
            return;
        }

        self.kept = Some(self.engine.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("iced_wgpu.kept_frame"),
            size: frame.size(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: frame.format(),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        }));
        self.history = None;
    }

    /// Copies the kept frame onto the window's.
    fn copy_kept(&self, encoder: &mut wgpu::CommandEncoder, frame: &wgpu::Texture) {
        if let Some(kept) = &self.kept {
            encoder.copy_texture_to_texture(
                kept.as_image_copy(),
                frame.as_image_copy(),
                frame.size(),
            );
        }
    }

    fn trim_frame(&mut self) {
        self.glass
            .keep(self.groups.pictures(), &mut self.group_pool);
        self.quad.trim();
        self.overlay_quad.trim();
        self.triangle.trim();
        self.text.trim();
        // What was left out is drawn once there is room, though it did not change.
        if self.text.take_overflowed() {
            self.forget_frame();
        }

        // TODO: Provide window id (?)
        self.engine.trim();

        #[cfg(any(feature = "svg", feature = "image"))]
        {
            self.image.trim();
            self.image_cache.borrow_mut().trim();
        }
    }

    pub fn present(
        &mut self,
        clear_color: Option<Color>,
        _format: wgpu::TextureFormat,
        frame: &wgpu::TextureView,
        viewport: &Viewport,
    ) -> Option<wgpu::SubmissionIndex> {
        let encoder = self.draw(clear_color, frame, None, viewport);

        self.staging_belt.finish();
        let submission = self.engine.queue.submit([encoder.finish()]);
        self.staging_belt.recall();
        submission
    }

    /// Present with access to the swapchain texture for advanced effects like backdrop blur.
    ///
    /// The `frame_texture` allows copying the rendered scene for blur effects.
    pub fn present_with_texture(
        &mut self,
        clear_color: Option<Color>,
        _format: wgpu::TextureFormat,
        frame: &wgpu::TextureView,
        frame_texture: &wgpu::Texture,
        viewport: &Viewport,
    ) -> Option<wgpu::SubmissionIndex> {
        let commands = self.encode(clear_color, frame, frame_texture, viewport);

        let submission =
            debug::trace::frame::with_section("submit", || self.engine.queue.submit([commands]));
        self.staging_belt.recall();
        self.recall_belt = false;
        submission
    }

    /// Encodes a frame into `frame`, for whoever submits it. The staging belt is recalled
    /// before the next frame is drawn, which must come after that submit.
    pub(crate) fn encode(
        &mut self,
        clear_color: Option<Color>,
        frame: &wgpu::TextureView,
        frame_texture: &wgpu::Texture,
        viewport: &Viewport,
    ) -> wgpu::CommandBuffer {
        // A window frame is drawn apart when it can be copied onto the window's.
        if !cfg!(target_arch = "wasm32")
            && frame_texture
                .usage()
                .contains(wgpu::TextureUsages::COPY_DST)
        {
            self.keep = Some(damage::Target::Window);
        }
        let encoder = self.draw(clear_color, frame, Some(frame_texture), viewport);

        self.staging_belt.finish();
        self.recall_belt = true;
        encoder.finish()
    }

    /// Holds this renderer's image uploads until [`open_image_uploads`](Self::open_image_uploads);
    /// its worker keeps decoding meanwhile.
    pub(crate) fn hold_image_uploads(&self) {
        #[cfg(any(feature = "svg", feature = "image"))]
        self.image_cache.borrow().hold_uploads();
    }

    pub(crate) fn open_image_uploads(&self) {
        #[cfg(any(feature = "svg", feature = "image"))]
        self.image_cache.borrow().open_uploads();
    }

    /// Draws the current surface offscreen, as [`screenshot`](Self::screenshot) does, and waits
    /// for the GPU to finish, without reading the pixels back: what drawing a frame costs.
    pub fn render_offscreen(&mut self, viewport: &Viewport, background_color: Color) {
        self.submit_offscreen(viewport, background_color);
        self.finish_offscreen();
    }

    /// Waits for the frame [`submit_offscreen`](Self::submit_offscreen) handed to the GPU.
    pub fn finish_offscreen(&mut self) {
        let _ = self.engine.device.poll(wgpu::PollType::Wait {
            submission_index: self.in_flight.take(),
            timeout: None,
        });
    }

    /// Draws the current surface offscreen and hands it to the GPU without waiting for it, as
    /// a window does when it presents.
    pub fn submit_offscreen(&mut self, viewport: &Viewport, background_color: Color) {
        self.open_image_uploads();

        let size = viewport.physical_size();
        let extent = wgpu::Extent3d {
            width: size.width,
            height: size.height,
            depth_or_array_layers: 1,
        };
        let texture = match self.offscreen.take() {
            Some(texture) if texture.size() == extent => texture,
            _ => {
                self.history = None;
                self.engine.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("iced_wgpu.offscreen.render_texture"),
                    size: extent,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.engine.format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_SRC
                        | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
            }
        };
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.keep = Some(damage::Target::Offscreen);
        let encoder = self.draw(Some(background_color), &view, Some(&texture), viewport);

        self.staging_belt.finish();
        let index = self.engine.queue.submit([encoder.finish()]);
        self.staging_belt.recall();

        self.in_flight = index;
        self.offscreen = Some(texture);
    }

    /// [`screenshot`](Self::screenshot), drawn into the texture kept between frames as
    /// [`render_offscreen`](Self::render_offscreen) does: only what changed is drawn again.
    fn screenshot_kept(&mut self, viewport: &Viewport, background_color: Color) -> Vec<u8> {
        self.keep = Some(damage::Target::Offscreen);
        self.screenshot(viewport, background_color)
    }

    /// Renders the current surface to an offscreen buffer.
    ///
    /// Returns RGBA bytes of the texture data.
    pub fn screenshot(&mut self, viewport: &Viewport, background_color: Color) -> Vec<u8> {
        self.screenshot_from(viewport, background_color, wgpu::TextureUsages::COPY_SRC)
    }

    /// [`screenshot`](Self::screenshot), drawn into a frame with `frame_usage`
    /// on top of what drawing needs. A frame without COPY_SRC is what a GL
    /// surface hands out; it is read back by drawing it into one that has it.
    fn screenshot_from(
        &mut self,
        viewport: &Viewport,
        background_color: Color,
        frame_usage: wgpu::TextureUsages,
    ) -> Vec<u8> {
        self.open_image_uploads();

        #[derive(Clone, Copy, Debug)]
        struct BufferDimensions {
            width: u32,
            height: u32,
            unpadded_bytes_per_row: usize,
            padded_bytes_per_row: usize,
        }

        impl BufferDimensions {
            fn new(size: Size<u32>) -> Self {
                let unpadded_bytes_per_row = size.width as usize * 4; //slice of buffer per row; always RGBA
                let alignment = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize; //256
                let padded_bytes_per_row_padding =
                    (alignment - unpadded_bytes_per_row % alignment) % alignment;
                let padded_bytes_per_row = unpadded_bytes_per_row + padded_bytes_per_row_padding;

                Self {
                    width: size.width,
                    height: size.height,
                    unpadded_bytes_per_row,
                    padded_bytes_per_row,
                }
            }
        }

        let dimensions = BufferDimensions::new(viewport.physical_size());

        let texture_extent = wgpu::Extent3d {
            width: dimensions.width,
            height: dimensions.height,
            depth_or_array_layers: 1,
        };

        // Tests read back what drawing into the kept texture left there.
        let kept = self.keep == Some(damage::Target::Offscreen);
        let reused = kept
            .then(|| self.offscreen.take())
            .flatten()
            .filter(|texture| texture.size() == texture_extent);
        if kept && reused.is_none() {
            self.history = None;
        }
        let texture = reused.unwrap_or_else(|| {
            self.engine.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("iced_wgpu.offscreen.source_texture"),
                size: texture_extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.engine.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | frame_usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        });
        if kept {
            self.offscreen = Some(texture.clone());
        }

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self.draw(Some(background_color), &view, Some(&texture), viewport);

        let texture = if texture.usage().contains(wgpu::TextureUsages::COPY_SRC) {
            texture
        } else {
            let readable = self.engine.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("iced_wgpu.offscreen.readable_texture"),
                size: texture_extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.engine.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            if let Some(pipeline) = self.engine.blur_pipeline() {
                pipeline.blit_full(
                    &self.engine.device,
                    &mut encoder,
                    &view,
                    &readable.create_view(&wgpu::TextureViewDescriptor::default()),
                    viewport.physical_size(),
                );
            }
            readable
        };

        let (texture, swapped) = crate::color::convert(
            &self.engine.device,
            &mut encoder,
            texture,
            if graphics::color::GAMMA_CORRECTION {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
        );

        let output_buffer = self.engine.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("iced_wgpu.offscreen.output_texture_buffer"),
            size: (dimensions.padded_bytes_per_row * dimensions.height as usize) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &output_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(dimensions.padded_bytes_per_row as u32),
                    rows_per_image: None,
                },
            },
            texture_extent,
        );

        self.staging_belt.finish();
        let index = self.engine.queue.submit([encoder.finish()]);
        self.staging_belt.recall();

        let slice = output_buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});

        let _ = self.engine.device.poll(wgpu::PollType::Wait {
            submission_index: index,
            timeout: None,
        });

        let mapped_buffer = slice
            .get_mapped_range()
            .expect("the buffer is mapped for reading");

        let mut pixels =
            mapped_buffer
                .chunks(dimensions.padded_bytes_per_row)
                .fold(vec![], |mut acc, row| {
                    acc.extend(&row[..dimensions.unpadded_bytes_per_row]);
                    acc
                });
        if swapped {
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
        }
        pixels
    }

    fn prepare(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        viewport: &Viewport,
        keep: Option<damage::Target>,
        background: Option<Color>,
    ) {
        let scale_factor = viewport.scale_factor();

        // The same text can draw other glyphs now.
        if self.text.follow_fonts() {
            self.forget_frame();
            #[cfg(feature = "css")]
            {
                self.outline_text = graphics::text::Cache::new();
            }
        }

        self.text_viewport
            .update(&self.engine.queue, viewport.physical_size());

        let physical_bounds =
            Rectangle::<f32>::from(Rectangle::with_size(viewport.physical_size()));

        // Merging renumbers layers, so it can only run when nothing is holding
        // a layer index.
        //
        // Four separate effects record their regions as index ranges, and a
        // range that no longer resolves is indistinguishable from one that was
        // never recorded — the effect is dropped in silence. This guard used to
        // ask only about blur, so a cached scale or a gradient fade on a frame
        // with no blur on it had its indices renumbered underneath it and
        // vanished. That surfaced as an animation whose opacity moved while its
        // transform did not: opacity was scaled per primitive then, and
        // everything that went through layer indices had quietly stopped
        // applying.
        let effects = self.cached_scale_state.tracks_layers()
            || self.cached_draw_state.tracks_layers()
            || self.gradient_fade.tracks_layers();
        let tracks_layers = effects
            || self.blur_state.has_post_blur_content()
            || self.blur_state.has_regions()
            || self.groups.tracks_layers();
        log::trace!(
            "PREPARE: tracks_layers={}, post_blur_content={}, blur_regions={}, cached_scale={}, \
             cached_draw={}, gradient_fade={}",
            tracks_layers,
            self.blur_state.has_post_blur_content(),
            self.blur_state.has_regions(),
            self.cached_scale_state.tracks_layers(),
            self.cached_draw_state.tracks_layers(),
            self.gradient_fade.tracks_layers()
        );

        if !tracks_layers {
            log::trace!("PREPARE: merging layers");
            self.layers.merge();
        } else {
            log::trace!("PREPARE: skipping merge, just flushing");
            // Just flush without merging
            self.layers.flush();
        }

        log::trace!(
            "PREPARE: active layers after prepare: {}",
            self.layers.active_count()
        );

        let warps = self.warps(tracks_layers, viewport);

        self.region = None;
        self.over_glass = None;
        self.keeps_backdrops = false;
        self.plain = !effects
            && warps.iter().all(Option::is_none)
            && self
                .groups
                .regions()
                .iter()
                .all(|group| group.picture().is_none() && group.stretch.is_none())
            && !self.groups.reads_frame()
            && self.layers.iter().all(|layer| layer.primitives.is_empty());
        if let Some(target) = keep {
            if self.plain {
                match self.damaged(target, viewport, background) {
                    Some(parts) => {
                        self.region = Some(damage::union(&parts));
                        self.parts = parts;
                        // None of them is in the parts.
                        self.groups.clear();
                        self.blur_state.clear();
                    }
                    None => self.parts.clear(),
                }
            } else {
                self.history = None;
                self.backdrops = None;
            }
        }
        // A ground drawn, in part or under an effect, takes the color a clear to it leaves, so a
        // frame that draws it matches one that clears to it.
        if let Some(first) = self.layers.as_mut_slice().first_mut() {
            first.quads.store_ground(scale_factor, physical_bounds);
        }
        let physical_bounds = self.region.unwrap_or(physical_bounds);

        for (index, layer) in self.layers.iter().enumerate() {
            let clip_bounds = layer.bounds * scale_factor;

            if index == 0 {
                // Drawn again in part, the first layer's ground is drawn as it is.
                self.ground = (self.region.is_none()
                    && layer.rounded.is_none()
                    && !self.keeps_ground()
                    && warps.first().is_none_or(Option::is_none)
                    // The scissor the layer is drawn with is the whole frame.
                    && physical_bounds
                        .intersection(&clip_bounds)
                        .and_then(Rectangle::snap)
                        == physical_bounds.snap())
                .then(|| layer.quads.ground(scale_factor, physical_bounds))
                .flatten();
            }

            if physical_bounds
                .intersection(&clip_bounds)
                .and_then(Rectangle::snap)
                .is_none()
            {
                // Left as the last frame drew it, it is still on the screen.
                #[cfg(any(feature = "svg", feature = "image"))]
                if self.region.is_some() && !layer.images.is_empty() {
                    self.image_cache
                        .borrow_mut()
                        .keep(&layer.images, scale_factor);
                }
                continue;
            }

            // Rounded clip (physical px) for this layer's quads, or a no-op
            // sentinel for ordinary rectangular layers.
            let warp = warps.get(index).and_then(Option::as_ref);
            let quad_clip = if warp.is_some() {
                // A warp clips the layer in its own pixels.
                crate::quad::Clip::NONE
            } else {
                rounded_clip(layer, scale_factor)
            };

            if !layer.quads.is_empty() {
                let prepare_span = debug::prepare(debug::Primitive::Quad);

                self.quad.prepare(
                    &self.engine.quad_pipeline,
                    &self.engine.device,
                    &layer.quads,
                    viewport.projection(),
                    scale_factor,
                    quad_clip,
                    warp,
                );

                prepare_span.finish();
            }

            if !layer.triangles.is_empty() {
                let prepare_span = debug::prepare(debug::Primitive::Triangle);

                self.triangle.prepare(
                    &self.engine.triangle_pipeline,
                    &self.engine.device,
                    &mut self.staging_belt,
                    encoder,
                    &layer.triangles,
                    Transformation::scale(scale_factor),
                    viewport.physical_size(),
                );

                prepare_span.finish();
            }

            #[cfg(any(feature = "svg", feature = "image"))]
            if !layer.images.is_empty() {
                let prepare_span = debug::prepare(debug::Primitive::Image);

                self.image.prepare(
                    &self.engine.image_pipeline,
                    &self.engine.device,
                    &mut self.staging_belt,
                    encoder,
                    &mut self.image_cache.borrow_mut(),
                    &layer.images,
                    viewport.projection(),
                    scale_factor,
                );

                prepare_span.finish();
            }

            #[cfg(feature = "image")]
            for capture in self.cached_draw_state.captures() {
                if capture.holds(index) {
                    let cache = self.image_cache.borrow();
                    let placed = layer.cached.as_ref().and_then(|it| it.content.upgrade());
                    capture.content.awaits(
                        layer
                            .images
                            .iter()
                            .filter_map(|image| match image {
                                graphics::Image::Raster { image, .. } => Some(image.handle.id()),
                                graphics::Image::Vector { .. } => None,
                            })
                            .chain(placed.iter().flat_map(|it| it.awaited().clone()))
                            .filter(|id| cache.is_pending(*id)),
                    );
                }
            }

            if !layer.text.is_empty() {
                let prepare_span = debug::prepare(debug::Primitive::Text);

                self.text.prepare(
                    &self.engine.text_pipeline,
                    &self.engine.device,
                    &self.engine.queue,
                    &self.text_viewport,
                    encoder,
                    &layer.text,
                    layer.bounds,
                    Transformation::scale(scale_factor),
                    self.region,
                    rounded_text_clip(layer, scale_factor),
                );

                prepare_span.finish();
            }

            if !layer.overlay_quads.is_empty() {
                let prepare_span = debug::prepare(debug::Primitive::Quad);

                self.overlay_quad.prepare(
                    &self.engine.quad_pipeline,
                    &self.engine.device,
                    &layer.overlay_quads,
                    viewport.projection(),
                    scale_factor,
                    quad_clip,
                    None,
                );

                prepare_span.finish();
            }
        }

        self.triangle.upload(
            &self.engine.triangle_pipeline,
            &self.engine.device,
            &mut self.staging_belt,
            encoder,
        );

        #[cfg(any(feature = "svg", feature = "image"))]
        if let Some(history) = &mut self.history {
            let images = self.image_cache.borrow();
            for shot in &mut history.layers {
                shot.settle(|image| images.drawn(image));
            }
        }

        let device = &self.engine.device;
        self.quad.upload(device, encoder, &mut self.staging_belt);
        self.overlay_quad
            .upload(device, encoder, &mut self.staging_belt);
        #[cfg(any(feature = "svg", feature = "image"))]
        self.image.upload(device, encoder, &mut self.staging_belt);

        self.prepare_primitives(physical_bounds, viewport);
    }

    /// Prepares the primitives once for each time they are drawn, and in that order: one may
    /// count its draws to find what it prepared for them. The captures come first.
    fn prepare_primitives(&self, physical_bounds: Rectangle, viewport: &Viewport) {
        let layers = self.layers.as_slice();
        if layers.iter().all(|layer| layer.primitives.is_empty()) {
            return;
        }
        let prepare_span = debug::prepare(debug::Primitive::Shader);
        let state = &self.cached_draw_state;
        let captured = state.captures().iter().flat_map(|capture| {
            (capture.start_layer..capture.end_layer)
                .filter(|index| !state.holds_apart(capture.start_layer + 1, *index))
        });
        let shown = (0..layers.len()).filter(|index| !state.holds_apart(0, *index));

        let mut primitive_storage = self
            .engine
            .primitive_storage
            .write()
            .expect("Write primitive storage");
        for layer in captured.chain(shown).filter_map(|index| layers.get(index)) {
            for instance in &layer.primitives {
                // One that its layer cuts away is not drawn.
                let scale_factor = viewport.scale_factor();
                if shown_of(instance.bounds, layer, physical_bounds, scale_factor).is_none() {
                    continue;
                }
                instance.primitive.prepare(
                    &mut primitive_storage,
                    &self.engine.device,
                    &self.engine.queue,
                    self.engine.format,
                    &instance.bounds,
                    viewport,
                );
            }
        }
        prepare_span.finish();
    }

    /// The parts of this frame, drawn into the kept texture `target`, that differ from the
    /// frame it holds, in physical pixels; `None` when all of it is drawn. Keeps this frame's
    /// layers to compare the next one with.
    fn damaged(
        &mut self,
        target: damage::Target,
        viewport: &Viewport,
        background: Option<Color>,
    ) -> Option<Vec<Rectangle>> {
        let key = damage::Key {
            target,
            size: viewport.physical_size(),
            scale_factor: viewport.scale_factor(),
            background,
        };
        let scale_factor = viewport.scale_factor();
        let mut underlay = None;
        let previous = self.history.take().filter(|history| history.key == key);
        let layers = self.layers.as_slice();
        #[cfg(any(feature = "svg", feature = "image"))]
        let images = self.image_cache.borrow();
        #[cfg(any(feature = "svg", feature = "image"))]
        let drawn = |image: &graphics::Image| images.drawn(image);
        #[cfg(not(any(feature = "svg", feature = "image")))]
        let drawn = |_: &graphics::Image| None;

        let shots: Vec<_> = layers
            .iter()
            .enumerate()
            .map(|(index, layer)| {
                let before = previous
                    .as_ref()
                    .and_then(|previous| previous.layers.get(index));
                damage::Shot::of(layer, before, &mut self.text, scale_factor, drawn)
            })
            .collect();

        let parts = previous.as_ref().and_then(|previous| {
            damage::parts(
                &damage::diff(&previous.layers, &shots),
                scale_factor,
                viewport.physical_size(),
            )
        });

        let parts = parts.and_then(|parts| {
            let union = damage::union(&parts);
            let reach = |layer: usize| {
                let shot: &damage::Shot = shots.get(layer)?;
                shot.reach.map(|reach| reach * scale_factor)
            };
            let before = previous.as_ref().map_or(&[][..], |last| &last.groups);
            if !damage::groups_stay(before, self.groups.regions(), reach, union) {
                return None;
            }
            if parts.is_empty() {
                return Some(parts);
            }

            // What is drawn again is cleared by the first layer's ground, drawn into it, or
            // by an opaque background drawn under it.
            let first = layers.first()?;
            let covers = first.rounded.is_none()
                && union
                    .intersection(&(first.bounds * scale_factor))
                    .and_then(Rectangle::snap)
                    == union.snap();
            if !covers {
                return None;
            }
            if first.quads.ground(scale_factor, union).is_none() {
                underlay = Some(background.filter(|color| color.a >= 1.0)?);
            }

            // Meshes are drawn once per layer, through all the parts.
            let meshes = layers.iter().any(|layer| {
                !layer.triangles.is_empty() && (layer.bounds * scale_factor).intersects(&union)
            });
            if meshes && parts.len() > 1 {
                return (union.area()
                    <= viewport.physical_size().width as f32
                        * viewport.physical_size().height as f32
                        / 2.0)
                    .then(|| vec![union]);
            }

            Some(parts)
        });

        // What a blur reads cannot be drawn in part. What goes over one can, on the kept glass.
        let glass = self.blur_state.glass();
        let reach = |layer: usize| Some(shots.get(layer)?.reach? * scale_factor);
        let parts = parts.filter(|_| previous.as_ref().is_some_and(|last| last.glass == glass));
        let away = parts.as_ref().is_some_and(|parts| {
            !parts.iter().any(|part| {
                let levels = |blur: &blur::BackdropBlur| self.blur_levels(blur, viewport);
                glass.is_reached(*part, viewport, levels, reach, shots.len())
            })
        });
        let over = parts.as_ref().filter(|_| !away).and_then(|parts| {
            let last = &previous.as_ref()?.layers;
            let changed = damage::changed(last, &shots)?;
            let reached = |layer: usize| {
                let now = reach(layer);
                let before = last.get(layer).and_then(|shot| shot.reach);
                let before = before.map(|reach| reach * scale_factor);
                now.into_iter().chain(before).reduce(|a, b| a.union(&b))
            };
            glass.holds(
                parts,
                &changed,
                viewport,
                |blur| self.blur_levels(blur, viewport),
                reached,
                shots.len(),
            )
        });
        let held = target == damage::Target::Offscreen
            || glass.regions.is_empty()
            || away
            || over.is_some();
        let stays = previous.as_ref().is_some_and(|last| last.held)
            && (away || over.is_some() && self.backdrops.is_some());
        let parts = parts.filter(|_| stays);
        self.keeps_backdrops = held && parts.is_none() && !glass.regions.is_empty();
        if parts.is_none() && !self.keeps_backdrops {
            self.backdrops = None;
        }
        if let Some(over) = over.filter(|_| stays) {
            underlay = None;
            self.over_glass = Some(over);
        }

        self.reach = shots
            .iter()
            .map(|shot| shot.reach.map(|reach| reach * scale_factor))
            .collect();
        self.history = Some(damage::History {
            key,
            layers: shots,
            groups: self.groups.regions().to_vec(),
            glass,
            held,
        });
        if let Some(color) = underlay.filter(|_| parts.is_some())
            && let Some(first) = self.layers.as_mut_slice().first_mut()
        {
            first
                .quads
                .underlay(color, Rectangle::with_size(viewport.logical_size()));
            if let Some(reach) = self.reach.first_mut() {
                *reach = Some(Rectangle::with_size(viewport.logical_size()) * scale_factor);
            }
        }

        parts
    }

    fn keeps_ground(&self) -> bool {
        #[cfg(test)]
        return self.keep_ground;
        #[cfg(not(test))]
        false
    }

    /// How many effects were recorded so far in this frame.
    #[cfg(feature = "css")]
    fn effects(&self) -> usize {
        self.blur_state.recorded()
            + self.gradient_fade.recorded()
            + self.cached_scale_state.recorded()
            + self.cached_draw_state.recorded()
    }

    fn keeps_groups(&self) -> bool {
        #[cfg(test)]
        return self.keep_groups;
        #[cfg(not(test))]
        false
    }

    /// Whether the layers draw one thing at most, and [`Self::scale_group`] fades it: a
    /// quad without a shadow or border, or an image. Such a group looks the same with its opacity in
    /// its colour, and needs no texture.
    fn draws_once(&self, start: usize, end: usize) -> bool {
        // A capture would keep the fade.
        if self.cached_draw_state.touches(start, end) {
            return false;
        }

        let layers = self.layers.as_slice();
        let end = end.min(layers.len());
        let mut drawn = 0;

        for layer in &layers[start.min(end)..end] {
            // A coloured glyph ignores the colour of its text.
            if !layer.text.is_empty()
                || !layer.triangles.is_empty()
                || !layer.primitives.is_empty()
                || !layer.quads.fades()
                || !layer.overlay_quads.fades()
            {
                return false;
            }
            drawn += layer.quads.len()
                + layer.overlay_quads.len()
                + layer.images.len()
                + usize::from(layer.cached.is_some());
        }

        // A group inside it is composited onto it.
        drawn <= 1
            && !self
                .groups
                .regions()
                .iter()
                .any(|region| region.start >= start)
    }

    /// Draws the groups that can be drawn ahead of the frame on textures of their own, and
    /// returns them, their textures, and the groups left to the walk over the layers. A group
    /// drawn where its layers come ends the frame's pass and begins another after it, and on a
    /// tiled GPU every pass stores the whole frame and the next loads it again.
    fn lift(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        viewport: &Viewport,
    ) -> (
        Vec<Lifted>,
        Vec<group::Target>,
        Vec<graphics::opacity::Region>,
    ) {
        let keeps = self.keeps_groups();
        let regions = self.groups.regions();
        // An effect, or a group that blends with the frame, reads what is under it.
        if keeps || self.groups.reads_frame() || self.blur_state.has_regions() {
            return (Vec::new(), Vec::new(), regions.to_vec());
        }

        let layers = self.layers.as_slice();
        // A region shares no layer with another: every other one ends before it starts or
        // starts after it ends. Counted on sorted edges, as a page can hold thousands.
        let mut starts: Vec<usize> = regions.iter().map(|region| region.start).collect();
        let mut ends: Vec<usize> = regions.iter().map(|region| region.end).collect();
        starts.sort_unstable();
        ends.sort_unstable();
        let alone = |region: &graphics::opacity::Region| {
            let before = ends.partition_point(|end| *end <= region.start);
            let after = starts.len() - starts.partition_point(|start| *start < region.end);
            region.start < region.end && regions.len() - before - after == 1
        };
        // Meshes and custom primitives begin passes of their own.
        let plain = |region: &graphics::opacity::Region| {
            region.picture().is_none()
                && region.start < region.end
                && region.end <= layers.len()
                && layers[region.start..region.end].iter().all(|layer| {
                    layer.triangles.is_empty()
                        && layer.primitives.is_empty()
                        && layer.cached.is_none()
                })
        };

        let scale_factor = viewport.scale_factor();
        let frame = Rectangle::<f32>::from(Rectangle::with_size(viewport.physical_size()));
        // A layer off the frame was not prepared, and has no place in the buffers.
        let on_frame = |layer: &Layer| {
            frame
                .intersection(&(layer.bounds * scale_factor))
                .and_then(Rectangle::snap)
        };
        let state = &mut self.text;
        // Where a layer draws on the frame: around its quads' boxes, its glyphs and its
        // pictures, with two pixels more each side for their snapped and smoothed edges.
        let mut reach = |layer: &Layer| {
            let clip = layer.bounds * scale_factor;
            // A quad with a shadow, or a panel, says no box.
            let quads = [&layer.quads, &layer.overlay_quads]
                .into_iter()
                .filter(|batch| !batch.is_empty())
                .map(|batch| batch.boxes().map(|bounds| bounds * scale_factor));
            let images = layer
                .images
                .iter()
                .filter_map(graphics::Image::visible_bounds)
                .map(|bounds| Some(bounds * scale_factor));
            let text: Vec<_> = layer
                .text
                .iter()
                .flat_map(|item| state.inks(item, scale_factor, |_, _| None))
                .flatten()
                .map(|ink| Some(ink * scale_factor))
                .collect();

            let drawn =
                quads
                    .chain(images)
                    .chain(text)
                    .try_fold(None, |all: Option<Rectangle>, bounds| {
                        let bounds = bounds?;
                        Some(Some(all.map_or(bounds, |all| all.union(&bounds))))
                    });
            let drawn = match drawn {
                // A quad of no width still smooths the pixels by its edges.
                Some(drawn) => drawn?.expand(2.0).intersection(&clip)?,
                None => clip,
            };
            frame.intersection(&drawn)
        };

        let mut lifted = Vec::new();
        let mut rest = Vec::new();
        // What each texture holds so far: groups that do not overlap on the frame share one.
        let mut held: Vec<Vec<Rectangle>> = Vec::new();

        for region in regions.iter().copied() {
            if !(plain(&region) && alone(&region)) {
                rest.push(region);
                continue;
            }

            let shown = region.opacity > 0.0 || region.stretch.is_some();
            let extent = layers[region.start..region.end]
                .iter()
                .filter(|layer| {
                    !(layer.quads.is_empty()
                        && layer.overlay_quads.is_empty()
                        && layer.text.is_empty()
                        && layer.images.is_empty())
                })
                .filter(|layer| on_frame(layer).is_some())
                .filter_map(&mut reach)
                .filter_map(Rectangle::snap)
                .map(Rectangle::<f32>::from)
                .reduce(|extent, layer| extent.union(&layer))
                .filter(|_| shown);

            let Some(extent) = extent else {
                lifted.push(Lifted {
                    region,
                    extent: Rectangle::default(),
                    target: None,
                });
                continue;
            };
            // A stretch moves its pixels on the frame.
            let extent = if region.stretch.is_some() {
                frame
            } else {
                extent
            };

            let target = match held
                .iter()
                .position(|held| held.iter().all(|other| !other.intersects(&extent)))
            {
                Some(target) => target,
                None if held.len() < MAX_LIFTED => {
                    held.push(Vec::new());
                    held.len() - 1
                }
                None => {
                    rest.push(region);
                    continue;
                }
            };
            held[target].push(extent);

            lifted.push(Lifted {
                region,
                extent: extent.snap().unwrap_or_default(),
                target: Some(target),
            });
        }

        let mut targets = Vec::with_capacity(held.len());

        for index in 0..held.len() {
            let inside = |layer: usize| {
                lifted.iter().any(|group| {
                    group.target == Some(index)
                        && group.region.start <= layer
                        && layer < group.region.end
                })
            };
            let end = lifted
                .iter()
                .filter(|group| group.target == Some(index))
                .map(|group| group.region.end)
                .max()
                .unwrap_or(0);

            let target = self.group_pool.acquire(
                compositor(
                    &self.engine,
                    &self.groups,
                    &self.direct,
                    &self.outlines,
                    &self.glass,
                    viewport,
                ),
                viewport.physical_size(),
                true,
                false,
            );
            let mut pass = group::begin_pass(
                encoder,
                target.view(),
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            );

            let mut quad_layer = 0;
            let mut overlay_quad_layer = 0;
            let mut text_layer = 0;
            #[cfg(any(feature = "svg", feature = "image"))]
            let mut image_layer = 0;

            for (index, layer) in layers[..end].iter().enumerate() {
                let Some(scissor) = on_frame(layer) else {
                    continue;
                };
                let inside = inside(index);

                if !layer.quads.is_empty() {
                    if inside {
                        self.quad.render(
                            &self.engine.quad_pipeline,
                            quad_layer,
                            scissor,
                            &layer.quads,
                            0,
                            &mut pass,
                        );
                    }
                    quad_layer += 1;
                }

                #[cfg(any(feature = "svg", feature = "image"))]
                if !layer.images.is_empty() {
                    if inside {
                        self.image.render(
                            &self.engine.image_pipeline,
                            image_layer,
                            scissor,
                            &mut pass,
                        );
                    }
                    image_layer += 1;
                }

                if inside && !layer.text.is_empty() {
                    text_layer += self.text.render(
                        &self.engine.text_pipeline,
                        &self.text_viewport,
                        text_layer,
                        &layer.text,
                        scissor,
                        &mut pass,
                    );
                } else {
                    text_layer += layer
                        .text
                        .iter()
                        .filter(|item| matches!(item, text::Item::Group { .. }))
                        .count();
                }

                if !layer.overlay_quads.is_empty() {
                    if inside {
                        self.overlay_quad.render(
                            &self.engine.quad_pipeline,
                            overlay_quad_layer,
                            scissor,
                            &layer.overlay_quads,
                            0,
                            &mut pass,
                        );
                    }
                    overlay_quad_layer += 1;
                }
            }
            drop(pass);

            targets.push(target);
        }

        (lifted, targets, rest)
    }

    /// Draws the groups that blur a few meshes side by side on shared textures, ahead of the
    /// frame. Returns where each one is, what composites them, the textures, and the groups left
    /// to the walk over the layers.
    fn sheets(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        viewport: &Viewport,
        mut regions: Vec<graphics::opacity::Region>,
    ) -> (
        sheet::Plan,
        Option<sheet::Drawn>,
        Vec<group::Target>,
        Vec<graphics::opacity::Region>,
    ) {
        let scale_factor = viewport.scale_factor();
        let frame = viewport.physical_size();
        let physical_bounds = Rectangle::<f32>::from(Rectangle::with_size(frame));
        let layers = self.layers.as_slice();
        let pictures = self.groups.pictures();

        let shares = |region: &graphics::opacity::Region| {
            let picture = &pictures[region.picture()?];
            let landing = sheet::shares(picture, scale_factor)?;
            let drawn = layers.get(region.start..region.end)?;
            let meshes = !drawn.is_empty()
                && drawn.iter().all(|layer| {
                    layer.holds_meshes_alone()
                        && (layer.triangles.is_empty()
                            || self.triangle.is_ahead(&layer.triangles)
                            || physical_bounds
                                .intersection(&(layer.bounds * scale_factor))
                                .is_none())
                })
                && !(region.start..region.end)
                    .any(|layer| self.blur_state.is_layer_in_post_blur(layer));

            meshes.then(|| {
                let size = group::physical_size(picture, scale_factor);
                (*region, size, landing)
            })
        };
        // The outer one first, so that a group that holds another comes right before one it holds.
        let mut sorted: Vec<_> = regions.iter().collect();
        sorted.sort_by_key(|region| (region.start, std::cmp::Reverse(region.end)));
        let found: Vec<_> = sorted
            .iter()
            .enumerate()
            .filter(|(index, region)| {
                sorted
                    .get(index + 1)
                    .is_none_or(|next| next.start >= region.end)
            })
            .filter_map(|(_, region)| shares(region))
            .collect();

        // Without the pipeline that composites them, the groups are drawn as on their own.
        if found.is_empty() || self.engine.sheet_pipeline().is_none() {
            return (sheet::Plan::default(), None, Vec::new(), regions);
        }

        let plan = sheet::Plan::new(found, pictures, frame, scale_factor);
        let mut targets = Vec::with_capacity(plan.sheets.len());
        let parts: Vec<_> = plan
            .entries
            .iter()
            .map(|entry| {
                let (_, filters) = &plan.sheets[entry.sheet];
                let drawn = &layers[entry.region.start..entry.region.end];

                ink::parts(
                    drawn.iter().map(|layer| &layer.triangles),
                    entry.size,
                    sheet::reach(filters, scale_factor),
                    scale_factor,
                )
            })
            .collect();

        for (index, (size, filters)) in plan.sheets.iter().enumerate() {
            let compositor = compositor(
                &self.engine,
                &self.groups,
                &self.direct,
                &self.outlines,
                &self.glass,
                viewport,
            );
            let target = self.group_pool.acquire(compositor, *size, false, false);
            let mut pass = group::begin_pass(
                encoder,
                target.view(),
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            );
            // Meshes are placed as on the whole frame.
            pass.set_viewport(0.0, 0.0, frame.width as f32, frame.height as f32, 0.0, 1.0);
            for entry in plan.entries.iter().filter(|entry| entry.sheet == index) {
                for layer in &layers[entry.region.start..entry.region.end] {
                    self.triangle.render_moved(
                        &self.engine.triangle_pipeline,
                        &mut pass,
                        &layer.triangles,
                        entry.size,
                        entry.at,
                    );
                }
            }
            drop(pass);

            let taken: Vec<_> = plan
                .entries
                .iter()
                .zip(&parts)
                .filter(|(entry, _)| entry.sheet == index)
                .flat_map(|(entry, parts)| {
                    let (x, y) = (entry.at.x as i32, entry.at.y as i32);
                    parts
                        .iter()
                        .map(move |part| [part[0] + x, part[1] + y, part[2] + x, part[3] + y])
                })
                .collect();
            targets.push(
                filter::Filters {
                    pool: &mut self.group_pool,
                    compositor,
                    encoder,
                    parts: Some(&taken),
                    repeats: false,
                }
                .run(target, *size, filters, None),
            );
        }

        let Some(pipeline) = self.engine.sheet_pipeline() else {
            return (sheet::Plan::default(), None, Vec::new(), regions);
        };
        let drawn = sheet::Drawn::new(
            &self.engine.device,
            pipeline,
            &plan,
            &parts,
            &targets,
            pictures,
            frame,
            scale_factor,
        );
        regions.retain(|region| {
            plan.find(region.start)
                .is_none_or(|(_, entry)| entry.region != *region)
        });

        (plan, Some(drawn), targets, regions)
    }

    fn render(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::TextureView,
        clear_color: Option<Color>,
        viewport: &Viewport,
    ) {
        use std::mem::ManuallyDrop;

        let mut quad_layer = 0;
        let mut overlay_quad_layer = 0;
        let mut mesh_layer = 0;
        let mut text_layer = 0;

        #[cfg(any(feature = "svg", feature = "image"))]
        let mut image_layer = 0;

        let scale_factor = viewport.scale_factor();
        // With no blur in the frame, what would go over one is drawn in its place.
        let after_blur = self.blur_state.has_regions();
        // Drawn again in part, everything is clipped to what is.
        let physical_bounds = self
            .region
            .unwrap_or(Rectangle::<f32>::from(Rectangle::with_size(
                viewport.physical_size(),
            )));

        let scale = Transformation::scale(scale_factor);

        // Take gradient fade regions so we can apply them inline at the correct
        // z-position, rather than after all layers (which breaks overlay z-order).
        let fade_regions = self.gradient_fade.take_regions();
        let mut fade_applied = vec![false; fade_regions.len()];

        // Take cached scale regions for GPU-accelerated scale animations
        let scale_regions = self.cached_scale_state.take_regions();
        let mut scale_applied = vec![false; scale_regions.len()];

        // What is drawn apart from the frame leaves with the effects in it.
        let captures = self.cached_draw_state.captures().to_vec();
        let apart = |start: usize| {
            captures
                .iter()
                .any(|capture| capture.apart && capture.encloses(start))
        };

        let layer_count = self.layers.as_slice().len();
        let whole = Rectangle::<f32>::from(Rectangle::with_size(viewport.physical_size()));

        self.triangle.prerender(
            &self.engine.triangle_pipeline,
            &self.engine.device,
            encoder,
            self.layers.as_slice().iter().filter_map(|layer| {
                (!layer.triangles.is_empty())
                    .then_some(&layer.triangles)
                    .zip(whole.intersection(&(layer.bounds * scale_factor)))
            }),
            scale,
            self.region.and_then(Rectangle::snap),
            !self.plain,
        );

        #[cfg(any(feature = "svg", feature = "image"))]
        let drawn = |image: &graphics::Image| self.image_cache.borrow().drawn(image);
        #[cfg(not(any(feature = "svg", feature = "image")))]
        let drawn = |_: &graphics::Image| None;
        self.glass.plan(
            self.layers.as_slice(),
            self.groups.regions(),
            self.groups.pictures(),
            &mut self.text,
            drawn,
            |layer| self.blur_state.is_layer_in_post_blur(layer),
            clear_color,
            viewport,
            &mut self.group_pool,
        );

        // Before the frame, which can place them already.
        for capture in &captures {
            self.render_capture(encoder, capture, &fade_regions, &scale_regions, viewport);
        }
        for (applied, region) in fade_applied.iter_mut().zip(&fade_regions) {
            *applied = apart(region.start_layer);
        }
        for (applied, region) in scale_applied.iter_mut().zip(&scale_regions) {
            *applied = apart(region.start_layer);
        }

        let effects = !(fade_regions.is_empty() && scale_regions.is_empty() && captures.is_empty());
        let (lifted, lifted_targets, regions) = if effects {
            (Vec::new(), Vec::new(), self.groups.regions().to_vec())
        } else {
            self.lift(encoder, viewport)
        };
        // An effect draws its layers again, groups and all.
        let (sheets, drawn_sheets, sheet_targets, regions) = if effects || self.keeps_groups() {
            (sheet::Plan::default(), None, Vec::new(), regions)
        } else {
            self.sheets(encoder, viewport, regions)
        };

        // Composited opacity groups: each draws into its own texture, which
        // is composited once onto the target below it when the group ends.
        let mut groups = group::Pass::new(
            &regions,
            frame,
            self.groups.reads_frame(),
            viewport,
            &self.glass,
        )
        .keeping();
        let mut current = frame.clone();

        // The first layer's ground becomes the clear color, unless an effect draws that layer
        // somewhere other than the frame.
        let ground = self.ground.take().filter(|_| {
            fade_regions.iter().all(|region| region.start_layer > 0)
                && scale_regions.iter().all(|region| region.start_layer > 0)
                && captures.iter().all(|capture| capture.start_layer > 0)
                && !self.groups.reads_frame()
                && !groups.opens_at(0)
                && lifted.iter().all(|group| group.region.start > 0)
        });
        let ground_solids = ground.map_or(0, |(solids, _)| solids);
        let ground_color = ground.map(|(_, color)| color);
        #[cfg(test)]
        {
            self.ground_skipped = ground_solids;
        }

        #[cfg(test)]
        pass_tests::began();
        let mut render_pass = ManuallyDrop::new(
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("iced_wgpu render pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: frame,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: match ground_color
                            .or(clear_color.map(graphics::color::pack))
                            .filter(|_| self.region.is_none())
                        {
                            Some(background_color) => wgpu::LoadOp::Clear({
                                let [r, g, b, a] = stored(background_color).components();

                                wgpu::Color {
                                    r: f64::from(r * a),
                                    g: f64::from(g * a),
                                    b: f64::from(b * a),
                                    a: f64::from(a),
                                }
                            }),
                            None => wgpu::LoadOp::Load,
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: crate::profile::pass("iced_wgpu render pass", frame)
                    .as_ref()
                    .map(crate::profile::Writes::get),
                occlusion_query_set: None,
                multiview_mask: None,
            }),
        );

        // Use index-based loop so we can call &mut self methods for gradient
        // fade compositing between layers without borrow conflicts.
        for layer_index in 0..layer_count {
            // Apply any gradient fade regions whose end_layer we've reached.
            // This ensures fade content is composited before layers that come
            // after it in the z-order (e.g. modal overlays).
            {
                let mut needs_offscreen = false;
                for (i, region) in fade_regions.iter().enumerate() {
                    if !fade_applied[i] && layer_index >= region.end_layer {
                        needs_offscreen = true;
                        break;
                    }
                }
                for (i, region) in scale_regions.iter().enumerate() {
                    if !scale_applied[i] && layer_index >= region.end_layer {
                        needs_offscreen = true;
                        break;
                    }
                }
                if needs_offscreen {
                    let _ = ManuallyDrop::into_inner(render_pass);
                    for (i, region) in fade_regions.iter().enumerate() {
                        if !fade_applied[i] && layer_index >= region.end_layer {
                            self.apply_gradient_fade_region(encoder, &current, region, viewport);
                            fade_applied[i] = true;
                        }
                    }
                    for (i, region) in scale_regions.iter().enumerate() {
                        if !scale_applied[i] && layer_index >= region.end_layer {
                            self.apply_cached_scale_region(encoder, &current, region, viewport);
                            scale_applied[i] = true;
                        }
                    }
                    render_pass = ManuallyDrop::new(
                        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("iced_wgpu render pass"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: &current,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Load,
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            depth_stencil_attachment: None,
                            timestamp_writes: crate::profile::pass(
                                "iced_wgpu render pass",
                                &current,
                            )
                            .as_ref()
                            .map(crate::profile::Writes::get),
                            occlusion_query_set: None,
                            multiview_mask: None,
                        }),
                    );
                }
            }

            // A group drawn straight onto the target below needs no pass.
            groups.close_direct(layer_index);
            // An effect inside a group is applied above, onto the group, before
            // the group is composited.
            if groups.closes_at(layer_index) {
                let _ = ManuallyDrop::into_inner(render_pass);
                groups.close(
                    layer_index,
                    &mut self.group_pool,
                    compositor(
                        &self.engine,
                        &self.groups,
                        &self.direct,
                        &self.outlines,
                        &self.glass,
                        viewport,
                    ),
                    encoder,
                );
                current = groups.target().clone();
                render_pass = ManuallyDrop::new(groups.begin(encoder));
            }

            // A group drawn ahead of the frame is composited where its first layer comes.
            if let Some(group) = lifted
                .iter()
                .find(|group| group.region.start <= layer_index && layer_index < group.region.end)
            {
                if let Some(target) = group.target.filter(|_| layer_index == group.region.start) {
                    // Its texture may hold other groups elsewhere on the frame.
                    let extent = group.extent;
                    render_pass.set_scissor_rect(extent.x, extent.y, extent.width, extent.height);
                    if let Some(pipeline) = self.engine.cached_draw_pipeline() {
                        pipeline.draw_stretched(
                            &self.engine.device,
                            &mut render_pass,
                            lifted_targets[target].view(),
                            Rectangle::with_size(viewport.logical_size()),
                            group.region.opacity,
                            group.region.stretch,
                            viewport,
                        );
                    }
                }

                // Its layers were prepared, and keep their place in the buffers.
                let layer = &self.layers.as_slice()[layer_index];
                if physical_bounds
                    .intersection(&(layer.bounds * scale_factor))
                    .and_then(Rectangle::snap)
                    .is_some()
                {
                    if !layer.quads.is_empty() {
                        quad_layer += 1;
                    }
                    if !layer.overlay_quads.is_empty() {
                        overlay_quad_layer += 1;
                    }
                    text_layer += layer
                        .text
                        .iter()
                        .filter(|item| matches!(item, text::Item::Group { .. }))
                        .count();
                    #[cfg(any(feature = "svg", feature = "image"))]
                    if !layer.images.is_empty() {
                        image_layer += 1;
                    }
                }
                continue;
            }

            let layer = &self.layers.as_slice()[layer_index];

            // Check if this layer is in a gradient fade region - if so, skip
            // it here. It will be rendered to an offscreen texture and
            // composited with the gradient shader by apply_gradient_fade_region.
            let in_fade = fade_regions
                .iter()
                .any(|r| layer_index >= r.start_layer && layer_index < r.end_layer);

            // Check if this layer is in a cached scale region
            let in_cached_scale = scale_regions
                .iter()
                .any(|r| layer_index >= r.start_layer && layer_index < r.end_layer);

            // Under what is drawn again on glass, the rest stays as it is.
            let stays = self.over_glass.as_ref().is_some_and(|over| {
                !over
                    .layers
                    .iter()
                    .any(|layers| layers.contains(&layer_index))
            });

            if in_fade
                || in_cached_scale
                || stays
                || self.cached_draw_state.holds_apart(0, layer_index)
            {
                // Still need to count primitives so offsets are correct,
                // but only if prepare() actually processed this layer
                // (prepare skips layers with no physical bounds intersection)
                if physical_bounds
                    .intersection(&(layer.bounds * scale_factor))
                    .and_then(Rectangle::snap)
                    .is_some()
                {
                    if !layer.quads.is_empty() {
                        quad_layer += 1;
                    }
                    if !layer.overlay_quads.is_empty() {
                        overlay_quad_layer += 1;
                    }
                    mesh_layer += self.triangle.len_of(&layer.triangles);
                    text_layer += layer
                        .text
                        .iter()
                        .filter(|item| matches!(item, text::Item::Group { .. }))
                        .count();
                    #[cfg(any(feature = "svg", feature = "image"))]
                    if !layer.images.is_empty() {
                        image_layer += 1;
                    }
                }
                continue;
            }

            // Check if this layer is post-blur content - if so, skip it here
            // It will be rendered after blur is applied
            if after_blur && self.blur_state.is_layer_in_post_blur(layer_index) {
                log::trace!(
                    "render: SKIPPING layer {} (post-blur content), bounds=({:.1},{:.1},{:.1},{:.1})",
                    layer_index,
                    layer.bounds.x,
                    layer.bounds.y,
                    layer.bounds.width,
                    layer.bounds.height
                );
                // Still need to count primitives so offsets are correct,
                // but only if prepare() actually processed this layer
                if physical_bounds
                    .intersection(&(layer.bounds * scale_factor))
                    .and_then(Rectangle::snap)
                    .is_some()
                {
                    if !layer.quads.is_empty() {
                        quad_layer += 1;
                    }
                    if !layer.overlay_quads.is_empty() {
                        overlay_quad_layer += 1;
                    }
                    text_layer += layer
                        .text
                        .iter()
                        .filter(|item| matches!(item, text::Item::Group { .. }))
                        .count();
                    #[cfg(any(feature = "svg", feature = "image"))]
                    if !layer.images.is_empty() {
                        image_layer += 1;
                    }
                }
                continue;
            }

            // Groups inside an effect open in the pass that draws the effect.
            if groups.opens_at(layer_index)
                && !groups.open_direct(
                    layer_index,
                    compositor(
                        &self.engine,
                        &self.groups,
                        &self.direct,
                        &self.outlines,
                        &self.glass,
                        viewport,
                    ),
                )
            {
                let _ = ManuallyDrop::into_inner(render_pass);
                groups.open(
                    layer_index,
                    &mut self.group_pool,
                    compositor(
                        &self.engine,
                        &self.groups,
                        &self.direct,
                        &self.outlines,
                        &self.glass,
                        viewport,
                    ),
                    encoder,
                );
                current = groups.target().clone();
                render_pass = ManuallyDrop::new(groups.begin(encoder));
            }
            if groups.puts_at(layer_index) {
                groups.put(
                    layer_index,
                    &mut self.group_pool,
                    compositor(
                        &self.engine,
                        &self.groups,
                        &self.direct,
                        &self.outlines,
                        &self.glass,
                        viewport,
                    ),
                    &mut render_pass,
                );
            }

            // A picture drawn ahead on a shared texture is composited where its first layer comes.
            let shared = sheets.find(layer_index);
            if let Some((index, entry)) = shared
                && layer_index == entry.region.start
                && let Some(drawn) = &drawn_sheets
                && let Some(pipeline) = self.engine.sheet_pipeline()
            {
                let scissor = groups.clip(Rectangle::with_size(viewport.physical_size()));
                if scissor.width > 0 && scissor.height > 0 {
                    render_pass.set_scissor_rect(
                        scissor.x,
                        scissor.y,
                        scissor.width,
                        scissor.height,
                    );
                    drawn.draw(pipeline, &mut render_pass, index, entry.sheet);
                }
            }

            let Some(physical_bounds) =
                physical_bounds.intersection(&(layer.bounds * scale_factor))
            else {
                continue;
            };

            let Some(scissor_rect) = physical_bounds.snap() else {
                continue;
            };
            if shared.is_some() {
                mesh_layer += triangle::groups(&layer.triangles);
                continue;
            }
            let scissor_rect = groups.clip(scissor_rect);
            profile::layer_label(layer.label());
            profile::layer(layer.label(), layer.primitive_count());
            profile::count(|counters| {
                let (solids, gradients) = layer.quads.counts();
                let (over_solids, over_gradients) = layer.overlay_quads.counts();
                counters.quads += (solids + over_solids) as u32;
                counters.gradients += (gradients + over_gradients) as u32;
                counters.meshes += layer.triangles.len() as u32;
                counters.images += layer.images.len() as u32;
                counters.text += layer.text.len() as u32;
                counters.shaders += layer.primitives.len() as u32;
            });
            // Drawn again in parts, the layer is drawn into each part it reaches.
            let scissors: Vec<Rectangle<u32>> = if profile::skips(layer.label()) {
                // Left out to measure what it costs.
                Vec::new()
            } else if self.region.is_some() {
                let reach = self.reach.get(layer_index).copied().flatten();
                self.parts
                    .iter()
                    .filter_map(|part| part.intersection(&physical_bounds))
                    .filter(|part| reach.is_some_and(|reach| reach.intersects(part)))
                    .filter_map(Rectangle::snap)
                    .map(|part| groups.clip(part))
                    .collect()
            } else {
                vec![scissor_rect]
            };

            self.place_cached(&mut render_pass, layer, &scissors, viewport);

            if !layer.quads.is_empty() {
                let render_span = debug::render(debug::Primitive::Quad);
                profile::segment(&mut render_pass, layer.label(), profile::Kind::Quads);
                for scissor_rect in &scissors {
                    self.quad.render(
                        &self.engine.quad_pipeline,
                        quad_layer,
                        *scissor_rect,
                        &layer.quads,
                        if layer_index == 0 { ground_solids } else { 0 },
                        &mut render_pass,
                    );
                }
                render_span.finish();

                quad_layer += 1;
            }

            if !layer.triangles.is_empty() {
                profile::segment(&mut render_pass, layer.label(), profile::Kind::Meshes);
            }
            if !layer.triangles.is_empty()
                && let Some(layers) = self.triangle.render_in_pass(
                    &self.engine.triangle_pipeline,
                    &mut render_pass,
                    &current,
                    mesh_layer,
                    &layer.triangles,
                    physical_bounds,
                    scale,
                )
            {
                mesh_layer += layers;
            } else if !layer.triangles.is_empty() {
                let _ = ManuallyDrop::into_inner(render_pass);

                let render_span = debug::render(debug::Primitive::Triangle);
                mesh_layer += self.triangle.render(
                    &self.engine.triangle_pipeline,
                    encoder,
                    &current,
                    mesh_layer,
                    &layer.triangles,
                    physical_bounds,
                    scale,
                );
                render_span.finish();

                render_pass = ManuallyDrop::new(
                    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("iced_wgpu render pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &current,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: crate::profile::pass("iced_wgpu render pass", &current)
                            .as_ref()
                            .map(crate::profile::Writes::get),
                        occlusion_query_set: None,
                        multiview_mask: None,
                    }),
                );
            }

            if !layer.primitives.is_empty() {
                let render_span = debug::render(debug::Primitive::Shader);
                profile::segment(&mut render_pass, layer.label(), profile::Kind::Shaders);

                let primitive_storage = self
                    .engine
                    .primitive_storage
                    .read()
                    .expect("Read primitive storage");

                let mut need_render = Vec::new();

                for instance in &layer.primitives {
                    let bounds = instance.bounds * scale;

                    if let Some(clip_bounds) = (instance.bounds * scale)
                        .intersection(&physical_bounds)
                        .and_then(Rectangle::snap)
                    {
                        render_pass.set_viewport(
                            bounds.x,
                            bounds.y,
                            bounds.width,
                            bounds.height,
                            0.0,
                            1.0,
                        );

                        render_pass.set_scissor_rect(
                            clip_bounds.x,
                            clip_bounds.y,
                            clip_bounds.width,
                            clip_bounds.height,
                        );

                        let drawn = instance
                            .primitive
                            .draw(&primitive_storage, &mut render_pass);

                        if !drawn {
                            need_render.push((instance, clip_bounds));
                        }
                    }
                }

                render_pass.set_viewport(
                    0.0,
                    0.0,
                    viewport.physical_width() as f32,
                    viewport.physical_height() as f32,
                    0.0,
                    1.0,
                );

                render_pass.set_scissor_rect(
                    0,
                    0,
                    viewport.physical_width(),
                    viewport.physical_height(),
                );

                if !need_render.is_empty() {
                    let _ = ManuallyDrop::into_inner(render_pass);

                    for (instance, clip_bounds) in need_render {
                        instance.primitive.render(
                            &primitive_storage,
                            encoder,
                            &current,
                            &clip_bounds,
                        );
                    }

                    render_pass = ManuallyDrop::new(
                        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("iced_wgpu render pass"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: &current,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Load,
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            depth_stencil_attachment: None,
                            timestamp_writes: crate::profile::pass(
                                "iced_wgpu render pass",
                                &current,
                            )
                            .as_ref()
                            .map(crate::profile::Writes::get),
                            occlusion_query_set: None,
                            multiview_mask: None,
                        }),
                    );
                }

                render_span.finish();
            }

            #[cfg(any(feature = "svg", feature = "image"))]
            if !layer.images.is_empty() {
                let render_span = debug::render(debug::Primitive::Image);
                profile::segment(&mut render_pass, layer.label(), profile::Kind::Images);
                for scissor_rect in &scissors {
                    self.image.render(
                        &self.engine.image_pipeline,
                        image_layer,
                        *scissor_rect,
                        &mut render_pass,
                    );
                }
                render_span.finish();

                image_layer += 1;
            }

            if !layer.text.is_empty() {
                let render_span = debug::render(debug::Primitive::Text);
                profile::segment(&mut render_pass, layer.label(), profile::Kind::Text);
                let mut drawn = layer
                    .text
                    .iter()
                    .filter(|item| matches!(item, text::Item::Group { .. }))
                    .count();
                for scissor_rect in &scissors {
                    drawn = self.text.render(
                        &self.engine.text_pipeline,
                        &self.text_viewport,
                        text_layer,
                        &layer.text,
                        *scissor_rect,
                        &mut render_pass,
                    );
                }
                text_layer += drawn;
                render_span.finish();
            }

            // Decorations that must paint over the text (strikethrough). These
            // render after the glyphs so they are not occluded by them.
            if !layer.overlay_quads.is_empty() {
                let render_span = debug::render(debug::Primitive::Quad);
                profile::segment(&mut render_pass, layer.label(), profile::Kind::Quads);
                for scissor_rect in &scissors {
                    self.overlay_quad.render(
                        &self.engine.quad_pipeline,
                        overlay_quad_layer,
                        *scissor_rect,
                        &layer.overlay_quads,
                        0,
                        &mut render_pass,
                    );
                }
                render_span.finish();

                overlay_quad_layer += 1;
            }
        }

        let _ = ManuallyDrop::into_inner(render_pass);

        for target in lifted_targets.into_iter().chain(sheet_targets) {
            self.group_pool.release(target);
        }

        groups.finish(
            &mut self.group_pool,
            compositor(
                &self.engine,
                &self.groups,
                &self.direct,
                &self.outlines,
                &self.glass,
                viewport,
            ),
            encoder,
        );
        // Apply any remaining gradient fade regions whose layers were at
        // the end of the stack (no later layers triggered inline application).
        for (i, region) in fade_regions.iter().enumerate() {
            if !fade_applied[i] {
                self.apply_gradient_fade_region(encoder, frame, region, viewport);
            }
        }

        // Apply any remaining cached scale regions.
        for (i, region) in scale_regions.iter().enumerate() {
            if !scale_applied[i] {
                self.apply_cached_scale_region(encoder, frame, region, viewport);
            }
        }

        debug::layers_rendered(|| {
            self.layers
                .iter()
                .filter(|layer| {
                    !layer.is_empty()
                        && physical_bounds
                            .intersection(&(layer.bounds * scale_factor))
                            .is_some_and(|viewport| viewport.snap().is_some())
                })
                .count()
        });
    }

    /// How many times the backdrop of `blur` is halved before it is blurred.
    fn blur_levels(&self, blur: &blur::BackdropBlur, viewport: &Viewport) -> usize {
        self.blur_halving.levels(blur, viewport)
    }

    fn render_single_backdrop_blur(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        viewport: &Viewport,
        region: &blur::BlurRegion,
        post_blur_content: &[blur::PostBlurContent],
    ) {
        let physical_size = viewport.physical_size();
        let source = self
            .blur_cache
            .get_scene_copy_texture()
            .unwrap()
            .create_view(&wgpu::TextureViewDescriptor::default());

        if let Some(pipeline) = self.engine.blur_pipeline() {
            pipeline.blit_full(&self.engine.device, encoder, &source, target, physical_size);
        }

        let levels = self.blur_levels(&region.blur, viewport);
        let scratch = self.blur_cache.scratch(
            &self.engine.device,
            physical_size,
            self.engine.format,
            levels,
        );
        if let Some(pipeline) = self.engine.blur_pipeline() {
            pipeline.render(
                &self.engine.device,
                encoder,
                &source,
                scratch,
                target,
                &region.blur,
                viewport,
            );
        }

        if !post_blur_content.is_empty() {
            self.render_post_blur_layers(encoder, target, viewport, post_blur_content, &[], None);
        }
    }

    /// Composes blur surfaces in draw order so a later surface samples the
    /// already blurred backdrop and foreground of every earlier surface.
    fn render_stacked_backdrop_blurs(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        viewport: &Viewport,
        regions: &[blur::BlurRegion],
        post_blur_content: &[blur::PostBlurContent],
    ) {
        debug_assert!(!regions.is_empty());

        let physical_size = viewport.physical_size();
        let layer_count = self.layers.as_slice().len();
        let mut rendered_layers = vec![false; layer_count];

        let _ =
            self.blur_cache
                .get_composite(&self.engine.device, physical_size, self.engine.format);

        let mut source_is_scene_copy = true;
        for region in regions {
            let (source, destination) = {
                let scene_copy = self
                    .blur_cache
                    .get_scene_copy_texture()
                    .unwrap()
                    .create_view(&wgpu::TextureViewDescriptor::default());
                let composite = self
                    .blur_cache
                    .get_composite_texture()
                    .unwrap()
                    .create_view(&wgpu::TextureViewDescriptor::default());
                if source_is_scene_copy {
                    (scene_copy, composite)
                } else {
                    (composite, scene_copy)
                }
            };

            // Post-blur layers drawn before this surface, such as a modal's
            // tint with no blur of its own, go under it, not in the final replay.
            let below = post_blur_below(post_blur_content, region.layer_index);
            let pending = below.iter().any(|content| {
                let end = content.end_layer.unwrap_or(layer_count).min(layer_count);
                rendered_layers[content.start_layer.min(end)..end].contains(&false)
            });
            if pending {
                self.render_post_blur_layers(
                    encoder,
                    &source,
                    viewport,
                    &below,
                    &rendered_layers,
                    None,
                );
                for content in &below {
                    mark_post_blur_layers(content, layer_count, &mut rendered_layers);
                }
            }

            if let Some(pipeline) = self.engine.blur_pipeline() {
                pipeline.blit_full(
                    &self.engine.device,
                    encoder,
                    &source,
                    &destination,
                    physical_size,
                );
            }
            {
                let levels = self.blur_levels(&region.blur, viewport);
                let scratch = self.blur_cache.scratch(
                    &self.engine.device,
                    physical_size,
                    self.engine.format,
                    levels,
                );
                if let Some(pipeline) = self.engine.blur_pipeline() {
                    pipeline.render(
                        &self.engine.device,
                        encoder,
                        &source,
                        scratch,
                        &destination,
                        &region.blur,
                        viewport,
                    );
                }
            }

            if let Some(content) = content_for_blur_region(region, post_blur_content, layer_count) {
                self.render_post_blur_layers(
                    encoder,
                    &destination,
                    viewport,
                    std::slice::from_ref(&content),
                    &[],
                    None,
                );
                mark_post_blur_layers(&content, layer_count, &mut rendered_layers);
            }

            source_is_scene_copy = !source_is_scene_copy;
        }

        // Keep the final replay and swapchain blit on the primary offscreen
        // texture. WebGL otherwise loses parts of an odd-region frame when the
        // ping-pong target is sampled immediately after receiving layer draws.
        if !source_is_scene_copy {
            let composite = self
                .blur_cache
                .get_composite_texture()
                .unwrap()
                .create_view(&wgpu::TextureViewDescriptor::default());
            let scene_copy = self
                .blur_cache
                .get_scene_copy_texture()
                .unwrap()
                .create_view(&wgpu::TextureViewDescriptor::default());
            if let Some(pipeline) = self.engine.blur_pipeline() {
                pipeline.blit_full(
                    &self.engine.device,
                    encoder,
                    &composite,
                    &scene_copy,
                    physical_size,
                );
            }
        }

        let final_scene = self
            .blur_cache
            .get_scene_copy_texture()
            .unwrap()
            .create_view(&wgpu::TextureViewDescriptor::default());

        if !post_blur_content.is_empty() {
            self.render_post_blur_layers(
                encoder,
                &final_scene,
                viewport,
                post_blur_content,
                &rendered_layers,
                None,
            );
        }
        if let Some(pipeline) = self.engine.blur_pipeline() {
            pipeline.blit_full(
                &self.engine.device,
                encoder,
                &final_scene,
                target,
                physical_size,
            );
        }
    }

    /// Draw with offscreen blur support, for a frame that cannot be copied from.
    ///
    /// WebGL and native GL surfaces have no COPY_SRC, so the background
    /// content is rendered to an offscreen texture first, blurred from that,
    /// then drawn to the swapchain.
    fn draw_with_offscreen_blur(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        clear_color: Option<Color>,
        viewport: &Viewport,
    ) {
        let physical_size = viewport.physical_size();

        // The scratch textures are made per region, as large as its blur needs.
        let _ =
            self.blur_cache
                .get_scene_copy(&self.engine.device, physical_size, self.engine.format);

        // Get a view from the scene_copy texture for rendering to
        let scene_copy_view = self
            .blur_cache
            .get_scene_copy_texture()
            .unwrap()
            .create_view(&wgpu::TextureViewDescriptor::default());

        // Render background (non-post-blur layers) to offscreen texture
        self.render(encoder, &scene_copy_view, clear_color, viewport);

        // Take blur regions and post-blur content
        let regions = self.blur_state.take_regions();
        let post_blur_content = self.blur_state.take_post_blur_content();

        let scene_view = self
            .blur_cache
            .get_scene_copy_texture()
            .unwrap()
            .create_view(&wgpu::TextureViewDescriptor::default());
        // Include gradient fades in the source sampled by every blur region.
        // Natively, `render` has already drawn them inline.
        #[cfg(target_arch = "wasm32")]
        self.apply_gradient_fades(encoder, &scene_view, viewport);

        match regions.as_slice() {
            [] => {
                if let Some(pipeline) = self.engine.blur_pipeline() {
                    pipeline.blit_full(
                        &self.engine.device,
                        encoder,
                        &scene_view,
                        target,
                        physical_size,
                    );
                }
            }
            // What is drawn over the blur can look at the frame again.
            [region] if !self.groups.reads_frame() => self.render_single_backdrop_blur(
                encoder,
                target,
                viewport,
                region,
                &post_blur_content,
            ),
            _ => self.render_stacked_backdrop_blurs(
                encoder,
                target,
                viewport,
                &regions,
                &post_blur_content,
            ),
        }
    }

    /// Draws the backdrop blurs onto `target`, in draw order, with the layers that go over
    /// them: each samples what is below it, earlier blurs and their content included.
    ///
    /// Only what a blur reads is copied. Blurs that nothing drawn in between reaches are
    /// blurred in the same passes.
    ///
    /// Not called on WASM: see `draw_with_offscreen_blur` instead.
    #[cfg(not(target_arch = "wasm32"))]
    fn apply_backdrop_blurs(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        target_texture: Option<&wgpu::Texture>,
        viewport: &Viewport,
    ) {
        let regions = self.blur_state.take_regions();
        let Some(texture) = target_texture.filter(|_| !regions.is_empty()) else {
            return;
        };
        let content = self.blur_state.take_post_blur_content();
        let scale_factor = viewport.scale_factor();
        let layer_count = self.layers.as_slice().len();
        let alone = regions.len() == 1;
        // A stretched group draws past its layers.
        let stays_inside = self
            .groups
            .regions()
            .iter()
            .all(|group| group.stretch.is_none() && group.picture().is_none());

        let scene_copy = {
            let _ = self.blur_cache.get_scene_copy(
                &self.engine.device,
                viewport.physical_size(),
                self.engine.format,
            );
            self.blur_cache
                .get_scene_copy_texture()
                .expect("a copy of the scene")
                .clone()
        };
        let source = scene_copy.create_view(&wgpu::TextureViewDescriptor::default());
        self.backdrops = if std::mem::take(&mut self.keeps_backdrops)
            && texture.usage().contains(wgpu::TextureUsages::COPY_DST)
        {
            let last = self.backdrops.take();
            blur::Backdrops::new(last, &regions, texture, viewport, &self.engine.device)
        } else {
            None
        };

        // The layers that go over each region, and those before it that no region has, such as
        // a modal's tint with no blur of its own, which go under it.
        let mut rendered = vec![false; layer_count];
        let over: Vec<_> = regions
            .iter()
            .map(|region| {
                if alone {
                    return (Vec::new(), rendered.clone(), content.clone());
                }
                let mut under = post_blur_below(&content, region.layer_index);
                let waits = |content: &blur::PostBlurContent| {
                    let end = content.end_layer.unwrap_or(layer_count).min(layer_count);
                    rendered[content.start_layer.min(end)..end].contains(&false)
                };
                if !under.iter().any(waits) {
                    under.clear();
                }
                let skip = rendered.clone();
                let own: Vec<_> = content_for_blur_region(region, &content, layer_count)
                    .into_iter()
                    .collect();
                for content in under.iter().chain(&own) {
                    mark_post_blur_layers(content, layer_count, &mut rendered);
                }
                (under, skip, own)
            })
            .collect();

        let mut next = 0;
        while next < regions.len() {
            let levels = self.blur_levels(&regions[next].blur, viewport);
            let reads = |region: &blur::BlurRegion| blur::reads(&region.blur, levels, viewport);

            // The regions from this one on that read nothing drawn before them.
            let mut drawn: Vec<Rectangle> = Vec::new();
            let mut strips: Vec<(Rectangle<u32>, f32)> = Vec::new();
            let mut end = next;
            while let Some(region) = regions.get(end) {
                let (under, skip, own) = &over[end];
                let areas = |content: &[blur::PostBlurContent], skip: &[bool]| -> Vec<Rectangle> {
                    self.layers
                        .as_slice()
                        .iter()
                        .enumerate()
                        .filter(|(index, _)| {
                            !skip.get(*index).copied().unwrap_or(false)
                                && content.iter().any(|content| {
                                    (content.start_layer..content.end_layer.unwrap_or(layer_count))
                                        .contains(index)
                                })
                        })
                        .filter_map(|(_, layer)| Some(damage::reach(layer)? * scale_factor))
                        .collect()
                };
                let strip = reads(region);
                if end > next {
                    drawn.extend(areas(under, skip));
                    let joins = levels > 0
                        && stays_inside
                        && self.blur_levels(&region.blur, viewport) == levels
                        && strip.is_none_or(|strip| {
                            let strip_f32 = Rectangle::<f32>::from(strip);
                            drawn.iter().all(|area| !area.intersects(&strip_f32))
                                && strips.iter().all(|(other, radius)| {
                                    *radius == region.blur.radius
                                        || !Rectangle::<f32>::from(*other).intersects(&strip_f32)
                                })
                        });
                    if !joins {
                        break;
                    }
                }
                drawn.push(region.blur.physical_bounds(scale_factor).expand(1.0));
                drawn.extend(areas(own, &[]));
                strips.extend(strip.map(|strip| (strip, region.blur.radius)));
                end += 1;
            }

            let (under, skip, _) = &over[next];
            if !under.is_empty() {
                self.render_post_blur_layers(encoder, target, viewport, under, skip, None);
            }
            for (strip, _) in &strips {
                let origin = wgpu::Origin3d {
                    x: strip.x,
                    y: strip.y,
                    z: 0,
                };
                let mut from = texture.as_image_copy();
                from.origin = origin;
                let mut to = scene_copy.as_image_copy();
                to.origin = origin;
                encoder.copy_texture_to_texture(
                    from,
                    to,
                    wgpu::Extent3d {
                        width: strip.width,
                        height: strip.height,
                        depth_or_array_layers: 1,
                    },
                );
            }

            let batch = &regions[next..end];
            let scratch = self.blur_cache.scratch(
                &self.engine.device,
                viewport.physical_size(),
                self.engine.format,
                levels,
            );
            let blurred = match scratch {
                blur::Scratch::Levels(levels) => {
                    let blurs: Vec<_> = batch.iter().map(|region| &region.blur).collect();
                    self.engine
                        .blur_pipeline()
                        .map(|pipeline| {
                            pipeline.blur_levels(
                                &self.engine.device,
                                encoder,
                                &source,
                                &levels,
                                &blurs,
                                viewport,
                            )
                        })
                        .unwrap_or_default()
                }
                full @ blur::Scratch::Full(_) => {
                    if let Some(pipeline) = self.engine.blur_pipeline() {
                        pipeline.render(
                            &self.engine.device,
                            encoder,
                            &source,
                            full,
                            target,
                            &batch[0].blur,
                            viewport,
                        );
                    }
                    Vec::new()
                }
            };

            for (index, (under, skip, own)) in over[next..end].iter().enumerate() {
                if index > 0 && !under.is_empty() {
                    self.render_post_blur_layers(encoder, target, viewport, under, skip, None);
                }
                let mut blurred = blurred.get(index);
                if self.backdrops.is_some() {
                    if blurred.is_some() {
                        self.render_post_blur_layers(encoder, target, viewport, &[], &[], blurred);
                        blurred = None;
                    }
                    if let Some(backdrops) = &self.backdrops {
                        backdrops.keep(next + index, texture, encoder);
                    }
                }
                if blurred.is_some() || !own.is_empty() {
                    self.render_post_blur_layers(encoder, target, viewport, own, &[], blurred);
                }
            }
            next = end;
        }

        let waits = |content: &blur::PostBlurContent| {
            let end = content.end_layer.unwrap_or(layer_count).min(layer_count);
            rendered[content.start_layer.min(end)..end].contains(&false)
        };
        if !alone && content.iter().any(waits) {
            self.render_post_blur_layers(encoder, target, viewport, &content, &rendered, None);
        }
    }

    /// Render layers that were skipped because they're post-blur content.
    fn render_post_blur_layers(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::TextureView,
        viewport: &Viewport,
        post_blur_content: &[blur::PostBlurContent],
        skip_layers: &[bool],
        blurred: Option<&blur::Composite>,
    ) {
        log::trace!(
            "render_post_blur_layers: rendering {} regions, total layers: {}",
            post_blur_content.len(),
            self.layers.as_slice().len()
        );

        for content in post_blur_content {
            log::trace!(
                "  post-blur range: start={}, end={:?}",
                content.start_layer,
                content.end_layer
            );
        }

        let scale_factor = viewport.scale_factor();
        let physical_bounds =
            Rectangle::<f32>::from(Rectangle::with_size(viewport.physical_size()));
        let scale = Transformation::scale(scale_factor);

        // Track layer offsets - we need to match them with the main render
        let mut quad_layer = 0;
        let mut overlay_quad_layer = 0;
        let mut mesh_layer = 0;
        let mut text_layer = 0;

        #[cfg(any(feature = "svg", feature = "image"))]
        let mut image_layer = 0;

        #[cfg(test)]
        pass_tests::began();
        // Create a render pass for post-blur content
        let mut render_pass = std::mem::ManuallyDrop::new(
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("iced_wgpu post-blur render pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: frame,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: crate::profile::pass("iced_wgpu post-blur render pass", frame)
                    .as_ref()
                    .map(crate::profile::Writes::get),
                occlusion_query_set: None,
                multiview_mask: None,
            }),
        );

        if let Some(blurred) = blurred
            && let Some(pipeline) = self.engine.blur_pipeline()
        {
            pipeline.composite(&mut render_pass, blurred);
        }

        // Then every target these layers are drawn on is one of ours, which can be sampled.
        let sampled = self.groups.reads_frame();
        let mut groups =
            group::Pass::new(self.groups.regions(), frame, sampled, viewport, &self.glass);
        let mut target = frame.clone();

        for (layer_index, layer) in self.layers.as_slice().iter().enumerate() {
            // Check if this layer is within any post-blur region
            let is_post_blur = !skip_layers.get(layer_index).copied().unwrap_or(false)
                && !self.cached_draw_state.holds_apart(0, layer_index)
                && post_blur_content.iter().any(|content| {
                    let end = content.end_layer.unwrap_or(usize::MAX);
                    layer_index >= content.start_layer && layer_index < end
                });

            if !is_post_blur {
                // Still count the layers for offset tracking,
                // but only if prepare() actually processed this layer
                if physical_bounds
                    .intersection(&(layer.bounds * scale_factor))
                    .and_then(Rectangle::snap)
                    .is_some()
                {
                    if !layer.quads.is_empty() {
                        quad_layer += 1;
                    }
                    if !layer.overlay_quads.is_empty() {
                        overlay_quad_layer += 1;
                    }
                    text_layer += layer
                        .text
                        .iter()
                        .filter(|item| matches!(item, text::Item::Group { .. }))
                        .count();
                    #[cfg(any(feature = "svg", feature = "image"))]
                    if !layer.images.is_empty() {
                        image_layer += 1;
                    }
                }
                continue;
            }

            groups.step_direct(
                layer_index,
                compositor(
                    &self.engine,
                    &self.groups,
                    &self.direct,
                    &self.outlines,
                    &self.glass,
                    viewport,
                ),
            );

            if groups.changes_at(layer_index) {
                let _ = std::mem::ManuallyDrop::into_inner(render_pass);
                groups.step(
                    layer_index,
                    &mut self.group_pool,
                    compositor(
                        &self.engine,
                        &self.groups,
                        &self.direct,
                        &self.outlines,
                        &self.glass,
                        viewport,
                    ),
                    encoder,
                );
                target = groups.target().clone();
                render_pass = std::mem::ManuallyDrop::new(groups.begin(encoder));
            }
            if groups.puts_at(layer_index) {
                groups.put(
                    layer_index,
                    &mut self.group_pool,
                    compositor(
                        &self.engine,
                        &self.groups,
                        &self.direct,
                        &self.outlines,
                        &self.glass,
                        viewport,
                    ),
                    &mut render_pass,
                );
            }

            log::trace!(
                "Rendering post-blur layer {}: has_quads={}, has_triangles={}, has_primitives={}, has_text={}",
                layer_index,
                !layer.quads.is_empty(),
                !layer.triangles.is_empty(),
                !layer.primitives.is_empty(),
                !layer.text.is_empty()
            );

            let Some(physical_bounds) =
                physical_bounds.intersection(&(layer.bounds * scale_factor))
            else {
                log::warn!(
                    "Post-blur layer {} has no physical bounds intersection",
                    layer_index
                );
                continue;
            };

            let Some(scissor_rect) = physical_bounds.snap() else {
                log::warn!("Post-blur layer {} scissor rect snap failed", layer_index);
                continue;
            };
            let scissor_rect = groups.clip(scissor_rect);

            log::trace!(
                "Post-blur layer {} scissor_rect: {:?}",
                layer_index,
                scissor_rect
            );

            self.place_cached(&mut render_pass, layer, &[scissor_rect], viewport);

            if !layer.quads.is_empty() {
                log::trace!("Rendering quads at quad_layer {}", quad_layer);
                self.quad.render(
                    &self.engine.quad_pipeline,
                    quad_layer,
                    scissor_rect,
                    &layer.quads,
                    0,
                    &mut render_pass,
                );
                quad_layer += 1;
            }

            if !layer.triangles.is_empty()
                && let Some(layers) = self.triangle.render_in_pass(
                    &self.engine.triangle_pipeline,
                    &mut render_pass,
                    &target,
                    mesh_layer,
                    &layer.triangles,
                    physical_bounds,
                    scale,
                )
            {
                mesh_layer += layers;
            } else if !layer.triangles.is_empty() {
                let _ = std::mem::ManuallyDrop::into_inner(render_pass);

                mesh_layer += self.triangle.render(
                    &self.engine.triangle_pipeline,
                    encoder,
                    &target,
                    mesh_layer,
                    &layer.triangles,
                    physical_bounds,
                    scale,
                );

                render_pass = std::mem::ManuallyDrop::new(
                    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("iced_wgpu post-blur render pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &target,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: crate::profile::pass(
                            "iced_wgpu post-blur render pass",
                            &target,
                        )
                        .as_ref()
                        .map(crate::profile::Writes::get),
                        occlusion_query_set: None,
                        multiview_mask: None,
                    }),
                );
            }

            // Custom shader primitives are prepared with the rest of the
            // layer, but the post-blur replay used to omit them entirely. A
            // shader-backed child (for example the voice orb) was therefore
            // skipped in the main pass as intended and never drawn again.
            // Mirror the normal render path here so every primitive held back
            // for backdrop blur is actually composited above it.
            if !layer.primitives.is_empty() {
                let render_span = debug::render(debug::Primitive::Shader);

                let primitive_storage = self
                    .engine
                    .primitive_storage
                    .read()
                    .expect("Read primitive storage");

                let mut need_render = Vec::new();

                for instance in &layer.primitives {
                    let bounds = instance.bounds * scale;

                    if let Some(clip_bounds) = (instance.bounds * scale)
                        .intersection(&physical_bounds)
                        .and_then(Rectangle::snap)
                    {
                        render_pass.set_viewport(
                            bounds.x,
                            bounds.y,
                            bounds.width,
                            bounds.height,
                            0.0,
                            1.0,
                        );

                        render_pass.set_scissor_rect(
                            clip_bounds.x,
                            clip_bounds.y,
                            clip_bounds.width,
                            clip_bounds.height,
                        );

                        let drawn = instance
                            .primitive
                            .draw(&primitive_storage, &mut render_pass);

                        if !drawn {
                            need_render.push((instance, clip_bounds));
                        }
                    }
                }

                render_pass.set_viewport(
                    0.0,
                    0.0,
                    viewport.physical_width() as f32,
                    viewport.physical_height() as f32,
                    0.0,
                    1.0,
                );

                render_pass.set_scissor_rect(
                    0,
                    0,
                    viewport.physical_width(),
                    viewport.physical_height(),
                );

                if !need_render.is_empty() {
                    let _ = std::mem::ManuallyDrop::into_inner(render_pass);

                    for (instance, clip_bounds) in need_render {
                        instance.primitive.render(
                            &primitive_storage,
                            encoder,
                            &target,
                            &clip_bounds,
                        );
                    }

                    render_pass = std::mem::ManuallyDrop::new(
                        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("iced_wgpu post-blur render pass"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: &target,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Load,
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            depth_stencil_attachment: None,
                            timestamp_writes: crate::profile::pass(
                                "iced_wgpu post-blur render pass",
                                &target,
                            )
                            .as_ref()
                            .map(crate::profile::Writes::get),
                            occlusion_query_set: None,
                            multiview_mask: None,
                        }),
                    );
                }

                render_span.finish();
            }

            if !layer.text.is_empty() {
                log::trace!("Rendering text at text_layer {}", text_layer);
                text_layer += self.text.render(
                    &self.engine.text_pipeline,
                    &self.text_viewport,
                    text_layer,
                    &layer.text,
                    scissor_rect,
                    &mut render_pass,
                );
            }

            #[cfg(any(feature = "svg", feature = "image"))]
            if !layer.images.is_empty() {
                self.image.render(
                    &self.engine.image_pipeline,
                    image_layer,
                    scissor_rect,
                    &mut render_pass,
                );
                image_layer += 1;
            }

            // Overlay quads (e.g. strikethrough decorations) paint last, on top
            // of the text — mirror the main render pass so post-blur layers don't
            // silently drop them.
            if !layer.overlay_quads.is_empty() {
                self.overlay_quad.render(
                    &self.engine.quad_pipeline,
                    overlay_quad_layer,
                    scissor_rect,
                    &layer.overlay_quads,
                    0,
                    &mut render_pass,
                );
                overlay_quad_layer += 1;
            }
        }

        // Drop the render pass
        let _ = std::mem::ManuallyDrop::into_inner(render_pass);

        groups.finish(
            &mut self.group_pool,
            compositor(
                &self.engine,
                &self.groups,
                &self.direct,
                &self.outlines,
                &self.glass,
                viewport,
            ),
            encoder,
        );
    }

    /// Apply gradient fade effects by re-rendering regions with the gradient shader.
    ///
    /// This function processes pending gradient fade regions and composites them
    /// with the gradient alpha mask.
    ///
    /// NOTE: In the native path, gradient fades are now applied inline during
    /// `render()` at the correct z-position. This method is kept for the WASM
    /// path.
    #[cfg(target_arch = "wasm32")]
    fn apply_gradient_fades(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        viewport: &Viewport,
    ) {
        let regions = self.gradient_fade.take_regions();

        for region in &regions {
            self.apply_gradient_fade_region(encoder, target, region, viewport);
        }
    }

    /// Apply a single gradient fade region by rendering its layers to an
    /// offscreen texture with the gradient alpha shader, then compositing
    /// the result back to the main target.
    fn apply_gradient_fade_region(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        region: &gradient_fade::GradientFadeRegion,
        viewport: &Viewport,
    ) {
        let physical_size = viewport.physical_size();
        let scale_factor = viewport.scale_factor();
        let physical_bounds =
            Rectangle::<f32>::from(Rectangle::with_size(viewport.physical_size()));

        // Ensure the offscreen texture exists
        {
            let _ = self.gradient_fade.get_or_create_texture(
                &self.engine.device,
                self.engine.format,
                physical_size,
            );
        }

        // Clear the offscreen texture
        {
            let offscreen_view = self.gradient_fade.texture_view().unwrap();
            let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("iced_wgpu.gradient_fade.clear_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: offscreen_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: crate::profile::pass(
                    "iced_wgpu.gradient_fade.clear_pass",
                    offscreen_view,
                )
                .as_ref()
                .map(crate::profile::Writes::get),
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }

        // Render layers to offscreen texture
        {
            use std::mem::ManuallyDrop;

            let offscreen_view = self.gradient_fade.texture_view().unwrap();
            let mut render_pass = ManuallyDrop::new(
                encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("iced_wgpu.gradient_fade.layer_render_pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: offscreen_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: crate::profile::pass(
                        "iced_wgpu.gradient_fade.layer_render_pass",
                        offscreen_view,
                    )
                    .as_ref()
                    .map(crate::profile::Writes::get),
                    occlusion_query_set: None,
                    multiview_mask: None,
                }),
            );

            // Set viewport and scissor for the offscreen render pass
            render_pass.set_viewport(
                0.0,
                0.0,
                physical_size.width as f32,
                physical_size.height as f32,
                0.0,
                1.0,
            );
            render_pass.set_scissor_rect(0, 0, physical_size.width, physical_size.height);

            let layers_slice = self.layers.as_slice();
            let end_idx = region.end_layer.min(layers_slice.len());
            let start_idx = region.start_layer.min(end_idx);

            // Count primitives in layers before our range to calculate offsets
            // For text, we need to count Item::Group entries, not just non-empty batches
            let mut quad_offset = 0usize;
            let mut text_offset = 0usize;
            #[cfg(any(feature = "svg", feature = "image"))]
            let mut image_offset = 0usize;

            for layer in &layers_slice[..start_idx] {
                // Only count if prepare() actually processed this layer
                if physical_bounds
                    .intersection(&(layer.bounds * scale_factor))
                    .and_then(Rectangle::snap)
                    .is_none()
                {
                    continue;
                }
                if !layer.quads.is_empty() {
                    quad_offset += 1;
                }
                text_offset += layer
                    .text
                    .iter()
                    .filter(|item| matches!(item, text::Item::Group { .. }))
                    .count();
                #[cfg(any(feature = "svg", feature = "image"))]
                if !layer.images.is_empty() {
                    image_offset += 1;
                }
            }

            let mut quad_layer = quad_offset;
            let mut text_layer = text_offset;
            #[cfg(any(feature = "svg", feature = "image"))]
            let mut image_layer = image_offset;

            let mut groups = group::Pass::new(
                self.groups.regions(),
                offscreen_view,
                true,
                viewport,
                &self.glass,
            );

            for (layer_index, layer) in layers_slice
                .iter()
                .enumerate()
                .take(end_idx)
                .skip(start_idx)
            {
                groups.step_direct(
                    layer_index,
                    compositor(
                        &self.engine,
                        &self.groups,
                        &self.direct,
                        &self.outlines,
                        &self.glass,
                        viewport,
                    ),
                );
                if groups.changes_at(layer_index) {
                    let _ = ManuallyDrop::into_inner(render_pass);

                    groups.step(
                        layer_index,
                        &mut self.group_pool,
                        compositor(
                            &self.engine,
                            &self.groups,
                            &self.direct,
                            &self.outlines,
                            &self.glass,
                            viewport,
                        ),
                        encoder,
                    );
                    render_pass = ManuallyDrop::new(groups.begin(encoder));
                }
                if groups.puts_at(layer_index) {
                    groups.put(
                        layer_index,
                        &mut self.group_pool,
                        compositor(
                            &self.engine,
                            &self.groups,
                            &self.direct,
                            &self.outlines,
                            &self.glass,
                            viewport,
                        ),
                        &mut render_pass,
                    );
                }

                let Some(layer_physical_bounds) =
                    physical_bounds.intersection(&(layer.bounds * scale_factor))
                else {
                    continue;
                };

                let Some(scissor_rect) = layer_physical_bounds.snap() else {
                    continue;
                };
                let scissor_rect = groups.clip(scissor_rect);

                if self.cached_draw_state.holds_apart(start_idx, layer_index) {
                    quad_layer += usize::from(!layer.quads.is_empty());
                    #[cfg(any(feature = "svg", feature = "image"))]
                    {
                        image_layer += usize::from(!layer.images.is_empty());
                    }
                    text_layer += layer
                        .text
                        .iter()
                        .filter(|item| matches!(item, text::Item::Group { .. }))
                        .count();
                    continue;
                }

                self.place_cached(&mut render_pass, layer, &[scissor_rect], viewport);

                if !layer.quads.is_empty() {
                    self.quad.render(
                        &self.engine.quad_pipeline,
                        quad_layer,
                        scissor_rect,
                        &layer.quads,
                        0,
                        &mut render_pass,
                    );
                    quad_layer += 1;
                }

                #[cfg(any(feature = "svg", feature = "image"))]
                if !layer.images.is_empty() {
                    self.image.render(
                        &self.engine.image_pipeline,
                        image_layer,
                        scissor_rect,
                        &mut render_pass,
                    );
                    image_layer += 1;
                }

                if !layer.text.is_empty() {
                    text_layer += self.text.render(
                        &self.engine.text_pipeline,
                        &self.text_viewport,
                        text_layer,
                        &layer.text,
                        scissor_rect,
                        &mut render_pass,
                    );
                }
            }

            let _ = ManuallyDrop::into_inner(render_pass);
        }

        // Composite the offscreen texture back to the main target with gradient fade
        {
            let offscreen_view = self.gradient_fade.texture_view().unwrap();
            if let Some(pipeline) = self.engine.gradient_fade_pipeline() {
                pipeline.render(
                    &self.engine.device,
                    encoder,
                    offscreen_view,
                    target,
                    &region.fade,
                    viewport,
                );
            }
        }
    }

    /// Apply a single cached scale region by rendering its layers to an
    /// offscreen texture at 1x, then compositing as a scaled quad.
    fn apply_cached_scale_region(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        region: &cached_scale::CachedScaleRegion,
        viewport: &Viewport,
    ) {
        let physical_size = viewport.physical_size();
        let scale_factor = viewport.scale_factor();
        let physical_bounds =
            Rectangle::<f32>::from(Rectangle::with_size(viewport.physical_size()));

        let total_layers = self.layers.as_slice().len();
        let start = region.start_layer.min(total_layers);
        let end = region.end_layer.min(total_layers);
        if start >= end {
            return;
        }

        // Ensure the offscreen texture exists
        {
            let _ = self.cached_scale_state.get_or_create_texture(
                &self.engine.device,
                self.engine.format,
                physical_size,
            );
        }

        // Clear the offscreen texture
        {
            let offscreen_view = self.cached_scale_state.texture_view().unwrap();
            let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("iced_wgpu.cached_scale.clear_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: offscreen_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: crate::profile::pass(
                    "iced_wgpu.cached_scale.clear_pass",
                    offscreen_view,
                )
                .as_ref()
                .map(crate::profile::Writes::get),
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }

        // Render layers to offscreen texture.
        // Content is already at render_scale (transformation applied in start_cached_scale).
        {
            use std::mem::ManuallyDrop;

            let offscreen_view = self.cached_scale_state.texture_view().unwrap();
            let mut render_pass = ManuallyDrop::new(
                encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("iced_wgpu.cached_scale.layer_render_pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: offscreen_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: crate::profile::pass(
                        "iced_wgpu.cached_scale.layer_render_pass",
                        offscreen_view,
                    )
                    .as_ref()
                    .map(crate::profile::Writes::get),
                    occlusion_query_set: None,
                    multiview_mask: None,
                }),
            );

            render_pass.set_viewport(
                0.0,
                0.0,
                physical_size.width as f32,
                physical_size.height as f32,
                0.0,
                1.0,
            );
            render_pass.set_scissor_rect(0, 0, physical_size.width, physical_size.height);

            let layers_slice = self.layers.as_slice();
            let end_idx = region.end_layer.min(layers_slice.len());
            let start_idx = region.start_layer.min(end_idx);

            // Count primitives in layers before our range to calculate offsets
            let mut quad_offset = 0usize;
            let mut text_offset = 0usize;
            #[cfg(any(feature = "svg", feature = "image"))]
            let mut image_offset = 0usize;

            for layer in &layers_slice[..start_idx] {
                if physical_bounds
                    .intersection(&(layer.bounds * scale_factor))
                    .and_then(Rectangle::snap)
                    .is_none()
                {
                    continue;
                }
                if !layer.quads.is_empty() {
                    quad_offset += 1;
                }
                text_offset += layer
                    .text
                    .iter()
                    .filter(|item| matches!(item, text::Item::Group { .. }))
                    .count();
                #[cfg(any(feature = "svg", feature = "image"))]
                if !layer.images.is_empty() {
                    image_offset += 1;
                }
            }

            let mut quad_layer = quad_offset;
            let mut text_layer = text_offset;
            #[cfg(any(feature = "svg", feature = "image"))]
            let mut image_layer = image_offset;

            let mut groups = group::Pass::new(
                self.groups.regions(),
                offscreen_view,
                true,
                viewport,
                &self.glass,
            );

            for (layer_index, layer) in layers_slice
                .iter()
                .enumerate()
                .take(end_idx)
                .skip(start_idx)
            {
                groups.step_direct(
                    layer_index,
                    compositor(
                        &self.engine,
                        &self.groups,
                        &self.direct,
                        &self.outlines,
                        &self.glass,
                        viewport,
                    ),
                );
                if groups.changes_at(layer_index) {
                    let _ = ManuallyDrop::into_inner(render_pass);

                    groups.step(
                        layer_index,
                        &mut self.group_pool,
                        compositor(
                            &self.engine,
                            &self.groups,
                            &self.direct,
                            &self.outlines,
                            &self.glass,
                            viewport,
                        ),
                        encoder,
                    );
                    render_pass = ManuallyDrop::new(groups.begin(encoder));
                }
                if groups.puts_at(layer_index) {
                    groups.put(
                        layer_index,
                        &mut self.group_pool,
                        compositor(
                            &self.engine,
                            &self.groups,
                            &self.direct,
                            &self.outlines,
                            &self.glass,
                            viewport,
                        ),
                        &mut render_pass,
                    );
                }

                let Some(layer_physical_bounds) =
                    physical_bounds.intersection(&(layer.bounds * scale_factor))
                else {
                    continue;
                };

                let Some(scissor_rect) = layer_physical_bounds.snap() else {
                    continue;
                };
                let scissor_rect = groups.clip(scissor_rect);

                if self.cached_draw_state.holds_apart(start, layer_index) {
                    quad_layer += usize::from(!layer.quads.is_empty());
                    #[cfg(any(feature = "svg", feature = "image"))]
                    {
                        image_layer += usize::from(!layer.images.is_empty());
                    }
                    text_layer += layer
                        .text
                        .iter()
                        .filter(|item| matches!(item, text::Item::Group { .. }))
                        .count();
                    continue;
                }

                self.place_cached(&mut render_pass, layer, &[scissor_rect], viewport);

                if !layer.quads.is_empty() {
                    self.quad.render(
                        &self.engine.quad_pipeline,
                        quad_layer,
                        scissor_rect,
                        &layer.quads,
                        0,
                        &mut render_pass,
                    );
                    quad_layer += 1;
                }

                #[cfg(any(feature = "svg", feature = "image"))]
                if !layer.images.is_empty() {
                    self.image.render(
                        &self.engine.image_pipeline,
                        image_layer,
                        scissor_rect,
                        &mut render_pass,
                    );
                    image_layer += 1;
                }

                if !layer.text.is_empty() {
                    text_layer += self.text.render(
                        &self.engine.text_pipeline,
                        &self.text_viewport,
                        text_layer,
                        &layer.text,
                        scissor_rect,
                        &mut render_pass,
                    );
                }
            }

            let _ = ManuallyDrop::into_inner(render_pass);
        }

        // Composite the offscreen texture back to the main target as a scaled
        // quad, blurring it on the way if the region asked for one. The
        // intermediate is only allocated when something actually blurs.
        {
            if region.blur_radius > 0.0 {
                let _ = self.cached_scale_state.get_or_create_blur_intermediate(
                    &self.engine.device,
                    self.engine.format,
                    physical_size,
                );
            }

            let offscreen_view = self.cached_scale_state.texture_view().unwrap();
            let intermediate = self.cached_scale_state.blur_intermediate_view();
            if let Some(pipeline) = self.engine.cached_scale_pipeline() {
                pipeline.render(
                    &self.engine.device,
                    encoder,
                    offscreen_view,
                    intermediate,
                    target,
                    region,
                    viewport,
                );
            }
        }
    }

    /// Draws the capture of `layer` in the open pass, if it has one.
    fn place_cached(
        &self,
        render_pass: &mut wgpu::RenderPass<'_>,
        layer: &Layer,
        scissors: &[Rectangle<u32>],
        viewport: &Viewport,
    ) {
        let Some(cached) = &layer.cached else {
            return;
        };
        let Some(pipeline) = self.engine.cached_draw_pipeline() else {
            return;
        };
        let clip = rounded_clip(layer, viewport.scale_factor());
        let Some(placed) = pipeline.place(&self.engine.device, cached, &clip, viewport) else {
            return;
        };
        for scissor in scissors {
            render_pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
            pipeline.draw(render_pass, &placed);
        }
    }

    /// Draws the layers of a capture, and the effects in them, into its texture.
    fn render_capture(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        capture: &cached_draw::Capture,
        fades: &[gradient_fade::GradientFadeRegion],
        scales: &[cached_scale::CachedScaleRegion],
        viewport: &Viewport,
    ) {
        use std::mem::ManuallyDrop;

        let scale_factor = viewport.scale_factor();
        let frame = Rectangle::<f32>::from(Rectangle::with_size(viewport.physical_size()));
        let on_frame = |layer: &Layer| {
            frame
                .intersection(&(layer.bounds * scale_factor))
                .and_then(Rectangle::snap)
        };
        let scale = Transformation::scale(scale_factor);

        let target = self.cached_draw_state.target(
            &capture.content,
            &self.engine.device,
            self.engine.format,
            viewport,
        );
        let view = target.view.clone();
        let mut render_pass = ManuallyDrop::new(group::begin_pass(
            encoder,
            &view,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        ));

        // The effects in the capture, by the layer after their last.
        let fades: Vec<_> = fades
            .iter()
            .filter(|region| capture.encloses(region.start_layer))
            .collect();
        let scales: Vec<_> = scales
            .iter()
            .filter(|region| capture.encloses(region.start_layer))
            .collect();

        let end = capture.end_layer.min(self.layers.as_slice().len());
        let mut quad_layer = 0;
        let mut overlay_quad_layer = 0;
        let mut text_layer = 0;
        #[cfg(any(feature = "svg", feature = "image"))]
        let mut image_layer = 0;

        let regions = self.groups.regions().to_vec();
        let mut groups = group::Pass::new(&regions, &view, true, viewport, &self.glass);
        let mut current = view.clone();

        for index in 0..=end {
            // Nothing is drawn in the layer past the last; what ends there is.
            let past = index == end;

            if fades
                .iter()
                .any(|region| region.end_layer.min(end) == index)
                || scales
                    .iter()
                    .any(|region| region.end_layer.min(end) == index)
            {
                let _ = ManuallyDrop::into_inner(render_pass);
                for region in &fades {
                    if region.end_layer.min(end) == index {
                        self.apply_gradient_fade_region(encoder, &current, region, viewport);
                    }
                }
                for region in &scales {
                    if region.end_layer.min(end) == index {
                        self.apply_cached_scale_region(encoder, &current, region, viewport);
                    }
                }
                render_pass =
                    ManuallyDrop::new(group::begin_pass(encoder, &current, wgpu::LoadOp::Load));
            }
            if past {
                break;
            }

            // A group inside an effect opens in the pass that draws the effect.
            let drawn = capture.holds(index)
                && !self
                    .cached_draw_state
                    .holds_apart(capture.start_layer + 1, index)
                && !fades
                    .iter()
                    .any(|region| (region.start_layer..region.end_layer).contains(&index))
                && !scales
                    .iter()
                    .any(|region| (region.start_layer..region.end_layer).contains(&index));

            if drawn {
                groups.step_direct(
                    index,
                    compositor(
                        &self.engine,
                        &self.groups,
                        &self.direct,
                        &self.outlines,
                        &self.glass,
                        viewport,
                    ),
                );
                if groups.changes_at(index) {
                    let _ = ManuallyDrop::into_inner(render_pass);
                    groups.step(
                        index,
                        &mut self.group_pool,
                        compositor(
                            &self.engine,
                            &self.groups,
                            &self.direct,
                            &self.outlines,
                            &self.glass,
                            viewport,
                        ),
                        encoder,
                    );
                    current = groups.target().clone();
                    render_pass = ManuallyDrop::new(groups.begin(encoder));
                }
                if groups.puts_at(index) {
                    groups.put(
                        index,
                        &mut self.group_pool,
                        compositor(
                            &self.engine,
                            &self.groups,
                            &self.direct,
                            &self.outlines,
                            &self.glass,
                            viewport,
                        ),
                        &mut render_pass,
                    );
                }
            }

            let layer = &self.layers.as_slice()[index];
            // One off the frame was not prepared, and has no place in the buffers.
            let Some(scissor) = on_frame(layer) else {
                continue;
            };
            let scissor = if drawn { groups.clip(scissor) } else { scissor };

            if drawn {
                self.place_cached(&mut render_pass, layer, &[scissor], viewport);
            }

            if !layer.quads.is_empty() {
                if drawn {
                    self.quad.render(
                        &self.engine.quad_pipeline,
                        quad_layer,
                        scissor,
                        &layer.quads,
                        0,
                        &mut render_pass,
                    );
                }
                quad_layer += 1;
            }

            if drawn && !layer.triangles.is_empty() {
                let _ = ManuallyDrop::into_inner(render_pass);
                let _ = self.triangle.render(
                    &self.engine.triangle_pipeline,
                    encoder,
                    &current,
                    self.triangle.start_of(&layer.triangles),
                    &layer.triangles,
                    Rectangle::<f32>::from(scissor),
                    scale,
                );
                render_pass =
                    ManuallyDrop::new(group::begin_pass(encoder, &current, wgpu::LoadOp::Load));
            }

            if drawn && !layer.primitives.is_empty() {
                let storage = self
                    .engine
                    .primitive_storage
                    .read()
                    .expect("Read primitive storage");
                let mut own_pass = Vec::new();

                for instance in &layer.primitives {
                    let bounds = instance.bounds * scale_factor;
                    let Some(clip) = shown_of(instance.bounds, layer, frame, scale_factor) else {
                        continue;
                    };
                    render_pass.set_viewport(
                        bounds.x,
                        bounds.y,
                        bounds.width,
                        bounds.height,
                        0.0,
                        1.0,
                    );
                    render_pass.set_scissor_rect(clip.x, clip.y, clip.width, clip.height);
                    if !instance.primitive.draw(&storage, &mut render_pass) {
                        own_pass.push((instance, clip));
                    }
                }
                render_pass.set_viewport(0.0, 0.0, frame.width, frame.height, 0.0, 1.0);

                if !own_pass.is_empty() {
                    let _ = ManuallyDrop::into_inner(render_pass);
                    for (instance, clip) in own_pass {
                        instance
                            .primitive
                            .render(&storage, encoder, &current, &clip);
                    }
                    render_pass =
                        ManuallyDrop::new(group::begin_pass(encoder, &current, wgpu::LoadOp::Load));
                }
            }

            #[cfg(any(feature = "svg", feature = "image"))]
            if !layer.images.is_empty() {
                if drawn {
                    self.image.render(
                        &self.engine.image_pipeline,
                        image_layer,
                        scissor,
                        &mut render_pass,
                    );
                }
                image_layer += 1;
            }

            if drawn && !layer.text.is_empty() {
                text_layer += self.text.render(
                    &self.engine.text_pipeline,
                    &self.text_viewport,
                    text_layer,
                    &layer.text,
                    scissor,
                    &mut render_pass,
                );
            } else {
                text_layer += layer
                    .text
                    .iter()
                    .filter(|item| matches!(item, text::Item::Group { .. }))
                    .count();
            }

            if !layer.overlay_quads.is_empty() {
                if drawn {
                    self.overlay_quad.render(
                        &self.engine.quad_pipeline,
                        overlay_quad_layer,
                        scissor,
                        &layer.overlay_quads,
                        0,
                        &mut render_pass,
                    );
                }
                overlay_quad_layer += 1;
            }
        }

        let _ = ManuallyDrop::into_inner(render_pass);
        groups.finish(
            &mut self.group_pool,
            compositor(
                &self.engine,
                &self.groups,
                &self.direct,
                &self.outlines,
                &self.glass,
                viewport,
            ),
            encoder,
        );
        target.finish(encoder);
    }
}

/// The pixels of the `frame` that `layer` shows of `bounds`, which are in its logical pixels.
fn shown_of(
    bounds: Rectangle,
    layer: &Layer,
    frame: Rectangle,
    scale_factor: f32,
) -> Option<Rectangle<u32>> {
    let clip = frame
        .intersection(&(layer.bounds * scale_factor))
        .filter(|clip| clip.snap().is_some())?;

    (bounds * scale_factor)
        .intersection(&clip)
        .and_then(Rectangle::snap)
}

/// The rounded clip of a layer in physical pixels, or none for a rectangular one.
fn rounded_clip(layer: &Layer, scale_factor: f32) -> quad::Clip {
    let Some((bounds, radius)) = layer.rounded else {
        return quad::Clip::NONE;
    };
    let bounds = bounds * scale_factor;

    quad::Clip {
        bounds: [bounds.x, bounds.y, bounds.width, bounds.height],
        // As the tiny-skia mask does.
        radius: graphics::layer::fitted_radii((radius * scale_factor).into(), bounds.size()),
    }
}

/// `value`, in physical pixels, on the nearest 64th of a pixel, for where a text starts: what
/// a picture's corner moves a hair off a 64th lands on it again.
pub(crate) fn on_grid(value: f32) -> f32 {
    (value * 64.0).round() / 64.0
}

/// `bounds` in physical pixels with each edge on a whole pixel, by the rule and in the order of
/// `shader/quad/solid.wgsl`, so that an image and a quad of the same bounds share their edges.
pub(crate) fn on_pixels(bounds: Rectangle) -> Rectangle {
    let land = |value: f32| (value + 0.001).round_ties_even();
    let (x, y) = (land(bounds.x), land(bounds.y));
    Rectangle {
        x,
        y,
        width: land(bounds.x + bounds.width) - x,
        height: land(bounds.y + bounds.height) - y,
    }
}

/// The rounded clip that cuts a layer's glyphs, as it cuts its quads.
fn rounded_text_clip(layer: &Layer, scale_factor: f32) -> Option<cryoglyph::RoundedBounds> {
    let clip = rounded_clip(layer, scale_factor);
    clip.radius
        .iter()
        .any(|radius| *radius > 0.0)
        .then_some(cryoglyph::RoundedBounds {
            bounds: clip.bounds,
            radii: clip.radius,
        })
}

impl core::Renderer for Renderer {
    fn start_layer(&mut self, bounds: Rectangle) {
        self.layers.push_clip(bounds);
        self.label_layer();
    }

    #[cfg(feature = "profile")]
    fn push_label(&mut self, label: core::profile::Label) {
        self.labels.push(label);
    }

    #[cfg(feature = "profile")]
    fn pop_label(&mut self) {
        let _ = self.labels.pop();
    }

    fn start_layer_rounded(&mut self, bounds: Rectangle, radius: crate::core::border::Radius) {
        // A browser clips a rounded box on whole pixels, unless it lands turned.
        let whole = crate::core::css::ENABLED && !self.groups.in_turned_picture();
        let bounds = if whole {
            self.layers
                .on_whole_pixels(bounds, self.scale_factor.unwrap_or(1.0))
        } else {
            bounds
        };
        // Square corners on whole pixels cut nothing a plain clip does not, and every quad
        // in a rounded clip reads its mask.
        if whole && <[f32; 4]>::from(radius).iter().all(|radius| *radius <= 0.0) {
            self.layers.push_clip(bounds);
        } else {
            self.layers.push_clip_rounded(bounds, radius);
        }
        self.label_layer();
    }

    fn end_layer(&mut self) {
        self.layers.pop_clip();
    }

    fn start_transformation(&mut self, transformation: Transformation) {
        self.layers.push_transformation(transformation);
    }

    fn end_transformation(&mut self) {
        self.layers.pop_transformation();
    }

    fn place_input(&mut self, place: core::input_method::Place) {
        self.layers.place_input(place);
    }

    fn input_place(&self) -> Option<core::input_method::Place> {
        self.layers.input_place()
    }

    fn painted_over_input(&self) -> &[Rectangle] {
        self.layers.painted_over_input()
    }

    fn fill_quad(&mut self, mut quad: core::renderer::Quad, background: impl Into<Background>) {
        let mut background = background.into();
        let css = self.css.get().is_some_and(|depth| *depth > 0);
        // Without its pipeline, a gradient is drawn in the average of its colors.
        if let Background::Gradient(gradient) = &background {
            let pipeline = &self.engine.quad_pipeline;
            let refused = if css {
                pipeline.css_gradient().is_none()
            } else {
                pipeline.gradient().is_none()
            };
            if refused {
                background = Background::Color(average(gradient));
            }
        }
        if !matches!(background, Background::Color(color) if color.a == 0.0) {
            self.layers.paint_over_input(quad.bounds);
        }
        let in_picture = self.groups.in_composited_picture();
        // A browser lines up nothing that lands turned.
        quad.snap &= !self.groups.in_turned_picture();
        let scale_factor = self.scale_factor.unwrap_or(1.0);
        let (layer, transformation) = self.layers.current_mut();
        // A picture is drawn at the scale of its box, so its box lands alike.
        let quad = if in_picture {
            let border = crate::graphics::group::scaled_border(
                quad.border,
                transformation.scale_factor(),
                scale_factor,
            );
            core::renderer::Quad { border, ..quad }
        } else {
            quad
        };
        layer.draw_quad(quad, background, transformation, core::css::Only::new(css));
    }

    #[cfg(feature = "css")]
    fn start_css(&mut self) {
        if let Some(depth) = self.css.get_mut() {
            *depth += 1;
        }
    }

    #[cfg(feature = "css")]
    fn end_css(&mut self) {
        if let Some(depth) = self.css.get_mut() {
            *depth = depth.saturating_sub(1);
        }
    }

    #[cfg(feature = "css")]
    fn fill_panel(&mut self, panel: core::renderer::Panel) {
        // Without its pipeline, a panel is drawn as a quad with the border of its top side.
        if self.engine.quad_pipeline.panel().is_none() {
            let side = panel.sides[0];
            self.fill_quad(
                core::renderer::Quad {
                    bounds: panel.bounds,
                    border: core::Border {
                        color: side.color,
                        width: side.width,
                        radius: panel.radii[0].width.into(),
                        ..core::Border::default()
                    },
                    ..core::renderer::Quad::default()
                },
                panel.color,
            );
            return;
        }
        self.layers.paint_over_input(panel.bounds);
        let scale_factor = self.scale_factor.unwrap_or(1.0);
        // A picture that may be drawn through its matrix lands its boxes then.
        let drawn_through = self.groups.in_picture() && !self.groups.in_composited_picture();
        // A browser lines up nothing that lands turned.
        let snap = !self.groups.in_turned_picture();
        let (layer, transformation) = self.layers.current_mut();
        let panel = if drawn_through {
            panel
        } else {
            crate::graphics::panel::scaled(panel, transformation.scale_factor(), scale_factor)
        };
        layer.draw_panel(panel, transformation, snap);
    }

    fn allocate_image(
        &mut self,
        _handle: &core::image::Handle,
        _callback: impl FnOnce(Result<core::image::Allocation, core::image::Error>) + Send + 'static,
    ) {
        #[cfg(feature = "image")]
        self.image_cache
            .get_mut()
            .allocate_image(_handle, _callback);
    }

    fn hint(&mut self, scale_factor: f32) {
        self.scale_factor = Some(scale_factor);
    }

    fn scale_factor(&self) -> Option<f32> {
        Some(self.scale_factor? * self.layers.transformation().scale_factor())
    }

    fn tick(&mut self) {
        #[cfg(feature = "image")]
        self.image_cache.get_mut().receive();
    }

    fn reset(&mut self, new_bounds: Rectangle) {
        self.layers.reset(new_bounds);
        #[cfg(feature = "profile")]
        self.labels.clear();
        self.groups.clear();
        #[cfg(feature = "css")]
        self.effects_before.clear();
        self.gradient_fade.clear();
        self.cached_scale_state.clear();
        #[cfg(feature = "image")]
        if self.cached_draw_state.awaits() {
            let cache = self.image_cache.get_mut();
            cache.receive();
            self.cached_draw_state.arrived(|id| cache.is_pending(id));
        }
        self.cached_draw_state.next_frame();
        self.blur_state.clear();
    }

    fn start_opacity(&mut self, _bounds: Rectangle, opacity: f32) {
        // Without the pipeline that composites a group, it draws at full opacity: a missing
        // fade is better than missing content. One too faded to see is cut to nothing.
        if opacity < 1.0 {
            let _ = self.engine.cached_draw_pipeline();
        }
        let opacity = if self.engine.cached_draw_refused() {
            let unseen = opacity < 0.5 / 255.0;
            self.unseen.push(unseen);
            if unseen {
                // Every clip inside is cut to this empty one.
                self.layers
                    .push_clip(Rectangle::new(Point::ORIGIN, Size::ZERO));
                self.layers.hold_clip();
            }
            1.0
        } else {
            opacity
        };
        match self.groups.start(opacity) {
            graphics::opacity::Start::Pass => {}
            graphics::opacity::Start::Split => self.layers.split_in_place(),
            graphics::opacity::Start::Composite => {
                self.groups.fill_picture();
                self.layers.split_in_place();
                self.groups.open(self.layers.active_count() - 1);
            }
        }
    }

    fn end_opacity(&mut self) {
        if self.engine.cached_draw_refused() && self.unseen.pop() == Some(true) {
            self.layers.release_clip();
            self.layers.pop_clip();
        }
        match self.groups.end() {
            graphics::opacity::End::Pass => {}
            graphics::opacity::End::Split => self.layers.split_in_place(),
            graphics::opacity::End::Close => {
                self.layers.flush();
                let end = self.layers.active_count();
                let once = !self.keeps_groups()
                    && self
                        .groups
                        .fading()
                        .is_some_and(|start| self.draws_once(start, end));
                let scaled = if once {
                    self.groups.close_scaled(end)
                } else {
                    self.groups.close(end)
                };
                if let Some(scaled) = scaled {
                    self.scale_group(scaled);
                }
                self.layers.split_in_place();
            }
        }
    }

    #[cfg(feature = "css")]
    fn start_group(&mut self, bounds: Rectangle, group: &core::renderer::Group) {
        self.effects_before.push(self.effects());
        let engine = &self.engine;
        self.groups.start_group_with(
            &mut self.layers,
            group,
            bounds,
            self.scale_factor.unwrap_or(1.0),
            || engine.group_pipeline().is_some(),
        );
    }

    #[cfg(feature = "css")]
    fn end_group(&mut self) {
        let before = self.effects_before.pop();
        let Some((region, picture)) = self.groups.end_group(&mut self.layers) else {
            return;
        };
        // What a corner cuts is known only in the pixels the frame is drawn in.
        let Some(scale_factor) = self.scale_factor else {
            return;
        };
        let picture = picture.clone();
        let alone = before == Some(self.effects())
            && !self.groups.in_turned_picture()
            && !self.groups.holds_others(&region);
        if alone && self.draw_in_place(region.start..region.end, &picture, scale_factor) {
            self.groups.forget_last();
        }
    }

    fn start_stretch(&mut self, bounds: Rectangle, intensity: Vector) {
        let stretch = graphics::stretch::Stretch {
            bounds: bounds * self.layers.transformation(),
            intensity,
        };
        let start = if self.engine.cached_draw_pipeline().is_some() {
            self.groups.start_stretch(stretch)
        } else {
            self.unseen.push(false);
            self.groups.start(1.0)
        };
        match start {
            graphics::opacity::Start::Pass => {}
            graphics::opacity::Start::Split => self.layers.split_in_place(),
            graphics::opacity::Start::Composite => {
                self.groups.fill_picture();
                self.layers.split_in_place();
                self.groups.open(self.layers.active_count() - 1);
            }
        }
    }

    fn end_stretch(&mut self) {
        self.end_opacity();
    }

    fn start_gradient_fade(
        &mut self,
        bounds: Rectangle,
        direction: u8,
        fade_start: f32,
        fade_end: f32,
        overflow_margin: f32,
    ) {
        // Without its pipeline, what fades is drawn plain where it is.
        if self.engine.gradient_fade_pipeline().is_none() {
            return;
        }
        self.groups.fill_picture();
        // A texture has lengths of its own.
        let bounds = if self.cached_draw_state.is_apart() {
            bounds * self.layers.transformation()
        } else {
            bounds
        };
        // Flush current layer to ensure all prior content is committed
        self.layers.flush();
        let layer_count = self.layers.active_count();

        let fade_direction = match direction {
            0 => gradient_fade::FadeDirection::TopToBottom,
            1 => gradient_fade::FadeDirection::BottomToTop,
            2 => gradient_fade::FadeDirection::LeftToRight,
            3 => gradient_fade::FadeDirection::RightToLeft,
            4 => gradient_fade::FadeDirection::VerticalBoth,
            5 => gradient_fade::FadeDirection::HorizontalBoth,
            _ => gradient_fade::FadeDirection::TopToBottom,
        };

        let fade = gradient_fade::GradientFade::new(bounds)
            .direction(fade_direction)
            .fade_start(fade_start)
            .fade_end(fade_end)
            .overflow_margin(overflow_margin);

        self.gradient_fade.start(fade, layer_count);
    }

    fn end_gradient_fade(&mut self) {
        if self.engine.gradient_fade_pipeline().is_none() {
            return;
        }
        // Flush current layer to ensure all gradient fade content is committed
        self.layers.flush();
        let layer_count = self.layers.active_count();

        let _ = self.gradient_fade.end(layer_count);
    }

    fn start_cached_scale_blurred(
        &mut self,
        bounds: Rectangle,
        render_scale: f32,
        display_scale: f32,
        blur_radius: f32,
    ) {
        // Without its pipeline, what scales is drawn plain where it is, at its own size.
        if self.engine.cached_scale_pipeline().is_none() {
            return;
        }
        self.groups.fill_picture();
        // Get the current transformation (e.g. scroll offset) BEFORE flushing
        // so we can transform bounds from content-space to screen-space.
        // The region must store screen-space bounds for correct offscreen
        // rendering and compositing (content-space positions may be outside
        // the physical viewport in scrollable containers).
        let transformation = self.layers.transformation();

        self.layers.flush();
        let layer_count = self.layers.active_count();
        // Expand clip bounds to accommodate shadows and the scale growth.
        // Use render_scale for padding since content is rasterized at that size.
        let padding =
            32.0 + bounds.width.max(bounds.height) * (render_scale.max(display_scale) - 1.0);
        let expanded = Rectangle {
            x: bounds.x - padding,
            y: bounds.y - padding,
            width: bounds.width + padding * 2.0,
            height: bounds.height + padding * 2.0,
        };

        // Transform to screen space for the cached scale region
        let screen_bounds = bounds * transformation;
        let screen_expanded = expanded * transformation;

        self.cached_scale_state.start(
            screen_bounds,
            screen_expanded,
            render_scale,
            display_scale,
            blur_radius,
            layer_count,
        );
        // Push a dedicated clip layer so content gets its own layer slot
        // (otherwise it draws into the current layer and active_count won't change)
        // Note: start_layer calls push_clip which applies the transformation,
        // so we pass the original content-space expanded bounds here.
        self.start_layer(expanded);

        // Apply render_scale transformation inside the layer so that text/SVGs
        // are rasterized at the higher resolution. Scale around bounds center.
        if (render_scale - 1.0).abs() > 0.0001 {
            let cx = bounds.x + bounds.width / 2.0;
            let cy = bounds.y + bounds.height / 2.0;
            let transform = Transformation::translate(cx, cy)
                * Transformation::scale(render_scale)
                * Transformation::translate(-cx, -cy);
            self.start_transformation(transform);
        }
    }

    fn end_cached_scale(&mut self) {
        if self.engine.cached_scale_pipeline().is_none() {
            return;
        }
        // Pop the render_scale transformation if one was pushed.
        // Check if the active region has a render_scale != 1.0.
        if self
            .cached_scale_state
            .active_render_scale()
            .is_some_and(|rs| (rs - 1.0).abs() > 0.0001)
        {
            self.end_transformation();
        }
        // Pop the clip layer we pushed in start_cached_scale
        self.end_layer();
        self.layers.flush();
        let layer_count = self.layers.active_count();
        let _ = self.cached_scale_state.end(layer_count);
    }

    fn start_cached_draw(&mut self, key: u64, bounds: Rectangle) {
        self.groups.fill_picture();
        self.layers.flush();

        let transformation = self.layers.transformation();
        let frame = self.layers.as_slice()[0].bounds;
        let (layer, _) = self.layers.current_mut();
        let cut = layer.rounded.is_some()
            || !(bounds * transformation).is_within(&layer.bounds.expand(0.01));
        let apart = cached::apart(
            bounds,
            transformation,
            frame,
            self.scale_factor.unwrap_or(1.0),
            cut,
        );

        let target = bounds * transformation;
        let mut take = self.cached_draw_state.take(key, target, apart);
        // Without its pipeline nothing drawn ahead can be placed: it is drawn live.
        if self.engine.cached_draw_pipeline().is_none() {
            take = Take::Live;
        }
        let area = match take {
            Take::Apart(apart) => bounds * apart,
            Take::Placed | Take::Live => target,
        };
        let mut pixels = 0;
        if take != Take::Live {
            let scale = self.scale_factor.unwrap_or(1.0);
            let size = frame.size() * scale;
            let size = Size::new(size.width.round() as u32, size.height.round() as u32);
            match self.cached_draw_state.room(key, target, area, scale, size) {
                Some(room) => pixels = room,
                None => take = Take::Live,
            }
        }

        match take {
            // Layers of its own, cut like what is around them: the capture leaves out what
            // reaches outside the bounds, but the frame shows it.
            Take::Placed => self.layers.push_own(),
            Take::Apart(apart) => {
                let held = area.expand(1.0);
                let size = Size::new(held.x + held.width, held.y + held.height);
                let _ = self.layers.push_picture(size, apart);
            }
            Take::Live => {}
        }
        let start_layer = self.layers.active_count() - 1;

        self.cached_draw_state.start(cached_draw::Open {
            key,
            area,
            start_layer,
            target,
            take,
            blurs: false,
            pixels,
        });
    }

    fn end_cached_draw(&mut self) -> bool {
        let Some((open, drawn)) = self.cached_draw_state.end() else {
            return true;
        };
        // Closing the capture can open a layer for what comes after it.
        let end = self.layers.active_count();
        match open.take {
            Take::Placed => self.layers.pop_own(),
            Take::Apart(_) => self.layers.pop_apart(),
            Take::Live => return drawn,
        }
        self.layers.flush();
        self.cached_draw_state.keep(&open, end);

        drawn
    }

    fn is_cached(&self, key: u64) -> bool {
        self.cached_draw_state.contains(key)
    }

    fn keep_cached(&mut self, key: u64) -> bool {
        self.cached_draw_state.keep_alive(key)
    }

    fn draw_cached(&mut self, key: u64, bounds: Rectangle, opacity: f32) {
        let Some(content) = self.cached_draw_state.get(key) else {
            return;
        };
        if opacity <= 0.0 {
            return;
        }
        self.layers.paint_over_input(bounds);
        self.groups.fill_picture();
        self.layers.split_in_place();
        let (layer, transformation) = self.layers.current_mut();
        layer.cached = Some(cached_draw::Cached {
            content,
            target: bounds * transformation,
            opacity,
        });
        self.layers.split_in_place();
    }

    fn draw_backdrop_blur(
        &mut self,
        bounds: Rectangle,
        radius: f32,
        border_radius: [f32; 4],
        fade_start: f32,
        saturation: f32,
    ) {
        self.draw_backdrop_blur_with_fade(
            bounds,
            radius,
            border_radius,
            0,
            fade_start,
            1.0,
            saturation,
        );
    }

    #[cfg(feature = "css")]
    fn draw_backdrop_filters(
        &mut self,
        bounds: Rectangle,
        border_radius: [f32; 4],
        filters: &[core::renderer::Filter],
    ) {
        self.cached_draw_state.blurs();
        // What is drawn apart from the frame has nothing under it to filter.
        if self.cached_draw_state.is_apart() {
            return;
        }
        self.layers.paint_over_input(bounds);
        let _ = self.groups.draw_glass(
            &mut self.layers,
            bounds,
            border_radius,
            filters,
            self.scale_factor.unwrap_or(1.0),
        );
    }

    fn draw_backdrop_filter(&mut self, filter: core::renderer::BackdropFilter) {
        self.draw_backdrop_blur_with_fade(
            filter.bounds,
            filter.radius,
            filter.border_radius,
            filter.fade_direction,
            filter.fade_start,
            filter.fade_end,
            filter.saturation,
        );

        if filter.snap && !self.groups.in_picture() && !self.cached_draw_state.is_apart() {
            self.blur_state.snap_last();
        }
    }

    fn draw_backdrop_blur_with_fade(
        &mut self,
        bounds: Rectangle,
        radius: f32,
        border_radius: [f32; 4],
        fade_direction: u8,
        fade_start: f32,
        fade_end: f32,
        saturation: f32,
    ) {
        if self.groups.in_picture() {
            return;
        }
        self.cached_draw_state.blurs();
        // What is drawn apart from the frame has nothing under it to blur: it is drawn again.
        if self.cached_draw_state.is_apart() {
            return;
        }

        self.layers.paint_over_input(bounds);

        // A group around the blur is scaled rather than composited, and
        // scales the region's strength when it ends (see `scale_group`).
        self.groups.mark_backdrop();

        // Transform bounds from content-space to screen-space so the blur region
        // is placed correctly when drawn inside a with_translation/with_transformation.
        let transformation = self.layers.transformation();
        let screen_bounds = bounds * transformation;

        log::trace!(
            "draw_backdrop_blur: bounds=({:.1},{:.1},{:.1},{:.1}), screen_bounds=({:.1},{:.1},{:.1},{:.1}), radius={:.1}, layer_count={}",
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            screen_bounds.x,
            screen_bounds.y,
            screen_bounds.width,
            screen_bounds.height,
            radius,
            self.layers.active_count()
        );

        // Flush current layer to ensure all prior content is committed
        self.layers.flush();
        let layer_count = self.layers.active_count();

        // Record this blur region with the current layer index (using screen-space bounds)
        let blur = blur::BackdropBlur::with_border_radius_and_fade(
            screen_bounds,
            radius,
            border_radius,
            fade_direction,
            fade_start,
            fade_end,
            saturation,
        );
        self.blur_state.add_region(blur, layer_count);

        log::trace!(
            "draw_backdrop_blur: region added at layer_index={}, has_regions={}",
            layer_count,
            self.blur_state.has_regions()
        );
    }

    fn has_post_blur_content(&self) -> bool {
        self.blur_state.has_post_blur_content() || self.blur_state.has_regions()
    }

    fn start_post_blur_layer(&mut self, bounds: Rectangle) {
        if self.groups.in_picture() || self.cached_draw_state.is_apart() {
            self.layers.push_clip(bounds);
            return;
        }

        self.groups.mark_backdrop();
        // Transform bounds from content-space to screen-space
        let transformation = self.layers.transformation();
        let screen_bounds = bounds * transformation;

        log::trace!(
            "start_post_blur_layer: bounds=({:.1},{:.1},{:.1},{:.1}), screen_bounds=({:.1},{:.1},{:.1},{:.1})",
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            screen_bounds.x,
            screen_bounds.y,
            screen_bounds.width,
            screen_bounds.height
        );

        // Expand bounds to accommodate shadows that extend beyond the blur region.
        // We use a generous margin since we don't know the actual shadow size here.
        // Content outside the expanded bounds will still be clipped, but typical
        // shadows (offset + blur_radius < 100px) will render correctly.
        const SHADOW_MARGIN: f32 = 100.0;
        let expanded_bounds = Rectangle {
            x: bounds.x - SHADOW_MARGIN,
            y: bounds.y - SHADOW_MARGIN,
            width: bounds.width + SHADOW_MARGIN * 2.0,
            height: bounds.height + SHADOW_MARGIN * 2.0,
        };

        // Push a new layer for post-blur content with expanded bounds
        // This ensures children (including shadows) are drawn to a dedicated layer
        // that can be skipped in the main render pass and rendered after blur
        self.layers.push_clip(expanded_bounds);
        let layer_count = self.layers.active_count();
        log::trace!(
            "start_post_blur_layer: pushed layer, now have {} layers, recording from layer {}",
            layer_count,
            layer_count - 1
        );

        // Start recording post-blur content - use the new layer's index
        // The new layer is at index (layer_count - 1)
        // Use screen_bounds so it matches the blur region's coordinate space
        self.blur_state
            .start_post_blur(screen_bounds, layer_count - 1);
    }

    fn end_post_blur_layer(&mut self) {
        if self.groups.in_picture() || self.cached_draw_state.is_apart() {
            self.layers.pop_clip();
            return;
        }

        let current_layer = self.layers.active_count() - 1;
        log::trace!(
            "end_post_blur_layer: current_layer={}, will record end_layer={}",
            current_layer,
            current_layer + 1
        );

        // Pop the clipping layer we pushed in start_post_blur_layer
        self.layers.pop_clip();

        // End recording post-blur content
        // The content is in the layer we just popped, so end_layer = current_layer + 1
        self.blur_state.end_post_blur(current_layer + 1);
    }
}

impl core::text::Renderer for Renderer {
    type Font = Font;
    type Paragraph = Paragraph;
    type Editor = Editor;

    const ICON_FONT: Font = Font::with_name("Iced-Icons");
    const CHECKMARK_ICON: char = '\u{f00c}';
    const ARROW_DOWN_ICON: char = '\u{e800}';
    const ICED_LOGO: char = '\u{e801}';
    const SCROLL_UP_ICON: char = '\u{e802}';
    const SCROLL_DOWN_ICON: char = '\u{e803}';
    const SCROLL_LEFT_ICON: char = '\u{e804}';
    const SCROLL_RIGHT_ICON: char = '\u{e805}';

    fn default_font(&self) -> Self::Font {
        self.default_font
    }

    fn default_size(&self) -> Pixels {
        self.default_text_size
    }

    fn fill_paragraph(
        &mut self,
        text: &Self::Paragraph,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();

        layer.draw_paragraph(text, position, color, clip_bounds, transformation);
    }

    fn fill_editor(
        &mut self,
        editor: &Self::Editor,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_editor(editor, position, color, clip_bounds, transformation);
    }

    fn fill_text(
        &mut self,
        text: core::Text,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text(text, position, color, clip_bounds, transformation);
    }
}

impl graphics::text::Renderer for Renderer {
    fn fill_raw(&mut self, raw: graphics::text::Raw) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text_raw(raw, transformation);
    }
}

#[cfg(feature = "image")]
impl core::image::Renderer for Renderer {
    type Handle = core::image::Handle;

    fn load_image(
        &self,
        handle: &Self::Handle,
    ) -> Result<core::image::Allocation, core::image::Error> {
        self.image_cache
            .borrow_mut()
            .load_image(&self.engine.device, &self.engine.queue, handle)
    }

    fn measure_image(&self, handle: &Self::Handle) -> Option<core::Size<u32>> {
        self.image_cache.borrow_mut().measure_image(handle)
    }

    fn draw_image(&mut self, image: core::Image, bounds: Rectangle, clip_bounds: Rectangle) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_raster(image, bounds, clip_bounds, transformation);
    }
}

#[cfg(feature = "svg")]
impl core::svg::Renderer for Renderer {
    fn measure_svg(&self, handle: &core::svg::Handle) -> core::Size<u32> {
        self.image_cache.borrow_mut().measure_svg(handle)
    }

    fn draw_svg(&mut self, svg: core::Svg, bounds: Rectangle, clip_bounds: Rectangle) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_svg(svg, bounds, clip_bounds, transformation);
    }
}

impl graphics::mesh::Renderer for Renderer {
    fn draw_mesh(&mut self, mesh: graphics::Mesh) {
        debug_assert!(
            !mesh.indices().is_empty(),
            "Mesh must not have empty indices"
        );

        debug_assert!(
            mesh.indices().len().is_multiple_of(3),
            "Mesh indices length must be a multiple of 3"
        );

        let (layer, transformation) = self.layers.current_mut();
        layer.draw_mesh(mesh, transformation);
    }

    fn draw_mesh_cache(&mut self, cache: mesh::Cache) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_mesh_cache(cache, transformation);
    }
}

#[cfg(feature = "geometry")]
impl graphics::geometry::Renderer for Renderer {
    type Geometry = Geometry;
    type Frame = geometry::Frame;

    fn new_frame(&self, bounds: Rectangle) -> Self::Frame {
        geometry::Frame::new(bounds)
    }

    fn draw_geometry(&mut self, geometry: Self::Geometry) {
        let (layer, transformation) = self.layers.current_mut();

        match geometry {
            Geometry::Live {
                meshes,
                images,
                text,
            } => {
                layer.draw_mesh_group(meshes, transformation);

                for image in images {
                    layer.draw_image(image, transformation);
                }

                layer.draw_text_group(text, transformation);
            }
            Geometry::Cached(cache) => {
                if let Some(meshes) = cache.meshes {
                    layer.draw_mesh_cache(meshes, transformation);
                }

                if let Some(images) = cache.images {
                    for image in images.iter().cloned() {
                        layer.draw_image(image, transformation);
                    }
                }

                if let Some(text) = cache.text {
                    layer.draw_text_cache(text, transformation);
                }
            }
        }
    }
}

impl primitive::Renderer for Renderer {
    fn draw_primitive(&mut self, bounds: Rectangle, primitive: impl Primitive) {
        self.groups.fill_picture();
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_primitive(bounds, primitive, transformation);
    }
}

impl graphics::compositor::Default for crate::Renderer {
    type Compositor = window::Compositor;
}

impl renderer::Headless for Renderer {
    async fn new(
        default_font: Font,
        default_text_size: Pixels,
        backend: Option<&str>,
    ) -> Option<Self> {
        if backend.is_some_and(|backend| backend != "wgpu") {
            return None;
        }

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY),
            flags: wgpu::InstanceFlags::empty(),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
                apply_limit_buckets: false,
            })
            .await
            .ok()?;

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("iced_wgpu [headless]"),
                required_features: {
                    let mut features = wgpu::Features::empty();
                    if adapter
                        .features()
                        .contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM)
                    {
                        features |= wgpu::Features::TEXTURE_FORMAT_16BIT_NORM;
                    }
                    features | profile::features(&adapter)
                },
                required_limits: wgpu::Limits {
                    max_bind_groups: window::compositor::bind_groups(&adapter.limits()),
                    ..wgpu::Limits::default()
                },
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                trace: wgpu::Trace::Off,
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                default_queue: wgpu::QueueDescriptor::default(),
            })
            .await
            .ok()?;

        let engine = Engine::new(
            &adapter,
            device,
            queue,
            if graphics::color::GAMMA_CORRECTION {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            Some(graphics::Antialiasing::MSAAx4),
            Shell::headless(),
        );
        engine.health().panic_on_errors();

        Some(Self::new(engine, default_font, default_text_size))
    }

    fn name(&self) -> String {
        "wgpu".to_owned()
    }

    fn screenshot(
        &mut self,
        size: Size<u32>,
        scale_factor: f32,
        background_color: Color,
    ) -> Vec<u8> {
        // A headless renderer draws frame after frame, as a window does.
        self.screenshot_kept(
            &Viewport::with_physical_size(size, scale_factor),
            background_color,
        )
    }

    fn render(&mut self, size: Size<u32>, scale_factor: f32, background_color: Color) {
        self.render_offscreen(
            &Viewport::with_physical_size(size, scale_factor),
            background_color,
        );
    }

    fn submit(&mut self, size: Size<u32>, scale_factor: f32, background_color: Color) {
        self.submit_offscreen(
            &Viewport::with_physical_size(size, scale_factor),
            background_color,
        );
    }

    fn finish(&mut self) {
        self.finish_offscreen();
    }
}

/// The average of the colors of a gradient's stops.
fn average(gradient: &core::Gradient) -> Color {
    let stops = match gradient {
        core::Gradient::Linear(linear) => &linear.stops,
        core::Gradient::Radial(radial) => &radial.stops,
        core::Gradient::Conic(conic) => &conic.stops,
    };
    let (sum, count) = stops
        .iter()
        .flatten()
        .fold(([0.0; 4], 0.0), |(sum, count), stop| {
            let [r, g, b, a] = stop.color.into_linear();
            (
                [sum[0] + r, sum[1] + g, sum[2] + b, sum[3] + a],
                count + 1.0,
            )
        });
    if count == 0.0 {
        return Color::TRANSPARENT;
    }
    let [r, g, b, a] = sum.map(|part| part / count);
    Color::from_linear_rgba(r, g, b, a)
}

#[cfg(test)]
mod stacked_blur_tests {
    use super::{content_for_blur_region, mark_post_blur_layers};
    use crate::{
        blur::{BackdropBlur, BlurRegion, PostBlurContent},
        core::Rectangle,
    };

    fn content(start_layer: usize, end_layer: Option<usize>) -> PostBlurContent {
        PostBlurContent {
            bounds: Rectangle::default(),
            start_layer,
            end_layer,
        }
    }

    #[test]
    fn a_blur_region_selects_its_smallest_matching_content_range() {
        let region = BlurRegion {
            blur: BackdropBlur::new(Rectangle::default(), 20.0),
            layer_index: 3,
        };
        let content = [content(3, Some(10)), content(3, Some(7)), content(8, None)];

        let selected = content_for_blur_region(&region, &content, 12).unwrap();

        assert_eq!(selected.start_layer, 3);
        assert_eq!(selected.end_layer, Some(7));
    }

    #[test]
    fn rendered_post_blur_layers_are_marked_without_exceeding_the_frame() {
        let mut rendered = vec![false; 6];

        mark_post_blur_layers(&content(2, None), 8, &mut rendered);
        mark_post_blur_layers(&content(9, Some(12)), 8, &mut rendered);

        assert_eq!(rendered, [false, false, true, true, true, true]);
    }
}
