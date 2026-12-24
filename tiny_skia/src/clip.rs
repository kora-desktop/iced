//! The clip mask layers draw through, rebuilt only when their clip changes.
use crate::core::Rectangle;
use crate::core::border::Radius;
#[cfg(feature = "svg")]
use crate::core::{Point, Size};
use crate::engine::rounded_rectangle;

/// What cuts a frame that is drawn only in part.
#[derive(Debug, Clone, Copy)]
pub struct Damage {
    /// The part that is drawn, in whole physical pixels.
    pub part: Rectangle,
    /// What would clip the content if all of the frame was drawn.
    pub whole: Rectangle,
}

impl Damage {
    /// Runs `draw`, which draws only in `areas`, and puts back what it drew outside the part.
    ///
    /// tiny-skia rounds colours differently through a mask, so this is how a shape that a
    /// full redraw draws without one gets the same pixels.
    pub fn cut(
        &self,
        saved: &mut Saved,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        areas: &[Rectangle],
        draw: impl FnOnce(&mut tiny_skia::PixmapMut<'_>),
    ) {
        if !areas
            .iter()
            .any(|area| area.expand(1.0).intersects(&self.part))
        {
            return;
        }
        let (width, height) = (pixels.width() as usize, pixels.height() as usize);
        let column = |x: f32| (x.max(0.0) as usize).min(width);
        let row = |y: f32| (y.max(0.0) as usize).min(height);
        let part = Area {
            left: column(self.part.x),
            top: row(self.part.y),
            right: column(self.part.x + self.part.width),
            bottom: row(self.part.y + self.part.height),
        };

        saved.runs.clear();
        for area in areas {
            // One more pixel around them for the anti-aliased edge.
            let (left, right) = (
                column(area.x.floor() - 1.0),
                column((area.x + area.width).ceil() + 1.0),
            );
            let bottom = row((area.y + area.height).ceil() + 1.0);
            for y in row(area.y.floor() - 1.0)..bottom {
                let sides = if (part.top..part.bottom).contains(&y) {
                    [(left, right.min(part.left)), (left.max(part.right), right)]
                } else {
                    [(left, right), (0, 0)]
                };
                for (from, to) in sides {
                    if from < to {
                        saved
                            .runs
                            .push((y * width + from) * 4..(y * width + to) * 4);
                    }
                }
            }
        }

        let size = saved.runs.iter().map(ExactSizeIterator::len).sum();
        saved.most = saved.most.max(size);
        saved.bytes.clear();
        saved.bytes.reserve_exact(size);
        for run in &saved.runs {
            saved
                .bytes
                .extend_from_slice(&pixels.data_mut()[run.clone()]);
        }

        draw(pixels);

        let mut bytes = saved.bytes.as_slice();
        for run in &saved.runs {
            let (row, rest) = bytes.split_at(run.len());
            pixels.data_mut()[run.clone()].copy_from_slice(row);
            bytes = rest;
        }
    }
}

/// How far from a whole pixel an edge still counts as on it, in pixels: two sums for the same
/// edge can round apart by this much some 10,000 pixels down a scrolled page.
#[cfg(feature = "svg")]
const HAIR: f32 = 0.002;

/// The whole pixel that something from `edge` on starts at: the one that holds `edge`.
///
/// An SVG is placed and sized by it, and a layer shows its SVGs from it on. Both must use it:
/// an SVG that fills its layer would otherwise lose its first pixel, or draw it outside.
#[cfg(feature = "svg")]
pub fn first_pixel(edge: f32) -> f32 {
    (edge + HAIR.copysign(edge)).trunc()
}

/// What cuts the pictures and texts of a layer, in physical pixels.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(feature = "svg"), allow(dead_code))]
pub struct LayerClip {
    pub bounds: Rectangle,
    /// The rounded rectangle that cuts it too, if there is one.
    pub rounded: Option<(Rectangle, Radius)>,
    /// The part of the frame that is drawn, in whole pixels.
    pub part: Rectangle,
}

impl LayerClip {
    /// The part of the layer that is drawn.
    pub fn visible(&self) -> Option<Rectangle> {
        self.part.intersection(&self.bounds)
    }

    /// What cuts its rounded clip: the part alone where that has the bounds of the layer.
    pub fn around_rounded(&self) -> Option<Rectangle> {
        match self.rounded {
            Some((clip, _)) if clip == self.bounds => Some(self.part),
            _ => self.visible(),
        }
    }

    /// The whole pixels of the layer that are drawn.
    #[cfg(feature = "svg")]
    pub fn pixels(&self) -> Option<Rectangle> {
        let visible = self.visible()?;
        let end = |edge: f32| (edge - HAIR).ceil();
        let (left, top) = (first_pixel(visible.x), first_pixel(visible.y));
        let width = end(visible.x + visible.width) - left;
        let height = end(visible.y + visible.height) - top;

        (width > 0.0 && height > 0.0).then_some(Rectangle {
            x: left,
            y: top,
            width,
            height,
        })
    }

    /// Whether the layer shows all of `bounds`.
    #[cfg(feature = "svg")]
    pub fn shows(&self, bounds: Rectangle) -> bool {
        bounds.is_within(&self.bounds.expand(HAIR))
            && !self
                .rounded
                .is_some_and(|(clip, radius)| is_in_a_corner(bounds.expand(2.0), clip, radius))
    }
}

/// Whether `bounds` reaches into one of the corners that `radius` rounds off `container`.
#[cfg(feature = "svg")]
fn is_in_a_corner(bounds: Rectangle, container: Rectangle, radius: Radius) -> bool {
    let (right, bottom) = (
        container.x + container.width,
        container.y + container.height,
    );
    let corner = |radius: f32, x: f32, y: f32| {
        radius > 0.0
            && bounds.intersects(&Rectangle::new(Point::new(x, y), Size::new(radius, radius)))
    };
    let [top_left, top_right, bottom_right, bottom_left] = <[f32; 4]>::from(radius);

    corner(top_left, container.x, container.y)
        || corner(top_right, right - top_right, container.y)
        || corner(bottom_right, right - bottom_right, bottom - bottom_right)
        || corner(bottom_left, container.x, bottom - bottom_left)
}

/// The pixels [`Damage::cut`] puts back, in memory kept between frames: a new buffer for
/// most of a 4K frame costs more than drawing the box.
#[derive(Debug, Default)]
pub struct Saved {
    bytes: Vec<u8>,
    runs: Vec<std::ops::Range<usize>>,
    /// The most bytes saved at once in this frame, and in the one before.
    most: usize,
    before: usize,
}

impl Saved {
    /// Ends a frame, and gives back memory the last two frames had little use for.
    pub fn trim(&mut self) {
        let needed = self.most.max(self.before);
        if self.bytes.capacity() > needed * 2 {
            self.bytes.clear();
            self.bytes.shrink_to(needed);
            self.runs = Vec::new();
        }
        self.before = std::mem::take(&mut self.most);
    }
}

/// What a clip mask holds, kept next to it from frame to frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct Held {
    shape: Option<Shape>,
    covered: Covered,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Shape {
    Rectangle(Rectangle),
    Rounded(Rectangle, [f32; 4], Rectangle),
}

/// Where the mask may be other than zero.
#[derive(Debug, Clone, Copy, Default)]
enum Covered {
    #[default]
    Unknown,
    Within(Area),
}

/// Whole pixels: columns `left..right`, rows `top..bottom`.
#[derive(Debug, Clone, Copy)]
struct Area {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}

/// A clip mask with what it holds, so a layer clipped as the one before it
/// draws through the same mask, and a new clip clears only what the last one
/// covered. A page whose positioned boxes share their parent's clip had every
/// box clear and refill a mask the size of the frame.
#[derive(Debug)]
pub struct Clip<'a> {
    mask: &'a mut tiny_skia::Mask,
    held: &'a mut Held,
}

impl<'a> Clip<'a> {
    pub fn new(mask: &'a mut tiny_skia::Mask, held: &'a mut Held) -> Self {
        Self { mask, held }
    }

    /// The mask as it is.
    pub fn mask(&self) -> &tiny_skia::Mask {
        self.mask
    }

    /// Clips to `bounds`, in physical pixels.
    pub fn rectangle(&mut self, bounds: Rectangle) -> &tiny_skia::Mask {
        let shape = Shape::Rectangle(bounds);
        if self.held.shape != Some(shape) {
            self.clear();
            self.mask.fill_path(
                &tiny_skia::PathBuilder::from_rect(
                    tiny_skia::Rect::from_xywh(bounds.x, bounds.y, bounds.width, bounds.height)
                        .expect("Create clip rectangle"),
                ),
                tiny_skia::FillRule::EvenOdd,
                false,
                tiny_skia::Transform::default(),
            );
            self.hold(shape, bounds);
        }
        self.mask
    }

    /// Clips to a *rounded* rectangle, so primitives drawn against it are
    /// clipped to the rounded corners (like CSS `overflow: hidden` on a rounded box).
    ///
    /// `radius` is in the same physical-pixel space as `bounds`.
    /// Only the part `within` is kept, cut as the damage is cleared: a partial redraw
    /// paints its damage and nothing past it.
    pub fn rounded(
        &mut self,
        bounds: Rectangle,
        radius: Radius,
        within: Rectangle,
    ) -> &tiny_skia::Mask {
        let radii = crate::graphics::layer::fitted_radii(radius.into(), bounds.size());
        let shape = Shape::Rounded(bounds, radii, within);
        if self.held.shape == Some(shape) {
            return self.mask;
        }
        self.clear();

        // Anti-alias so the rounded corners are smooth, matching the card border.
        self.mask.fill_path(
            &crate::curve::fine(
                &rounded_rectangle(bounds, radii),
                tiny_skia::Transform::default(),
            ),
            tiny_skia::FillRule::EvenOdd,
            true,
            tiny_skia::Transform::default(),
        );

        // Cutting a mask walks the whole frame; nothing is cut when `within`
        // holds every pixel the corners touch.
        let area = self.area(bounds);
        let holds = within.x <= area.left as f32
            && within.y <= area.top as f32
            && within.x + within.width >= area.right as f32
            && within.y + within.height >= area.bottom as f32;
        if !holds {
            self.cut(area, within);
        }
        self.hold(shape, bounds);
        self.mask
    }

    /// Leaves of the mask, which covers no more than `area`, what is `within`.
    fn cut(&mut self, area: Area, within: Rectangle) {
        let (right, bottom) = (within.x + within.width, within.y + within.height);
        let is_whole = |edge: f32| edge.fract() == 0.0;

        // Between pixels, tiny-skia decides which ones are in.
        if ![within.x, within.y, right, bottom]
            .into_iter()
            .all(is_whole)
        {
            if let Some(within) =
                tiny_skia::Rect::from_xywh(within.x, within.y, within.width, within.height)
            {
                self.mask.intersect_path(
                    &tiny_skia::PathBuilder::from_rect(within),
                    tiny_skia::FillRule::EvenOdd,
                    false,
                    tiny_skia::Transform::default(),
                );
            }
            return;
        }

        let width = self.mask.width() as usize;
        let columns = |x: f32| (x.max(0.0) as usize).clamp(area.left, area.right.max(area.left));
        let (left, right) = (columns(within.x), columns(right));
        let data = self.mask.data_mut();
        for row in area.top..area.bottom {
            let line = &mut data[row * width..(row + 1) * width];
            if (row as f32) < within.y || row as f32 >= bottom {
                line[area.left..area.right.max(area.left)].fill(0);
            } else {
                line[area.left..left].fill(0);
                line[right..area.right.max(right)].fill(0);
            }
        }
    }

    /// The mask to change in place; what it holds is then unknown.
    #[cfg(any(test, feature = "image"))]
    pub fn edit(&mut self) -> &mut tiny_skia::Mask {
        *self.held = Held::default();
        self.mask
    }

    fn hold(&mut self, shape: Shape, bounds: Rectangle) {
        *self.held = Held {
            shape: Some(shape),
            covered: Covered::Within(self.area(bounds)),
        };
    }

    /// The pixels `bounds` reaches, with one more around them for the
    /// anti-aliased edge.
    fn area(&self, bounds: Rectangle) -> Area {
        let width = self.mask.width() as usize;
        let height = self.mask.height() as usize;
        let at = |value: f32, limit: usize| (value.max(0.0) as usize).min(limit);
        Area {
            left: at(bounds.x.floor() - 1.0, width),
            top: at(bounds.y.floor() - 1.0, height),
            right: at((bounds.x + bounds.width).ceil() + 1.0, width),
            bottom: at((bounds.y + bounds.height).ceil() + 1.0, height),
        }
    }

    fn clear(&mut self) {
        match self.held.covered {
            Covered::Unknown => self.mask.clear(),
            Covered::Within(area) => {
                let width = self.mask.width() as usize;
                if area.left < area.right {
                    let data = self.mask.data_mut();
                    for row in area.top..area.bottom {
                        data[row * width + area.left..row * width + area.right].fill(0);
                    }
                }
            }
        }
        *self.held = Held::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_pixels_keep_their_memory_until_frames_need_less() {
        let frame = |saved: &mut Saved, size: u32| {
            let mut pixmap = tiny_skia::Pixmap::new(size, size).expect("Create pixmap");
            let whole = Rectangle::with_size(crate::core::Size::new(size as f32, size as f32));
            let damage = Damage {
                part: Rectangle {
                    width: 4.0,
                    ..whole
                },
                whole,
            };
            damage.cut(saved, &mut pixmap.as_mut(), &[whole], |pixels| {
                pixels.data_mut().fill(255);
            });
            saved.trim();
            let left = pixmap.data().chunks(4).filter(|pixel| pixel[3] == 255);
            assert_eq!(left.count(), 4 * size as usize, "only the part is drawn");
        };
        let mut saved = Saved::default();
        frame(&mut saved, 400);
        let large = saved.bytes.capacity();
        assert!(large >= 396 * 400 * 4);
        frame(&mut saved, 400);
        assert_eq!(saved.bytes.capacity(), large);

        for _ in 0..3 {
            frame(&mut saved, 100);
        }
        assert!(saved.bytes.capacity() <= 2 * 100 * 100 * 4);

        // Frames that save nothing.
        for _ in 0..3 {
            saved.trim();
        }
        assert_eq!(saved.bytes.capacity(), 0);
    }

    fn rebuilt(width: u32, height: u32, build: impl FnOnce(&mut Clip<'_>)) -> Vec<u8> {
        let mut mask = tiny_skia::Mask::new(width, height).unwrap();
        let mut held = Held::default();
        build(&mut Clip::new(&mut mask, &mut held));
        mask.data().to_vec()
    }

    #[test]
    fn a_new_clip_leaves_nothing_of_the_last() {
        let first = Rectangle::new([3.5, 4.25].into(), [40.0, 30.0].into());
        let second = Rectangle::new([30.0, 20.5].into(), [20.25, 18.0].into());
        let within = Rectangle::new([0.0, 0.0].into(), [64.0, 48.0].into());
        let cut = Rectangle::new([10.0, 10.0].into(), [30.0, 30.0].into());

        let mut mask = tiny_skia::Mask::new(64, 48).unwrap();
        let mut held = Held::default();
        let mut clip = Clip::new(&mut mask, &mut held);

        let _ = clip.rounded(first, 8.0.into(), within);
        let _ = clip.rectangle(second);
        assert_eq!(
            clip.mask().data(),
            rebuilt(64, 48, |clip| {
                let _ = clip.rectangle(second);
            })
        );

        let _ = clip.rounded(first, 8.0.into(), cut);
        assert_eq!(
            clip.mask().data(),
            rebuilt(64, 48, |clip| {
                let _ = clip.rounded(first, 8.0.into(), cut);
            })
        );

        let _ = clip.rectangle(first);
        let _ = clip.rounded(second, 4.0.into(), within);
        assert_eq!(
            clip.mask().data(),
            rebuilt(64, 48, |clip| {
                let _ = clip.rounded(second, 4.0.into(), within);
            })
        );
    }

    #[test]
    fn a_rounded_clip_within_the_damage_is_not_cut() {
        let bounds = Rectangle::new([2.5, 3.0].into(), [20.0, 12.0].into());
        let whole = Rectangle::new([0.0, 0.0].into(), [32.0, 24.0].into());

        let kept = rebuilt(32, 24, |clip| {
            let _ = clip.rounded(bounds, 6.0.into(), whole);
        });
        let mut cut = tiny_skia::Mask::new(32, 24).unwrap();
        cut.fill_path(
            &crate::curve::fine(
                &rounded_rectangle(bounds, [6.0; 4]),
                tiny_skia::Transform::default(),
            ),
            tiny_skia::FillRule::EvenOdd,
            true,
            tiny_skia::Transform::default(),
        );
        cut.intersect_path(
            &tiny_skia::PathBuilder::from_rect(
                tiny_skia::Rect::from_xywh(0.0, 0.0, 32.0, 24.0).unwrap(),
            ),
            tiny_skia::FillRule::EvenOdd,
            false,
            tiny_skia::Transform::default(),
        );
        assert_eq!(kept, cut.data());
    }

    #[test]
    fn an_edited_mask_is_built_again() {
        let bounds = Rectangle::new([4.0, 4.0].into(), [16.0, 16.0].into());
        let mut mask = tiny_skia::Mask::new(32, 32).unwrap();
        let mut held = Held::default();
        let mut clip = Clip::new(&mut mask, &mut held);

        let _ = clip.rectangle(bounds);
        clip.edit().clear();
        let _ = clip.rectangle(bounds);
        assert_eq!(
            clip.mask().data(),
            rebuilt(32, 32, |clip| {
                let _ = clip.rectangle(bounds);
            })
        );
    }
}
