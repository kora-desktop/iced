//! Ease a widget from one look to the next, by default.
//!
//! A widget resolves its style every time it draws. [`Eased`] remembers the last one, and when
//! it changes (the pointer arrives, the button is pressed, the app selects the row) it paints
//! the looks in between instead of stepping to the new one. A change that cuts another short
//! goes on from what is on screen, and one that turns back takes only the time it took to get
//! there, as a CSS transition does.
//!
//! An event loop that can draw another frame on request calls [`enable`] once on its thread and
//! [`take_frame_request`] after every draw. Where nothing does, as in a test or a screenshot,
//! looks change at once and a picture shows the settled state.
//!
//! How long a change takes comes from [`set_default`]; a toolkit with a theme sets it once for
//! every widget of the process.
use crate::Point;
use crate::animation::Easing;
use crate::time::{Duration, Instant};

use std::cell::{Cell, RefCell};
use std::fmt;
use std::sync::RwLock;

/// How a widget travels from one look to the next.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transition {
    /// How long it takes.
    pub duration: Duration,
    /// The curve it follows.
    pub curve: Curve,
    /// Take the fill and the text straight, and ease only the border and the shadow.
    pub snap_fill: bool,
}

impl Transition {
    /// A [`Transition`] over `duration` on `curve`.
    pub fn new(duration: Duration, curve: impl Into<Curve>) -> Self {
        Self {
            duration,
            curve: curve.into(),
            snap_fill: false,
        }
    }
}

/// How far a [`Transition`] is at each moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Curve {
    /// A named curve.
    Easing(Easing),
    /// The control points of a CSS `cubic-bezier(x1, y1, x2, y2)`.
    CubicBezier([f32; 4]),
}

impl Curve {
    /// The progress at `time`, both from 0 to 1, though a curve may overshoot.
    pub fn value(self, time: f32) -> f32 {
        match self {
            Self::Easing(easing) => easing.value(time),
            Self::CubicBezier(points) => cubic_bezier(points, time),
        }
    }
}

impl From<Easing> for Curve {
    fn from(easing: Easing) -> Self {
        Self::Easing(easing)
    }
}

/// `y` where `x` is `time`. `x` only rises along a CSS curve, so halving always closes in.
fn cubic_bezier([x1, y1, x2, y2]: [f32; 4], time: f32) -> f32 {
    let at = |u: f32, first: f32, second: f32| {
        let rest = 1.0 - u;

        3.0 * rest * rest * u * first + 3.0 * rest * u * u * second + u * u * u
    };
    let (mut low, mut high) = (0.0, 1.0);

    for _ in 0..24 {
        let middle = (low + high) / 2.0;

        if at(middle, x1, x2) < time {
            low = middle;
        } else {
            high = middle;
        }
    }

    at((low + high) / 2.0, y1, y2)
}

/// The kind of change a [`Transition`] is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Change {
    /// Hovered, focused, selected, checked or disabled, and back.
    State,
    /// A press landed: the answer to a finger, so the quickest.
    Press,
    /// A press let go.
    Release,
}

/// Whether and how a widget eases.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Motion {
    /// The process-wide default, see [`set_default`].
    #[default]
    Default,
    /// The process-wide default, with or without an event loop that asked for it. The change
    /// of status has to reach the widget's `update`, which asks for the frames.
    Always,
    /// This one, with or without an event loop that asked for it.
    Custom(Transition),
    /// None: every change steps.
    Snap,
}

/// A style [`Eased`] can paint the in-betweens of.
pub trait Look: Copy + PartialEq {
    /// The status of the widget the style is for.
    type Status: Copy + PartialEq + fmt::Debug;

    /// Whether `status` is a press.
    fn is_pressed(_status: Self::Status) -> bool {
        false
    }

    /// The look `amount` of the way from one to the other, its fill and text `fill` of the
    /// way. Both are within 0 and 1 whatever the easing: a color that overshoots flashes.
    fn between(from: &Self, to: &Self, amount: f32, fill: f32) -> Self;
}

/// A [`Look`] and how far in the mark that comes with it is: a toggler's knob, a checkbox's
/// tick, a radio button's dot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Marked<S> {
    /// The style.
    pub style: S,
    /// 0 when the mark is off, 1 when it is on.
    pub mark: f32,
}

impl<S> Marked<S> {
    /// The resting look: the mark is there or it is not.
    pub fn new(style: S, is_on: bool) -> Self {
        Self {
            style,
            mark: if is_on { 1.0 } else { 0.0 },
        }
    }
}

impl<S: Look> Look for Marked<S> {
    type Status = S::Status;

    fn is_pressed(status: Self::Status) -> bool {
        S::is_pressed(status)
    }

    fn between(from: &Self, to: &Self, amount: f32, fill: f32) -> Self {
        Self {
            style: S::between(&from.style, &to.style, amount, fill),
            mark: from.mark + (to.mark - from.mark) * amount,
        }
    }
}

/// Where the default [`Transition`] of each [`Change`] comes from; `None` steps.
pub type Source = fn(Change) -> Option<Transition>;

static SOURCE: RwLock<Source> = RwLock::new(built_in);
static CLOCK: RwLock<fn() -> Instant> = RwLock::new(Instant::now);

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static FRAME_REQUESTED: Cell<bool> = const { Cell::new(false) };
}

/// What a change takes until [`set_default`] says otherwise.
pub fn built_in(change: Change) -> Option<Transition> {
    let milliseconds = match change {
        Change::State => 120,
        Change::Press => 80,
        Change::Release => 150,
    };

    Some(Transition::new(
        Duration::from_millis(milliseconds),
        Easing::EaseOutCubic,
    ))
}

/// Sets how long every widget without a [`Motion`] of its own takes. `source` is asked when a
/// change starts, so it can follow a theme or a person's wish for less motion.
pub fn set_default(source: Source) {
    if let Ok(mut current) = SOURCE.write() {
        *current = source;
    }
}

/// Sets the clock transitions run on, so a test can hold it.
pub fn set_clock(clock: fn() -> Instant) {
    if let Ok(mut current) = CLOCK.write() {
        *current = clock;
    }
}

/// The time on the clock transitions run on.
pub fn now() -> Instant {
    let clock = CLOCK
        .read()
        .map_or(Instant::now as fn() -> Instant, |clock| *clock);

    clock()
}

/// Turns the default transitions on, or off, for the widgets drawn on this thread.
///
/// Only for an event loop that calls [`take_frame_request`] after it draws: a change the app
/// made starts while drawing, and stops halfway if nobody draws the next frame.
pub fn enable(enabled: bool) {
    ENABLED.set(enabled);
}

/// Whether the default transitions are on for this thread.
pub fn is_enabled() -> bool {
    ENABLED.get()
}

/// Asks for another frame from within a draw.
pub fn request_frame() {
    FRAME_REQUESTED.set(true);
}

/// Whether a widget asked for another frame while drawing, since the last call.
pub fn take_frame_request() -> bool {
    FRAME_REQUESTED.take()
}

impl Motion {
    /// Whether a change of status would ease right now.
    pub fn is_active(self) -> bool {
        match self {
            Self::Default => is_enabled(),
            Self::Always | Self::Custom(_) => true,
            Self::Snap => false,
        }
    }

    fn transition(self, change: Change) -> Option<Transition> {
        if !self.is_active() {
            return None;
        }

        match self {
            Self::Custom(transition) => Some(transition),
            _ => {
                let source = SOURCE.read().map_or(built_in as Source, |source| *source);

                source(change)
            }
        }
        .filter(|transition| !transition.duration.is_zero())
    }
}

/// Two changes the app made this close together are its own animation, which is followed as it
/// is: easing towards a moving target only trails behind it.
const APP_ANIMATION: Duration = Duration::from_millis(50);

/// The look of a widget on its way to the one its style asks for. Part of the widget's state.
#[derive(Debug, Clone)]
pub struct Eased<S: Look> {
    track: RefCell<Option<Track<S>>>,
    /// When the widget saw its status change, if that was before it drew it.
    noted: Cell<Option<Instant>>,
}

#[derive(Debug, Clone)]
struct Track<S: Look> {
    target: S,
    status: S::Status,
    origin: Point,
    /// When the app last changed the look without a change of status.
    app_change: Option<Instant>,
    running: Option<Box<Running<S>>>,
}

#[derive(Debug, Clone)]
struct Running<S> {
    /// What was on screen when it started.
    from: S,
    /// The look it was leaving, which is not `from` when it cut another one short.
    left: S,
    start: Instant,
    transition: Transition,
    /// How much of the full way it has to go: less than 1 when it turns back.
    share: f32,
}

impl<S: Look> Running<S> {
    fn progress(&self, now: Instant) -> Option<f32> {
        // Not `Duration::mul_f32`: before Rust 1.97 it rounds through `f32`, and 100 ms times 1
        // is a nanosecond more than 100 ms.
        let duration = self.transition.duration.as_secs_f64() * f64::from(self.share);
        let elapsed = now.saturating_duration_since(self.start).as_secs_f64();

        (elapsed < duration).then(|| (elapsed / duration) as f32)
    }

    fn eased(&self, now: Instant) -> Option<f32> {
        Some(
            self.transition
                .curve
                .value(self.progress(now)?)
                .clamp(0.0, 1.0),
        )
    }

    fn look(&self, target: &S, now: Instant) -> Option<S> {
        let eased = self.eased(now)?;
        let fill = if self.transition.snap_fill {
            1.0
        } else {
            eased
        };

        Some(S::between(&self.from, target, eased, fill))
    }
}

impl<S: Look> Default for Eased<S> {
    fn default() -> Self {
        Self {
            track: RefCell::new(None),
            noted: Cell::new(None),
        }
    }
}

impl<S: Look> Eased<S> {
    /// Notes that the status has just changed, so the transition counts from now rather than
    /// from the next draw.
    pub fn note_change(&self) {
        self.noted.set(Some(now()));
    }

    /// Whether the widget needs another frame.
    pub fn is_running(&self) -> bool {
        self.track
            .borrow()
            .as_ref()
            .and_then(|track| track.running.as_ref())
            .is_some_and(|running| running.progress(now()).is_some())
    }

    /// The look to paint now for a widget at `origin` whose style resolved to `target`.
    ///
    /// A widget that moved since it last drew now stands for something else, such as another
    /// row of a list that recycles them, so its new look is taken straight.
    pub fn look(&self, target: S, status: S::Status, origin: Point, motion: Motion) -> S {
        let noted = self.noted.take();
        let mut slot = self.track.borrow_mut();

        let Some(track) = slot.as_mut() else {
            *slot = Some(Track {
                target,
                status,
                origin,
                app_change: None,
                running: None,
            });

            return target;
        };

        let moved = std::mem::replace(&mut track.origin, origin) != origin;
        let previous_status = std::mem::replace(&mut track.status, status);

        if track.target == target && track.running.is_none() {
            return target;
        }

        let now = now();

        if track.target != target {
            let by_app = previous_status == status;
            let animated_by_app = by_app
                && track
                    .app_change
                    .is_some_and(|at| now.saturating_duration_since(at) < APP_ANIMATION);

            track.app_change = by_app.then_some(now);

            // Nobody draws the next frame of a change that was first seen here.
            let stuck = by_app && !is_enabled();

            let transition = if moved || animated_by_app || stuck {
                None
            } else {
                motion.transition(change::<S>(previous_status, status))
            };

            track.running = transition.map(|transition| {
                let interrupted = track.running.as_deref();
                // Where the old blend had got to is read at the change, which can be well
                // before this draw.
                let start = noted.unwrap_or(now);

                let share = interrupted
                    .filter(|running| running.left == target)
                    .and_then(|running| {
                        let eased = running.eased(start)?;

                        Some((eased * running.share + 1.0 - running.share).clamp(0.0, 1.0))
                    })
                    .unwrap_or(1.0);

                Box::new(Running {
                    from: interrupted
                        .and_then(|running| running.look(&track.target, start))
                        .unwrap_or(track.target),
                    left: track.target,
                    start,
                    transition,
                    share,
                })
            });
            track.target = target;
        }

        let Some(look) = track
            .running
            .as_ref()
            .and_then(|running| running.look(&target, now))
        else {
            track.running = None;
            return target;
        };

        if is_enabled() {
            request_frame();
        }

        look
    }
}

fn change<S: Look>(from: S::Status, to: S::Status) -> Change {
    match (S::is_pressed(from), S::is_pressed(to)) {
        (false, true) => Change::Press,
        (true, false) => Change::Release,
        _ => Change::State,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Fill(f32);

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Status {
        Rest,
        Hovered,
        Pressed,
    }

    impl Look for Fill {
        type Status = Status;

        fn is_pressed(status: Status) -> bool {
            status == Status::Pressed
        }

        fn between(from: &Self, to: &Self, _amount: f32, fill: f32) -> Self {
            Self(from.0 + (to.0 - from.0) * fill)
        }
    }

    thread_local! {
        static NOW: Cell<Option<Instant>> = const { Cell::new(None) };
    }

    fn held() -> Instant {
        NOW.get().unwrap_or_else(Instant::now)
    }

    fn advance(milliseconds: u64) {
        NOW.set(Some(held() + Duration::from_millis(milliseconds)));
    }

    fn linear() -> Motion {
        Motion::Custom(Transition::new(Duration::from_millis(100), Easing::Linear))
    }

    fn start() -> Eased<Fill> {
        set_clock(held);
        NOW.set(Some(Instant::now()));
        enable(true);
        let _ = take_frame_request();

        let eased = Eased::default();
        assert_eq!(paint(&eased, 0.0, Status::Rest), 0.0);
        assert!(!take_frame_request(), "a widget at rest asks for nothing");
        eased
    }

    fn paint(eased: &Eased<Fill>, target: f32, status: Status) -> f32 {
        eased.look(Fill(target), status, Point::ORIGIN, linear()).0
    }

    fn close(left: f32, right: f32) {
        assert!((left - right).abs() < 1e-3, "{left} is not {right}");
    }

    #[test]
    fn a_change_of_status_eases_and_then_rests() {
        let eased = start();

        close(paint(&eased, 1.0, Status::Hovered), 0.0);
        assert!(take_frame_request());
        advance(25);
        close(paint(&eased, 1.0, Status::Hovered), 0.25);
        assert!(take_frame_request());
        assert!(eased.is_running());
        advance(75);
        close(paint(&eased, 1.0, Status::Hovered), 1.0);
        assert!(!take_frame_request(), "a settled widget asks for nothing");
        assert!(!eased.is_running());
    }

    #[test]
    fn every_duration_ends_when_it_is_over() {
        for milliseconds in 1..=1000 {
            let start = Instant::now();
            let running = Running {
                from: Fill(0.0),
                left: Fill(0.0),
                start,
                transition: Transition::new(Duration::from_millis(milliseconds), Easing::Linear),
                share: 1.0,
            };
            let end = start + Duration::from_millis(milliseconds);

            assert!(running.progress(end - Duration::from_micros(1)).is_some());
            assert_eq!(running.progress(end), None, "{milliseconds} ms");
        }
    }

    #[test]
    fn a_change_cut_short_turns_back_from_where_it_is() {
        let eased = start();

        let _ = paint(&eased, 1.0, Status::Hovered);
        advance(40);
        close(paint(&eased, 1.0, Status::Hovered), 0.4);
        close(paint(&eased, 0.0, Status::Rest), 0.4);
        advance(20);
        close(paint(&eased, 0.0, Status::Rest), 0.2);
        advance(20);
        close(paint(&eased, 0.0, Status::Rest), 0.0);
        assert!(!eased.is_running(), "back in the time it took to get there");
    }

    #[test]
    fn a_press_goes_on_from_a_hover_that_is_not_there_yet() {
        let eased = start();

        let _ = paint(&eased, 1.0, Status::Hovered);
        advance(50);
        close(paint(&eased, 2.0, Status::Pressed), 0.5);
        advance(50);
        close(paint(&eased, 2.0, Status::Pressed), 1.25);
    }

    #[test]
    fn a_change_the_app_made_eases_too() {
        let eased = start();

        close(paint(&eased, 1.0, Status::Rest), 0.0);
        assert!(
            take_frame_request(),
            "drawing is what asks for the next frame"
        );
        advance(50);
        close(paint(&eased, 1.0, Status::Rest), 0.5);
    }

    #[test]
    fn an_animation_of_the_app_is_followed_as_it_is() {
        let eased = start();

        let _ = paint(&eased, 0.1, Status::Rest);
        for step in 2..10 {
            advance(16);
            let target = step as f32 / 10.0;
            close(paint(&eased, target, Status::Rest), target);
        }
    }

    #[test]
    fn a_widget_that_moved_takes_its_new_look_straight() {
        let eased = start();

        let look = eased.look(Fill(1.0), Status::Rest, Point::new(0.0, 40.0), linear());

        close(look.0, 1.0);
        assert!(!take_frame_request());
    }

    #[test]
    fn without_an_event_loop_the_default_steps() {
        let eased = start();
        enable(false);

        let look = eased.look(Fill(1.0), Status::Hovered, Point::ORIGIN, Motion::Default);

        close(look.0, 1.0);
        assert!(!eased.is_running());
    }

    #[test]
    fn a_widget_can_opt_out() {
        let eased = start();

        let look = eased.look(Fill(1.0), Status::Hovered, Point::ORIGIN, Motion::Snap);

        close(look.0, 1.0);
        assert!(!take_frame_request());
    }

    #[test]
    fn a_cubic_bezier_is_the_one_css_draws() {
        let standard = Curve::CubicBezier([0.4, 0.0, 0.2, 1.0]);

        close(standard.value(0.0), 0.0);
        close(standard.value(0.25), 0.2366);
        close(standard.value(0.5), 0.7756);
        close(standard.value(0.75), 0.9594);
        close(standard.value(1.0), 1.0);
    }

    #[test]
    fn a_press_is_quicker_than_a_release() {
        assert_eq!(
            change::<Fill>(Status::Hovered, Status::Pressed),
            Change::Press
        );
        assert_eq!(
            change::<Fill>(Status::Pressed, Status::Hovered),
            Change::Release
        );
        assert_eq!(change::<Fill>(Status::Rest, Status::Hovered), Change::State);

        let lasts = |change| built_in(change).map(|transition| transition.duration);
        assert!(lasts(Change::Press) < lasts(Change::Release));
    }

    #[test]
    fn a_curve_that_overshoots_does_not_take_the_look_past_its_end() {
        let eased = start();
        let bouncy = Motion::Custom(Transition::new(
            Duration::from_millis(100),
            Easing::EaseOutBack,
        ));
        let look = |target, status| eased.look(Fill(target), status, Point::ORIGIN, bouncy).0;

        let _ = look(1.0, Status::Hovered);
        for _ in 0..10 {
            advance(10);
            assert!((0.0..=1.0).contains(&look(1.0, Status::Hovered)));
        }
    }
}
