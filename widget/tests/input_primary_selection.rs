//! Text selected in a text input or a text editor becomes the primary selection
//! once the gesture ends, so other programs on Linux can read it. A password
//! field never publishes its text.
//!
//! They need a renderer that measures text, which this crate's tests don't build by
//! default, so they return early without one. Run them with:
//!
//! ```sh
//! ICED_TEST_BACKEND=tiny-skia cargo test -p iced_widget --test input_primary_selection \
//!     --features iced_renderer/tiny-skia,iced_renderer/wayland,iced_renderer/x11
//! ```
#![cfg(not(feature = "wgpu"))]
use iced_test::{Simulator, simulator};
use iced_widget::core::keyboard::{self, Modifiers};
use iced_widget::core::{Element, Event, Point, Theme, mouse};
use iced_widget::text_editor::{self, Content};
use iced_widget::{column, container, text_editor as editor, text_input};

type Renderer = iced_renderer::Renderer;
type Ui<'a> = Simulator<'a, Message, Theme, Renderer>;

/// Whether the renderer measures text; the null one this crate builds by default doesn't.
fn measures_text() -> bool {
    std::any::TypeId::of::<Renderer>() != std::any::TypeId::of::<()>()
}

#[derive(Debug, Clone)]
enum Message {
    Input(String),
    Edit(text_editor::Action),
}

fn input<'a>(value: &'a str, secure: bool) -> Element<'a, Message, Theme, Renderer> {
    container(
        text_input("", value)
            .on_input(Message::Input)
            .secure(secure),
    )
    .height(40)
    .into()
}

fn press(ui: &mut Ui<'_>, at: Point) {
    ui.point_at(at);
    let _ = ui.simulate([
        Event::Mouse(mouse::Event::CursorMoved { position: at }),
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
    ]);
}

fn release(ui: &mut Ui<'_>) {
    let _ = ui.simulate([Event::Mouse(mouse::Event::ButtonReleased(
        mouse::Button::Left,
    ))]);
}

fn drag(ui: &mut Ui<'_>, from: Point, to: Point) {
    press(ui, from);
    ui.point_at(to);
    let _ = ui.simulate([Event::Mouse(mouse::Event::CursorMoved { position: to })]);
}

/// Ctrl+A (Cmd+A on macOS), pressed and then let go.
fn select_all(ui: &mut Ui<'_>) {
    let key = keyboard::Key::Character("a".into());
    let mut press = simulator::press_key(key.clone(), None);

    if let Event::Keyboard(keyboard::Event::KeyPressed { modifiers, .. }) = &mut press {
        *modifiers = Modifiers::COMMAND;
    }

    let _ = ui.simulate([
        Event::Keyboard(keyboard::Event::ModifiersChanged(Modifiers::COMMAND)),
        press,
    ]);
    let _ = ui.simulate([simulator::release_key(key)]);
}

#[test]
fn a_finished_drag_in_a_text_input_becomes_the_primary_selection() {
    if !measures_text() {
        return;
    }

    let mut ui = Simulator::new(input("Hello world", false));

    drag(&mut ui, Point::new(2.0, 20.0), Point::new(1000.0, 20.0));
    assert_eq!(ui.primary_selection(), None, "not while the drag goes on");

    release(&mut ui);
    assert_eq!(ui.primary_selection(), Some("Hello world"));
    assert_eq!(ui.clipboard(), None, "the clipboard is left alone");
}

#[test]
fn select_all_in_a_text_input_becomes_the_primary_selection() {
    if !measures_text() {
        return;
    }

    let mut ui = Simulator::new(input("Hello world", false));

    press(&mut ui, Point::new(2.0, 20.0));
    release(&mut ui);
    select_all(&mut ui);

    assert_eq!(ui.primary_selection(), Some("Hello world"));
}

#[test]
fn a_password_field_never_publishes_its_text() {
    if !measures_text() {
        return;
    }

    let mut ui = Simulator::new(column![input("hunter2", true)]);

    drag(&mut ui, Point::new(2.0, 20.0), Point::new(1000.0, 20.0));
    release(&mut ui);
    select_all(&mut ui);

    assert_eq!(ui.primary_selection(), None);
}

#[test]
fn a_text_editor_publishes_its_selection_when_the_press_ends() {
    if !measures_text() {
        return;
    }

    // The editor hands its actions to the app, which performs them; this one
    // performs none, so the selection made beforehand stays.
    let mut content = Content::with_text("Hello world");
    content.perform(text_editor::Action::SelectAll);
    let mut ui = Simulator::new(container(editor(&content).on_action(Message::Edit)).height(80));

    press(&mut ui, Point::new(2.0, 10.0));
    assert_eq!(ui.primary_selection(), None);

    release(&mut ui);
    assert_eq!(ui.primary_selection(), Some("Hello world"));
}
