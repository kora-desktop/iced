//! What a [`Panel`] looks like in pixels, as Firefox draws a CSS box.
use crate::core::renderer::{Panel, SideStyle as Style};
use crate::core::{Color, Transformation};

type Vec2 = [f32; 2];

/// A [`Panel`] in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    /// The top-left corner.
    pub lo: Vec2,
    /// The bottom-right corner.
    pub hi: Vec2,
    /// The radii of each corner, also whole where they are larger than the widths.
    pub radii: [Vec2; 4],
    /// The width of each side.
    pub widths: [f32; 4],
    /// What each side looks like.
    pub styles: [Style; 4],
    /// The colors of the outer and the inner half of each side.
    pub shades: [[Color; 2]; 4],
    /// The color under the border and inside of it.
    pub fill: Color,
}

/// A dot or a dash in a corner.
///
/// Its points count from the outer corner, inwards.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mark {
    /// A round dot.
    Dot {
        /// Its center.
        center: Vec2,
        /// Its radius.
        radius: f32,
    },
    /// The part of the border between two lines across it.
    Dash {
        /// A point of each line, and the way the border runs there.
        ends: [(Vec2, Vec2); 2],
    },
}

/// Puts the widths of the border of a [`Panel`] drawn scaled by `scale` on
/// whole pixels, as a browser lays the box out on the pixel grid before it
/// scales it and draws its edges on the grid again.
pub fn scaled(mut panel: Panel, scale: f32, scale_factor: f32) -> Panel {
    if (scale - 1.0).abs() < 1.0e-6 || scale <= 0.0 {
        return panel;
    }
    for side in &mut panel.sides {
        let laid = whole(side.width * scale_factor);
        if laid > 0.0 {
            side.width = (laid * scale).round().max(1.0) / (scale * scale_factor);
        }
    }
    panel
}

/// A width on whole pixels, as a browser lays a border out.
fn whole(width: f32) -> f32 {
    if width > 0.0 && width < 1.0 {
        1.0
    } else {
        (width + 1.0e-3).floor().max(0.0)
    }
}

/// The most dots or dashes in a corner.
const MOST: usize = 256;

impl Shape {
    /// Puts a [`Panel`] on the pixel grid, or nothing if it covers no pixel.
    pub fn new(panel: Panel, scale_factor: f32) -> Option<Self> {
        Self::placed(panel, scale_factor, true)
    }

    /// Lays a [`Panel`] out where it is, off the pixel grid, as a browser
    /// does under a rotation, skew or perspective.
    pub fn unsnapped(panel: Panel, scale_factor: f32) -> Option<Self> {
        Self::placed(panel, scale_factor, false)
    }

    /// The shape moved and stretched by a positive `scale`, then moved by
    /// `shift`, in pixels.
    pub fn map(mut self, scale: [f32; 2], shift: [f32; 2]) -> Self {
        let [sx, sy] = scale;
        self.lo = [self.lo[0] * sx + shift[0], self.lo[1] * sy + shift[1]];
        self.hi = [self.hi[0] * sx + shift[0], self.hi[1] * sy + shift[1]];
        self.radii = self.radii.map(|radius| [radius[0] * sx, radius[1] * sy]);
        for (index, width) in self.widths.iter_mut().enumerate() {
            *width *= if index % 2 == 0 { sy } else { sx };
        }
        self
    }

    /// The shape with its edges along each axis `level` keeps level on whole
    /// pixels of the target, as [`level_edges`](crate::group::level_edges)
    /// puts them.
    pub fn levelled(mut self, level: [Option<(f32, f32)>; 2]) -> Self {
        for (axis, (level, sides)) in level.into_iter().zip([[3, 1], [0, 2]]).enumerate() {
            let Some((scale, shift)) = level else {
                continue;
            };
            let (lo, hi, widths) = crate::group::level_edges(
                self.lo[axis],
                self.hi[axis],
                sides.map(|side| self.widths[side]),
                scale,
                shift,
            );
            self.lo[axis] = lo;
            self.hi[axis] = hi;
            self.widths[sides[0]] = widths[0];
            self.widths[sides[1]] = widths[1];
        }
        self
    }

    fn placed(panel: Panel, scale_factor: f32, grid: bool) -> Option<Self> {
        let mut panel = panel.fitted() * Transformation::scale(scale_factor);
        let bounds = panel.bounds;
        let snap = |value: f32| {
            if grid {
                (value + 0.001).round_ties_even()
            } else {
                value
            }
        };
        let lo = [snap(bounds.x), snap(bounds.y)];
        let hi = [
            snap(bounds.x + bounds.width),
            snap(bounds.y + bounds.height),
        ];
        if !(lo[0] < hi[0] && lo[1] < hi[1]) {
            return None;
        }
        if panel.exact {
            // The radii keep to the box on the pixel grid, as a browser clips.
            panel.bounds = crate::core::Rectangle {
                x: lo[0],
                y: lo[1],
                width: hi[0] - lo[0],
                height: hi[1] - lo[1],
            };
            panel = panel.fitted();
        }

        let widths = panel.sides.map(|side| {
            if side.style == Style::None {
                0.0
            } else {
                whole(side.width)
            }
        });
        // A corner as large as its curve is a whole number of pixels.
        let whole = |radius: f32, width: f32| {
            if radius > width && !panel.exact {
                (radius + 1.0e-3).floor().max(width)
            } else {
                radius
            }
        };
        let radii = std::array::from_fn(|corner| {
            let [side, top] = [[3, 0], [1, 0], [1, 2], [3, 2]][corner];
            [
                whole(panel.radii[corner].width, widths[side]),
                whole(panel.radii[corner].height, widths[top]),
            ]
        });

        let mut shades = panel.shades();
        let mut styles = panel.sides.map(|side| side.style);
        for side in 0..4 {
            if matches!(styles[side], Style::Groove | Style::Ridge) && widths[side] < 2.0 {
                styles[side] = Style::Solid;
                shades[side] = [panel.sides[side].color; 2];
            }
        }

        Some(Self {
            lo,
            hi,
            radii,
            widths,
            styles,
            shades,
            fill: panel.color,
        })
    }

    /// The widths of the upright and the level side at a corner.
    pub fn corner_widths(&self, corner: usize) -> Vec2 {
        [
            self.widths[[3, 1, 1, 3][corner]],
            self.widths[[0, 0, 2, 2][corner]],
        ]
    }

    /// The size of a corner, where its two sides meet.
    pub fn corner_size(&self, corner: usize) -> Vec2 {
        let [x, y] = self.radii[corner];
        let [wx, wy] = self.corner_widths(corner);
        [x.max(wx), y.max(wy)]
    }

    /// The dots or dashes of a corner, or nothing if it is drawn whole.
    pub fn marks(&self, corner: usize) -> Vec<Mark> {
        let widths = self.corner_widths(corner);
        // The first of the two sides, going clockwise, unless there is none.
        let (first, second) = ((corner + 3) % 4, corner);
        let side = if self.styles[first] == Style::None {
            second
        } else {
            first
        };
        if widths == [0.0; 2] {
            return Vec::new();
        }
        let (marks, radii) = match self.styles[side] {
            Style::Dashed => (dashes(self.radii[corner], widths), self.radii[corner]),
            Style::Dotted => dots(self.radii[corner], widths),
            _ => return Vec::new(),
        };

        // Firefox counts from the end of the curve, not from the corner.
        let size = self.corner_size(corner);
        let shift = [0, 1].map(|axis| {
            if FAR[corner][axis] {
                size[axis] - radii[axis]
            } else {
                0.0
            }
        });
        let moved = |[x, y]: Vec2| [x + shift[0], y + shift[1]];
        marks
            .into_iter()
            .map(|mark| match mark {
                Mark::Dot { center, radius } => Mark::Dot {
                    center: moved(center),
                    radius,
                },
                Mark::Dash { ends } => Mark::Dash {
                    ends: ends.map(|(at, way)| (moved(at), way)),
                },
            })
            .collect()
    }
}

/// Whether each corner is at the right, and at the bottom.
pub const FAR: [[bool; 2]; 4] = [[false, false], [true, false], [true, true], [false, true]];

fn dashes(radii: Vec2, widths: Vec2) -> Vec<Mark> {
    let arc = Arc::new(radii);
    let (half, count) = half_dash((widths[0] + widths[1]) * 0.5, arc.length());
    if count == 0 {
        return Vec::new();
    }
    let end = |length: f32| {
        let angle = arc.angle(length);
        let (sin, cos) = angle.sin_cos();
        (
            [radii[0] * (1.0 - cos), radii[1] * (1.0 - sin)],
            unit([radii[0] * sin, -radii[1] * cos]),
        )
    };

    // Half a dash, then every gap and dash, up to the half dash at the end.
    (0..=(count / 4).min(MOST))
        .map(|index| {
            let middle = index as f32 * 4.0;
            Mark::Dash {
                ends: [end((middle - 1.0) * half), end((middle + 1.0) * half)],
            }
        })
        .collect()
}

/// The length of half a dash of a side of some length, and how many fit in it.
fn half_dash(width: f32, length: f32) -> (f32, usize) {
    let count = (length / (width * 1.5)).ceil() as usize;
    let count = count.next_multiple_of(4);
    (length / count.max(1) as f32, count)
}

/// The dots of a corner, and the size of the curve they are placed in.
fn dots(radii: Vec2, widths: Vec2) -> (Vec<Mark>, Vec2) {
    let [wide, high] = widths;
    let radii = [0, 1].map(|axis| {
        if radii[axis] < widths[axis] * 0.5 {
            0.0
        } else {
            radii[axis]
        }
    });
    let middle = [0, 1].map(|axis| (radii[axis] - widths[axis] * 0.5).abs());
    let arc = Arc::new(middle);
    let total = arc.length();
    let most = (total * 0.5 / wide.min(high)).ceil();
    if radii == [0.0; 2] || most == 1.0 {
        let dot = Mark::Dot {
            center: [wide * 0.5, high * 0.5],
            radius: (wide + high) * 0.25,
        };
        return (vec![dot], widths);
    }
    if most == 0.0 {
        return (Vec::new(), radii);
    }

    // From both ends in turn, each dot as far from the last as it is wide.
    let mut ends = [vec![(wide, wide)], vec![(total - high, high)]];
    let mut left = 0.0;
    for index in 0..(most as usize).min(MOST) {
        let [front, back] = [0, 1].map(|end| ends[end][ends[end].len() - 1]);
        let (at, gap) = if index % 2 == 0 {
            let at = front.0 + 2.0 * front.1;
            (at, back.0 - at)
        } else {
            let at = back.0 - 2.0 * back.1;
            (at, at - front.0)
        };
        let diameter = wide + (high - wide) * at / total;
        if gap < diameter {
            left = gap;
            break;
        }
        ends[index % 2].push((at, diameter));
    }

    // What is left over goes between all of them.
    let spread = left / (ends[0].len() + ends[1].len() - 1) as f32;
    let [front, back] = ends;
    let front = front
        .into_iter()
        .enumerate()
        .map(|(index, (at, diameter))| (at + index as f32 * spread, diameter));
    let back = back
        .into_iter()
        .enumerate()
        .map(|(index, (at, diameter))| (at - index as f32 * spread, diameter));
    let dots = front
        .chain(back)
        .map(|(at, diameter)| {
            let (sin, cos) = arc.angle(at).sin_cos();
            Mark::Dot {
                center: [radii[0] - middle[0] * cos, radii[1] - middle[1] * sin],
                radius: diameter * 0.5,
            }
        })
        .collect();
    (dots, radii)
}

fn unit([x, y]: Vec2) -> Vec2 {
    let length = x.hypot(y).max(1.0e-6);
    [x / length, y / length]
}

/// A quarter of an ellipse, from its upright end.
struct Arc {
    radii: Vec2,
    /// The length up to each of the angles that divide it evenly.
    lengths: [f32; Arc::STEPS + 1],
}

impl Arc {
    const STEPS: usize = 16;
    const STEP: f32 = std::f32::consts::FRAC_PI_2 / Self::STEPS as f32;

    fn new(radii: Vec2) -> Self {
        let mut arc = Self {
            radii,
            lengths: [0.0; Self::STEPS + 1],
        };
        for step in 0..Self::STEPS {
            arc.lengths[step + 1] = arc.lengths[step] + arc.part(step, Self::STEP);
        }
        arc
    }

    /// The length of some of a step, by Simpson's rule.
    fn part(&self, step: usize, angle: f32) -> f32 {
        let from = step as f32 * Self::STEP;
        let speed = |angle: f32| {
            let (sin, cos) = angle.sin_cos();
            (self.radii[0] * sin).hypot(self.radii[1] * cos)
        };
        (speed(from) + 4.0 * speed(from + angle * 0.5) + speed(from + angle)) * angle / 6.0
    }

    fn length(&self) -> f32 {
        self.lengths[Self::STEPS]
    }

    /// The length up to an angle.
    fn length_at(&self, angle: f32) -> f32 {
        let step = ((angle / Self::STEP) as usize).min(Self::STEPS - 1);
        self.lengths[step] + self.part(step, angle - step as f32 * Self::STEP)
    }

    /// The angle at some length, as far off as Firefox lets it be: where a dot
    /// is between two pixels, that picks the same one.
    fn angle(&self, length: f32) -> f32 {
        let length = length.clamp(0.0, self.length());
        let (mut angle, mut step) = (0.0, std::f32::consts::FRAC_PI_4);
        for _ in 0..24 {
            let middle = angle + step;
            let off = self.length_at(middle) - length;
            if off.abs() < 0.01 {
                return middle;
            }
            if off < 0.0 {
                angle = middle;
            }
            step *= 0.5;
        }
        angle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quarter_circle_is_as_long_as_it_should_be() {
        let arc = Arc::new([10.0, 10.0]);
        assert!((arc.length() - 10.0 * std::f32::consts::FRAC_PI_2).abs() < 0.01);
        assert!((arc.angle(arc.length() * 0.5) - std::f32::consts::FRAC_PI_4).abs() < 0.001);
    }

    #[test]
    fn a_square_corner_has_one_dot_and_no_dashes() {
        assert_eq!(
            dots([0.0; 2], [4.0, 6.0]).0,
            [Mark::Dot {
                center: [2.0, 3.0],
                radius: 2.5
            }]
        );
        assert_eq!(dashes([0.0; 2], [4.0; 2]), []);
    }
}
