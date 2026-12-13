//! Tell where a touchpad's scroll begins and ends.
use crate::core::Event;
use crate::core::mouse;
use crate::core::time::{Duration, Instant};
use crate::core::window;

use winit::dpi::PhysicalPosition;
use winit::event::{MouseScrollDelta, TouchPhase, WindowEvent};

/// How long after the fingers lift their momentum takes to start, at most. The limit
/// Chromium uses.
const MOMENTUM_STARTS: Duration = Duration::from_millis(100);

/// The touchpad scroll under way, from winit's phases.
///
/// Wheels and pointing sticks never begin or end one, nor does any device on X11 and
/// Windows: there every phase is [`TouchPhase::Moved`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Tracker {
    stage: Stage,
    /// The window told that it began, which is to hear the end too.
    window: Option<window::Id>,
    pointer: Option<PhysicalPosition<f64>>,
}

#[derive(Debug, Clone, Copy, Default)]
enum Stage {
    #[default]
    Idle,
    Fingers,
    /// The fingers lifted, and momentum may go on with their scroll.
    Lifted(Instant),
    Momentum,
}

impl Tracker {
    /// Puts where a scroll begins and ends around what `event` of `window` becomes.
    pub fn around(
        &mut self,
        window: window::Id,
        event: &WindowEvent,
    ) -> impl FnOnce(Option<Event>) -> Vec<(window::Id, Event)> + use<> {
        let has_momentum = cfg!(target_os = "macos");

        let [before, after] = match event {
            WindowEvent::MouseWheel { delta, phase, .. } => self.turn(
                matches!(delta, MouseScrollDelta::PixelDelta(_)),
                *phase,
                Instant::now(),
                has_momentum,
            ),
            WindowEvent::CursorMoved { position, .. } => {
                [self.point(*position, has_momentum), None]
            }
            _ => [None, None],
        };
        let [lost, before, after] = self.address(window, [before, after]);

        move |event| {
            [lost, before, event.map(|event| (window, event)), after]
                .into_iter()
                .flatten()
                .collect()
        }
    }

    /// Tells the window a scroll began in of its end, wherever the pointer is by then.
    fn address(
        &mut self,
        window: window::Id,
        [before, after]: [Option<Event>; 2],
    ) -> [Option<(window::Id, Event)>; 3] {
        let mut lost = None;
        let mut to = |event: Event| {
            let is_start = matches!(event, Event::Mouse(mouse::Event::ScrollStarted));

            if is_start {
                lost = self
                    .window
                    .replace(window)
                    .filter(|told| *told != window)
                    .map(|told| (told, Event::Mouse(mouse::Event::ScrollEnded)));
                (window, event)
            } else {
                (self.window.take().unwrap_or(window), event)
            }
        };
        let [before, after] = [before.map(&mut to), after.map(&mut to)];

        [lost, before, after]
    }

    /// Fingers that scroll do not move the pointer, so one that moves tells of an end
    /// that went to another app's window.
    fn point(&mut self, position: PhysicalPosition<f64>, has_momentum: bool) -> Option<Event> {
        let has_moved = self.pointer.replace(position) != Some(position);

        (has_moved && !has_momentum && matches!(self.stage, Stage::Fingers)).then(|| {
            self.stage = Stage::Idle;
            Event::Mouse(mouse::Event::ScrollEnded)
        })
    }

    fn turn(
        &mut self,
        is_touchpad: bool,
        phase: TouchPhase,
        now: Instant,
        has_momentum: bool,
    ) -> [Option<Event>; 2] {
        const STARTED: Option<Event> = Some(Event::Mouse(mouse::Event::ScrollStarted));
        const ENDED: Option<Event> = Some(Event::Mouse(mouse::Event::ScrollEnded));

        let (stage, events) = match (self.stage, phase) {
            (Stage::Idle, _) if !is_touchpad => return [None, None],
            (_, _) if !is_touchpad => (Stage::Idle, [ENDED, None]),
            (Stage::Lifted(at), TouchPhase::Started)
                if now.saturating_duration_since(at) <= MOMENTUM_STARTS =>
            {
                (Stage::Momentum, [None, None])
            }
            (_, TouchPhase::Started) => (Stage::Fingers, [STARTED, None]),
            (Stage::Lifted(_), TouchPhase::Moved) => (Stage::Idle, [ENDED, None]),
            (Stage::Fingers, TouchPhase::Ended | TouchPhase::Cancelled) if has_momentum => {
                (Stage::Lifted(now), [None, None])
            }
            (Stage::Fingers | Stage::Momentum, TouchPhase::Ended | TouchPhase::Cancelled) => {
                (Stage::Idle, [None, ENDED])
            }
            (stage, _) => (stage, [None, None]),
        };

        self.stage = stage;
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TouchPhase::{Ended, Moved, Started};

    /// Where a run of phases, each at its time in ms, begins `(` and ends `)` a scroll.
    fn told(has_momentum: bool, is_touchpad: bool, phases: &[(u64, TouchPhase)]) -> String {
        told_by(&mut Tracker::default(), has_momentum, is_touchpad, phases)
    }

    fn told_by(
        tracker: &mut Tracker,
        has_momentum: bool,
        is_touchpad: bool,
        phases: &[(u64, TouchPhase)],
    ) -> String {
        let start = Instant::now();

        phases
            .iter()
            .flat_map(|(at, phase)| {
                let now = start + Duration::from_millis(*at);
                tracker.turn(is_touchpad, *phase, now, has_momentum)
            })
            .flatten()
            .map(|event| match event {
                Event::Mouse(mouse::Event::ScrollStarted) => '(',
                Event::Mouse(mouse::Event::ScrollEnded) => ')',
                event => panic!("{event:?}"),
            })
            .collect()
    }

    #[test]
    fn a_swipe_on_wayland_begins_and_ends() {
        let swipes = [
            (0, Started),
            (10, Moved),
            (20, Ended),
            (60, Started),
            (70, Ended),
        ];

        assert_eq!(told(false, true, &swipes), "()()");
    }

    #[test]
    fn momentum_on_macos_goes_on_with_the_swipe() {
        let flick = [
            (0, Started),
            (10, Moved),
            (20, Ended),
            (30, Started),
            (40, Moved),
            (50, Ended),
        ];
        assert_eq!(told(true, true, &flick), "()");

        // Fingers that stop the momentum begin the next one.
        let again = [&flick[..], &[(55, Started), (60, Moved)]].concat();
        assert_eq!(told(true, true, &again), "()(");

        let without_momentum = [(0, Started), (20, Ended), (500, Started), (510, Moved)];
        assert_eq!(told(true, true, &without_momentum), "((");
    }

    #[test]
    fn a_wheel_never_begins_one_and_ends_one_that_lost_its_end() {
        assert_eq!(told(false, false, &[(0, Moved), (10, Moved)]), "");
        // X11 and Windows tell no phases, for a touchpad either.
        assert_eq!(told(false, true, &[(0, Moved), (10, Moved)]), "");

        let mut tracker = Tracker::default();
        assert_eq!(
            told_by(&mut tracker, false, true, &[(0, Started), (10, Moved)]),
            "("
        );
        assert_eq!(told_by(&mut tracker, false, false, &[(0, Moved)]), ")");
        // A pointing stick turns by pixels too.
        assert_eq!(told_by(&mut tracker, false, true, &[(0, Moved)]), "");
    }

    #[test]
    fn a_window_hears_the_end_of_what_began_there() {
        let [page, menu] = [window::Id::unique(), window::Id::unique()];
        let turn = |delta, phase| WindowEvent::MouseWheel {
            device_id: winit::event::DeviceId::dummy(),
            delta,
            phase,
        };
        let pixels = MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 1.0));
        let swipe = |phase| turn(pixels, phase);
        let started = Event::Mouse(mouse::Event::ScrollStarted);
        let ended = Event::Mouse(mouse::Event::ScrollEnded);
        let mut tracker = Tracker::default();

        assert_eq!(
            tracker.around(page, &swipe(Started))(None),
            [(page, started.clone())]
        );
        // A menu opened under the pointer, and the swipe goes on over it.
        assert_eq!(tracker.around(menu, &swipe(Moved))(None), []);
        assert_eq!(
            tracker.around(menu, &swipe(Started))(None),
            [(page, ended.clone()), (menu, started.clone())]
        );
        let notch = turn(MouseScrollDelta::LineDelta(0.0, 1.0), Moved);
        assert_eq!(tracker.around(page, &notch)(None), [(menu, ended)]);
    }

    #[test]
    fn a_pointer_that_moves_ends_one_where_there_is_no_momentum() {
        for has_momentum in [false, true] {
            let mut tracker = Tracker::default();
            let at = PhysicalPosition::new(10.0, 10.0);
            assert_eq!(tracker.point(at, has_momentum), None);
            let _ = told_by(&mut tracker, has_momentum, true, &[(0, Started)]);

            // A compositor may tell where it is again.
            assert_eq!(tracker.point(at, has_momentum), None);
            let away = PhysicalPosition::new(20.0, 10.0);
            let ended = tracker.point(away, has_momentum).is_some();
            assert_eq!(ended, !has_momentum);
            assert_eq!(tracker.point(at, has_momentum), None);
        }
    }
}
