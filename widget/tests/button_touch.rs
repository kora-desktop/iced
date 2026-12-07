//! Fingers work buttons one by one: a button pressed by a finger answers only
//! to that finger, a press on a top layer does not reach the layers under it,
//! and a drag that starts on a button in a list still scrolls the list.
//!
//! Each `wake` sends one batch of events, as one wake of the event loop does,
//! with the cursor where the batch's last finger was, as the shell sets it.
//!
//! Skipped with the `wgpu` feature: it builds the renderer without a backend,
//! so the simulator can't make one.
#![cfg(not(feature = "wgpu"))]
use iced_test::Simulator;
use iced_widget::core::layout::{self, Layout};
use iced_widget::core::widget::Tree;
use iced_widget::core::{
    Element, Event, Length, Point, Rectangle, Settings, Shell, Size, Theme, Widget, mouse,
    renderer, touch,
};
use iced_widget::{Space, button, column, container, row, scrollable, stack};

type Renderer = iced_renderer::Renderer;

#[derive(Debug, Clone, PartialEq)]
enum Message {
    Pressed(usize),
    /// A press seen by the widget under the buttons.
    Probed(Point),
    Scrolled(f32),
}

/// A 100x40 button at its place in the layout.
fn pad(index: usize) -> Element<'static, Message, Theme, Renderer> {
    button(Space::new())
        .width(100)
        .height(40)
        .padding(0)
        .on_press(Message::Pressed(index))
        .into()
}

/// The centre of the button at `index` in a row of them, from the top left.
fn centre(index: usize) -> Point {
    Point::new(index as f32 * 100.0 + 50.0, 20.0)
}

fn simulator(
    content: impl Into<Element<'static, Message, Theme, Renderer>>,
) -> Simulator<'static, Message, Theme, Renderer> {
    Simulator::with_size(Settings::default(), Size::new(400.0, 300.0), content)
}

fn finger_at(event: &Event) -> Option<Point> {
    match event {
        Event::Touch(
            touch::Event::FingerPressed { position, .. }
            | touch::Event::FingerMoved { position, .. }
            | touch::Event::FingerLifted { position, .. }
            | touch::Event::FingerLost { position, .. },
        ) => Some(*position),
        _ => None,
    }
}

/// Sends one batch, with the cursor at the last finger in it.
fn wake(simulator: &mut Simulator<'static, Message, Theme, Renderer>, events: &[Event]) {
    if let Some(at) = events.iter().rev().find_map(finger_at) {
        simulator.touch_at(at);
    }

    let _ = simulator.simulate(events.iter().cloned());
}

fn press(finger: u64, at: Point) -> Event {
    Event::Touch(touch::Event::FingerPressed {
        id: touch::Finger(finger),
        position: at,
    })
}

fn moved(finger: u64, to: Point) -> Event {
    Event::Touch(touch::Event::FingerMoved {
        id: touch::Finger(finger),
        position: to,
    })
}

fn lift(finger: u64, at: Point) -> Event {
    Event::Touch(touch::Event::FingerLifted {
        id: touch::Finger(finger),
        position: at,
    })
}

fn messages(simulator: Simulator<'static, Message, Theme, Renderer>) -> Vec<Message> {
    simulator.into_messages().collect()
}

#[test]
fn a_tap_presses_the_button() {
    let mut ui = simulator(row![pad(0), pad(1)]);

    wake(&mut ui, &[press(0, centre(1))]);
    wake(&mut ui, &[lift(0, centre(1))]);
    wake(&mut ui, &[press(1, centre(0)), lift(1, centre(0))]);

    assert_eq!(messages(ui), [Message::Pressed(1), Message::Pressed(0)]);
}

#[test]
fn a_press_that_slides_off_and_lifts_outside_does_not_press() {
    let mut ui = simulator(row![pad(0), pad(1)]);
    let outside = Point::new(50.0, 200.0);

    wake(&mut ui, &[press(0, centre(0))]);
    wake(&mut ui, &[moved(0, Point::new(50.0, 100.0))]);
    wake(&mut ui, &[moved(0, outside)]);
    wake(&mut ui, &[lift(0, outside)]);

    assert_eq!(messages(ui), []);
}

#[test]
fn a_drag_that_starts_on_a_button_scrolls_the_list_and_does_not_press() {
    let list = scrollable(column((0..20).map(pad)))
        .height(200)
        .on_scroll(|viewport| Message::Scrolled(viewport.absolute_offset().y));
    let mut ui = simulator(list);
    let start = Point::new(50.0, 100.0);

    wake(&mut ui, &[press(0, start)]);

    for step in 1..=6 {
        wake(
            &mut ui,
            &[moved(0, Point::new(50.0, 100.0 - step as f32 * 10.0))],
        );
    }

    wake(&mut ui, &[lift(0, Point::new(50.0, 40.0))]);

    let messages = messages(ui);

    assert!(
        !messages.iter().any(|m| matches!(m, Message::Pressed(_))),
        "a drag pressed a button: {messages:?}"
    );
    assert_eq!(messages.last(), Some(&Message::Scrolled(60.0)));
}

#[test]
fn two_fingers_on_two_buttons_press_both() {
    let mut ui = simulator(row![pad(0), pad(1)]);

    wake(&mut ui, &[press(0, centre(0))]);
    wake(&mut ui, &[press(1, centre(1))]);
    wake(&mut ui, &[lift(1, centre(1))]);
    wake(&mut ui, &[lift(0, centre(0))]);

    assert_eq!(messages(ui), [Message::Pressed(1), Message::Pressed(0)]);
}

#[test]
fn two_fingers_lifting_in_one_wake_press_both() {
    let mut ui = simulator(row![pad(0), pad(1)]);

    wake(&mut ui, &[press(0, centre(0)), press(1, centre(1))]);
    wake(&mut ui, &[lift(0, centre(0)), lift(1, centre(1))]);

    assert_eq!(messages(ui), [Message::Pressed(0), Message::Pressed(1)]);
}

#[test]
fn a_finger_moving_elsewhere_leaves_a_tap_working() {
    let mut ui = simulator(column![pad(0), Space::new().height(200)]);
    let thumb = Point::new(300.0, 150.0);

    wake(&mut ui, &[press(0, thumb)]);
    wake(&mut ui, &[press(1, centre(0))]);
    wake(&mut ui, &[moved(0, Point::new(310.0, 160.0))]);
    wake(&mut ui, &[moved(0, thumb)]);
    wake(&mut ui, &[lift(1, centre(0))]);
    wake(&mut ui, &[lift(0, thumb)]);

    assert_eq!(messages(ui), [Message::Pressed(0)]);
}

#[test]
fn a_tap_in_the_same_wake_as_another_finger_moving_presses() {
    let mut ui = simulator(column![pad(0), Space::new().height(200)]);

    wake(&mut ui, &[press(0, Point::new(300.0, 150.0))]);
    wake(
        &mut ui,
        &[press(1, centre(0)), moved(0, Point::new(310.0, 160.0))],
    );
    wake(
        &mut ui,
        &[lift(1, centre(0)), moved(0, Point::new(300.0, 150.0))],
    );

    assert_eq!(messages(ui), [Message::Pressed(0)]);
}

#[test]
fn a_press_on_a_top_layer_does_not_reach_the_layers_below() {
    let mut ui = simulator(stack![
        Probe,
        container(row![pad(0), pad(1)]).height(Length::Fill)
    ]);
    let below = Point::new(300.0, 150.0);

    wake(&mut ui, &[press(0, centre(0))]);
    wake(&mut ui, &[lift(0, centre(0))]);
    wake(&mut ui, &[press(1, below)]);
    wake(&mut ui, &[lift(1, below)]);

    assert_eq!(messages(ui), [Message::Pressed(0), Message::Probed(below)]);
}

#[test]
fn a_button_under_a_button_is_not_pressed_through_it() {
    let lower = button(Space::new())
        .width(Length::Fill)
        .height(Length::Fill)
        .on_press(Message::Pressed(9));
    let mut ui = simulator(stack![lower, row![pad(0), pad(1)]]);

    wake(&mut ui, &[press(0, centre(1))]);
    wake(&mut ui, &[lift(0, centre(1))]);

    assert_eq!(messages(ui), [Message::Pressed(1)]);
}

#[test]
fn the_mouse_clicks_the_top_layer_only() {
    let lower = button(Space::new())
        .width(Length::Fill)
        .height(Length::Fill)
        .on_press(Message::Pressed(9));
    let mut ui = simulator(stack![lower, row![pad(0), pad(1)]]);

    ui.point_at(centre(0));
    let _ = ui.simulate(iced_test::simulator::click());

    ui.point_at(Point::new(300.0, 150.0));
    let _ = ui.simulate(iced_test::simulator::click());

    assert_eq!(messages(ui), [Message::Pressed(0), Message::Pressed(9)]);
}

#[test]
fn the_mouse_released_off_the_button_does_not_press() {
    let mut ui = simulator(row![pad(0), pad(1)]);

    ui.point_at(centre(0));
    let _ = ui.simulate([Event::Mouse(mouse::Event::ButtonPressed(
        mouse::Button::Left,
    ))]);
    ui.point_at(Point::new(50.0, 200.0));
    let _ = ui.simulate([Event::Mouse(mouse::Event::ButtonReleased(
        mouse::Button::Left,
    ))]);

    assert_eq!(messages(ui), []);
}

/// Fills its space and reports every finger press in it by the press's own
/// position, as a widget that follows several fingers must.
struct Probe;

impl Widget<Message, Theme, Renderer> for Probe {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn draw(
        &self,
        _tree: &Tree,
        _renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        if let Event::Touch(touch::Event::FingerPressed { position, .. }) = event
            && layout.bounds().contains(*position)
        {
            shell.publish(Message::Probed(*position));
        }
    }
}

impl From<Probe> for Element<'static, Message, Theme, Renderer> {
    fn from(probe: Probe) -> Self {
        Element::new(probe)
    }
}
