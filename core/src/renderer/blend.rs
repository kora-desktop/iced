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
}
