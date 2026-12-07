//! A finger presses and never hovers: no tooltip, hover style or hover content
//! under a finger that is down or has lifted. The mouse still hovers.
//!
//! Skipped with the `wgpu` feature: it builds the renderer without a backend,
//! so the simulator can't make one.
#![cfg(not(feature = "wgpu"))]
use iced_test::Simulator;
use iced_widget::core::time::{Duration, Instant};
use iced_widget::core::{Element, Event, Point, Settings, Size, Theme, touch, window};
use iced_widget::{Space, button, column, hover, mouse_area, scrollable, text, tooltip};

use std::cell::Cell;
use std::rc::Rc;

type Renderer = iced_renderer::Renderer;

#[derive(Debug, Clone, PartialEq)]
enum Message {
    Base,
    Top,
    Menu,
    Moved,
}

type Ui = Simulator<'static, Message, Theme, Renderer>;

const AT: Point = Point::new(50.0, 20.0);

fn simulator(content: impl Into<Element<'static, Message, Theme, Renderer>>) -> Ui {
    Simulator::with_size(Settings::default(), Size::new(400.0, 300.0), content)
}

/// Sends one touch event, then a frame.
fn touch(ui: &mut Ui, event: touch::Event) {
    ui.touch_at(event.position());
    let _ = ui.simulate([Event::Touch(event)]);
    frame(ui);
}

fn frame(ui: &mut Ui) {
    let _ = ui.simulate([Event::Window(
        window::Event::RedrawRequested(Instant::now()),
    )]);
}

fn press(ui: &mut Ui, position: Point) {
    touch(
        ui,
        touch::Event::FingerPressed {
            id: touch::Finger(0),
            position,
        },
    );
}

fn slide(ui: &mut Ui, position: Point) {
    touch(
        ui,
        touch::Event::FingerMoved {
            id: touch::Finger(0),
            position,
        },
    );
}

fn lift(ui: &mut Ui, position: Point) {
    touch(
        ui,
        touch::Event::FingerLifted {
            id: touch::Finger(0),
            position,
        },
    );
}

fn messages(ui: Ui) -> Vec<Message> {
    ui.into_messages().collect()
}

#[test]
fn a_tooltip_opens_for_the_mouse_and_not_for_a_finger() {
    let mut ui = simulator(
        tooltip(
            Space::new().width(100).height(40),
            text("the tip"),
            tooltip::Position::Bottom,
        )
        .delay(Duration::ZERO),
    );

    press(&mut ui, AT);
    frame(&mut ui);
    assert!(ui.find("the tip").is_err(), "a finger opened it");

    slide(&mut ui, AT + iced_widget::core::Vector::new(0.0, 12.0));
    frame(&mut ui);
    assert!(ui.find("the tip").is_err(), "a moving finger opened it");

    lift(&mut ui, AT);
    frame(&mut ui);
    assert!(ui.find("the tip").is_err(), "a lifted finger opened it");

    ui.point_at(AT);
    frame(&mut ui);
    frame(&mut ui);
    assert!(ui.find("the tip").is_ok(), "the mouse did not open it");
}

#[test]
fn a_button_under_a_finger_is_pressed_and_never_hovered() {
    let status = Rc::new(Cell::new(button::Status::Active));
    let seen = status.clone();
    let mut ui = simulator(scrollable(column![
        button(Space::new())
            .width(100)
            .height(40)
            .on_press(Message::Base)
            .style(move |theme: &Theme, status| {
                seen.set(status);
                button::primary(theme, status)
            }),
        Space::new().height(2000),
    ]));
    let drawn = |ui: &mut Ui| {
        let _ = ui.snapshot(&Theme::Dark);
        status.get()
    };

    press(&mut ui, AT);
    assert_eq!(drawn(&mut ui), button::Status::Pressed);

    for y in [10.0, 5.0, 2.0] {
        slide(&mut ui, Point::new(50.0, y));
    }
    assert_eq!(drawn(&mut ui), button::Status::Active);

    lift(&mut ui, Point::new(50.0, 2.0));
    assert_eq!(drawn(&mut ui), button::Status::Active);

    ui.point_at(Point::new(50.0, 10.0));
    frame(&mut ui);
    assert_eq!(drawn(&mut ui), button::Status::Hovered);
}

#[test]
fn a_tap_reaches_what_shows_and_not_what_a_hover_would_show() {
    let layer = |message| button(Space::new().width(100).height(40)).on_press(message);
    let mut ui = simulator(hover(layer(Message::Base), layer(Message::Top)));

    press(&mut ui, AT);
    lift(&mut ui, AT);

    ui.point_at(AT);
    let _ = ui.simulate(iced_test::simulator::click());

    assert_eq!(messages(ui), [Message::Base, Message::Top]);
}

#[test]
fn a_still_finger_opens_the_menu_and_one_that_moved_does_not() {
    let area = || mouse_area(Space::new().width(100).height(40)).on_right_press(Message::Menu);
    let hold = Duration::from_millis(520);

    let mut ui = simulator(area());
    press(&mut ui, AT);
    std::thread::sleep(hold);
    frame(&mut ui);
    frame(&mut ui);
    assert_eq!(messages(ui), [Message::Menu]);

    let mut ui = simulator(area());
    press(&mut ui, AT);
    slide(&mut ui, Point::new(200.0, 20.0));
    std::thread::sleep(hold);
    frame(&mut ui);
    assert_eq!(messages(ui), []);

    let mut ui = simulator(area());
    press(&mut ui, AT);
    lift(&mut ui, Point::new(52.0, 20.0));
    std::thread::sleep(hold);
    frame(&mut ui);
    assert_eq!(messages(ui), []);
}

#[test]
fn a_finger_still_drags_over_a_mouse_area() {
    let mut ui =
        simulator(mouse_area(Space::new().width(100).height(40)).on_move(|_| Message::Moved));

    press(&mut ui, AT);
    slide(&mut ui, Point::new(60.0, 20.0));
    lift(&mut ui, Point::new(60.0, 20.0));

    assert_eq!(messages(ui), [Message::Moved]);
}
