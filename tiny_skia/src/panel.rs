//! Draws a [`Panel`] pixel by pixel, as `quad/panel.wgsl` of `iced_wgpu` does.
use crate::core::renderer::{Panel, SideStyle as Style};
use crate::core::{Color, Rectangle};
#[cfg(feature = "css")]
use crate::graphics::group::Homography;
use crate::graphics::panel::{FAR, Mark, Shape};

use std::f32::consts::FRAC_1_SQRT_2;

type Vec2 = [f32; 2];
type Vec4 = [f32; 4];

/// Draws a panel, on whole pixels when `snap`.
pub fn draw(
    panel: Panel,
    snap: bool,
    scale_factor: f32,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    clip_mask: &tiny_skia::Mask,
    clip_bounds: Rectangle,
) {
    let Some(shape) = Shape::placed(panel, scale_factor, snap) else {
        return;
    };
    let frame = Rectangle::with_size(crate::core::Size::new(
        pixels.width() as f32,
        pixels.height() as f32,
    ));
    let [left, top] = shape.lo;
    let Some(shown) = Rectangle {
        x: left,
        y: top,
        width: shape.hi[0] - left,
        height: shape.hi[1] - top,
    }
    .intersection(&clip_bounds)
    .and_then(|shown| shown.intersection(&frame)) else {
        return;
    };

    let (left, top) = (shown.x.floor(), shown.y.floor());
    let width = ((shown.x + shown.width).ceil() - left) as u32;
    let height = ((shown.y + shown.height).ceil() - top) as u32;
    let Some(mut picture) = tiny_skia::Pixmap::new(width, height) else {
        return;
    };

    let painter = Painter::new(shape);
    if snap {
        for (index, pixel) in picture.pixels_mut().iter_mut().enumerate() {
            let x = left + (index as u32 % width) as f32 + 0.5;
            let y = top + (index as u32 / width) as f32 + 0.5;
            let [r, g, b, a] = painter.color_at([x, y]).map(byte);

            // The pixels have blue first.
            if let Some(color) =
                tiny_skia::PremultipliedColorU8::from_rgba(b.min(a), g.min(a), r.min(a), a)
            {
                *pixel = color;
            }
        }
    } else {
        // Off the grid, a straight edge cuts pixels too, so each is sampled.
        let local = Rectangle {
            x: shape.lo[0],
            y: shape.lo[1],
            width: shape.hi[0] - shape.lo[0],
            height: shape.hi[1] - shape.lo[1],
        };
        sample(&painter, &mut picture, [left, top], local, Some);
    }

    pixels.draw_pixmap(
        left as i32,
        top as i32,
        picture.as_ref(),
        &tiny_skia::PixmapPaint::default(),
        tiny_skia::Transform::identity(),
        Some(clip_mask),
    );
}

/// How many samples a side each pixel takes off the pixel grid.
const SAMPLES: usize = 4;

thread_local! {
    /// How sharply a curved edge is cut, in its own pixels: through a warp,
    /// each pixel is sampled instead, so an edge is cut as finely as that.
    static SHARPNESS: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
}

#[cfg(feature = "css")]
/// Draws a panel through a map from its pixels to those of `pixels`, as a
/// browser draws a transformed box: every pixel averages the colors at
/// [`SAMPLES`] by [`SAMPLES`] points, found through `back`.
pub fn draw_through(
    panel: Panel,
    scale_factor: f32,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    clip_mask: &tiny_skia::Mask,
    clip_bounds: Rectangle,
    map: &Homography,
    back: &Homography,
) {
    let Some(shape) = Shape::unsnapped(panel, scale_factor) else {
        return;
    };
    // A browser keeps the level edges of a skewed box on whole pixels.
    let shape = shape.levelled(map.rows());
    let frame = Rectangle::with_size(crate::core::Size::new(
        pixels.width() as f32,
        pixels.height() as f32,
    ));
    let [left, top] = shape.lo;
    let local = Rectangle {
        x: left,
        y: top,
        width: shape.hi[0] - left,
        height: shape.hi[1] - top,
    };
    let Some(shown) = map
        .bounds(local.expand(1.0))
        .and_then(|landed| landed.intersection(&clip_bounds))
        .and_then(|shown| shown.intersection(&frame))
    else {
        return;
    };

    let (left, top) = (shown.x.floor(), shown.y.floor());
    let width = ((shown.x + shown.width).ceil() - left) as u32;
    let height = ((shown.y + shown.height).ceil() - top) as u32;
    let Some(mut picture) = tiny_skia::Pixmap::new(width, height) else {
        return;
    };

    let painter = Painter::new(shape);
    sample(&painter, &mut picture, [left, top], local, |at| {
        back.map(at)
    });

    pixels.draw_pixmap(
        left as i32,
        top as i32,
        picture.as_ref(),
        &tiny_skia::PixmapPaint::default(),
        tiny_skia::Transform::identity(),
        Some(clip_mask),
    );
}

/// Paints `picture`, whose corner is at `corner`, each pixel averaging the
/// colors at [`SAMPLES`] by [`SAMPLES`] points, found in the panel's pixels
/// through `back`. Nothing of the panel is outside `local`, its box.
fn sample(
    painter: &Painter,
    picture: &mut tiny_skia::Pixmap,
    [left, top]: Vec2,
    local: Rectangle,
    back: impl Fn(Vec2) -> Option<Vec2>,
) {
    let width = picture.width();
    let step = 1.0 / SAMPLES as f32;
    let share = 1.0 / (SAMPLES * SAMPLES) as f32;
    SHARPNESS.with(|sharpness| sharpness.set(SAMPLES as f32));
    for (index, pixel) in picture.pixels_mut().iter_mut().enumerate() {
        let x = left + (index as u32 % width) as f32;
        let y = top + (index as u32 / width) as f32;
        let mut sum = [0.0; 4];
        for i in 0..SAMPLES * SAMPLES {
            let at = [
                x + ((i % SAMPLES) as f32 + 0.5) * step,
                y + ((i / SAMPLES) as f32 + 0.5) * step,
            ];
            let Some(p) = back(at) else {
                continue;
            };
            if p[0] < local.x
                || p[1] < local.y
                || p[0] >= local.x + local.width
                || p[1] >= local.y + local.height
            {
                continue;
            }
            let color = painter.color_at(p);
            for (sum, value) in sum.iter_mut().zip(color) {
                *sum += value * share;
            }
        }
        let [r, g, b, a] = sum.map(byte);

        // The pixels have blue first.
        if let Some(color) =
            tiny_skia::PremultipliedColorU8::from_rgba(b.min(a), g.min(a), r.min(a), a)
        {
            *pixel = color;
        }
    }
    SHARPNESS.with(|sharpness| sharpness.set(1.0));
}

fn byte(value: f32) -> u8 {
    (value * 255.0).round().clamp(0.0, 255.0) as u8
}

struct Painter {
    shape: Shape,
    shades: [[Vec4; 2]; 4],
    fill: Vec4,
    marks: [Vec<Mark>; 4],
}

impl Painter {
    fn new(shape: Shape) -> Self {
        Self {
            shades: shape.shades.map(|shades| shades.map(premultiplied)),
            fill: premultiplied(shape.fill),
            marks: [0, 1, 2, 3].map(|corner| shape.marks(corner)),
            shape,
        }
    }

    /// The premultiplied color of a pixel.
    fn color_at(&self, p: Vec2) -> Vec4 {
        let Shape { lo, hi, radii, .. } = self.shape;
        let inwards = [
            [p[0] - lo[0], p[1] - lo[1]],
            [hi[0] - p[0], p[1] - lo[1]],
            [hi[0] - p[0], hi[1] - p[1]],
            [p[0] - lo[0], hi[1] - p[1]],
        ];

        let mut color = self.fill;
        for (q, r) in inwards.into_iter().zip(radii) {
            if q[0] < r[0] && q[1] < r[1] {
                color = color.map(|value| value * edge(ellipse([q[0] - r[0], q[1] - r[1]], r)));
            }
        }

        let corner = (0..4).find(|corner| {
            let size = self.shape.corner_size(*corner);
            inwards[*corner][0] < size[0] && inwards[*corner][1] < size[1]
        });
        let Some(corner) = corner else {
            return over(self.side(p), color);
        };
        let marks = &self.marks[corner];
        if marks.is_empty() {
            return over(self.corner(corner, inwards[corner], None), color);
        }
        for mark in marks {
            color = over(self.corner(corner, inwards[corner], Some(*mark)), color);
        }
        color
    }

    /// The border in a corner, `q` inwards from its outer corner.
    fn corner(&self, corner: usize, q: Vec2, mark: Option<Mark>) -> Vec4 {
        let r = self.shape.radii[corner];
        let w = self.shape.corner_widths(corner);
        if w == [0.0; 2] {
            return [0.0; 4];
        }
        let in_curve = (q[0] < r[0] && q[1] < r[1]).then(|| [q[0] - r[0], q[1] - r[1]]);

        let mut distance = match mark {
            None => -1.0,
            Some(Mark::Dot { center, radius }) => {
                let away = [0, 1].map(|axis| {
                    let away = q[axis] - center[axis];
                    if FAR[corner][axis] { -away } else { away }
                });
                dot(away, radius)
            }
            Some(Mark::Dash { ends }) => {
                let [from, to] =
                    ends.map(|(at, way)| (at[0] - q[0]) * way[0] + (at[1] - q[1]) * way[1]);
                from.max(-to)
            }
        };
        if let Some(c) = in_curve {
            let inner = [0, 1].map(|axis| (r[axis] - w[axis]).max(0.0));
            distance = distance.max(ellipse(c, r)).max(-ellipse(c, inner));
        }

        let level = 0.5 + (q[0] * w[1] - q[1] * w[0]) / w[0].hypot(w[1]).max(1.0e-6);
        let level = level.clamp(0.0, 1.0);

        let color = |upright: bool| {
            let (side, axis) = if upright {
                ([3, 1, 1, 3][corner], 0)
            } else {
                ([0, 0, 2, 2][corner], 1)
            };
            let [outer, inner] = self.shades[side];
            let inset = |part: f32| [r[0] - w[0] * part, r[1] - w[1] * part];
            match (self.shape.styles[side], in_curve) {
                (Style::Double, Some(c)) => {
                    let gap = (-ellipse(c, inset(1.0 / 3.0))).min(ellipse(c, inset(2.0 / 3.0)));
                    outer.map(|value| value * edge(gap))
                }
                (Style::Groove | Style::Ridge, Some(c)) => {
                    // The other side is lit the other way in these corners.
                    let turned = match corner {
                        1 | 3 if upright => level,
                        1 | 3 => 1.0 - level,
                        _ => 0.0,
                    };
                    let shade = edge(ellipse(c, inset(0.5)));
                    mix(outer, inner, shade + turned - 2.0 * shade * turned)
                }
                (style, _) => self.across(side, style, q[axis], w[axis]),
            }
        };
        mix(color(true), color(false), level).map(|value| value * edge(distance))
    }

    /// A straight side, some way from its outer edge.
    fn across(&self, side: usize, style: Style, deep: f32, width: f32) -> Vec4 {
        let [outer, inner] = self.shades[side];
        match style {
            Style::Double => {
                let third = width / 3.0;
                if third < 1.0 {
                    return outer;
                }
                let gap = (deep - third).min(width - third - deep);
                outer.map(|value| value * edge(gap))
            }
            Style::Groove | Style::Ridge => mix(inner, outer, edge(deep - width * 0.5)),
            _ => outer,
        }
    }

    /// The border between two corners.
    fn side(&self, p: Vec2) -> Vec4 {
        let Shape {
            lo,
            hi,
            widths,
            styles,
            ..
        } = self.shape;
        let deep = [p[1] - lo[1], hi[0] - p[0], hi[1] - p[1], p[0] - lo[0]];
        if styles[0] == Style::Wavy {
            let wave = wave([p[0] - lo[0], p[1] - lo[1]], hi[1] - lo[1], widths[0]);
            return self.shades[0][0].map(|value| value * wave);
        }
        match (0..4).find(|side| deep[*side] < widths[*side]) {
            Some(side) => self.straight(side, p, deep[side]),
            None => [0.0; 4],
        }
    }

    fn straight(&self, side: usize, p: Vec2, deep: f32) -> Vec4 {
        let Shape { lo, hi, .. } = self.shape;
        let axis = side % 2;
        let (first, last) = [(0, 1), (1, 2), (3, 2), (0, 3)][side];
        let start = lo[axis] + self.shape.corner_size(first)[axis];
        let length = hi[axis] - self.shape.corner_size(last)[axis] - start;
        let at = p[axis] - start;
        let width = self.shape.widths[side];

        let style = self.shape.styles[side];
        let coverage = match style {
            Style::Dashed => {
                // Drawn once, in whole pixels, and stretched to fit.
                let count = (length / (width * 1.5)).ceil();
                let count = 4.0 * (count * 0.25).ceil();
                let dash = snap(length / count * 4.0).max(1.0);
                let period = length / snap(length / dash).max(1.0);
                let x = at.rem_euclid(period) / period * dash - 0.5;
                let on = |pixel: f32| {
                    let x = pixel.clamp(0.0, dash - 1.0) + 0.5;
                    f32::from(u8::from(x < dash * 0.25 || x > dash * 0.75))
                };
                let part = x - x.floor();
                on(x.floor()) * (1.0 - part) + on(x.floor() + 1.0) * part
            }
            Style::Dotted => {
                let period = 2.0 * width;
                if length < period * 0.75 {
                    return [0.0; 4];
                }
                let used = (length / period).floor().max(1.0) * period;
                let at = at - ((length - used) * 0.5).round();
                if !(0.0..used).contains(&at) {
                    return [0.0; 4];
                }
                let deep = if side == 1 || side == 2 {
                    width - deep
                } else {
                    deep
                };
                edge(dot(
                    [at.rem_euclid(period) - width, deep - width * 0.5],
                    width * 0.5,
                ))
            }
            Style::LineDashed => {
                let dash = (3.0 * width).min(64.0);
                f32::from(u8::from(at.rem_euclid(2.0 * dash) < dash))
            }
            Style::LineDotted => {
                let radius = width * 0.5;
                edge((at.rem_euclid(2.0 * width) - radius).hypot(deep - radius) - radius)
            }
            _ => return self.across(side, style, deep, width),
        };
        self.shades[side][0].map(|value| value * coverage)
    }
}

/// How much of a pixel a wave covers: level at the top and at the bottom, with
/// straight slopes in between.
fn wave([x, y]: Vec2, height: f32, width: f32) -> f32 {
    let slope = height - width;
    let level = ((width - 1.0) * 2.0).max(1.0);
    let half = slope + level;
    let deep = if x.rem_euclid(2.0 * half) <= half {
        y
    } else {
        height - y
    } - width * 0.5;
    let x = x.rem_euclid(half);
    let away = (-deep)
        .max((-x - deep) * FRAC_1_SQRT_2)
        .max((x - level - deep) * FRAC_1_SQRT_2);
    let coverage = edge(away.abs() - width * 0.5);
    if width <= 2.0 {
        f32::from(u8::from(coverage > 0.5))
    } else {
        coverage
    }
}

/// About how far `p` is out of an ellipse around the origin.
fn ellipse(p: Vec2, radii: Vec2) -> f32 {
    let [x, y] = [0, 1].map(|axis| p[axis] / (radii[axis] * radii[axis]).max(1.0e-6));
    let one = f32::from(u8::from(radii[0] > 0.0 && radii[1] > 0.0));
    (p[0] * x + p[1] * y - one) / ((1.0 + one) * x.hypot(y)).max(1.0e-6)
}

/// How far a point is out of a dot. The smallest dots are a single pixel.
fn dot(away: Vec2, radius: f32) -> f32 {
    if radius <= 0.5 && away.iter().any(|away| *away <= -radius || *away > radius) {
        return 1.0;
    }
    away[0].hypot(away[1]) - radius
}

fn snap(value: f32) -> f32 {
    (value + 0.5).floor()
}

fn edge(distance: f32) -> f32 {
    (0.5 - distance * SHARPNESS.with(std::cell::Cell::get)).clamp(0.0, 1.0)
}

fn mix(a: Vec4, b: Vec4, factor: f32) -> Vec4 {
    [0, 1, 2, 3].map(|i| a[i] + (b[i] - a[i]) * factor)
}

fn over(top: Vec4, under: Vec4) -> Vec4 {
    [0, 1, 2, 3].map(|i| top[i] + under[i] * (1.0 - top[3]))
}

fn premultiplied(color: Color) -> Vec4 {
    [
        color.r * color.a,
        color.g * color.a,
        color.b * color.a,
        color.a,
    ]
}
