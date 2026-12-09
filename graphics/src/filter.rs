//! The filters of a group, worked out the same way for every renderer.
use crate::core::renderer::Filter;
use crate::core::{Color, Rectangle, Vector};

/// How many filters a group may have.
pub const MAX_FILTERS: usize = 16;

/// The largest standard deviation of a blur.
const MAX_SIGMA: f32 = 250.0;

/// A matrix over a color's red, green, blue and alpha, with what is added to
/// each in the last column. The color is not premultiplied.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorMatrix(pub [[f32; 5]; 4]);

/// One pass over the pixels of a group.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    /// Changes every color, then keeps it between `0.0` and `1.0`.
    Color(ColorMatrix),
    /// Blurs by a Gaussian with this standard deviation.
    Blur(f32),
    /// Draws the group's shadow under it.
    Shadow {
        /// The color of the shadow.
        color: Color,
        /// How far the shadow is moved.
        offset: Vector,
        /// The standard deviation of its blur.
        sigma: f32,
    },
}

impl Step {
    /// How far a pixel reaches.
    fn reach(&self) -> f32 {
        match self {
            Self::Color(_) => 0.0,
            Self::Blur(sigma) => 3.0 * sigma,
            Self::Shadow { offset, sigma, .. } => 3.0 * sigma + offset.x.abs().max(offset.y.abs()),
        }
    }
}

/// Where a drop shadow blurred by `sigma` lands, `offset` pixels from what
/// casts it: a browser puts a sharp one's box on whole pixels, rounding half up.
pub fn shadow_offset(offset: Vector, sigma: f32) -> Vector {
    if crate::core::css::ENABLED && sigma <= 0.0 {
        Vector::new((offset.x + 0.5).floor(), (offset.y + 0.5).floor())
    } else {
        offset
    }
}

/// Which pixels a sharp shadow moved part of a pixel resamples, given
/// `content`, around what the picture holds in its pixels. A browser fills
/// the box [`shadow_offset`] moves them to, sampling `offset` back and taking
/// the edge pixels of the box for any sample past them.
pub fn shadow_box(offset: Vector, sigma: f32, content: Option<Rectangle>) -> Option<Rectangle> {
    let content = content?;
    if !crate::core::css::ENABLED || sigma > 0.0 || shadow_offset(offset, sigma) == offset {
        return None;
    }
    let (left, top) = (content.x.round(), content.y.round());
    let (right, bottom) = (
        (content.x + content.width).round(),
        (content.y + content.height).round(),
    );

    (right > left && bottom > top).then(|| {
        Rectangle::new(
            crate::core::Point::new(left, top),
            crate::core::Size::new(right - left, bottom - top),
        )
    })
}

/// What to do for `filters`, with every length `scale` times as long.
pub fn steps(filters: &[Filter], scale: f32) -> Vec<Step> {
    let mut steps: Vec<Step> = Vec::new();
    let sigma = |sigma: f32| (sigma.clamp(0.0, MAX_SIGMA) * scale).max(0.0);

    for filter in filters.iter().take(MAX_FILTERS) {
        let step = match *filter {
            Filter::Blur(radius) if radius > 0.0 => Step::Blur(sigma(radius)),
            Filter::Blur(_) => continue,
            Filter::DropShadow {
                color,
                offset,
                blur,
            } => Step::Shadow {
                color,
                offset: offset * scale,
                sigma: sigma(blur),
            },
            _ => Step::Color(ColorMatrix::new(filter)),
        };

        if let Step::Color(next) = step
            && let Some(Step::Color(last)) = steps.last_mut()
            && last.stays_in_range()
        {
            *last = next.after(last);
        } else {
            steps.push(step);
        }
    }

    steps
}

/// How far past its bounds a group with these steps draws.
pub fn reach(steps: &[Step]) -> f32 {
    steps.iter().map(Step::reach).sum()
}

impl ColorMatrix {
    fn new(filter: &Filter) -> Self {
        let rgb = |m: [[f32; 3]; 3], add: f32| {
            Self([
                [m[0][0], m[0][1], m[0][2], 0.0, add],
                [m[1][0], m[1][1], m[1][2], 0.0, add],
                [m[2][0], m[2][1], m[2][2], 0.0, add],
                [0.0, 0.0, 0.0, 1.0, 0.0],
            ])
        };
        let each = |scale: f32, add: f32| {
            rgb(
                [[scale, 0.0, 0.0], [0.0, scale, 0.0], [0.0, 0.0, scale]],
                add,
            )
        };
        // Between gray, at 0, and the color itself, at 1.
        let color = |s: f32, [r, g, b]: [f32; 3]| {
            let (r, g, b) = (r * (1.0 - s), g * (1.0 - s), b * (1.0 - s));
            rgb([[r + s, g, b], [r, g + s, b], [r, g, b + s]], 0.0)
        };

        match *filter {
            Filter::Brightness(amount) => each(amount.max(0.0), 0.0),
            Filter::Contrast(amount) => each(amount.max(0.0), 0.5 - 0.5 * amount.max(0.0)),
            Filter::Grayscale(amount) => {
                color(1.0 - amount.clamp(0.0, 1.0), [0.2126, 0.7152, 0.0722])
            }
            Filter::Saturate(amount) => color(amount.max(0.0), [0.213, 0.715, 0.072]),
            Filter::Invert(amount) => {
                let amount = amount.clamp(0.0, 1.0);
                each(1.0 - 2.0 * amount, amount)
            }
            Filter::Sepia(amount) => {
                let a = 1.0 - amount.clamp(0.0, 1.0);
                rgb(
                    [
                        [0.393 + 0.607 * a, 0.769 * (1.0 - a), 0.189 * (1.0 - a)],
                        [0.349 * (1.0 - a), 0.686 + 0.314 * a, 0.168 * (1.0 - a)],
                        [0.272 * (1.0 - a), 0.534 * (1.0 - a), 0.131 + 0.869 * a],
                    ],
                    0.0,
                )
            }
            Filter::HueRotate(angle) => {
                let (s, c) = angle.0.sin_cos();
                rgb(
                    [
                        [
                            0.213 + 0.787 * c - 0.213 * s,
                            0.715 - 0.715 * c - 0.715 * s,
                            0.072 - 0.072 * c + 0.928 * s,
                        ],
                        [
                            0.213 - 0.213 * c + 0.143 * s,
                            0.715 + 0.285 * c + 0.140 * s,
                            0.072 - 0.072 * c - 0.283 * s,
                        ],
                        [
                            0.213 - 0.213 * c - 0.787 * s,
                            0.715 - 0.715 * c + 0.715 * s,
                            0.072 + 0.928 * c + 0.072 * s,
                        ],
                    ],
                    0.0,
                )
            }
            Filter::Opacity(amount) => {
                let Self(mut m) = each(1.0, 0.0);
                m[3][3] = amount.clamp(0.0, 1.0);
                Self(m)
            }
            Filter::Blur(_) | Filter::DropShadow { .. } => each(1.0, 0.0),
        }
    }

    /// The color after the matrix.
    pub fn apply(&self, color: [f32; 4]) -> [f32; 4] {
        self.0.map(|row| {
            let sum: f32 = row.iter().zip(color).map(|(m, c)| m * c).sum();
            (sum + row[4]).clamp(0.0, 1.0)
        })
    }

    /// Whether no color leaves the range the matrix keeps it in.
    fn stays_in_range(&self) -> bool {
        self.0.iter().all(|row| {
            let least: f32 = row[..4].iter().map(|m| m.min(0.0)).sum();
            let most: f32 = row[..4].iter().map(|m| m.max(0.0)).sum();
            least + row[4] >= -1.0e-3 && most + row[4] <= 1.0 + 1.0e-3
        })
    }

    /// This matrix after `first`.
    fn after(&self, first: &Self) -> Self {
        let mut out = [[0.0; 5]; 4];
        for (row, m) in out.iter_mut().zip(self.0) {
            for (column, value) in row.iter_mut().enumerate() {
                *value = (0..4).map(|i| m[i] * first.0[i][column]).sum();
            }
            row[4] += m[4];
        }
        Self(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_that_stay_in_range_share_a_pass() {
        let filters = [Filter::Grayscale(1.0), Filter::Invert(1.0)];
        let both = steps(&filters, 1.0);
        assert_eq!(both.len(), 1);

        let Step::Color(matrix) = both[0] else {
            panic!("{both:?}");
        };
        let [r, g, b, a] = matrix.apply([1.0, 0.0, 0.0, 0.5]);
        assert!((r - 0.7874).abs() < 1.0e-4, "{r}");
        assert!((g - r).abs() < 1.0e-4 && (b - r).abs() < 1.0e-4);
        assert_eq!(a, 0.5);
    }

    #[test]
    fn colors_that_leave_the_range_are_cut_before_the_next_filter() {
        let filters = [Filter::Brightness(4.0), Filter::Brightness(0.5)];
        let mut color = [0.5, 0.5, 0.5, 1.0];
        for step in steps(&filters, 1.0) {
            if let Step::Color(matrix) = step {
                color = matrix.apply(color);
            }
        }
        assert_eq!(color, [0.5, 0.5, 0.5, 1.0]);
    }

    #[test]
    fn a_blur_reaches_past_its_group() {
        let filters = [
            Filter::Blur(2.0),
            Filter::DropShadow {
                color: Color::BLACK,
                offset: Vector::new(1.0, -5.0),
                blur: 2.0,
            },
        ];
        assert_eq!(reach(&steps(&filters, 1.0)), 17.0);
        assert_eq!(reach(&steps(&filters, 2.0)), 34.0);
    }
}
