use super::{Blend, Filter};
use crate::{Matrix, Rectangle, Size};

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
    /// Whether glass inside sees nothing further out than the group: CSS's
    /// backdrop root. Glass is what
    /// [`Renderer::draw_backdrop_filters`](super::Renderer::draw_backdrop_filters)
    /// draws. The group is drawn as a picture, as if it were
    /// [`isolated`](Self::isolated).
    pub backdrop_root: bool,
    /// Where it is repeated, if it is.
    pub tile: Option<Tile>,
    /// Whether the corner of its bounds goes on the pixel grid before its
    /// transform, as a browser does for a transformed box. Text turned for
    /// vertical writing is not a box: a browser places its glyphs where they
    /// are.
    pub snap: bool,
    /// Whether it is drawn at twice its size and brought down where it needs
    /// no picture otherwise, so that an edge many shapes share, as the faces
    /// of a turned cube do, stays smooth: each shape drawn over the last hides
    /// more of the pixels it only partly covers. Text in it is softer, and
    /// what blends in it blends only with the group.
    ///
    /// It is drawn as if this was not set where twice its bounds are larger
    /// than the frame, or too many such groups are in it. So that a turning
    /// solid does not change from one to the other, give it bounds that hold
    /// all of its turn.
    pub fine: bool,
}

/// How a group is repeated, like a CSS background: the bounds of the group are
/// one tile. Tiles are sharpest on whole pixels.
///
/// A repeated group is put onto what is below it with [`Blend::Normal`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tile {
    /// Where the tiles show, before the group's transform.
    pub area: Rectangle,
    /// How far each tile is from the next. Less than a tile's size counts as
    /// its size.
    pub step: Size,
}

impl Default for Group {
    fn default() -> Self {
        Self {
            transform: Matrix::IDENTITY,
            opacity: 1.0,
            filters: Vec::new(),
            blend: Blend::Normal,
            isolated: false,
            backdrop_root: false,
            tile: None,
            snap: true,
            fine: false,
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
