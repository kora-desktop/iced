//! The stretch Android 12 draws over a list pulled past its end.
//!
//! The content is drawn offscreen, then each pixel inside the stretched
//! bounds samples the content from where the stretch maps it. The content
//! nearest the pulled edge stretches most, and that edge stays in place.
//!
//! The mapping is ported from the stretch shader in AOSP's
//! `frameworks/base/libs/hwui/effects/StretchEffect.cpp`
//! (Apache License 2.0, The Android Open Source Project).
use crate::core::{Rectangle, Vector};

/// How much the stretch varies with the distance from the pulled edge: at
/// `0.0` it is even over the whole extent, at `1.0` it fades to nothing at
/// the far edge. AOSP's `INTERPOLATION_STRENGTH_VALUE`.
pub const INTERPOLATION_STRENGTH: f32 = 0.7;

/// A stretch: the bounds it distorts and its intensity on each axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stretch {
    /// The bounds the stretch distorts, in logical pixels of the frame.
    pub bounds: Rectangle,
    /// The intensity on each axis, as Android's `RenderNode.stretch` takes it:
    /// positive stretches from the left or top edge, negative from the right
    /// or bottom edge, zero leaves the axis alone.
    pub intensity: Vector,
}

impl Stretch {
    /// Whether the stretch leaves everything where it is.
    pub fn is_empty(&self) -> bool {
        (is_zero(self.intensity.x) && is_zero(self.intensity.y))
            || self.bounds.width <= 0.0
            || self.bounds.height <= 0.0
    }

    /// The horizontal position a pixel at `x` samples the content from, in
    /// the same space as the bounds scaled by `scale`.
    pub fn source_x(&self, x: f32, scale: f32) -> f32 {
        along(
            x,
            self.bounds.x * scale,
            self.bounds.width * scale,
            self.intensity.x,
        )
    }

    /// The vertical position a pixel at `y` samples the content from, in the
    /// same space as the bounds scaled by `scale`.
    pub fn source_y(&self, y: f32, scale: f32) -> f32 {
        along(
            y,
            self.bounds.y * scale,
            self.bounds.height * scale,
            self.intensity.y,
        )
    }
}

/// The position a pixel at `position` samples along one axis whose bounds
/// start at `start` and are `extent` long. Outside the bounds nothing moves.
fn along(position: f32, start: f32, extent: f32, intensity: f32) -> f32 {
    let inside = position - start;
    if is_zero(intensity) || extent <= 0.0 || inside < 0.0 || inside > extent {
        return position;
    }
    start + source(inside, extent, intensity)
}

/// AOSP's `computeOverscroll` with the stretch affecting the whole `extent`,
/// as `StretchEffect::getShader` sets it up: where a pixel `position` from the
/// start samples the content.
pub fn source(position: f32, extent: f32, intensity: f32) -> f32 {
    let stretched = extent / (1.0 + intensity.abs());
    let variation = |offset: f32| 1.0 + (offset / extent - 1.0) * INTERPOLATION_STRENGTH;

    if intensity > 0.0 {
        let offset = extent - position;
        stretched - offset / (1.0 + intensity * variation(offset))
    } else if intensity < 0.0 {
        let offset = position;
        extent - (stretched - offset / (1.0 - intensity * variation(offset)))
    } else {
        position
    }
}

/// AOSP's `StretchEffect::isEmpty` threshold: far below a pixel.
fn is_zero(value: f32) -> bool {
    value.abs() <= NON_ZERO_EPSILON
}

const NON_ZERO_EPSILON: f32 = 0.001;

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1.0e-3
    }

    #[test]
    fn the_pulled_edge_stays_and_the_far_edge_samples_further_in() {
        // Pulled from the top: the top stays, the bottom samples 800 / 1.03.
        assert!(close(source(0.0, 800.0, 0.03), 0.0));
        assert!(close(source(800.0, 800.0, 0.03), 800.0 / 1.03));
        // Pulled from the bottom: the bottom stays, the top samples further down.
        assert!(close(source(800.0, 800.0, -0.03), 800.0));
        assert!(close(source(0.0, 800.0, -0.03), 800.0 - 800.0 / 1.03));
    }

    #[test]
    fn the_stretch_matches_the_aosp_shader() {
        // computeOverscrollStart at inPos 200 of 800, overscroll 0.03:
        // offsetPos 600, variation mix(1, 0.75, 0.7) = 0.825,
        // 800 / 1.03 - 600 / (1 + 0.03 * 0.825).
        let expected = 800.0 / 1.03 - 600.0 / (1.0 + 0.03 * 0.825);
        assert!(close(source(200.0, 800.0, 0.03), expected));
        // computeOverscrollEnd at inPos 600 of 800, overscroll -0.03:
        // offsetPos 600 and the same variation.
        let expected = 800.0 - (800.0 / 1.03 - 600.0 / (1.0 + 0.03 * 0.825));
        assert!(close(source(600.0, 800.0, -0.03), expected));
    }

    #[test]
    fn content_near_the_pulled_edge_stretches_most() {
        let near = source(20.0, 800.0, 0.03) - source(10.0, 800.0, 0.03);
        let far = source(790.0, 800.0, 0.03) - source(780.0, 800.0, 0.03);
        // Ten pixels on screen show less content near the edge.
        assert!(near < far && near < 10.0 && far < 10.0, "{near} {far}");
    }

    #[test]
    fn only_the_bounds_move() {
        let stretch = Stretch {
            bounds: Rectangle::new(
                crate::core::Point::new(10.0, 20.0),
                crate::core::Size::new(100.0, 400.0),
            ),
            intensity: Vector::new(0.0, -0.02),
        };
        assert!(!stretch.is_empty());
        assert_eq!(stretch.source_x(50.0, 2.0), 50.0);
        assert_eq!(stretch.source_y(10.0, 2.0), 10.0);
        assert_eq!(stretch.source_y(900.0, 2.0), 900.0);
        assert!(close(stretch.source_y(840.0, 2.0), 840.0));
        assert!(stretch.source_y(41.0, 2.0) > 41.0);
        assert!(
            Stretch {
                intensity: Vector::ZERO,
                ..stretch
            }
            .is_empty()
        );
    }
}
