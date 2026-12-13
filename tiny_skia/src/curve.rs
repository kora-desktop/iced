//! Curves cut into short chords on the target before tiny-skia fills them.
//!
//! tiny-skia cuts each curve into chords that stray up to a quarter of a pixel
//! from it, all on the inside of a convex curve, so every circle and rounded
//! corner it fills covers too little of its edge pixels: 2 to 11% at radii from
//! 2 to 80 pixels. Chords within `TOLERANCE` of the curve lose nothing visible.
use std::borrow::Cow;

use tiny_skia::{Path, PathBuilder, PathSegment, Point, Transform};

/// The largest gap between a curve and its chords, in target pixels.
const TOLERANCE: f64 = 1.0 / 64.0;

/// How much finer than tiny-skia's own a stroke's outline follows its curves:
/// tiny-skia lets it stray a quarter of a pixel.
const FINER: f32 = 16.0;

/// `path` with its curves replaced by chords that stay within `TOLERANCE` of them
/// once `transform` maps them on the target, still in the space of `path`.
pub(crate) fn fine(path: &Path, transform: Transform) -> Cow<'_, Path> {
    if !path
        .segments()
        .any(|segment| matches!(segment, PathSegment::QuadTo(..) | PathSegment::CubicTo(..)))
    {
        return Cow::Borrowed(path);
    }
    let Some(back) = transform.invert() else {
        return Cow::Borrowed(path);
    };

    let on_target = |point: Point| {
        let mut points = [point];
        transform.map_points(&mut points);
        kurbo::Point::new(f64::from(points[0].x), f64::from(points[0].y))
    };
    let elements = path.segments().map(|segment| match segment {
        PathSegment::MoveTo(p) => kurbo::PathEl::MoveTo(on_target(p)),
        PathSegment::LineTo(p) => kurbo::PathEl::LineTo(on_target(p)),
        PathSegment::QuadTo(p1, p) => kurbo::PathEl::QuadTo(on_target(p1), on_target(p)),
        PathSegment::CubicTo(p1, p2, p) => {
            kurbo::PathEl::CurveTo(on_target(p1), on_target(p2), on_target(p))
        }
        PathSegment::Close => kurbo::PathEl::ClosePath,
    });

    let mut builder = PathBuilder::new();
    let local = |point: kurbo::Point| {
        let mut points = [Point::from_xy(point.x as f32, point.y as f32)];
        back.map_points(&mut points);
        points[0]
    };
    kurbo::flatten(elements, TOLERANCE, |element| match element {
        kurbo::PathEl::MoveTo(p) => {
            let p = local(p);
            builder.move_to(p.x, p.y);
        }
        kurbo::PathEl::LineTo(p) => {
            let p = local(p);
            builder.line_to(p.x, p.y);
        }
        kurbo::PathEl::ClosePath => builder.close(),
        // `flatten` leaves no curves.
        kurbo::PathEl::QuadTo(..) | kurbo::PathEl::CurveTo(..) => {}
    });

    builder.finish().map_or(Cow::Borrowed(path), Cow::Owned)
}

/// Strokes `path` as `PixmapMut::stroke_path` does, with the outline's curves
/// cut by `fine`. Hairlines, which tiny-skia draws without an outline, are left
/// to it.
pub(crate) fn stroke(
    pixels: &mut tiny_skia::PixmapMut<'_>,
    path: &Path,
    paint: &tiny_skia::Paint<'_>,
    stroke: &tiny_skia::Stroke,
    transform: Transform,
    mask: Option<&tiny_skia::Mask>,
) {
    if hairline(paint, stroke, transform) {
        pixels.stroke_path(path, paint, stroke, transform, mask);
        return;
    }

    let resolution = tiny_skia::PathStroker::compute_resolution_scale(&transform);
    let dashed;
    let path = match &stroke.dash {
        Some(dash) => {
            let Some(path) = path.dash(dash, resolution) else {
                return;
            };
            dashed = path;
            &dashed
        }
        None => path,
    };
    let Some(outline) = path.stroke(stroke, resolution * FINER) else {
        return;
    };

    pixels.fill_path(
        &fine(&outline, transform),
        paint,
        tiny_skia::FillRule::Winding,
        transform,
        mask,
    );
}

/// Whether tiny-skia draws this stroke as a hairline (its `treat_as_hairline`).
pub(crate) fn hairline(
    paint: &tiny_skia::Paint<'_>,
    stroke: &tiny_skia::Stroke,
    transform: Transform,
) -> bool {
    if stroke.width == 0.0 {
        return true;
    }
    if !paint.anti_alias {
        return false;
    }

    let fast_length = |x: f32, y: f32| {
        let (x, y) = (x.abs(), y.abs());
        x.max(y) + x.min(y) / 2.0
    };
    let (w, t) = (stroke.width, transform);
    fast_length(t.sx * w, t.ky * w) <= 1.0 && fast_length(t.kx * w, t.sy * w) <= 1.0
}

#[cfg(test)]
mod tests {
    use crate::core::renderer::Quad;
    use crate::core::{Background, Border, Color, Rectangle, Transformation};
    use crate::engine::Engine;

    /// The part of pixel (`px`, `py`) inside the disc, integrated in thin columns.
    fn exact(cx: f64, cy: f64, r: f64, px: f64, py: f64) -> f64 {
        const COLUMNS: usize = 256;
        (0..COLUMNS)
            .map(|i| {
                let x = px + (i as f64 + 0.5) / COLUMNS as f64;
                let half = (r * r - (x - cx) * (x - cx)).max(0.0).sqrt();
                ((cy + half).min(py + 1.0) - (cy - half).max(py)).max(0.0)
            })
            .sum::<f64>()
            / COLUMNS as f64
    }

    /// How much more of its edge pixels a circle quad covers than the disc does,
    /// on average over the pixels and over eight places across a pixel.
    fn edge_error(radius: f32, scale: f32) -> f64 {
        let mut errors = Vec::new();
        for place in 0..8 {
            let (x, y) = (
                1.0 + place as f32 * 0.37 % 1.0,
                1.0 + place as f32 * 0.61 % 1.0,
            );
            let size = ((y.max(x) + 2.0 * radius) * scale).ceil() as u32 + 2;
            let mut pixmap = tiny_skia::Pixmap::new(size, size).unwrap();
            let mask = tiny_skia::Mask::new(size, size).unwrap();
            Engine::new().draw_quad(
                &Quad {
                    bounds: Rectangle {
                        x: x / scale,
                        y: y / scale,
                        width: 2.0 * radius,
                        height: 2.0 * radius,
                    },
                    border: Border::default().rounded(radius),
                    snap: false,
                    ..Quad::default()
                },
                &Background::Color(Color::WHITE),
                Transformation::scale(scale),
                &mut pixmap.as_mut(),
                &mask,
                Rectangle::new(
                    crate::core::Point::ORIGIN,
                    crate::core::Size::new(size as f32, size as f32),
                ),
                false,
                None,
                crate::core::css::Only::default(),
                None,
            );

            let r = f64::from(radius * scale);
            let (cx, cy) = (f64::from(x) + r, f64::from(y) + r);
            for (px, py) in (0..size).flat_map(|py| (0..size).map(move |px| (px, py))) {
                let expected = exact(cx, cy, r, f64::from(px), f64::from(py));
                if (0.03..0.97).contains(&expected) {
                    let alpha = f64::from(pixmap.pixel(px, py).unwrap().alpha()) / 255.0;
                    errors.push(alpha - expected);
                }
            }
        }
        errors.iter().sum::<f64>() / errors.len() as f64
    }

    #[test]
    fn a_circle_covers_its_edge_pixels_as_much_as_the_disc_does() {
        for radius in [2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 20.0, 40.0] {
            for scale in [1.0, 1.25, 1.5, 2.0] {
                let error = edge_error(radius, scale);
                assert!(
                    error.abs() < 0.012,
                    "radius {radius} at {scale}x: edge pixels off by {error:+.4} on average"
                );
            }
        }
    }
}
