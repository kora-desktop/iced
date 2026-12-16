use crate::core::{Rectangle, Transformation};

#[derive(Debug, Clone, PartialEq)]
pub enum Primitive {
    /// A path filled with some paint.
    Fill {
        /// The path to fill.
        path: tiny_skia::Path,
        /// The paint to use.
        paint: tiny_skia::Paint<'static>,
        /// The fill rule to follow.
        rule: tiny_skia::FillRule,
    },
    /// A path stroked with some paint.
    Stroke {
        /// The path to stroke.
        path: tiny_skia::Path,
        /// The paint to use.
        paint: tiny_skia::Paint<'static>,
        /// The stroke settings.
        stroke: tiny_skia::Stroke,
    },
}

impl Primitive {
    /// Returns the visible bounds of the [`Primitive`].
    pub fn visible_bounds(&self) -> Rectangle {
        let bounds = match self {
            Primitive::Fill { path, .. } => path.bounds(),
            Primitive::Stroke { path, .. } => path.bounds(),
        };

        Rectangle {
            x: bounds.x(),
            y: bounds.y(),
            width: bounds.width(),
            height: bounds.height(),
        }
    }

    /// Returns everywhere the [`Primitive`] can leave ink, drawn through `transformation`: a
    /// stroke reaches past its path by half its width, and further where it ends square or turns
    /// a mitred corner.
    pub fn ink_bounds(&self, transformation: Transformation) -> Rectangle {
        let bounds = self.visible_bounds();

        let Primitive::Stroke { stroke, .. } = self else {
            return bounds * transformation;
        };
        let corner = match stroke.line_join {
            tiny_skia::LineJoin::Miter | tiny_skia::LineJoin::MiterClip => {
                stroke.miter_limit.max(1.0)
            }
            tiny_skia::LineJoin::Round | tiny_skia::LineJoin::Bevel => 1.0,
        };
        let end = match stroke.line_cap {
            tiny_skia::LineCap::Square => std::f32::consts::SQRT_2,
            tiny_skia::LineCap::Butt | tiny_skia::LineCap::Round => 1.0,
        };

        // A line no wider than a pixel is drawn as a hairline, which inks a pixel to each side.
        (bounds.expand(stroke.width / 2.0 * corner.max(end)) * transformation).expand(1.0)
    }

    /// Returns whether the [`Primitive`] draws inside `clip_bounds` alone, its corners and ends
    /// measured where [`Self::ink_bounds`] only allows for them.
    pub fn is_drawn_within(&self, clip_bounds: &Rectangle, transformation: Transformation) -> bool {
        let bounds = self.visible_bounds();

        let Primitive::Stroke { path, stroke, .. } = self else {
            return (bounds * transformation).is_within(clip_bounds);
        };
        if self.ink_bounds(transformation).is_within(clip_bounds) {
            return true;
        }
        if !(bounds.expand(stroke.width / 2.0) * transformation).is_within(clip_bounds) {
            return false;
        }
        let scale = transformation.scale_factor();
        if stroke.width * scale <= 1.0 {
            // A hairline is a pixel wide, and goes on as steeply to the middle of its last pixel.
            return (bounds * transformation).expand(1.0).is_within(clip_bounds);
        }
        path.stroke(stroke, scale).is_some_and(|outline| {
            let bounds = outline.bounds();

            (Rectangle {
                x: bounds.x(),
                y: bounds.y(),
                width: bounds.width(),
                height: bounds.height(),
            } * transformation)
                .is_within(clip_bounds)
        })
    }
}
