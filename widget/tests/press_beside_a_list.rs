//! A press beside an open list closes it, and does nothing to the widget under the press.
//!
//! Skipped with the `wgpu` feature: it builds the renderer without a backend,
//! so the simulator can't make one.
#![cfg(not(feature = "wgpu"))]
use iced_test::Simulator;
use iced_widget::core::{Element, Event, Point, Settings, Size, Theme, mouse, touch};
use iced_widget::{
    checkbox, pick_list, radio, row, slider, text_editor, text_input, toggler, vertical_slider,
};

type Renderer = iced_renderer::Renderer;
type View = Element<'static, Message, Theme, Renderer>;

#[derive(Debug, Clone, PartialEq)]
enum Message {
    Picked,
    /// The widget beside the list heard of the press.
    Acted,
}

const LIST: Point = Point::new(50.0, 10.0);
const BESIDE: Point = Point::new(110.0, 10.0);

fn list() -> View {
    pick_list(None::<&str>, ["one", "two"], ToString::to_string)
        .on_select(|_| Message::Picked)
        .width(100)
        .into()
}

fn press(ui: &mut Simulator<'static, Message, Theme, Renderer>, at: Point, by_finger: bool) {
    let events = if by_finger {
        let id = touch::Finger(0);
        ui.touch_at(at);
        [
            Event::Touch(touch::Event::FingerPressed { id, position: at }),
            Event::Touch(touch::Event::FingerLifted { id, position: at }),
        ]
    } else {
        ui.point_at(at);
        [
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ]
    };
    for event in events {
        let _ = ui.simulate([event]);
    }
}

/// Whether `beside` acts on a press on it, or on a letter typed after that, next to a list that
/// `is_open`.
fn acts(beside: View, is_open: bool, by_finger: bool) -> bool {
    let size = Size::new(400.0, 300.0);
    let mut ui = Simulator::with_size(Settings::default(), size, row![list(), beside]);
    if is_open {
        press(&mut ui, LIST, by_finger);
    }
    press(&mut ui, BESIDE, by_finger);
    let _ = ui.typewrite("x");

    ui.into_messages().any(|message| message == Message::Acted)
}

#[test]
fn a_press_beside_an_open_list_only_closes_it() {
    let widgets: [(&str, fn() -> View); 8] = [
        ("checkbox", || {
            checkbox(false).on_toggle(|_| Message::Acted).into()
        }),
        ("radio", || radio("one", 1, None, |_| Message::Acted).into()),
        ("toggler", || {
            toggler(false).on_toggle(|_| Message::Acted).into()
        }),
        ("text input", || {
            text_input("", "").on_input(|_| Message::Acted).into()
        }),
        ("text editor", || {
            let content = Box::leak(Box::new(text_editor::Content::new()));
            text_editor(content).on_action(|_| Message::Acted).into()
        }),
        ("slider", || {
            slider(0.0..=1.0, 1.0, |_| Message::Acted).into()
        }),
        ("vertical slider", || {
            vertical_slider(0.0..=1.0, 0.0, |_| Message::Acted)
                .width(40)
                .into()
        }),
        ("another list", || {
            pick_list(None::<&str>, ["one", "two"], ToString::to_string)
                .on_select(|_| Message::Picked)
                .on_open(Message::Acted)
                .width(100)
                .into()
        }),
    ];

    for (name, widget) in widgets {
        for by_finger in [false, true] {
            assert!(
                acts(widget(), false, by_finger),
                "{name} without a list, finger {by_finger}"
            );
            assert!(
                !acts(widget(), true, by_finger),
                "{name} beside an open one, finger {by_finger}"
            );
        }
    }
}
