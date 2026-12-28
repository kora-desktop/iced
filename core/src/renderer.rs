//! Write your own renderer.
mod blend;
mod filter;
mod group;
#[cfg(debug_assertions)]
mod null;
mod panel;

pub use blend::Blend;
pub use filter::Filter;
pub use group::{Group, Tile};
pub use panel::{Line, LineStyle, Panel, Side, Style as SideStyle};

use crate::image;
use crate::input_method;
use crate::{
    Background, Border, Color, Font, Outline, Pixels, Rectangle, Shadow, Size, Transformation,
    Vector,
};

/// Whether anti-aliasing should be avoided by snapping primitive coordinates to the
/// pixel grid.
pub const CRISP: bool = cfg!(feature = "crisp");

/// A backdrop filter and its software-rendering policy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackdropFilter {
    /// The region to filter, in logical coordinates.
    pub bounds: Rectangle,
    /// Gaussian standard deviation in logical pixels.
    pub radius: f32,
    /// Top-left, top-right, bottom-right, and bottom-left corner radii.
    pub border_radius: [f32; 4],
    /// The edge encoding used by directional backdrop fades.
    pub fade_direction: u8,
    /// Where the filter starts fading, as a fraction of the region.
    pub fade_start: f32,
    /// Where the filter finishes fading.
    pub fade_end: f32,
    /// CSS saturation; one leaves colors unchanged.
    pub saturation: f32,
    /// Whether a software renderer may perform this filter.
    pub software: bool,
    /// Whether the region's edges land on whole device pixels, as a snapped [`Quad`]'s do.
    pub snap: bool,
}

/// A component that can be used by widgets to draw themselves on a screen.
pub trait Renderer {
    /// Starts recording a new layer.
    fn start_layer(&mut self, bounds: Rectangle);

    /// Ends recording a new layer.
    ///
    /// The new layer will clip its contents to the provided `bounds`.
    fn end_layer(&mut self);

    /// Draws the primitives recorded in the given closure in a new layer.
    ///
    /// The layer will clip its contents to the provided `bounds`.
    fn with_layer(&mut self, bounds: Rectangle, f: impl FnOnce(&mut Self)) {
        self.start_layer(bounds);
        f(self);
        self.end_layer();
    }

    /// Starts recording a new layer clipped to a *rounded* rectangle.
    ///
    /// The layer clips its contents to `bounds`, with the corners rounded by
    /// `radius` (top-left, top-right, bottom-right, bottom-left). Renderers that do
    /// not support rounded clipping fall back to the rectangular [`Self::start_layer`].
    fn start_layer_rounded(&mut self, bounds: Rectangle, _radius: crate::border::Radius) {
        self.start_layer(bounds);
    }

    /// Draws the primitives recorded in the given closure in a new rounded-clip layer.
    ///
    /// The layer clips its contents to `bounds` with corners rounded by `radius`.
    fn with_layer_rounded(
        &mut self,
        bounds: Rectangle,
        radius: crate::border::Radius,
        f: impl FnOnce(&mut Self),
    ) {
        self.start_layer_rounded(bounds, radius);
        f(self);
        self.end_layer();
    }

    /// Cuts what is drawn from now on, until [`Self::release_layer`], to the current layer and
    /// its rounded corners, in layers of its own too. A layer is otherwise cut only by its own
    /// bounds.
    fn hold_layer(&mut self) {}

    /// Ends what [`Self::hold_layer`] started.
    fn release_layer(&mut self) {}

    /// Like [`Self::with_layer_rounded`], for content that starts layers of its own, such as a
    /// list or a blur: `bounds` and its corners cut those too.
    fn with_held_layer_rounded(
        &mut self,
        bounds: Rectangle,
        radius: crate::border::Radius,
        f: impl FnOnce(&mut Self),
    ) {
        self.with_layer_rounded(bounds, radius, |renderer| {
            renderer.hold_layer();
            f(renderer);
            renderer.release_layer();
        });
    }

    /// Starts recording with a new [`Transformation`].
    fn start_transformation(&mut self, transformation: Transformation);

    /// Ends recording a new layer.
    ///
    /// The new layer will clip its contents to the provided `bounds`.
    fn end_transformation(&mut self);

    /// Applies a [`Transformation`] to the primitives recorded in the given closure.
    fn with_transformation(&mut self, transformation: Transformation, f: impl FnOnce(&mut Self)) {
        self.start_transformation(transformation);
        f(self);
        self.end_transformation();
    }

    /// Applies a translation to the primitives recorded in the given closure.
    fn with_translation(&mut self, translation: Vector, f: impl FnOnce(&mut Self)) {
        self.with_transformation(Transformation::translate(translation.x, translation.y), f);
    }

    /// Records where the focused input is drawn, in the lengths of the current
    /// [`Transformation`]: the input method is told the place on the screen.
    fn place_input(&mut self, _place: input_method::Place) {}

    /// Where the focused input of this frame is on the screen, if one is drawn.
    fn input_place(&self) -> Option<input_method::Place> {
        None
    }

    /// The boxes painted over the focused input since it was placed, on the screen.
    fn painted_over_input(&self) -> &[Rectangle] {
        &[]
    }

    /// Starts recording a new opacity group.
    ///
    /// All primitives drawn until [`end_opacity`](Self::end_opacity) is called
    /// will be rendered to an offscreen texture and then composited with the
    /// given opacity value.
    ///
    /// Opacity values should be in the range `0.0` (fully transparent) to `1.0` (fully opaque).
    fn start_opacity(&mut self, _bounds: Rectangle, _opacity: f32) {}

    /// Ends recording the current opacity group.
    ///
    /// The contents will be composited with the opacity specified in [`start_opacity`](Self::start_opacity).
    fn end_opacity(&mut self) {}

    /// Draws the primitives recorded in the given closure with the specified opacity.
    ///
    /// The primitives will be rendered to an offscreen texture and then composited
    /// with the given opacity value.
    fn with_opacity(&mut self, bounds: Rectangle, opacity: f32, f: impl FnOnce(&mut Self)) {
        self.start_opacity(bounds, opacity);
        f(self);
        self.end_opacity();
    }

    /// Starts recording a group: everything drawn until
    /// [`end_group`](Self::end_group) is transformed, faded, filtered and blended
    /// as if it were one picture.
    ///
    /// `bounds` is where the group draws, before its transform and with any
    /// overflow; what it draws outside is cut. The layers of the group are
    /// clipped where they are drawn, and the group by the layer it starts in.
    ///
    /// The group is drawn offscreen, at the size of the part that shows, unless
    /// it only moves or scales evenly. Nested groups share a limited amount of
    /// memory: past it, a group is drawn without the rest of its effects.
    ///
    /// [`draw_backdrop_blur`](Self::draw_backdrop_blur) and
    /// [`draw_backdrop_filter`](Self::draw_backdrop_filter) inside a group
    /// draw nothing. [`draw_backdrop_filters`](Self::draw_backdrop_filters)
    /// sees through the group to what is below it, up to the first
    /// [`Group::backdrop_root`] around it.
    ///
    /// Needs the `css` feature.
    #[cfg(feature = "css")]
    fn start_group(&mut self, _bounds: Rectangle, _group: &Group) {}

    /// Ends recording the current group.
    #[cfg(feature = "css")]
    fn end_group(&mut self) {}

    /// Draws the primitives recorded in the given closure as a group.
    ///
    /// See [`start_group`](Self::start_group).
    #[cfg(feature = "css")]
    fn with_group(&mut self, bounds: Rectangle, group: &Group, f: impl FnOnce(&mut Self)) {
        self.start_group(bounds, group);
        f(self);
        self.end_group();
    }

    /// Starts drawing quads as a browser draws a CSS box, until
    /// [`end_css`](Self::end_css): a bordered corner at a whole pixel of
    /// radius, and the background short of an opaque border's outer edge.
    /// Every other quad is drawn as before.
    ///
    /// Needs the `css` feature.
    #[cfg(feature = "css")]
    fn start_css(&mut self) {}

    /// Ends drawing quads as CSS boxes.
    #[cfg(feature = "css")]
    fn end_css(&mut self) {}

    /// Draws the quads of the given closure as CSS boxes.
    ///
    /// See [`start_css`](Self::start_css).
    #[cfg(feature = "css")]
    fn with_css(&mut self, f: impl FnOnce(&mut Self)) {
        self.start_css();
        f(self);
        self.end_css();
    }

    /// Draws `content`, kept only as far as what `mask` draws is opaque: a CSS
    /// `mask` or `clip-path` of any shape.
    ///
    /// `bounds` is where both draw.
    #[cfg(feature = "css")]
    fn with_mask(
        &mut self,
        bounds: Rectangle,
        content: impl FnOnce(&mut Self),
        mask: impl FnOnce(&mut Self),
    ) {
        let isolated = Group {
            isolated: true,
            ..Group::default()
        };
        self.with_group(bounds, &isolated, |renderer| {
            content(renderer);
            renderer.with_group(bounds, &Blend::Mask.into(), mask);
        });
    }

    /// Starts recording a stretch: Android 12's overscroll effect.
    ///
    /// All primitives drawn until [`end_stretch`](Self::end_stretch) is called
    /// are rendered to an offscreen texture, then composited distorted within
    /// `bounds`: the content nearest the pulled edge stretches most, and that
    /// edge stays in place.
    ///
    /// `intensity` is the stretch on each axis, as Android's
    /// `RenderNode.stretch` takes it: positive stretches from the left or top
    /// edge, negative from the right or bottom edge, and zero leaves the axis
    /// alone. Renderers that cannot draw offscreen draw the content unchanged.
    fn start_stretch(&mut self, _bounds: Rectangle, _intensity: Vector) {}

    /// Ends recording the current stretch.
    fn end_stretch(&mut self) {}

    /// Draws the primitives recorded in the given closure stretched.
    ///
    /// See [`start_stretch`](Self::start_stretch).
    fn with_stretch(&mut self, bounds: Rectangle, intensity: Vector, f: impl FnOnce(&mut Self)) {
        self.start_stretch(bounds, intensity);
        f(self);
        self.end_stretch();
    }

    /// Starts recording a gradient fade effect.
    ///
    /// All primitives drawn until [`end_gradient_fade`](Self::end_gradient_fade) is called
    /// will be rendered to an offscreen texture and then composited with a gradient
    /// alpha mask for fade effects.
    ///
    /// # Arguments
    /// * `bounds` - The area where the gradient fade applies
    /// * `direction` - The direction of the fade (0=TopToBottom, 1=BottomToTop, 2=LeftToRight, 3=RightToLeft)
    /// * `fade_start` - Where the fade begins (0.0 to 1.0, relative to bounds)
    /// * `fade_end` - Where the fade ends (0.0 to 1.0, relative to bounds)
    /// * `overflow_margin` - Extra margin around bounds for rendering overflow (e.g. shadows)
    fn start_gradient_fade(
        &mut self,
        _bounds: Rectangle,
        _direction: u8,
        _fade_start: f32,
        _fade_end: f32,
        _overflow_margin: f32,
    ) {
    }

    /// Ends recording the current gradient fade effect.
    ///
    /// The contents will be composited with the gradient alpha mask specified in
    /// [`start_gradient_fade`](Self::start_gradient_fade).
    fn end_gradient_fade(&mut self) {}

    /// Draws the primitives recorded in the given closure with a gradient fade effect.
    ///
    /// The primitives will be rendered to an offscreen texture and then composited
    /// with a gradient alpha mask.
    fn with_gradient_fade(
        &mut self,
        bounds: Rectangle,
        direction: u8,
        fade_start: f32,
        fade_end: f32,
        overflow_margin: f32,
        f: impl FnOnce(&mut Self),
    ) {
        self.start_gradient_fade(bounds, direction, fade_start, fade_end, overflow_margin);
        f(self);
        self.end_gradient_fade();
    }

    /// Draws a backdrop blur effect at the given bounds.
    ///
    /// This blurs all content that was drawn BEFORE this call within the specified bounds.
    /// Content drawn after this call will appear on top of the blurred area.
    ///
    /// # Arguments
    /// * `bounds` - The area where the blur effect applies
    /// * `radius` - The blur radius in logical pixels
    /// * `border_radius` - Border radius [top_left, top_right, bottom_right, bottom_left] in logical pixels
    /// * `fade_start` - Fraction (0.0–1.0) of the bounds height above which the effect is at full strength
    /// * `saturation` - CSS `saturate()` amount applied to the blurred backdrop (1.0 = unchanged)
    fn draw_backdrop_blur(
        &mut self,
        _bounds: Rectangle,
        _radius: f32,
        _border_radius: [f32; 4],
        _fade_start: f32,
        _saturation: f32,
    ) {
    }

    /// Draws a backdrop blur with a directional gradient fade.
    ///
    /// Direction and stop semantics match [`with_gradient_fade`](Self::with_gradient_fade).
    /// Renderers that do not implement directional backdrop fades fall back to
    /// the original bottom-edge fade when possible, or an unfaded blur.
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
        let compatible_fade_start = if fade_direction == 0 && fade_end >= 1.0 {
            fade_start
        } else {
            1.0
        };

        self.draw_backdrop_blur(
            bounds,
            radius,
            border_radius,
            compatible_fade_start,
            saturation,
        );
    }

    /// Draws a backdrop filter, optionally allowing the software rendering cost.
    fn draw_backdrop_filter(&mut self, filter: BackdropFilter) {
        self.draw_backdrop_blur_with_fade(
            filter.bounds,
            filter.radius,
            filter.border_radius,
            filter.fade_direction,
            filter.fade_start,
            filter.fade_end,
            filter.saturation,
        );
    }

    /// Draws what is behind `bounds` through `filters`, in order, as CSS `backdrop-filter`
    /// does, cut to the rounded rectangle of `border_radius`.
    ///
    /// It is drawn in its turn: it filters all that was drawn before it, what is drawn
    /// after it goes on top, and the layers and groups it is in cut and move it as they
    /// do anything else.
    ///
    /// Renderers that cannot run every filter draw its first blur and its saturation.
    fn draw_backdrop_filters(
        &mut self,
        bounds: Rectangle,
        border_radius: [f32; 4],
        filters: &[Filter],
    ) {
        let radius = filters
            .iter()
            .find_map(|filter| match filter {
                Filter::Blur(radius) => Some(*radius),
                _ => None,
            })
            .unwrap_or(0.0);
        let saturation = filters
            .iter()
            .filter_map(|filter| match filter {
                Filter::Saturate(amount) => Some(amount.max(0.0)),
                _ => None,
            })
            .product();
        self.draw_backdrop_filter(BackdropFilter {
            bounds,
            radius,
            border_radius,
            fade_direction: 0,
            fade_start: 1.0,
            fade_end: 1.0,
            saturation,
            software: true,
            snap: true,
        });
    }

    /// Begins recording content that should be rendered AFTER backdrop blur effects.
    ///
    /// Content drawn between `start_post_blur_layer` and `end_post_blur_layer` will be
    /// rendered after all blur effects are applied, ensuring it appears on top of blurred areas.
    fn start_post_blur_layer(&mut self, _bounds: Rectangle) {}

    /// Ends recording post-blur content.
    fn end_post_blur_layer(&mut self) {}

    /// Whether anything drawn so far is being held back to be composited after
    /// the backdrop blur.
    ///
    /// Post-blur content is skipped by the normal pass and drawn at the end, so
    /// it lands on top of everything — including anything drawn into an
    /// ordinary layer afterwards. Something that has to be above *all* of it,
    /// like an overlay, has to join that final pass rather than trust its
    /// layer's position. This says whether there is anything to join: a
    /// backdrop blur is expensive, and an interface that is not using one
    /// should not start paying for it the moment a tooltip appears.
    fn has_post_blur_content(&self) -> bool {
        false
    }

    /// Helper to draw content that appears on top of backdrop blur.
    ///
    /// This is a convenience wrapper around `start_post_blur_layer` and `end_post_blur_layer`.
    fn with_post_blur_layer(&mut self, bounds: Rectangle, f: impl FnOnce(&mut Self)) {
        self.start_post_blur_layer(bounds);
        f(self);
        self.end_post_blur_layer();
    }

    /// Starts recording a cached scale region.
    ///
    /// All primitives drawn until [`end_cached_scale`](Self::end_cached_scale) is called
    /// will be rendered to an offscreen texture at `render_scale` resolution, then
    /// composited as a GPU-scaled quad at `display_scale`. This avoids re-rasterizing
    /// SVGs, text, and other primitives during scale animations.
    ///
    /// # Arguments
    /// * `bounds` - The logical bounds of the content being scaled
    /// * `render_scale` - The scale at which to rasterize content in the offscreen texture
    /// * `display_scale` - The scale at which to composite the quad on screen
    fn start_cached_scale(&mut self, bounds: Rectangle, render_scale: f32, display_scale: f32) {
        self.start_cached_scale_blurred(bounds, render_scale, display_scale, 0.0);
    }

    /// Starts a cached scale region that also blurs its own content.
    ///
    /// `blur_radius` is a CSS `filter: blur()` in logical pixels — it softens
    /// the recorded content itself, and is a different effect from
    /// [`draw_backdrop_blur`](Self::draw_backdrop_blur), which softens whatever
    /// is drawn *behind* a region. A radius of `0.0` is exactly
    /// [`start_cached_scale`](Self::start_cached_scale).
    ///
    /// Renderers that cannot blur content ignore the radius and still scale, so
    /// a caller always gets the rest of the effect.
    fn start_cached_scale_blurred(
        &mut self,
        _bounds: Rectangle,
        _render_scale: f32,
        _display_scale: f32,
        _blur_radius: f32,
    ) {
    }

    /// Ends recording the current cached scale region.
    fn end_cached_scale(&mut self) {}

    /// Draws the primitives recorded in the given closure with GPU-cached scaling.
    ///
    /// Content is rendered to an offscreen texture at `render_scale` resolution,
    /// then composited as a scaled quad at `display_scale`. Set `render_scale` to
    /// `max(start_scale, target_scale)` so the GPU only ever downscales from a
    /// higher-resolution texture, preserving quality during animation.
    fn with_cached_scale(
        &mut self,
        bounds: Rectangle,
        render_scale: f32,
        display_scale: f32,
        f: impl FnOnce(&mut Self),
    ) {
        self.start_cached_scale(bounds, render_scale, display_scale);
        f(self);
        self.end_cached_scale();
    }

    /// Draws the primitives recorded in the given closure with GPU-cached
    /// scaling and a content blur.
    ///
    /// See [`start_cached_scale_blurred`](Self::start_cached_scale_blurred) for
    /// what `blur_radius` means and how it differs from a backdrop blur.
    fn with_cached_scale_blurred(
        &mut self,
        bounds: Rectangle,
        render_scale: f32,
        display_scale: f32,
        blur_radius: f32,
        f: impl FnOnce(&mut Self),
    ) {
        self.start_cached_scale_blurred(bounds, render_scale, display_scale, blur_radius);
        f(self);
        self.end_cached_scale();
    }

    /// Starts recording a cached draw region.
    ///
    /// All primitives drawn until [`end_cached_draw`](Self::end_cached_draw) is called
    /// are drawn as usual AND captured under `key`. [`draw_cached`](Self::draw_cached)
    /// then draws the capture again, moved, scaled, clipped or faded, without running
    /// the draw calls.
    ///
    /// This is for content that moves or fades as one: draw it like this in the frame the
    /// motion starts, and with [`draw_cached`](Self::draw_cached) in the frames after.
    ///
    /// The capture is the whole of `bounds`, even where the current layer or the window
    /// cuts it, so a page can be captured while it is still outside the window. It is at
    /// least as sharp as `bounds` drawn unscaled, unless they are larger than the window and
    /// shrunk to fit it. What reaches outside `bounds`, such as a shadow, is not captured:
    /// widen `bounds` to hold it, or draw it on its own.
    ///
    /// A backdrop blur reads what is under the content, which a capture does not hold. So
    /// content with one is drawn live for as long as it moves, and is not
    /// [cached](Self::is_cached).
    ///
    /// # Arguments
    /// * `key` - Stable identifier for this cached surface (unique per widget instance)
    /// * `bounds` - The logical bounds of the content being cached
    fn start_cached_draw(&mut self, _key: u64, _bounds: Rectangle) {}

    /// Ends recording the current cached draw region.
    ///
    /// Returns `false` when the content is not on the frame: the frame does not show it whole
    /// and unscaled, so it was only captured. Draw it once more between
    /// [`start_cached_draw`](Self::start_cached_draw) and this, which then returns `true`.
    fn end_cached_draw(&mut self) -> bool {
        true
    }

    /// Draws content while caching it for later replay.
    ///
    /// Convenience wrapper around [`start_cached_draw`](Self::start_cached_draw)
    /// and [`end_cached_draw`](Self::end_cached_draw), which calls `f` again if needed.
    fn with_cached_draw(&mut self, key: u64, bounds: Rectangle, f: impl Fn(&mut Self)) {
        self.start_cached_draw(key, bounds);
        f(self);
        if !self.end_cached_draw() {
            self.start_cached_draw(key, bounds);
            f(self);
            let _ = self.end_cached_draw();
        }
    }

    /// Whether [`draw_cached`](Self::draw_cached) draws the content of `key` as it was.
    ///
    /// When this is `false`, draw the content with
    /// [`with_cached_draw`](Self::with_cached_draw). It always is for a renderer that
    /// cannot capture, and stays so for content with a backdrop blur while it moves, so the
    /// content does not switch between live and captured on the way. It is `false` too once an
    /// image that a capture was drawn without or a font has arrived, and while there is no
    /// memory for the capture. A capture that a frame neither draws, takes again nor
    /// [keeps](Self::keep_cached) may be freed.
    fn is_cached(&self, _key: u64) -> bool {
        false
    }

    /// Keeps the capture of `key` for another frame without drawing it.
    ///
    /// A capture is freed after a frame that has no use for it. Call this in each frame that
    /// draws its content plainly and may still need the capture later, such as a page at
    /// rest that was captured ahead of the transition it leaves with.
    ///
    /// Returns `false` when there is no capture to keep, or an image it lacks or a font has
    /// arrived since. Draw the content with [`with_cached_draw`](Self::with_cached_draw) then.
    fn keep_cached(&mut self, _key: u64) -> bool {
        false
    }

    /// Draws the content captured under `key` as one picture.
    ///
    /// The captured bounds land on `bounds`, under the current transformation and cut by
    /// the current layer, rounded corners included. So this moves a captured page:
    ///
    /// ```ignore
    /// renderer.with_translation(offset, |renderer| {
    ///     renderer.draw_cached(key, bounds, 1.0);
    /// });
    /// ```
    ///
    /// Draws nothing if `key` was never captured. If it was, but
    /// [`is_cached`](Self::is_cached) is `false`, the picture lacks a backdrop blur or an
    /// image: use it only for content that is gone and cannot be drawn any more.
    ///
    /// # Arguments
    /// * `key` - The identifier used in the corresponding `start_cached_draw` call
    /// * `bounds` - The logical bounds the captured bounds land on
    /// * `opacity` - Opacity for compositing (0.0 to 1.0)
    fn draw_cached(&mut self, _key: u64, _bounds: Rectangle, _opacity: f32) {}

    /// Fills a [`Quad`] with the provided [`Background`].
    fn fill_quad(&mut self, quad: Quad, background: impl Into<Background>);

    /// Fills a [`Panel`].
    ///
    /// A renderer that cannot draws a [`Quad`] with the border of its top side.
    ///
    /// Needs the `css` feature.
    #[cfg(feature = "css")]
    fn fill_panel(&mut self, panel: Panel) {
        let side = panel.sides[0];
        self.fill_quad(
            Quad {
                bounds: panel.bounds,
                border: Border {
                    color: side.color,
                    width: side.width,
                    radius: panel.radii[0].width.into(),
                    ..Border::default()
                },
                ..Quad::default()
            },
            panel.color,
        );
    }

    /// Draws a focus outline ring around the given bounds.
    ///
    /// The outline is rendered as a border-only quad that extends outside the
    /// widget bounds. The [`Outline::gap`] controls the space between the
    /// widget edge and the inner edge of the outline ring.
    ///
    /// Use this for keyboard-focus indicators on text inputs, editors, or any
    /// focusable widget.
    fn draw_outline(&mut self, bounds: Rectangle, outline: Outline) {
        let offset = outline.gap + outline.border.width;
        self.fill_quad(
            Quad {
                bounds: Rectangle {
                    x: bounds.x - offset,
                    y: bounds.y - offset,
                    width: bounds.width + offset * 2.0,
                    height: bounds.height + offset * 2.0,
                },
                border: outline.border,
                ..Quad::default()
            },
            Color::TRANSPARENT,
        );
    }

    /// Creates an [`image::Allocation`] for the given [`image::Handle`] and calls the given callback with it.
    fn allocate_image(
        &mut self,
        handle: &image::Handle,
        callback: impl FnOnce(Result<image::Allocation, image::Error>) + Send + 'static,
    );

    /// Provides hints to the [`Renderer`] about the rendering target.
    ///
    /// This may be used internally by the [`Renderer`] to perform optimizations
    /// and/or improve rendering quality.
    ///
    /// For instance, providing a `scale_factor` may be used by some renderers to
    /// perform metrics hinting internally in physical coordinates while keeping
    /// layout coordinates logical and, therefore, maintain linearity.
    fn hint(&mut self, scale_factor: f32);

    /// Returns the last scale factor provided as a [`hint`](Self::hint).
    fn scale_factor(&self) -> Option<f32>;

    /// Resets the [`Renderer`] to start drawing in the `new_bounds` from scratch.
    fn reset(&mut self, new_bounds: Rectangle);

    /// Polls any concurrent computations that may be pending in the [`Renderer`].
    ///
    /// By default, it does nothing.
    fn tick(&mut self) {}

    /// Labels the layers started until [`pop_label`](Self::pop_label) with `label`, so a
    /// profiler can say what they cost. Use [`profile::draw`](crate::profile::draw).
    ///
    /// By default, it does nothing.
    fn push_label(&mut self, _label: crate::profile::Label) {}

    /// Ends the label of the last [`push_label`](Self::push_label).
    ///
    /// By default, it does nothing.
    fn pop_label(&mut self) {}
}

/// A polygon with four sides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quad {
    /// The bounds of the [`Quad`].
    pub bounds: Rectangle,

    /// The [`Border`] of the [`Quad`]. The border is drawn on the inside of the [`Quad`].
    pub border: Border,

    /// The [`Shadow`] of the [`Quad`].
    pub shadow: Shadow,

    /// Whether the [`Quad`] should be snapped to the pixel grid.
    pub snap: bool,

    /// Whether only the border should be rendered (clip the interior).
    /// When true, the background fills only the border region, not the interior.
    /// This is useful for gradient borders where you want the gradient to appear
    /// only in the border area.
    pub border_only: bool,
}

impl Default for Quad {
    fn default() -> Self {
        Self {
            bounds: Rectangle::with_size(Size::ZERO),
            border: Border::default(),
            shadow: Shadow::default(),
            snap: CRISP,
            border_only: false,
        }
    }
}

/// The styling attributes of a [`Renderer`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    /// The text color
    pub text_color: Color,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            text_color: Color::BLACK,
        }
    }
}

/// A headless renderer is a renderer that can render offscreen without
/// a window nor a compositor.
pub trait Headless {
    /// Creates a new [`Headless`] renderer;
    fn new(
        default_font: Font,
        default_text_size: Pixels,
        backend: Option<&str>,
    ) -> impl Future<Output = Option<Self>>
    where
        Self: Sized;

    /// Returns the unique name of the renderer.
    ///
    /// This name may be used by testing libraries to uniquely identify
    /// snapshots.
    fn name(&self) -> String;

    /// Draws offscreen into a screenshot, returning a collection of
    /// bytes representing the rendered pixels in RGBA order.
    fn screenshot(
        &mut self,
        size: Size<u32>,
        scale_factor: f32,
        background_color: Color,
    ) -> Vec<u8>;

    /// Draws offscreen as [`screenshot`](Self::screenshot) does and waits for it to finish,
    /// without reading the pixels back: what drawing a frame costs.
    fn render(&mut self, size: Size<u32>, scale_factor: f32, background_color: Color) {
        let _ = self.screenshot(size, scale_factor, background_color);
    }

    /// Draws offscreen as [`render`](Self::render) does, but returns once the frame is handed
    /// to the GPU, where a window would present it. [`finish`](Self::finish) waits for it.
    fn submit(&mut self, size: Size<u32>, scale_factor: f32, background_color: Color) {
        self.render(size, scale_factor, background_color);
    }

    /// Waits until the GPU has drawn the frames [`submit`](Self::submit) handed it.
    fn finish(&mut self) {}
}
