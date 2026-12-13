//! Where cached layers are captured and where they land, decided the same way by every
//! renderer (see [`Renderer::draw_cached`](crate::core::Renderer::draw_cached)).
use crate::core::{Point, Rectangle, Size, Transformation};

use std::collections::HashMap;

/// How to capture `bounds`, drawn under `transformation` on a `frame`.
///
/// `None` when they are captured where they are drawn. Content that is drawn smaller than
/// it is, or partly off the frame, is captured apart instead: from the first pixel of the
/// frame on, at the transformation returned, whole and no smaller than unscaled. Only
/// content larger than the frame is shrunk to fit it. `cut` says that something else would
/// cut them where they are drawn.
pub fn apart(
    bounds: Rectangle,
    transformation: Transformation,
    frame: Rectangle,
    scale_factor: f32,
    cut: bool,
) -> Option<Transformation> {
    let area = bounds * transformation;
    let scale = transformation.scale_factor();
    if !cut
        && scale > 0.999
        && area.x >= frame.x
        && area.y >= frame.y
        && area.x + area.width <= frame.x + frame.width + 0.01
        && area.y + area.height <= frame.y + frame.height + 0.01
    {
        return None;
    }

    let scale = scale
        .max(1.0)
        .min(frame.width / bounds.width.max(1.0))
        .min(frame.height / bounds.height.max(1.0));
    // Moved by whole pixels, so text lands on them as it does in place.
    let shift = |at: f32| -(at * scale * scale_factor).floor() / scale_factor;

    Some(Transformation::translate(shift(bounds.x), shift(bounds.y)) * Transformation::scale(scale))
}

/// The whole physical pixels that captured `bounds` touch.
pub fn pixels(bounds: Rectangle, scale_factor: f32) -> Rectangle {
    let bounds = bounds * scale_factor;
    let (left, top) = (
        (bounds.x + 1.0e-2).floor().max(0.0),
        (bounds.y + 1.0e-2).floor().max(0.0),
    );
    let right = (bounds.x + bounds.width - 1.0e-2).ceil().max(left);
    let bottom = (bounds.y + bounds.height - 1.0e-2).ceil().max(top);

    Rectangle::new(Point::new(left, top), Size::new(right - left, bottom - top))
}

/// Where the `pixels` of a capture land, in physical pixels of the frame, when the captured
/// `bounds` land on `target`. `pixels` are at the scale factor they were drawn at.
///
/// A capture that lands at its own size lands on whole pixels, so it stays sharp.
pub fn land(
    pixels: Rectangle,
    captured_at: f32,
    bounds: Rectangle,
    target: Rectangle,
    scale_factor: f32,
) -> Rectangle {
    let area = pixels * (1.0 / captured_at);
    let (scale_x, scale_y) = (target.width / bounds.width, target.height / bounds.height);
    let land = Rectangle {
        x: target.x + (area.x - bounds.x) * scale_x,
        y: target.y + (area.y - bounds.y) * scale_y,
        width: area.width * scale_x,
        height: area.height * scale_y,
    } * scale_factor;

    if (land.width - pixels.width).abs() < 0.05 && (land.height - pixels.height).abs() < 0.05 {
        Rectangle::new(Point::new(land.x.round(), land.y.round()), pixels.size())
    } else {
        land
    }
}

/// Everywhere a capture that lands on `target` can draw: its edges are smoothed over the
/// pixels they touch, and it can be moved by half a pixel.
pub fn reach(target: Rectangle) -> Rectangle {
    target.expand(2.0)
}

/// How content between `start_cached_draw` and `end_cached_draw` is drawn and captured.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Take {
    /// Drawn on the frame, and captured as it is there.
    Placed,
    /// Only captured, on its own under this transformation. It is drawn again for the frame.
    Apart(Transformation),
    /// Only drawn on the frame.
    Live,
}

/// The content that is drawn live while it moves, because it blurs what is under it.
///
/// It stays live until it rests without a blur, so it never switches on the way.
#[derive(Debug, Default)]
pub struct Live {
    contents: HashMap<u64, Content>,
    /// The content captured last, when the frame still needs it.
    again: Option<u64>,
}

#[derive(Debug)]
struct Content {
    /// Where it was drawn last.
    target: Rectangle,
    /// Whether it blurred what was under it there.
    blurs: bool,
    /// Whether it was drawn since the frame started.
    drawn: bool,
    /// Whether the next frame needs to know of it, though this one did not draw it.
    kept: bool,
}

impl Live {
    /// Whether the content of `key` was live when it was drawn last.
    pub fn contains(&self, key: u64) -> bool {
        self.contents.contains_key(&key)
    }

    /// How to take the content of `key`, which lands on `target`. `apart` is the
    /// transformation to capture it on its own under, where the frame does not show it whole.
    pub fn take(&mut self, key: u64, target: Rectangle, apart: Option<Transformation>) -> Take {
        let again = self.again.take() == Some(key);
        match (apart, self.contents.get(&key)) {
            (None, _) => Take::Placed,
            (Some(_), _) if again => Take::Live,
            (Some(_), Some(content)) if content.drawn || content.target != target => Take::Live,
            (Some(apart), _) => Take::Apart(apart),
        }
    }

    /// Ends the content of `key`, taken as `take` on `target`, and returns whether the frame
    /// shows it. When it does not, the content has to be drawn again.
    pub fn end(&mut self, key: u64, target: Rectangle, take: Take, blurs: bool) -> bool {
        if matches!(take, Take::Apart(_)) {
            self.again = Some(key);
            return false;
        }

        let moved = self
            .contents
            .get(&key)
            .is_some_and(|content| content.target != target || content.drawn);
        if blurs || moved {
            let _ = self.contents.insert(
                key,
                Content {
                    target,
                    blurs,
                    drawn: true,
                    kept: false,
                },
            );
        } else {
            let _ = self.contents.remove(&key);
        }
        true
    }

    /// Remembers the content of `key` for another frame.
    pub fn keep(&mut self, key: u64) {
        if let Some(content) = self.contents.get_mut(&key) {
            content.kept = true;
        }
    }

    /// Starts a frame, and forgets the content that the last one neither drew nor kept.
    pub fn next_frame(&mut self) {
        self.again = None;
        self.contents.retain(|_, content| {
            std::mem::take(&mut content.drawn) | std::mem::take(&mut content.kept)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Rectangle = Rectangle {
        x: 0.0,
        y: 0.0,
        width: 400.0,
        height: 300.0,
    };

    fn page() -> Rectangle {
        Rectangle::new(Point::new(10.4, 0.0), Size::new(300.0, 300.0))
    }

    #[test]
    fn what_is_whole_on_the_frame_is_captured_there() {
        assert_eq!(
            apart(page(), Transformation::IDENTITY, FRAME, 2.0, false),
            None
        );
        let moved = Transformation::translate(40.0, 0.0);
        assert_eq!(apart(page(), moved, FRAME, 2.0, false), None);
    }

    #[test]
    fn what_is_cut_or_shrunk_is_captured_whole_and_unscaled() {
        for transformation in [
            Transformation::translate(-200.0, 0.0),
            Transformation::translate(400.0, 0.0),
            Transformation::scale(0.4),
        ] {
            let apart = apart(page(), transformation, FRAME, 2.0, false).expect("captured apart");
            assert_eq!(apart.scale_factor(), 1.0);
            let area = page() * apart;
            // 20.8 pixels from the left is 0.8 from a whole one.
            assert!((area.x - 0.4).abs() < 1.0e-3, "{area:?}");
            assert_eq!(area.y, 0.0);
        }
    }

    #[test]
    fn what_a_clip_cuts_is_captured_apart() {
        assert!(apart(page(), Transformation::IDENTITY, FRAME, 1.0, true).is_some());
    }

    #[test]
    fn what_is_larger_than_the_frame_is_captured_to_fit() {
        let tall = Rectangle::with_size(Size::new(300.0, 900.0));
        let apart =
            apart(tall, Transformation::IDENTITY, FRAME, 1.0, false).expect("captured apart");
        assert_eq!((tall * apart).height, 300.0);
    }

    #[test]
    fn a_capture_at_its_own_size_lands_on_whole_pixels() {
        let bounds = page();
        let pixels = pixels(bounds, 2.0);
        assert_eq!(pixels.x, 20.0);
        let by = |x: f32| Rectangle {
            x: bounds.x + x,
            ..bounds
        };

        let moved = land(pixels, 2.0, bounds, by(7.3), 2.0);
        assert_eq!((moved.x, moved.width), (35.0, pixels.width));

        let grown = Rectangle::new(bounds.position(), bounds.size() * 1.5);
        let grown = land(pixels, 2.0, bounds, grown, 2.0);
        assert!((grown.width - pixels.width * 1.5).abs() < 1.0e-2);
    }

    #[test]
    fn content_captured_apart_is_drawn_again_on_the_frame() {
        let alone = Some(Transformation::IDENTITY);
        let apart = Take::Apart(Transformation::IDENTITY);
        let mut live = Live::default();

        assert_eq!(live.take(1, page(), None), Take::Placed);
        assert!(live.end(1, page(), Take::Placed, false));

        for _ in 0..2 {
            assert_eq!(live.take(1, page(), alone), apart);
            assert!(!live.end(1, page(), apart, false));
            assert_eq!(live.take(1, page(), alone), Take::Live);
            assert!(live.end(1, page(), Take::Live, false));
            assert!(!live.contains(1));
        }

        // The frame ended before it was drawn again.
        assert!(!live.end(1, page(), apart, false));
        live.next_frame();
        assert_eq!(live.take(1, page(), alone), apart);
    }

    #[test]
    fn content_that_blurs_is_live_until_it_rests_without() {
        let at = |x: f32| page() + crate::core::Vector::new(x, 0.0);
        let alone = Some(Transformation::IDENTITY);
        let apart = Take::Apart(Transformation::IDENTITY);
        let mut live = Live::default();

        assert!(live.end(1, at(0.0), Take::Live, true));
        live.next_frame();
        assert_eq!(live.take(1, at(0.0), alone), apart, "at rest");
        assert!(live.contains(1));
        assert_eq!(live.take(1, at(5.0), alone), Take::Live, "moves");

        // The blur ends on the way.
        assert!(live.end(1, at(5.0), Take::Live, false));
        live.next_frame();
        assert_eq!(live.take(1, at(9.0), alone), Take::Live);
        assert!(live.end(1, at(9.0), Take::Live, false));
        live.next_frame();
        assert!(live.contains(1));
        assert_eq!(live.take(1, at(9.0), alone), apart, "rests");

        assert!(live.end(1, at(9.0), Take::Live, false));
        assert!(!live.contains(1));
    }

    #[test]
    fn content_no_frame_draws_or_keeps_is_forgotten() {
        let mut live = Live::default();
        assert!(live.end(1, page(), Take::Live, true));
        live.next_frame();
        live.keep(1);
        live.next_frame();
        assert!(live.contains(1));
        live.next_frame();
        assert!(!live.contains(1));
    }
}
