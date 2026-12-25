//! What a finger does in place of hovering: a tap lights a widget up until the next tap
//! elsewhere or a scroll, as in a phone's browser. A drag never does.
use crate::core::mouse;
use crate::core::time::{Duration, Instant};
use crate::core::touch;
use crate::core::window;
use crate::core::{Event, Point, Rectangle};

/// How long a finger must be held in place before it counts as a long press.
pub(crate) const LONG_PRESS: Duration = Duration::from_millis(500);

/// How far (in logical px) a finger may drift and still count as in place.
pub(crate) const SLOP: f32 = 8.0;

/// Follows the finger on a widget. Give it every event, captured or not.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Tap {
    finger: Option<Finger>,
    /// Where the widget was when it was tapped, and the part of its parent in view.
    lit: Option<(Rectangle, Rectangle)>,
}

#[derive(Debug, Clone, Copy)]
struct Finger {
    id: touch::Finger,
    /// Where it came down, in the window and in the widget's own space.
    position: Point,
    cursor: Point,
    at: Instant,
}

impl Tap {
    pub(crate) fn update(
        &mut self,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        match event {
            Event::Touch(touch::Event::FingerPressed { id, position }) => {
                self.finger = cursor.position_over(bounds).map(|cursor| Finger {
                    id: *id,
                    position: *position,
                    cursor,
                    at: Instant::now(),
                });

                if self.finger.is_none() {
                    self.lit = None;
                }
            }
            Event::Touch(touch::Event::FingerMoved { id, position })
                if self.finger.is_some_and(|finger| {
                    finger.id == *id && finger.position.distance(*position) > SLOP
                }) =>
            {
                *self = Self::default();
            }
            Event::Touch(touch::Event::FingerLifted { id, position }) => {
                if let Some(finger) = self.finger.take_if(|finger| finger.id == *id)
                    && finger.at.elapsed() < LONG_PRESS
                    && finger.position.distance(*position) <= SLOP
                {
                    self.lit = Some((bounds, *viewport));
                }
            }
            Event::Touch(touch::Event::FingerLost { id, .. }) => {
                let _ = self.finger.take_if(|finger| finger.id == *id);
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => self.lit = None,
            Event::Window(window::Event::RedrawRequested(_))
                if self.lit.is_some_and(|lit| lit != (bounds, *viewport)) =>
            {
                self.lit = None;
            }
            _ => {}
        }
    }

    /// Whether the last tap was here.
    pub(crate) fn is_lit(&self) -> bool {
        self.lit.is_some()
    }

    /// Whether a finger came down here and has not moved or lifted.
    pub(crate) fn is_down(&self) -> bool {
        self.finger.is_some()
    }

    /// When the finger will have been held for a long press, if that is still to come.
    pub(crate) fn held_at(&self) -> Option<Instant> {
        let at = self.finger?.at + LONG_PRESS;

        (Instant::now() < at).then_some(at)
    }

    /// Whether the finger has been held in place for a long press.
    ///
    /// The cursor is checked too, where a parent shows it: it may keep the finger's moves to itself.
    pub(crate) fn is_held(&self, cursor: mouse::Cursor) -> bool {
        self.finger.is_some_and(|finger| {
            finger.at.elapsed() >= LONG_PRESS
                && cursor
                    .land()
                    .position()
                    .is_none_or(|position| position.distance(finger.cursor) <= SLOP)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finger_is_held_where_the_cursor_is_hidden() {
        let position = Point::new(50.0, 20.0);
        let bounds = Rectangle::new(Point::ORIGIN, crate::core::Size::new(100.0, 40.0));
        let mut tap = Tap::default();

        tap.update(
            &Event::Touch(touch::Event::FingerPressed {
                id: touch::Finger(0),
                position,
            }),
            bounds,
            mouse::Cursor::Available(position),
            &bounds,
        );
        assert!(!tap.is_held(mouse::Cursor::Unavailable));

        std::thread::sleep(LONG_PRESS);
        assert!(tap.is_held(mouse::Cursor::Unavailable));
        assert!(tap.is_held(mouse::Cursor::Levitating(position)));
        assert!(!tap.is_held(mouse::Cursor::Levitating(Point::new(50.0, 30.0))));
    }
}
