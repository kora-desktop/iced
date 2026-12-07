use crate::Matrix;

/// What is done to everything a group draws, as if it were one picture.
///
/// See [`Renderer::start_group`](super::Renderer::start_group).
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// Where the group lands, from where it is drawn.
    pub transform: Matrix,
    /// How opaque the group is, from `0.0` to `1.0`.
    pub opacity: f32,
}

impl Default for Group {
    fn default() -> Self {
        Self {
            transform: Matrix::IDENTITY,
            opacity: 1.0,
        }
    }
}

impl From<Matrix> for Group {
    fn from(transform: Matrix) -> Self {
        Self {
            transform,
            ..Self::default()
        }
    }
}
