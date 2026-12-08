//! Layers drawn straight through a group's matrix, as a browser draws a
//! transformed box, instead of into a picture that is then resampled.
use crate::core::renderer::{Panel, Quad};
use crate::core::{Background, Rectangle, Size, Transformation};
use crate::engine::{self, Engine};
use crate::graphics::group::Homography;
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
}

impl Warp {
    /// A picture drawn through `map`, clipped below to `clip` and its rounded
    /// corners, in the pixels of the canvas below or of `outer` if it is
    /// drawn directly too.
    pub fn new(
        map: Homography,
        layout: Transformation,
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
                mask.intersect_path(&path, tiny_skia::FillRule::Winding, true, identity());
                (mask, bounds)
            }
            None => {
                let mut mask = tiny_skia::Mask::new(size.0, size.1)?;
                mask.fill_path(&path, tiny_skia::FillRule::Winding, true, identity());
                (mask, clip)
            }
        };

        Some(Self {
            map,
            back,
            mask,
            bounds,
            layout,
        })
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
    let radius = layer
        .bounds_radius
        .map(|radius| <[f32; 4]>::from(radius * layout.scale_factor() * scale_factor));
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
    let mut mask = warp.mask.clone();
    mask.intersect_path(&path, tiny_skia::FillRule::Winding, true, identity());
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

    let flat = warp.flat();
    // A browser puts a box that is only moved and stretched on whole pixels.
    let upright = flat.filter(|t| t.kx == 0.0 && t.ky == 0.0 && t.sx != 0.0 && t.sy != 0.0);
    let mut panels = layer.panels().iter().peekable();
    let draw_panel = |panel, pixels: &mut tiny_skia::PixmapMut<'_>| match upright
        .filter(|t| t.sx > 0.0 && t.sy > 0.0)
    {
        Some(t) => panel::draw(
            upright_panel(panel * layout, t, scale_factor),
            scale_factor,
            pixels,
            &mask,
            bounds,
        ),
        None => panel::draw_through(
            panel * layout,
            scale_factor,
            pixels,
            &mask,
            bounds,
            &warp.map,
            &warp.back,
        ),
    };
    for (index, (quad, background)) in layer.quads.iter().enumerate() {
        while let Some((_, panel)) = panels.next_if(|(quads, _)| *quads <= index) {
            draw_panel(*panel, pixels);
        }
        match flat {
            Some(flat) => {
                let mut clip = mask.clone();
                // Drawn in the picture's own pixels, so that its background
                // keeps to them, but placed in the lengths it was laid out in.
                let quad = &match upright {
                    Some(t) => Quad {
                        bounds: upright_quad(laid(*quad, layout), t, scale_factor).bounds
                            * layout.inverse(),
                        snap: false,
                        border: landed_border(quad.border, layout, scale_factor, t.sx, t.sy),
                        ..*quad
                    },
                    // Under a rotation or skew a browser snaps nothing.
                    None => Quad {
                        snap: false,
                        border: landed_border(quad.border, layout, scale_factor, 1.0, 1.0),
                        ..*quad
                    },
                };
                if upright.is_none()
                    && textured(
                        engine,
                        quad,
                        background,
                        Transformation::scale(scale_factor) * layout,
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
                    &mut clip,
                    bounds,
                    true,
                    Some(flat),
                );
            }
            None if matches!(background, Background::Color(_))
                && quad.border.dash.is_none()
                && !upright_pieces(quad) =>
            {
                projected(
                    &laid(*quad, layout),
                    background,
                    scale_factor,
                    pixels,
                    &mask,
                    &warp.map,
                );
            }
            None => {
                let transformation = Transformation::scale(scale_factor) * layout;
                if let Some((picture, x, y)) =
                    drawn_upright(engine, quad, background, transformation)
                {
                    sample_through(&picture, x, y, pixels, &mask, bounds, warp);
                }
            }
        }
    }
    for (_, panel) in panels {
        draw_panel(*panel, pixels);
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
    transformation: Transformation,
    flat: tiny_skia::Transform,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    clip: &tiny_skia::Mask,
) -> bool {
    if !upright_pieces(quad) {
        return false;
    }
    if let Some((picture, x, y)) = drawn_upright(engine, quad, background, transformation) {
        pixels.draw_pixmap(
            0,
            0,
            picture.as_ref(),
            &tiny_skia::PixmapPaint {
                quality: tiny_skia::FilterQuality::Bilinear,
                ..tiny_skia::PixmapPaint::default()
            },
            tiny_skia::Transform::from_translate(x, y).post_concat(flat),
            Some(clip),
        );
    }
    true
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
        &mut mask,
        Rectangle::new(crate::core::Point::ORIGIN, Size::new(width, height)),
        false,
        None,
    );
    Some((picture, x, y))
}

/// Puts down a picture whose corner is at `(x, y)` before `warp`, sampling
/// it bilinearly at where each pixel's centre lands back.
fn sample_through(
    picture: &tiny_skia::Pixmap,
    x: f32,
    y: f32,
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
            let cover = f32::from(coverage[index]) / 255.0;
            if cover <= 0.0 {
                continue;
            }
            let Some([u, v]) = warp.back.map([px as f32 + 0.5, py as f32 + 0.5]) else {
                continue;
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
            let mut color = [0.0; 4];
            for k in 0..4 {
                color[k] = ((a[k] * (1.0 - fu) + b[k] * fu) * (1.0 - fv)
                    + (c[k] * (1.0 - fu) + d[k] * fu) * fv)
                    * cover;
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
                &path,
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

/// A quad in the lengths `layout` takes it to.
fn laid(mut quad: Quad, layout: Transformation) -> Quad {
    let scale = layout.scale_factor();
    quad.bounds = quad.bounds * layout;
    quad.border.width *= scale;
    quad.border.sides = quad
        .border
        .sides
        .map(|sides| sides.map(|side| side * scale));
    quad.border.radius = quad.border.radius * scale;
    quad.shadow.offset *= scale;
    quad.shadow.blur_radius *= scale;
    quad
}

/// A border whose widths, laid out on whole pixels and then stretched by
/// `sx` and `sy`, land on whole pixels again, in the quad's own lengths.
fn landed_border(
    mut border: crate::core::Border,
    layout: Transformation,
    scale_factor: f32,
    sx: f32,
    sy: f32,
) -> crate::core::Border {
    let k = scale_factor * layout.scale_factor();
    let (sx, sy) = (sx.abs(), sy.abs());
    let mut index = 0;
    border.sides = Some(border.widths().map(|width| {
        let stretch = if index % 2 == 0 { sy } else { sx };
        index += 1;
        if width <= 0.0 {
            return 0.0;
        }
        let laid = (width * k + 1.0e-3).floor().max(1.0);
        (laid * stretch).round().max(1.0) / stretch / k
    }));
    border
}

/// A panel moved and stretched by `t`, on whole pixels as a browser puts it.
fn upright_panel(mut panel: Panel, t: tiny_skia::Transform, scale_factor: f32) -> Panel {
    let k = scale_factor;
    let b = panel.bounds;
    let (x, y) = (b.x * k * t.sx + t.tx, b.y * k * t.sy + t.ty);
    panel.bounds = Rectangle {
        x: x / k,
        y: y / k,
        width: b.width * t.sx,
        height: b.height * t.sy,
    };
    panel.radii = panel
        .radii
        .map(|radius| Size::new(radius.width * t.sx, radius.height * t.sy));
    for (index, side) in panel.sides.iter_mut().enumerate() {
        let stretch = if index % 2 == 0 { t.sy } else { t.sx };
        if side.width > 0.0 {
            // Laid out on whole pixels, then stretched onto whole pixels.
            let laid = (side.width * k + 1.0e-3).floor().max(1.0);
            side.width = ((laid * stretch).round().max(1.0) + 1.0e-3) / k;
        }
    }
    panel
}

/// A quad moved and stretched by `t` onto whole pixels, back in its own
/// lengths.
fn upright_quad(mut quad: Quad, t: tiny_skia::Transform, scale_factor: f32) -> Quad {
    let k = scale_factor;
    let b = quad.bounds * k;
    let land =
        |value: f32, scale: f32, shift: f32| ((value * scale + shift).round() - shift) / scale / k;
    let (x0, y0) = (land(b.x, t.sx, t.tx), land(b.y, t.sy, t.ty));
    let (x1, y1) = (
        land(b.x + b.width, t.sx, t.tx),
        land(b.y + b.height, t.sy, t.ty),
    );
    quad.bounds = Rectangle {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    };
    quad.snap = false;
    quad
}
