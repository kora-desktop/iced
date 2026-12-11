/// How a group is put onto what is already drawn in the group around it, or in
/// the window.
///
/// Except for [`Mask`](Self::Mask), these are CSS's `mix-blend-mode`s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(missing_docs)]
pub enum Blend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
    PlusLighter,
    /// Keeps what the group around it drew so far only as far as this group is
    /// opaque, and clears the rest: a CSS `mask` or `clip-path`.
    ///
    /// It reaches as far as the layer it starts in, and needs a group around
    /// it: see [`Renderer::with_mask`](super::Renderer::with_mask).
    Mask,
    /// Clears what is below as far as the group is opaque: a canvas's
    /// `destination-out`.
    DestinationOut,
    /// Keeps the group where nothing is below and what is below where the group
    /// is clear: a canvas's `xor`.
    Xor,
    /// Draws the group only where something is below: a canvas's `source-atop`.
    SourceAtop,
    /// Draws the group behind what is below: a canvas's `destination-over`.
    DestinationOver,
}

impl Blend {
    /// Whether the group can clear what is below it, as a [`Mask`](Self::Mask)
    /// does, rather than only draw over it.
    pub fn erases(self) -> bool {
        matches!(self, Self::Mask | Self::DestinationOut | Self::Xor)
    }

    /// Whether the group is put onto what is below by a Porter-Duff operation
    /// that mixes no colors.
    pub fn composes(self) -> bool {
        matches!(
            self,
            Self::DestinationOut | Self::Xor | Self::SourceAtop | Self::DestinationOver
        )
    }
}
