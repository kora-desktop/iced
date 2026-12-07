//! What CSS gradients do that others do not.
use crate::Gradient;
#[cfg(feature = "css")]
use crate::css;
#[cfg(feature = "css")]
use crate::gradient::{Conic, Linear, Radial};

/// How a gradient mixes the colors of two stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mix {
    /// By their red, green and blue.
    #[default]
    Rgb,
    /// In the Oklab color space, which keeps the lightness even.
    Oklab,
    /// In the Oklch color space, which keeps the lightness and the color's
    /// strength even, and turns the hue the shorter way.
    Oklch,
}

/// What a gradient does differently. Needs the `css` feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mode {
    /// Whether the stops repeat past the first and the last one.
    pub repeat: bool,
    /// How colors mix between stops.
    pub mix: Mix,
    /// Whether a conic gradient turns clockwise from its angle and stops at
    /// its last color, as CSS's `conic-gradient` does, rather than
    /// counterclockwise and back to its first color.
    pub clockwise: bool,
    /// Whether a color fades without showing the one it fades to, as in CSS.
    /// Only the tiny-skia renderer does anything else.
    pub premultiplied: bool,
}

impl Gradient {
    /// What the gradient does differently.
    pub fn mode(&self) -> Mode {
        let mode = match self {
            Gradient::Linear(linear) => &linear.mode,
            Gradient::Radial(radial) => &radial.mode,
            Gradient::Conic(conic) => &conic.mode,
        };
        mode.get().copied().unwrap_or_default()
    }
}

#[cfg(feature = "css")]
macro_rules! modes {
    ($($gradient:ident),*) => {$(
        impl $gradient {
            fn with_mode(mut self, set: impl FnOnce(&mut Mode)) -> Self {
                let mut mode = self.mode.get().copied().unwrap_or_default();
                set(&mut mode);
                self.mode = css::Only::new(mode);
                self
            }

            /// Repeats the stops past the first and the last one, as CSS's
            /// `repeating-` gradients do.
            pub fn repeating(self) -> Self {
                self.with_mode(|mode| mode.repeat = true)
            }

            /// Fades a color without showing the one it fades to, as CSS does.
            pub fn premultiplied(self) -> Self {
                self.with_mode(|mode| mode.premultiplied = true)
            }

            /// Sets how colors mix between stops.
            pub fn mix(self, mix: Mix) -> Self {
                self.with_mode(|mode| mode.mix = mix)
            }
        }
    )*};
}

#[cfg(feature = "css")]
modes!(Linear, Radial, Conic);

#[cfg(feature = "css")]
impl Gradient {
    /// Fades a color without showing the one it fades to, as CSS does.
    pub fn premultiplied(self) -> Self {
        match self {
            Gradient::Linear(linear) => linear.premultiplied().into(),
            Gradient::Radial(radial) => radial.premultiplied().into(),
            Gradient::Conic(conic) => conic.premultiplied().into(),
        }
    }
}

#[cfg(feature = "css")]
impl Conic {
    /// Turns clockwise from its angle, as CSS's `conic-gradient` does. CSS
    /// counts the angle from the top, a quarter turn before this one.
    pub fn clockwise(self) -> Self {
        self.with_mode(|mode| mode.clockwise = true)
    }
}
