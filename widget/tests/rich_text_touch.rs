//! A finger opens a link in rich text as in a phone's browser: with a tap, and with nothing else.
use iced_test::Simulator;
use iced_widget::core::time::{Duration, Instant};
use iced_widget::core::{
    Element, Event, Pixels, Point, Settings, Size, Theme, Vector, touch, window,
};
use iced_widget::{Space, button, column, mouse_area, rich_text, scrollable, span};

use std::thread::sleep;

type Renderer = iced_tiny_skia::Renderer;
type Page<'a> = Element<'a, Message, Theme, Renderer>;
type Ui<'a> = Simulator<'a, Message, Theme, Renderer>;

/// Longer than a tap, as a long press is.
const HELD: Duration = Duration::from_millis(550);

/// The height of the line the links are on.
const LINE: f32 = 40.0;

/// On the first link of the text at the top of the window, and further along it.
const LINK: Point = Point::new(20.0, 20.0);
const ALONG: Point = Point::new(27.0, 20.0);

/// On the second link, which the first one touches.
const NEXT: Point = Point::new(180.0, 20.0);

/// In the window, on no text.
const BESIDE: Point = Point::new(350.0, 250.0);

#[derive(Debug, Clone, PartialEq)]
enum Message {
    Opened(&'static str),
    Pressed,
    Held,
    Scrolled(f32),
}

use Message::{Held, Opened, Pressed, Scrolled};

/// Two links beside each other.
fn links<'a>() -> Page<'a> {
    rich_text![
        span("mmmmmmmmmm").link("first"),
        span("mmmmmmmmmm").link("second"),
    ]
    .size(16)
    .line_height(Pixels(LINE))
    .on_link_click(Opened)
    .into()
}

/// A list that scrolls, with the links at its top.
fn list<'a>() -> Page<'a> {
    scrollable(column![links(), Space::new().height(1000)].width(400))
        .height(300)
        .on_scroll(|viewport| Scrolled(viewport.absolute_offset().y))
        .into()
}

fn show(page: Page<'_>) -> Ui<'_> {
    Simulator::with_size(Settings::default(), Size::new(400.0, 300.0), page)
}

/// Sends each event by itself, with the cursor at its finger, as the shell sets it.
fn touches(ui: &mut Ui<'_>, events: impl IntoIterator<Item = touch::Event>) {
    for event in events {
        ui.touch_at(event.position());
        let _ = ui.simulate([Event::Touch(event)]);
    }
}

fn press(finger: u64, position: Point) -> touch::Event {
    let id = touch::Finger(finger);
    touch::Event::FingerPressed { id, position }
}

fn moved(finger: u64, position: Point) -> touch::Event {
    let id = touch::Finger(finger);
    touch::Event::FingerMoved { id, position }
}

fn lift(finger: u64, position: Point) -> touch::Event {
    let id = touch::Finger(finger);
    touch::Event::FingerLifted { id, position }
}

fn lost(finger: u64, position: Point) -> touch::Event {
    let id = touch::Finger(finger);
    touch::Event::FingerLost { id, position }
}

fn tap(finger: u64, at: Point) -> [touch::Event; 2] {
    [press(finger, at), lift(finger, at)]
}

fn messages(ui: Ui<'_>) -> Vec<Message> {
    ui.into_messages().collect()
}

/// What `events` lead to on the links, and that a tap after them opens the second one.
fn says(events: impl IntoIterator<Item = touch::Event>) -> Vec<Message> {
    let mut ui = show(links());
    touches(&mut ui, events);
    touches(&mut ui, tap(0, NEXT));

    let mut messages = messages(ui);
    assert_eq!(messages.pop(), Some(Opened("second")), "a later tap");
    messages
}

#[test]
fn a_tap_opens_the_link_under_it() {
    assert_eq!(says(tap(0, LINK)), [Opened("first")]);
    assert_eq!(says(tap(0, BESIDE)), []);
}

#[test]
fn a_tap_may_drift_a_little() {
    let drifts = [press(0, LINK), moved(0, ALONG), lift(0, ALONG)];

    assert_eq!(says(drifts), [Opened("first")]);
}

#[test]
fn a_finger_that_moves_on_opens_nothing() {
    let far = LINK + Vector::new(9.0, 0.0);

    assert_eq!(says([press(0, LINK), moved(0, far), lift(0, far)]), []);
    assert_eq!(says([press(0, LINK), lift(0, far)]), []);
    // Nor when it comes back.
    assert_eq!(
        says([press(0, LINK), moved(0, far), moved(0, LINK), lift(0, LINK)]),
        []
    );
}

#[test]
fn a_finger_that_drifts_onto_the_next_link_opens_neither() {
    let next = (0..400)
        .map(|x| Point::new(x as f32, LINK.y))
        .find(|at| says(tap(0, *at)) == [Opened("second")])
        .expect("where the second link begins");
    let first = next - Vector::new(3.0, 0.0);

    assert_eq!(says(tap(0, first)), [Opened("first")]);
    assert_eq!(says([press(0, first), lift(0, next)]), []);
}

#[test]
fn a_drag_from_a_link_scrolls_the_list_and_opens_nothing() {
    let up = |by| Point::new(LINK.x, LINK.y - by);
    let mut ui = show(list());

    touches(&mut ui, [press(0, LINK)]);
    touches(&mut ui, [5.0, 10.0, 15.0].map(|by| moved(0, up(by))));
    touches(&mut ui, [lift(0, up(15.0))]);

    assert_eq!(
        messages(ui),
        [Scrolled(5.0), Scrolled(10.0), Scrolled(15.0)]
    );
}

#[test]
fn a_tap_in_a_list_opens_a_link() {
    let mut ui = show(list());

    touches(&mut ui, tap(0, LINK));

    assert_eq!(messages(ui), [Opened("first")]);
}

#[test]
fn a_long_press_opens_the_menu_and_not_the_link() {
    let mut ui = show(mouse_area(links()).on_right_press(Held).into());

    touches(&mut ui, [press(0, LINK)]);
    sleep(HELD);
    let _ = ui.simulate([Event::Window(
        window::Event::RedrawRequested(Instant::now()),
    )]);
    touches(&mut ui, [lift(0, LINK)]);

    assert_eq!(messages(ui), [Held]);
}

#[test]
fn a_lost_finger_opens_nothing() {
    assert_eq!(says([press(0, LINK), lost(0, LINK)]), []);
}

#[test]
fn two_fingers_open_nothing() {
    // The second one on the same link, on another one, and beside the text.
    for second in [ALONG, NEXT, BESIDE] {
        let press = [press(0, LINK), press(1, second)];

        for lift in [
            [lift(0, LINK), lift(1, second)],
            [lift(1, second), lift(0, LINK)],
        ] {
            assert_eq!(
                says(press.into_iter().chain(lift)),
                [],
                "{second:?} {lift:?}"
            );
        }
    }
}

#[test]
fn a_second_finger_opens_nothing_beside_one_that_scrolls() {
    let mut ui = show(links());

    touches(&mut ui, [press(0, BESIDE)]);
    sleep(HELD);
    touches(&mut ui, [moved(0, BESIDE - Vector::new(0.0, 30.0))]);
    touches(&mut ui, tap(1, LINK));

    assert_eq!(messages(ui), []);
}

#[test]
fn a_finger_whose_lift_went_elsewhere_does_not_keep_links_shut() {
    let mut ui = show(links());

    touches(&mut ui, [press(0, BESIDE)]);
    sleep(HELD);
    touches(&mut ui, tap(1, LINK));

    assert_eq!(messages(ui), [Opened("first")]);
}

#[test]
fn a_second_finger_opens_nothing_when_the_first_was_only_still() {
    let mut ui = show(links());

    touches(&mut ui, [press(0, BESIDE)]);
    sleep(HELD);
    touches(&mut ui, [press(1, LINK), moved(0, BESIDE), lift(1, LINK)]);

    assert_eq!(messages(ui), []);
}

#[test]
fn a_tap_on_a_link_in_a_button_is_the_links_alone() {
    let inside = button(links()).padding(0).on_press(Pressed);
    let below = button(Space::new().width(100).height(LINE))
        .padding(0)
        .on_press(Held);
    let mut ui = show(column![inside, below].into());

    touches(&mut ui, tap(0, LINK));
    touches(&mut ui, tap(0, LINK + Vector::new(0.0, LINE)));

    assert_eq!(messages(ui), [Opened("first"), Held]);
}
