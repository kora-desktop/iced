use super::{Blend, Filter};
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
    /// What is done to its pixels, in order, before its opacity and its
    /// transform.
    pub filters: Vec<Filter>,
    /// How it is put onto what is below it.
    pub blend: Blend,
    /// Whether the groups inside blend only with one another, as with CSS's
    /// `isolation: isolate`. Any other effect does this too.
    pub isolated: bool,
}

impl Default for Group {
    fn default() -> Self {
        Self {
            transform: Matrix::IDENTITY,
            opacity: 1.0,
            filters: Vec::new(),
            blend: Blend::Normal,
            isolated: false,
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

impl From<Filter> for Group {
    fn from(filter: Filter) -> Self {
        Self {
            filters: vec![filter],
            ..Self::default()
        }
    }
}

impl From<Blend> for Group {
    fn from(blend: Blend) -> Self {
        Self {
            blend,
            ..Self::default()
        }
    }
}
