//! Layers drawn straight through a group's matrix, as a browser draws a
//! transformed box, instead of into a picture that is then resampled.
use crate::core::renderer::Quad;
use crate::core::{Background, Rectangle, Size, Transformation};
use crate::engine::{self, Engine};
use crate::graphics::group::inside;
use crate::graphics::group::{self as direct, Homography};
use crate::group::Outline;
use crate::layer::Layer;
use crate::panel;

/// Where the layers of a picture drawn directly land, and what clips them.
pub struct Warp {
    /// From the picture's pixels to the canvas below.
    pub map: Homography,
    /// From the canvas below back to the picture's pixels.
    pub back: Homography,
    /// What clips the picture on the canvas below.
    pub mask: tiny_skia::Mask,
    /// The box around what the mask keeps.
    pub bounds: Rectangle,
    /// From the picture's pixels to the lengths its boxes were laid out in,
    /// which `map` starts from.
    pub layout: Transformation,
    /// How many times larger than on the frame the picture is drawn.
    pub enlarged: f32,
}

impl Warp {
    /// A picture drawn through `map`, clipped below to `clip` and its rounded
    /// corners, in the pixels of the canvas below or of `outer` if it is
    /// drawn directly too.
    pub fn new(
        map: Homography,
        layout: Transformation,
        enlarged: f32,
        clip: Rectangle,
        radius: Option<[f32; 4]>,
        outer: Option<&Warp>,
        size: (u32, u32),
    ) -> Option<Self> {
        let back = map.inverse()?;
        let path = engine::rounded_rectangle(clip, radius.unwrap_or_default());
        let (mask, bounds) = match outer {
            Some(outer) => {
                let mut mask = outer.mask.clone();
                let path = through(&path, &outer.map)?;
                let bounds = rectangle(path.bounds()).intersection(&outer.bounds)?;
                mask.intersect_path(
                    &crate::curve::fine(&path, identity()),
                    tiny_skia::FillRule::Winding,
                    true,
                    identity(),
                );
                (mask, bounds)
            }
            None => {
                let mut mask = tiny_skia::Mask::new(size.0, size.1)?;
                mask.fill_path(
                    &crate::curve::fine(&path, identity()),
                    tiny_skia::FillRule::Winding,
                    true,
                    identity(),
                );
                (mask, clip)
            }
        };

        Some(Self {
            map,
            back,
            mask,
            bounds,
            layout,
            enlarged,
        })
    }

    /// From the picture's pixels to the lengths its boxes were laid out in.
    pub fn layout(&self) -> Transformation {
        self.layout
    }

    /// The flat part of the map, if it has no perspective.
    pub fn flat(&self) -> Option<tiny_skia::Transform> {
        let m = &self.map.0;
        self.map
            .is_flat()
            .then(|| tiny_skia::Transform::from_row(m[0], m[3], m[1], m[4], m[2], m[5]))
    }
}

fn identity() -> tiny_skia::Transform {
    tiny_skia::Transform::identity()
}

fn rectangle(rect: tiny_skia::Rect) -> Rectangle {
    Rectangle {
        x: rect.x(),
        y: rect.y(),
        width: rect.width(),
        height: rect.height(),
    }
}

/// A path moved through a map; curves are cut into lines first when the map
/// has perspective. `None` if part of it lands behind the eye.
pub fn through(path: &tiny_skia::Path, map: &Homography) -> Option<tiny_skia::Path> {
    if map.is_flat() {
        let m = &map.0;
        return path.clone().transform(tiny_skia::Transform::from_row(
            m[0], m[3], m[1], m[4], m[2], m[5],
        ));
    }

    const STEPS: usize = 16;
    let point = |p: tiny_skia::Point| map.map([p.x, p.y]);
    let mut builder = tiny_skia::PathBuilder::new();
    let mut last = tiny_skia::Point::zero();
    for segment in path.segments() {
        match segment {
            tiny_skia::PathSegment::MoveTo(p) => {
                let [x, y] = point(p)?;
                builder.move_to(x, y);
                last = p;
            }
            tiny_skia::PathSegment::LineTo(p) => {
                let [x, y] = point(p)?;
                builder.line_to(x, y);
                last = p;
            }
            tiny_skia::PathSegment::QuadTo(c, p) => {
                for step in 1..=STEPS {
                    let t = step as f32 / STEPS as f32;
                    let u = 1.0 - t;
                    let at = tiny_skia::Point::from_xy(
                        u * u * last.x + 2.0 * u * t * c.x + t * t * p.x,
                        u * u * last.y + 2.0 * u * t * c.y + t * t * p.y,
                    );
                    let [x, y] = point(at)?;
                    builder.line_to(x, y);
                }
                last = p;
            }
            tiny_skia::PathSegment::CubicTo(c1, c2, p) => {
                for step in 1..=STEPS {
                    let t = step as f32 / STEPS as f32;
                    let u = 1.0 - t;
                    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    let at = tiny_skia::Point::from_xy(
                        a * last.x + b * c1.x + c * c2.x + d * p.x,
                        a * last.y + b * c1.y + c * c2.y + d * p.y,
                    );
                    let [x, y] = point(at)?;
                    builder.line_to(x, y);
                }
                last = p;
            }
            tiny_skia::PathSegment::Close => builder.close(),
        }
    }
    builder.finish()
}

/// Whether a layer holds only what can be drawn through a map, `flat` or
/// with perspective.
pub fn drawable(layer: &Layer, flat: bool) -> bool {
    layer.backdrop.is_none()
        && layer.cached.is_none()
        && layer.primitives.is_empty()
        && layer.images.is_empty()
        && layer.text.is_empty()
        && (flat
            || layer
                .quads
                .iter()
                .all(|(quad, background)| projectable(quad, background)))
}

/// Whether a quad can be drawn through a map with perspective: one without
/// a shadow.
pub fn projectable(quad: &Quad, _background: &Background) -> bool {
    quad.shadow.color.a <= 0.0
}

/// Draws one layer of a picture straight onto `pixels` through `warp`.
pub fn draw_layer(
    engine: &mut Engine,
    layer: &Layer,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    warp: &Warp,
    damage: Rectangle,
    scale_factor: f32,
) {
    let layout = warp.layout;
    let local = layer.bounds * layout * scale_factor;
    let radius = layer.bounds_radius.map(|radius| {
        let radius = <[f32; 4]>::from(radius * layout.scale_factor() * scale_factor);
        crate::graphics::layer::fitted_radii(radius, local.size())
    });
    // A browser draws a box with perspective as a picture of what it holds,
    // and smooths only the picture's outline, on the pixels below.
    // Its boxes keep their level rows on whole pixels first.
    let outline = if warp.flat().is_none() && radius.is_none() && layer.panels().is_empty() {
        let transformation = Transformation::scale(scale_factor) * layout;
        layer
            .quads
            .iter()
            .enumerate()
            .map(|(index, (quad, _))| {
                let quad = if layer.is_css(index) {
                    direct::levelled_quad(*quad, warp.map.rows(), transformation)
                } else {
                    *quad
                };
                quad.bounds * transformation
            })
            .reduce(|a, b| a.union(&b))
            .and_then(|content| content.intersection(&local))
    } else {
        None
    };
    let outline = outline.and_then(|outline| Some((outline, Outline::new(outline, &warp.map)?)));
    let Some(path) = through(
        &engine::rounded_rectangle(local, radius.unwrap_or_default()),
        &warp.map,
    ) else {
        return;
    };
    let Some(bounds) = rectangle(path.bounds())
        .intersection(&warp.bounds)
        .and_then(|bounds| bounds.intersection(&damage))
    else {
        return;
    };
    let within = || {
        let mut mask = warp.mask.clone();
        if let Some(damage) =
            tiny_skia::Rect::from_xywh(damage.x, damage.y, damage.width, damage.height)
        {
            mask.intersect_path(
                &tiny_skia::PathBuilder::from_rect(damage),
                tiny_skia::FillRule::Winding,
                false,
                identity(),
            );
        }
        mask
    };
    let mut mask = within();
    mask.intersect_path(
        &crate::curve::fine(&path, identity()),
        tiny_skia::FillRule::Winding,
        true,
        identity(),
    );
    // The outline ends at the layer's edge already: a mask would smooth that edge once more,
    // which a face seen almost from its side has little to spare for.
    let outlined = std::cell::OnceCell::new();

    let flat = warp.flat();
    // A browser puts a box that is only moved and stretched on whole pixels.
    let upright = flat.filter(|t| t.kx == 0.0 && t.ky == 0.0 && t.sx != 0.0 && t.sy != 0.0);
    let mut panels = layer.panels().iter().peekable();
    let draw_panel = |panel, snap, pixels: &mut tiny_skia::PixmapMut<'_>| match upright
        .filter(|t| t.sx > 0.0 && t.sy > 0.0)
    {
        Some(t) => panel::draw(
            direct::upright_panel(
                panel * layout,
                [t.sx, t.sy, t.tx, t.ty],
                scale_factor,
                warp.enlarged,
            ),
            snap,
            scale_factor,
            pixels,
            &mask,
            bounds,
        ),
        None => panel::draw_through(
            direct::enlarged_panel(panel * layout, scale_factor, warp.enlarged),
            scale_factor,
            pixels,
            &mask,
            bounds,
            &warp.map,
            &warp.back,
        ),
    };
    // Borders are on whole pixels of the frame.
    let of_frame = scale_factor / warp.enlarged;
    for (index, (quad, background)) in layer.quads.iter().enumerate() {
        let css = crate::core::css::Only::new(layer.is_css(index));
        while let Some((_, panel, snap)) = panels.next_if(|(quads, ..)| *quads <= index) {
            draw_panel(*panel, *snap, pixels);
        }
        // A browser keeps the edges of a CSS box that stay level on whole
        // pixels, though it snaps nothing else under a skew or perspective.
        let levelled = |quad: Quad| {
            if css.get().copied().unwrap_or(false) {
                direct::levelled_quad(
                    quad,
                    warp.map.rows(),
                    Transformation::scale(scale_factor) * layout,
                )
            } else {
                quad
            }
        };
        let quad = &if flat.is_none() && warp.enlarged > 1.0 {
            Quad {
                border: direct::landed_border(quad.border, layout, of_frame, 1.0, 1.0),
                ..*quad
            }
        } else {
            *quad
        };
        match flat {
            Some(flat) => {
                let clip = mask.clone();
                // Drawn in the picture's own pixels, so that its background
                // keeps to them, but placed in the lengths it was laid out in.
                let quad = &match upright {
                    Some(t) => Quad {
                        bounds: direct::upright_quad(
                            direct::laid(*quad, layout),
                            [t.sx, t.sy, t.tx, t.ty],
                            scale_factor,
                        )
                        .bounds
                            * layout.inverse(),
                        snap: false,
                        border: direct::landed_border(quad.border, layout, of_frame, t.sx, t.sy),
                        ..*quad
                    },
                    // Under a rotation or skew a browser snaps nothing else,
                    // and lands a CSS box's widths on the pixels each axis
                    // stretches to.
                    None => {
                        let (sx, sy) = if css.get().copied().unwrap_or(false) {
                            direct::axis_scales([flat.sx, flat.ky], [flat.kx, flat.sy])
                        } else {
                            (1.0, 1.0)
                        };
                        levelled(Quad {
                            snap: false,
                            border: direct::landed_border(quad.border, layout, of_frame, sx, sy),
                            ..*quad
                        })
                    }
                };
                let transformation = Transformation::scale(scale_factor) * layout;
                // A browser draws the corners of a stretched box's rounded
                // border from pieces it caches finer than the page's pixels.
                if let Some(corners) = upright
                    .filter(|_| css.get().copied().unwrap_or(false) && upright_pieces(quad))
                    .and_then(|_| stretched_corners(quad, transformation, flat))
                {
                    let mut rest = clip.clone();
                    let mut outside = tiny_skia::PathBuilder::new();
                    if let Some(all) = tiny_skia::Rect::from_xywh(
                        0.0,
                        0.0,
                        pixels.width() as f32,
                        pixels.height() as f32,
                    ) {
                        outside.push_rect(all);
                    }
                    let mut inside = tiny_skia::PathBuilder::new();
                    for corner in corners {
                        outside.push_rect(corner);
                        inside.push_rect(corner);
                    }
                    if let (Some(outside), Some(inside)) = (outside.finish(), inside.finish()) {
                        rest.intersect_path(
                            &outside,
                            tiny_skia::FillRule::EvenOdd,
                            false,
                            identity(),
                        );
                        engine.draw_quad(
                            quad,
                            background,
                            transformation,
                            pixels,
                            &rest,
                            bounds,
                            true,
                            Some(flat),
                            css,
                            None,
                        );
                        let mut pieces = clip.clone();
                        pieces.intersect_path(
                            &inside,
                            tiny_skia::FillRule::Winding,
                            false,
                            identity(),
                        );
                        // Cached at a power of two per pixel of the page.
                        engine.css_exact_widths = true;
                        let _ = textured(
                            engine,
                            quad,
                            background,
                            css,
                            transformation,
                            1.0,
                            flat,
                            pixels,
                            &pieces,
                        );
                        engine.css_exact_widths = false;
                        continue;
                    }
                }
                if upright.is_none()
                    && textured(
                        engine,
                        quad,
                        background,
                        css,
                        Transformation::scale(scale_factor) * layout,
                        scale_factor,
                        flat,
                        pixels,
                        &clip,
                    )
                {
                    continue;
                }
                engine.draw_quad(
                    quad,
                    background,
                    Transformation::scale(scale_factor) * layout,
                    pixels,
                    &clip,
                    bounds,
                    true,
                    Some(flat),
                    css,
                    None,
                );
            }
            None if matches!(background, Background::Color(_))
                && quad.border.dash.is_none()
                && !upright_pieces(quad) =>
            {
                projected(
                    &direct::laid(levelled(*quad), layout),
                    background,
                    scale_factor,
                    pixels,
                    &mask,
                    &warp.map,
                );
            }
            None => {
                let transformation = Transformation::scale(scale_factor) * layout;
                // Under perspective a browser snaps nothing either.
                let quad = &levelled(Quad {
                    snap: false,
                    ..*quad
                });
                if let Some((picture, x, y)) =
                    drawn_upright(engine, quad, background, css, transformation)
                {
                    sample_through(
                        &picture,
                        x,
                        y,
                        outline.as_ref(),
                        &corner_pieces(quad, transformation),
                        pixels,
                        match &outline {
                            Some(_) => outlined.get_or_init(within),
                            None => &mask,
                        },
                        bounds,
                        warp,
                    );
                }
            }
        }
    }
    for (_, panel, snap) in panels {
        draw_panel(*panel, *snap, pixels);
    }
}

/// Draws a quad with a rounded border upright, in its own lengths, into a
/// picture whose corner is the quad's, then puts that down through `flat`
/// with bilinear sampling, as a browser draws the rounded border of a rotated
/// or skewed box from pieces it rendered upright. Returns `false`, drawing
/// nothing, for any other quad, or one with a shadow, which reaches past it.
fn textured(
    engine: &mut Engine,
    quad: &Quad,
    background: &Background,
    css: crate::core::css::Only<bool>,
    transformation: Transformation,
    scale_factor: f32,
    flat: tiny_skia::Transform,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    clip: &tiny_skia::Mask,
) -> bool {
    if !upright_pieces(quad) {
        return false;
    }
    // Its corners round to the page's pixels on each axis, wherever the
    // picture lands.
    let scale = transformation.scale_factor();
    let (across, down) = direct::axis_scales([flat.sx, flat.ky], [flat.kx, flat.sy]);
    engine.css_axes = Some((across * scale, down * scale));
    // Its widths were landed on the pixels they reach already.
    let exact = engine.css_exact_widths;
    engine.css_exact_widths = exact || css.get().copied().unwrap_or(false);
    let drawn = textured_pieces(
        engine,
        quad,
        background,
        css,
        transformation,
        scale_factor,
        flat,
        pixels,
        clip,
    );
    engine.css_axes = None;
    engine.css_exact_widths = exact;
    drawn
}

#[allow(clippy::too_many_arguments)]
fn textured_pieces(
    engine: &mut Engine,
    quad: &Quad,
    background: &Background,
    css: crate::core::css::Only<bool>,
    transformation: Transformation,
    scale_factor: f32,
    flat: tiny_skia::Transform,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    clip: &tiny_skia::Mask,
) -> bool {
    let size = (quad.bounds * transformation).size();
    let (detail, corners) = if css.get().copied().unwrap_or(false) {
        (
            border_detail(flat, scale_factor, size),
            cached_corners(
                engine,
                quad,
                background,
                css,
                transformation,
                border_detail(flat, 1.0, size),
            ),
        )
    } else {
        (1.0, Vec::new())
    };
    if detail <= 1.0 {
        let Some((picture, x, y)) = drawn_upright(engine, quad, background, css, transformation)
        else {
            return true;
        };
        let place = tiny_skia::Transform::from_translate(x, y).post_concat(flat);
        let mut rest = clip.clone();
        if let Some(back) = flat.invert() {
            leave_corners(&mut rest, &corners, back, flat);
        }
        pixels.draw_pixmap(
            0,
            0,
            picture.as_ref(),
            &tiny_skia::PixmapPaint {
                quality: tiny_skia::FilterQuality::Bilinear,
                ..tiny_skia::PixmapPaint::default()
            },
            place,
            Some(&rest),
        );
        if !corners.is_empty()
            && let Some(back) = flat.invert()
        {
            let local = quad.bounds * transformation;
            sample_smoothed(None, &corners, 1.0, local, back, flat, pixels, clip);
        }
        return true;
    }
    let transformation = Transformation::scale(detail) * transformation;
    let Some((mut picture, x, y)) = drawn_upright(engine, quad, background, css, transformation)
    else {
        return true;
    };
    // The cached pieces reach to the box's edge, and the edge itself is
    // smoothed where it lands rather than in the picture.
    let local = quad.bounds * transformation;
    stretch_edges(
        &mut picture,
        local.x - x,
        local.y - y,
        local.width,
        local.height,
    );
    let place = tiny_skia::Transform::from_scale(1.0 / detail, 1.0 / detail).post_concat(flat);
    if let Some(back) = place.invert() {
        sample_smoothed(
            Some((&picture, x, y)),
            &corners,
            detail,
            local,
            back,
            place,
            pixels,
            clip,
        );
    }
    true
}

/// Clears from `mask` the pixels whose centre lands in one of `corners`,
/// which `back` takes the canvas's pixels to and `place` from.
fn leave_corners(
    mask: &mut tiny_skia::Mask,
    corners: &[Corner],
    back: tiny_skia::Transform,
    place: tiny_skia::Transform,
) {
    let width = mask.width() as usize;
    let height = mask.height() as usize;
    let data = mask.data_mut();
    for corner in corners {
        let over = corner.reach;
        let Some(rect) = tiny_skia::Rect::from_xywh(over.x, over.y, over.width, over.height) else {
            continue;
        };
        let Some(path) = tiny_skia::PathBuilder::from_rect(rect).transform(place) else {
            continue;
        };
        let bounds = path.bounds();
        let (x0, y0) = (
            bounds.left().floor().max(0.0),
            bounds.top().floor().max(0.0),
        );
        let x1 = (bounds.right().ceil() as usize).min(width);
        let y1 = (bounds.bottom().ceil() as usize).min(height);
        for py in y0 as usize..y1 {
            for px in x0 as usize..x1 {
                if corner.holds(back, px, py) {
                    data[py * width + px] = 0;
                }
            }
        }
    }
}

/// A corner of a border cached in a picture of its own: the picture and the
/// box it is stretched over, in the lengths the quad was drawn at.
struct Corner {
    picture: tiny_skia::Pixmap,
    over: Rectangle,
    /// The box with the smoothed edge past its outer sides.
    reach: Rectangle,
}

impl Corner {
    /// Whether the centre of the canvas's pixel at `(x, y)`, taken back to
    /// the quad's lengths by `back`, falls in the corner.
    fn holds(&self, back: tiny_skia::Transform, x: usize, y: usize) -> bool {
        let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
        let u = back.sx * cx + back.kx * cy + back.tx;
        let v = back.ky * cx + back.sy * cy + back.ty;
        self.contains(u, v)
    }

    fn contains(&self, u: f32, v: f32) -> bool {
        let over = self.reach;
        u >= over.x && u < over.x + over.width && v >= over.y && v < over.y + over.height
    }
}

/// The rounded corners of a quad drawn through `transformation`, each as
/// WebRender caches it: drawn at the same scale into a picture a whole
/// number of pixels across, which is then stretched over the corner's box,
/// as large as its radius or the side it meets.
fn cached_corners(
    engine: &mut Engine,
    quad: &Quad,
    background: &Background,
    css: crate::core::css::Only<bool>,
    transformation: Transformation,
    fine: f32,
) -> Vec<Corner> {
    let Some((across, down)) = engine.css_axes else {
        return Vec::new();
    };
    if fine <= 1.0 || quad.border.color.a <= 0.0 || quad.border.dash.is_some() {
        return Vec::new();
    }
    let transformation = Transformation::scale(fine) * transformation;
    let local = quad.bounds * transformation;
    let scale = transformation.scale_factor();
    let [top, right, bottom, left] = quad.border.widths();
    let most = quad.bounds.width.min(quad.bounds.height) / 2.0;
    let radii = <[f32; 4]>::from(quad.border.radius).map(|radius| radius.min(most));
    let sides = [(left, top), (right, top), (right, bottom), (left, bottom)];
    let mut corners = Vec::new();
    for (index, (radius, (h, v))) in radii.into_iter().zip(sides).enumerate() {
        if radius <= 0.0 || h <= 0.0 || v <= 0.0 {
            continue;
        }
        let width = direct::whole_radius(radius, h, across).max(h) * scale;
        let height = direct::whole_radius(radius, v, down).max(v) * scale;
        let (columns, rows) = (width.round().max(1.0), height.round().max(1.0));
        let (right_side, bottom_side) = (index == 1 || index == 2, index >= 2);
        let over = Rectangle::new(
            crate::core::Point::new(
                if right_side {
                    local.x + local.width - width
                } else {
                    local.x
                },
                if bottom_side {
                    local.y + local.height - height
                } else {
                    local.y
                },
            ),
            Size::new(width, height),
        ) * Transformation::scale(1.0 / fine);
        // Its outer corner on the picture's corner, at the scale of the rest.
        let (x, y) = (
            if right_side {
                local.x + local.width - columns
            } else {
                local.x
            },
            if bottom_side {
                local.y + local.height - rows
            } else {
                local.y
            },
        );
        let Some(mut picture) = tiny_skia::Pixmap::new(columns as u32, rows as u32) else {
            continue;
        };
        let Some(mut mask) = tiny_skia::Mask::new(columns as u32, rows as u32) else {
            continue;
        };
        mask.invert();
        engine.draw_quad(
            quad,
            background,
            Transformation::translate(-x, -y) * transformation,
            &mut picture.as_mut(),
            &mask,
            Rectangle::with_size(Size::new(columns, rows)),
            false,
            None,
            css,
            None,
        );
        // Past its outer sides, as far as any smoothing reaches.
        let past = 4.0 / fine;
        let reach = Rectangle {
            x: over.x - if right_side { 0.0 } else { past },
            y: over.y - if bottom_side { 0.0 } else { past },
            width: over.width + past,
            height: over.height + past,
        };
        corners.push(Corner {
            picture,
            over,
            reach,
        });
    }
    corners
}

/// Puts down a picture whose corner is at `(x, y)` before `place`, sampling
/// it bilinearly, and smooths the edge of the box `local` it holds where it
/// lands, as WebRender smooths the edge of a transformed piece.
#[allow(clippy::too_many_arguments)]
fn sample_smoothed(
    picture: Option<(&tiny_skia::Pixmap, f32, f32)>,
    corners: &[Corner],
    detail: f32,
    local: Rectangle,
    back: tiny_skia::Transform,
    place: tiny_skia::Transform,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    mask: &tiny_skia::Mask,
) {
    let Some(rect) = tiny_skia::Rect::from_xywh(local.x, local.y, local.width, local.height) else {
        return;
    };
    let Some(path) = tiny_skia::PathBuilder::from_rect(rect).transform(place) else {
        return;
    };
    let frame = Rectangle::with_size(Size::new(pixels.width() as f32, pixels.height() as f32));
    let Some(shown) = rectangle(path.bounds()).expand(1.0).intersection(&frame) else {
        return;
    };
    // How far one pixel reaches along each of the picture's axes, as a
    // shader's fwidth.
    let (reach_u, reach_v) = (back.sx.abs() + back.kx.abs(), back.ky.abs() + back.sy.abs());
    let texel = |picture: &tiny_skia::Pixmap, i: i32, j: i32| -> [f32; 4] {
        let (w, h) = (picture.width() as i32, picture.height() as i32);
        let c = picture.pixels()[(j.clamp(0, h - 1) * w + i.clamp(0, w - 1)) as usize];
        [c.red(), c.green(), c.blue(), c.alpha()].map(f32::from)
    };
    let width = pixels.width() as usize;
    let coverage = mask.data();
    let out = pixels.pixels_mut();
    for py in shown.y.floor() as usize..(shown.y + shown.height).ceil() as usize {
        for px in shown.x.floor() as usize..(shown.x + shown.width).ceil() as usize {
            let index = py * width + px;
            let cover = f32::from(coverage[index]) / 255.0;
            if cover <= 0.0 {
                continue;
            }
            let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
            let u = back.sx * cx + back.kx * cy + back.tx;
            let v = back.ky * cx + back.sy * cy + back.ty;
            // The distance outside the box on each axis, negative inside, in
            // pixels on the canvas, smoothed as WebRender's
            // rectangle_aa_fragment does.
            let (dx, dy) = (
                (local.x - u).max(u - local.x - local.width) / reach_u,
                (local.y - v).max(v - local.y - local.height) / reach_v,
            );
            let edge = (0.5 - dx.max(dy)).clamp(0.0, 1.0);
            if edge <= 0.0 {
                continue;
            }
            // A pixel whose centre falls in a cached corner takes it from
            // that corner's own picture, its texels stretched over the box.
            let (bu, bv) = (u / detail, v / detail);
            let (source, u, v) = match (
                corners.iter().find(|corner| corner.contains(bu, bv)),
                picture,
            ) {
                (Some(corner), _) => (
                    &corner.picture,
                    (bu - corner.over.x) * corner.picture.width() as f32 / corner.over.width - 0.5,
                    (bv - corner.over.y) * corner.picture.height() as f32 / corner.over.height
                        - 0.5,
                ),
                (None, Some((picture, x, y))) => (picture, u - x - 0.5, v - y - 0.5),
                (None, None) => continue,
            };
            let (i, j) = (u.floor(), v.floor());
            let (fu, fv) = (u - i, v - j);
            let (i, j) = (i as i32, j as i32);
            let [a, b, c, d] = [
                texel(source, i, j),
                texel(source, i + 1, j),
                texel(source, i, j + 1),
                texel(source, i + 1, j + 1),
            ];
            let mut color = [0.0; 4];
            for k in 0..4 {
                color[k] = ((a[k] * (1.0 - fu) + b[k] * fu) * (1.0 - fv)
                    + (c[k] * (1.0 - fu) + d[k] * fu) * fv)
                    * cover
                    * edge;
            }
            if color[3] <= 0.0 {
                continue;
            }
            let under = out[index];
            let keep = 1.0 - color[3] / 255.0;
            let blend =
                |top: f32, below: u8| (top + f32::from(below) * keep).round().min(255.0) as u8;
            let alpha = blend(color[3], under.alpha());
            if let Some(pixel) = tiny_skia::PremultipliedColorU8::from_rgba(
                blend(color[0], under.red()).min(alpha),
                blend(color[1], under.green()).min(alpha),
                blend(color[2], under.blue()).min(alpha),
                alpha,
            ) {
                out[index] = pixel;
            }
        }
    }
}

/// Repeats the outermost whole rows and columns of a box drawn into a
/// picture at `(left, top)`, `width` by `height`, out to the picture's edge.
fn stretch_edges(picture: &mut tiny_skia::Pixmap, left: f32, top: f32, width: f32, height: f32) {
    let (w, h) = (picture.width() as usize, picture.height() as usize);
    if w == 0 || h == 0 {
        return;
    }
    let first_x = (left.ceil() as usize).min(w - 1);
    let last_x = (((left + width).floor() as usize).max(first_x + 1) - 1).min(w - 1);
    let first_y = (top.ceil() as usize).min(h - 1);
    let last_y = (((top + height).floor() as usize).max(first_y + 1) - 1).min(h - 1);
    let texels = picture.pixels_mut();
    for row in 0..h {
        let line = &mut texels[row * w..(row + 1) * w];
        let (start, end) = (line[first_x], line[last_x]);
        line[..first_x].fill(start);
        line[last_x + 1..].fill(end);
    }
    for row in 0..first_y {
        texels.copy_within(first_y * w..(first_y + 1) * w, row * w);
    }
    for row in last_y + 1..h {
        texels.copy_within(last_y * w..(last_y + 1) * w, row * w);
    }
}

/// How many times finer than the device's pixels Firefox draws a border it
/// puts down through `flat`: WebRender caches it at the larger of the
/// matrix's two scales, each rounded to a power of two, per CSS pixel, and
/// at most 2048 pixels across; never coarser than the device. `size` is the
/// box in device pixels.
fn border_detail(flat: tiny_skia::Transform, scale_factor: f32, size: Size) -> f32 {
    let major = flat.sx.hypot(flat.ky);
    let det = (flat.sx * flat.sy - flat.kx * flat.ky).abs();
    if major <= 0.0 || det <= 0.0 {
        return 1.0;
    }
    let power = |scale: f32| {
        let (scale, inverse) = if scale < 1.0 {
            (1.0 / scale, true)
        } else {
            (scale, false)
        };
        let power = scale.log2();
        let power = if (power - power.round()).abs() < 1.0e-5 {
            power.round()
        } else if inverse {
            power.floor()
        } else {
            power.ceil()
        };
        let scale = power.exp2();
        if inverse { 1.0 / scale } else { scale }
    };
    let cached = power(major).max(power(det / major)) / scale_factor;
    let most = 2048.0 / size.width.max(size.height);
    cached.min(most).max(1.0)
}

/// The corners of a quad drawn upright through `flat`, on the canvas's whole
/// pixels, when a browser caches them finer than those pixels: as large as
/// the corner's radius or the side it meets, whichever is larger.
fn stretched_corners(
    quad: &Quad,
    transformation: Transformation,
    flat: tiny_skia::Transform,
) -> Option<[tiny_skia::Rect; 4]> {
    let local = quad.bounds * transformation;
    if border_detail(flat, 1.0, local.size()) <= 1.0 {
        return None;
    }
    let scale = transformation.scale_factor();
    let (across, down) = (flat.sx.abs() * scale, flat.sy.abs() * scale);
    let [top, right, bottom, left] = quad.border.widths();
    let most = quad.bounds.width.min(quad.bounds.height) / 2.0;
    let radii = <[f32; 4]>::from(quad.border.radius).map(|radius| radius.min(most));
    let sides = [(left, top), (right, top), (right, bottom), (left, bottom)];
    let mut corners = [tiny_skia::Rect::from_xywh(0.0, 0.0, 1.0, 1.0)?; 4];
    for (index, (radius, (h, v))) in radii.into_iter().zip(sides).enumerate() {
        let width = direct::whole_radius(radius, h, across).max(h) * scale;
        let height = direct::whole_radius(radius, v, down).max(v) * scale;
        let x = if index == 0 || index == 3 {
            local.x
        } else {
            local.x + local.width - width
        };
        let y = if index < 2 {
            local.y
        } else {
            local.y + local.height - height
        };
        let mut corner = [
            tiny_skia::Point::from_xy(x, y),
            tiny_skia::Point::from_xy(x + width, y + height),
        ];
        flat.map_points(&mut corner);
        corners[index] = tiny_skia::Rect::from_ltrb(
            corner[0].x.min(corner[1].x).round(),
            corner[0].y.min(corner[1].y).round(),
            corner[0].x.max(corner[1].x).round(),
            corner[0].y.max(corner[1].y).round(),
        )?;
    }
    Some(corners)
}

/// Whether a browser draws a quad under a rotation, skew or perspective from
/// pieces it rendered upright: a rounded border without a shadow.
fn upright_pieces(quad: &Quad) -> bool {
    let rounded = <[f32; 4]>::from(quad.border.radius)
        .iter()
        .any(|radius| *radius > 0.0);
    let bordered = quad.border.widths().iter().any(|width| *width > 0.0);
    rounded && bordered && quad.shadow.color.a <= 0.0
}

/// A quad drawn upright through `transformation` into a picture of its own,
/// a pixel larger all round, with where the picture's corner is.
fn drawn_upright(
    engine: &mut Engine,
    quad: &Quad,
    background: &Background,
    css: crate::core::css::Only<bool>,
    transformation: Transformation,
) -> Option<(tiny_skia::Pixmap, f32, f32)> {
    let local = quad.bounds * transformation;
    let (x, y) = (local.x - 1.0, local.y - 1.0);
    let width = (local.width + 2.0).ceil();
    let height = (local.height + 2.0).ceil();
    let mut picture = tiny_skia::Pixmap::new(width as u32, height as u32)?;
    let mut mask = tiny_skia::Mask::new(width as u32, height as u32)?;
    mask.fill_path(
        &tiny_skia::PathBuilder::from_rect(tiny_skia::Rect::from_xywh(0.0, 0.0, width, height)?),
        tiny_skia::FillRule::Winding,
        false,
        identity(),
    );
    engine.draw_quad(
        quad,
        background,
        Transformation::translate(-x, -y) * transformation,
        &mut picture.as_mut(),
        &mask,
        Rectangle::new(crate::core::Point::ORIGIN, Size::new(width, height)),
        false,
        None,
        css,
        None,
    );
    Some((picture, x, y))
}

/// Puts down a picture whose corner is at `(x, y)` before `warp`, sampling
/// it bilinearly at where each pixel's centre lands back, or, outside
/// `outline`, at the nearest pixel centre inside it: a pixel the outline
/// only partly covers takes the colour just inside, and the mask alone
/// smooths it.
#[allow(clippy::too_many_arguments)]
fn sample_through(
    picture: &tiny_skia::Pixmap,
    x: f32,
    y: f32,
    outline: Option<&(Rectangle, Outline)>,
    corners: &[Rectangle; 4],
    pixels: &mut tiny_skia::PixmapMut<'_>,
    mask: &tiny_skia::Mask,
    bounds: Rectangle,
    warp: &Warp,
) {
    let local = Rectangle::new(
        crate::core::Point::new(x, y),
        Size::new(picture.width() as f32, picture.height() as f32),
    );
    let Some(path) = through(&engine::rounded_rectangle(local, [0.0; 4]), &warp.map) else {
        return;
    };
    let frame = Rectangle::with_size(Size::new(pixels.width() as f32, pixels.height() as f32));
    let Some(shown) = rectangle(path.bounds())
        .intersection(&bounds)
        .and_then(|shown| shown.intersection(&frame))
    else {
        return;
    };
    let (w, h) = (picture.width() as i32, picture.height() as i32);
    let texels = picture.pixels();
    let texel = |i: i32, j: i32| -> [f32; 4] {
        if i < 0 || j < 0 || i >= w || j >= h {
            return [0.0; 4];
        }
        let c = texels[(j * w + i) as usize];
        [c.red(), c.green(), c.blue(), c.alpha()].map(f32::from)
    };
    let width = pixels.width() as usize;
    let coverage = mask.data();
    let out = pixels.pixels_mut();
    for py in shown.y.floor() as usize..(shown.y + shown.height).ceil() as usize {
        for px in shown.x.floor() as usize..(shown.x + shown.width).ceil() as usize {
            let index = py * width + px;
            let mut cover = f32::from(coverage[index]) / 255.0;
            if let Some((_, sides)) = outline {
                cover *= sides.coverage(px as f32 + 0.5, py as f32 + 0.5);
            }
            if cover <= 0.0 {
                continue;
            }
            let centre = [px as f32 + 0.5, py as f32 + 0.5];
            // A corner is a piece a browser draws apart and stretches.
            let spread = warp.back.map(centre).is_some_and(|[u, v]| {
                !corners
                    .iter()
                    .any(|corner| corner.contains(crate::core::Point::new(u, v)))
            });
            let mut color = [0.0; 4];
            let mut count = 0.0;
            let samples: Vec<[f32; 2]> = if spread {
                warp.back.samples(centre[0], centre[1]).collect()
            } else {
                vec![centre]
            };
            for at in samples {
                let Some([u, v]) = warp.back.map(at) else {
                    continue;
                };
                let (u, v) = match outline {
                    Some((outline, _)) => (
                        inside(u, outline.x, outline.width, x),
                        inside(v, outline.y, outline.height, y),
                    ),
                    None => (u, v),
                };
                let (u, v) = (u - x - 0.5, v - y - 0.5);
                let (i, j) = (u.floor(), v.floor());
                let (fu, fv) = (u - i, v - j);
                let (i, j) = (i as i32, j as i32);
                let [a, b, c, d] = [
                    texel(i, j),
                    texel(i + 1, j),
                    texel(i, j + 1),
                    texel(i + 1, j + 1),
                ];
                for k in 0..4 {
                    color[k] += (a[k] * (1.0 - fu) + b[k] * fu) * (1.0 - fv)
                        + (c[k] * (1.0 - fu) + d[k] * fu) * fv;
                }
                count += 1.0;
            }
            if count == 0.0 {
                continue;
            }
            let color = color.map(|value| value / count * cover);
            if color[3] <= 0.0 {
                continue;
            }
            let under = out[index];
            let keep = 1.0 - color[3] / 255.0;
            let blend =
                |top: f32, below: u8| (top + f32::from(below) * keep).round().min(255.0) as u8;
            let alpha = blend(color[3], under.alpha());
            if let Some(pixel) = tiny_skia::PremultipliedColorU8::from_rgba(
                blend(color[0], under.red()).min(alpha),
                blend(color[1], under.green()).min(alpha),
                blend(color[2], under.blue()).min(alpha),
                alpha,
            ) {
                out[index] = pixel;
            }
        }
    }
}

/// The corners of a quad's rounded border, through `transformation`, as a
/// browser cuts them: as wide as the radius or the side, whichever is more.
fn corner_pieces(quad: &Quad, transformation: Transformation) -> [Rectangle; 4] {
    let local = quad.bounds * transformation;
    let scale = transformation.scale_factor();
    let [top, right, bottom, left] = quad.border.widths().map(|width| width * scale);
    let radii = <[f32; 4]>::from(quad.border.radius).map(|radius| radius * scale);
    let rounded = radii.iter().any(|radius| *radius > 0.0);
    let (x0, y0) = (local.x, local.y);
    let (x1, y1) = (local.x + local.width, local.y + local.height);
    let piece = |radius: f32, across: f32, down: f32, right: bool, bottom: bool| {
        if !rounded {
            return Rectangle::new(crate::core::Point::ORIGIN, Size::ZERO);
        }
        let size = Size::new(radius.max(across), radius.max(down));
        let x = if right { x1 - size.width } else { x0 };
        let y = if bottom { y1 - size.height } else { y0 };
        Rectangle::new(crate::core::Point::new(x, y), size)
    };
    [
        piece(radii[0], left, top, false, false),
        piece(radii[1], right, top, true, false),
        piece(radii[2], right, bottom, true, true),
        piece(radii[3], left, bottom, false, true),
    ]
}

/// Draws a quad of one color through a map with perspective.
fn projected(
    quad: &Quad,
    background: &Background,
    scale_factor: f32,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    mask: &tiny_skia::Mask,
    map: &Homography,
) {
    let bounds = quad.bounds * scale_factor;
    let half = bounds.width.min(bounds.height) / 2.0;
    let radii = <[f32; 4]>::from(quad.border.radius * scale_factor).map(|r| r.min(half));
    let fill = |path: tiny_skia::Path, color, pixels: &mut tiny_skia::PixmapMut<'_>| {
        if let Some(path) = through(&path, map) {
            pixels.fill_path(
                &crate::curve::fine(&path, identity()),
                &tiny_skia::Paint {
                    shader: tiny_skia::Shader::SolidColor(engine::into_color(color)),
                    anti_alias: true,
                    ..tiny_skia::Paint::default()
                },
                tiny_skia::FillRule::EvenOdd,
                identity(),
                Some(mask),
            );
        }
    };
    if let Background::Color(color) = background
        && color.a > 0.0
    {
        fill(engine::rounded_rectangle(bounds, radii), *color, pixels);
    }
    let widths = quad
        .border
        .widths()
        .map(|width| engine::snap_border_width(width, scale_factor) * scale_factor);
    if widths.iter().any(|width| *width > 0.0) && quad.border.color.a > 0.0 {
        fill(
            engine::border_ring(bounds, radii, widths),
            quad.border.color,
            pixels,
        );
    }
}
