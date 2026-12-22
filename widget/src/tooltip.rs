//! Tooltips display a hint of information over some element when hovered.
//!
//! By default, the tooltip is displayed immediately, however, this can be adjusted
//! with [`Tooltip::delay`]. It also shows at once, whatever the delay, when Tab, an arrow, a
//! controller's direction or a screen reader moves the focus to a widget inside it.
//!
//! Only the pointer's own move opens it, never a widget that slides or appears under a pointer
//! that stands still, nor a drag that passes over one. A press, a touch, Escape or a window that
//! loses the focus or is hidden puts it away until the pointer or the focus comes back. A focus
//! an app gives, for a shortcut or as a dialog closes, does not open it.
//!
//! # Example
//! ```no_run
//! # mod iced { pub mod widget { pub use iced_widget::*; } }
//! # pub type State = ();
//! # pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>;
//! use iced::widget::{container, tooltip};
//!
//! enum Message {
//!     // ...
//! }
//!
//! fn view(_state: &State) -> Element<'_, Message> {
//!     tooltip(
//!         "Hover me to display the tooltip!",
//!         container("This is the tooltip contents!")
//!             .padding(10)
//!             .style(container::rounded_box),
//!         tooltip::Position::Bottom,
//!     ).into()
//! }
//! ```
use crate::container;
use crate::core::keyboard;
use crate::core::layout::{self, Layout};
use crate::core::mouse;
use crate::core::overlay;
use crate::core::renderer;
use crate::core::text;
use crate::core::time::{Duration, Instant};
use crate::core::touch;
use crate::core::widget::operation::focusable::{LastAct, is_pointer_held, last_act};
use crate::core::widget::{self, Widget};
use crate::core::window;
use crate::core::{Element, Event, Length, Padding, Pixels, Point, Rectangle, Shell, Size, Vector};

/// An element to display a widget over another.
///
/// # Example
/// ```no_run
/// # mod iced { pub mod widget { pub use iced_widget::*; } }
/// # pub type State = ();
/// # pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>;
/// use iced::widget::{container, tooltip};
///
/// enum Message {
///     // ...
/// }
///
/// fn view(_state: &State) -> Element<'_, Message> {
///     tooltip(
///         "Hover me to display the tooltip!",
///         container("This is the tooltip contents!")
///             .padding(10)
///             .style(container::rounded_box),
///         tooltip::Position::Bottom,
///     ).into()
/// }
/// ```
pub struct Tooltip<'a, Message, Theme = crate::Theme, Renderer = crate::Renderer>
where
    Theme: container::Catalog,
    Renderer: text::Renderer,
{
    content: Element<'a, Message, Theme, Renderer>,
    tooltip: Element<'a, Message, Theme, Renderer>,
    position: Position,
    gap: f32,
    padding: f32,
    snap_within_viewport: bool,
    delay: Duration,
    class: Theme::Class<'a>,
}

impl<'a, Message, Theme, Renderer> Tooltip<'a, Message, Theme, Renderer>
where
    Theme: container::Catalog,
    Renderer: text::Renderer,
{
    /// The default padding of a [`Tooltip`] drawn by this renderer.
    const DEFAULT_PADDING: f32 = 5.0;

    /// Creates a new [`Tooltip`].
    ///
    /// [`Tooltip`]: struct.Tooltip.html
    pub fn new(
        content: impl Into<Element<'a, Message, Theme, Renderer>>,
        tooltip: impl Into<Element<'a, Message, Theme, Renderer>>,
        position: Position,
    ) -> Self {
        Tooltip {
            content: content.into(),
            tooltip: tooltip.into(),
            position,
            gap: 0.0,
            padding: Self::DEFAULT_PADDING,
            snap_within_viewport: true,
            delay: Duration::ZERO,
            class: Theme::default(),
        }
    }

    /// Sets the gap between the content and its [`Tooltip`].
    pub fn gap(mut self, gap: impl Into<Pixels>) -> Self {
        self.gap = gap.into().0;
        self
    }

    /// Sets the padding of the [`Tooltip`].
    pub fn padding(mut self, padding: impl Into<Pixels>) -> Self {
        self.padding = padding.into().0;
        self
    }

    /// Sets the delay before the [`Tooltip`] is shown.
    ///
    /// Set to [`Duration::ZERO`] to be shown immediately.
    pub fn delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// Sets whether the [`Tooltip`] is snapped within the viewport.
    pub fn snap_within_viewport(mut self, snap: bool) -> Self {
        self.snap_within_viewport = snap;
        self
    }

    /// Sets the style of the [`Tooltip`].
    #[must_use]
    pub fn style(mut self, style: impl Fn(&Theme) -> container::Style + 'a) -> Self
    where
        Theme::Class<'a>: From<container::StyleFn<'a, Theme>>,
    {
        self.class = (Box::new(style) as container::StyleFn<'a, Theme>).into();
        self
    }

    /// Sets the style class of the [`Tooltip`].
    #[cfg(feature = "advanced")]
    #[must_use]
    pub fn class(mut self, class: impl Into<Theme::Class<'a>>) -> Self {
        self.class = class.into();
        self
    }
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for Tooltip<'_, Message, Theme, Renderer>
where
    Theme: container::Catalog,
    Renderer: text::Renderer,
{
    fn children(&self) -> Vec<widget::Tree> {
        vec![
            widget::Tree::new(&self.content),
            widget::Tree::new(&self.tooltip),
        ]
    }

    fn diff(&self, tree: &mut widget::Tree) {
        tree.diff_children(&[self.content.as_widget(), self.tooltip.as_widget()]);
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State::default())
    }

    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State>()
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut widget::Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn update(
        &mut self,
        tree: &mut widget::Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let redraw = matches!(event, Event::Window(window::Event::RedrawRequested(_)));
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        let shown = state.shown_at(bounds).is_some();

        if let Some(wait) = state.point(event, cursor, bounds, self.delay) {
            shell.request_redraw_at(Instant::now() + wait);
        }

        // Escape or a phone's Back goes on to the app.
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            shell,
            viewport,
        );

        // Focus moves by key, by press or by an operation, which redraws.
        if matches!(
            event,
            Event::Keyboard(_)
                | Event::Mouse(mouse::Event::ButtonPressed(_) | mouse::Event::ButtonReleased(_))
                | Event::Touch(_)
        ) || redraw
        {
            let mut focus = FindFocus::default();
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                renderer,
                &mut focus,
            );
            tree.state.downcast_mut::<State>().follow(focus);
        }

        if shown
            != tree
                .state
                .downcast_ref::<State>()
                .shown_at(bounds)
                .is_some()
        {
            shell.invalidate_layout();

            if !redraw {
                shell.request_redraw();
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &widget::Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &widget::Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        inherited_style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            inherited_style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut widget::Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let state = tree.state.downcast_ref::<State>();

        let mut children = tree.children.iter_mut();

        let content = self.content.as_widget_mut().overlay(
            children.next().unwrap(),
            layout,
            renderer,
            viewport,
            translation,
        );

        let tooltip = if let Some(cursor_position) = state.shown_at(layout.bounds()) {
            Some(overlay::Element::new(Box::new(Overlay {
                position: layout.position() + translation,
                tooltip: &mut self.tooltip,
                tree: children.next().unwrap(),
                cursor_position,
                content_bounds: layout.bounds(),
                snap_within_viewport: self.snap_within_viewport,
                positioning: self.position,
                gap: self.gap,
                padding: self.padding,
                class: &self.class,
            })))
        } else {
            None
        };

        if content.is_some() || tooltip.is_some() {
            Some(
                overlay::Group::with_children(content.into_iter().chain(tooltip).collect())
                    .overlay(),
            )
        } else {
            None
        }
    }

    fn operate(
        &mut self,
        tree: &mut widget::Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                renderer,
                operation,
            );
        });
    }
}

impl<'a, Message, Theme, Renderer> From<Tooltip<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: container::Catalog + 'a,
    Renderer: text::Renderer + 'a,
{
    fn from(
        tooltip: Tooltip<'a, Message, Theme, Renderer>,
    ) -> Element<'a, Message, Theme, Renderer> {
        Element::new(tooltip)
    }
}

/// The position of the tooltip. Defaults to following the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Position {
    /// The tooltip will appear on the top of the widget.
    #[default]
    Top,
    /// The tooltip will appear on the bottom of the widget.
    Bottom,
    /// The tooltip will appear on the left of the widget.
    Left,
    /// The tooltip will appear on the right of the widget.
    Right,
    /// The tooltip will appear below and to the right of the cursor, offset by
    /// the `gap`, and stay at the position where the hover started.
    FollowCursor,
}

impl Position {
    fn opposite(self) -> Option<Self> {
        match self {
            Position::Top => Some(Position::Bottom),
            Position::Bottom => Some(Position::Top),
            Position::Left => Some(Position::Right),
            Position::Right => Some(Position::Left),
            Position::FollowCursor => None,
        }
    }
}

/// How far `bounds`, placed at `position`, sticks out of `viewport` on that side.
fn overflow(position: Position, bounds: Rectangle, viewport: Rectangle) -> f32 {
    match position {
        Position::Top => viewport.y - bounds.y,
        Position::Bottom => bounds.y + bounds.height - (viewport.y + viewport.height),
        Position::Left => viewport.x - bounds.x,
        Position::Right => bounds.x + bounds.width - (viewport.x + viewport.width),
        Position::FollowCursor => 0.0,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct State {
    hover: Hover,
    /// Where the pointer last moved to, in the window.
    pointer: Option<Point>,
    /// The pointer entered the window, and has yet to say where.
    entered: bool,
    /// What the content's focus was last.
    focus: FindFocus,
    /// The focus shows the tooltip.
    focused: bool,
}

impl State {
    /// Where the tooltip follows the cursor from, while it shows. A focus shows it from the
    /// middle of the content.
    fn shown_at(&self, bounds: Rectangle) -> Option<Point> {
        match self.hover {
            Hover::Open { cursor_position } => Some(cursor_position),
            _ if self.focused => Some(bounds.center()),
            _ => None,
        }
    }

    /// Follows the pointer, and what puts the tooltip away. Returns how long until a hover that
    /// waits shows it.
    fn point(
        &mut self,
        event: &Event,
        cursor: mouse::Cursor,
        bounds: Rectangle,
        delay: Duration,
    ) -> Option<Duration> {
        let over = cursor.position_over(bounds);
        // A scrolled content's own place for the pointer, or the window's when it is out of reach.
        let at = |window: Option<Point>| cursor.land().position().or(window);
        let mut moved = false;

        match event {
            // The window may have come up under the pointer: the position that follows is no move.
            Event::Mouse(mouse::Event::CursorEntered) => self.entered = true,
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                moved = !std::mem::take(&mut self.entered) && self.pointer != Some(*position);
                self.pointer = Some(*position);
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Enter | keyboard::key::Named::Space),
                ..
            }) => self.focused = false,
            Event::Mouse(mouse::Event::ButtonPressed(_))
            | Event::Touch(touch::Event::FingerPressed { .. })
            | Event::Window(window::Event::Unfocused | window::Event::Occluded(true))
            | Event::Keyboard(keyboard::Event::KeyPressed {
                key:
                    keyboard::Key::Named(
                        keyboard::key::Named::Escape | keyboard::key::Named::BrowserBack,
                    ),
                ..
            }) => {
                self.focused = false;

                if over.is_some() || self.hover != Hover::Idle {
                    self.hover = Hover::Away;
                }

                return None;
            }
            _ => {}
        }

        if !matches!(
            event,
            Event::Mouse(_) | Event::Window(window::Event::RedrawRequested(_))
        ) {
            return None;
        }

        match (self.hover, over) {
            // A drag passes over what it crosses.
            (Hover::Idle, Some(cursor_position)) if moved && !is_pointer_held() => {
                self.hover = if delay == Duration::ZERO {
                    Hover::Open { cursor_position }
                } else {
                    Hover::Waiting {
                        since: Instant::now(),
                    }
                };

                Some(delay)
            }
            (Hover::Waiting { since }, Some(cursor_position)) => {
                let wait = delay.saturating_sub(since.elapsed());

                if wait == Duration::ZERO {
                    self.hover = Hover::Open { cursor_position };
                    return None;
                }

                Some(wait)
            }
            (Hover::Waiting { .. } | Hover::Open { .. }, None) => {
                self.hover = Hover::Idle;
                None
            }
            // Only the pointer leaves: the content sliding off or getting covered is no leave.
            (Hover::Away, None)
                if matches!(event, Event::Mouse(mouse::Event::CursorLeft))
                    || (moved && at(self.pointer).is_some_and(|at| !bounds.contains(at))) =>
            {
                self.hover = Hover::Idle;
                None
            }
            _ => None,
        }
    }

    /// Follows the focus. A new one opens the tooltip if the person moved it there one step at a
    /// time, or with a screen reader. One the app gives, for a shortcut or as a panel closes,
    /// does not.
    fn follow(&mut self, focus: FindFocus) {
        if focus.held && !self.focus.held {
            self.focused = match last_act() {
                LastAct::Moved => focus.visible,
                LastAct::Reader => true,
                LastAct::Used | LastAct::Pointer | LastAct::Other => false,
            };
        } else if !focus.held || (self.focus.visible && !focus.visible) {
            self.focused = false;
        }

        self.focus = focus;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Hover {
    #[default]
    Idle,
    /// The pointer moved onto the content, and the delay runs.
    Waiting {
        since: Instant,
    },
    Open {
        cursor_position: Point,
    },
    /// Put away until the pointer leaves the content and comes back.
    Away,
}

/// Finds whether any focusable it visits holds the focus, and whether that focus shows.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct FindFocus {
    held: bool,
    visible: bool,
}

impl widget::Operation for FindFocus {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn widget::Operation)) {
        operate(self);
    }

    fn focusable(
        &mut self,
        _id: Option<&widget::Id>,
        _bounds: Rectangle,
        state: &mut dyn widget::operation::Focusable,
    ) {
        self.held |= state.is_focused();
        self.visible |= state.is_focus_visible();
    }
}

struct Overlay<'a, 'b, Message, Theme, Renderer>
where
    Theme: container::Catalog,
    Renderer: text::Renderer,
{
    position: Point,
    tooltip: &'b mut Element<'a, Message, Theme, Renderer>,
    tree: &'b mut widget::Tree,
    cursor_position: Point,
    content_bounds: Rectangle,
    snap_within_viewport: bool,
    positioning: Position,
    gap: f32,
    padding: f32,
    class: &'b Theme::Class<'a>,
}

impl<Message, Theme, Renderer> overlay::Overlay<Message, Theme, Renderer>
    for Overlay<'_, '_, Message, Theme, Renderer>
where
    Theme: container::Catalog,
    Renderer: text::Renderer,
{
    fn layout(&mut self, renderer: &Renderer, bounds: Size) -> layout::Node {
        let viewport = Rectangle::with_size(bounds);

        let tooltip_layout = self.tooltip.as_widget_mut().layout(
            self.tree,
            renderer,
            &layout::Limits::new(
                Size::ZERO,
                if self.snap_within_viewport {
                    viewport.size()
                } else {
                    Size::INFINITE
                },
            )
            .shrink(Padding::new(self.padding)),
        );

        let text_bounds = tooltip_layout.bounds();
        let x_center = self.position.x + (self.content_bounds.width - text_bounds.width) / 2.0;
        let y_center = self.position.y + (self.content_bounds.height - text_bounds.height) / 2.0;

        let bounds_at = |positioning: Position| {
            let offset = match positioning {
                Position::Top => Vector::new(
                    x_center,
                    self.position.y - text_bounds.height - self.gap - self.padding,
                ),
                Position::Bottom => Vector::new(
                    x_center,
                    self.position.y + self.content_bounds.height + self.gap + self.padding,
                ),
                Position::Left => Vector::new(
                    self.position.x - text_bounds.width - self.gap - self.padding,
                    y_center,
                ),
                Position::Right => Vector::new(
                    self.position.x + self.content_bounds.width + self.gap + self.padding,
                    y_center,
                ),
                Position::FollowCursor => {
                    let translation = self.position - self.content_bounds.position();

                    Vector::new(
                        self.cursor_position.x + self.gap,
                        self.cursor_position.y + self.gap,
                    ) + translation
                }
            };

            Rectangle {
                x: offset.x - self.padding,
                y: offset.y - self.padding,
                width: text_bounds.width + self.padding * 2.0,
                height: text_bounds.height + self.padding * 2.0,
            }
        };

        let mut tooltip_bounds = bounds_at(self.positioning);

        // A tooltip with no room on its side goes to the opposite side when that one has more
        // room, so snapping does not push it over its own widget.
        if self.snap_within_viewport
            && let Some(opposite) = self.positioning.opposite()
        {
            let outside = overflow(self.positioning, tooltip_bounds, viewport);

            if outside > 0.0 {
                let flipped = bounds_at(opposite);

                if overflow(opposite, flipped, viewport) < outside {
                    tooltip_bounds = flipped;
                }
            }
        }

        if self.snap_within_viewport {
            if tooltip_bounds.x < viewport.x {
                tooltip_bounds.x = viewport.x;
            } else if viewport.x + viewport.width < tooltip_bounds.x + tooltip_bounds.width {
                tooltip_bounds.x = viewport.x + viewport.width - tooltip_bounds.width;
            }

            if tooltip_bounds.y < viewport.y {
                tooltip_bounds.y = viewport.y;
            } else if viewport.y + viewport.height < tooltip_bounds.y + tooltip_bounds.height {
                tooltip_bounds.y = viewport.y + viewport.height - tooltip_bounds.height;
            }
        }

        layout::Node::with_children(
            tooltip_bounds.size(),
            vec![tooltip_layout.translate(Vector::new(self.padding, self.padding))],
        )
        .translate(Vector::new(tooltip_bounds.x, tooltip_bounds.y))
    }

    /// Lets operations read what the tooltip shows while it is open: its text
    /// and named containers only. Nothing in it joins focus or scrolling, since
    /// it disappears as soon as the pointer leaves.
    fn operate(
        &mut self,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.tooltip.as_widget_mut().operate(
            self.tree,
            layout.children().next().unwrap(),
            renderer,
            &mut ReadOnly(operation),
        );
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        inherited_style: &renderer::Style,
        layout: Layout<'_>,
        cursor_position: mouse::Cursor,
    ) {
        let style = theme.style(self.class);

        container::draw_background(renderer, &style, layout.bounds());

        let defaults = renderer::Style {
            text_color: style.text_color.unwrap_or(inherited_style.text_color),
        };

        self.tooltip.as_widget().draw(
            self.tree,
            renderer,
            theme,
            &defaults,
            layout.children().next().unwrap(),
            cursor_position,
            &Rectangle::with_size(Size::INFINITE),
        );
    }
}

/// Passes on only what a reader of the screen needs: text, named containers,
/// and the walk into children.
struct ReadOnly<'a>(&'a mut dyn widget::Operation);

impl widget::Operation for ReadOnly<'_> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn widget::Operation)) {
        self.0
            .traverse(&mut |operation| operate(&mut ReadOnly(operation)));
    }

    fn container(&mut self, id: Option<&widget::Id>, bounds: Rectangle) {
        self.0.container(id, bounds);
    }

    fn text(&mut self, id: Option<&widget::Id>, bounds: Rectangle, text: &str) {
        self.0.text(id, bounds, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::core::keyboard::key;
    use crate::core::widget::operation::focusable::{note_event, note_reader};
    use crate::{Button, Space, Theme};

    type TestTooltip<'a> = Tooltip<'a, (), Theme, ()>;

    fn tooltip(delay: Duration) -> TestTooltip<'static> {
        Tooltip::new(
            Button::new(Space::new().width(40).height(20)).on_press(()),
            Space::new().width(30).height(10),
            Position::Bottom,
        )
        .delay(delay)
    }

    struct Setup {
        tooltip: TestTooltip<'static>,
        tree: widget::Tree,
        node: layout::Node,
    }

    impl Setup {
        fn new(delay: Duration) -> Self {
            Self::with(tooltip(delay))
        }

        fn with(mut tooltip: TestTooltip<'static>) -> Self {
            let mut tree = widget::Tree::new(&tooltip as &dyn Widget<(), Theme, ()>);
            let node = tooltip.layout(
                &mut tree,
                &(),
                &layout::Limits::new(Size::ZERO, Size::new(200.0, 100.0)),
            );

            let mut setup = Self {
                tooltip,
                tree,
                node,
            };
            // A window draws once before anyone acts on it.
            setup.redraw();
            setup
        }

        /// Sends `event` as the runtime does, and returns the redraw it asks for.
        fn send(&mut self, event: Event, cursor: mouse::Cursor) -> window::RedrawRequest {
            note_event(&event);

            let mut messages = Vec::new();
            let mut shell = Shell::new(&mut messages);

            self.tooltip.update(
                &mut self.tree,
                &event,
                Layout::new(&self.node),
                cursor,
                &(),
                &mut shell,
                &Rectangle::with_size(Size::new(200.0, 100.0)),
            );

            shell.redraw_request()
        }

        fn redraw(&mut self) {
            let _ = self.redraw_with(mouse::Cursor::Unavailable);
        }

        /// A frame with the pointer standing at `cursor`.
        fn redraw_with(&mut self, cursor: mouse::Cursor) -> window::RedrawRequest {
            self.send(
                Event::Window(window::Event::RedrawRequested(Instant::now())),
                cursor,
            )
        }

        fn move_to(&mut self, x: f32, y: f32) {
            let position = Point::new(x, y);
            let _ = self.send(
                Event::Mouse(mouse::Event::CursorMoved { position }),
                mouse::Cursor::Available(position),
            );
        }

        /// Puts the button at `x`, as a slide or a scroll does.
        fn slide_to(&mut self, x: f32) {
            self.node = std::mem::take(&mut self.node).move_to(Point::new(x, 0.0));
        }

        /// Focuses or unfocuses the button, as a keyboard's focus operation does, then redraws
        /// as the runtime does after one.
        fn focus(&mut self, focused: bool) {
            struct Focus(bool);

            impl widget::Operation for Focus {
                fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn widget::Operation)) {
                    operate(self);
                }

                fn focusable(
                    &mut self,
                    _id: Option<&widget::Id>,
                    _bounds: Rectangle,
                    state: &mut dyn widget::operation::Focusable,
                ) {
                    if self.0 {
                        state.focus();
                    } else {
                        state.unfocus();
                    }
                }
            }

            self.tooltip.operate(
                &mut self.tree,
                Layout::new(&self.node),
                &(),
                &mut Focus(focused),
            );
            self.redraw();
        }

        /// Moves the focus to the button by Tab.
        fn tab(&mut self) {
            self.key(key::Named::Tab);
            self.focus(true);
        }

        fn escape(&mut self) {
            self.key(key::Named::Escape);
        }

        fn key(&mut self, named: key::Named) {
            self.combination(keyboard::Key::Named(named), keyboard::Modifiers::empty());
        }

        fn combination(&mut self, key: keyboard::Key, modifiers: keyboard::Modifiers) {
            let _ = self.send(
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: key.clone(),
                    modified_key: key,
                    physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
                    location: keyboard::Location::Standard,
                    modifiers,
                    text: None,
                    repeat: false,
                }),
                mouse::Cursor::Unavailable,
            );
        }

        fn shown(&mut self) -> bool {
            self.tooltip
                .overlay(
                    &mut self.tree,
                    Layout::new(&self.node),
                    &(),
                    &Rectangle::with_size(Size::new(200.0, 100.0)),
                    Vector::ZERO,
                )
                .is_some()
        }
    }

    #[test]
    fn focus_shows_the_tooltip_at_once_and_losing_it_hides_it() {
        let mut setup = Setup::new(Duration::from_secs(1));
        setup.redraw();
        assert!(!setup.shown());

        setup.tab();
        assert!(setup.shown(), "a focus shows it without the hover delay");

        setup.focus(false);
        assert!(!setup.shown(), "the focus moved on");
    }

    #[test]
    fn escape_hides_the_tooltip_until_the_focus_comes_back() {
        let mut setup = Setup::new(Duration::ZERO);
        setup.tab();
        assert!(setup.shown());

        setup.escape();
        assert!(!setup.shown(), "Escape puts it away");
        setup.redraw();
        assert!(!setup.shown(), "and it stays away while the focus stays");

        setup.focus(false);
        setup.key(key::Named::Tab);
        setup.focus(true);
        assert!(setup.shown(), "a new focus shows it again");
    }

    #[test]
    fn escape_hides_a_hover_tooltip_until_the_pointer_comes_back() {
        let mut setup = Setup::new(Duration::ZERO);

        setup.move_to(10.0, 10.0);
        assert!(setup.shown());

        setup.escape();
        setup.move_to(12.0, 10.0);
        assert!(!setup.shown(), "moving inside does not bring it back");

        setup.move_to(150.0, 80.0);
        setup.move_to(10.0, 10.0);
        assert!(setup.shown(), "coming back does");
    }

    /// A button that tells a focus by a press from one by a key.
    struct TellsThemApart;

    #[derive(Default)]
    struct Focus {
        held: bool,
        by_key: bool,
    }

    impl widget::operation::Focusable for Focus {
        fn is_focused(&self) -> bool {
            self.held
        }

        fn is_focus_visible(&self) -> bool {
            self.held && self.by_key
        }

        fn focus(&mut self) {
            *self = Self {
                held: true,
                by_key: true,
            };
        }

        fn unfocus(&mut self) {
            *self = Self::default();
        }
    }

    impl Widget<(), Theme, ()> for TellsThemApart {
        fn state(&self) -> widget::tree::State {
            widget::tree::State::new(Focus::default())
        }

        fn size(&self) -> Size<Length> {
            Size::new(Length::Shrink, Length::Shrink)
        }

        fn layout(
            &mut self,
            _tree: &mut widget::Tree,
            _renderer: &(),
            _limits: &layout::Limits,
        ) -> layout::Node {
            layout::Node::new(Size::new(40.0, 20.0))
        }

        fn update(
            &mut self,
            tree: &mut widget::Tree,
            event: &Event,
            _layout: Layout<'_>,
            _cursor: mouse::Cursor,
            _renderer: &(),
            _shell: &mut Shell<'_, ()>,
            _viewport: &Rectangle,
        ) {
            if matches!(
                event,
                Event::Mouse(mouse::Event::ButtonPressed(_))
                    | Event::Touch(touch::Event::FingerPressed { .. })
            ) {
                *tree.state.downcast_mut::<Focus>() = Focus {
                    held: true,
                    by_key: false,
                };
            }
        }

        fn operate(
            &mut self,
            tree: &mut widget::Tree,
            layout: Layout<'_>,
            _renderer: &(),
            operation: &mut dyn widget::Operation,
        ) {
            operation.focusable(None, layout.bounds(), tree.state.downcast_mut::<Focus>());
        }

        fn draw(
            &self,
            _tree: &widget::Tree,
            _renderer: &mut (),
            _theme: &Theme,
            _style: &renderer::Style,
            _layout: Layout<'_>,
            _cursor: mouse::Cursor,
            _viewport: &Rectangle,
        ) {
        }
    }

    #[test]
    fn a_focus_by_a_press_shows_no_tooltip_and_one_by_a_key_does() {
        let position = Point::new(10.0, 10.0);
        let finger = Event::Touch(touch::Event::FingerPressed {
            id: touch::Finger(0),
            position,
        });
        let click = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));

        for press in [finger, click] {
            let mut setup = Setup::with(Tooltip::new(
                Element::new(TellsThemApart),
                Space::new().width(30).height(10),
                Position::Bottom,
            ));
            // The pointer is not reported over it, so only the focus can show the tooltip.
            let _ = setup.send(press, mouse::Cursor::Unavailable);
            setup.redraw();
            assert!(!setup.shown(), "a press focused it");

            setup.focus(false);
            setup.tab();
            assert!(setup.shown(), "a key focused it");
        }
    }

    /// What a dialog's close does to the button that opened it, which kept the focus beneath.
    #[test]
    fn a_dialog_that_closes_brings_no_tooltip_back() {
        let tells = || {
            Setup::with(Tooltip::new(
                Element::new(TellsThemApart),
                Space::new().width(30).height(10),
                Position::Bottom,
            ))
        };

        // Opened by a press; keys used inside the dialog make the focus beneath show.
        let mut setup = tells();
        let _ = setup.send(
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            mouse::Cursor::Unavailable,
        );
        setup.tree.children[0].state.downcast_mut::<Focus>().by_key = true;
        setup.redraw();
        assert!(!setup.shown(), "after a press");

        // Opened by a key.
        for opens in [key::Named::Enter, key::Named::Space] {
            let mut setup = tells();
            setup.key(key::Named::Tab);
            setup.focus(true);
            assert!(setup.shown());
            setup.key(opens);
            assert!(!setup.shown(), "using the button puts it away");
            setup.redraw();
            assert!(!setup.shown(), "after the keyboard opened and closed it");

            setup.key(key::Named::Tab);
            assert!(!setup.shown(), "not while Tab leaves it");
            setup.focus(false);
            setup.focus(true);
            assert!(setup.shown(), "a new move shows it");
        }
    }

    /// The same where the focus left the button, and is given back as the page returns.
    #[test]
    fn a_focus_given_back_shows_no_tooltip() {
        let mut setup = Setup::new(Duration::ZERO);
        setup.tab();
        setup.key(key::Named::Enter);
        setup.focus(false);
        setup.escape();
        setup.focus(true);
        assert!(!setup.shown());

        setup.move_to(10.0, 10.0);
        assert!(setup.shown(), "hover still shows it");
    }

    const OVER: mouse::Cursor = mouse::Cursor::Available(Point::new(10.0, 10.0));

    /// The button slides, or the window resizes, and the pointer has not moved.
    #[test]
    fn a_button_that_moves_under_a_still_pointer_shows_no_tooltip() {
        for delay in [Duration::ZERO, Duration::from_millis(1)] {
            let mut setup = Setup::new(delay);
            setup.slide_to(100.0);
            setup.move_to(10.0, 10.0);
            setup.slide_to(0.0);

            for _ in 0..3 {
                let _ = setup.redraw_with(OVER);
                std::thread::sleep(delay);
            }
            assert!(!setup.shown());

            // A platform may report again where the pointer stands.
            setup.move_to(10.0, 10.0);
            let _ = setup.send(
                Event::Mouse(mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 },
                }),
                OVER,
            );
            std::thread::sleep(delay);
            let _ = setup.redraw_with(OVER);
            assert!(!setup.shown(), "nor a report of the same place");

            setup.move_to(12.0, 10.0);
            std::thread::sleep(delay);
            let _ = setup.redraw_with(OVER);
            assert!(setup.shown(), "the pointer moving on it does show it");
        }
    }

    #[test]
    fn a_window_that_comes_up_under_the_pointer_shows_no_tooltip() {
        let mut setup = Setup::new(Duration::ZERO);
        let _ = setup.send(Event::Mouse(mouse::Event::CursorEntered), OVER);
        setup.move_to(10.0, 10.0);
        assert!(!setup.shown());

        setup.move_to(11.0, 10.0);
        assert!(setup.shown());
    }

    #[test]
    fn a_tooltip_closes_as_its_button_moves_off_or_is_covered() {
        for cursor in [
            OVER,
            mouse::Cursor::Unavailable,
            mouse::Cursor::Levitating(Point::new(10.0, 10.0)),
        ] {
            let mut setup = Setup::new(Duration::ZERO);
            setup.move_to(10.0, 10.0);
            assert!(setup.shown());

            if cursor == OVER {
                setup.slide_to(100.0);
            }
            let _ = setup.redraw_with(cursor);
            assert!(!setup.shown(), "with no pointer event");

            setup.slide_to(0.0);
            let _ = setup.redraw_with(OVER);
            assert!(!setup.shown(), "nor does it open as the button comes back");
        }
    }

    /// What Enter on another button does, as in a panel that closes, also where an overlay took
    /// the key.
    #[test]
    fn a_focus_given_back_by_another_button_shows_no_tooltip() {
        for captured in [false, true] {
            let mut setup = Setup::new(Duration::ZERO);
            setup.tab();
            setup.key(key::Named::Enter);
            setup.key(key::Named::Tab);
            setup.focus(false);

            if captured {
                note_event(&Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(key::Named::Enter),
                    modified_key: keyboard::Key::Named(key::Named::Enter),
                    physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
                    location: keyboard::Location::Standard,
                    modifiers: keyboard::Modifiers::empty(),
                    text: None,
                    repeat: false,
                }));
            } else {
                setup.key(key::Named::Enter);
            }

            setup.focus(true);
            assert!(!setup.shown());
        }
    }

    #[test]
    fn a_focus_given_back_after_a_press_shows_no_tooltip() {
        for back in [None, Some(key::Named::Escape)] {
            let mut setup = Setup::new(Duration::ZERO);
            setup.key(key::Named::Tab);
            let _ = setup.send(
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                mouse::Cursor::Unavailable,
            );

            if let Some(key) = back {
                setup.key(key);
            }

            setup.focus(true);
            assert!(!setup.shown());
        }
    }

    /// A shortcut closes a panel, which gives the focus back, or moves the focus itself.
    #[test]
    fn a_focus_moved_by_a_shortcut_shows_no_tooltip() {
        use keyboard::{Key, Modifiers};

        for (key, modifiers) in [
            (Key::Character("b".into()), Modifiers::CTRL),
            (Key::Character("1".into()), Modifiers::CTRL),
            (Key::Named(key::Named::F6), Modifiers::empty()),
            (Key::Named(key::Named::Tab), Modifiers::CTRL),
            (Key::Named(key::Named::ArrowLeft), Modifiers::ALT),
            (Key::Named(key::Named::Home), Modifiers::empty()),
        ] {
            let mut setup = Setup::new(Duration::ZERO);
            setup.tab();
            setup.focus(false);
            setup.combination(key.clone(), modifiers);
            setup.focus(true);
            assert!(!setup.shown(), "{modifiers:?} {key:?}");

            setup.focus(false);
            setup.combination(Key::Named(key::Named::Tab), Modifiers::SHIFT);
            setup.focus(true);
            assert!(setup.shown(), "Shift and Tab");
        }
    }

    #[test]
    fn dragging_over_a_button_shows_no_tooltip() {
        let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));

        for end in [
            mouse::Event::ButtonReleased(mouse::Button::Left),
            // A system drag took the release.
            mouse::Event::CursorEntered,
        ] {
            let mut setup = Setup::new(Duration::ZERO);
            setup.move_to(150.0, 80.0);
            let _ = setup.send(
                press.clone(),
                mouse::Cursor::Available(Point::new(150.0, 80.0)),
            );
            // Another button's click leaves this one held.
            for event in [
                mouse::Event::ButtonPressed(mouse::Button::Right),
                mouse::Event::ButtonReleased(mouse::Button::Right),
            ] {
                let _ = setup.send(
                    Event::Mouse(event),
                    mouse::Cursor::Available(Point::new(150.0, 80.0)),
                );
            }
            setup.move_to(10.0, 10.0);
            setup.move_to(12.0, 10.0);
            let _ = setup.redraw_with(OVER);
            assert!(!setup.shown());

            let _ = setup.send(Event::Mouse(end), OVER);
            assert!(!setup.shown());
            setup.move_to(14.0, 10.0);
            setup.move_to(16.0, 10.0);
            assert!(
                setup.shown(),
                "the next move, with nothing held, does show it"
            );
        }
    }

    #[test]
    fn a_focus_moved_by_key_or_by_a_screen_reader_shows_the_tooltip() {
        for key in [key::Named::Tab, key::Named::ArrowDown] {
            let mut setup = Setup::new(Duration::ZERO);
            setup.key(key::Named::Enter);
            setup.key(key);
            setup.focus(true);
            assert!(setup.shown(), "{key:?}");
        }

        // A screen reader's own click is a press.
        let mut setup = Setup::new(Duration::ZERO);
        let _ = setup.send(
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            mouse::Cursor::Unavailable,
        );
        note_reader();
        setup.focus(true);
        setup.redraw();
        assert!(setup.shown(), "a screen reader");
    }

    /// As an app focuses the first button of a page it opens.
    #[test]
    fn a_button_that_comes_up_focused_shows_no_tooltip() {
        let mut setup = Setup::new(Duration::ZERO);
        setup.tree = widget::Tree::new(&setup.tooltip as &dyn Widget<(), Theme, ()>);
        setup.focus(true);
        setup.redraw();
        assert!(!setup.shown());
    }

    #[test]
    fn a_press_puts_the_tooltip_away_until_the_pointer_comes_back() {
        for button in [mouse::Button::Left, mouse::Button::Right] {
            let mut setup = Setup::new(Duration::ZERO);
            setup.move_to(10.0, 10.0);
            assert!(setup.shown());

            for event in [
                mouse::Event::ButtonPressed(button),
                mouse::Event::ButtonReleased(button),
            ] {
                let _ = setup.send(Event::Mouse(event), OVER);
                assert!(!setup.shown());
            }

            setup.move_to(12.0, 10.0);
            let _ = setup.redraw_with(OVER);
            assert!(!setup.shown(), "nor while the pointer stays on it");

            setup.move_to(150.0, 80.0);
            setup.move_to(10.0, 10.0);
            assert!(setup.shown(), "coming back shows it");
        }

        // In a scrolled view the window's position may fall in the bounds of a button elsewhere.
        let mut setup = Setup::new(Duration::ZERO);
        setup.move_to(10.0, 10.0);
        let _ = setup.send(
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            OVER,
        );
        let _ = setup.send(
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            OVER,
        );
        let _ = setup.send(
            Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(11.0, 10.0),
            }),
            mouse::Cursor::Available(Point::new(150.0, 80.0)),
        );
        setup.move_to(10.0, 10.0);
        assert!(setup.shown(), "it left as the scrolled view sees it");

        let mut setup = Setup::new(Duration::ZERO);
        setup.key(key::Named::Tab);
        setup.focus(true);
        assert!(setup.shown());
        let _ = setup.send(
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            OVER,
        );
        assert!(!setup.shown(), "one a focus opened goes too");
    }

    #[test]
    fn a_window_that_loses_the_focus_or_is_hidden_shows_no_tooltip() {
        for event in [window::Event::Unfocused, window::Event::Occluded(true)] {
            let mut hovered = Setup::new(Duration::ZERO);
            hovered.move_to(10.0, 10.0);
            let mut focused = Setup::new(Duration::ZERO);
            focused.tab();

            for (mut setup, cursor) in [(hovered, OVER), (focused, mouse::Cursor::Unavailable)] {
                assert!(setup.shown());
                let redraw = setup.send(Event::Window(event.clone()), cursor);
                assert!(!setup.shown(), "{event:?}");
                assert_eq!(redraw, window::RedrawRequest::NextFrame);

                let _ = setup.send(Event::Window(window::Event::Focused), cursor);
                let _ = setup.redraw_with(cursor);
                assert!(!setup.shown(), "nor as the window comes back");
            }
        }
    }

    #[test]
    fn a_tap_leaves_no_tooltip() {
        let position = Point::new(10.0, 10.0);
        let id = touch::Finger(0);
        let tap = [
            Event::Touch(touch::Event::FingerPressed { id, position }),
            Event::Touch(touch::Event::FingerLifted { id, position }),
        ];

        for hovered in [false, true] {
            let mut setup = Setup::new(Duration::ZERO);

            if hovered {
                setup.move_to(10.0, 10.0);
                assert!(setup.shown());
            }

            for event in tap.clone() {
                let _ = setup.send(event, OVER);
                assert!(!setup.shown());
            }
            // The finger's place stays the pointer's on some platforms.
            setup.move_to(11.0, 10.0);
            let _ = setup.redraw_with(OVER);
            assert!(!setup.shown());
        }
    }

    #[test]
    fn a_view_rebuilt_under_an_open_tooltip_keeps_it() {
        let mut hovered = Setup::new(Duration::ZERO);
        hovered.move_to(10.0, 10.0);
        let mut focused = Setup::new(Duration::ZERO);
        focused.tab();

        for (mut setup, cursor) in [(hovered, OVER), (focused, mouse::Cursor::Unavailable)] {
            for _ in 0..3 {
                setup.tooltip = tooltip(Duration::ZERO);
                setup
                    .tree
                    .diff(&setup.tooltip as &dyn Widget<(), Theme, ()>);
                assert!(setup.shown());
                let _ = setup.redraw_with(cursor);
                assert!(setup.shown());
            }
        }
    }

    #[test]
    fn a_window_at_rest_asks_for_no_frames() {
        let still = |setup: &mut Setup| {
            for _ in 0..3 {
                assert_eq!(setup.redraw_with(OVER), window::RedrawRequest::Wait);
            }
        };

        let mut setup = Setup::new(Duration::ZERO);
        still(&mut setup);
        setup.move_to(10.0, 10.0);
        assert!(setup.shown());
        still(&mut setup);

        let _ = setup.send(
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            OVER,
        );
        assert!(!setup.shown());
        still(&mut setup);
    }

    /// Where a 30 x 30 tooltip opens for a 40 x 20 widget at `anchor` in a 200 x 100 window.
    fn placed(position: Position, anchor: Point, snap: bool) -> Rectangle {
        let viewport = Rectangle::with_size(Size::new(200.0, 100.0));
        let mut tooltip: TestTooltip<'static> = Tooltip::new(
            Button::new(Space::new().width(40).height(20))
                .padding(0)
                .on_press(()),
            Space::new().width(30).height(30),
            position,
        )
        .gap(4.0)
        .delay(Duration::ZERO)
        .snap_within_viewport(snap);
        let mut tree = widget::Tree::new(&tooltip as &dyn Widget<(), Theme, ()>);
        let node = tooltip
            .layout(
                &mut tree,
                &(),
                &layout::Limits::new(Size::ZERO, viewport.size()),
            )
            .move_to(anchor);

        let over = anchor + Vector::new(5.0, 5.0);
        let mut messages = Vec::new();
        tooltip.update(
            &mut tree,
            &Event::Mouse(mouse::Event::CursorMoved { position: over }),
            Layout::new(&node),
            mouse::Cursor::Available(over),
            &(),
            &mut Shell::new(&mut messages),
            &viewport,
        );

        let mut overlay = tooltip
            .overlay(&mut tree, Layout::new(&node), &(), &viewport, Vector::ZERO)
            .expect("the hover shows the tooltip");
        let group = overlay.as_overlay_mut().layout(&(), viewport.size());

        group.children()[0].bounds()
    }

    #[test]
    fn a_tooltip_with_no_room_above_opens_below() {
        let bounds = placed(Position::Top, Point::new(80.0, 5.0), true);
        assert_eq!(bounds.y, 5.0 + 20.0 + 4.0, "below the widget, not over it");
    }

    #[test]
    fn a_tooltip_with_no_room_below_opens_above() {
        let bounds = placed(Position::Bottom, Point::new(80.0, 75.0), true);
        assert_eq!(bounds.y + bounds.height, 75.0 - 4.0, "above the widget");
    }

    #[test]
    fn a_tooltip_with_no_room_on_its_side_opens_on_the_other() {
        let left = placed(Position::Left, Point::new(0.0, 40.0), true);
        assert_eq!(left.x, 40.0 + 4.0);

        let right = placed(Position::Right, Point::new(160.0, 40.0), true);
        assert_eq!(right.x + right.width, 160.0 - 4.0);
    }

    #[test]
    fn a_tooltip_that_fits_keeps_its_side() {
        let bounds = placed(Position::Top, Point::new(80.0, 70.0), true);
        assert_eq!(bounds.y + bounds.height, 70.0 - 4.0);
    }

    #[test]
    fn a_tooltip_that_may_leave_the_window_never_flips() {
        let bounds = placed(Position::Top, Point::new(80.0, 5.0), false);
        assert!(bounds.y < 0.0, "it stays above, partly outside");
    }
}
