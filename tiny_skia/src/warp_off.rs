//! Without `css` no group is drawn straight through its matrix, so nothing
//! of it is built: a [`Warp`] cannot exist.
use crate::core::{Rectangle, Transformation};
use crate::engine::Engine;
use crate::graphics::group::Homography;
use crate::layer::Layer;

/// A picture drawn directly, which needs `css`.
pub enum Warp {}

impl Warp {
    pub fn new(
        _map: Homography,
        _layout: Transformation,
        _clip: Rectangle,
        _radius: Option<[f32; 4]>,
        _outer: Option<&Warp>,
        _size: (u32, u32),
    ) -> Option<Self> {
        None
    }

    pub fn layout(&self) -> Transformation {
        match *self {}
    }
}

pub fn drawable(_layer: &Layer, _flat: bool) -> bool {
    false
}

pub fn draw_layer(
    _engine: &mut Engine,
    _layer: &Layer,
    _pixels: &mut tiny_skia::PixmapMut<'_>,
    warp: &Warp,
    _damage: Rectangle,
    _scale_factor: f32,
) {
    match *warp {}
}
