//! A container for capturing mouse events.
use crate::core::layout;
use crate::core::mouse;
use crate::core::overlay;
use crate::core::renderer;
use crate::core::time::Instant;
use crate::core::touch;
use crate::core::widget::{Operation, Tree, tree};
use crate::core::window;
use crate::core::{Element, Event, Layout, Length, Point, Rectangle, Shell, Size, Vector, Widget};
use crate::tap::{LONG_PRESS, SLOP, Tap};

/// Emit messages on mouse events.
pub struct MouseArea<'a, Message, Theme = crate::Theme, Renderer = crate::Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
    on_drag: Option<Message>,
    on_press: Option<Message>,
    on_release: Option<Message>,
    on_double_click: Option<Message>,
    on_right_press: Option<Message>,
    on_right_release: Option<Message>,
    on_middle_press: Option<Message>,
    on_middle_release: Option<Message>,
    on_scroll: Option<Box<dyn Fn(mouse::ScrollDelta) -> Message + 'a>>,
    on_enter: Option<Message>,
    on_move: Option<Box<dyn Fn(Point) -> Message + 'a>>,
    on_exit: Option<Message>,
    interaction: Option<mouse::Interaction>,
}

impl<'a, Message, Theme, Renderer> MouseArea<'a, Message, Theme, Renderer> {
    /// The message to emit when a drag begins: the mouse moves by more than a pixel while the left
    /// button is held, or the finger that pressed by more than a tap does.
    #[must_use]
    pub fn on_drag(mut self, message: Message) -> Self {
        self.on_drag = Some(message);
        self
    }

    /// The message to emit on a left button press.
    #[must_use]
    pub fn on_press(mut self, message: Message) -> Self {
        self.on_press = Some(message);
        self
    }

    /// The message to emit on a left button release.
    #[must_use]
    pub fn on_release(mut self, message: Message) -> Self {
        self.on_release = Some(message);
        self
    }

    /// The message to emit on a double click.
    ///
    /// If you use this with [`on_press`]/[`on_release`], those
    /// event will be emit as normal.
    ///
    /// The events stream will be: on_press -> on_release -> on_press
    /// -> on_double_click -> on_release -> on_press ...
    ///
    /// [`on_press`]: Self::on_press
    /// [`on_release`]: Self::on_release
    #[must_use]
    pub fn on_double_click(mut self, message: Message) -> Self {
        self.on_double_click = Some(message);
        self
    }

    /// The message to emit on a right button press.
    #[must_use]
    pub fn on_right_press(mut self, message: Message) -> Self {
        self.on_right_press = Some(message);
        self
    }

    /// The message to emit on a right button release.
    #[must_use]
    pub fn on_right_release(mut self, message: Message) -> Self {
        self.on_right_release = Some(message);
        self
    }

    /// The message to emit on a middle button press.
    #[must_use]
    pub fn on_middle_press(mut self, message: Message) -> Self {
        self.on_middle_press = Some(message);
        self
    }

    /// The message to emit on a middle button release.
    #[must_use]
    pub fn on_middle_release(mut self, message: Message) -> Self {
        self.on_middle_release = Some(message);
        self
    }

    /// The message to emit when scroll wheel is used
    #[must_use]
    pub fn on_scroll(mut self, on_scroll: impl Fn(mouse::ScrollDelta) -> Message + 'a) -> Self {
        self.on_scroll = Some(Box::new(on_scroll));
        self
    }

    /// The message to emit when the mouse enters the area.
    #[must_use]
    pub fn on_enter(mut self, message: Message) -> Self {
        self.on_enter = Some(message);
        self
    }

    /// The message to emit when the mouse moves in the area.
    #[must_use]
    pub fn on_move(mut self, on_move: impl Fn(Point) -> Message + 'a) -> Self {
        self.on_move = Some(Box::new(on_move));
        self
    }

    /// The message to emit when the mouse exits the area.
    #[must_use]
    pub fn on_exit(mut self, message: Message) -> Self {
        self.on_exit = Some(message);
        self
    }

    /// The [`mouse::Interaction`] to use when hovering the area.
    #[must_use]
    pub fn interaction(mut self, interaction: mouse::Interaction) -> Self {
        self.interaction = Some(interaction);
        self
    }
}

/// Local state of the [`MouseArea`].
#[derive(Default)]
struct State {
    is_hovered: bool,
    is_tapped: bool,
    bounds: Rectangle,
    cursor_position: Option<Point>,
    previous_click: Option<mouse::Click>,
    press: Option<Press>,
    tap: Tap,
    /// A finger came down that fires `on_right_press` if it stays: a touch screen's right click.
    is_holding: bool,
}

/// A press that a drag may come of.
#[derive(Clone, Copy)]
struct Press {
    /// The finger, or none of a mouse.
    finger: Option<touch::Finger>,
    at: Point,
}

impl State {
    /// Forgets the press once it is over. Heard before the content, which may take what ends it: a
    /// button leaves a finger's press to others and keeps its lift.
    fn end_press(&mut self, event: &Event) {
        use mouse::Event::{ButtonPressed, ButtonReleased, CursorEntered};
        use touch::Event::{FingerLifted, FingerLost, FingerPressed};

        let _ = self.press.take_if(|press| match event {
            // Something else may have taken the release: the pointer enters again after it.
            Event::Mouse(
                ButtonPressed(mouse::Button::Left)
                | ButtonReleased(mouse::Button::Left)
                | CursorEntered,
            ) => press.finger.is_none(),
            Event::Touch(
                FingerPressed { id, .. } | FingerLifted { id, .. } | FingerLost { id, .. },
            ) => press.finger == Some(*id),
            _ => false,
        });
    }

    /// Whether what pressed has moved far enough to drag.
    fn is_dragged(&self, event: &Event, cursor: mouse::Cursor) -> bool {
        let (finger, slop) = match event {
            Event::Mouse(mouse::Event::CursorMoved { .. }) => (None, 1.0),
            Event::Touch(touch::Event::FingerMoved { id, .. }) => (Some(*id), SLOP),
            _ => return false,
        };

        self.press
            .filter(|press| press.finger == finger)
            .zip(cursor.position())
            .is_some_and(|(press, position)| position.distance(press.at) > slop)
    }
}

impl<'a, Message, Theme, Renderer> MouseArea<'a, Message, Theme, Renderer> {
    /// Creates a [`MouseArea`] with the given content.
    pub fn new(content: impl Into<Element<'a, Message, Theme, Renderer>>) -> Self {
        MouseArea {
            content: content.into(),
            on_drag: None,
            on_press: None,
            on_release: None,
            on_double_click: None,
            on_right_press: None,
            on_right_release: None,
            on_middle_press: None,
            on_middle_release: None,
            on_scroll: None,
            on_enter: None,
            on_move: None,
            on_exit: None,
            interaction: None,
        }
    }
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for MouseArea<'_, Message, Theme, Renderer>
where
    Renderer: renderer::Renderer,
    Message: Clone,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state: &mut State = tree.state.downcast_mut();

        // Before the content, which may capture the event.
        state.tap.update(event, layout.bounds(), cursor, viewport);
        state.is_holding &= state.tap.is_down();
        state.end_press(event);

        let around = shell.take_reach();

        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            shell,
            viewport,
        );

        // A press this area takes is still for a field it holds, not for one around it.
        let held = shell.take_reach();

        if !shell.is_event_captured() {
            shell.return_reach(around);
        }

        if shell.is_event_captured() {
            if matches!(event, Event::Touch(_)) {
                update_hover(
                    self,
                    tree.state.downcast_mut(),
                    event,
                    layout,
                    cursor,
                    shell,
                );
            }

            shell.return_reach(held);
            return;
        }

        update(self, tree, event, layout, cursor, shell);
        shell.return_reach(held);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let content_interaction = self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        );

        match (self.interaction, content_interaction) {
            (Some(interaction), mouse::Interaction::None) if cursor.is_over(layout.bounds()) => {
                interaction
            }
            _ => content_interaction,
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        renderer_style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            renderer_style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message, Theme, Renderer> From<MouseArea<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a + Clone,
    Theme: 'a,
    Renderer: 'a + renderer::Renderer,
{
    fn from(
        area: MouseArea<'a, Message, Theme, Renderer>,
    ) -> Element<'a, Message, Theme, Renderer> {
        Element::new(area)
    }
}

/// Says what came over, moved on and left a [`MouseArea`]: the mouse, or a tap that stands in
/// for it.
fn update_hover<Message: Clone, Theme, Renderer>(
    widget: &MouseArea<'_, Message, Theme, Renderer>,
    state: &mut State,
    event: &Event,
    layout: Layout<'_>,
    cursor: mouse::Cursor,
    shell: &mut Shell<'_, Message>,
) {
    let bounds = layout.bounds();
    let was_hovered = state.is_hovered;

    if matches!(event, Event::Touch(_)) {
        if state.is_tapped == state.tap.is_lit() {
            return;
        }

        // The finger's own place is not hover; only a tap is.
        state.is_hovered = state.tap.is_lit();
        state.cursor_position = None;
    } else {
        let cursor_position = cursor.position();

        if state.cursor_position == cursor_position
            && state.bounds == bounds
            && state.is_tapped == state.tap.is_lit()
        {
            return;
        }

        state.is_hovered = cursor.is_over(bounds) || state.tap.is_lit();
        state.cursor_position = cursor_position;
        state.bounds = bounds;
    }

    state.is_tapped = state.tap.is_lit();

    match (
        widget.on_enter.as_ref(),
        widget.on_move.as_ref(),
        widget.on_exit.as_ref(),
    ) {
        (Some(on_enter), _, _) if state.is_hovered && !was_hovered => {
            shell.publish(on_enter.clone());
        }
        (_, Some(on_move), _) if state.is_hovered && !matches!(event, Event::Touch(_)) => {
            if let Some(position) = cursor.position_in(bounds) {
                shell.publish(on_move(position));
            }
        }
        (_, _, Some(on_exit)) if !state.is_hovered && was_hovered => {
            shell.publish(on_exit.clone());
        }
        _ => {}
    }
}

/// Processes the given [`Event`] and updates the [`State`] of an [`MouseArea`]
/// accordingly.
fn update<Message: Clone, Theme, Renderer>(
    widget: &mut MouseArea<'_, Message, Theme, Renderer>,
    tree: &mut Tree,
    event: &Event,
    layout: Layout<'_>,
    cursor: mouse::Cursor,
    shell: &mut Shell<'_, Message>,
) {
    let state: &mut State = tree.state.downcast_mut();

    let cursor_position = cursor.position();

    update_hover(widget, state, event, layout, cursor, shell);

    // A press says where it is, as the mouse has by then.
    if let Event::Touch(touch::Event::FingerPressed { .. } | touch::Event::FingerMoved { .. }) =
        event
        && let Some(on_move) = widget.on_move.as_ref()
        && let Some(position) = cursor.position_in(layout.bounds())
    {
        shell.publish(on_move(position));
    }

    // A frame that came before the deadline may have been given another one since.
    if let Event::Window(window::Event::RedrawRequested(_)) = event
        && state.is_holding
        && let Some(at) = state.tap.held_at()
    {
        shell.request_redraw_at(at);
    }

    // Fire the context menu once the finger has been held still long enough.
    if let Event::Window(window::Event::RedrawRequested(_)) = event
        && state.is_holding
        && state.tap.is_held(cursor)
    {
        state.is_holding = false;

        if let Some(message) = widget.on_right_press.as_ref() {
            shell.publish(message.clone());
            shell.capture_event();
        }
    }

    if let Some(message) = widget.on_drag.as_ref()
        && state.is_dragged(event, cursor)
    {
        state.press = None;
        shell.publish(message.clone());
        shell.capture_event();
    }

    if !cursor.is_over(layout.bounds()) {
        return;
    }

    match event {
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
        | Event::Touch(touch::Event::FingerPressed { .. }) => {
            if let Some(message) = widget.on_press.as_ref() {
                shell.publish(message.clone());
                shell.capture_event();
            }

            // A press that continues a click sequence belongs to that gesture,
            // not to a drag.
            let mut is_repeat_click = false;

            if let Some(position) = cursor_position
                && let Some(message) = widget.on_double_click.as_ref()
            {
                let new_click =
                    mouse::Click::new(position, mouse::Button::Left, state.previous_click);

                is_repeat_click = new_click.kind() != mouse::click::Kind::Single;

                if new_click.kind() == mouse::click::Kind::Double {
                    shell.publish(message.clone());
                }

                state.previous_click = Some(new_click);

                // Even if this is not a double click, but the press is nevertheless
                // processed by us and should not be popup to parent widgets.
                shell.capture_event();
            }

            // Record the press for on_drag detection. Never on a repeat
            // click: holding and moving after a double click would otherwise
            // turn the gesture into a drag on top of the action it just fired.
            if state.press.is_none() && widget.on_drag.is_some() && !is_repeat_click {
                let finger = match event {
                    Event::Touch(event) => Some(event.finger()),
                    _ => None,
                };
                state.press = cursor_position.map(|at| Press { finger, at });
            }

            // Arm a long-press (touch only) as the touch analog of a
            // right-click, so `on_right_press` context menus are reachable
            // without a mouse. A still finger sends no further events, so ask
            // for a redraw at the deadline to re-check the timer.
            if matches!(event, Event::Touch(_)) && widget.on_right_press.is_some() {
                state.is_holding = true;
                shell.request_redraw_at(Instant::now() + LONG_PRESS);
            }
        }
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
        | Event::Touch(touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. }) => {
            if let Some(message) = widget.on_release.as_ref() {
                shell.publish(message.clone());
            }
        }
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
            if let Some(message) = widget.on_right_press.as_ref() {
                shell.publish(message.clone());
                shell.capture_event();
            }
        }
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Right)) => {
            if let Some(message) = widget.on_right_release.as_ref() {
                shell.publish(message.clone());
            }
        }
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Middle)) => {
            if let Some(message) = widget.on_middle_press.as_ref() {
                shell.publish(message.clone());
                shell.capture_event();
            }
        }
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Middle)) => {
            if let Some(message) = widget.on_middle_release.as_ref() {
                shell.publish(message.clone());
            }
        }
        Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
            if let Some(on_scroll) = widget.on_scroll.as_ref() {
                shell.publish(on_scroll(*delta));
                shell.capture_event();
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::Space;

    #[derive(Debug, Clone, PartialEq)]
    enum Message {
        Drag,
        DoubleClick,
    }

    fn press() -> Event {
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
    }

    fn release() -> Event {
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
    }

    fn cursor_moved(x: f32) -> Event {
        Event::Mouse(mouse::Event::CursorMoved {
            position: Point::new(x, 10.0),
        })
    }

    /// Feeds `events` to a [`MouseArea`] with both `on_drag` and
    /// `on_double_click`, tracking the cursor through every `CursorMoved`.
    fn simulate(events: &[Event]) -> Vec<Message> {
        let mut area: MouseArea<'_, Message> = MouseArea::new(Space::new())
            .on_drag(Message::Drag)
            .on_double_click(Message::DoubleClick);

        let mut tree = Tree::new(&area as &dyn Widget<Message, crate::Theme, crate::Renderer>);
        let node = layout::Node::new(Size::new(200.0, 50.0));

        let mut position = Point::new(10.0, 10.0);
        let mut messages = Vec::new();

        for event in events {
            if let Event::Mouse(mouse::Event::CursorMoved { position: moved }) = event {
                position = *moved;
            }

            let mut shell = Shell::new(&mut messages);

            tree.state.downcast_mut::<State>().end_press(event);
            update(
                &mut area,
                &mut tree,
                event,
                Layout::new(&node),
                mouse::Cursor::Available(position),
                &mut shell,
            );
        }

        messages
    }

    #[test]
    fn moving_after_a_single_click_starts_a_drag() {
        assert_eq!(
            simulate(&[press(), cursor_moved(40.0)]),
            vec![Message::Drag]
        );
    }

    #[test]
    fn moving_on_the_second_click_does_not_start_a_drag() {
        assert_eq!(
            simulate(&[press(), release(), press(), cursor_moved(40.0)]),
            vec![Message::DoubleClick]
        );
    }

    #[test]
    fn moving_on_a_third_click_does_not_start_a_drag_either() {
        assert_eq!(
            simulate(&[
                press(),
                release(),
                press(),
                release(),
                press(),
                cursor_moved(40.0),
            ]),
            vec![Message::DoubleClick]
        );
    }

    #[test]
    fn a_press_starting_a_new_sequence_drags_again() {
        // Pressing far enough away breaks the click sequence, so this is a
        // fresh single click and drags normally.
        assert_eq!(
            simulate(&[
                press(),
                release(),
                press(),
                release(),
                cursor_moved(100.0),
                press(),
                cursor_moved(140.0),
            ]),
            vec![Message::DoubleClick, Message::Drag]
        );
    }
}
