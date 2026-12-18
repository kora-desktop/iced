//! Selecting text with a finger, as phones do.
//!
//! A finger dragged over the text scrolls it instead of selecting, until it lifts. Where
//! the text has nowhere to go that way, the drag is left to what holds the field. Held still
//! for [`LONG_PRESS`], it selects the word under it, and moving on extends the
//! selection word by word. A selection made this way shows a handle at each
//! end that drags that end, and a floating menu to cut, copy, paste and
//! select all. A tap places the caret with a handle under it; a tap on that
//! handle opens the menu with paste. As on Android, the caret's handle fades
//! out after [`CARET_IDLE`] without a touch on it, and a new tap brings it back;
//! the handles of a selection stay.
//!
//! [`Touch`] is the state of these gestures, apart from any widget. Points are
//! in the text's own space, as [`Action::Click`] takes them.
//!
//! [`Action::Click`]: crate::text_editor::Action::Click
use crate::core::alignment;
use crate::core::border;
use crate::core::input_method;
use crate::core::layout::{self, Layout};
use crate::core::mouse;
use crate::core::overlay;
use crate::core::renderer;
use crate::core::text::editor::Selection;
use crate::core::text::{self, LineHeight, Text, Wrapping};
use crate::core::time::{Duration, Instant};
use crate::core::touch::{self, Finger};
use crate::core::window::RedrawRequest;
use crate::core::{
    Color, Event, Padding, Pixels, Point, Reach, Rectangle, Shadow, Shell, Size, Vector,
};

/// Whether the platform selects text itself, with its own handles, magnifier and edit
/// menu: iOS, through the text's layout given to the input method. A focused field then
/// leaves taps and long presses to it, and shows no handles or menu of its own.
pub const SYSTEM: bool = cfg!(target_os = "ios");

/// Whether the platform places the caret for a tap at `position` in the focused field at
/// `bounds`. It does not where it was told no layout: in a password, or with the caret covered.
pub(crate) fn takes_tap(bounds: Rectangle, position: Point) -> bool {
    SYSTEM && input_method::platform_selects() && bounds.contains(position)
}

/// The least height of what a finger is meant to press.
const FINGER: f32 = 44.0;

/// Where a finger's press is meant for a field at `bounds`, unless something else takes it
/// there: a low field also has a margin above and below it.
pub(crate) fn touch_area(bounds: Rectangle) -> Rectangle {
    let margin = ((FINGER - bounds.height) / 2.0).max(0.0);

    bounds.expand(Padding::ZERO.vertical(margin))
}

/// Tells iced's search for what covers the focused field, at `bounds`, whether `cursor` is on it.
pub(crate) fn probe(bounds: Rectangle, cursor: mouse::Cursor) {
    if cursor.is_over(bounds) {
        input_method::found(input_method::Found::Input);
    } else if cursor.is_over(touch_area(bounds)) {
        input_method::found(input_method::Found::Margin);
    }
}

/// The point of `bounds` nearest to `at`.
fn nearest(at: Point, bounds: Rectangle) -> Point {
    // `Rectangle::contains` leaves out the far edges.
    const INSET: f32 = 0.01;

    Point::new(
        at.x.min(bounds.x + bounds.width - INSET).max(bounds.x),
        at.y.min(bounds.y + bounds.height - INSET).max(bounds.y),
    )
}

/// What a finger's press means to a field; see [`Touch::aim`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Aim {
    /// It is on the field, at this point.
    Field(Point),
    /// It is this far beside the field, whose nearest point this is.
    Near(Point, f32),
    /// It is on something drawn over the field, which takes it.
    Cover,
    /// It is elsewhere, at this point.
    Outside(Point),
}

/// Whether the platform draws the caret and the selection of the focused field, which then draws
/// none: iOS's follow the space bar and the magnifier, and it draws them in any case.
pub(crate) fn platform_draws() -> bool {
    SYSTEM || input_method::platform_selects()
}

/// The colour of a field's caret and selection where the platform draws them: its `caret`'s own,
/// or that of its `selection` without the transparency, which the platform adds.
pub(crate) fn tint(caret: Option<Color>, selection: Color) -> Color {
    caret.unwrap_or(Color {
        a: 1.0,
        ..selection
    })
}

/// How long a finger must stay still to select the word under it.
pub const LONG_PRESS: Duration = Duration::from_millis(500);

/// How far, in logical pixels, a finger moves before it counts as a drag.
pub const SLOP: f32 = 8.0;

/// The radius of a handle's round part.
pub const HANDLE_RADIUS: f32 = 10.0;

/// How long the caret's handle stays up with no touch on it, before it fades.
pub const CARET_IDLE: Duration = Duration::from_secs(4);

/// How long the caret's handle takes to fade out.
pub const CARET_FADE: Duration = Duration::from_millis(200);

/// How far from a handle's round part a finger still takes it.
const HANDLE_REACH: f32 = 24.0;

/// A handle under the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    /// The start of the selection.
    Start,
    /// The end of the selection.
    End,
    /// The caret, when nothing is selected.
    Caret,
}

/// An entry of the floating menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    /// Copy the selection and delete it.
    Cut,
    /// Copy the selection.
    Copy,
    /// Insert the clipboard's text.
    Paste,
    /// Select all the text.
    SelectAll,
}

impl Item {
    /// The entries offered for a selection, or for the caret alone.
    pub fn offered(is_range: bool) -> &'static [Item] {
        if is_range {
            &[Item::Cut, Item::Copy, Item::Paste, Item::SelectAll]
        } else {
            &[Item::Paste, Item::SelectAll]
        }
    }

    /// The entries offered, without those that take the text out where it `is_secret`.
    fn allowed(is_range: bool, is_secret: bool) -> impl Iterator<Item = Item> {
        Self::offered(is_range)
            .iter()
            .copied()
            .filter(move |item| !is_secret || !matches!(item, Item::Cut | Item::Copy))
    }

    /// The label shown, in the platform's words.
    pub fn label(self) -> &'static str {
        match self {
            Item::Cut => "Cut",
            Item::Copy => "Copy",
            Item::Paste => "Paste",
            Item::SelectAll if cfg!(target_os = "ios") => "Select All",
            Item::SelectAll => "Select all",
        }
    }
}

/// What [`Touch`] asks of the widget driving it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Outcome {
    /// Nothing to do.
    None,
    /// Place the caret here.
    Click(Point),
    /// Select the word here.
    SelectWord(Point),
    /// Move the selection's moving end here.
    Drag(Point),
    /// Scroll the text by this many pixels, right and down; negative scrolls back.
    Scroll(Vector),
    /// Nothing to do, but the move is the field's: nothing around it may take it.
    Hold,
    /// A tap outside the editor: let go of the focus.
    Unfocus,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Phase {
    #[default]
    Idle,
    /// Down, not moved, not held long enough yet.
    Pressed {
        finger: Finger,
        from: Point,
        since: Instant,
    },
    /// Held long enough: the word is selected and moving extends it, once the
    /// finger has left `from`: a finger held still jitters and would select
    /// letter by letter.
    Selecting {
        finger: Finger,
        from: Point,
        moved: bool,
    },
    /// Carrying a handle; `offset` goes from the finger to the text it points at.
    Dragging {
        finger: Finger,
        handle: Handle,
        from: Point,
        offset: Vector,
        moved: bool,
    },
    /// Moved before the long press: the text scrolls.
    Scrolling { finger: Finger, last: Point },
    /// Down outside the editor: a tap there unfocuses it, a drag (a scroll of
    /// something else) keeps the focus and the selection.
    Outside { finger: Finger, from: Point },
}

/// The gestures of one text editor's fingers.
#[derive(Debug, Clone, Default)]
pub struct Touch {
    phase: Phase,
    handles: bool,
    menu: bool,
    /// The handle shown is the caret's, not a selection's: it fades when idle.
    caret_only: bool,
    /// When the caret's handle was last touched.
    touched_at: Option<Instant>,
    /// How far the caret's handle has faded, from 0 (shown) to 1 (gone).
    faded: f32,
    /// From where the window has the pressed finger to where the field sees it.
    shift: Vector,
    /// The press beside the field that waits to be given to it.
    near: Option<Near>,
}

/// A press beside a field; see [`Touch::press_near`].
#[derive(Debug, Clone)]
struct Near {
    reach: Reach,
    is_focused: bool,
}

impl Touch {
    /// Where a finger's press at `position` is for a field at `bounds` that sees `cursor`.
    ///
    /// What holds a field moves or hides the cursor, never the event's position.
    pub(crate) fn aim(position: Point, cursor: mouse::Cursor, bounds: Rectangle) -> Aim {
        match cursor.position() {
            Some(at) if bounds.contains(at) => Aim::Field(at),
            Some(at) if touch_area(bounds).contains(at) => {
                let nearest = nearest(at, bounds);
                Aim::Near(nearest, at.distance(nearest))
            }
            None if bounds.contains(position) => Aim::Cover,
            at => Aim::Outside(at.unwrap_or(position)),
        }
    }

    /// Takes the press of a finger at `position` in the window, which the field sees at `at`:
    /// [`follow`](Self::follow) then finds the rest of its way.
    pub(crate) fn anchor(&mut self, position: Point, at: Point) {
        self.shift = at - position;
    }

    /// Where the field sees the pressed finger once it is at `position` in the window.
    pub(crate) fn follow(&self, position: Point) -> Point {
        position + self.shift
    }

    /// Whether the handles show.
    pub fn has_handles(&self) -> bool {
        self.handles
    }

    /// Whether the floating menu shows.
    pub fn has_menu(&self) -> bool {
        self.menu && !matches!(self.phase, Phase::Selecting { .. } | Phase::Dragging { .. })
    }

    /// Whether `finger` carries a handle.
    pub fn is_dragging(&self, finger: Finger) -> bool {
        matches!(self.phase, Phase::Dragging { finger: f, .. } if f == finger)
    }

    /// Hides the handles and the menu, as typing does.
    pub fn hide(&mut self) {
        self.handles = false;
        self.menu = false;
        self.caret_only = false;
        self.touched_at = None;
        self.faded = 0.0;
    }

    /// The opacity of the caret's handle, from 1 (shown) to 0 (gone).
    pub fn caret_alpha(&self) -> f32 {
        1.0 - self.faded
    }

    /// A selection of the text was made apart from the finger, as by select
    /// all: its handles stay up.
    pub fn selected(&mut self) {
        self.caret_only = false;
        self.faded = 0.0;
    }

    /// When the next redraw is due: when a finger that is down has been held for long enough, or
    /// the caret's handle fades out or goes, which is when it has been idle for [`CARET_IDLE`],
    /// then each frame of the fade. Nothing once the handle is hidden or while it is not due to
    /// fade.
    pub fn wake(&self, now: Instant) -> Option<RedrawRequest> {
        if let Phase::Pressed { since, .. } = self.phase {
            let held = since + LONG_PRESS;
            return (now < held).then_some(RedrawRequest::At(held));
        }
        let since = self.idle_since()?;
        let deadline = since + CARET_IDLE;
        Some(if now < deadline {
            RedrawRequest::At(deadline)
        } else {
            RedrawRequest::NextFrame
        })
    }

    /// When the caret's handle was last touched, if it is up with no finger on it.
    fn idle_since(&self) -> Option<Instant> {
        match (self.handles, self.caret_only, self.phase) {
            (true, true, Phase::Idle) => self.touched_at,
            _ => None,
        }
    }

    /// Fades the caret's handle once it has been idle long enough, then hides it.
    fn fade_caret(&mut self, now: Instant) {
        let Some(since) = self.idle_since() else {
            return;
        };
        let Some(fading) = now.saturating_duration_since(since).checked_sub(CARET_IDLE) else {
            return;
        };
        let fade = fading.as_secs_f32() / CARET_FADE.as_secs_f32();

        if fade >= 1.0 {
            self.hide();
        } else {
            self.faded = fade;
        }
    }

    /// Closes the menu and keeps the handles.
    pub fn close_menu(&mut self) {
        self.menu = false;
    }

    /// A finger went down on the text at `at`. Returns when to call [`Self::tick`].
    pub fn press(&mut self, finger: Finger, at: Point, now: Instant) -> Instant {
        self.near = None;
        self.phase = Phase::Pressed {
            finger,
            from: at,
            since: now,
        };
        now + LONG_PRESS
    }

    /// A finger went down beside the field, whose nearest point is `at`. The press counts
    /// as one on the field if `reach` is granted, and as one outside it otherwise.
    pub(crate) fn press_near(
        &mut self,
        finger: Finger,
        at: Point,
        now: Instant,
        reach: Reach,
        is_focused: bool,
    ) -> Instant {
        let wake = self.press(finger, at, now);
        self.near = Some(Near { reach, is_focused });
        wake
    }

    /// Gives up a press beside the field that something else took.
    fn settle(&mut self) {
        let Some(Near { is_focused, .. }) = self.near.take_if(|near| !near.reach.is_granted())
        else {
            return;
        };

        if let Phase::Pressed { finger, from, .. } = self.phase {
            self.phase = if is_focused {
                Phase::Outside { finger, from }
            } else {
                Phase::Idle
            };
        }
    }

    /// A finger went down outside the editor, at `at`.
    pub fn press_outside(&mut self, finger: Finger, at: Point) {
        self.near = None;
        self.phase = Phase::Outside { finger, from: at };
    }

    /// A finger went down on `handle`, which points at `target` in the text.
    pub fn press_handle(&mut self, finger: Finger, handle: Handle, at: Point, target: Point) {
        self.caret_only = handle == Handle::Caret;
        self.faded = 0.0;
        self.phase = Phase::Dragging {
            finger,
            handle,
            from: at,
            offset: target - at,
            moved: false,
        };
    }

    /// Time passed; a finger held still long enough selects its word.
    pub fn tick(&mut self, now: Instant) -> Outcome {
        self.fade_caret(now);
        self.settle();

        match self.phase {
            Phase::Pressed {
                finger,
                from,
                since,
            } if !SYSTEM && now >= since + LONG_PRESS => {
                self.phase = Phase::Selecting {
                    finger,
                    from,
                    moved: false,
                };
                self.handles = true;
                self.menu = false;
                self.caret_only = false;
                self.faded = 0.0;
                Outcome::SelectWord(from)
            }
            _ => Outcome::None,
        }
    }

    /// [`Self::tick`] for a field that is `focused` or not. Where the platform selects text, it
    /// does so only in the focused field: a hold on another one focuses it.
    pub(crate) fn held(&mut self, now: Instant, focused: bool) -> Outcome {
        if SYSTEM {
            self.focus_held(now, focused)
        } else {
            self.tick(now)
        }
    }

    fn focus_held(&mut self, now: Instant, focused: bool) -> Outcome {
        self.settle();

        match self.phase {
            Phase::Pressed { from, since, .. } if !focused && now >= since + LONG_PRESS => {
                self.phase = Phase::Idle;
                Outcome::Click(from)
            }
            _ => Outcome::None,
        }
    }

    /// A finger moved to `at`. `has_room` tells whether the text can scroll by a distance.
    ///
    /// Once past the [`SLOP`], a drag is the text's or of what holds the field, and stays so
    /// until the finger lifts.
    pub fn moved(
        &mut self,
        finger: Finger,
        at: Point,
        has_room: impl FnOnce(Vector) -> bool,
    ) -> Outcome {
        match &mut self.phase {
            // The platform selects with a finger held for so long.
            Phase::Pressed {
                finger: f, since, ..
            } if SYSTEM && *f == finger && since.elapsed() >= LONG_PRESS => Outcome::Hold,
            Phase::Pressed {
                finger: f, from, ..
            } if *f == finger => {
                let scroll = *from - at;
                let is_drag = from.distance(at) >= SLOP;

                match (is_drag, has_room(scroll)) {
                    (false, false) => Outcome::None,
                    (false, true) => Outcome::Hold,
                    (true, false) => {
                        self.phase = Phase::Idle;
                        Outcome::None
                    }
                    (true, true) => {
                        self.phase = Phase::Scrolling { finger, last: at };
                        Outcome::Scroll(scroll)
                    }
                }
            }
            Phase::Scrolling { finger: f, last } if *f == finger => {
                let scroll = *last - at;
                *last = at;
                Outcome::Scroll(scroll)
            }
            Phase::Selecting {
                finger: f,
                from,
                moved,
            } if *f == finger => {
                if !*moved && from.distance(at) < SLOP {
                    return Outcome::Hold;
                }
                *moved = true;
                Outcome::Drag(at)
            }
            Phase::Outside { finger: f, from } if *f == finger => {
                if from.distance(at) >= SLOP {
                    self.phase = Phase::Idle;
                }
                Outcome::None
            }
            Phase::Dragging {
                finger: f,
                handle,
                from,
                offset,
                moved,
            } if *f == finger => {
                if !*moved && from.distance(at) < SLOP {
                    return Outcome::None;
                }
                *moved = true;
                match handle {
                    Handle::Caret => Outcome::Click(at + *offset),
                    Handle::Start | Handle::End => Outcome::Drag(at + *offset),
                }
            }
            _ => Outcome::None,
        }
    }

    /// The text's own space went `by` under a finger that scrolls it.
    pub(crate) fn scrolled(&mut self, by: Vector) {
        if let Phase::Scrolling { last, .. } = &mut self.phase {
            *last += by;
        }
    }

    /// A finger went up, at `now`.
    pub fn lifted(&mut self, finger: Finger, now: Instant) -> Outcome {
        let outcome = match self.phase {
            Phase::Pressed {
                finger: f, from, ..
            } if f == finger => {
                // A tap: the caret goes there, with its handle.
                self.handles = !SYSTEM;
                self.menu = false;
                self.caret_only = true;
                self.touched_at = Some(now);
                self.faded = 0.0;
                Outcome::Click(from)
            }
            Phase::Selecting { finger: f, .. } if f == finger => {
                self.menu = true;
                Outcome::None
            }
            Phase::Dragging {
                finger: f,
                handle,
                moved,
                ..
            } if f == finger => {
                self.menu = match handle {
                    // A tap on the caret's handle opens the menu, or closes it.
                    Handle::Caret => !moved && !self.menu,
                    Handle::Start | Handle::End => true,
                };
                self.touched_at = Some(now);
                Outcome::None
            }
            Phase::Scrolling { finger: f, .. } if f == finger => Outcome::None,
            Phase::Outside { finger: f, .. } if f == finger => Outcome::Unfocus,
            _ => return Outcome::None,
        };
        self.phase = Phase::Idle;
        outcome
    }

    /// A finger was taken away by the system.
    pub fn lost(&mut self, finger: Finger) {
        let owned = match self.phase {
            Phase::Idle => false,
            Phase::Pressed { finger: f, .. }
            | Phase::Selecting { finger: f, .. }
            | Phase::Dragging { finger: f, .. }
            | Phase::Scrolling { finger: f, .. }
            | Phase::Outside { finger: f, .. } => f == finger,
        };
        if owned {
            self.phase = Phase::Idle;
        }
    }
}

/// The handles of `selection` and the points of the text they point at, from
/// the bottom of the line; `line_height` is the caret's height.
pub fn handles(selection: &Selection, line_height: f32) -> Vec<(Handle, Point)> {
    match selection {
        Selection::Range(ranges) => {
            let (Some(first), Some(last)) = (ranges.first(), ranges.last()) else {
                return Vec::new();
            };
            vec![
                (Handle::Start, Point::new(first.x, first.y + first.height)),
                (
                    Handle::End,
                    Point::new(last.x + last.width, last.y + last.height),
                ),
            ]
        }
        Selection::Caret(caret) => {
            vec![(Handle::Caret, Point::new(caret.x, caret.y + line_height))]
        }
    }
}

/// Where the round part of a handle pointing at `at`, the bottom of a line
/// `line_height` tall, is centered.
pub fn knob(handle: Handle, at: Point, line_height: f32) -> Point {
    let r = HANDLE_RADIUS;
    if cfg!(target_os = "ios") {
        // A dot above the start and below the end of the selection.
        return match handle {
            Handle::Start => Point::new(at.x, at.y - line_height - r * 0.6),
            Handle::End | Handle::Caret => Point::new(at.x, at.y + r * 0.6),
        };
    }
    match handle {
        Handle::Start => Point::new(at.x - r, at.y + r),
        Handle::End => Point::new(at.x + r, at.y + r),
        Handle::Caret => Point::new(at.x, at.y + r * 1.4),
    }
}

/// The handle a finger at `at` takes, of those given, if any.
pub fn hit(handles: &[(Handle, Point)], at: Point, line_height: f32) -> Option<(Handle, Point)> {
    handles
        .iter()
        .map(|&(handle, target)| {
            let knob = knob(handle, target, line_height);
            (handle, target, knob.distance(at))
        })
        .filter(|(_, _, distance)| *distance <= HANDLE_REACH)
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(handle, target, _)| (handle, target))
}

/// Where the menu goes: centered over the selection, below it when there is
/// no room above, and inside `screen`.
pub fn menu_bounds(
    selection: Rectangle,
    size: crate::core::Size,
    screen: Rectangle,
    gap: f32,
) -> Rectangle {
    let x = (selection.center_x() - size.width / 2.0)
        .min(screen.x + screen.width - size.width - gap)
        .max(screen.x + gap);
    let above = selection.y - gap - size.height;
    let y = if above >= screen.y + gap {
        above
    } else {
        // Below the handles.
        selection.y + selection.height + HANDLE_RADIUS * 2.0 + gap
    };
    Rectangle::new(Point::new(x, y), size)
}

/// What the handles and the menu ask of the text they serve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Request {
    /// Put the caret at a point of the text.
    Click(Point),
    /// Move the selection's moving end to a point of the text.
    Drag(Point),
    /// Select all of the text.
    SelectAll,
    /// Copy the selection, then delete it.
    Cut,
    /// Copy the selection.
    Copy,
    /// Read the clipboard and paste it over the selection.
    Paste,
}

/// The text a selection [`Overlay`] serves: a text editor or a text input.
pub(crate) trait Target<Message> {
    /// The gestures' state.
    fn touch(&self) -> &Touch;

    /// The gestures' state, to change.
    fn touch_mut(&mut self) -> &mut Touch;

    /// The caret or the selection, in the text's own space.
    fn selection(&self) -> Selection;

    /// Whether the text is a password, which is never copied.
    fn is_secret(&self) -> bool {
        false
    }

    /// Does what the handles or the menu ask.
    fn request(&mut self, request: Request, shell: &mut Shell<'_, Message>);
}

/// The selection handles and the floating menu, drawn above everything.
pub(crate) struct Overlay<'a, Message, Theme, Renderer>
where
    Renderer: text::Renderer,
{
    /// The text served.
    pub target: Box<dyn Target<Message> + 'a>,
    /// The accent of the handles and the color of the text, for the theme.
    pub colors: Box<dyn Fn(&Theme) -> (Color, Color) + 'a>,
    /// Where the text's own space starts on the screen.
    pub origin: Vector,
    /// The visible part of the text, on the screen.
    pub clip: Rectangle,
    /// The height of a line of the text.
    pub line_height: f32,
    /// The menu's font.
    pub font: Renderer::Font,
}

impl<Message, Theme, Renderer> Overlay<'_, Message, Theme, Renderer>
where
    Renderer: text::Renderer,
{
    const MENU_TEXT_SIZE: f32 = 14.0;
    const MENU_PADDING: f32 = if cfg!(target_os = "ios") { 12.0 } else { 16.0 };
    const MENU_HEIGHT: f32 = if cfg!(target_os = "ios") { 40.0 } else { 48.0 };
    const MENU_GAP: f32 = 8.0;

    /// The visible handles and the screen points they point at.
    fn handles(&self) -> Vec<(Handle, Point)> {
        let visible = self.clip.expand(1.0);

        handles(&self.target.selection(), self.line_height)
            .into_iter()
            .map(|(handle, at)| (handle, at + self.origin))
            .filter(|(_, at)| visible.contains(*at))
            .collect()
    }

    /// The menu's entries and where each one is, inside `screen`.
    fn menu(&self, renderer: &Renderer, screen: Rectangle) -> Vec<(Item, Rectangle)> {
        use crate::core::text::Paragraph as _;

        if !self.target.touch().has_menu() {
            return Vec::new();
        }

        let (area, is_range) = match self.target.selection() {
            Selection::Range(ranges) => {
                let area = ranges
                    .iter()
                    .map(|range| *range + self.origin)
                    .reduce(|a, b| a.union(&b));
                (area, true)
            }
            Selection::Caret(caret) => (
                Some(Rectangle::new(
                    caret + self.origin,
                    Size::new(1.0, self.line_height),
                )),
                false,
            ),
        };
        let Some(area) = area.and_then(|area| area.intersection(&self.clip.expand(1.0))) else {
            return Vec::new();
        };

        let widths: Vec<_> = Item::allowed(is_range, self.target.is_secret())
            .map(|item| {
                let label = Renderer::Paragraph::with_text(Text {
                    content: item.label(),
                    bounds: Size::INFINITE,
                    size: Pixels(Self::MENU_TEXT_SIZE),
                    line_height: LineHeight::default(),
                    font: self.font,
                    align_x: text::Alignment::Default,
                    align_y: alignment::Vertical::Top,
                    shaping: text::Shaping::Advanced,
                    wrapping: Wrapping::None,
                    ellipsis: text::Ellipsis::None,
                    hint_factor: renderer.scale_factor(),
                    letter_spacing: None,
                });
                (item, label.min_width().ceil() + Self::MENU_PADDING * 2.0)
            })
            .collect();

        let size = Size::new(
            widths.iter().map(|(_, width)| width).sum(),
            Self::MENU_HEIGHT,
        );
        let bounds = menu_bounds(area, size, screen, Self::MENU_GAP);

        let mut x = bounds.x;
        widths
            .into_iter()
            .map(|(item, width)| {
                let entry =
                    Rectangle::new(Point::new(x, bounds.y), Size::new(width, bounds.height));
                x += width;
                (item, entry)
            })
            .collect()
    }

    fn choose(&mut self, item: Item, shell: &mut Shell<'_, Message>) {
        let request = match item {
            Item::Cut => Request::Cut,
            Item::Copy => Request::Copy,
            Item::Paste => Request::Paste,
            Item::SelectAll => Request::SelectAll,
        };
        self.target.request(request, shell);

        if item == Item::SelectAll {
            self.target.touch_mut().selected();
        } else {
            self.target.touch_mut().hide();
        }
    }

    /// Makes the end under `handle` the one that moves, the other one the anchor.
    fn grab(&mut self, handle: Handle, shell: &mut Shell<'_, Message>) {
        let Selection::Range(ranges) = self.target.selection() else {
            return;
        };
        let (Some(first), Some(last)) = (ranges.first(), ranges.last()) else {
            return;
        };
        let start = Point::new(first.x, first.center_y());
        let end = Point::new(last.x + last.width, last.center_y());
        let (anchor, moving) = match handle {
            Handle::Start => (end, start),
            Handle::End | Handle::Caret => (start, end),
        };
        self.target.request(Request::Click(anchor), shell);
        self.target.request(Request::Drag(moving), shell);
    }
}

impl<Message, Theme, Renderer> overlay::Overlay<Message, Theme, Renderer>
    for Overlay<'_, Message, Theme, Renderer>
where
    Renderer: text::Renderer,
{
    fn layout(&mut self, _renderer: &Renderer, bounds: Size) -> layout::Node {
        layout::Node::new(bounds)
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
    ) {
        let (accent, text_color) = (self.colors)(theme);
        let accent = Color { a: 1.0, ..accent };

        let caret_alpha = self.target.touch().caret_alpha();

        for (handle, at) in self.handles() {
            let color = match handle {
                Handle::Caret => Color {
                    a: accent.a * caret_alpha,
                    ..accent
                },
                Handle::Start | Handle::End => accent,
            };
            draw_handle(renderer, handle, at, self.line_height, color);
        }

        let entries = self.menu(renderer, layout.bounds());
        let (Some(first), Some(last)) = (entries.first(), entries.last()) else {
            return;
        };
        let menu = Rectangle::new(
            first.1.position(),
            Size::new(last.1.x + last.1.width - first.1.x, first.1.height),
        );

        // Light text means a dark theme, so a dark menu.
        let is_dark = text_color.relative_luminance() > 0.5;
        let (background, foreground) = if is_dark {
            (Color::from_rgb8(0x30, 0x30, 0x33), Color::WHITE)
        } else {
            (Color::WHITE, Color::from_rgb8(0x1C, 0x1B, 0x1F))
        };

        renderer.fill_quad(
            renderer::Quad {
                bounds: menu,
                border: border::rounded(if cfg!(target_os = "ios") { 10.0 } else { 8.0 }),
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.3),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 8.0,
                    ..Shadow::default()
                },
                ..renderer::Quad::default()
            },
            background,
        );

        for (index, (item, entry)) in entries.iter().enumerate() {
            if index > 0 && cfg!(target_os = "ios") {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle::new(
                            Point::new(entry.x, entry.y + 8.0),
                            Size::new(1.0, entry.height - 16.0),
                        ),
                        ..renderer::Quad::default()
                    },
                    Color {
                        a: 0.3,
                        ..foreground
                    },
                );
            }

            renderer.fill_text(
                Text {
                    content: item.label().to_owned(),
                    bounds: entry.size(),
                    size: Pixels(Self::MENU_TEXT_SIZE),
                    line_height: LineHeight::default(),
                    font: self.font,
                    align_x: text::Alignment::Center,
                    align_y: alignment::Vertical::Center,
                    shaping: text::Shaping::Advanced,
                    wrapping: Wrapping::None,
                    ellipsis: text::Ellipsis::None,
                    hint_factor: renderer.scale_factor(),
                    letter_spacing: None,
                },
                entry.center(),
                foreground,
                menu,
            );
        }
    }

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
    ) {
        let Event::Touch(event) = event else {
            return;
        };
        let origin = self.origin;

        match *event {
            touch::Event::FingerPressed { id, position } => {
                let chosen = self
                    .menu(renderer, layout.bounds())
                    .into_iter()
                    .find(|(_, entry)| entry.contains(position));

                if let Some((item, _)) = chosen {
                    self.choose(item, shell);
                } else if let Some((handle, at)) = hit(&self.handles(), position, self.line_height)
                {
                    // A handle carries the text in the middle of its line.
                    let target = at - Vector::new(0.0, self.line_height / 2.0);
                    self.target.touch_mut().press_handle(
                        id,
                        handle,
                        position - origin,
                        target - origin,
                    );
                    self.grab(handle, shell);
                } else {
                    return;
                }
            }
            touch::Event::FingerMoved { id, position } if self.target.touch().is_dragging(id) => {
                match self
                    .target
                    .touch_mut()
                    .moved(id, position - origin, |_| false)
                {
                    Outcome::Drag(at) => self.target.request(Request::Drag(at), shell),
                    Outcome::Click(at) => self.target.request(Request::Click(at), shell),
                    _ => {}
                }
            }
            touch::Event::FingerLifted { id, .. } if self.target.touch().is_dragging(id) => {
                let now = Instant::now();
                let touch = self.target.touch_mut();
                let _ = touch.lifted(id, now);

                if let Some(at) = touch.wake(now) {
                    shell.request_redraw_at(at);
                }
            }
            touch::Event::FingerLost { id, .. } if self.target.touch().is_dragging(id) => {
                self.target.touch_mut().lost(id);
            }
            _ => return,
        }

        shell.capture_event();
        shell.request_redraw();
    }
}

/// Draws a selection handle pointing at `at`, the bottom of a line, in the
/// platform's shape: a teardrop on Android, a bar with a dot on iOS.
fn draw_handle<Renderer: renderer::Renderer>(
    renderer: &mut Renderer,
    handle: Handle,
    at: Point,
    line_height: f32,
    color: Color,
) {
    let r = HANDLE_RADIUS;
    let knob = knob(handle, at, line_height);
    let circle = |radius: f32| renderer::Quad {
        bounds: Rectangle::new(
            Point::new(knob.x - radius, knob.y - radius),
            Size::new(radius * 2.0, radius * 2.0),
        ),
        border: border::rounded(radius),
        ..renderer::Quad::default()
    };

    if cfg!(target_os = "ios") {
        if handle == Handle::Caret {
            return;
        }
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle::new(
                    Point::new(at.x - 1.0, at.y - line_height),
                    Size::new(2.0, line_height),
                ),
                ..renderer::Quad::default()
            },
            color,
        );
        renderer.fill_quad(circle(r * 0.6), color);
        return;
    }

    renderer.fill_quad(circle(r), color);
    // The pointed corner of the teardrop, toward the text.
    let corner = match handle {
        Handle::Start => Rectangle::new(Point::new(knob.x, knob.y - r), Size::new(r, r)),
        Handle::End => Rectangle::new(Point::new(knob.x - r, knob.y - r), Size::new(r, r)),
        Handle::Caret => Rectangle::new(
            Point::new(knob.x - r * 0.5, at.y),
            Size::new(r, knob.y - at.y),
        ),
    };
    renderer.fill_quad(
        renderer::Quad {
            bounds: corner,
            ..renderer::Quad::default()
        },
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const F: Finger = Finger(0);

    fn pressed(at: Point) -> (Touch, Instant) {
        let mut touch = Touch::default();
        let now = Instant::now();
        let _ = touch.press(F, at, now);
        (touch, now)
    }

    #[test]
    fn a_tap_places_the_caret_with_its_handle() {
        let (mut touch, _) = pressed(Point::new(10.0, 5.0));
        assert_eq!(
            touch.lifted(F, Instant::now()),
            Outcome::Click(Point::new(10.0, 5.0))
        );
        assert!(touch.has_handles());
        assert!(!touch.has_menu());
    }

    #[test]
    fn where_the_platform_selects_a_hold_only_focuses() {
        let at = Point::new(10.0, 5.0);
        let (mut touch, now) = pressed(at);
        let early = now + Duration::from_millis(100);
        assert_eq!(touch.focus_held(early, false), Outcome::None);
        assert_eq!(
            touch.focus_held(now + LONG_PRESS, false),
            Outcome::Click(at)
        );
        assert_eq!(touch.lifted(F, now + LONG_PRESS), Outcome::None, "once");

        let (mut touch, now) = pressed(at);
        assert_eq!(touch.focus_held(now + LONG_PRESS, true), Outcome::None);
    }

    #[test]
    fn where_the_platform_selects_a_press_beside_the_field_can_be_anothers() {
        let at = Point::new(10.0, 5.0);
        for is_granted in [true, false] {
            let mut messages: Vec<()> = Vec::new();
            let reach = Shell::new(&mut messages).reach(4.0);
            if is_granted {
                reach.grant();
            }
            let mut touch = Touch::default();
            let now = Instant::now();
            let _ = touch.press_near(F, at, now, reach, false);
            let _ = touch.focus_held(now, false);

            let tap = if is_granted {
                Outcome::Click(at)
            } else {
                Outcome::None
            };
            assert_eq!(touch.lifted(F, now), tap);
        }
    }

    #[test]
    fn a_frame_during_a_press_keeps_the_hold_due() {
        let (touch, now) = pressed(Point::new(10.0, 5.0));
        let due = Some(RedrawRequest::At(now + LONG_PRESS));
        assert_eq!(touch.wake(now + Duration::from_millis(100)), due);
        assert_eq!(touch.wake(now + LONG_PRESS), None);
    }

    #[test]
    fn a_password_offers_neither_cut_nor_copy() {
        let items = |secret| Item::allowed(true, secret).collect::<Vec<_>>();
        assert_eq!(items(true), [Item::Paste, Item::SelectAll]);
        assert_eq!(items(false), Item::offered(true));
    }

    #[test]
    fn the_platform_draws_in_the_fields_colours() {
        let selection = Color::from_rgba(0.1, 0.2, 0.9, 0.3);
        assert_eq!(tint(None, selection), Color::from_rgb(0.1, 0.2, 0.9));
        assert_eq!(tint(Some(Color::WHITE), selection), Color::WHITE);
    }

    #[test]
    fn a_long_press_selects_the_word_and_lifting_opens_the_menu() {
        let (mut touch, now) = pressed(Point::new(10.0, 5.0));
        assert_eq!(touch.tick(now + Duration::from_millis(100)), Outcome::None);
        assert_eq!(
            touch.tick(now + LONG_PRESS),
            Outcome::SelectWord(Point::new(10.0, 5.0))
        );
        assert!(touch.has_handles());
        assert_eq!(
            touch.moved(F, Point::new(40.0, 5.0), |_| false),
            Outcome::Drag(Point::new(40.0, 5.0))
        );
        assert!(!touch.has_menu());
        assert_eq!(touch.lifted(F, Instant::now()), Outcome::None);
        assert!(touch.has_menu());
    }

    #[test]
    fn a_finger_held_still_after_a_long_press_keeps_the_word() {
        let (mut touch, now) = pressed(Point::new(10.0, 5.0));
        let _ = touch.tick(now + LONG_PRESS);
        for jitter in [Point::new(12.0, 6.0), Point::new(9.0, 3.0)] {
            assert_eq!(touch.moved(F, jitter, |_| false), Outcome::Hold);
        }
        assert_eq!(
            touch.moved(F, Point::new(20.0, 5.0), |_| false),
            Outcome::Drag(Point::new(20.0, 5.0))
        );
        // Past the threshold, it follows the finger even back near the start.
        assert_eq!(
            touch.moved(F, Point::new(11.0, 5.0), |_| false),
            Outcome::Drag(Point::new(11.0, 5.0))
        );
    }

    #[test]
    fn a_drag_scrolls_instead_of_selecting() {
        let (mut touch, now) = pressed(Point::new(10.0, 50.0));
        let down = |by: Vector| by.y > 0.0;
        assert_eq!(touch.moved(F, Point::new(10.0, 48.0), down), Outcome::Hold);
        assert_eq!(
            touch.moved(F, Point::new(10.0, 30.0), down),
            Outcome::Scroll(Vector::new(0.0, 20.0))
        );
        // It is the text's until the finger lifts, with room or not.
        assert_eq!(
            touch.moved(F, Point::new(10.0, 40.0), down),
            Outcome::Scroll(Vector::new(0.0, -10.0))
        );
        // Holding after the drag selects nothing.
        assert_eq!(touch.tick(now + LONG_PRESS * 2), Outcome::None);
        assert_eq!(touch.lifted(F, Instant::now()), Outcome::None);
        assert!(!touch.has_handles());
    }

    #[test]
    fn a_drag_the_text_has_no_room_for_is_not_its_own() {
        let (mut touch, now) = pressed(Point::new(10.0, 50.0));
        let up = |by: Vector| by.y < 0.0;
        assert_eq!(touch.moved(F, Point::new(10.0, 48.0), up), Outcome::None);
        assert_eq!(touch.moved(F, Point::new(10.0, 30.0), up), Outcome::None);
        // Nor once it turns to where there is room: it belongs to something else by then.
        assert_eq!(touch.moved(F, Point::new(10.0, 90.0), up), Outcome::None);
        assert_eq!(touch.tick(now + LONG_PRESS * 2), Outcome::None);
        assert_eq!(touch.lifted(F, Instant::now()), Outcome::None);
    }

    #[test]
    fn a_tap_outside_unfocuses_and_a_scroll_outside_does_not() {
        let mut touch = Touch::default();
        touch.press_outside(F, Point::new(0.0, -300.0));
        assert_eq!(touch.lifted(F, Instant::now()), Outcome::Unfocus);
        touch.press_outside(F, Point::new(0.0, -300.0));
        assert_eq!(
            touch.moved(F, Point::new(0.0, -200.0), |_| false),
            Outcome::None
        );
        assert_eq!(touch.lifted(F, Instant::now()), Outcome::None);
    }

    #[test]
    fn a_handle_drags_its_end_from_the_text_it_points_at() {
        let mut touch = Touch::default();
        let target = Point::new(50.0, 10.0);
        touch.press_handle(F, Handle::End, Point::new(58.0, 30.0), target);
        assert!(touch.is_dragging(F));
        assert_eq!(
            touch.moved(F, Point::new(60.0, 30.0), |_| false),
            Outcome::None
        );
        assert_eq!(
            touch.moved(F, Point::new(78.0, 30.0), |_| false),
            Outcome::Drag(Point::new(70.0, 10.0))
        );
        assert_eq!(touch.lifted(F, Instant::now()), Outcome::None);
        assert!(touch.has_menu());
    }

    #[test]
    fn a_tap_on_the_caret_handle_toggles_the_menu() {
        let mut touch = Touch::default();
        let target = Point::new(5.0, 20.0);
        for open in [true, false] {
            touch.press_handle(F, Handle::Caret, Point::new(5.0, 34.0), target);
            let _ = touch.lifted(F, Instant::now());
            assert_eq!(touch.has_menu(), open);
        }
    }

    #[test]
    fn the_nearest_handle_in_reach_is_taken() {
        let selection = Selection::Range(vec![
            Rectangle::new(Point::new(20.0, 0.0), crate::core::Size::new(100.0, 20.0)),
            Rectangle::new(Point::new(0.0, 20.0), crate::core::Size::new(30.0, 20.0)),
        ]);
        let handles = handles(&selection, 20.0);
        assert_eq!(handles[0], (Handle::Start, Point::new(20.0, 20.0)));
        assert_eq!(handles[1], (Handle::End, Point::new(30.0, 40.0)));
        let end = knob(Handle::End, handles[1].1, 20.0);
        assert_eq!(hit(&handles, end, 20.0).map(|(h, _)| h), Some(Handle::End));
        assert_eq!(hit(&handles, Point::new(200.0, 200.0), 20.0), None);
    }

    #[test]
    fn the_menu_goes_below_without_room_above() {
        let screen = Rectangle::new(Point::ORIGIN, crate::core::Size::new(400.0, 800.0));
        let size = crate::core::Size::new(200.0, 40.0);
        let high = Rectangle::new(Point::new(390.0, 20.0), crate::core::Size::new(10.0, 20.0));
        let menu = menu_bounds(high, size, screen, 8.0);
        assert!(menu.y > high.y + high.height);
        assert_eq!(menu.x, 400.0 - 200.0 - 8.0);
        let low = Rectangle::new(Point::new(100.0, 500.0), crate::core::Size::new(10.0, 20.0));
        assert_eq!(menu_bounds(low, size, screen, 8.0).y, 500.0 - 8.0 - 40.0);
    }

    /// A tap at `now`, with the caret's handle up.
    fn tapped(now: Instant) -> Touch {
        let mut touch = Touch::default();
        let _ = touch.press(F, Point::new(10.0, 5.0), now);
        let _ = touch.lifted(F, now);
        touch
    }

    #[test]
    fn the_caret_handle_shows_on_a_tap_and_stays_while_touched_recently() {
        let now = Instant::now();
        let mut touch = tapped(now);
        assert!(touch.has_handles());
        assert_eq!(touch.wake(now), Some(RedrawRequest::At(now + CARET_IDLE)));

        let _ = touch.tick(now + CARET_IDLE - Duration::from_millis(1));
        assert!(touch.has_handles());
        assert_eq!(touch.caret_alpha(), 1.0);
    }

    #[test]
    fn the_caret_handle_fades_then_hides_after_the_idle_time() {
        let now = Instant::now();
        let mut touch = tapped(now);

        let _ = touch.tick(now + CARET_IDLE + CARET_FADE / 2);
        assert!(touch.has_handles());
        assert!((touch.caret_alpha() - 0.5).abs() < 0.01);
        assert_eq!(
            touch.wake(now + CARET_IDLE + CARET_FADE / 2),
            Some(RedrawRequest::NextFrame)
        );

        let _ = touch.tick(now + CARET_IDLE + CARET_FADE);
        assert!(!touch.has_handles());
        assert!(!touch.has_menu());
        assert_eq!(touch.wake(now + CARET_IDLE + CARET_FADE), None);
    }

    #[test]
    fn typing_hides_the_caret_handle_at_once() {
        let now = Instant::now();
        let mut touch = tapped(now);
        touch.hide();
        assert!(!touch.has_handles());
        assert_eq!(touch.wake(now), None);
    }

    #[test]
    fn the_next_tap_shows_the_caret_handle_again() {
        let now = Instant::now();
        let mut touch = tapped(now);
        let _ = touch.tick(now + CARET_IDLE + CARET_FADE);
        assert!(!touch.has_handles());

        let later = now + Duration::from_secs(30);
        let _ = touch.press(F, Point::new(20.0, 5.0), later);
        let _ = touch.lifted(F, later);
        assert!(touch.has_handles());
        assert_eq!(touch.caret_alpha(), 1.0);

        let _ = touch.tick(later + Duration::from_secs(1));
        assert!(touch.has_handles());
        let _ = touch.tick(later + CARET_IDLE + CARET_FADE);
        assert!(!touch.has_handles());
    }

    #[test]
    fn a_touch_on_the_caret_handle_restarts_the_idle_time() {
        let now = Instant::now();
        let mut touch = tapped(now);

        // Held for longer than the idle time: it stays up under the finger.
        let at = now + Duration::from_secs(3);
        touch.press_handle(
            F,
            Handle::Caret,
            Point::new(10.0, 20.0),
            Point::new(10.0, 5.0),
        );
        let _ = touch.tick(at + CARET_IDLE * 2);
        assert!(touch.has_handles());

        let _ = touch.lifted(F, at + CARET_IDLE * 2);
        let _ = touch.tick(at + CARET_IDLE * 2 + Duration::from_secs(1));
        assert!(touch.has_handles());
        assert_eq!(touch.caret_alpha(), 1.0);
    }

    #[test]
    fn the_handles_of_a_selection_stay() {
        let now = Instant::now();
        let mut touch = tapped(now);
        let _ = touch.press(F, Point::new(30.0, 5.0), now);
        let _ = touch.tick(now + LONG_PRESS);
        let _ = touch.lifted(F, now + LONG_PRESS);
        let _ = touch.tick(now + Duration::from_secs(60));
        assert!(touch.has_handles());
        assert_eq!(touch.wake(now + Duration::from_secs(60)), None);

        // So do those made by select all from a caret's menu.
        let mut touch = tapped(now);
        touch.selected();
        let _ = touch.tick(now + Duration::from_secs(60));
        assert!(touch.has_handles());
    }
}
