//! Keeps the pixels of large opaque gradients, which a canvas often draws again the same.
use crate::core::{Rectangle, Transformation};

/// The least pixels worth keeping; below it, drawing costs less than looking.
const LEAST: usize = 128 * 128;

/// How many gradients are kept at once.
const MOST: usize = 4;

/// The gradients drawn lately.
#[derive(Debug, Default)]
pub struct Covers {
    /// The latest one last.
    kept: Vec<Cover>,
    /// Counts the frames.
    frame: u64,
}

#[derive(Debug)]
struct Cover {
    path: tiny_skia::Path,
    paint: tiny_skia::Paint<'static>,
    transformation: Transformation,
    within: Span,
    /// Its pixels inside `within`, once it was drawn the same twice.
    pixels: Option<Vec<u8>>,
    used: u64,
}

/// The whole pixels of a rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Span {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}

impl Span {
    /// Runs `each` for every row, with where it starts in a picture `width` wide and here.
    fn rows(
        self,
        width: usize,
        mut each: impl FnMut(std::ops::Range<usize>, std::ops::Range<usize>),
    ) {
        let length = (self.right - self.left) * 4;
        for (row, y) in (self.top..self.bottom).enumerate() {
            let start = (y * width + self.left) * 4;
            each(start..start + length, row * length..(row + 1) * length);
        }
    }
}

impl Covers {
    /// Lets go of what the last frames did not draw.
    pub fn trim(&mut self) {
        let frame = self.frame;
        self.kept.retain(|cover| frame - cover.used <= 2);
        self.frame += 1;
    }

    /// Fills `path` as `pixels.fill_path` does with no mask, from what was kept of it.
    pub fn fill(
        &mut self,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        path: &tiny_skia::Path,
        paint: &tiny_skia::Paint<'static>,
        rule: tiny_skia::FillRule,
        transformation: Transformation,
    ) {
        let transform = crate::engine::into_transform(transformation);
        let draw = |pixels: &mut tiny_skia::PixmapMut<'_>, path: &tiny_skia::Path| {
            pixels.fill_path(
                &crate::curve::fine(path, transform),
                paint,
                rule,
                transform,
                None,
            );
        };
        let Some((placed, within)) = covers(pixels, path, paint, transformation) else {
            return draw(pixels, path);
        };
        let width = pixels.width() as usize;

        let found = self.kept.iter().position(|cover| {
            cover.within == within
                && cover.transformation == transformation
                && cover.path == *path
                && cover.paint == *paint
        });
        let mut cover = match found {
            Some(found) => self.kept.remove(found),
            None => {
                draw(pixels, path);
                if self.kept.len() == MOST {
                    let _ = self.kept.remove(0);
                }
                self.kept.push(Cover {
                    path: path.clone(),
                    paint: paint.clone(),
                    transformation,
                    within,
                    pixels: None,
                    used: self.frame,
                });
                return;
            }
        };
        cover.used = self.frame;

        if let Some(kept) = &cover.pixels {
            within.rows(width, |there, here| {
                pixels.data_mut()[there].copy_from_slice(&kept[here]);
            });
            // The edges, which may cover a part of a pixel.
            let (left, top) = (within.left as f32, within.top as f32);
            let (right, bottom) = (within.right as f32, within.bottom as f32);
            let mut paint = paint.clone();
            paint.shader.transform(transform);
            for (l, t, r, b) in [
                (placed.left(), placed.top(), placed.right(), top),
                (placed.left(), bottom, placed.right(), placed.bottom()),
                (placed.left(), top, left, bottom),
                (right, top, placed.right(), bottom),
            ] {
                if l < r
                    && t < b
                    && let Some(edge) = tiny_skia::Rect::from_ltrb(l, t, r, b)
                {
                    pixels.fill_path(
                        &tiny_skia::PathBuilder::from_rect(edge),
                        &paint,
                        rule,
                        tiny_skia::Transform::identity(),
                        None,
                    );
                }
            }
        } else {
            draw(pixels, path);
            let mut kept =
                Vec::with_capacity((within.right - within.left) * (within.bottom - within.top) * 4);
            within.rows(width, |there, _| {
                kept.extend_from_slice(&pixels.data_mut()[there]);
            });
            cover.pixels = Some(kept);
        }
        self.kept.push(cover);
    }
}

/// Where a fill that hides a large rectangle lands, and the whole pixels it hides.
fn covers(
    pixels: &tiny_skia::PixmapMut<'_>,
    path: &tiny_skia::Path,
    paint: &tiny_skia::Paint<'_>,
    transformation: Transformation,
) -> Option<(tiny_skia::Rect, Span)> {
    let opaque = matches!(paint.shader, tiny_skia::Shader::LinearGradient(_))
        && paint.shader.is_opaque()
        && paint.blend_mode == tiny_skia::BlendMode::SourceOver;
    if !opaque || !is_rectangle(path) {
        return None;
    }
    let bounds = path.bounds();
    let placed = Rectangle {
        x: bounds.x(),
        y: bounds.y(),
        width: bounds.width(),
        height: bounds.height(),
    } * transformation;
    let placed = tiny_skia::Rect::from_ltrb(
        placed.x,
        placed.y,
        placed.x + placed.width,
        placed.y + placed.height,
    )?;
    let inside = |value: f32, most: u32| value.clamp(0.0, most as f32) as usize;
    let within = Span {
        left: inside(placed.left().ceil(), pixels.width()),
        top: inside(placed.top().ceil(), pixels.height()),
        right: inside(placed.right().floor(), pixels.width()),
        bottom: inside(placed.bottom().floor(), pixels.height()),
    };
    let area = within.right.saturating_sub(within.left) * within.bottom.saturating_sub(within.top);
    (area >= LEAST).then_some((placed, within))
}

/// Whether `path` is one rectangle with upright sides.
fn is_rectangle(path: &tiny_skia::Path) -> bool {
    use tiny_skia::PathSegment::{Close, LineTo, MoveTo};

    let mut points = Vec::with_capacity(5);
    let mut closed = false;
    for segment in path.segments() {
        match segment {
            MoveTo(point) if points.is_empty() => points.push(point),
            LineTo(point) if !closed && points.len() < 5 => points.push(point),
            Close => closed = true,
            _ => return false,
        }
    }
    if points.len() == 5 && points.first() == points.last() {
        let _ = points.pop();
    }
    let [a, b, c, d] = points[..] else {
        return false;
    };
    (a.x == b.x && b.y == c.y && c.x == d.x && d.y == a.y)
        || (a.y == b.y && b.x == c.x && c.y == d.y && d.x == a.x)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(end: (f32, f32), last: tiny_skia::Color) -> tiny_skia::Paint<'static> {
        tiny_skia::Paint {
            shader: tiny_skia::LinearGradient::new(
                tiny_skia::Point { x: 3.0, y: 5.0 },
                tiny_skia::Point { x: end.0, y: end.1 },
                vec![
                    tiny_skia::GradientStop::new(
                        0.0,
                        tiny_skia::Color::from_rgba8(9, 80, 200, 255),
                    ),
                    tiny_skia::GradientStop::new(
                        0.4,
                        tiny_skia::Color::from_rgba8(250, 9, 30, 255),
                    ),
                    tiny_skia::GradientStop::new(1.0, last),
                ],
                tiny_skia::SpreadMode::Pad,
                tiny_skia::Transform::identity(),
            )
            .expect("a gradient"),
            ..tiny_skia::Paint::default()
        }
    }

    /// What three frames of the same fill leave over a picture, and how many are kept whole.
    fn frames(paint: &tiny_skia::Paint<'static>, rect: [f32; 4]) -> (Vec<Vec<u8>>, usize) {
        let mut covers = Covers::default();
        let path = tiny_skia::PathBuilder::from_rect(
            tiny_skia::Rect::from_ltrb(rect[0], rect[1], rect[2], rect[3]).expect("a rectangle"),
        );
        let frames = (0..3)
            .map(|_| {
                let mut pixmap = tiny_skia::Pixmap::new(400, 300).expect("a picture");
                pixmap.fill(tiny_skia::Color::from_rgba8(40, 200, 90, 255));
                covers.fill(
                    &mut pixmap.as_mut(),
                    &path,
                    paint,
                    tiny_skia::FillRule::Winding,
                    Transformation::scale(1.5),
                );
                covers.trim();
                pixmap.take()
            })
            .collect();
        let whole = covers.kept.iter().filter(|c| c.pixels.is_some()).count();
        (frames, whole)
    }

    #[test]
    fn a_kept_gradient_has_the_pixels_of_a_drawn_one() {
        let last = tiny_skia::Color::from_rgba8(20, 220, 120, 255);
        for end in [(3.0, 190.0), (260.0, 5.0), (240.0, 170.0)] {
            for rect in [
                [0.0, 0.0, 400.0, 300.0],
                [10.3, 7.1, 240.9, 180.7],
                [-40.0, 20.2, 300.0, 163.0],
            ] {
                let (frames, whole) = frames(&gradient(end, last), rect);
                assert_eq!(whole, 1);
                assert!(frames[0] == frames[1], "{end:?} {rect:?}");
                assert!(frames[0] == frames[2], "{end:?} {rect:?}");
            }
        }
    }

    #[test]
    fn a_clear_or_small_gradient_is_drawn() {
        let clear = tiny_skia::Color::from_rgba8(20, 220, 120, 100);
        let (_, whole) = frames(&gradient((3.0, 190.0), clear), [0.0, 0.0, 400.0, 300.0]);
        assert_eq!(whole, 0);

        let last = tiny_skia::Color::from_rgba8(20, 220, 120, 255);
        let (_, whole) = frames(&gradient((3.0, 190.0), last), [0.0, 0.0, 40.0, 30.0]);
        assert_eq!(whole, 0);
    }
}
