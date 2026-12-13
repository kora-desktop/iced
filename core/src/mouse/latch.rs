//! Keep one scroll with the widget it began to move.
use crate::keyboard;
use crate::mouse;
use crate::time::{Duration, Instant};
use crate::{Event, Point, Rectangle, Vector};

/// Which widget the wheel scrolls, as one that scrolls sees it.
///
/// As in a browser, a scroll stays with what it began to move: past the end of it,
/// and whatever slides under the pointer. The next scroll goes to what can move then.
///
/// A touchpad's scroll lasts from [`mouse::Event::ScrollStarted`] to
/// [`mouse::Event::ScrollEnded`], its momentum included and however long the fingers
/// rest. Any other goes on while its events come less than [`ScrollLatch::PAUSE`]
/// apart and neither the pointer nor the keyboard's modifiers change.
///
/// A widget keeps one in its state and, for each [`Event`]:
/// 1. calls [`ScrollLatch::hear`];
/// 2. asks [`ScrollLatch::holds`] on a wheel event. If so, its content does not see
///    the event, and the widget scrolls and captures it even if it cannot move;
/// 3. otherwise scrolls only if [`ScrollLatch::begins`] says so and its content left
///    the event, then calls [`ScrollLatch::take`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ScrollLatch {
    owner: Owner,
    /// When the scroll under way last turned the wheel.
    last: Option<Instant>,
    /// Where the pointer was as it began.
    from: Option<Point>,
    /// Whether the platform tells when this scroll ends.
    is_tracked: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Owner {
    #[default]
    Nobody,
    This,
    /// The pointer was elsewhere when the scroll began.
    Elsewhere,
}

impl ScrollLatch {
    /// How long a wheel rests before it begins another scroll, as in Chromium: a hand
    /// takes a new grip on it in less.
    pub const PAUSE: Duration = Duration::from_millis(500);

    /// How far the pointer may stray during a wheel's scroll, as in Chromium.
    const STRAY: f32 = 10.0;

    /// Follows where scrolls begin and end. Every event goes through here, before the
    /// widget or its content handles it.
    pub fn hear(&mut self, event: &Event) {
        match event {
            Event::Mouse(mouse::Event::ScrollStarted) => {
                *self = Self {
                    is_tracked: true,
                    ..Self::default()
                };
            }
            Event::Mouse(mouse::Event::ScrollEnded) => *self = Self::default(),
            // A wheel: a widget that was closed or disabled did not hear the end.
            Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Lines { .. },
            }) if self.is_tracked => *self = Self::default(),
            // What is under the pointer may zoom with the next turn.
            Event::Keyboard(keyboard::Event::ModifiersChanged(_)) if !self.is_tracked => {
                self.owner = Owner::Nobody;
            }
            Event::Mouse(
                mouse::Event::ButtonPressed(_)
                | mouse::Event::ButtonReleased(_)
                | mouse::Event::CursorLeft,
            ) => self.owner = Owner::Nobody,
            _ => {}
        }
    }

    /// Whether the wheel event at `now` goes on with a scroll of this widget.
    ///
    /// A touchpad's scroll stays with the widget when the pointer moves away, as its
    /// momentum does; a wheel's does not.
    pub fn holds(&mut self, cursor: mouse::Cursor, bounds: Rectangle, now: Instant) -> bool {
        let is_over = cursor.is_over(bounds);

        if !self.is_tracked
            && self
                .last
                .is_some_and(|last| now.saturating_duration_since(last) >= Self::PAUSE)
        {
            self.owner = Owner::Nobody;
        }

        self.last = Some(now);

        if !self.is_tracked
            && let (Some(from), Some(at)) = (self.from, cursor.position())
            && from.distance(at) > Self::STRAY
        {
            self.owner = Owner::Nobody;
        }

        if self.owner == Owner::Nobody {
            self.from = cursor.position();
        }

        if !is_over {
            self.owner = match self.owner {
                _ if !self.is_tracked => Owner::Nobody,
                Owner::This => Owner::This,
                Owner::Nobody | Owner::Elsewhere => Owner::Elsewhere,
            };
        }

        self.owner == Owner::This
    }

    /// Whether a scroll this widget does not hold may begin with it, turning by `delta`.
    ///
    /// `can_move` tells for each axis whether the widget can move the way `delta` goes;
    /// see [`ScrollLatch::can_move`]. The larger axis decides, so a page's scroll that
    /// drifts does not begin with a sideways shelf. A diagonal one begins with either.
    pub fn begins(&self, delta: Vector, can_move: [bool; 2]) -> bool {
        let [x, y] = [delta.x.abs(), delta.y.abs()];

        self.owner != Owner::Elsewhere
            && ((can_move[0] && x > 0.0 && x >= y / 2.0)
                || (can_move[1] && y > 0.0 && y >= x / 2.0))
    }

    /// Whether an offset in `0..=max` can move by `delta`.
    pub fn can_move(offset: f32, delta: f32, max: f32) -> bool {
        /// Less is rounding, not content out of view.
        const VISIBLE: f32 = 0.1;

        if delta < 0.0 {
            offset >= VISIBLE
        } else {
            delta > 0.0 && max - offset >= VISIBLE
        }
    }

    /// The widget moved, or is easing there: the scroll under way is its own.
    pub fn take(&mut self) {
        self.owner = Owner::This;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOWN: Vector = Vector::new(0.0, 10.0);

    fn at(ms: u64) -> Instant {
        use std::sync::LazyLock;
        static START: LazyLock<Instant> = LazyLock::new(Instant::now);

        *START + Duration::from_millis(ms)
    }

    fn holds(latch: &mut ScrollLatch, x: f32, ms: u64) -> bool {
        latch.holds(
            mouse::Cursor::Available(Point::new(x, 50.0)),
            Rectangle::with_size(crate::Size::new(100.0, 100.0)),
            at(ms),
        )
    }

    fn started() -> ScrollLatch {
        let mut latch = ScrollLatch::default();
        latch.hear(&Event::Mouse(mouse::Event::ScrollStarted));
        latch
    }

    fn taken(mut latch: ScrollLatch) -> ScrollLatch {
        assert!(!holds(&mut latch, 50.0, 0));
        assert!(latch.begins(DOWN, [false, true]));
        latch.take();
        latch
    }

    #[test]
    fn a_wheel_is_held_until_it_rests() {
        let mut latch = taken(ScrollLatch::default());

        // Half a minute of a wheel with a new grip between its turns.
        for turn in 1..=60 {
            assert!(holds(&mut latch, 50.0, turn * 450));
        }
        assert!(!holds(&mut latch, 50.0, 60 * 450 + 500));
    }

    #[test]
    fn a_touchpad_is_held_until_its_scroll_ends() {
        let mut latch = taken(started());

        assert!(holds(&mut latch, 50.0, 60_000), "fingers that rest");
        latch.hear(&Event::Mouse(mouse::Event::ScrollEnded));
        assert!(!holds(&mut latch, 50.0, 60_010));

        let mut latch = taken(started());
        latch.hear(&Event::Mouse(mouse::Event::ScrollStarted));
        assert!(!holds(&mut latch, 50.0, 10), "the next swipe");
    }

    #[test]
    fn a_wheel_is_no_touchpad_whose_end_was_not_heard() {
        let turned = Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 },
        });
        let mut latch = taken(started());

        latch.hear(&turned);
        assert!(!holds(&mut latch, 50.0, 10));
        latch.take();
        latch.hear(&turned);
        assert!(holds(&mut latch, 50.0, 20));
        latch.hear(&turned);
        assert!(!holds(&mut latch, 150.0, 30), "the pointer left");
    }

    #[test]
    fn a_modifier_takes_a_wheel_but_not_a_touchpads_scroll() {
        let pressed = Event::Keyboard(keyboard::Event::ModifiersChanged(keyboard::Modifiers::CTRL));

        for (latch, is_held) in [(ScrollLatch::default(), false), (started(), true)] {
            let mut latch = taken(latch);
            latch.hear(&pressed);
            assert_eq!(holds(&mut latch, 50.0, 10), is_held);
        }
    }

    #[test]
    fn a_press_or_a_pointer_that_leaves_the_window_lets_go() {
        for event in [
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::CursorLeft,
        ] {
            for latch in [ScrollLatch::default(), started()] {
                let mut latch = taken(latch);
                latch.hear(&Event::Mouse(event));
                assert!(!holds(&mut latch, 50.0, 10), "{event:?}");
            }
        }
    }

    #[test]
    fn a_pointer_that_moves_away_takes_a_wheel_but_not_a_touchpads_momentum() {
        for away in [150.0, 80.0] {
            let mut wheel = taken(ScrollLatch::default());
            assert!(holds(&mut wheel, 55.0, 10), "a hand that is not still");
            assert!(!holds(&mut wheel, away, 20));
            assert!(!holds(&mut wheel, 50.0, 30));
            assert!(wheel.begins(DOWN, [false, true]));
        }

        let mut touchpad = taken(started());
        assert!(holds(&mut touchpad, 150.0, 10));

        // Nor does that momentum move what the pointer comes to.
        let mut other = started();
        assert!(!holds(&mut other, 150.0, 0));
        assert!(!holds(&mut other, 50.0, 10));
        assert!(!other.begins(DOWN, [false, true]));
        other.hear(&Event::Mouse(mouse::Event::ScrollStarted));
        assert!(!holds(&mut other, 50.0, 20));
        assert!(other.begins(DOWN, [false, true]));
    }

    #[test]
    fn the_larger_axis_decides_what_a_scroll_begins_with() {
        let latch = ScrollLatch::default();
        let [shelf, list] = [[true, false], [false, true]];

        for (x, y, on_shelf, on_list) in [
            (1.0, 40.0, false, true),
            (40.0, -1.0, true, false),
            (6.0, 4.0, true, true),
            (0.0, 4.0, false, true),
            (0.0, 0.0, false, false),
        ] {
            let delta = Vector::new(x, y);
            assert_eq!(latch.begins(delta, shelf), on_shelf, "{delta:?}");
            assert_eq!(latch.begins(delta, list), on_list, "{delta:?}");
        }
    }

    #[test]
    fn rounding_is_not_room_to_move() {
        assert!(ScrollLatch::can_move(0.0, 0.01, 100.0));
        assert!(!ScrollLatch::can_move(99.99, 5.0, 100.0));
        assert!(!ScrollLatch::can_move(0.01, -5.0, 100.0));
        assert!(!ScrollLatch::can_move(50.0, 0.0, 100.0));
    }
}
