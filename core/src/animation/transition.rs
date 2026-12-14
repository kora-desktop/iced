//! Ease a widget from one look to the next, by default.
//!
//! A widget resolves its style every time it draws. [`Eased`] remembers the last one, and paints
//! the looks in between when the widget's own status changes: the pointer arrives, the button is
//! pressed, the box is checked. A change that cuts another short goes on from what is on screen,
//! and one that turns back takes only the time it took to get there, as a CSS transition does.
//!
//! A change the app makes, such as a row it now styles as selected, steps: the widget cannot
//! tell it from a list whose next row took this one's place, and an old look must never show on
//! the wrong row. An app that can tell says what the widget stands for, with `.eased(key)`, and
//! then every change eases for as long as the [`Key`] stays the same. The texts and icons of a
//! button with a key ease with it, see [`draw_item`].
//!
//! An event loop that can draw another frame on request calls [`enable`] once on its thread,
//! and for each window [`Frames::begin`] before a draw and [`take_frame_request`] after it.
//! Where nothing does, as in a test or a screenshot, looks change at once and a picture shows
//! the settled state.
//!
//! How long a change takes comes from [`set_default`]. A toolkit with a theme calls it once for
//! every widget of the process; until somebody does, looks step. [`set_reduced_motion`] shortens
//! every transition, those a widget names itself included.
mod turn;

pub use turn::Turn;

use crate::Point;
use crate::animation::Easing;
use crate::theme::{self, Mode};
use crate::time::{Duration, Instant};

use std::cell::{Cell, RefCell};
use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::num::NonZeroU64;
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
    /// The process-wide default, see [`set_default`]: none until a toolkit has set it.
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

/// What a widget stands for, such as the id of the row it shows.
///
/// It has to tell the item from every other one that may take its place. An index does not:
/// after a deletion the next item has it. Where a widget shows one list and then another whose
/// ids start over, the key names the list too: `(list, id)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key(NonZeroU64);

impl Key {
    /// The [`Key`] of an item.
    pub fn new(item: impl Hash) -> Self {
        let mut hasher = DefaultHasher::new();
        item.hash(&mut hasher);

        // Never zero, so that the key most widgets do not have takes no room of its own.
        Self(NonZeroU64::new(hasher.finish()).unwrap_or(NonZeroU64::MAX))
    }
}

/// Draws the content of the item `key`, so that its texts and icons ease with it: a label whose
/// color says that its row is selected.
///
/// Each of them is told apart by what it shows, so a label that reads something else, in
/// another color, changes at once. That only works for one item: two rows can read the same.
/// So without a key the content belongs to no item, not even to one further out, and a widget
/// that may hold a list, such as a container, never passes its own key on.
pub fn draw_item<T>(key: Option<Key>, draw: impl FnOnce() -> T) -> T {
    let outer = ITEM.replace(key);
    let drawn = draw();
    ITEM.set(outer);

    drawn
}

/// The [`Key`] of a text or an icon that shows `content` within the item being drawn, if any.
pub fn key_in_item(content: impl Hash) -> Option<Key> {
    ITEM.get().map(|Key(item)| Key::new((item, content)))
}

/// Which item a widget shows when it draws, and where.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Subject {
    origin: Point,
    key: Option<Key>,
    label: Option<Key>,
}

impl Subject {
    /// Whatever the widget at `origin` shows. One that moved since it last drew now stands for
    /// something else, such as another row of a list that recycles them, and takes its new look
    /// straight.
    pub fn at(origin: Point) -> Self {
        Self {
            origin,
            key: None,
            label: None,
        }
    }

    /// The item with this `key`, when the app gave one. Its changes ease wherever they come
    /// from and wherever it moves, and another item's look is taken straight.
    #[must_use]
    pub fn keyed(self, key: Option<Key>) -> Self {
        Self { key, ..self }
    }

    /// The item with this text beside it. Without a key, another text is another item.
    #[must_use]
    pub fn labelled(self, label: Option<&str>) -> Self {
        Self {
            label: label.map(Key::new),
            ..self
        }
    }

    fn is_same_as(self, other: Self) -> bool {
        self.key == other.key && (self.key.is_some() || self == other)
    }
}

/// Where the default [`Transition`] of each [`Change`] comes from; `None` steps.
pub type Source = fn(Change) -> Option<Transition>;

static SOURCE: RwLock<Option<Source>> = RwLock::new(None);
static REDUCED_MOTION: RwLock<Option<fn() -> bool>> = RwLock::new(None);

thread_local! {
    static CLOCK: Cell<fn() -> Instant> = const { Cell::new(Instant::now) };
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static RESTYLED: Cell<u32> = const { Cell::new(0) };
    static FRAME_REQUESTED: Cell<bool> = const { Cell::new(false) };
    static FRAME: Cell<Option<Instant>> = const { Cell::new(None) };
    static PREVIOUS_FRAME: Cell<Option<Instant>> = const { Cell::new(None) };
    static ITEM: Cell<Option<Key>> = const { Cell::new(None) };
}

/// The longest any transition takes for a person who asked for less motion: a short fade.
pub const REDUCED: Duration = Duration::from_millis(80);

/// Timings for a program without a theme library to bring its own: `set_default(built_in)`.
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
/// change starts, so it can follow a theme.
pub fn set_default(source: Source) {
    if let Ok(mut current) = SOURCE.write() {
        *current = Some(source);
    }
}

/// Sets who knows whether the person asked for less motion. While `is_reduced` answers yes, no
/// transition takes longer than [`REDUCED`], not even one a widget names itself.
pub fn set_reduced_motion(is_reduced: fn() -> bool) {
    if let Ok(mut current) = REDUCED_MOTION.write() {
        *current = Some(is_reduced);
    }
}

/// Makes every widget of this thread take its next look straight, for a change of theme: easing
/// would show the old colors of one widget on the new ones of another.
///
/// [`Frames::begin`] does it when the theme it is given has changed. Only a toolkit whose colors
/// change under the same theme has to call it.
pub fn restyle() {
    RESTYLED.set(RESTYLED.get().wrapping_add(1));
}

/// Sets the clock transitions run on, on this thread, so a test can hold it.
pub fn set_clock(clock: fn() -> Instant) {
    CLOCK.set(clock);
}

/// The time on the clock transitions run on.
pub fn now() -> Instant {
    CLOCK.get()()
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

/// Whether a widget asked for another frame while drawing, since the last call. Ends the frame
/// that [`Frames::begin`] began.
pub fn take_frame_request() -> bool {
    FRAME.set(None);
    PREVIOUS_FRAME.set(None);
    FRAME_REQUESTED.take()
}

/// The frames of one window or popup, kept by the event loop that draws them.
#[derive(Debug, Clone, Default)]
pub struct Frames {
    last: Option<Instant>,
    theme: Option<(String, Mode, theme::Style, Option<theme::Palette>)>,
}

impl Frames {
    /// Called right before the window draws with `theme`.
    ///
    /// A widget that missed the window's last frame was off screen, and shows its new look
    /// straight when it returns. A `theme` other than the last one [restyles](restyle)
    /// everything.
    pub fn begin(&mut self, theme: &impl theme::Base) {
        let now = now();

        FRAME.set(Some(now));
        PREVIOUS_FRAME.set(self.last.replace(now));

        let (mode, base, palette) = (theme.mode(), theme.base(), theme.palette());
        let is_same = self.theme.as_ref().is_some_and(|last| {
            last.0 == theme.name() && last.1 == mode && last.2 == base && last.3 == palette
        });

        if !is_same
            && self
                .theme
                .replace((theme.name().to_owned(), mode, base, palette))
                .is_some()
        {
            restyle();
        }
    }
}

impl Motion {
    /// Whether a change of status would ease right now.
    fn is_active(self) -> bool {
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

        let source = || SOURCE.read().ok().and_then(|source| *source);

        let mut transition = match self {
            Self::Custom(transition) => transition,
            Self::Always => source().unwrap_or(built_in)(change)?,
            Self::Default | Self::Snap => source()?(change)?,
        };

        // Asked last, and only when it matters: the answer may be in a file.
        if transition.duration > REDUCED
            && let Some(is_reduced) = REDUCED_MOTION.read().ok().and_then(|reduced| *reduced)
            && is_reduced()
        {
            transition.duration = REDUCED;
        }

        (!transition.duration.is_zero()).then_some(transition)
    }
}

/// Two changes the app made this close together are its own animation, which is followed as it
/// is: easing towards a moving target only trails behind it.
const APP_ANIMATION: Duration = Duration::from_millis(50);

/// The look of a widget on its way to the one its style asks for. Part of the widget's state.
#[derive(Debug, Clone)]
pub struct Eased<S: Look> {
    track: RefCell<Option<Box<Track<S>>>>,
}

#[derive(Debug, Clone)]
struct Track<S: Look> {
    target: S,
    status: S::Status,
    subject: Subject,
    drawn: Instant,
    restyled: u32,
    /// The status an update found after the last draw, and when.
    noted: Option<(S::Status, Instant)>,
    /// When the app last changed the look without a change of status.
    app_change: Option<Instant>,
    running: Option<Running<S>>,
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
    fn new(from: S, start: Instant, transition: Transition) -> Self {
        Self {
            from,
            left: from,
            start,
            transition,
            share: 1.0,
        }
    }

    /// Leaves this one for `to` at `start`, from what is on screen then.
    fn turn(&self, left: S, to: &S, start: Instant, transition: Transition) -> Self {
        let share = (self.left == *to)
            .then(|| self.eased(start))
            .flatten()
            .map_or(1.0, |eased| {
                (eased * self.share + 1.0 - self.share).clamp(0.0, 1.0)
            });

        Self {
            from: self.look(&left, start).unwrap_or(left),
            left,
            start,
            transition,
            share,
        }
    }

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
        }
    }
}

impl<S: Look> Eased<S> {
    /// Takes the status the widget's `update` finds, so that a change counts from now rather
    /// than from the next draw. Answers whether the widget needs another frame after this one.
    pub fn observe(&self, status: S::Status, motion: Motion) -> bool {
        let mut slot = self.track.borrow_mut();

        let Some(track) = slot.as_mut() else {
            return false;
        };

        // Every widget gets every event, so at rest this has to cost nothing.
        if track.status == status && track.running.is_none() {
            track.noted = None;
            return false;
        }

        let now = now();

        if track.status == status {
            track.noted = None;
        } else {
            if track.noted.is_none_or(|(noted, _)| noted != status) {
                track.noted = Some((status, now));
            }

            // The draw has yet to start this one. One that is not drawn at all, off screen, is
            // over by the time it would have ended.
            if let Some((_, start)) = track.noted
                && let Some(transition) = motion.transition(change::<S>(track.status, status))
                && now.saturating_duration_since(start) < transition.duration
            {
                return true;
            }
        }

        track
            .running
            .as_ref()
            .is_some_and(|running| running.progress(now).is_some())
    }

    /// The look to paint now for a widget with this `status`, whose style is what `resolve`
    /// makes of it.
    pub fn look(
        &self,
        status: S::Status,
        resolve: impl Fn(S::Status) -> S,
        subject: Subject,
        motion: Motion,
    ) -> S {
        let target = resolve(status);
        // One moment for the whole frame, so that what eases together stays together.
        let now = FRAME.get().unwrap_or_else(now);
        let restyled = RESTYLED.get();
        let mut slot = self.track.borrow_mut();

        let Some(track) = slot.as_mut() else {
            *slot = Some(Box::new(Track {
                target,
                status,
                subject,
                drawn: now,
                restyled,
                noted: None,
                app_change: None,
                running: None,
            }));

            return target;
        };

        let noted = track.noted.take();
        let drawn = std::mem::replace(&mut track.drawn, now);
        let is_continuous = track.subject.is_same_as(subject)
            && track.restyled == restyled
            && PREVIOUS_FRAME.get().is_none_or(|frame| drawn >= frame);

        track.subject = subject;
        track.restyled = restyled;

        // At rest, as nearly every widget is in nearly every frame: nothing to keep.
        if track.running.is_none() && track.status == status && track.target == target {
            if !is_continuous {
                track.app_change = None;
            }

            return target;
        }

        let previous_status = std::mem::replace(&mut track.status, status);
        let previous_target = std::mem::replace(&mut track.target, target);

        if !is_continuous {
            track.app_change = None;
            track.running = None;

            return target;
        }

        if previous_target != target {
            let has_new_status = previous_status != status;
            // The app's part in it: the look the widget just left is no longer what its style
            // makes of the old status.
            let by_app = !has_new_status || resolve(previous_status) != previous_target;
            let animated_by_app = by_app
                && track
                    .app_change
                    .is_some_and(|at| now.saturating_duration_since(at) < APP_ANIMATION);

            track.app_change = by_app.then_some(now);

            // A change first seen here needs an event loop to draw the next frame.
            let is_driven = is_enabled() || noted.is_some();

            let transition = if animated_by_app || !is_driven {
                None
            } else if has_new_status || subject.key.is_some() {
                motion.transition(change::<S>(previous_status, status))
            } else {
                None
            };

            let start = noted.map_or(now, |(_, at)| at);

            track.running = transition.map(|transition| {
                if by_app && subject.key.is_none() {
                    // What is on screen may be another item's, so it starts from this one's.
                    Running::new(resolve(previous_status), start, transition)
                } else if let Some(running) = &track.running {
                    running.turn(previous_target, &target, start, transition)
                } else {
                    Running::new(previous_target, start, transition)
                }
            });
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
        assert_eq!(paint(&eased, Status::Rest), 0.0);
        assert!(!take_frame_request(), "a widget at rest asks for nothing");
        eased
    }

    fn here() -> Subject {
        Subject::at(Point::ORIGIN)
    }

    fn at(y: f32) -> Subject {
        Subject::at(Point::new(0.0, y))
    }

    fn row(id: u32) -> Subject {
        here().keyed(Some(Key::new(id)))
    }

    /// The style of a plain button: 1 when hovered, 2 when pressed.
    fn plain(status: Status) -> Fill {
        Fill(match status {
            Status::Rest => 0.0,
            Status::Hovered => 1.0,
            Status::Pressed => 2.0,
        })
    }

    /// The style of the same button in a row the app selected: 10 brighter.
    fn selected(status: Status) -> Fill {
        Fill(plain(status).0 + 10.0)
    }

    fn paint(eased: &Eased<Fill>, status: Status) -> f32 {
        eased.look(status, plain, here(), linear()).0
    }

    /// What the app makes of an item without a change of status.
    fn restyle_to(eased: &Eased<Fill>, target: f32, subject: Subject) -> f32 {
        eased
            .look(Status::Rest, |_| Fill(target), subject, linear())
            .0
    }

    struct Themed(&'static str);

    impl theme::Base for Themed {
        fn default(_preference: Mode) -> Self {
            Self("light")
        }

        fn mode(&self) -> Mode {
            Mode::Light
        }

        fn base(&self) -> theme::Style {
            theme::Style {
                background_color: crate::Color::WHITE,
                text_color: crate::Color::BLACK,
            }
        }

        fn palette(&self) -> Option<theme::Palette> {
            None
        }

        fn name(&self) -> &str {
            self.0
        }
    }

    fn close(left: f32, right: f32) {
        assert!((left - right).abs() < 1e-3, "{left} is not {right}");
    }

    #[test]
    fn a_change_of_status_eases_and_then_rests() {
        let eased = start();

        close(paint(&eased, Status::Hovered), 0.0);
        assert!(take_frame_request());
        advance(25);
        close(paint(&eased, Status::Hovered), 0.25);
        assert!(take_frame_request());
        assert!(eased.observe(Status::Hovered, linear()));
        advance(75);
        close(paint(&eased, Status::Hovered), 1.0);
        assert!(!take_frame_request(), "a settled widget asks for nothing");
        assert!(!eased.observe(Status::Hovered, linear()));
    }

    #[test]
    fn every_duration_ends_when_it_is_over() {
        for milliseconds in 1..=1000 {
            let start = Instant::now();
            let running = Running::new(
                Fill(0.0),
                start,
                Transition::new(Duration::from_millis(milliseconds), Easing::Linear),
            );
            let end = start + Duration::from_millis(milliseconds);

            assert!(running.progress(end - Duration::from_micros(1)).is_some());
            assert_eq!(running.progress(end), None, "{milliseconds} ms");
        }
    }

    #[test]
    fn a_change_cut_short_turns_back_from_where_it_is() {
        let eased = start();

        let _ = paint(&eased, Status::Hovered);
        advance(40);
        close(paint(&eased, Status::Hovered), 0.4);
        close(paint(&eased, Status::Rest), 0.4);
        advance(20);
        close(paint(&eased, Status::Rest), 0.2);
        advance(20);
        close(paint(&eased, Status::Rest), 0.0);
        assert!(
            !eased.observe(Status::Rest, linear()),
            "back in the time it took to get there"
        );
    }

    #[test]
    fn a_press_goes_on_from_a_hover_that_is_not_there_yet() {
        let eased = start();

        let _ = paint(&eased, Status::Hovered);
        advance(50);
        close(paint(&eased, Status::Pressed), 0.5);
        advance(50);
        close(paint(&eased, Status::Pressed), 1.25);
    }

    #[test]
    fn a_change_the_app_made_steps_without_a_key() {
        let eased = start();

        close(restyle_to(&eased, 1.0, here()), 1.0);
        assert!(!take_frame_request());
    }

    #[test]
    fn a_change_the_app_made_to_a_keyed_item_eases() {
        let _ = start();
        let eased = Eased::default();

        close(restyle_to(&eased, 0.0, row(1)), 0.0);
        advance(1000);
        close(restyle_to(&eased, 1.0, row(1)), 0.0);
        assert!(
            take_frame_request(),
            "drawing is what asks for the next frame"
        );
        advance(50);
        close(restyle_to(&eased, 1.0, row(1)), 0.5);
        let moved = at(40.0).keyed(Some(Key::new(1)));
        close(restyle_to(&eased, 1.0, moved), 0.5);
    }

    /// Deleting the row above the selected one: this widget showed the deleted row, unselected,
    /// and now shows the selected one, or the other way around.
    #[test]
    fn a_row_that_takes_the_place_of_another_shows_its_own_look_at_once() {
        for (first, second) in [(here(), here()), (row(1), row(2))] {
            let _ = start();
            let eased = Eased::default();

            close(restyle_to(&eased, 1.0, first), 1.0);
            advance(1000);
            close(restyle_to(&eased, 0.0, second), 0.0);
            assert!(!take_frame_request());
        }
    }

    /// The same deletion from a button in the row, so the widget's status changes in that frame.
    #[test]
    fn a_status_that_changes_with_the_item_never_shows_the_old_one() {
        let _ = start();
        let eased = Eased::default();
        let look =
            |status, resolve: fn(Status) -> Fill| eased.look(status, resolve, here(), linear()).0;

        close(look(Status::Pressed, selected), 12.0);
        advance(1000);
        // The selected row is gone. The next one goes from its own pressed look to its own
        // hovered one.
        close(look(Status::Hovered, plain), 2.0);
        advance(50);
        close(look(Status::Hovered, plain), 1.5);
    }

    #[test]
    fn a_change_of_the_app_ends_a_blend_on_its_way() {
        let eased = start();

        let _ = paint(&eased, Status::Hovered);
        for _ in 0..2 {
            advance(30);
            close(
                eased.look(Status::Hovered, selected, here(), linear()).0,
                11.0,
            );
        }
    }

    #[test]
    fn a_box_whose_label_changed_is_another_box() {
        let _ = start();
        let eased = Eased::default();
        let labelled = |text| here().labelled(Some(text));

        let _ = eased.look(Status::Rest, plain, labelled("Milk"), linear());
        let look = eased.look(Status::Hovered, plain, labelled("Bread"), linear());

        close(look.0, 1.0);
    }

    #[test]
    fn an_animation_of_the_app_is_followed_as_it_is() {
        let _ = start();
        let eased = Eased::default();

        let _ = restyle_to(&eased, 0.0, row(1));
        let _ = restyle_to(&eased, 0.1, row(1));
        for step in 2..10 {
            advance(16);
            let target = step as f32 / 10.0;
            close(restyle_to(&eased, target, row(1)), target);
        }
    }

    #[test]
    fn a_widget_that_moved_drops_the_blend_it_was_in() {
        let eased = start();

        let _ = paint(&eased, Status::Hovered);
        advance(65);
        // Moved with the same target, as a recycled row that is hovered too.
        for _ in 0..2 {
            close(
                eased.look(Status::Hovered, plain, at(40.0), linear()).0,
                1.0,
            );
        }
        close(eased.look(Status::Rest, plain, at(0.0), linear()).0, 0.0);
    }

    #[test]
    fn a_widget_back_from_off_screen_shows_its_look_at_once() {
        let theme = Themed("light");
        let mut frames = Frames::default();
        let (other, scrolled) = (start(), Eased::default());

        frames.begin(&theme);
        let _ = restyle_to(&scrolled, 1.0, row(1));
        let _ = paint(&other, Status::Rest);
        let _ = take_frame_request();

        // Scrolled away while the app deselects it. The other widget keeps drawing.
        for _ in 0..3 {
            advance(5000);
            frames.begin(&theme);
            let _ = paint(&other, Status::Rest);
            let _ = take_frame_request();
        }

        advance(5000);
        frames.begin(&theme);
        close(restyle_to(&scrolled, 0.0, row(1)), 0.0);
        let _ = paint(&other, Status::Rest);
        assert!(!take_frame_request());

        // One that was there all along eases after a pause of any length.
        advance(60_000);
        frames.begin(&theme);
        close(paint(&other, Status::Hovered), 0.0);
        assert!(take_frame_request());
    }

    #[test]
    fn everything_in_a_frame_is_drawn_at_the_same_moment() {
        let mut frames = Frames::default();
        let (first, last) = (start(), Eased::default());

        for status in [Status::Rest, Status::Hovered] {
            frames.begin(&Themed("light"));
            let _ = (paint(&first, status), paint(&last, status));
            let _ = take_frame_request();
            advance(50);
        }

        frames.begin(&Themed("light"));
        let painted = paint(&first, Status::Hovered);
        // A slow frame: the clock goes on between two widgets.
        advance(30);
        close(painted, 0.5);
        close(paint(&last, Status::Hovered), 0.5);
    }

    #[test]
    fn a_key_takes_no_more_room_when_it_may_be_missing() {
        assert_eq!(size_of::<Option<Key>>(), size_of::<u64>());
    }

    #[test]
    fn a_change_of_theme_steps_everything() {
        let mut frames = Frames::default();
        let (hovered, keyed) = (start(), Eased::default());

        frames.begin(&Themed("light"));
        let _ = restyle_to(&keyed, 0.0, row(1));
        let _ = paint(&hovered, Status::Hovered);
        let _ = take_frame_request();
        advance(50);
        frames.begin(&Themed("light"));
        close(paint(&hovered, Status::Hovered), 0.5);
        let _ = restyle_to(&keyed, 0.0, row(1));
        let _ = take_frame_request();

        advance(16);
        frames.begin(&Themed("dark"));
        close(restyle_to(&keyed, 1.0, row(1)), 1.0);
        close(paint(&hovered, Status::Hovered), 1.0);
        assert!(!take_frame_request());
    }

    #[test]
    fn without_an_event_loop_the_default_steps() {
        let eased = start();
        enable(false);

        assert!(!eased.observe(Status::Hovered, Motion::Default));
        close(
            eased
                .look(Status::Hovered, plain, here(), Motion::Default)
                .0,
            1.0,
        );
    }

    /// A transition the widget names runs on the frames its update asks for.
    #[test]
    fn without_an_event_loop_an_update_drives_the_blend_to_its_end() {
        let eased = start();
        enable(false);

        assert!(eased.observe(Status::Hovered, linear()), "by the pointer");
        assert!(eased.observe(Status::Hovered, linear()), "by the redraw");
        close(paint(&eased, Status::Hovered), 0.0);

        let mut frames = 0;
        while eased.observe(Status::Hovered, linear()) {
            let _ = paint(&eased, Status::Hovered);
            advance(10);
            frames += 1;
            assert!(frames < 20, "it ends");
        }
        close(paint(&eased, Status::Hovered), 1.0);
        assert!(frames >= 10, "{frames}");

        // A change nobody noted has nobody to finish it.
        close(paint(&eased, Status::Rest), 0.0);
    }

    #[test]
    fn a_widget_that_is_never_drawn_stops_asking_for_frames() {
        let eased = start();

        assert!(eased.observe(Status::Hovered, linear()));
        advance(100);
        assert!(!eased.observe(Status::Hovered, linear()));
        close(paint(&eased, Status::Hovered), 1.0);
    }

    #[test]
    fn a_widget_can_opt_out() {
        let eased = start();

        close(
            eased.look(Status::Hovered, plain, here(), Motion::Snap).0,
            1.0,
        );
        assert!(!take_frame_request());
    }

    /// These share the process-wide settings, so they are one test.
    #[test]
    fn looks_step_until_a_toolkit_sets_the_timings_and_less_motion_caps_them_all() {
        let hover = || {
            let eased = start();

            let _ = eased.look(Status::Hovered, plain, here(), Motion::Default);
            advance(60);
            eased
                .look(Status::Hovered, plain, here(), Motion::Default)
                .0
        };
        let lasts = |motion: Motion| {
            enable(true);
            motion
                .transition(Change::State)
                .map(|transition| transition.duration.as_millis())
        };
        let long = Motion::Custom(Transition::new(Duration::from_secs(1), Easing::Linear));

        close(hover(), 1.0);
        set_default(built_in);
        assert!(hover() < 1.0);
        assert_eq!(lasts(long), Some(1000));
        assert_eq!(lasts(Motion::Default), Some(120));

        thread_local!(static REDUCES: Cell<bool> = const { Cell::new(false) });
        set_reduced_motion(|| REDUCES.get());
        assert_eq!(lasts(long), Some(1000));
        REDUCES.set(true);
        assert_eq!(lasts(long), Some(80));
        assert_eq!(lasts(Motion::Default), Some(80));
        assert_eq!(lasts(linear()), Some(80));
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
        let look = |status| eased.look(status, plain, here(), bouncy).0;

        let _ = look(Status::Hovered);
        for _ in 0..10 {
            advance(10);
            assert!((0.0..=1.0).contains(&look(Status::Hovered)));
        }
    }

    #[test]
    fn a_label_stands_for_its_item_and_what_it_reads() {
        let row = Some(Key::new("row"));
        let label = |text: &str| draw_item(row, || key_in_item(text));

        assert_eq!(key_in_item("Saved"), None);
        assert_eq!(label("Saved"), label("Saved"));
        assert_ne!(label("Saved"), label("Failed"));
        assert_ne!(
            label("Saved"),
            draw_item(Some(Key::new("other")), || key_in_item("Saved"))
        );
        // A button without a key in it may be another one next time, and the row ends with
        // its draw.
        let (inner, after) = draw_item(row, || {
            (
                draw_item(None, || key_in_item("Saved")),
                key_in_item("Saved"),
            )
        });
        assert_eq!(inner, None);
        assert_eq!(after, label("Saved"));
        assert_eq!(key_in_item("Saved"), None);
    }
}
