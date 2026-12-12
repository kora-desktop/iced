//! The gradients tiny-skia cannot draw, worked out pixel by pixel as the
//! shaders of `iced_wgpu` do.
use crate::core::css;
use crate::core::gradient::{ColorStop, Conic, Gradient, Mix, Mode, Tile};
use crate::core::{Color, Point, Rectangle, Size, Transformation, Vector};

use std::f32::consts::{FRAC_PI_2, PI, TAU};

/// The colors of a gradient, and where they go.
pub struct Sampled {
    pixmap: tiny_skia::Pixmap,
    /// From a pixel to the quad's own coordinates.
    transform: tiny_skia::Transform,
    /// Whether its pixels are the canvas's own, worked out through a warp.
    on_canvas: bool,
}

impl Sampled {
    /// Its pixels as a shader, `smooth` when they do not land on whole pixels.
    pub fn shader(&self, smooth: bool) -> tiny_skia::Shader<'_> {
        tiny_skia::Pattern::new(
            self.pixmap.as_ref(),
            tiny_skia::SpreadMode::Pad,
            if smooth && !self.on_canvas {
                tiny_skia::FilterQuality::Bilinear
            } else {
                tiny_skia::FilterQuality::Nearest
            },
            1.0,
            self.transform,
        )
    }
}

/// Works out a gradient over the part of `bounds` that shows, for a quad that was
/// `placed` before it moved to whole pixels, and that lands on the canvas
/// through `warp`, if any, clipped there to `clip`. Returns `None` if
/// tiny-skia can draw it, none of it shows, or the `css` feature is off.
pub fn sample(
    gradient: &Gradient,
    bounds: Rectangle,
    placed: Rectangle,
    snap: bool,
    transformation: Transformation,
    warp: Option<tiny_skia::Transform>,
    clip: Rectangle,
    css: bool,
) -> Option<Sampled> {
    if !css::ENABLED {
        return None;
    }
    let Mode {
        repeat,
        mix,
        clockwise,
        premultiplied,
        tile,
        ..
    } = gradient.mode();
    let stretch = gradient.mode().stretch();
    let stops = match gradient {
        Gradient::Linear(linear) => &linear.stops,
        Gradient::Radial(radial) => &radial.stops,
        Gradient::Conic(conic) => &conic.stops,
    };
    let special = repeat || mix != Mix::Rgb;
    let fades = || {
        let alpha = |stop: &ColorStop| stop.color.a;
        let mut stops = stops.iter().flatten().map(alpha);
        stops
            .next()
            .is_some_and(|first| stops.any(|other| other != first))
    };
    if !special
        && !matches!(gradient, Gradient::Conic(_))
        && (!premultiplied || !fades())
        && tile.is_none()
        && stretch == Vector::new(1.0, 1.0)
    {
        return None;
    }

    // A browser repeats a tile for each pixel of the canvas, so the seams of
    // turned tiles stay sharp; they are worked out there.
    let through = warp.filter(|_| tile.is_some());
    let drawn = bounds * transformation;
    let to_quad = match through {
        Some(warp) => crate::engine::into_transform(transformation)
            .post_concat(warp)
            .invert()?,
        None => crate::engine::into_transform(transformation.inverse()),
    };
    // Past the edges, for what antialiasing touches.
    let shown = match (through, warp) {
        (Some(warp), _) => crate::engine::warped_bounds(drawn, warp)?
            .expand(1.0)
            .intersection(&clip.expand(1.0))?,
        (None, Some(_)) => drawn.expand(1.0),
        (None, None) => drawn.expand(1.0).intersection(&clip.expand(1.0))?,
    };
    let (left, top) = (shown.x.floor(), shown.y.floor());
    let width = ((shown.x + shown.width).ceil() - left) as u32;
    let height = ((shown.y + shown.height).ceil() - top) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;

    let stops: Vec<ColorStop> = stops.iter().copied().flatten().collect();
    let scale = transformation.scale_factor();
    let copies = crate::graphics::gradient::copies(gradient, placed);
    let size = tile.map(|tile| tile.bounds.size());
    let tile = tile.map(|tile| first_tile(tile, bounds, placed, snap, scale));
    // A browser moves a CSS box's corner, and its tiles, to whole pixels but
    // lays its gradient out on the box's, or the tile's, own size.
    let frame = if css {
        Rectangle::new(bounds.position(), placed.size())
    } else {
        bounds
    };
    let place = along(
        gradient,
        tile.zip(size).map_or(frame, |(tile, size)| {
            if css {
                Rectangle::new(tile.bounds.position(), size)
            } else {
                tile.bounds
            }
        }),
        stretch,
        css,
    );
    let in_tile = |point: Point| {
        let Some(tile) = tile else {
            return Some(point);
        };
        let (corner, size) = (tile.bounds.position(), tile.bounds.size());
        let x = (point.x - corner.x).rem_euclid(tile.step.width.max(size.width));
        let y = (point.y - corner.y).rem_euclid(tile.step.height.max(size.height));
        (x < size.width && y < size.height).then_some(Point::new(corner.x + x, corner.y + y))
    };
    let wheel = matches!(gradient, Gradient::Conic(_)) && !clockwise && !special;
    // Neighbouring pixels often sit at the same place along the gradient, as along a
    // row of a vertical one: they take the color worked out last.
    let last = std::cell::Cell::new((f32::NAN, [0.0; 4]));
    let color = |point: Point| {
        let at = place(point);
        let (was, color) = last.get();
        if at.to_bits() == was.to_bits() {
            return color;
        }
        let color = if wheel {
            on_wheel(&stops, at)
        } else {
            color_at(&stops, at, repeat, mix)
        };
        last.set((at, color));
        color
    };
    // Browsers draw such a tile once, into whole pixels, and stretch that.
    let texels = tile
        .filter(|tile| crate::graphics::gradient::smoothed(copies, tile.bounds.size() * scale))
        .map(|tile| {
            let texels = |length: f32| (length * scale).round().max(1.0);
            (tile, texels(tile.bounds.width), texels(tile.bounds.height))
        });

    for (index, pixel) in pixmap.pixels_mut().iter_mut().enumerate() {
        let x = left + (index as u32 % width) as f32 + 0.5;
        let y = top + (index as u32 / width) as f32 + 0.5;
        let mut at = [tiny_skia::Point::from_xy(x, y)];
        to_quad.map_points(&mut at);
        let Some(point) = in_tile(Point::new(at[0].x, at[0].y)) else {
            continue;
        };
        let [r, g, b, a] = match texels {
            None => color(point),
            Some((tile, across, down)) => {
                let taps = |from: f32, length: f32, texels: f32| {
                    let at = ((from / length) * texels).clamp(0.5, texels - 0.5) - 0.5;
                    let first = at.floor();
                    let second = (first + 1.0).min(texels - 1.0);
                    ((first + 0.5) / scale, (second + 0.5) / scale, at - first)
                };
                let corner = tile.bounds.position();
                let (left, right, across) = taps(point.x - corner.x, tile.bounds.width, across);
                let (top, bottom, down) = taps(point.y - corner.y, tile.bounds.height, down);
                let at = |x: f32, y: f32| color(Point::new(corner.x + x, corner.y + y));
                let (a, b) = (at(left, top), at(right, top));
                let (c, d) = (at(left, bottom), at(right, bottom));
                std::array::from_fn(|i| {
                    lerp(lerp(a[i], b[i], across), lerp(c[i], d[i], across), down)
                })
            }
        };
        let a = byte(a);

        // The pixels have blue first.
        if let Some(color) = tiny_skia::PremultipliedColorU8::from_rgba(
            byte(b).min(a),
            byte(g).min(a),
            byte(r).min(a),
            a,
        ) {
            *pixel = color;
        }
    }

    Some(Sampled {
        pixmap,
        transform: tiny_skia::Transform::from_translate(left, top).post_concat(to_quad),
        on_canvas: through.is_some(),
    })
}

/// A channel from 0 to 1 as a byte, rounded half away from zero as `f32::round` does,
/// without the call to `roundf` that costs most of a pixel where the processor has no
/// rounding instruction.
fn byte(value: f32) -> u8 {
    let scaled = value * 255.0;
    // `as` cuts toward zero, and saturates; NaN becomes 0 as `round` then `as` makes it.
    let whole = scaled as i32;
    let rounded = if scaled - whole as f32 >= 0.5 {
        whole.saturating_add(1)
    } else {
        whole
    };
    rounded.clamp(0, 255) as u8
}

/// The first tile that shows on a quad that moved from `placed` to `bounds`: it
/// starts on a whole pixel, and the tiles stretch to end on the quad's edge.
fn first_tile(tile: Tile, bounds: Rectangle, placed: Rectangle, snap: bool, scale: f32) -> Tile {
    let along = |start: f32, length: f32, step: f32, from: f32, size: f32, end: f32| {
        let step = step.max(length);
        let first = start + ((from - start) / step + 1.0e-4).floor() * step;
        if !snap {
            return (first, length, step);
        }
        let snapped = (first * scale + 0.501).floor() / scale;
        let grown = (end - snapped) / (from + size - first).max(1.0e-4);
        (snapped, length * grown, length * grown + step - length)
    };
    let (x, width, across) = along(
        tile.bounds.x,
        tile.bounds.width,
        tile.step.width,
        placed.x,
        placed.width,
        bounds.x + bounds.width,
    );
    let (y, height, down) = along(
        tile.bounds.y,
        tile.bounds.height,
        tile.step.height,
        placed.y,
        placed.height,
        bounds.y + bounds.height,
    );

    Tile {
        bounds: Rectangle::new(Point::new(x, y), Size::new(width, height)),
        step: Size::new(across, down),
    }
}

/// How far along a gradient each point is.
fn along(
    gradient: &Gradient,
    bounds: Rectangle,
    stretch: Vector,
    css: bool,
) -> Box<dyn Fn(Point) -> f32> {
    let stretched = move |point: Point| {
        Point::new(
            bounds.x + (point.x - bounds.x) * stretch.x,
            bounds.y + (point.y - bounds.y) * stretch.y,
        )
    };
    let part = |center: Point| {
        stretched(Point::new(
            bounds.x + center.x * bounds.width,
            bounds.y + center.y * bounds.height,
        ))
    };

    match *gradient {
        Gradient::Linear(linear) => {
            let (start, end) = linear.angle.to_distance(&bounds);
            let (start, end) = (stretched(start), stretched(end));
            let line = end - start;
            let length = (line.x * line.x + line.y * line.y).max(f32::EPSILON);
            Box::new(move |point| {
                let from = point - start;
                (from.x * line.x + from.y * line.y) / length
            })
        }
        Gradient::Radial(radial) => {
            let center = part(radial.center);
            let x = (radial.radius_x * bounds.width * stretch.x).max(f32::EPSILON);
            let y = (radial.radius_y * bounds.height * stretch.y).max(f32::EPSILON);
            Box::new(move |point| ((point.x - center.x) / x).hypot((point.y - center.y) / y))
        }
        Gradient::Conic(Conic { center, angle, .. }) => {
            let center = part(center);
            let clockwise = gradient.mode().clockwise;
            Box::new(move |point| {
                let from = point - center;
                let y = if clockwise { from.y } else { -from.y };
                let turn = if css {
                    browser_atan2(y, from.x)
                } else {
                    y.atan2(from.x)
                };
                ((turn - angle.0) / TAU).rem_euclid(1.0)
            })
        }
    }
}

/// The arctangent Firefox turns its conic gradients with: a polynomial that is
/// a little off, which decides the pixels right on a hard stop's ray.
fn browser_atan2(y: f32, x: f32) -> f32 {
    let (ax, ay) = (x.abs(), y.abs());
    if ax.max(ay) == 0.0 {
        return 0.0;
    }
    let slope = ax.min(ay) / ax.max(ay);
    let s2 = slope * slope;
    let r = ((-0.046_496_475 * s2 + 0.159_314_22) * s2 - 0.327_622_76) * s2 * slope + slope;
    let r = if ay > ax { FRAC_PI_2 - r } else { r };
    let r = if x < 0.0 { PI - r } else { r };
    if y < 0.0 { -r } else { r }
}

/// The premultiplied color of a gradient.
fn color_at(stops: &[ColorStop], at: f32, repeat: bool, mix: Mix) -> [f32; 4] {
    let (Some(first), Some(last)) = (stops.first(), stops.last()) else {
        return [0.0; 4];
    };
    // A pixel right on a hard stop takes the color before it, as in browsers.
    let at = if repeat { at } else { at - 2.0e-6 };
    let length = last.offset - first.offset;
    let at = if repeat && length > 0.0 {
        first.offset + (at - first.offset).rem_euclid(length)
    } else {
        at
    };

    if at <= first.offset {
        return premultiplied(first.color);
    }
    stops
        .windows(2)
        .find(|pair| pair[0].offset <= at && at < pair[1].offset)
        .map_or(premultiplied(last.color), |pair| {
            let factor = (at - pair[0].offset) / (pair[1].offset - pair[0].offset);
            mixed(pair[0].color, pair[1].color, factor, mix)
        })
}

/// The premultiplied color of a conic gradient that goes back to its first
/// stop.
fn on_wheel(stops: &[ColorStop], at: f32) -> [f32; 4] {
    let (Some(first), Some(last)) = (stops.first(), stops.last()) else {
        return [0.0; 4];
    };
    if at >= last.offset || at <= first.offset {
        let length = (1.0 - last.offset + first.offset).max(f32::EPSILON);
        let past = (at - last.offset).rem_euclid(1.0);
        return mixed(last.color, first.color, (past / length).min(1.0), Mix::Rgb);
    }
    stops
        .windows(2)
        .find(|pair| pair[0].offset <= at && at <= pair[1].offset)
        .map_or([0.0; 4], |pair| {
            let length = (pair[1].offset - pair[0].offset).max(f32::EPSILON);
            let t = ((at - pair[0].offset) / length).clamp(0.0, 1.0);
            let eased = t * t * (3.0 - 2.0 * t);
            mixed(pair[0].color, pair[1].color, eased, Mix::Rgb)
        })
}

fn premultiplied(color: Color) -> [f32; 4] {
    [
        color.r * color.a,
        color.g * color.a,
        color.b * color.a,
        color.a,
    ]
}

fn lerp(from: f32, to: f32, factor: f32) -> f32 {
    from + (to - from) * factor
}

fn mixed(from: Color, to: Color, factor: f32, mix: Mix) -> [f32; 4] {
    if mix == Mix::Rgb {
        let (from, to) = (premultiplied(from), premultiplied(to));
        return [0, 1, 2, 3].map(|i| lerp(from[i], to[i], factor));
    }

    let alpha = lerp(from.a, to.a, factor);
    // Premultiplied, mixed, and back.
    let blend = |a: f32, b: f32| lerp(a * from.a, b * to.a, factor) / alpha.max(1.0e-4);
    let (a, b) = (oklab(from), oklab(to));
    let color = if mix == Mix::Oklch {
        let chroma = [a[1].hypot(a[2]), b[1].hypot(b[2])];
        let mut hue = [a[2].atan2(a[1]), b[2].atan2(b[1])];
        // A gray has no hue of its own.
        if chroma[0] < 0.002 {
            hue[0] = hue[1];
        }
        if chroma[1] < 0.002 {
            hue[1] = hue[0];
        }
        let turn = hue[1] - hue[0];
        let hue = hue[0] + (turn - TAU * (turn / TAU).round()) * factor;
        let chroma = blend(chroma[0], chroma[1]);
        [blend(a[0], b[0]), chroma * hue.cos(), chroma * hue.sin()]
    } else {
        [0, 1, 2].map(|i| blend(a[i], b[i]))
    };

    premultiplied(from_oklab(color, alpha))
}

fn oklab(color: Color) -> [f32; 3] {
    let [r, g, b, _] = color.into_linear();
    let l = (0.412_221_47 * r + 0.536_332_5 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn from_oklab([l, a, b]: [f32; 3], alpha: f32) -> Color {
    let long = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let medium = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let short = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let unit = |value: f32| value.clamp(0.0, 1.0);

    Color::from_linear_rgba(
        unit(4.076_741_7 * long - 3.307_711_6 * medium + 0.230_969_94 * short),
        unit(-1.268_438 * long + 2.609_757_4 * medium - 0.341_319_38 * short),
        unit(-0.004_196_086_3 * long - 0.703_418_6 * medium + 1.707_614_7 * short),
        alpha,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklab_goes_there_and_back() {
        let color = Color::from_rgb(0.2, 0.5, 0.9);
        let back = from_oklab(oklab(color), 1.0);
        assert!((back.r - 0.2).abs() < 1.0e-3 && (back.g - 0.5).abs() < 1.0e-3);
        assert!((back.b - 0.9).abs() < 1.0e-3);
    }

    #[test]
    fn a_byte_rounds_as_round_does() {
        let slow = |value: f32| (value * 255.0).round().clamp(0.0, 255.0) as u8;
        for step in 0..=200_000 {
            let value = -0.01 + 1.02 * (step as f32 / 200_000.0);
            assert_eq!(byte(value), slow(value), "{value}");
        }
        // Around each half way between two bytes, where rounding turns.
        for half in 0..=255 {
            let at = (half as f32 + 0.5) / 255.0;
            for nudge in -8..=8_i32 {
                let value = f32::from_bits(at.to_bits().wrapping_add_signed(nudge));
                assert_eq!(byte(value), slow(value), "{value}");
            }
        }
        for value in [f32::NAN, f32::INFINITY, -f32::INFINITY, 9.0, -9.0] {
            assert_eq!(byte(value), slow(value), "{value}");
        }
    }

    #[test]
    fn a_repeating_gradient_starts_over() {
        let stop = |offset, color| ColorStop { offset, color };
        let stops = [stop(0.2, Color::BLACK), stop(0.4, Color::WHITE)];
        let gray = |at| color_at(&stops, at, true, Mix::Rgb)[0];
        for at in [0.1, 0.3, 0.5, 2.3] {
            assert!((gray(at) - 0.5).abs() < 1.0e-3, "{at}: {}", gray(at));
        }
    }
}
