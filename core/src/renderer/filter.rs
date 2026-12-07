use crate::{Color, Radians, Vector};

/// A CSS `filter` function: what is done to the pixels of a group.
///
/// Each amount is a fraction: `1.0` is CSS's `100%`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Filter {
    /// Blurs the group by a Gaussian with this standard deviation, as CSS's
    /// `blur()` does.
    Blur(f32),
    /// Multiplies every color.
    Brightness(f32),
    /// Moves every color away from mid gray, or to it under `1.0`.
    Contrast(f32),
    /// Moves every color to gray.
    Grayscale(f32),
    /// Turns every hue.
    HueRotate(Radians),
    /// Inverts every color.
    Invert(f32),
    /// Multiplies the opacity.
    Opacity(f32),
    /// Moves every color away from gray, or to it under `1.0`.
    Saturate(f32),
    /// Moves every color to sepia.
    Sepia(f32),
    /// Draws the shadow of the group's shape under it.
    DropShadow {
        /// The color of the shadow.
        color: Color,
        /// How far the shadow is moved.
        offset: Vector,
        /// The standard deviation of its blur.
        blur: f32,
    },
}
