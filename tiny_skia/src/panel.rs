//! Draws a [`Panel`] pixel by pixel, as `quad/panel.wgsl` of `iced_wgpu` does.
use crate::core::renderer::{Panel, SideStyle as Style};
use crate::core::{Color, Rectangle, Transformation};

use std::f32::consts::{FRAC_1_SQRT_2, FRAC_PI_4, PI};

type Vec2 = [f32; 2];

pub fn draw(
    panel: Panel,
    scale_factor: f32,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    clip_mask: &tiny_skia::Mask,
    clip_bounds: Rectangle,
) {
    let Some(shape) = Shape::new(panel * Transformation::scale(scale_factor)) else {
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

    for (index, pixel) in picture.pixels_mut().iter_mut().enumerate() {
        let x = left + (index as u32 % width) as f32 + 0.5;
        let y = top + (index as u32 / width) as f32 + 0.5;
        let [r, g, b, a] = shape.color_at([x, y]).map(byte);

        // The pixels have blue first.
        if let Some(color) =
            tiny_skia::PremultipliedColorU8::from_rgba(b.min(a), g.min(a), r.min(a), a)
        {
            *pixel = color;
        }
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

fn byte(value: f32) -> u8 {
    (value * 255.0).round().clamp(0.0, 255.0) as u8
}

/// A panel in pixels.
struct Shape {
    lo: Vec2,
    hi: Vec2,
    radii: [Vec2; 4],
    widths: [f32; 4],
    padding: Option<(Vec2, Vec2, [Vec2; 4])>,
    shades: [[[f32; 4]; 2]; 4],
    styles: [Style; 4],
    fill: [f32; 4],
}

impl Shape {
    fn new(panel: Panel) -> Option<Self> {
        let panel = panel.fitted();
        let Rectangle {
            x,
            y,
            width,
            height,
        } = panel.bounds;
        let snap = |value: f32| (value + 0.001).round_ties_even();
        let lo = [snap(x), snap(y)];
        let hi = [snap(x + width), snap(y + height)];
        if !(lo[0] < hi[0] && lo[1] < hi[1]) {
            return None;
        }

        let widths = panel.sides.map(|side| {
            if side.width > 0.0 && side.width < 1.0 {
                1.0
            } else {
                (side.width + 1.0e-5).floor().max(0.0)
            }
        });
        let [top, right, bottom, left] = widths;
        let radii = panel.radii.map(|radius| [radius.width, radius.height]);
        let padding_lo = [lo[0] + left, lo[1] + top];
        let padding_hi = [hi[0] - right, hi[1] - bottom];
        let corners = [[left, top], [right, top], [right, bottom], [left, bottom]];
        let padding_radii = [0, 1, 2, 3].map(|corner| {
            [0, 1].map(|axis| f32::max(radii[corner][axis] - corners[corner][axis], 0.0))
        });

        Some(Self {
            lo,
            hi,
            radii,
            widths,
            padding: (padding_lo[0] < padding_hi[0] && padding_lo[1] < padding_hi[1]).then_some((
                padding_lo,
                padding_hi,
                padding_radii,
            )),
            shades: panel.shades().map(|shades| shades.map(premultiplied)),
            styles: panel.sides.map(|side| side.style),
            fill: premultiplied(panel.color),
        })
    }

    /// The premultiplied color of a pixel.
    fn color_at(&self, p: Vec2) -> [f32; 4] {
        let outer = distance(p, self.lo, self.hi, &self.radii);
        let inner = self
            .padding
            .as_ref()
            .map_or(1.0e4, |(lo, hi, radii)| distance(p, *lo, *hi, radii));
        let coverage = edge(outer);
        let border = (coverage - edge(inner)).max(0.0) / coverage.max(0.001);
        if border <= 0.0 {
            return self.fill.map(|value| value * coverage);
        }

        // The side whose border the point is the least deep in, and the next.
        let mut depth = [
            p[1] - self.lo[1],
            self.hi[0] - p[0],
            self.hi[1] - p[1],
            p[0] - self.lo[0],
        ];
        let (mut side, mut other) = (None, None);
        for i in 0..4 {
            if self.widths[i] > 0.0 {
                depth[i] /= self.widths[i];
                if side.is_none_or(|side: usize| depth[i] < depth[side]) {
                    other = side;
                    side = Some(i);
                } else if other.is_none_or(|other: usize| depth[i] < depth[other]) {
                    other = Some(i);
                }
            }
        }
        let Some(side) = side else {
            return self.fill.map(|value| value * coverage);
        };

        // Away from a curve each side keeps to its own width.
        let deep = |side: usize| {
            if in_corner(p, self.lo, self.hi, &self.radii) {
                (-outer, inner)
            } else {
                let deep = depth[side] * self.widths[side];
                (deep, self.widths[side] - deep)
            }
        };
        let mut line = self.side_color(side, p, deep(side));
        if let Some(other) = other {
            let away = (depth[other] - depth[side])
                / (1.0 / self.widths[side]).hypot(1.0 / self.widths[other]);
            if away < 0.5 {
                line = mix(self.side_color(other, p, deep(other)), line, 0.5 + away);
            }
        }

        let under = 1.0 - line[3] * border;
        [0, 1, 2, 3].map(|i| (line[i] * border + self.fill[i] * under) * coverage)
    }

    fn side_color(&self, side: usize, p: Vec2, (outer, inner): (f32, f32)) -> [f32; 4] {
        let shade = (0.5 + (outer - inner) * 0.5).clamp(0.0, 1.0);
        let color = mix(self.shades[side][0], self.shades[side][1], shade);
        let coverage = self.style_coverage(side, p, outer, inner);
        color.map(|value| value * coverage)
    }

    /// How much of a pixel a side covers, given how far it is from the outer
    /// and the inner edge of the border.
    fn style_coverage(&self, side: usize, p: Vec2, outer: f32, inner: f32) -> f32 {
        let width = self.widths[side].max(1.0);
        let across = (outer - inner) * 0.5;
        let dash = match self.styles[side] {
            Style::Solid | Style::Groove | Style::Ridge | Style::Inset | Style::Outset => {
                return 1.0;
            }
            Style::Double => {
                let third = ((outer + inner) / 3.0).round_ties_even().max(1.0);
                return (edge(outer - third) + edge(inner - third)).min(1.0);
            }
            Style::Wavy => {
                let (at, _) = self.along(side, p);
                let turn = PI / width * at;
                let high = width / 3.0;
                let slope = high * PI / width * turn.cos();
                let away = (across - high * turn.sin()).abs();
                return edge(away / (1.0 + slope * slope).sqrt() - width / 6.0);
            }
            Style::Dashed => 2.0 * width,
            Style::Dotted => width,
        };

        let (at, length) = self.along(side, p);
        let period = length / (length / (2.0 * dash)).round_ties_even().max(1.0);
        let away = (at - (at / period).round_ties_even() * period).abs();
        if self.styles[side] == Style::Dashed {
            edge(away - period * 0.25)
        } else {
            edge(away.hypot(across) - width * 0.5)
        }
    }

    /// How far along a side a point is, and how long the side is, both down the
    /// middle of the border between the middles of its corners.
    fn along(&self, side: usize, p: Vec2) -> (f32, f32) {
        let from = [p[0] - self.lo[0], p[1] - self.lo[1]];
        let to = [self.hi[0] - p[0], self.hi[1] - p[1]];
        let size = [self.hi[0] - self.lo[0], self.hi[1] - self.lo[1]];
        let [tl, tr, br, bl] = self.radii;
        let [top, right, bottom, left] = self.widths;
        let turned = |[x, y]: Vec2| [y, x];

        let (at, length, deep, start, end, next) = match side {
            0 => (from[0], size[0], from[1], tl, tr, [left, right]),
            1 => (
                from[1],
                size[1],
                to[0],
                turned(tr),
                turned(br),
                [top, bottom],
            ),
            2 => (from[0], size[0], to[1], bl, br, [left, right]),
            _ => (
                from[1],
                size[1],
                from[0],
                turned(tl),
                turned(bl),
                [top, bottom],
            ),
        };

        let width = self.widths[side];
        let lead = match self.styles[side] {
            Style::Dashed => width,
            Style::Dotted => width * 0.5,
            _ => 0.0,
        };
        let first = half_corner(start, width, next[0], lead);
        let last = half_corner(end, width, next[1], lead);
        let total = (first[1] + length - first[0] - last[0] + last[1]).max(0.01);

        let at = if first[1] > 0.0 && at < first[0] {
            let q = [first[0] - at, start[1] - deep];
            first[1] * (1.0 - into_corner(q, start, width, next[0]))
        } else if last[1] > 0.0 && at > length - last[0] {
            let q = [at - length + last[0], end[1] - deep];
            total - last[1] * (1.0 - into_corner(q, end, width, next[1]))
        } else {
            first[1] + at - first[0]
        };
        (at, total)
    }
}

/// Half of a corner of the line down the middle of a border, given the radius
/// along and across that side, and the widths of it and of the next side. With
/// no next side it ends `lead` from the edge.
fn half_corner(radius: Vec2, width: f32, next: f32, lead: f32) -> Vec2 {
    if radius[0] <= 0.0 || radius[1] <= 0.0 {
        return [if next > 0.0 { next * 0.5 } else { lead }, 0.0];
    }
    let x = (radius[0] - next * 0.5).max(0.0);
    let y = (radius[1] - width * 0.5).max(0.0);
    [radius[0], FRAC_PI_4 * x.hypot(y) * FRAC_1_SQRT_2]
}

/// How far into a half corner a point `q` from its center is, from 0 where the
/// side becomes straight to 1 in the middle of the corner.
fn into_corner(q: Vec2, radius: Vec2, width: f32, next: f32) -> f32 {
    let x = (radius[0] - next * 0.5).max(0.01);
    let y = (radius[1] - width * 0.5).max(0.01);
    (q[0] / x).atan2(q[1] / y) / FRAC_PI_4
}

fn in_corner(p: Vec2, lo: Vec2, hi: Vec2, radii: &[Vec2; 4]) -> bool {
    let (left, top) = (p[0] - lo[0], p[1] - lo[1]);
    let (right, bottom) = (hi[0] - p[0], hi[1] - p[1]);
    let [tl, tr, br, bl] = radii;
    (left < tl[0] && top < tl[1])
        || (right < tr[0] && top < tr[1])
        || (right < br[0] && bottom < br[1])
        || (left < bl[0] && bottom < bl[1])
}

/// The signed distance from `p` to a box with elliptical corners: exact along
/// the sides and on the curves.
fn distance(p: Vec2, lo: Vec2, hi: Vec2, radii: &[Vec2; 4]) -> f32 {
    let before = [lo[0] - p[0], lo[1] - p[1]];
    let after = [p[0] - hi[0], p[1] - hi[1]];
    let insets = [before, [after[0], before[1]], after, [before[0], after[1]]];

    for (inset, r) in insets.into_iter().zip(radii) {
        let q = [inset[0] + r[0], inset[1] + r[1]];
        if r[0] > 0.0 && r[1] > 0.0 && q[0] > 0.0 && q[1] > 0.0 {
            let k0 = (q[0] / r[0]).hypot(q[1] / r[1]);
            let k1 = (q[0] / (r[0] * r[0])).hypot(q[1] / (r[1] * r[1]));
            return k0 * (k0 - 1.0) / k1;
        }
    }

    let d = [before[0].max(after[0]), before[1].max(after[1])];
    d[0].max(d[1]).min(0.0) + d[0].max(0.0).hypot(d[1].max(0.0))
}

fn edge(distance: f32) -> f32 {
    (0.5 - distance).clamp(0.0, 1.0)
}

fn mix(a: [f32; 4], b: [f32; 4], factor: f32) -> [f32; 4] {
    [0, 1, 2, 3].map(|i| a[i] + (b[i] - a[i]) * factor)
}

fn premultiplied(color: Color) -> [f32; 4] {
    [
        color.r * color.a,
        color.g * color.a,
        color.b * color.a,
        color.a,
    ]
}
