#![allow(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]
pub mod window;

mod backdrop;
mod blend;
mod cached;
mod clip;
mod curve;
mod engine;
mod filter;
mod gradient;
mod group;
mod layer;
mod panel;
mod primitive;
mod settings;
mod shadow;
mod text;
#[cfg(feature = "css")]
mod warp;
#[cfg(not(feature = "css"))]
#[path = "warp_off.rs"]
mod warp;

#[cfg(feature = "image")]
mod raster;

#[cfg(feature = "svg")]
mod vector;

#[cfg(feature = "geometry")]
pub mod geometry;
mod glass;

use iced_debug as debug;
pub use iced_graphics as graphics;
pub use iced_graphics::core;

pub use layer::Layer;
pub use primitive::Primitive;
pub use settings::Settings;

#[cfg(feature = "geometry")]
pub use geometry::Geometry;

use crate::clip::Clip;
use crate::core::renderer;
use crate::core::{
    Background, Color, Font, Pixels, Point, Rectangle, Size, Transformation, Vector,
};
use crate::engine::Engine;
use crate::graphics::Viewport;
use crate::graphics::cached::Take;
use crate::graphics::compositor;
use crate::graphics::text::{Editor, Paragraph};

/// A [`tiny-skia`] graphics renderer for [`iced`].
///
/// [`tiny-skia`]: https://github.com/RazrFalcon/tiny-skia
/// [`iced`]: https://github.com/iced-rs/iced
#[derive(Debug)]
pub struct Renderer {
    default_font: Font,
    default_text_size: Pixels,
    layers: layer::Stack,
    engine: Engine, // TODO: Shared engine
    groups: graphics::opacity::Groups,
    /// Offscreen canvases for composited groups, one per nesting depth.
    canvases: group::Canvases,
    pending_backdrop: bool,
    backdrop_layers: Vec<bool>,
    /// The scale factor last hinted, so text lays out for the pixels it lands on.
    scale_factor: Option<f32>,
    /// How many CSS scopes the quads drawn now are in.
    #[cfg(feature = "css")]
    css: core::css::Only<usize>,
    /// Lays out only: images are not decoded to measure them.
    layout_only: bool,
    /// Content captured to be drawn again moved.
    cached: cached::Store,
    /// The last screenshot's pixels and layers, so the next redraws only what changed.
    shot: Option<window::compositor::Shot>,
}

impl Renderer {
    /// Where a picture is drawn: one in a CSS box lands on whole pixels, as the box does,
    /// so that a clip along its edge hides all it should.
    #[cfg(any(feature = "image", feature = "svg"))]
    fn picture_bounds(&self, bounds: Rectangle) -> Rectangle {
        #[cfg(feature = "css")]
        if self.css.get().is_some_and(|depth| *depth > 0) && !self.groups.in_turned_picture() {
            return self
                .layers
                .picture_on_whole_pixels(bounds, self.scale_factor.unwrap_or(1.0));
        }
        bounds
    }

    pub fn new(default_font: Font, default_text_size: Pixels) -> Self {
        Self {
            default_font,
            default_text_size,
            layers: layer::Stack::new(),
            engine: Engine::new(),
            groups: graphics::opacity::Groups::new(),
            canvases: group::Canvases::default(),
            pending_backdrop: false,
            backdrop_layers: Vec::new(),
            scale_factor: None,
            #[cfg(feature = "css")]
            css: core::css::Only::default(),
            layout_only: false,
            cached: cached::Store::default(),
            shot: None,
        }
    }

    /// A renderer that lays out but does not draw. Raster images measure as not loaded yet,
    /// as a renderer that decodes them in the background reports them, so laying out never
    /// waits on a decode.
    pub fn for_layout(default_font: Font, default_text_size: Pixels) -> Self {
        Self {
            layout_only: true,
            ..Self::new(default_font, default_text_size)
        }
    }

    /// Scales each primitive of a group that held a backdrop and so could not
    /// be composited.
    fn scale_group(&mut self, scaled: graphics::opacity::Scaled) {
        let layers = self.layers.as_mut_slice();
        let end = scaled.end.min(layers.len());
        let start = scaled.start.min(end);

        for layer in &mut layers[start..end] {
            for (quad, background) in &mut layer.quads {
                let (scaled_background, scaled_quad) =
                    apply_opacity(scaled.opacity, *background, *quad);
                *background = scaled_background;
                *quad = scaled_quad;
            }
            for (_, panel, _) in layer.panels.get_mut().into_iter().flatten() {
                panel.color.a *= scaled.opacity;
                for side in &mut panel.sides {
                    side.color.a *= scaled.opacity;
                }
            }
            for item in &mut layer.text {
                if let layer::Item::Live(text) = item {
                    text.scale_opacity(scaled.opacity);
                }
            }
            for image in &mut layer.images {
                image.scale_opacity(scaled.opacity);
            }
            if let Some((_, opacity)) = &mut layer.backdrop {
                *opacity *= scaled.opacity;
            }
            if let Some(cached) = &mut layer.cached {
                cached.opacity *= scaled.opacity;
            }
        }
    }

    fn split_layer(&mut self) {
        self.layers.split();
    }

    /// Measures where each text draws its glyphs at `scale_factor`.
    pub(crate) fn measure(&mut self, scale_factor: f32) {
        self.layers.flush();
        for layer in self.layers.as_mut_slice() {
            layer.measure(&mut self.engine.text_cache(), scale_factor);
        }
    }

    pub fn layers(&mut self) -> &[Layer] {
        self.layers.flush();
        self.layers.as_slice()
    }

    pub fn draw(
        &mut self,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: &mut tiny_skia::Mask,
        viewport: &Viewport,
        damage: &[Rectangle],
        background_color: Color,
    ) {
        let scale_factor = viewport.scale_factor();
        self.measure(scale_factor);
        let layers = self.layers.as_slice();
        cached::rasterize(&mut self.engine, layers, scale_factor);
        draw_layers(
            &mut self.engine,
            &mut self.canvases,
            layers,
            &self.groups,
            pixels,
            clip_mask,
            scale_factor,
            damage,
            background_color,
        );
        self.engine.trim();
        self.trim_captures();
    }

    /// Frees the captures that the frame, now complete, did not use.
    pub(crate) fn trim_captures(&mut self) {
        self.cached.trim();
    }
}

/// Keeps the picture of a group with each of its layers, so damage tracking sees it change.
#[cfg(feature = "css")]
fn keep_picture(
    layers: &mut [Layer],
    region: graphics::opacity::Region,
    picture: &graphics::group::Picture,
) {
    let end = region.end.min(layers.len());
    for layer in &mut layers[region.start.min(end)..end] {
        if let Some(pictures) = layer.pictures.get_mut() {
            pictures.push(picture.clone());
        }
    }
}

/// The parts to draw for `damage`: glass is drawn again whole when something under it is,
/// since every pixel of it can show that.
fn with_glass(layers: &[Layer], mut damage: Vec<Rectangle>) -> Vec<Rectangle> {
    let glass: Vec<_> = layers.iter().filter_map(Layer::glass_area).collect();
    if glass.is_empty() {
        return damage;
    }
    for part in &mut damage {
        loop {
            let grown = glass
                .iter()
                .filter(|glass| glass.intersects(&part.expand(1.0)))
                .fold(*part, |part, glass| part.union(glass));
            if grown == *part {
                break;
            }
            *part = grown;
        }
    }
    damage
}

/// Draws `layers` onto `pixels`, within `damage`.
#[allow(clippy::too_many_arguments)]
fn draw_layers(
    engine: &mut Engine,
    canvases: &mut group::Canvases,
    layers: &[Layer],
    groups: &graphics::opacity::Groups,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    clip_mask: &mut tiny_skia::Mask,
    scale_factor: f32,
    damage: &[Rectangle],
    background_color: Color,
) {
    let mut held = clip::Held::default();
    let mut clip_mask = Clip::new(clip_mask, &mut held);

    // A partial redraw can sample last frame's foreground through the blur,
    // and a stretch samples its content from elsewhere in its bounds.
    let full = [Rectangle::with_size(Size::new(
        pixels.width() as f32 / scale_factor,
        pixels.height() as f32 / scale_factor,
    ))];
    let damage = if groups.stretches() || layers.iter().any(|layer| layer.backdrop.is_some()) {
        &full[..]
    } else {
        damage
    };
    let walk = graphics::opacity::Walk::new(groups.regions());
    let pictures = groups.pictures();
    // Without `css` no group is drawn directly.
    #[cfg(not(feature = "css"))]
    let direct: Vec<Option<graphics::opacity::Direct>> = Vec::new();
    #[cfg(feature = "css")]
    let direct = {
        // A faded group is composited in memory here, which costs little.
        let found = groups.direct(
            |range, flat| {
                layers[range]
                    .iter()
                    .all(|layer| warp::drawable(layer, flat))
            },
            |_| false,
            |_| true,
            false,
        );
        let mut direct = vec![None; pictures.len()];
        for (region, found) in groups.regions().iter().zip(found) {
            if let Some(picture) = region.picture() {
                direct[picture] = found;
            }
        }
        direct
    };
    let size = Size::new(pixels.width(), pixels.height());

    let whole = Rectangle::with_size(Size::new(size.width as f32, size.height as f32));

    for &damage_bounds in damage {
        // Whole pixels: the background below is cleared without anti-aliasing, so a pixel the
        // damage only partly covers would keep last frame's colour under the new drawing.
        // A sum rounded past the frame's edge would not clip there, as a full redraw does.
        let Some(damage_bounds) =
            engine::whole_pixels(damage_bounds * scale_factor).intersection(&whole)
        else {
            continue;
        };

        let path = tiny_skia::PathBuilder::from_rect(
            tiny_skia::Rect::from_xywh(
                damage_bounds.x,
                damage_bounds.y,
                damage_bounds.width,
                damage_bounds.height,
            )
            .expect("Create damage rectangle"),
        );

        pixels.fill_path(
            &path,
            &tiny_skia::Paint {
                shader: tiny_skia::Shader::SolidColor(engine::into_color(background_color)),
                anti_alias: false,
                blend_mode: tiny_skia::BlendMode::Source,
                ..Default::default()
            },
            tiny_skia::FillRule::default(),
            tiny_skia::Transform::identity(),
            None,
        );

        let mut open: Vec<OpenGroup> = Vec::new();

        for (index, layer) in layers.iter().enumerate() {
            for region in walk.opening(index) {
                let depth = open.len();
                let below = open.last().map_or(damage_bounds, |group| group.damage);
                let shown = open.iter().all(|group| group.area.is_some());

                if let Some(found) = region
                    .picture()
                    .and_then(|picture| direct.get(picture).copied().flatten())
                {
                    // A hidden picture has no warp, which would pass for one with a canvas below.
                    if !shown {
                        open.push(OpenGroup {
                            region: *region,
                            area: None,
                            damage: below,
                            warp: None,
                        });
                        continue;
                    }
                    let picture = &pictures[region.picture().unwrap_or_default()];
                    let outer = open.last().and_then(|group| group.warp.as_ref());
                    let target = open.iter().rposition(|group| group.warp.is_none());
                    let size = match target {
                        Some(target) => {
                            let pixmap = &canvases.get_mut(target).pixmap;
                            (pixmap.width(), pixmap.height())
                        }
                        None => (pixels.width(), pixels.height()),
                    };
                    // Inside another direct picture, the clip is in that
                    // picture's pixels, which its warp starts from laid out.
                    let laid = outer.map_or(Transformation::IDENTITY, warp::Warp::layout);
                    let warp = warp::Warp::new(
                        graphics::group::Homography::new(found.matrix, scale_factor),
                        found.layout,
                        picture.enlarged,
                        picture.clip * laid * scale_factor,
                        picture.clip_radius.map(|radius| {
                            <[f32; 4]>::from(radius * laid.scale_factor() * scale_factor)
                        }),
                        outer,
                        size,
                    );
                    open.push(OpenGroup {
                        region: *region,
                        area: warp
                            .is_some()
                            .then(|| tiny_skia::Rect::from_xywh(0.0, 0.0, 1.0, 1.0))
                            .flatten(),
                        damage: below,
                        warp,
                    });
                    continue;
                }

                let (area, damage) = if let Some(picture) = region.picture() {
                    let picture = &pictures[picture];
                    let size = group::physical_size(picture, scale_factor, size);
                    let shows = shown
                        && (picture.area() * scale_factor)
                            .expand(1.0)
                            .intersection(&below)
                            .is_some();
                    let whole =
                        Rectangle::with_size(Size::new(size.width as f32, size.height as f32));
                    let area = shows
                        .then(|| tiny_skia::Rect::from_xywh(0.0, 0.0, whole.width, whole.height))
                        .flatten();
                    canvases.at_least(depth, size);
                    (area, whole)
                } else {
                    canvases.exactly(depth, size);
                    (
                        group_area(layers, &walk, pictures, region, scale_factor, below, size),
                        below,
                    )
                };

                // Glass draws nothing on a canvas of its own.
                let glass = region
                    .picture()
                    .is_some_and(|at| pictures[at].glass.is_some());
                if let Some(area) = area.filter(|_| !glass) {
                    clear(&mut canvases.get_mut(depth).pixmap.as_mut(), area);
                }
                open.push(OpenGroup {
                    region: *region,
                    area,
                    damage,
                    warp: None,
                });
            }

            match open.last() {
                None => draw_layer(
                    engine,
                    layer,
                    pixels,
                    &mut clip_mask,
                    damage_bounds,
                    whole,
                    scale_factor,
                ),
                Some(group) if group.warp.is_some() => {
                    if open.iter().all(|group| group.area.is_some())
                        && let Some(warp) = &group.warp
                    {
                        match open.iter().rposition(|group| group.warp.is_none()) {
                            Some(target) => warp::draw_layer(
                                engine,
                                layer,
                                &mut canvases.get_mut(target).pixmap.as_mut(),
                                warp,
                                group.damage,
                                scale_factor,
                            ),
                            None => warp::draw_layer(
                                engine,
                                layer,
                                pixels,
                                warp,
                                group.damage,
                                scale_factor,
                            ),
                        }
                    }
                }
                Some(group) => {
                    if open.iter().all(|group| group.area.is_some()) {
                        let canvas = canvases.get_mut(open.len() - 1);
                        // A picture is always drawn whole.
                        let whole = if open.iter().any(|group| group.region.picture().is_some()) {
                            group.damage
                        } else {
                            whole
                        };
                        draw_layer(
                            engine,
                            layer,
                            &mut canvas.pixmap.as_mut(),
                            &mut Clip::new(&mut canvas.mask, &mut canvas.held),
                            group.damage,
                            whole,
                            scale_factor,
                        );
                    }
                }
            }

            while let Some(group) = open.last() {
                if group.region.end > index + 1 && index + 1 < layers.len() {
                    break;
                }
                let Some(group) = open.pop() else {
                    break;
                };
                let Some(area) = group.area else {
                    continue;
                };
                // Its layers are on the canvas below already.
                if group.warp.is_some() {
                    continue;
                }
                let below = open.last().map_or(damage_bounds, |group| group.damage);
                if let Some(picture) = group.region.picture()
                    && pictures[picture].glass.is_some()
                {
                    glass::draw(
                        canvases,
                        pixels,
                        &mut clip_mask,
                        &pictures[picture],
                        &open
                            .iter()
                            .map(|group| group.region.picture().map(|at| &pictures[at]))
                            .collect::<Vec<_>>(),
                        scale_factor,
                        below,
                    );
                    continue;
                }
                let outline = group.region.picture().and_then(|_| {
                    outline(
                        layers,
                        &walk,
                        pictures,
                        &group.region,
                        &mut engine.text_cache(),
                    )
                });
                if let Some(picture) = group.region.picture() {
                    let picture = &pictures[picture];
                    filter::apply(
                        &mut canvases.get_mut(open.len()).pixmap,
                        group::physical_size(picture, scale_factor, size),
                        &picture.filters,
                        scale_factor,
                        outline.map(|outline| outline * scale_factor),
                    );
                }
                let (canvas, target) = canvases.pair(open.len());
                let source = canvas.pixmap.as_ref();
                let finish =
                    |target: &mut tiny_skia::PixmapMut<'_>, mask: &mut Clip<'_>| match group
                        .region
                        .picture()
                    {
                        Some(picture) => group::composite(
                            target,
                            mask,
                            source,
                            group::physical_size(&pictures[picture], scale_factor, size),
                            &pictures[picture],
                            outline,
                            scale_factor,
                            below,
                        ),
                        None => {
                            composite_region(target, source, area, &group.region, scale_factor);
                        }
                    };
                match target {
                    Some(target) => finish(
                        &mut target.pixmap.as_mut(),
                        &mut Clip::new(&mut target.mask, &mut target.held),
                    ),
                    None => finish(pixels, &mut clip_mask),
                }
            }
        }
    }

    if walk.is_empty() {
        canvases.clear();
    }
}

/// Draws one layer onto `pixels`, within the damaged bounds; `whole` is what they are in a
/// full redraw.
fn draw_layer(
    engine: &mut Engine,
    layer: &Layer,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    clip: &mut Clip<'_>,
    damage_bounds: Rectangle,
    whole: Rectangle,
    scale_factor: f32,
) {
    let frame = Rectangle::with_size(Size::new(pixels.width() as f32, pixels.height() as f32));
    let physical_bounds = layer.bounds * scale_factor;
    let Some(layer_bounds) = damage_bounds.intersection(&physical_bounds) else {
        return;
    };

    // A rounded clip layer trims its corners; its quads must always
    // consult the mask (the rect `is_within` shortcut would skip it).
    // Build the mask from the *full* bounds so the corners land in the
    // right place, cut to the area this redraw cleared: a quad reaching past
    // the damage would cover what the redraw leaves as it was.
    let rounded_clip = layer.bounds_radius;
    // Canvases, pictures and texts set the mask they need, and boxes well inside a plain clip
    // read none. Each of a page's many small layers refilled a mask as large as the clip.
    let unread = layer.backdrop.is_none()
        && (layer.cached.is_none() || rounded_clip.is_none())
        && layer.panels().is_empty()
        && (layer.quads.is_empty()
            || rounded_clip.is_none()
                && layer.quads.iter().all(|(quad, _)| {
                    quad.shadow.color.a <= 0.0
                        && (quad.bounds * scale_factor)
                            .expand(1.0)
                            .is_within(&layer_bounds)
                }));
    let clip_to_layer = |clip: &mut Clip<'_>| {
        if let Some(radius) = rounded_clip {
            let _ = clip.rounded(physical_bounds, radius * scale_factor, damage_bounds);
        } else {
            let _ = clip.rectangle(layer_bounds);
        }
    };
    if !unread {
        clip_to_layer(clip);
    }

    if let Some((filter, opacity)) = &layer.backdrop {
        backdrop::draw(
            pixels,
            filter,
            &layer.backdrop_steps,
            *opacity,
            scale_factor,
            layer_bounds,
            clip.mask(),
        );
    }

    if let Some(cached) = &layer.cached {
        cached::draw(
            pixels,
            cached,
            scale_factor,
            layer_bounds,
            rounded_clip.is_some().then(|| clip.mask()),
        );
    }

    let damage = whole
        .intersection(&physical_bounds)
        .map(|whole| clip::Damage {
            part: damage_bounds,
            whole,
        });

    if !layer.quads.is_empty() || !layer.panels().is_empty() {
        let render_span = debug::render(debug::Primitive::Quad);
        let mut panels = layer.panels().iter().peekable();
        for (index, (quad, background)) in layer.quads.iter().enumerate() {
            while let Some((_, panel, snap)) = panels.next_if(|(quads, ..)| *quads <= index) {
                panel::draw(
                    *panel,
                    *snap,
                    scale_factor,
                    pixels,
                    clip.mask(),
                    layer_bounds,
                );
            }
            engine.draw_quad(
                quad,
                background,
                Transformation::scale(scale_factor),
                pixels,
                clip.mask(),
                layer_bounds,
                rounded_clip.is_some(),
                None,
                crate::core::css::Only::new(layer.is_css(index)),
                damage,
            );
        }
        for (_, panel, snap) in panels {
            panel::draw(
                *panel,
                *snap,
                scale_factor,
                pixels,
                clip.mask(),
                layer_bounds,
            );
        }
        render_span.finish();
    }

    if !layer.primitives.is_empty() {
        let render_span = debug::render(debug::Primitive::Triangle);

        for group in &layer.primitives {
            let Some(group_bounds) =
                (group.clip_bounds() * scale_factor).intersection(&layer_bounds)
            else {
                continue;
            };

            // The same, had the whole frame been drawn.
            let whole_bounds = (group.clip_bounds() * scale_factor)
                .intersection(&physical_bounds)
                .and_then(|bounds| bounds.intersection(&frame))
                .filter(|whole| !whole.is_within(&damage_bounds))
                .unwrap_or(group_bounds);

            for primitive in group.as_slice() {
                engine.draw_primitive(
                    primitive,
                    Transformation::scale(scale_factor) * group.transformation(),
                    pixels,
                    clip,
                    group_bounds,
                    whole_bounds,
                    damage_bounds,
                );
            }
        }

        render_span.finish();
    }

    let layer_clip = clip::LayerClip {
        bounds: physical_bounds,
        radius: rounded_clip.map(|radius| radius * scale_factor),
        part: damage_bounds,
    };

    if !layer.images.is_empty() {
        let render_span = debug::render(debug::Primitive::Image);

        for image in &layer.images {
            engine.draw_image(
                image,
                Transformation::scale(scale_factor),
                pixels,
                clip,
                &layer_clip,
            );
        }

        render_span.finish();
    }

    if !layer.text.is_empty() {
        let render_span = debug::render(debug::Primitive::Image);

        for (item, group) in layer.text.iter().enumerate() {
            let transformation = Transformation::scale(scale_factor) * group.transformation();

            for (index, text) in group.as_slice().iter().enumerate() {
                if let Some(ink) = layer.ink(item, index) {
                    engine.draw_text(
                        text,
                        transformation,
                        pixels,
                        clip,
                        &layer_clip,
                        ink * scale_factor,
                    );
                }
            }
        }

        render_span.finish();
    }
}

/// A group being drawn.
struct OpenGroup {
    region: graphics::opacity::Region,
    /// The physical area to clear and composite, if any of it is damaged.
    area: Option<tiny_skia::Rect>,
    /// The physical area its layers draw in.
    damage: Rectangle,
    /// How its layers land on the canvas below, when they are drawn
    /// directly onto it.
    warp: Option<warp::Warp>,
}

/// The whole physical pixels a composited opacity group draws on within the damaged
/// bounds, or `None` when it draws nothing there.
fn group_area(
    layers: &[Layer],
    walk: &graphics::opacity::Walk,
    pictures: &[graphics::group::Picture],
    region: &graphics::opacity::Region,
    scale_factor: f32,
    damage_bounds: Rectangle,
    size: Size<u32>,
) -> Option<tiny_skia::Rect> {
    let end = region.end.min(layers.len());
    let mut content: Option<Rectangle> = None;
    let mut index = region.start;
    while index < end {
        // The layers of a picture draw where the picture lands.
        let inner = walk
            .opening(index)
            .find_map(|inner| Some((inner.end, inner.picture()?)));
        let (next, bounds) = match inner {
            Some((end, picture)) => (end.max(index + 1), Some(pictures[picture].area())),
            None => (index + 1, layers[index].content_bounds()),
        };
        content = match (content, bounds) {
            (Some(a), Some(b)) => Some(a.union(&b)),
            (a, b) => a.or(b),
        };
        index = next;
    }
    let content = content?;
    // A stretch can draw its content anywhere in its bounds.
    let content = region
        .stretch
        .map_or(content, |stretch| content.union(&stretch.bounds));
    let area = (content * scale_factor)
        .expand(1.0)
        .intersection(&damage_bounds)?
        .intersection(&Rectangle::with_size(Size::new(
            size.width as f32,
            size.height as f32,
        )))?;

    let left = area.x.floor();
    let top = area.y.floor();
    let right = (area.x + area.width).ceil();
    let bottom = (area.y + area.height).ceil();
    tiny_skia::Rect::from_ltrb(left, top, right, bottom)
}

/// Around what the layers of a group's picture draw, in its lengths, where a
/// browser smooths a picture with perspective.
#[cfg(feature = "css")]
fn outline(
    layers: &[Layer],
    walk: &graphics::opacity::Walk,
    pictures: &[graphics::group::Picture],
    region: &graphics::opacity::Region,
    cache: &mut graphics::text::Cache,
) -> Option<Rectangle> {
    let end = region.end.min(layers.len());
    let mut outline: Option<Rectangle> = None;
    let mut index = region.start;
    while index < end {
        // The layers of a picture inside draw where that picture lands. The
        // groups opening with this one come outermost first.
        let mut opening = walk.opening(index).peekable();
        if index == region.start {
            while opening
                .next_if(|inner| inner.picture() != region.picture())
                .is_some()
            {}
            let _ = opening.next();
        }
        let inner = opening.find_map(|inner| Some((inner.end, inner.picture()?)));
        let (next, bounds) = match inner {
            Some((end, picture)) => (end.max(index + 1), Some(pictures[picture].area())),
            None => (index + 1, layers[index].outline(cache)),
        };
        outline = match (outline, bounds) {
            (Some(a), Some(b)) => Some(a.union(&b)),
            (a, b) => a.or(b),
        };
        index = next;
    }
    outline
}

#[cfg(not(feature = "css"))]
fn outline(
    _layers: &[Layer],
    _walk: &graphics::opacity::Walk,
    _pictures: &[graphics::group::Picture],
    _region: &graphics::opacity::Region,
    _cache: &mut graphics::text::Cache,
) -> Option<Rectangle> {
    None
}

/// Makes `area` of a group pixmap transparent before the group draws into it.
fn clear(pixels: &mut tiny_skia::PixmapMut<'_>, area: tiny_skia::Rect) {
    pixels.fill_rect(
        area,
        &tiny_skia::Paint {
            shader: tiny_skia::Shader::SolidColor(tiny_skia::Color::TRANSPARENT),
            anti_alias: false,
            blend_mode: tiny_skia::BlendMode::Source,
            ..Default::default()
        },
        tiny_skia::Transform::identity(),
        None,
    );
}

/// Draws `area` of a finished group over the target, once, at `opacity`.
fn composite(
    pixels: &mut tiny_skia::PixmapMut<'_>,
    group: tiny_skia::PixmapRef<'_>,
    area: tiny_skia::Rect,
    opacity: f32,
) {
    pixels.fill_rect(
        area,
        &tiny_skia::Paint {
            shader: tiny_skia::Pattern::new(
                group,
                tiny_skia::SpreadMode::Pad,
                tiny_skia::FilterQuality::Nearest,
                opacity,
                tiny_skia::Transform::identity(),
            ),
            anti_alias: false,
            blend_mode: tiny_skia::BlendMode::SourceOver,
            ..Default::default()
        },
        tiny_skia::Transform::identity(),
        None,
    );
}

/// Draws `area` of a finished group over the target, faded or stretched.
fn composite_region(
    pixels: &mut tiny_skia::PixmapMut<'_>,
    group: tiny_skia::PixmapRef<'_>,
    area: tiny_skia::Rect,
    region: &graphics::opacity::Region,
    scale_factor: f32,
) {
    match &region.stretch {
        Some(stretch) => composite_stretched(pixels, group, area, stretch, scale_factor),
        None => composite(pixels, group, area, region.opacity),
    }
}

/// Draws `area` of a finished group over the target, each pixel inside the
/// stretch's bounds sampling the group where the stretch maps it.
fn composite_stretched(
    pixels: &mut tiny_skia::PixmapMut<'_>,
    group: tiny_skia::PixmapRef<'_>,
    area: tiny_skia::Rect,
    stretch: &graphics::stretch::Stretch,
    scale_factor: f32,
) {
    let width = group.width() as usize;
    let height = group.height() as usize;
    if pixels.width() as usize != width || pixels.height() as usize != height {
        return;
    }

    let bounds = stretch.bounds * scale_factor;
    let columns = taps(
        area.left() as usize,
        (area.right() as usize).min(width),
        (bounds.x, bounds.x + bounds.width),
        width,
        |x| stretch.source_x(x, scale_factor),
    );
    let rows = taps(
        area.top() as usize,
        (area.bottom() as usize).min(height),
        (bounds.y, bounds.y + bounds.height),
        height,
        |y| stretch.source_y(y, scale_factor),
    );

    let source = group.data();
    let target = pixels.data_mut();

    for &(y, row) in &rows {
        for &(x, column) in &columns {
            let mut color = [0.0_f32; 4];
            for (line, weight_y) in [(row.0, 1.0 - row.2), (row.1, row.2)] {
                for (pixel, weight_x) in [(column.0, 1.0 - column.2), (column.1, column.2)] {
                    let weight = weight_x * weight_y;
                    if weight <= 0.0 {
                        continue;
                    }
                    let at = (line * width + pixel) * 4;
                    for (sum, value) in color.iter_mut().zip(&source[at..at + 4]) {
                        *sum += f32::from(*value) * weight;
                    }
                }
            }
            if color[3] <= 0.0 {
                continue;
            }

            // Premultiplied source over.
            let keep = 1.0 - color[3] / 255.0;
            let at = (y * width + x) * 4;
            for (out, sum) in target[at..at + 4].iter_mut().zip(color) {
                *out = (sum + f32::from(*out) * keep).round().min(255.0) as u8;
            }
        }
    }
}

/// For each pixel from `start` to `end` on one axis, the two pixels it
/// samples and how far it is from the first to the second. Pixels inside
/// `bounds` sample within it, as Android clamps its snapshot of the content.
fn taps(
    start: usize,
    end: usize,
    bounds: (f32, f32),
    size: usize,
    source: impl Fn(f32) -> f32,
) -> Vec<(usize, (usize, usize, f32))> {
    let edge = size.saturating_sub(1) as f32;
    let first = bounds.0.floor().clamp(0.0, edge);
    let last = (bounds.1.ceil() - 1.0).clamp(first, edge);

    (start..end)
        .map(|pixel| {
            let center = pixel as f32 + 0.5;
            let at = source(center);
            if at == center {
                return (pixel, (pixel, pixel, 0.0));
            }
            let at = (at - 0.5).clamp(first, last);
            let before = at.floor();
            let after = (before + 1.0).min(last);
            (pixel, (before as usize, after as usize, at - before))
        })
        .collect()
}

/// Applies opacity to a background and quad border, returning the modified values.
#[inline]
fn apply_opacity(
    opacity: f32,
    background: impl Into<Background>,
    quad: renderer::Quad,
) -> (Background, renderer::Quad) {
    if opacity >= 1.0 {
        return (background.into(), quad);
    }

    let background = match background.into() {
        Background::Color(mut color) => {
            color.a *= opacity;
            Background::Color(color)
        }
        Background::Gradient(mut gradient) => {
            match &mut gradient {
                core::Gradient::Linear(linear) => {
                    for color_stop in linear.stops.iter_mut().flatten() {
                        color_stop.color.a *= opacity;
                    }
                }
                core::Gradient::Radial(radial) => {
                    for color_stop in radial.stops.iter_mut().flatten() {
                        color_stop.color.a *= opacity;
                    }
                }
                core::Gradient::Conic(conic) => {
                    for color_stop in conic.stops.iter_mut().flatten() {
                        color_stop.color.a *= opacity;
                    }
                }
            }
            Background::Gradient(gradient)
        }
    };

    let mut border = quad.border;
    border.color.a *= opacity;
    let quad = renderer::Quad { border, ..quad };

    (background, quad)
}

impl core::Renderer for Renderer {
    fn draw_backdrop_filter(&mut self, mut filter: renderer::BackdropFilter) {
        if self.groups.in_picture() {
            return;
        }
        self.groups.mark_backdrop();
        if !filter.software {
            return;
        }
        let transformation = self.layers.transformation();
        let scale = transformation.scale_factor();
        filter.bounds = filter.bounds * transformation;
        if filter.snap {
            filter.bounds = graphics::snap_to_pixels(filter.bounds);
        }
        filter.radius *= scale;
        filter.border_radius = filter.border_radius.map(|radius| radius * scale);
        self.split_layer();
        self.layers.current_mut().0.backdrop = Some((filter, 1.0));
        self.split_layer();
        self.pending_backdrop = true;
        self.cached.blurs();
    }

    #[cfg(feature = "css")]
    fn draw_backdrop_filters(
        &mut self,
        bounds: Rectangle,
        border_radius: [f32; 4],
        filters: &[renderer::Filter],
    ) {
        self.cached.blurs();
        let scale_factor = self.scale_factor.unwrap_or(1.0);
        if let Some((region, picture)) = self.groups.draw_glass(
            &mut self.layers,
            bounds,
            border_radius,
            filters,
            scale_factor,
        ) {
            keep_picture(self.layers.as_mut_slice(), region, picture);
        }
    }

    // Without pictures to draw glass in, the filters run where its layer is drawn.
    #[cfg(not(feature = "css"))]
    fn draw_backdrop_filters(
        &mut self,
        bounds: Rectangle,
        border_radius: [f32; 4],
        filters: &[renderer::Filter],
    ) {
        if self.groups.in_picture() {
            return;
        }
        self.groups.mark_backdrop();
        let transformation = self.layers.transformation();
        let scale = transformation.scale_factor();
        let steps = graphics::filter::steps(filters, scale);
        if steps.is_empty() {
            return;
        }
        let filter = renderer::BackdropFilter {
            bounds: graphics::snap_to_pixels(bounds * transformation),
            radius: 0.0,
            border_radius: border_radius.map(|radius| radius * scale),
            fade_direction: 0,
            fade_start: 1.0,
            fade_end: 1.0,
            saturation: 1.0,
            software: true,
            snap: true,
        };
        self.split_layer();
        let layer = &mut self.layers.current_mut().0;
        layer.backdrop = Some((filter, 1.0));
        layer.backdrop_steps = steps;
        self.split_layer();
        self.pending_backdrop = true;
        self.cached.blurs();
    }

    fn draw_backdrop_blur(
        &mut self,
        _bounds: Rectangle,
        _radius: f32,
        _border_radius: [f32; 4],
        _fade_start: f32,
        _saturation: f32,
    ) {
        if self.groups.in_picture() {
            return;
        }
        self.groups.mark_backdrop();
    }

    fn start_post_blur_layer(&mut self, _bounds: Rectangle) {
        if self.groups.in_picture() {
            self.backdrop_layers.push(false);
            return;
        }
        self.groups.mark_backdrop();
        let active = std::mem::take(&mut self.pending_backdrop);
        self.backdrop_layers.push(active);
    }

    fn end_post_blur_layer(&mut self) {
        if self.backdrop_layers.pop().unwrap_or(false) {
            self.split_layer();
        }
    }

    fn start_cached_draw(&mut self, key: u64, bounds: Rectangle) {
        let transformation = self.layers.transformation();
        let frame = self.layers.as_slice()[0].bounds;
        let scale_factor = self.scale_factor.unwrap_or(1.0);

        let target = bounds * transformation;
        let apart = graphics::cached::apart(bounds, transformation, frame, scale_factor, false);
        let take = self.cached.take(key, target, apart);
        let record = match take {
            Take::Placed => {
                let (layer, _) = self.layers.current_mut();
                let clip = (layer.bounds, layer.bounds_radius);
                self.layers.split_in_place();
                cached::Record::Placed {
                    start: self.layers.active_count() - 1,
                    area: target,
                    clip,
                }
            }
            Take::Apart(apart) => {
                let area = bounds * apart;
                let mut layers = layer::Stack::new();
                // The canvas cuts it, on whole pixels.
                layers.reset(area.expand(1.0));
                layers.push_transformation(apart);
                cached::Record::Apart {
                    area,
                    frame: cached::Frame {
                        layers: std::mem::replace(&mut self.layers, layers),
                        groups: std::mem::take(&mut self.groups),
                        pending_backdrop: std::mem::take(&mut self.pending_backdrop),
                        backdrop_layers: std::mem::take(&mut self.backdrop_layers),
                    },
                }
            }
            Take::Live => cached::Record::Live,
        };
        self.cached.start(cached::Open {
            key,
            target,
            take,
            record,
            blurs: false,
        });
    }

    fn end_cached_draw(&mut self) -> bool {
        let Some((open, drawn)) = self.cached.end() else {
            return true;
        };
        let key = open.key;
        match open.record {
            cached::Record::Placed { start, area, clip } => {
                self.layers.split_in_place();
                let drawn = start..self.layers.active_count() - 1;
                if self.layout_only {
                    return true;
                }
                let mut layers = self.layers.as_slice()[drawn.clone()].to_vec();
                for layer in &mut layers {
                    if (layer.bounds, layer.bounds_radius) == clip {
                        layer.bounds = area.expand(1.0);
                        layer.bounds_radius = None;
                    }
                }
                self.cached
                    .keep(key, area, layers, self.groups.within(drawn));
            }
            cached::Record::Apart { area, frame } => {
                let mut layers = std::mem::replace(&mut self.layers, frame.layers);
                let groups = std::mem::replace(&mut self.groups, frame.groups);
                self.pending_backdrop = frame.pending_backdrop;
                self.backdrop_layers = frame.backdrop_layers;
                layers.flush();
                self.cached
                    .keep(key, area, layers.as_slice().to_vec(), groups);
            }
            cached::Record::Live => {}
        }

        drawn
    }

    fn is_cached(&self, key: u64) -> bool {
        self.cached.contains(key)
    }

    fn keep_cached(&mut self, key: u64) -> bool {
        self.cached.keep_alive(key)
    }

    fn draw_cached(&mut self, key: u64, bounds: Rectangle, opacity: f32) {
        let Some(content) = self.cached.get(key) else {
            return;
        };
        if opacity <= 0.0 {
            return;
        }
        self.layers.split_in_place();
        let (layer, transformation) = self.layers.current_mut();
        layer.cached = Some(cached::Cached {
            content,
            target: bounds * transformation,
            opacity,
        });
        self.layers.split_in_place();
    }

    fn start_layer(&mut self, bounds: Rectangle) {
        self.layers.push_clip(bounds);
    }

    fn start_layer_rounded(&mut self, bounds: Rectangle, radius: crate::core::border::Radius) {
        // A browser clips a rounded box on whole pixels, unless it lands turned.
        let bounds = if crate::core::css::ENABLED && !self.groups.in_turned_picture() {
            self.layers
                .on_whole_pixels(bounds, self.scale_factor.unwrap_or(1.0))
        } else {
            bounds
        };
        self.layers.push_clip_rounded(bounds, radius);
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

    fn start_opacity(&mut self, _bounds: Rectangle, opacity: f32) {
        match self.groups.start(opacity) {
            graphics::opacity::Start::Pass => {}
            graphics::opacity::Start::Split => self.layers.split_in_place(),
            graphics::opacity::Start::Composite => {
                self.layers.split_in_place();
                self.groups.open(self.layers.active_count() - 1);
            }
        }
    }

    fn end_opacity(&mut self) {
        match self.groups.end() {
            graphics::opacity::End::Pass => {}
            graphics::opacity::End::Split => self.layers.split_in_place(),
            graphics::opacity::End::Close => {
                self.layers.flush();
                let composited = self.groups.regions().len();
                if let Some(scaled) = self.groups.close(self.layers.active_count()) {
                    self.scale_group(scaled);
                } else if let Some(region) = self.groups.regions().get(composited).copied() {
                    let layers = self.layers.as_mut_slice();
                    let end = region.end.min(layers.len());
                    for layer in &mut layers[region.start.min(end)..end] {
                        layer.group_opacity *= region.opacity;
                        if layer.group_stretch.is_none() {
                            layer.group_stretch = region.stretch;
                        }
                    }
                }
                self.layers.split_in_place();
            }
        }
    }

    #[cfg(feature = "css")]
    fn start_group(&mut self, bounds: Rectangle, group: &renderer::Group) {
        self.groups.start_group(
            &mut self.layers,
            group,
            bounds,
            self.scale_factor.unwrap_or(1.0),
        );
    }

    #[cfg(feature = "css")]
    fn end_group(&mut self) {
        if let Some((region, picture)) = self.groups.end_group(&mut self.layers) {
            keep_picture(self.layers.as_mut_slice(), region, picture);
            let layers = self.layers.as_slice();
            self.groups.refund(&region, || {
                let mut layers = layers[region.start..region.end].iter();
                layers.all(|layer| warp::drawable(layer, false))
            });
        }
    }

    fn start_stretch(&mut self, bounds: Rectangle, intensity: Vector) {
        let stretch = graphics::stretch::Stretch {
            bounds: bounds * self.layers.transformation(),
            intensity,
        };
        match self.groups.start_stretch(stretch) {
            graphics::opacity::Start::Pass => {}
            graphics::opacity::Start::Split => self.layers.split_in_place(),
            graphics::opacity::Start::Composite => {
                self.layers.split_in_place();
                self.groups.open(self.layers.active_count() - 1);
            }
        }
    }

    fn end_stretch(&mut self) {
        self.end_opacity();
    }

    // Gradient fade in tiny_skia falls back to rendering content at full opacity.
    // The gradient fade effect requires offscreen rendering and compositing which
    // is not practical in tiny_skia's immediate-mode software rendering approach.
    // Content will render normally without the gradient transparency effect.
    fn start_gradient_fade(
        &mut self,
        _bounds: Rectangle,
        _direction: u8,
        _fade_start: f32,
        _fade_end: f32,
        _overflow_margin: f32,
    ) {
        // No-op: content renders at full opacity
    }

    fn end_gradient_fade(&mut self) {
        // No-op
    }

    fn fill_quad(&mut self, mut quad: renderer::Quad, background: impl Into<Background>) {
        let background = background.into();
        if !matches!(background, Background::Color(color) if color.a == 0.0) {
            self.layers.paint_over_input(quad.bounds);
        }
        let in_group = self.groups.in_group();
        let in_picture = self.groups.in_composited_picture();
        // A browser lines up nothing that lands turned.
        quad.snap &= !self.groups.in_turned_picture();
        let scale_factor = self.scale_factor.unwrap_or(1.0);
        let (layer, transformation) = self.layers.current_mut();
        let quad = if in_group {
            let scale = transformation.scale_factor();
            // A picture is drawn at the scale of its box, so its box lands alike.
            let border = if in_picture {
                crate::graphics::group::scaled_border(quad.border, scale, scale_factor)
            } else {
                quad.border
            };
            layer::scaled(renderer::Quad { border, ..quad }, scale)
        } else {
            quad
        };
        layer.draw_quad(quad, background, transformation);
        #[cfg(feature = "css")]
        if self.css.get().is_some_and(|depth| *depth > 0) {
            layer.mark_css();
        }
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
    fn fill_panel(&mut self, panel: renderer::Panel) {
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
        callback: impl FnOnce(Result<core::image::Allocation, core::image::Error>) + Send + 'static,
    ) {
        #[cfg(feature = "image")]
        #[allow(unsafe_code)]
        // TODO: Concurrency
        callback(self.engine.raster_pipeline.load(_handle));

        #[cfg(not(feature = "image"))]
        callback(Err(core::image::Error::Unsupported));
    }

    fn hint(&mut self, scale_factor: f32) {
        // No glyph hinting yet, but text still lays its baseline out for this scale.
        self.scale_factor = Some(scale_factor);
    }

    fn scale_factor(&self) -> Option<f32> {
        self.scale_factor
    }

    fn reset(&mut self, new_bounds: Rectangle) {
        self.layers.reset(new_bounds);
        self.cached.next_frame();
        self.groups.clear();
        self.pending_backdrop = false;
        self.backdrop_layers.clear();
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
                primitives,
                images,
                text,
                clip_bounds,
            } => {
                layer.draw_primitive_group(primitives, clip_bounds, transformation);

                for image in images {
                    layer.draw_image(image, transformation);
                }

                layer.draw_text_group(text, clip_bounds, transformation);
            }
            Geometry::Cache(cache) => {
                layer.draw_primitive_cache(cache.primitives, cache.clip_bounds, transformation);

                for image in cache.images.iter() {
                    layer.draw_image(image.clone(), transformation);
                }

                layer.draw_text_cache(cache.text, cache.clip_bounds, transformation);
            }
        }
    }
}

impl graphics::mesh::Renderer for Renderer {
    fn draw_mesh(&mut self, _mesh: graphics::Mesh) {
        log::warn!("iced_tiny_skia does not support drawing meshes");
    }

    fn draw_mesh_cache(&mut self, _cache: iced_graphics::mesh::Cache) {
        log::warn!("iced_tiny_skia does not support drawing meshes");
    }
}

#[cfg(feature = "image")]
impl core::image::Renderer for Renderer {
    type Handle = core::image::Handle;

    fn load_image(
        &self,
        handle: &Self::Handle,
    ) -> Result<core::image::Allocation, core::image::Error> {
        self.engine.raster_pipeline.load(handle)
    }

    fn measure_image(&self, handle: &Self::Handle) -> Option<crate::core::Size<u32>> {
        if self.layout_only {
            return None;
        }

        self.engine.raster_pipeline.dimensions(handle)
    }

    fn draw_image(&mut self, image: core::Image, bounds: Rectangle, clip_bounds: Rectangle) {
        let bounds = self.picture_bounds(bounds);
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_raster(image, bounds, clip_bounds, transformation);
    }
}

#[cfg(feature = "svg")]
impl core::svg::Renderer for Renderer {
    fn measure_svg(&self, handle: &core::svg::Handle) -> crate::core::Size<u32> {
        self.engine.vector_pipeline.viewport_dimensions(handle)
    }

    fn draw_svg(&mut self, svg: core::Svg, bounds: Rectangle, clip_bounds: Rectangle) {
        let bounds = self.picture_bounds(bounds);
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_svg(svg, bounds, clip_bounds, transformation);
    }
}

impl compositor::Default for Renderer {
    type Compositor = window::Compositor;
}

impl renderer::Headless for Renderer {
    async fn new(
        default_font: Font,
        default_text_size: Pixels,
        backend: Option<&str>,
    ) -> Option<Self> {
        if backend.is_some_and(|backend| !["tiny-skia", "tiny_skia"].contains(&backend)) {
            return None;
        }

        Some(Self::new(default_font, default_text_size))
    }

    fn name(&self) -> String {
        "tiny-skia".to_owned()
    }

    fn screenshot(
        &mut self,
        size: Size<u32>,
        scale_factor: f32,
        background_color: Color,
    ) -> Vec<u8> {
        let viewport = Viewport::with_physical_size(size, scale_factor);

        window::compositor::screenshot(self, &viewport, background_color)
    }
}

#[cfg(test)]
#[path = "rounded_damage_tests.rs"]
mod rounded_damage_tests;

#[cfg(test)]
#[path = "opacity_tests.rs"]
mod opacity_tests;

#[cfg(all(test, feature = "css"))]
#[path = "rounded_group_tests.rs"]
mod rounded_group_tests;

#[cfg(test)]
#[path = "headless_damage_tests.rs"]
mod headless_damage_tests;

#[cfg(test)]
#[path = "easing_damage_tests.rs"]
mod easing_damage_tests;

#[cfg(test)]
#[path = "text_clip_tests.rs"]
mod text_clip_tests;

#[cfg(all(test, feature = "image"))]
#[path = "image_rotation_tests.rs"]
mod image_rotation_tests;

#[cfg(all(test, feature = "svg"))]
#[path = "svg_rotation_tests.rs"]
mod svg_rotation_tests;
