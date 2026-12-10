//! The clip mask layers draw through, rebuilt only when their clip changes.
use crate::core::Rectangle;
use crate::core::border::Radius;
use crate::engine::rounded_rectangle;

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
        let mut radii = <[f32; 4]>::from(radius);
        for r in &mut radii {
            *r = (*r).min(bounds.width / 2.0).min(bounds.height / 2.0);
        }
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
        if !holds
            && let Some(within) =
                tiny_skia::Rect::from_xywh(within.x, within.y, within.width, within.height)
        {
            self.mask.intersect_path(
                &tiny_skia::PathBuilder::from_rect(within),
                tiny_skia::FillRule::EvenOdd,
                false,
                tiny_skia::Transform::default(),
            );
        }
        self.hold(shape, bounds);
        self.mask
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
