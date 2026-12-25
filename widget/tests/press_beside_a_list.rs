//! A press beside an open list closes it, and does nothing to the widget under the press, nor
//! does one that another widget took.
//!
//! Skipped with the `wgpu` feature: it builds the renderer without a backend,
//! so the simulator can't make one.
#![cfg(not(feature = "wgpu"))]
use iced_test::Simulator;
use iced_widget::core::widget::Tree;
use iced_widget::core::{
    Element, Event, Layout, Length, Point, Rectangle, Settings, Shell, Size, Theme, Widget, layout,
    mouse, renderer, touch,
};
use iced_widget::{
    checkbox, container, pick_list, radio, row, slider, text_editor, text_input, toggler,
    vertical_slider,
};

type Renderer = iced_renderer::Renderer;
type View = Element<'static, Message, Theme, Renderer>;

#[derive(Debug, Clone, PartialEq)]
enum Message {
    Picked,
    Closed,
    /// The widget beside the list heard of the press.
    Acted,
}

// On what is small too: a checkbox, and a text editor with the renderer that draws nothing.
const LEFT: Point = Point::new(10.0, 4.0);
const RIGHT: Point = Point::new(110.0, 4.0);

fn list() -> View {
    pick_list(None::<&str>, ["one", "two"], ToString::to_string)
        .on_select(|_| Message::Picked)
        .width(100)
        .into()
}

/// Takes every press, wherever it is.
struct Taker;

impl Widget<Message, Theme, Renderer> for Taker {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(100.0), Length::Fixed(20.0))
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, _: &layout::Limits) -> layout::Node {
        layout::Node::new(Size::new(100.0, 20.0))
    }

    fn update(
        &mut self,
        _: &mut Tree,
        event: &Event,
        _: Layout<'_>,
        _: mouse::Cursor,
        _: &Renderer,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        if let Event::Mouse(mouse::Event::ButtonPressed(_))
        | Event::Touch(touch::Event::FingerPressed { .. }) = event
        {
            shell.capture_event();
        }
    }

    fn draw(
        &self,
        _: &Tree,
        _: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        _: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
    }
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

/// Whether a widget in `view` acts on the last of these `presses`, or on a letter typed after it.
fn acts(view: View, presses: &[Point], by_finger: bool) -> bool {
    let size = Size::new(400.0, 300.0);
    let mut ui = Simulator::with_size(Settings::default(), size, view);
    for at in presses {
        press(&mut ui, *at, by_finger);
    }
    let _ = ui.typewrite("x");

    ui.into_messages().any(|message| message == Message::Acted)
}

/// The widgets that act on a press, 100 px wide.
const WIDGETS: [(&str, fn() -> View); 8] = [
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
            .width(100)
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

#[test]
fn a_press_beside_an_open_list_only_closes_it() {
    for (name, widget) in WIDGETS {
        let boxed = || container(widget()).width(100);
        for by_finger in [false, true] {
            let after = |presses: &[Point]| acts(row![list(), boxed()].into(), presses, by_finger);
            let before = |presses: &[Point]| acts(row![boxed(), list()].into(), presses, by_finger);
            assert!(after(&[RIGHT]), "{name} without a list, finger {by_finger}");
            assert!(before(&[LEFT]), "{name} without a list, finger {by_finger}");
            assert!(
                !after(&[LEFT, RIGHT]),
                "{name} after an open list, finger {by_finger}"
            );
            assert!(
                !before(&[RIGHT, LEFT]),
                "{name} before an open list, finger {by_finger}"
            );
            assert!(
                after(&[LEFT, RIGHT, RIGHT]),
                "{name} once it is closed, finger {by_finger}"
            );
        }
    }
}

#[test]
fn a_press_that_another_widget_took_is_left_alone() {
    for (name, widget) in WIDGETS {
        for by_finger in [false, true] {
            let view = row![Element::new(Taker), container(widget()).width(100)];
            assert!(
                !acts(view.into(), &[RIGHT], by_finger),
                "{name}, finger {by_finger}"
            );
        }
    }
}

#[test]
fn an_open_list_says_when_a_press_beside_it_closes_it() {
    for by_finger in [false, true] {
        let list = pick_list(None::<&str>, ["one", "two"], ToString::to_string)
            .on_select(|_| Message::Picked)
            .on_close(Message::Closed)
            .width(100);
        let mut ui = Simulator::with_size(Settings::default(), Size::new(400.0, 300.0), list);
        press(&mut ui, LEFT, by_finger);
        press(&mut ui, Point::new(300.0, 200.0), by_finger);

        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            [Message::Closed],
            "finger {by_finger}"
        );
    }
}
