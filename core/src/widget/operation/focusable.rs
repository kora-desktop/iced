//! Operate on widgets that can be focused.
use std::cell::{Cell, RefCell};

use crate::keyboard::{self, key::Named};
use crate::mouse;
use crate::touch;
use crate::widget::Id;
use crate::widget::operation::{self, Operation, Outcome, Scrollable};
use crate::{Event, Rectangle, Vector};

thread_local! {
    /// Center of the widget that was focused before the last directional
    /// navigation. Used as a tiebreaker when multiple in-beam candidates
    /// have equal primary-axis distance — the candidate closest to the
    /// previous origin wins, producing natural "return to where I came
    /// from" behavior.
    static PREV_FOCUS_CENTER: Cell<Option<(f32, f32)>> = const { Cell::new(None) };

    /// Index and bounds of the last widget that was focused during
    /// directional navigation. When nothing is focused and a direction
    /// key is pressed, we try to restore focus to this widget (if it
    /// still exists at the same tree position with matching bounds)
    /// and navigate from there, rather than always jumping to the
    /// first widget.
    static LAST_FOCUSED: Cell<Option<(usize, Rectangle)>> = const { Cell::new(None) };

    /// Set to `true` whenever a focus operation changes which widget is
    /// focused. The runtime checks and clears this flag after processing
    /// widget operations, injecting a `FocusChanged` event when set.
    static FOCUS_DIRTY: Cell<bool> = const { Cell::new(false) };

    /// Counts the times an operation gave a widget focus.
    static FOCUS_GENERATION: Cell<u64> = const { Cell::new(0) };

    static LAST_ACT: Cell<LastAct> = const { Cell::new(LastAct::Other) };

    /// Whether the last act was a move in a direction that no event told of. A focus given after
    /// it is the app's.
    static STEERED: Cell<bool> = const { Cell::new(false) };

    static HELD: RefCell<Vec<mouse::Button>> = const { RefCell::new(Vec::new()) };
}

/// How a person last acted, in any window of this thread.
///
/// A focus that moves says nothing about who moved it: a key, or an app that gives it back once
/// a dialog closes. What the person did last tells them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LastAct {
    /// Nothing yet, or a key not named below, a shortcut included.
    #[default]
    Other,
    /// Moved by Tab or an arrow, or in a direction by something that sends no event, such as a
    /// game controller.
    Moved,
    /// Used or left something by key: Enter, Space, Escape or a phone's Back; or pressed the
    /// focused widget with something that sends no event, such as a game controller.
    Used,
    /// Pressed a mouse button or touched the screen.
    Pointer,
    /// Moved the focus with a screen reader.
    Reader,
}

/// Returns how the person last acted.
#[must_use]
pub fn last_act() -> LastAct {
    LAST_ACT.get()
}

/// Returns whether a mouse button is held, as in a drag, in any window of this thread.
#[must_use]
pub fn is_pointer_held() -> bool {
    HELD.with_borrow(|held| !held.is_empty())
}

/// Forgets the mouse buttons that are held.
///
/// The runtime calls it once the system takes the pointer for a drag: it may keep the release.
pub fn release_pointer() {
    HELD.with_borrow_mut(Vec::clear);
}

/// The mouse buttons held at one moment. See [`held_buttons`].
#[derive(Debug, Clone, Default)]
pub struct HeldButtons(Vec<mouse::Button>);

impl HeldButtons {
    /// Makes these the buttons that are held, before the events since are noted again.
    pub fn restore(&self) {
        HELD.with_borrow_mut(|held| held.clone_from(&self.0));
    }
}

/// Returns the mouse buttons that are held.
///
/// The runtime goes back to them to give each widget the ones held at the event it handles,
/// rather than at the last of those that came together.
#[must_use]
pub fn held_buttons() -> HeldButtons {
    HeldButtons(HELD.with_borrow(Clone::clone))
}

/// Records the mouse button that `event` presses or releases.
pub fn note_buttons(event: &Event) {
    match event {
        Event::Mouse(mouse::Event::ButtonPressed(button)) => HELD.with_borrow_mut(|held| {
            if !held.contains(button) {
                held.push(*button);
            }
        }),
        Event::Mouse(mouse::Event::ButtonReleased(button)) => {
            HELD.with_borrow_mut(|held| held.retain(|other| other != button));
        }
        // A system drag, or a window that closes, takes the release; the pointer enters again
        // after it. A window that loses the focus says nothing: a drag goes on in another.
        Event::Mouse(mouse::Event::CursorEntered) => release_pointer(),
        _ => {}
    }
}

/// Records `event` as the last act, if it is one, and the mouse button it presses or releases.
///
/// The runtime calls it for every event, those that an overlay captures included.
pub fn note_event(event: &Event) {
    note_buttons(event);

    let act = match event {
        Event::Mouse(mouse::Event::ButtonPressed(_))
        | Event::Touch(touch::Event::FingerPressed { .. }) => LastAct::Pointer,
        Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => match key {
            keyboard::Key::Named(
                Named::Tab
                | Named::ArrowUp
                | Named::ArrowDown
                | Named::ArrowLeft
                | Named::ArrowRight,
            ) if (*modifiers - keyboard::Modifiers::SHIFT).is_empty() => LastAct::Moved,
            keyboard::Key::Named(
                Named::Enter | Named::Space | Named::Escape | Named::BrowserBack,
            ) => LastAct::Used,
            // On its way to a combination.
            keyboard::Key::Named(
                Named::Shift
                | Named::Control
                | Named::Alt
                | Named::AltGraph
                | Named::Super
                | Named::Meta
                | Named::Hyper
                | Named::Fn,
            ) => return,
            _ => LastAct::Other,
        },
        _ => return,
    };

    note_act(act);
}

fn note_act(act: LastAct) {
    LAST_ACT.set(act);
    STEERED.set(false);
}

/// Records that a screen reader is about to move the focus.
pub fn note_reader() {
    note_act(LastAct::Reader);
}

/// Marks that a focus change occurred during an operation.
///
/// Called internally by focus operations when they call
/// [`Focusable::focus()`] or [`Focusable::unfocus()`].
pub fn mark_focus_dirty() {
    FOCUS_DIRTY.set(true);
}

/// Returns `true` if a focus change occurred since the last call,
/// clearing the flag.
///
/// Called by the runtime after processing widget operations.
pub fn take_focus_dirty() -> bool {
    FOCUS_DIRTY.replace(false)
}

/// Marks that an operation gave a widget focus: bumps [`focus_generation`]
/// and marks focus dirty.
///
/// Call it after [`Focusable::focus()`] in an operation that moves focus; or
/// [`mark_focus_moved`], if the person moved it there.
pub fn mark_focus_gained() {
    // A controller's Back sends nothing either: the app only gives the focus back.
    if STEERED.get() {
        note_act(LastAct::Used);
    }

    count_focus_gained();
}

/// Like [`mark_focus_gained`], for a focus the person moved by keyboard or controller.
///
/// An app that moves the focus itself for them, by its own [`Operation`], calls it so that the
/// move counts as [`LastAct::Moved`], and a tooltip opens there.
pub fn mark_focus_moved() {
    note_act(LastAct::Moved);
    STEERED.set(true);
    count_focus_gained();
}

fn count_focus_gained() {
    FOCUS_GENERATION.set(FOCUS_GENERATION.get().wrapping_add(1));
    mark_focus_dirty();
}

/// Returns a counter that changes every time an operation gives a widget
/// focus.
///
/// A widget that follows focus compares it between passes to tell that focus
/// moved, even between widgets that have no [`Id`].
#[must_use]
pub fn focus_generation() -> u64 {
    FOCUS_GENERATION.get()
}

/// The internal state of a widget that can be focused.
pub trait Focusable {
    /// Returns whether the widget is focused or not.
    fn is_focused(&self) -> bool;

    /// Returns whether the widget is focused and its focus should be shown.
    ///
    /// This is the `:focus-visible` of a browser: a button focused by a key shows it, one focused
    /// by a click does not. A widget that cannot tell them apart shows every focus.
    fn is_focus_visible(&self) -> bool {
        self.is_focused()
    }

    /// Focuses the widget.
    fn focus(&mut self);

    /// Unfocuses the widget.
    fn unfocus(&mut self);

    /// Requests activation of the focused widget (e.g. gamepad A button).
    ///
    /// The widget should set an internal flag that is consumed during the
    /// next event-processing cycle to fire its `on_press` handler.
    /// Returns `true` if the widget accepted the press.
    ///
    /// The default implementation does nothing and returns `false`.
    fn press(&mut self) -> bool {
        false
    }

    /// Gives the focused widget a chance to consume a directional input
    /// before focus moves to another widget.
    ///
    /// For example, a focusable scrollable returns `true` (and scrolls
    /// internally) when the direction still has room to scroll, preventing
    /// focus from leaving. At a scroll boundary it returns `false` so
    /// focus proceeds to the next widget.
    ///
    /// The default implementation returns `false` (direction not consumed).
    fn consume_direction(&mut self, _direction: FocusDirection) -> bool {
        false
    }
}

/// Spatial direction for directional focus navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusDirection {
    /// Move focus upward.
    Up,
    /// Move focus downward.
    Down,
    /// Move focus to the left.
    Left,
    /// Move focus to the right.
    Right,
}

/// A summary of the focusable widgets present on a widget tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Count {
    /// The index of the current focused widget, if any.
    pub focused: Option<usize>,

    /// The total amount of focusable widgets.
    pub total: usize,
}

/// Produces an [`Operation`] that focuses the widget with the given [`Id`].
pub fn focus<T>(target: Id) -> impl Operation<T> {
    struct Focus {
        target: Id,
    }

    impl<T> Operation<T> for Focus {
        fn focusable(&mut self, id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
            match id {
                Some(id) if id == &self.target => {
                    let was_focused = state.is_focused();
                    state.focus();
                    if was_focused {
                        mark_focus_dirty();
                    } else {
                        mark_focus_gained();
                    }
                }
                _ => {
                    state.unfocus();
                }
            }
        }

        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
            operate(self);
        }
    }

    Focus { target }
}

/// Produces an [`Operation`] that unfocuses the focused widget.
pub fn unfocus<T>() -> impl Operation<T> {
    struct Unfocus;

    impl<T> Operation<T> for Unfocus {
        fn focusable(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
            if state.is_focused() {
                state.unfocus();
                mark_focus_dirty();
            }
        }

        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
            operate(self);
        }
    }

    Unfocus
}

/// Produces an [`Operation`] that generates a [`Count`] and chains it with the
/// provided function to build a new [`Operation`].
pub fn count() -> impl Operation<Count> {
    struct CountFocusable {
        count: Count,
    }

    impl Operation<Count> for CountFocusable {
        fn focusable(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
            if state.is_focused() {
                self.count.focused = Some(self.count.total);
            }

            self.count.total += 1;
        }

        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Count>)) {
            operate(self);
        }

        fn finish(&self) -> Outcome<Count> {
            Outcome::Some(self.count)
        }
    }

    CountFocusable {
        count: Count::default(),
    }
}

/// Produces an [`Operation`] that searches for the current focused widget, and
/// - if found, focuses the previous focusable widget.
/// - if not found, focuses the last focusable widget.
pub fn focus_previous<T>() -> impl Operation<T>
where
    T: Send + 'static,
{
    struct FocusPrevious {
        count: Count,
        current: usize,
    }

    impl<T> Operation<T> for FocusPrevious {
        fn focusable(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
            if self.count.total == 0 {
                return;
            }

            match self.count.focused {
                None if self.current == self.count.total - 1 => {
                    state.focus();
                    mark_focus_gained();
                }
                Some(0) if self.current == 0 => state.unfocus(),
                Some(0) => {}
                Some(focused) if focused == self.current => state.unfocus(),
                Some(focused) if focused - 1 == self.current => {
                    state.focus();
                    mark_focus_gained();
                }
                _ => {}
            }

            self.current += 1;
        }

        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
            operate(self);
        }
    }

    operation::then(count(), |count| FocusPrevious { count, current: 0 })
}

/// Produces an [`Operation`] that searches for the current focused widget, and
/// - if found, focuses the next focusable widget.
/// - if not found, focuses the first focusable widget.
pub fn focus_next<T>() -> impl Operation<T>
where
    T: Send + 'static,
{
    struct FocusNext {
        count: Count,
        current: usize,
    }

    impl<T> Operation<T> for FocusNext {
        fn focusable(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
            match self.count.focused {
                None if self.current == 0 => {
                    state.focus();
                    mark_focus_gained();
                }
                Some(focused) if focused == self.current => state.unfocus(),
                Some(focused) if focused + 1 == self.current => {
                    state.focus();
                    mark_focus_gained();
                }
                _ => {}
            }

            self.current += 1;
        }

        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
            operate(self);
        }
    }

    operation::then(count(), |count| FocusNext { count, current: 0 })
}

/// Produces an [`Operation`] that searches for the current focused widget
/// and stores its ID. This ignores widgets that do not have an ID.
pub fn find_focused() -> impl Operation<Id> {
    struct FindFocused {
        focused: Option<Id>,
    }

    impl Operation<Id> for FindFocused {
        fn focusable(&mut self, id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
            if state.is_focused() && id.is_some() {
                self.focused = id.cloned();
            }
        }

        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Id>)) {
            operate(self);
        }

        fn finish(&self) -> Outcome<Id> {
            if let Some(id) = &self.focused {
                Outcome::Some(id.clone())
            } else {
                Outcome::None
            }
        }
    }

    FindFocused { focused: None }
}

/// Produces an [`Operation`] that searches for the focusable widget
/// and stores whether it is focused or not. This ignores widgets that
/// do not have an ID.
pub fn is_focused(target: Id) -> impl Operation<bool> {
    struct IsFocused {
        target: Id,
        is_focused: Option<bool>,
    }

    impl Operation<bool> for IsFocused {
        fn focusable(&mut self, id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
            if id.is_some_and(|id| *id == self.target) {
                self.is_focused = Some(state.is_focused());
            }
        }

        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<bool>)) {
            if self.is_focused.is_some() {
                return;
            }

            operate(self);
        }

        fn finish(&self) -> Outcome<bool> {
            self.is_focused.map_or(Outcome::None, Outcome::Some)
        }
    }

    IsFocused {
        target,
        is_focused: None,
    }
}

/// Produces an [`Operation`] that activates the currently focused widget
/// by calling [`Focusable::press()`]. This is the preferred way to trigger
/// a focused widget from gamepad input — it targets only the focused widget
/// without injecting synthetic keyboard events.
pub fn press_focused<T>() -> impl Operation<T>
where
    T: Send + 'static,
{
    struct PressFocused;

    impl<T> Operation<T> for PressFocused {
        fn focusable(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
            if state.is_focused() {
                // A controller sends no event that says so.
                note_act(LastAct::Used);
                let _ = state.press();
            }
        }

        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
            operate(self);
        }
    }

    PressFocused
}

/// How focus moves through a region of the widget tree.
///
/// The right rule is regional, not global. A chip strip or a shelf of cards is
/// a row the user walks along and should not fall out of at its ends; a details
/// panel deliberately places its controls at differing heights and expects
/// Left/Right to reach them anyway. A group lets each region say which it is.
///
/// Groups are entered and left by wrapper widgets through
/// [`Operation::enter_focus_group`], and nest — the innermost group containing
/// a widget is the one that governs a move starting from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FocusGroup {
    /// Whether a horizontal move may leave the row it started on.
    ///
    /// Defaults to `false`: Left/Right stay on their row. See [`shares_band`]
    /// for why that is the safer default.
    pub horizontal_leaves_row: bool,

    /// Whether a vertical move stops at every row, whichever side it is on.
    ///
    /// Defaults to `false`: Up/Down prefer what is straight above or below, as
    /// in a grid. A conversation, whose messages alternate sides, wants `true`.
    pub vertical_visits_rows: bool,

    /// Whether a move ranks what lies ahead by centres alone: the distance
    /// ahead plus three times the distance across, and a penalty for anything
    /// further across than the focused widget is wide (tall, for Left/Right).
    /// This is the ranking of a web page's spatial navigation, as consoles use.
    ///
    /// Defaults to `false`: edges, beam overlap and focus order rank, as in a
    /// grid. The other fields still filter which widgets are candidates.
    pub ranks_by_centre: bool,
}

/// A focusable widget seen during a scan, in tree order.
#[derive(Debug, Clone)]
struct Spot {
    /// Position in the tree walk.
    index: usize,
    bounds: Rectangle,
    /// Where it is on screen: `bounds` with every scroll area's offset applied.
    seen: Rectangle,
    /// The scroll areas containing it, outermost first.
    areas: Vec<usize>,
    id: Option<Id>,
    /// Traversal order hint; lower wins ties. [`u32::MAX`] when unset.
    order: u32,
    /// The innermost group containing this widget.
    group: FocusGroup,
}

/// A scroll area seen during a scan.
#[derive(Debug, Clone, Copy)]
struct Area {
    /// Its viewport on screen.
    viewport: Rectangle,
    /// How far its content is scrolled, outer areas included.
    scrolled: Vector,
}

/// A snapshot of all focusable widgets: their indices, bounds, and which is focused.
#[derive(Debug, Clone, Default)]
struct SpatialScan {
    /// Every focusable widget in tree order.
    widgets: Vec<Spot>,
    /// Index + bounds of the currently focused widget, if any.
    focused: Option<(usize, Rectangle)>,
    /// Running counter while scanning.
    total: usize,
    /// The direction to move focus.
    direction: Option<FocusDirection>,
    /// Whether to wrap to the opposite edge when no candidate exists.
    wrap: bool,
    /// Whether the focused widget consumed the direction (e.g. scrolled).
    direction_consumed: bool,
    /// Pending focus order hint for the next `focusable()` call.
    pending_order: Option<u32>,
    /// Groups currently open in the walk; the last one is the innermost.
    open_groups: Vec<FocusGroup>,
    /// Every scroll area in tree order.
    areas: Vec<Area>,
    /// Areas currently open in the walk; the last one is the innermost.
    open_areas: Vec<usize>,
    /// The area met last, whose content the next traversal enters.
    next_area: Option<usize>,
}

impl SpatialScan {
    /// How far the widgets now walked are scrolled.
    fn scrolled(&self) -> Vector {
        self.open_areas
            .last()
            .map_or(Vector::ZERO, |&area| self.areas[area].scrolled)
    }

    /// Whether `spot` is out of `area`'s viewport.
    fn hides(&self, area: usize, spot: &Spot) -> bool {
        !self.areas[area].viewport.intersects(&spot.seen)
    }

    fn is_on_screen(&self, spot: &Spot) -> bool {
        !spot.areas.iter().any(|&area| self.hides(area, spot))
    }

    /// Whether a move from `here` may end on `spot`: one scrolled out of an area is only
    /// reached from inside that area, which scrolls to it.
    fn is_reachable(&self, here: &Spot, spot: &Spot) -> bool {
        spot.areas
            .iter()
            .all(|area| here.areas.contains(area) || !self.hides(*area, spot))
    }
}

/// Produces an [`Operation`] that collects all focusable widget bounds.
fn spatial_scan(direction: FocusDirection, wrap: bool) -> impl Operation<SpatialScan> {
    struct Scan {
        result: SpatialScan,
    }

    impl Operation<SpatialScan> for Scan {
        fn focus_order_hint(&mut self, order: u32) {
            self.result.pending_order = Some(order);
        }

        fn enter_focus_group(&mut self, group: FocusGroup) {
            self.result.open_groups.push(group);
        }

        fn exit_focus_group(&mut self) {
            let _ = self.result.open_groups.pop();
        }

        fn scrollable(
            &mut self,
            _id: Option<&Id>,
            bounds: Rectangle,
            _content_bounds: Rectangle,
            translation: Vector,
            _state: &mut dyn Scrollable,
        ) {
            let outer = self.result.scrolled();
            self.result.next_area = Some(self.result.areas.len());
            self.result.areas.push(Area {
                viewport: bounds - outer,
                scrolled: outer + translation,
            });
        }

        fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
            let idx = self.result.total;
            let order = self.result.pending_order.take().unwrap_or(u32::MAX);
            self.result.widgets.push(Spot {
                index: idx,
                bounds,
                seen: bounds - self.result.scrolled(),
                areas: self.result.open_areas.clone(),
                id: id.cloned(),
                order,
                group: self.result.open_groups.last().copied().unwrap_or_default(),
            });
            if state.is_focused() {
                self.result.focused = Some((idx, bounds));
                // Let the focused widget consume the direction (e.g. scroll).
                if let Some(direction) = self.result.direction
                    && state.consume_direction(direction)
                {
                    self.result.direction_consumed = true;
                }
            }
            self.result.total += 1;
        }

        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<SpatialScan>)) {
            let outside = self.result.open_areas.len();
            self.result.open_areas.extend(self.result.next_area.take());
            operate(self);
            self.result.open_areas.truncate(outside);
        }

        fn finish(&self) -> Outcome<SpatialScan> {
            Outcome::Some(self.result.clone())
        }
    }

    Scan {
        result: SpatialScan {
            direction: Some(direction),
            wrap,
            ..SpatialScan::default()
        },
    }
}

/// Produces an [`Operation`] that moves focus to the nearest focusable widget
/// in the given [`FocusDirection`] based on spatial position.
///
/// If no widget is currently focused, focuses the first widget.
/// If no candidate exists in the requested direction, wraps to the opposite
/// edge (e.g. Down at the bottom → top-most widget).
pub fn focus_directional<T>(direction: FocusDirection) -> impl Operation<T>
where
    T: Send + 'static,
{
    focus_directional_impl(direction, true)
}

/// Like [`focus_directional`], but does **not** wrap to the opposite edge
/// when no candidate exists in the requested direction. Focus simply stays
/// on the currently focused widget.
pub fn focus_directional_no_wrap<T>(direction: FocusDirection) -> impl Operation<T>
where
    T: Send + 'static,
{
    focus_directional_impl(direction, false)
}

fn focus_directional_impl<T>(direction: FocusDirection, wrap: bool) -> impl Operation<T>
where
    T: Send + 'static,
{
    struct FocusDirectional {
        scan: SpatialScan,
        target_index: Option<usize>,
        current: usize,
    }

    impl<T> Operation<T> for FocusDirectional {
        fn focusable(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
            if let Some(target) = self.target_index {
                // Unfocus the previously focused widget.
                if self
                    .scan
                    .focused
                    .is_some_and(|(idx, _)| idx == self.current)
                {
                    state.unfocus();
                }
                // Focus the target widget.
                if self.current == target {
                    state.focus();
                    mark_focus_moved();
                }
            }
            self.current += 1;
        }

        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
            operate(self);
        }
    }

    fn apply_directional(scan: SpatialScan) -> FocusDirectional {
        // A controller sends no event that says so.
        note_act(LastAct::Moved);
        STEERED.set(true);

        // If the focused widget consumed the direction (e.g. scrolled),
        // don't move focus at all.
        if scan.direction_consumed {
            log::trace!("[FocusDir] direction consumed by focused widget — not moving focus");
            return FocusDirectional {
                scan,
                target_index: None,
                current: 0,
            };
        }

        let direction = scan.direction.unwrap_or(FocusDirection::Down);
        let wrap = scan.wrap;

        log::trace!(
            "[FocusDir] direction={:?}, {} widgets, focused={:?}",
            direction,
            scan.widgets.len(),
            scan.focused
                .map(|(idx, b)| (idx, b.x, b.y, b.width, b.height)),
        );

        if log::log_enabled!(log::Level::Trace) {
            for spot in &scan.widgets {
                log::trace!(
                    "[FocusDir]   widget[{}] id={:?} x={:.0} y={:.0} w={:.0} h={:.0}",
                    spot.index,
                    spot.id,
                    spot.bounds.x,
                    spot.bounds.y,
                    spot.bounds.width,
                    spot.bounds.height,
                );
            }
        }

        let target_index = find_directional_target(&scan, direction, wrap);

        log::trace!(
            "[FocusDir] target_index={:?} (from {:?} → {:?})",
            target_index,
            scan.focused.map(|(i, _)| i),
            target_index,
        );

        // Save the current focused widget's center so the *next* directional
        // navigation can use it as a tiebreaker ("return to origin").
        if let Some((_idx, bounds)) = scan.focused
            && target_index.is_some()
        {
            let c = bounds.center();
            PREV_FOCUS_CENTER.set(Some((c.x, c.y)));
        }

        // Remember whichever widget ends up focused (target if moving,
        // current if staying put) so we can restore it later when
        // nothing is focused.
        let last = target_index
            .and_then(|ti| {
                scan.widgets
                    .iter()
                    .find(|spot| spot.index == ti)
                    .map(|spot| (spot.index, spot.bounds))
            })
            .or(scan.focused);
        if let Some(entry) = last {
            LAST_FOCUSED.set(Some(entry));
        }

        FocusDirectional {
            scan,
            target_index,
            current: 0,
        }
    }

    operation::then(spatial_scan(direction, wrap), apply_directional)
}

/// Finds the best focusable widget in the given direction from the currently
/// focused widget using a beam-based spatial proximity algorithm with
/// navigation history.
///
/// Ranking:
/// 1. Candidates whose cross-axis extent overlaps with the source widget's
///    projection ("in beam") are always preferred over those outside the beam.
/// 2. Among in-beam candidates, the closest by primary-axis edge distance wins.
/// 3. In-beam ties are broken by navigation history: the candidate whose center
///    is closest (cross-axis) to the *previously* focused widget wins, producing
///    natural "return to where I came from" behavior. Without history, more
///    beam overlap wins.
/// 4. Among out-of-beam candidates, a weighted edge distance is used
///    (primary × 1 + cross × 3) to favour roughly-aligned widgets.
///
/// Horizontal moves are the exception to (4): they never leave their row.
/// See [`shares_band`].
///
/// Widgets are compared by where they are on screen, and the rest of a scroll
/// area comes before anything outside it: the innermost area with a row that
/// way, or with something further along the row, takes the move.
///
/// Returns `Some(index)` of the best candidate, or a direction-appropriate
/// edge widget if nothing is focused, or `None` if there are no candidates.
fn find_directional_target(
    scan: &SpatialScan,
    direction: FocusDirection,
    wrap: bool,
) -> Option<usize> {
    if scan.widgets.is_empty() {
        return None;
    }

    let Some((focused_idx, _)) = scan.focused else {
        // Nothing focused — try to restore the last focused widget
        // if it still exists at the same tree position with matching bounds.
        if let Some((last_idx, last_bounds)) = LAST_FOCUSED.get()
            && scan
                .widgets
                .iter()
                .any(|spot| spot.index == last_idx && bounds_match(spot.bounds, last_bounds))
        {
            return Some(last_idx);
        }

        // No restorable widget — pick the edge widget that matches
        // the direction the user is pressing FROM (opposite edge), out of
        // what is on screen.
        let on_screen = scan
            .widgets
            .iter()
            .filter(|spot| scan.is_on_screen(spot))
            .map(|spot| (spot.index, spot.seen));
        return edge_widget(on_screen, direction)
            .or_else(|| edge_widget(laid_out(scan), direction));
    };

    let here = scan.widgets.iter().find(|spot| spot.index == focused_idx)?;

    let is_vertical = matches!(direction, FocusDirection::Up | FocusDirection::Down);

    here.areas
        .iter()
        .rev()
        .find_map(|area| {
            nearest(scan, here, direction, |spot| {
                spot.areas.contains(area) && shares_band(here.seen, spot.seen) != is_vertical
            })
        })
        .or_else(|| nearest(scan, here, direction, |_| true))
        .or_else(|| wrap.then(|| wrap_widget(scan, focused_idx, direction)))
}

/// The best candidate `direction` of `here`, among those `is_candidate` accepts.
fn nearest(
    scan: &SpatialScan,
    here: &Spot,
    direction: FocusDirection,
    is_candidate: impl Fn(&Spot) -> bool,
) -> Option<usize> {
    let focused_bounds = here.seen;
    let origin = focused_bounds.center();
    let prev_center = PREV_FOCUS_CENTER.get();

    // A move is governed by the group it starts from, so that a shelf inside a
    // loose panel still keeps its own rules.
    let group = here.group;
    let visits_rows = group.vertical_visits_rows
        && matches!(direction, FocusDirection::Up | FocusDirection::Down);

    // Best candidate: (index, in_beam, primary_edge_dist, beam_overlap,
    //                  cross_edge_dist, history_dist, focus_order).
    let mut best: Option<(usize, bool, f32, f32, f32, f32, u32)> = None;
    // With `ranks_by_centre`: (index, score), lower wins and the first of equals stays.
    let mut by_centre: Option<(usize, f32)> = None;

    for spot in &scan.widgets {
        if spot.index == here.index || !scan.is_reachable(here, spot) || !is_candidate(spot) {
            continue;
        }

        let idx = spot.index;
        let bounds = spot.seen;
        let order = spot.order;

        let candidate = bounds.center();

        // Check the candidate is in the correct direction.
        let in_direction = match direction {
            FocusDirection::Up => candidate.y < origin.y,
            FocusDirection::Down => candidate.y > origin.y,
            FocusDirection::Left => candidate.x < origin.x,
            FocusDirection::Right => candidate.x > origin.x,
        };

        if !in_direction {
            continue;
        }

        // Unless its group says otherwise, a horizontal move stays on its row:
        // a candidate off the row is not a candidate at all. Vertical moves
        // always keep the out-of-beam fallback — stepping between sections of
        // different widths is the point of it.
        if !group.horizontal_leaves_row
            && matches!(direction, FocusDirection::Left | FocusDirection::Right)
            && !shares_band(focused_bounds, bounds)
        {
            continue;
        }

        // What is beside it is neither above nor below it.
        if visits_rows && shares_band(focused_bounds, bounds) {
            continue;
        }

        if group.ranks_by_centre {
            if let Some(score) = centre_score(focused_bounds, bounds, direction)
                && by_centre.is_none_or(|(_, best)| score < best)
            {
                by_centre = Some((idx, score));
            }
            continue;
        }

        // Compute edge-to-edge distances and beam overlap.
        let (primary_dist, beam_overlap, cross_dist) = match direction {
            FocusDirection::Up | FocusDirection::Down => {
                let primary = edge_dist(
                    focused_bounds.y,
                    focused_bounds.y + focused_bounds.height,
                    bounds.y,
                    bounds.y + bounds.height,
                );
                let beam = axis_overlap(
                    focused_bounds.x,
                    focused_bounds.x + focused_bounds.width,
                    bounds.x,
                    bounds.x + bounds.width,
                );
                let cross = edge_dist(
                    focused_bounds.x,
                    focused_bounds.x + focused_bounds.width,
                    bounds.x,
                    bounds.x + bounds.width,
                );
                (primary, beam, cross)
            }
            FocusDirection::Left | FocusDirection::Right => {
                let primary = edge_dist(
                    focused_bounds.x,
                    focused_bounds.x + focused_bounds.width,
                    bounds.x,
                    bounds.x + bounds.width,
                );
                let beam = axis_overlap(
                    focused_bounds.y,
                    focused_bounds.y + focused_bounds.height,
                    bounds.y,
                    bounds.y + bounds.height,
                );
                let cross = edge_dist(
                    focused_bounds.y,
                    focused_bounds.y + focused_bounds.height,
                    bounds.y,
                    bounds.y + bounds.height,
                );
                (primary, beam, cross)
            }
        };

        let in_beam = beam_overlap > 0.0;

        // Cross-axis distance from the candidate's center to the previously
        // focused widget's center. Used as a tiebreaker so that reversing
        // direction returns to the original widget.
        let laid_out = spot.bounds.center();
        let history_dist = prev_center.map_or(f32::MAX, |(px, py)| match direction {
            FocusDirection::Up | FocusDirection::Down => (laid_out.x - px).abs(),
            FocusDirection::Left | FocusDirection::Right => (laid_out.y - py).abs(),
        });

        let is_better = match best {
            None => true,
            Some((_, best_in_beam, best_primary, best_beam, best_cross, best_hist, best_order)) => {
                if visits_rows && (primary_dist - best_primary).abs() > 0.5 {
                    primary_dist < best_primary
                } else if in_beam != best_in_beam {
                    // In-beam always wins over out-of-beam.
                    in_beam
                } else if in_beam {
                    // Both in beam.
                    if order != best_order {
                        // Explicit focus_order takes priority: lower wins.
                        order < best_order
                    } else if (primary_dist - best_primary).abs() > 0.5 {
                        // Same order: prefer closer primary edge distance.
                        primary_dist < best_primary
                    } else if prev_center.is_some() {
                        // Same distance with history: prefer candidate
                        // closer to where we came from.
                        history_dist < best_hist
                    } else {
                        // No history, no order: prefer more beam overlap.
                        beam_overlap > best_beam
                    }
                } else {
                    // Both out of beam: weighted edge distance.
                    (primary_dist + cross_dist * 3.0) < (best_primary + best_cross * 3.0)
                }
            }
        };

        if is_better {
            best = Some((
                idx,
                in_beam,
                primary_dist,
                beam_overlap,
                cross_dist,
                history_dist,
                order,
            ));
        }
    }

    if group.ranks_by_centre {
        return by_centre.map(|(idx, _)| idx);
    }

    best.map(|(idx, ..)| idx)
}

/// How far `to` is from `from` for a move `direction`, by
/// [`FocusGroup::ranks_by_centre`]; `None` when its centre is not at least
/// 8 pixels ahead.
fn centre_score(from: Rectangle, to: Rectangle, direction: FocusDirection) -> Option<f32> {
    let (here, there) = (from.center(), to.center());
    let (dx, dy) = (there.x - here.x, there.y - here.y);
    let (ahead, across, side) = match direction {
        FocusDirection::Up => (-dy, dx.abs(), from.width),
        FocusDirection::Down => (dy, dx.abs(), from.width),
        FocusDirection::Left => (-dx, dy.abs(), from.height),
        FocusDirection::Right => (dx, dy.abs(), from.height),
    };
    let off_line = if across > side { 1000.0 } else { 0.0 };

    (ahead > 8.0).then_some(ahead + across * 3.0 + off_line)
}

/// Whether two rectangles sit on the same row: one's vertical centre line
/// falls inside the other's extent.
///
/// This gates horizontal focus movement for groups that ask for it, which is
/// the default. Left/Right are how a user walks a row — a toolbar, a chip
/// strip, a shelf of cards — and at either end of one there is simply nothing
/// further along. Ranked purely by distance, though, the weighted out-of-beam
/// fallback always has *something* to offer, so the press reaches across the
/// page and focus appears to escape. Requiring a shared row lets a move cross
/// between neighbouring widgets of unequal height, and stop dead at the end of
/// the row.
///
/// A region that lays its controls out at differing heights on purpose opts
/// out with [`FocusGroup::horizontal_leaves_row`].
///
/// Centre-line containment rather than bare overlap: two stacked rows grazing
/// each other by a pixel are not the same row.
fn shares_band(a: Rectangle, b: Rectangle) -> bool {
    let a_center = a.y + a.height / 2.0;
    let b_center = b.y + b.height / 2.0;

    (a_center > b.y && a_center < b.y + b.height) || (b_center > a.y && b_center < a.y + a.height)
}

/// Edge-to-edge distance between two 1D intervals. Returns 0 if they overlap.
fn edge_dist(a_min: f32, a_max: f32, b_min: f32, b_max: f32) -> f32 {
    if a_max <= b_min {
        b_min - a_max
    } else if b_max <= a_min {
        a_min - b_max
    } else {
        0.0
    }
}

/// Overlap length between two 1D intervals. Returns 0 if they don't overlap.
fn axis_overlap(a_min: f32, a_max: f32, b_min: f32, b_max: f32) -> f32 {
    (a_max.min(b_max) - a_min.max(b_min)).max(0.0)
}

/// Returns `true` if `a` and `b` have the same position and size
/// (within a small tolerance to handle floating-point drift).
fn bounds_match(a: Rectangle, b: Rectangle) -> bool {
    const E: f32 = 1.0;
    (a.x - b.x).abs() < E
        && (a.y - b.y).abs() < E
        && (a.width - b.width).abs() < E
        && (a.height - b.height).abs() < E
}

/// Picks the widget at the edge the user is pressing *from*.
/// Pressing Up → user is below → start from the bottom-most widget.
/// Pressing Down → user is above → start from the top-most widget.
fn edge_widget(
    widgets: impl Iterator<Item = (usize, Rectangle)>,
    direction: FocusDirection,
) -> Option<usize> {
    let edge = |bounds: Rectangle| match direction {
        // Pressing Up → want bottom-most (max y)
        FocusDirection::Up => bounds.y + bounds.height,
        // Pressing Down → want top-most (min y → negate for max_by)
        FocusDirection::Down => -bounds.y,
        // Pressing Left → want right-most (max x)
        FocusDirection::Left => bounds.x + bounds.width,
        // Pressing Right → want left-most (min x → negate)
        FocusDirection::Right => -bounds.x,
    };

    widgets
        .max_by(|(_, a), (_, b)| {
            edge(*a)
                .partial_cmp(&edge(*b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(index, _)| index)
}

/// Every widget with its place in the layout, whatever is scrolled.
fn laid_out(scan: &SpatialScan) -> impl Iterator<Item = (usize, Rectangle)> + '_ {
    scan.widgets.iter().map(|spot| (spot.index, spot.bounds))
}

/// Wraps focus to the opposite edge when no candidate exists in the
/// requested direction. Pressing Up at the top → bottom-most widget,
/// pressing Down at the bottom → top-most widget, etc.
///
/// Returns `focused_idx` (no movement) when:
/// - The edge widget is the currently focused one (single-item list).
/// - All widgets share the same position on the movement axis (e.g.
///   Left/Right in a purely vertical list), since wrapping would jump
///   to an arbitrary widget.
fn wrap_widget(scan: &SpatialScan, focused_idx: usize, direction: FocusDirection) -> usize {
    // Check whether there are at least two distinct positions along the
    // movement axis. Without that, wrapping has nowhere meaningful to go.
    let has_distinct_positions = {
        let tolerance = 1.0_f32;
        let first = scan.widgets.first().map(|w| match direction {
            FocusDirection::Left | FocusDirection::Right => w.bounds.x,
            FocusDirection::Up | FocusDirection::Down => w.bounds.y,
        });
        first.is_some_and(|first_val| {
            scan.widgets.iter().any(|w| {
                let val = match direction {
                    FocusDirection::Left | FocusDirection::Right => w.bounds.x,
                    FocusDirection::Up | FocusDirection::Down => w.bounds.y,
                };
                (val - first_val).abs() > tolerance
            })
        })
    };

    if !has_distinct_positions {
        return focused_idx;
    }

    // Wrap direction is the opposite of movement: pressing Up wraps
    // to the bottom edge, so we reuse `edge_widget` with the same direction
    // (Up → bottom-most is exactly what `edge_widget` already returns).
    edge_widget(laid_out(scan), direction).unwrap_or(focused_idx)
}

#[cfg(test)]
mod tests {
    use super::{FocusDirection, FocusGroup, SpatialScan, Spot, find_directional_target};
    use crate::Rectangle;

    /// The default: Left/Right stay on their row.
    const ROW_LOCKED: FocusGroup = FocusGroup {
        horizontal_leaves_row: false,
        vertical_visits_rows: false,
        ranks_by_centre: false,
    };

    /// A panel that places its controls at differing heights on purpose.
    const FREE: FocusGroup = FocusGroup {
        horizontal_leaves_row: true,
        vertical_visits_rows: false,
        ranks_by_centre: false,
    };

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        Rectangle {
            x,
            y,
            width,
            height,
        }
    }

    /// A scan of `widgets` in tree order with `focused` holding focus, every
    /// widget in the same `group`.
    fn scan(widgets: &[Rectangle], focused: usize, group: FocusGroup) -> SpatialScan {
        grouped_scan(
            &widgets.iter().map(|&b| (b, group)).collect::<Vec<_>>(),
            focused,
        )
    }

    /// A scan where each widget carries its own group, as nesting produces.
    fn grouped_scan(widgets: &[(Rectangle, FocusGroup)], focused: usize) -> SpatialScan {
        SpatialScan {
            widgets: widgets
                .iter()
                .enumerate()
                .map(|(index, &(bounds, group))| Spot {
                    index,
                    bounds,
                    seen: bounds,
                    areas: Vec::new(),
                    id: None,
                    order: u32::MAX,
                    group,
                })
                .collect(),
            focused: Some((focused, widgets[focused].0)),
            total: widgets.len(),
            ..SpatialScan::default()
        }
    }

    fn go(widgets: &[Rectangle], focused: usize, direction: FocusDirection) -> Option<usize> {
        find_directional_target(&scan(widgets, focused, ROW_LOCKED), direction, false)
    }

    /// The top-left menu row: a 64px avatar beside 56px icon buttons, centres
    /// aligned. Unequal heights must not stop a move between them.
    #[test]
    fn a_horizontal_move_crosses_widgets_of_unequal_height() {
        let menu = [
            rect(64.0, 36.0, 64.0, 64.0),  // avatar
            rect(160.0, 40.0, 56.0, 56.0), // search
            rect(248.0, 40.0, 56.0, 56.0), // settings
        ];

        assert_eq!(go(&menu, 0, FocusDirection::Right), Some(1));
        assert_eq!(go(&menu, 1, FocusDirection::Right), Some(2));
        assert_eq!(go(&menu, 2, FocusDirection::Left), Some(1));
    }

    /// The regression, at Home's real geometry: the category chips are a
    /// centred row, with the menu above them and the shelf below. Walking off
    /// either end of the strip used to land in one of those, because the
    /// weighted fallback always has something to offer.
    #[test]
    fn a_horizontal_move_stops_at_the_end_of_its_row() {
        let home = [
            rect(64.0, 36.0, 64.0, 64.0),     // avatar
            rect(336.0, 40.0, 56.0, 56.0),    // power, last of the menu
            rect(364.0, 247.0, 120.0, 65.0),  // chip, first
            rect(508.0, 247.0, 120.0, 65.0),  // chip
            rect(796.0, 247.0, 120.0, 65.0),  // chip, last
            rect(736.0, 400.0, 300.0, 220.0), // a card on the shelf below
        ];

        // Off the left end: the menu sits up and to the left.
        assert_eq!(go(&home, 2, FocusDirection::Left), None);
        // Off the right end: the shelf sits down and to the right.
        assert_eq!(go(&home, 4, FocusDirection::Right), None);
        // Between them, the strip still walks.
        assert_eq!(go(&home, 2, FocusDirection::Right), Some(3));
        assert_eq!(go(&home, 4, FocusDirection::Left), Some(3));
    }

    /// Right at the end of a grid row does not fall into the next one.
    #[test]
    fn a_grid_row_does_not_spill_into_the_row_below() {
        let grid = [
            rect(64.0, 400.0, 300.0, 220.0),  // row 1
            rect(400.0, 400.0, 300.0, 220.0), // row 1, last
            rect(64.0, 660.0, 300.0, 220.0),  // row 2
            rect(400.0, 660.0, 300.0, 220.0), // row 2
            rect(736.0, 660.0, 300.0, 220.0), // row 2, further right than row 1 ends
        ];

        assert_eq!(go(&grid, 1, FocusDirection::Right), None);
        assert_eq!(go(&grid, 0, FocusDirection::Right), Some(1));
    }

    /// Rows that graze each other are still two rows.
    #[test]
    fn a_pixel_of_overlap_is_not_a_shared_row() {
        let rows = [
            rect(0.0, 0.0, 100.0, 100.0),
            rect(200.0, 99.0, 100.0, 100.0),
        ];

        assert_eq!(go(&rows, 0, FocusDirection::Right), None);
    }

    /// Vertical moves keep the out-of-beam fallback: a section below need not
    /// line up with what is above it.
    #[test]
    fn a_vertical_move_still_crosses_to_an_unaligned_widget() {
        let page = [
            rect(64.0, 36.0, 64.0, 64.0),     // avatar, top left
            rect(900.0, 400.0, 300.0, 220.0), // a card, far right and below
        ];

        assert_eq!(go(&page, 0, FocusDirection::Down), Some(1));
        assert_eq!(go(&page, 1, FocusDirection::Up), Some(0));
    }

    /// A details panel puts a tall action column beside shorter tiles and
    /// expects Left/Right to reach across them.
    #[test]
    fn a_group_can_let_a_horizontal_move_leave_its_row() {
        let panel = [
            rect(64.0, 100.0, 300.0, 400.0), // action column, tall
            rect(400.0, 560.0, 200.0, 90.0), // a tile, below and to the right
        ];

        let free = scan(&panel, 0, FREE);
        assert_eq!(
            find_directional_target(&free, FocusDirection::Right, false),
            Some(1)
        );

        // The same geometry stays put under the default.
        assert_eq!(go(&panel, 0, FocusDirection::Right), None);
    }

    /// A reply's Copy at the right end of its row, above a composer whose
    /// text box spans the first row and whose Send sits under Copy.
    const CHAT: [Rectangle; 3] = [
        Rectangle {
            x: 840.0,
            y: 500.0,
            width: 40.0,
            height: 40.0,
        }, // Copy
        Rectangle {
            x: 20.0,
            y: 600.0,
            width: 880.0,
            height: 40.0,
        }, // text box
        Rectangle {
            x: 850.0,
            y: 660.0,
            width: 40.0,
            height: 40.0,
        }, // Send
    ];

    const BY_CENTRE: FocusGroup = FocusGroup {
        ranks_by_centre: true,
        ..ROW_LOCKED
    };

    /// The text box is nearer by edges, but Send is in line with Copy: by
    /// centres it scores 190 against the text box's 2300.
    #[test]
    fn a_group_ranking_by_centre_prefers_what_is_in_line() {
        let down =
            |group| find_directional_target(&scan(&CHAT, 0, group), FocusDirection::Down, false);
        assert_eq!(down(ROW_LOCKED), Some(1), "edges rank the text box first");
        assert_eq!(down(BY_CENTRE), Some(2), "centres rank Send first");
        // Without Send, the only thing below is the text box, however far across.
        assert_eq!(
            find_directional_target(&scan(&CHAT[..2], 0, BY_CENTRE), FocusDirection::Down, false),
            Some(1)
        );
        // Up from either comes back to Copy.
        let up = |from| {
            find_directional_target(&scan(&CHAT, from, BY_CENTRE), FocusDirection::Up, false)
        };
        assert_eq!(up(2), Some(0), "Send is in line with Copy");
        assert_eq!(up(1), Some(0));
    }

    /// What is less than 8 pixels ahead is beside, not ahead.
    #[test]
    fn a_group_ranking_by_centre_skips_what_is_barely_ahead() {
        let row = [
            rect(0.0, 0.0, 100.0, 40.0),
            rect(0.0, 46.0, 100.0, 40.0),  // 46 below, ahead
            rect(120.0, 6.0, 100.0, 40.0), // 6 below, beside
        ];
        let down = find_directional_target(&scan(&row, 0, BY_CENTRE), FocusDirection::Down, false);
        assert_eq!(down, Some(1));
        let beside = [row[0], row[2]];
        let short =
            find_directional_target(&scan(&beside, 0, BY_CENTRE), FocusDirection::Down, false);
        assert_eq!(short, None);
    }

    /// Across counts three times: a step 100 ahead and 60 across (280) loses to one 200 ahead
    /// and 10 across (230), though it wins at any weight under 2.
    #[test]
    fn a_group_ranking_by_centre_weighs_across_three_times() {
        let page = [
            rect(0.0, 0.0, 200.0, 40.0),
            rect(140.0, 100.0, 40.0, 40.0), // 100 ahead, 60 across
            rect(90.0, 200.0, 40.0, 40.0),  // 200 ahead, 10 across
        ];
        assert_eq!(
            find_directional_target(&scan(&page, 0, BY_CENTRE), FocusDirection::Down, false),
            Some(2)
        );
    }

    /// Past the focused widget's width across, a candidate pays 1000: a long
    /// step straight down beats a short one far to the side.
    #[test]
    fn a_group_ranking_by_centre_penalises_what_is_far_across() {
        let page = [
            rect(0.0, 0.0, 40.0, 40.0),
            rect(60.0, 60.0, 40.0, 40.0), // 60 ahead, 60 across: 240 + 1000
            rect(0.0, 900.0, 40.0, 40.0), // 900 ahead, in line: 900
        ];
        assert_eq!(
            find_directional_target(&scan(&page, 0, BY_CENTRE), FocusDirection::Down, false),
            Some(2)
        );
    }

    /// The nesting Flutter relies on: a shelf keeps its own rules inside a
    /// panel that has looser ones, because the group a move *starts from*
    /// governs it.
    #[test]
    fn an_inner_group_overrides_the_panel_around_it() {
        let page = [
            (rect(64.0, 100.0, 300.0, 400.0), FREE), // panel control
            (rect(64.0, 560.0, 300.0, 200.0), ROW_LOCKED), // shelf card
            (rect(400.0, 560.0, 300.0, 200.0), ROW_LOCKED), // shelf card, last
            (rect(800.0, 900.0, 300.0, 200.0), FREE), // something further down
        ];

        // Along the shelf: ordinary in-row movement.
        assert_eq!(
            find_directional_target(&grouped_scan(&page, 1), FocusDirection::Right, false),
            Some(2)
        );
        // Off the end of the shelf: the shelf's own rule holds, even though the
        // panel around it would have allowed the jump.
        assert_eq!(
            find_directional_target(&grouped_scan(&page, 2), FocusDirection::Right, false),
            None
        );
        // From the panel control, the looser rule still applies.
        assert_eq!(
            find_directional_target(&grouped_scan(&page, 0), FocusDirection::Right, false),
            Some(2)
        );
    }

    /// A list showing 400 of itself below a header, beside a sidebar and above a message box.
    mod scrolled {
        use super::super::{LAST_FOCUSED, spatial_scan};
        use super::*;
        use crate::widget::operation::focusable::Focusable;
        use crate::widget::operation::scrollable::{AbsoluteOffset, RelativeOffset, Scrollable};
        use crate::widget::operation::{Operation, Outcome};
        use crate::{Vector, widget::Id};

        const HEADER: usize = 0;
        const SIDE: usize = 1;
        const SIDE_BELOW: usize = 2;
        const FIRST: usize = 3;
        /// The item on top once the list is scrolled `HALF_WAY`.
        const TOP: usize = FIRST + 5;
        const LAST: usize = FIRST + 10;
        const BOX: usize = LAST + 1;

        const HALF_WAY: f32 = 500.0;
        const END: f32 = 700.0;

        struct Plain(bool);

        impl Focusable for Plain {
            fn is_focused(&self) -> bool {
                self.0
            }
            fn focus(&mut self) {}
            fn unfocus(&mut self) {}
        }

        impl Scrollable for Plain {
            fn snap_to(&mut self, _: RelativeOffset<Option<f32>>) {}
            fn scroll_to(&mut self, _: AbsoluteOffset<Option<f32>>) {}
            fn scroll_by(&mut self, _: AbsoluteOffset, _: Rectangle, _: Rectangle) {}
        }

        fn walk(
            operation: &mut dyn Operation<SpatialScan>,
            scrolled: f32,
            focused: Option<usize>,
            group: FocusGroup,
        ) {
            let mut next = 0;
            let mut meet = |operation: &mut dyn Operation<SpatialScan>, at| {
                operation.focusable(None::<&Id>, at, &mut Plain(focused == Some(next)));
                next += 1;
            };
            meet(operation, rect(300.0, 0.0, 40.0, 40.0));
            meet(operation, rect(0.0, 100.0, 200.0, 40.0));
            meet(operation, rect(0.0, 600.0, 200.0, 40.0));
            operation.enter_focus_group(group);
            operation.scrollable(
                None,
                rect(300.0, 100.0, 400.0, 400.0),
                rect(300.0, 100.0, 400.0, 1100.0),
                Vector::new(0.0, scrolled),
                &mut Plain(false),
            );
            operation.traverse(&mut |operation| {
                for item in 0..11_u8 {
                    // Alternate sides, as a conversation does.
                    let x = if item % 2 == 0 { 300.0 } else { 600.0 };
                    meet(
                        operation,
                        rect(x, 100.0 + 100.0 * f32::from(item), 40.0, 40.0),
                    );
                }
            });
            operation.exit_focus_group();
            operation.traverse(&mut |operation| {
                meet(operation, rect(300.0, 520.0, 400.0, 60.0));
            });
        }

        fn go_in(
            group: FocusGroup,
            scrolled: f32,
            focused: Option<usize>,
            direction: FocusDirection,
        ) -> Option<usize> {
            LAST_FOCUSED.set(None);
            let mut operation = spatial_scan(direction, false);
            walk(&mut operation, scrolled, focused, group);
            let Outcome::Some(scan) = operation.finish() else {
                unreachable!()
            };
            find_directional_target(&scan, direction, false)
        }

        fn go(scrolled: f32, focused: usize, direction: FocusDirection) -> Option<usize> {
            go_in(ROW_LOCKED, scrolled, Some(focused), direction)
        }

        #[test]
        fn a_move_goes_by_what_is_on_screen() {
            // `TOP` is laid out beside `SIDE_BELOW` and seen beside `SIDE`.
            assert_eq!(go(HALF_WAY, TOP, FocusDirection::Left), Some(SIDE));
            assert_eq!(go(HALF_WAY, SIDE, FocusDirection::Right), Some(TOP));
        }

        #[test]
        fn a_list_is_left_at_its_ends_and_not_before() {
            assert_eq!(go(HALF_WAY, TOP, FocusDirection::Up), Some(TOP - 2));
            assert_eq!(go(HALF_WAY, TOP + 3, FocusDirection::Down), Some(LAST));
            assert_eq!(go(END, LAST, FocusDirection::Down), Some(BOX));
            assert_eq!(go(0.0, FIRST, FocusDirection::Up), Some(HEADER));
        }

        #[test]
        fn what_is_scrolled_out_of_a_list_is_not_reached_from_outside_it() {
            assert_eq!(go(HALF_WAY, HEADER, FocusDirection::Down), Some(TOP + 1));
            assert_eq!(go(HALF_WAY, BOX, FocusDirection::Up), Some(TOP + 3));
        }

        #[test]
        fn with_nothing_focused_a_move_starts_on_screen() {
            assert_eq!(
                go_in(ROW_LOCKED, HALF_WAY, None, FocusDirection::Up),
                Some(SIDE_BELOW)
            );
        }

        #[test]
        fn a_group_can_visit_every_row() {
            let go = |scrolled, focused, direction| {
                let rows = FocusGroup {
                    vertical_visits_rows: true,
                    ..ROW_LOCKED
                };
                go_in(rows, scrolled, Some(focused), direction)
            };
            assert_eq!(go(HALF_WAY, TOP, FocusDirection::Down), Some(TOP + 1));
            assert_eq!(go(HALF_WAY, TOP, FocusDirection::Up), Some(TOP - 1));
            assert_eq!(go(END, LAST, FocusDirection::Down), Some(BOX));
        }
    }

    mod generation {
        use crate::Rectangle;
        use crate::widget::Id;
        use crate::widget::operation::focusable::{
            Focusable, focus, focus_generation, focus_next, focus_previous, unfocus,
        };
        use crate::widget::operation::{Operation, Outcome};

        #[derive(Default)]
        struct Field(bool);

        impl Focusable for Field {
            fn is_focused(&self) -> bool {
                self.0
            }
            fn focus(&mut self) {
                self.0 = true;
            }
            fn unfocus(&mut self) {
                self.0 = false;
            }
        }

        /// Runs `operation` over `fields`, which have no ids except the last.
        fn run(fields: &mut [Field], operation: impl Operation<()> + 'static) {
            let mut operation: Box<dyn Operation<()>> = Box::new(operation);
            loop {
                let last = fields.len() - 1;
                operation.traverse(&mut |operation| {
                    for (index, field) in fields.iter_mut().enumerate() {
                        let id = (index == last).then(|| Id::new("last"));
                        operation.focusable(id.as_ref(), Rectangle::default(), field);
                    }
                });
                match operation.finish() {
                    Outcome::Chain(next) => operation = next,
                    _ => return,
                }
            }
        }

        #[test]
        fn tab_between_fields_without_ids_moves_the_generation() {
            let mut fields: Vec<Field> = (0..3).map(|_| Field::default()).collect();
            let mut seen = focus_generation();
            for (operation, focused) in [(0, 0), (0, 1), (0, 2), (1, 1)] {
                if operation == 0 {
                    run(&mut fields, focus_next());
                } else {
                    run(&mut fields, focus_previous());
                }
                assert!(fields[focused].0);
                assert_ne!(focus_generation(), seen, "focus moved to {focused}");
                seen = focus_generation();
            }
        }

        /// As a controller's stick does, after a click.
        #[test]
        fn a_move_in_a_direction_is_a_move() {
            use super::super::{LastAct, focus_directional_no_wrap, last_act, note_event};
            use crate::{Event, mouse};

            let mut fields: Vec<Field> = (0..2).map(|_| Field::default()).collect();
            note_event(&Event::Mouse(mouse::Event::ButtonPressed(
                mouse::Button::Left,
            )));
            assert_eq!(last_act(), LastAct::Pointer);
            run(&mut fields, focus(Id::new("last")));
            assert_eq!(last_act(), LastAct::Pointer, "an app's own focus is no act");
            run(
                &mut fields,
                focus_directional_no_wrap(super::FocusDirection::Down),
            );
            assert_eq!(last_act(), LastAct::Moved);
        }

        /// A controller's Confirm and Back send no event.
        #[test]
        fn a_focus_the_app_gives_after_a_move_in_a_direction_is_no_move() {
            use super::super::{LastAct, focus_directional_no_wrap, last_act, press_focused};

            let mut fields: Vec<Field> = (0..2).map(|_| Field::default()).collect();
            let down = || focus_directional_no_wrap(super::FocusDirection::Down);

            run(&mut fields, down());
            assert_eq!(last_act(), LastAct::Moved);
            run(&mut fields, press_focused());
            assert_eq!(last_act(), LastAct::Used, "Confirm");

            run(&mut fields, down());
            assert_eq!(last_act(), LastAct::Moved);
            run(&mut fields, unfocus());
            run(&mut fields, focus(Id::new("last")));
            assert_eq!(last_act(), LastAct::Used, "Back closed something");
        }

        /// As an app that moves the focus itself for a controller does.
        #[test]
        fn a_focus_marked_as_moved_is_a_move() {
            use super::super::{
                LastAct, last_act, mark_focus_gained, mark_focus_moved, press_focused,
            };

            let mut fields = [Field(true), Field(false)];
            run(&mut fields, press_focused());
            assert_eq!(last_act(), LastAct::Used);

            for step in ["the first", "the next"] {
                mark_focus_moved();
                assert_eq!(last_act(), LastAct::Moved, "{step}");
            }
            mark_focus_gained();
            assert_eq!(last_act(), LastAct::Used, "the app's own, after it");
        }

        #[test]
        fn a_button_is_held_until_its_own_release() {
            use super::super::{is_pointer_held, note_event, release_pointer};
            use crate::mouse::{Button, Event as Mouse};
            use crate::{Event, window};

            let press = |button| note_event(&Event::Mouse(Mouse::ButtonPressed(button)));
            let release = |button| note_event(&Event::Mouse(Mouse::ButtonReleased(button)));

            press(Button::Left);
            press(Button::Right);
            release(Button::Right);
            assert!(is_pointer_held());
            release(Button::Left);
            assert!(!is_pointer_held());

            press(Button::Left);
            release_pointer();
            assert!(!is_pointer_held(), "the system took the pointer");

            press(Button::Left);
            note_event(&Event::Window(window::Event::Unfocused));
            assert!(is_pointer_held(), "a drag outlives a window's focus");
            note_event(&Event::Mouse(Mouse::CursorEntered));
            assert!(!is_pointer_held(), "the release was lost");
        }

        #[test]
        fn refocusing_or_unfocusing_leaves_the_generation() {
            let mut fields: Vec<Field> = (0..2).map(|_| Field::default()).collect();
            run(&mut fields, focus(Id::new("last")));
            let seen = focus_generation();
            run(&mut fields, focus(Id::new("last")));
            run(&mut fields, unfocus());
            assert!(!fields[1].0);
            assert_eq!(focus_generation(), seen);
        }
    }
}
