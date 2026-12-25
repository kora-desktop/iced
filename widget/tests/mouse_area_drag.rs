//! A drag begins only while what pressed is held, and only by its own move.
//!
//! Skipped with the `wgpu` feature: it builds the renderer without a backend,
//! so the simulator can't make one.
#![cfg(not(feature = "wgpu"))]
use iced_test::Simulator;
use iced_widget::core::{Event, Point, Settings, Size, Theme, mouse, touch};
use iced_widget::{Space, button, mouse_area, row};

#[derive(Debug, Clone, PartialEq)]
enum Message {
    Drag,
    Enlarge,
}

type Ui = Simulator<'static, Message, Theme, iced_renderer::Renderer>;

const BAR: Point = Point::new(20.0, 20.0);
const BUTTON: Point = Point::new(120.0, 20.0);
const BELOW: Point = Point::new(20.0, 200.0);

/// A title bar of 40 px with a button in it.
fn bar() -> Ui {
    let enlarge = button(Space::new())
        .width(40)
        .height(40)
        .on_press(Message::Enlarge);
    Simulator::with_size(
        Settings::default(),
        Size::new(400.0, 300.0),
        mouse_area(row![Space::new().width(100).height(40), enlarge]).on_drag(Message::Drag),
    )
}

fn finger(ui: &mut Ui, event: touch::Event) {
    ui.touch_at(event.position());
    let _ = ui.simulate([Event::Touch(event)]);
}

fn down(ui: &mut Ui, id: u64, position: Point) {
    let id = touch::Finger(id);
    finger(ui, touch::Event::FingerPressed { id, position });
}

fn slide(ui: &mut Ui, id: u64, position: Point) {
    let id = touch::Finger(id);
    finger(ui, touch::Event::FingerMoved { id, position });
}

fn lift(ui: &mut Ui, id: u64, position: Point) {
    let id = touch::Finger(id);
    finger(ui, touch::Event::FingerLifted { id, position });
}

fn mouse(ui: &mut Ui, event: mouse::Event) {
    let _ = ui.simulate([Event::Mouse(event)]);
}

/// The mouse goes there, with the button as it is.
fn point(ui: &mut Ui, position: Point) {
    ui.point_at(position);
    mouse(ui, mouse::Event::CursorMoved { position });
}

fn button_down(ui: &mut Ui) {
    mouse(ui, mouse::Event::ButtonPressed(mouse::Button::Left));
}

fn button_up(ui: &mut Ui) {
    mouse(ui, mouse::Event::ButtonReleased(mouse::Button::Left));
}

fn messages(ui: Ui) -> Vec<Message> {
    ui.into_messages().collect()
}

fn right(at: Point, by: f32) -> Point {
    Point::new(at.x + by, at.y)
}

#[test]
fn the_mouse_drags_nothing_after_a_finger_tapped_a_button_in_the_bar() {
    let mut ui = bar();
    down(&mut ui, 0, BUTTON);
    lift(&mut ui, 0, BUTTON);
    point(&mut ui, BAR);
    point(&mut ui, right(BAR, 40.0));
    slide(&mut ui, 0, BAR);
    assert_eq!(messages(ui), [Message::Enlarge]);
}

#[test]
fn an_unsteady_tap_on_the_button_is_a_tap() {
    let mut ui = bar();
    down(&mut ui, 0, BUTTON);
    slide(&mut ui, 0, right(BUTTON, 6.0));
    lift(&mut ui, 0, right(BUTTON, 6.0));
    assert_eq!(messages(ui), [Message::Enlarge]);
}

#[test]
fn a_finger_drags_from_the_bar_and_from_a_button_in_it() {
    for at in [BAR, BUTTON] {
        let mut ui = bar();
        down(&mut ui, 0, at);
        slide(&mut ui, 0, right(at, 12.0));
        slide(&mut ui, 0, right(at, 24.0));
        lift(&mut ui, 0, right(at, 24.0));
        assert_eq!(messages(ui), [Message::Drag]);
    }
}

#[test]
fn only_what_pressed_drags() {
    let mut ui = bar();
    down(&mut ui, 0, BAR);
    slide(&mut ui, 1, right(BAR, 30.0));
    point(&mut ui, right(BAR, 60.0));
    assert_eq!(messages(ui), []);

    let mut ui = bar();
    point(&mut ui, BAR);
    button_down(&mut ui);
    slide(&mut ui, 0, right(BAR, 30.0));
    assert_eq!(messages(ui), []);
}

#[test]
fn a_finger_whose_lift_never_came_leaves_no_drag_to_the_next() {
    let mut ui = bar();
    down(&mut ui, 0, BAR);
    // A drag of someone else took it. The next one, which landed elsewhere, passes over the bar.
    down(&mut ui, 0, BELOW);
    slide(&mut ui, 0, right(BAR, 40.0));
    assert_eq!(messages(ui), []);
}

#[test]
fn the_mouse_drags_nothing_once_let_go_of_outside_the_bar() {
    let mut ui = bar();
    point(&mut ui, BAR);
    button_down(&mut ui);
    ui.point_at(BELOW);
    button_up(&mut ui);
    point(&mut ui, right(BAR, 40.0));
    assert_eq!(messages(ui), []);
}

#[test]
fn the_mouse_drags_nothing_after_something_else_took_its_release() {
    let mut ui = bar();
    point(&mut ui, BAR);
    button_down(&mut ui);
    mouse(&mut ui, mouse::Event::CursorLeft);
    mouse(&mut ui, mouse::Event::CursorEntered);
    point(&mut ui, right(BAR, 40.0));
    assert_eq!(messages(ui), []);
}

#[test]
fn a_quick_mouse_drags_though_its_first_move_leaves_the_bar() {
    let mut ui = bar();
    point(&mut ui, BAR);
    button_down(&mut ui);
    point(&mut ui, BELOW);
    assert_eq!(messages(ui), [Message::Drag]);
}
