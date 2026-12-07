//! How often a shell rebuilds the accessibility tree.
use crate::core::time::{Duration, Instant};
use crate::core::{Event, mouse, touch};

/// The shortest time between two rebuilds while things only move.
pub const MOTION_INTERVAL: Duration = Duration::from_millis(100);

/// How long frames drawn after the last motion input still count as motion
/// (a fling coming to rest), so an endless animation stops counting.
const FLING_LIMIT: Duration = Duration::from_secs(3);

/// Paces accessibility tree rebuilds. Every rebuild makes assistive
/// technology read the tree again, and on iOS it reads on the thread that
/// draws. Input that can change what a screen reader reads rebuilds at once.
/// Motion (a drag, a wheel, a pointer moving, the frames of a fling) only
/// moves things, so it rebuilds at most every [`MOTION_INTERVAL`] and once
/// more after it stops.
#[derive(Debug, Default)]
pub struct Pacing {
    dirty: bool,
    moving: bool,
    last_motion: Option<Instant>,
    last_activity: Option<Instant>,
    last_rebuild: Option<Instant>,
}

impl Pacing {
    /// Records input events for one window.
    pub fn input(&mut self, events: &[Event], now: Instant) {
        if events.iter().any(is_motion) {
            self.moving = true;
            self.last_motion = Some(now);
            self.last_activity = Some(now);
        }
        if !events.iter().all(is_motion) {
            self.dirty = true;
        }
    }

    /// Records a drawn frame, which counts as motion shortly after motion
    /// input: a fling keeps scrolling with no input.
    pub fn drew(&mut self, now: Instant) {
        if self.moving
            && self
                .last_motion
                .is_some_and(|last| now.duration_since(last) < FLING_LIMIT)
        {
            self.last_activity = Some(now);
        }
    }

    /// Records a change to what the tree holds (a rebuilt interface, a new
    /// window, a focus change), which rebuilds at once.
    pub fn changed(&mut self) {
        self.dirty = true;
    }

    /// Whether a rebuild is waiting, now or later.
    pub fn is_pending(&self) -> bool {
        self.dirty || self.moving
    }

    /// Whether the tree should be rebuilt now.
    pub fn is_due(&self, now: Instant) -> bool {
        self.dirty || self.moving && self.since(self.last_rebuild, now) >= MOTION_INTERVAL
    }

    /// When the loop must wake for a rebuild that motion left waiting.
    pub fn next_due(&self) -> Option<Instant> {
        if self.dirty || !self.moving {
            return None;
        }
        // Not before a full interval passes with nothing moving.
        self.last_rebuild
            .max(self.last_activity)
            .map(|last| last + MOTION_INTERVAL)
    }

    /// Records a rebuild. Motion stays pending until a rebuild that follows
    /// a full interval with nothing moving, so the tree ends where things
    /// came to rest.
    pub fn rebuilt(&mut self, now: Instant) {
        if self.since(self.last_activity, now) >= MOTION_INTERVAL {
            self.moving = false;
        }
        self.dirty = false;
        self.last_rebuild = Some(now);
    }

    fn since(&self, then: Option<Instant>, now: Instant) -> Duration {
        then.map_or(Duration::MAX, |then| now.duration_since(then))
    }
}

fn is_motion(event: &Event) -> bool {
    matches!(
        event,
        Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::WheelScrolled { .. })
            | Event::Touch(touch::Event::FingerMoved { .. })
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Point, touch::Finger};

    const FRAME: Duration = Duration::from_micros(8_333);

    fn moved(y: f32) -> Event {
        Event::Touch(touch::Event::FingerMoved {
            id: Finger(0),
            position: Point::new(0.0, y),
        })
    }

    fn pressed() -> Event {
        Event::Touch(touch::Event::FingerPressed {
            id: Finger(0),
            position: Point::ORIGIN,
        })
    }

    fn lifted() -> Event {
        Event::Touch(touch::Event::FingerLifted {
            id: Finger(0),
            position: Point::ORIGIN,
        })
    }

    /// One loop turn as a shell runs it: records `events` and a drawn frame
    /// when `drew`, rebuilds when due, and says whether it did.
    fn turn(pacing: &mut Pacing, now: Instant, events: &[Event], drew: bool) -> bool {
        pacing.input(events, now);
        if drew {
            pacing.drew(now);
        }
        let due = pacing.is_due(now);
        if due {
            pacing.rebuilt(now);
        }
        due
    }

    /// Wakes at `next_due` until nothing waits, counting rebuilds.
    fn settle(pacing: &mut Pacing) -> usize {
        let mut rebuilds = 0;
        while let Some(at) = pacing.next_due() {
            assert!(turn(pacing, at, &[], false), "due when it said");
            rebuilds += 1;
            assert!(rebuilds < 10, "never settles");
        }
        assert!(!pacing.is_pending());
        rebuilds
    }

    #[test]
    fn a_drag_rebuilds_at_most_every_interval_then_once_at_rest() {
        let start = Instant::now();
        let mut pacing = Pacing::default();

        assert!(
            turn(&mut pacing, start, &[pressed()], false),
            "a press rebuilds"
        );
        // One second of 120 Hz finger motion, a frame each.
        let mut rebuilds = 0;
        for i in 1..=120 {
            let now = start + FRAME * i;
            rebuilds += usize::from(turn(&mut pacing, now, &[moved(i as f32)], true));
        }
        assert!(
            (9..=10).contains(&rebuilds),
            "{rebuilds} rebuilds while dragging"
        );

        let lift = start + FRAME * 121;
        assert!(
            turn(&mut pacing, lift, &[lifted()], false),
            "a lift rebuilds"
        );
        assert_eq!(settle(&mut pacing), 1, "one rebuild where it rests");
    }

    #[test]
    fn a_fling_rebuilds_while_it_moves_and_once_at_rest() {
        let start = Instant::now();
        let mut pacing = Pacing::default();

        assert!(turn(&mut pacing, start, &[moved(1.0)], true));
        // Half a second of animated frames with no input.
        let mut rebuilds = 0;
        for i in 1..=60 {
            rebuilds += usize::from(turn(&mut pacing, start + FRAME * i, &[], true));
        }
        assert!(
            (4..=5).contains(&rebuilds),
            "{rebuilds} rebuilds while flinging"
        );
        assert_eq!(settle(&mut pacing), 1, "one rebuild where it rests");
    }

    #[test]
    fn an_endless_animation_stops_counting_as_motion() {
        let start = Instant::now();
        let mut pacing = Pacing::default();

        assert!(turn(&mut pacing, start, &[moved(1.0)], true));
        let mut now = start;
        while now < start + FLING_LIMIT * 2 {
            now += FRAME;
            let _ = turn(&mut pacing, now, &[], true);
        }
        assert!(!pacing.is_pending(), "a spinner does not rebuild forever");
    }

    #[test]
    fn content_changes_rebuild_at_once() {
        let start = Instant::now();
        let mut pacing = Pacing::default();

        assert!(turn(&mut pacing, start, &[moved(1.0)], true));
        pacing.changed();
        assert!(turn(&mut pacing, start + FRAME, &[], true));
        assert!(turn(&mut pacing, start + FRAME * 2, &[pressed()], true));
    }

    #[test]
    fn nothing_to_do_without_input_or_changes() {
        let mut pacing = Pacing::default();
        assert!(!turn(&mut pacing, Instant::now(), &[], true));
        assert!(!pacing.is_pending());
        assert_eq!(pacing.next_due(), None);
    }
}
