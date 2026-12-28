//! A finger presses and never hovers: no tooltip, hover style or hover content
//! under a finger that is down or has lifted. The mouse still hovers.
//!
//! Skipped with the `wgpu` feature: it builds the renderer without a backend,
//! so the simulator can't make one.
#![cfg(not(feature = "wgpu"))]
use iced_test::Simulator;
use iced_widget::core::time::{Duration, Instant};
use iced_widget::core::{Element, Event, Point, Settings, Size, Theme, mouse, touch, window};
use iced_widget::{Space, button, column, hover, mouse_area, scrollable, text, tooltip};

use std::cell::RefCell;
use std::rc::Rc;

type Renderer = iced_renderer::Renderer;

#[derive(Debug, Clone, PartialEq)]
enum Message {
    Base,
    Top,
    Menu,
    Moved,
    Enter,
    Exit,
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

    // A press puts the tip away until the pointer comes back.
    for position in [Point::new(300.0, 200.0), AT] {
        ui.point_at(position);
        let _ = ui.simulate([Event::Mouse(mouse::Event::CursorMoved { position })]);
        frame(&mut ui);
    }
    assert!(ui.find("the tip").is_ok(), "the mouse did not open it");
}

#[test]
fn a_button_under_a_finger_is_pressed_and_never_hovered() {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let seen = asked.clone();
    let mut ui = simulator(scrollable(column![
        button(Space::new())
            .width(100)
            .height(40)
            .on_press(Message::Base)
            .style(move |theme: &Theme, status| {
                seen.borrow_mut().push(status);
                button::primary(theme, status)
            }),
        Space::new().height(2000),
    ]));
    // Easing asks for the look it left too, but for the one to draw first.
    let drawn = |ui: &mut Ui| {
        asked.borrow_mut().clear();
        let _ = ui.snapshot(&Theme::Dark);
        asked.borrow()[0]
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

/// A base and a top that a hover shows, above a long list.
fn hidden_buttons() -> Ui {
    let layer = |message| button(Space::new().width(100).height(40)).on_press(message);

    simulator(scrollable(column![
        hover(layer(Message::Base), layer(Message::Top)),
        Space::new().height(2000),
    ]))
}

fn tap(ui: &mut Ui, at: Point) {
    press(ui, at);
    lift(ui, at);
}

#[test]
fn a_tap_shows_what_a_hover_would_and_the_next_one_uses_it() {
    let elsewhere = Point::new(300.0, 250.0);
    let mut ui = hidden_buttons();

    tap(&mut ui, AT);
    tap(&mut ui, AT);
    tap(&mut ui, elsewhere);
    tap(&mut ui, AT);

    assert_eq!(
        messages(ui),
        [Message::Base, Message::Top, Message::Base],
        "a tap elsewhere hides it again"
    );
}

#[test]
fn a_tap_on_what_a_hover_shows_does_not_press_what_is_under_it() {
    let mut ui = simulator(hover(
        mouse_area(Space::new().width(100).height(40)).on_right_press(Message::Menu),
        button(Space::new().width(100).height(40)).on_press(Message::Top),
    ));

    tap(&mut ui, AT);
    tap(&mut ui, AT);
    std::thread::sleep(Duration::from_millis(520));
    frame(&mut ui);

    assert_eq!(messages(ui), [Message::Top]);
}

#[test]
fn a_drag_does_not_show_what_a_hover_would_and_a_scroll_hides_it() {
    let drag = |ui: &mut Ui, from: f32, to: f32| {
        press(ui, Point::new(50.0, from));
        for n in 1..=4 {
            slide(ui, Point::new(50.0, from + (to - from) * n as f32 / 4.0));
        }
        lift(ui, Point::new(50.0, to));
    };

    let mut ui = hidden_buttons();
    drag(&mut ui, 35.0, 15.0);
    tap(&mut ui, Point::new(50.0, 10.0));
    assert_eq!(messages(ui), [Message::Base]);

    let mut ui = hidden_buttons();
    tap(&mut ui, AT);
    drag(&mut ui, 250.0, 235.0);
    tap(&mut ui, Point::new(50.0, 10.0));
    assert_eq!(messages(ui), [Message::Base, Message::Base]);
}

#[test]
fn a_tap_enters_a_mouse_area_until_the_next_one_elsewhere() {
    let mut ui = simulator(column![
        mouse_area(button(Space::new().width(100).height(40)).on_press(Message::Base))
            .on_enter(Message::Enter)
            .on_exit(Message::Exit),
        Space::new().height(200),
    ]);

    tap(&mut ui, AT);
    frame(&mut ui);
    tap(&mut ui, Point::new(300.0, 250.0));

    assert_eq!(messages(ui), [Message::Base, Message::Enter, Message::Exit]);
}

#[test]
fn a_tap_on_a_button_in_a_mouse_area_does_not_open_the_menu() {
    let mut ui = simulator(
        mouse_area(button(Space::new().width(100).height(40)).on_press(Message::Base))
            .on_right_press(Message::Menu),
    );

    tap(&mut ui, AT);
    std::thread::sleep(Duration::from_millis(520));
    frame(&mut ui);

    assert_eq!(messages(ui), [Message::Base]);
}

#[test]
fn a_press_says_where_it_is_first() {
    let mut ui = simulator(
        mouse_area(Space::new().width(100).height(40))
            .on_move(|_| Message::Moved)
            .on_press(Message::Base),
    );

    press(&mut ui, AT);
    assert_eq!(messages(ui), [Message::Moved, Message::Base]);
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

    // The press says where it is too.
    assert_eq!(messages(ui), [Message::Moved, Message::Moved]);
}

/// As in a window where a finger's cursor does not levitate, such as a layer shell's.
#[test]
fn a_finger_that_drags_over_a_mouse_area_stays_in_it_until_it_lifts() {
    let mut ui = simulator(column![
        Space::new().height(100),
        mouse_area(Space::new().width(100).height(40))
            .on_enter(Message::Enter)
            .on_exit(Message::Exit)
            .on_release(Message::Base),
    ]);
    let id = touch::Finger(0);
    let mut drag = |event: touch::Event| {
        ui.point_at(event.position());
        let _ = ui.simulate([Event::Touch(event)]);
        frame(&mut ui);
    };

    drag(touch::Event::FingerPressed { id, position: AT });
    for y in [80.0, 110.0, 115.0, 120.0] {
        drag(touch::Event::FingerMoved {
            id,
            position: Point::new(50.0, y),
        });
    }
    drag(touch::Event::FingerLifted {
        id,
        position: Point::new(50.0, 120.0),
    });

    assert_eq!(messages(ui), [Message::Enter, Message::Base]);
}
