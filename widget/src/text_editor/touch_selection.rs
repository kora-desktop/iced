//! Selecting text with a finger, as phones do.
//!
//! A finger dragged over the text scrolls it instead of selecting. Held still
//! for [`LONG_PRESS`], it selects the word under it, and moving on extends the
//! selection word by word. A selection made this way shows a handle at each
//! end that drags that end, and a floating menu to cut, copy, paste and
//! select all. A tap places the caret with a handle under it; a tap on that
//! handle opens the menu with paste.
//!
//! [`Touch`] is the state of these gestures, apart from any widget. Points are
//! in the text's own space, as [`Action::Click`] takes them.
//!
//! [`Action::Click`]: crate::text_editor::Action::Click
use crate::core::text::editor::Selection;
use crate::core::time::{Duration, Instant};
use crate::core::touch::Finger;
use crate::core::{Point, Rectangle, Vector};

/// How long a finger must stay still to select the word under it.
pub const LONG_PRESS: Duration = Duration::from_millis(500);

/// How far, in logical pixels, a finger moves before it counts as a drag.
pub const SLOP: f32 = 8.0;

/// The radius of a handle's round part.
pub const HANDLE_RADIUS: f32 = 10.0;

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
    /// Scroll the text down by this many pixels; negative scrolls up.
    Scroll(f32),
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
    /// Held long enough: the word is selected and moving extends it.
    Selecting { finger: Finger },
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
}

impl Touch {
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
    }

    /// Closes the menu and keeps the handles.
    pub fn close_menu(&mut self) {
        self.menu = false;
    }

    /// A finger went down on the text at `at`. Returns when to call [`Self::tick`].
    pub fn press(&mut self, finger: Finger, at: Point, now: Instant) -> Instant {
        self.phase = Phase::Pressed {
            finger,
            from: at,
            since: now,
        };
        now + LONG_PRESS
    }

    /// A finger went down outside the editor, at `at`.
    pub fn press_outside(&mut self, finger: Finger, at: Point) {
        self.phase = Phase::Outside { finger, from: at };
    }

    /// A finger went down on `handle`, which points at `target` in the text.
    pub fn press_handle(&mut self, finger: Finger, handle: Handle, at: Point, target: Point) {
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
        match self.phase {
            Phase::Pressed {
                finger,
                from,
                since,
            } if now >= since + LONG_PRESS => {
                self.phase = Phase::Selecting { finger };
                self.handles = true;
                self.menu = false;
                Outcome::SelectWord(from)
            }
            _ => Outcome::None,
        }
    }

    /// A finger moved to `at`.
    pub fn moved(&mut self, finger: Finger, at: Point) -> Outcome {
        match &mut self.phase {
            Phase::Pressed {
                finger: f, from, ..
            } if *f == finger => {
                if from.distance(at) < SLOP {
                    return Outcome::None;
                }
                let scroll = from.y - at.y;
                self.phase = Phase::Scrolling { finger, last: at };
                Outcome::Scroll(scroll)
            }
            Phase::Scrolling { finger: f, last } if *f == finger => {
                let scroll = last.y - at.y;
                *last = at;
                Outcome::Scroll(scroll)
            }
            Phase::Selecting { finger: f } if *f == finger => Outcome::Drag(at),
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

    /// A finger went up.
    pub fn lifted(&mut self, finger: Finger) -> Outcome {
        let outcome = match self.phase {
            Phase::Pressed {
                finger: f, from, ..
            } if f == finger => {
                // A tap: the caret goes there, with its handle.
                self.handles = true;
                self.menu = false;
                Outcome::Click(from)
            }
            Phase::Selecting { finger: f } if f == finger => {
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
            | Phase::Selecting { finger: f }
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
        assert_eq!(touch.lifted(F), Outcome::Click(Point::new(10.0, 5.0)));
        assert!(touch.has_handles());
        assert!(!touch.has_menu());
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
            touch.moved(F, Point::new(40.0, 5.0)),
            Outcome::Drag(Point::new(40.0, 5.0))
        );
        assert!(!touch.has_menu());
        assert_eq!(touch.lifted(F), Outcome::None);
        assert!(touch.has_menu());
    }

    #[test]
    fn a_drag_scrolls_instead_of_selecting() {
        let (mut touch, now) = pressed(Point::new(10.0, 50.0));
        assert_eq!(touch.moved(F, Point::new(10.0, 48.0)), Outcome::None);
        assert_eq!(
            touch.moved(F, Point::new(10.0, 30.0)),
            Outcome::Scroll(20.0)
        );
        assert_eq!(
            touch.moved(F, Point::new(10.0, 40.0)),
            Outcome::Scroll(-10.0)
        );
        // Holding after the drag selects nothing.
        assert_eq!(touch.tick(now + LONG_PRESS * 2), Outcome::None);
        assert_eq!(touch.lifted(F), Outcome::None);
        assert!(!touch.has_handles());
    }

    #[test]
    fn a_tap_outside_unfocuses_and_a_scroll_outside_does_not() {
        let mut touch = Touch::default();
        touch.press_outside(F, Point::new(0.0, -300.0));
        assert_eq!(touch.lifted(F), Outcome::Unfocus);
        touch.press_outside(F, Point::new(0.0, -300.0));
        assert_eq!(touch.moved(F, Point::new(0.0, -200.0)), Outcome::None);
        assert_eq!(touch.lifted(F), Outcome::None);
    }

    #[test]
    fn a_handle_drags_its_end_from_the_text_it_points_at() {
        let mut touch = Touch::default();
        let target = Point::new(50.0, 10.0);
        touch.press_handle(F, Handle::End, Point::new(58.0, 30.0), target);
        assert!(touch.is_dragging(F));
        assert_eq!(touch.moved(F, Point::new(60.0, 30.0)), Outcome::None);
        assert_eq!(
            touch.moved(F, Point::new(78.0, 30.0)),
            Outcome::Drag(Point::new(70.0, 10.0))
        );
        assert_eq!(touch.lifted(F), Outcome::None);
        assert!(touch.has_menu());
    }

    #[test]
    fn a_tap_on_the_caret_handle_toggles_the_menu() {
        let mut touch = Touch::default();
        let target = Point::new(5.0, 20.0);
        for open in [true, false] {
            touch.press_handle(F, Handle::Caret, Point::new(5.0, 34.0), target);
            let _ = touch.lifted(F);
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
}
