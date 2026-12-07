//! Several fingers at once: a drag follows only the finger that started it,
//! hover follows one pointer, an open menu takes one finger, and a finger on a
//! layer that shows a cursor stays on that layer.
//!
//! Each `wake` sends one batch of events, as one wake of the event loop does,
//! with the cursor where the batch's last finger was, as the shell sets it.
//! Android lists every finger down in each move, the first one down first.
//!
//! Skipped with the `wgpu` feature: it builds the renderer without a backend,
//! so the simulator can't make one.
#![cfg(not(feature = "wgpu"))]
use iced_test::Simulator;
use iced_widget::core::widget::Id;
use iced_widget::core::widget::operation::{Focusable, Operation};
use iced_widget::core::{
    Element, Event, Length, Point, Rectangle, Settings, Size, Theme, mouse, touch,
};
use iced_widget::{
    Space, column, container, mouse_area, pick_list, row, scrollable, slider, stack, text_input,
    vertical_slider,
};

type Renderer = iced_renderer::Renderer;

#[derive(Debug, Clone, PartialEq)]
enum Message {
    Slid(f32),
    Scrolled(f32),
    Enter,
    Exit,
    Picked(String),
    Input(String),
}

type Ui = Simulator<'static, Message, Theme, Renderer>;

fn simulator(content: impl Into<Element<'static, Message, Theme, Renderer>>) -> Ui {
    Simulator::with_size(Settings::default(), Size::new(400.0, 300.0), content)
}

/// Sends one batch, with the cursor at the last finger in it.
fn wake(ui: &mut Ui, events: &[Event]) {
    let last = events.iter().rev().find_map(|event| match event {
        Event::Touch(
            touch::Event::FingerPressed { position, .. }
            | touch::Event::FingerMoved { position, .. }
            | touch::Event::FingerLifted { position, .. }
            | touch::Event::FingerLost { position, .. },
        ) => Some(*position),
        _ => None,
    });

    if let Some(at) = last {
        ui.point_at(at);
    }

    let _ = ui.simulate(events.iter().cloned());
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

/// One frame of two fingers down: `rest` stays, `drag` is at `to`, in the
/// order the platform lists them.
fn frame(rest_first: bool, rest: Point, to: Point) -> Vec<Event> {
    if rest_first {
        vec![moved(0, rest), moved(1, to)]
    } else {
        vec![moved(1, to), moved(0, rest)]
    }
}

fn messages(ui: Ui) -> Vec<Message> {
    ui.into_messages().collect()
}

/// A thumb rests on the screen while a second finger drags from `from` by
/// `step` three times.
fn drag_beside_a_resting_thumb(
    ui: &mut Ui,
    rest_first: bool,
    rest: Point,
    from: Point,
    step: iced_widget::core::Vector,
) {
    wake(ui, &[press(0, rest)]);
    wake(ui, &[press(1, from)]);

    for n in 1..=3 {
        let to = from + step * n as f32;

        wake(ui, &frame(rest_first, rest, to));
    }
}

#[test]
fn a_slider_follows_only_its_own_finger() {
    for rest_first in [true, false] {
        let mut ui = simulator(column![
            slider(0.0..=100.0, 50.0, Message::Slid).width(200),
            Space::new().height(250)
        ]);

        drag_beside_a_resting_thumb(
            &mut ui,
            rest_first,
            Point::new(350.0, 200.0),
            Point::new(100.0, 8.0),
            iced_widget::core::Vector::new(10.0, 0.0),
        );

        assert_eq!(
            messages(ui),
            [
                Message::Slid(55.0),
                Message::Slid(60.0),
                Message::Slid(65.0)
            ],
            "resting thumb listed first: {rest_first}"
        );
    }
}

#[test]
fn a_vertical_slider_follows_only_its_own_finger() {
    for rest_first in [true, false] {
        let mut ui = simulator(row![
            vertical_slider(0.0..=100.0, 50.0, Message::Slid).height(200),
            Space::new().width(300)
        ]);

        drag_beside_a_resting_thumb(
            &mut ui,
            rest_first,
            Point::new(350.0, 280.0),
            Point::new(5.0, 100.0),
            iced_widget::core::Vector::new(0.0, -10.0),
        );

        assert_eq!(
            messages(ui),
            [
                Message::Slid(55.0),
                Message::Slid(60.0),
                Message::Slid(65.0)
            ],
            "resting thumb listed first: {rest_first}"
        );
    }
}

fn list() -> Ui {
    let rows = (0..20).map(|_| -> Element<'static, Message, Theme, Renderer> {
        Space::new().width(100).height(40).into()
    });

    simulator(row![
        scrollable(column(rows))
            .height(200)
            .on_scroll(|viewport| Message::Scrolled(viewport.absolute_offset().y)),
        Space::new().width(300).height(300)
    ])
}

#[test]
fn a_list_scrolls_only_with_its_own_finger() {
    for rest_first in [true, false] {
        let mut ui = list();

        drag_beside_a_resting_thumb(
            &mut ui,
            rest_first,
            Point::new(350.0, 280.0),
            Point::new(50.0, 100.0),
            iced_widget::core::Vector::new(0.0, -10.0),
        );

        assert_eq!(
            messages(ui),
            [
                Message::Scrolled(10.0),
                Message::Scrolled(20.0),
                Message::Scrolled(30.0)
            ],
            "resting thumb listed first: {rest_first}"
        );
    }
}

#[test]
fn another_finger_lifting_does_not_end_a_scroll() {
    let mut ui = list();
    let rest = Point::new(350.0, 280.0);

    wake(&mut ui, &[press(0, rest)]);
    wake(&mut ui, &[press(1, Point::new(50.0, 100.0))]);
    wake(&mut ui, &[moved(1, Point::new(50.0, 90.0))]);
    wake(&mut ui, &[lift(0, rest)]);
    wake(&mut ui, &[moved(1, Point::new(50.0, 80.0))]);

    assert_eq!(
        messages(ui),
        [Message::Scrolled(10.0), Message::Scrolled(20.0)]
    );
}

#[test]
fn hover_follows_one_pointer_with_two_fingers_down() {
    let mut ui = simulator(row![
        mouse_area(Space::new().width(100).height(40))
            .on_enter(Message::Enter)
            .on_exit(Message::Exit),
        Space::new().width(300).height(40)
    ]);

    wake(&mut ui, &[press(0, Point::new(50.0, 20.0))]);
    wake(&mut ui, &[press(1, Point::new(300.0, 20.0))]);

    for n in 0..5 {
        let d = n as f32;

        wake(
            &mut ui,
            &[
                moved(0, Point::new(50.0 + d, 20.0)),
                moved(1, Point::new(300.0 + d, 20.0)),
            ],
        );
    }

    assert_eq!(messages(ui), [Message::Enter, Message::Exit]);
}

/// A closed pick list, opened by a tap, and two fingers coming down at once:
/// one on its first option and one outside the menu.
#[test]
fn an_open_menu_takes_one_of_two_fingers() {
    const OPTIONS: [&str; 3] = ["a", "b", "c"];

    for menu_first in [true, false] {
        let options: Vec<String> = OPTIONS.iter().map(ToString::to_string).collect();
        let mut ui = simulator(
            pick_list(None::<String>, options, String::clone)
                .on_select(Message::Picked)
                .width(200),
        );

        wake(&mut ui, &[press(0, Point::new(50.0, 15.0))]);
        wake(&mut ui, &[lift(0, Point::new(50.0, 15.0))]);

        let on_option = press(1, Point::new(50.0, 50.0));
        let outside = press(2, Point::new(300.0, 200.0));

        if menu_first {
            wake(&mut ui, &[on_option, outside]);
        } else {
            wake(&mut ui, &[outside, on_option]);
        }

        assert_eq!(
            messages(ui),
            [Message::Picked("a".to_owned())],
            "menu finger listed first: {menu_first}"
        );
    }
}

struct IsFocused(bool);

impl Operation for IsFocused {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<()>)) {
        operate(self);
    }

    fn focusable(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
        self.0 |= state.is_focused();
    }
}

fn focused(ui: &mut Ui) -> bool {
    let mut operation = IsFocused(false);

    ui.operate(&mut operation);

    operation.0
}

/// A focused field fills the bottom layer; the top layer only shows a pointer
/// over its corner and takes no press.
fn field_under_a_hover_layer() -> Ui {
    let hover = container(
        mouse_area(Space::new().width(100).height(40)).interaction(mouse::Interaction::Pointer),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_right(Length::Fill)
    .align_bottom(Length::Fill);

    simulator(stack![
        container(text_input("", "x").on_input(Message::Input))
            .width(Length::Fill)
            .height(Length::Fill),
        hover
    ])
}

/// A finger on a layer that shows a cursor belongs to that layer, so the field
/// under it keeps its focus; the mouse there still reaches the field, which
/// takes the click as one outside it.
#[test]
fn a_finger_on_a_hover_layer_stays_on_it_and_the_mouse_does_not() {
    let at_field = Point::new(20.0, 10.0);
    let at_hover = Point::new(350.0, 280.0);

    let mut ui = field_under_a_hover_layer();
    wake(&mut ui, &[press(0, at_field)]);
    wake(&mut ui, &[lift(0, at_field)]);
    assert!(focused(&mut ui));

    wake(&mut ui, &[press(1, at_hover)]);
    wake(&mut ui, &[lift(1, at_hover)]);
    assert!(
        focused(&mut ui),
        "a finger on the hover layer unfocused the field"
    );

    let mut ui = field_under_a_hover_layer();
    ui.point_at(at_field);
    let _ = ui.simulate(iced_test::simulator::click());
    assert!(focused(&mut ui));

    ui.point_at(at_hover);
    let _ = ui.simulate(iced_test::simulator::click());
    assert!(
        !focused(&mut ui),
        "the mouse on the hover layer kept the focus"
    );
}
