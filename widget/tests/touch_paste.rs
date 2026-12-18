//! Where the widgets select text themselves, as on Android, a hold in an empty field opens a toolbar
//! that pastes.
use iced_test::runtime::user_interface::{Cache, State, UserInterface};
use iced_widget::core::time::{Duration, Instant};
use iced_widget::core::{Element, Event, Font, Pixels, Point, Size, Theme, mouse, touch, window};
use iced_widget::text_editor::touch_selection::LONG_PRESS;
use iced_widget::text_editor::{Content, TextEditor};
use iced_widget::{TextInput, container};

type Renderer = iced_tiny_skia::Renderer;

const SIZE: Size = Size::new(400.0, 400.0);

/// Whether a tap at `item` asks for the clipboard after a finger was down in `field` for `held`.
fn pastes(field: Element<'_, (), Theme, Renderer>, held: Duration, item: Point) -> bool {
    let mut renderer = Renderer::new(Font::default(), Pixels(16.0));
    let page = Element::new(container(field).padding(150));
    let mut ui = UserInterface::build(page, SIZE, Cache::default(), &mut renderer);

    let touch = |down: bool, position: Point| {
        let id = touch::Finger(0);
        Event::Touch(if down {
            touch::Event::FingerPressed { id, position }
        } else {
            touch::Event::FingerLifted { id, position }
        })
    };
    let at = Point::new(170.0, 160.0);
    let steps = [
        (touch(true, at), at),
        (
            Event::Window(window::Event::RedrawRequested(Instant::now() + held)),
            at,
        ),
        (touch(false, at), at),
        (touch(true, item), item),
        (touch(false, item), item),
    ];

    steps.into_iter().any(|(event, at)| {
        let cursor = mouse::Cursor::Available(at);
        let (state, _) = ui.update(&[event], cursor, &mut renderer, &mut Vec::new());
        matches!(state, State::Updated { clipboard, .. } if !clipboard.reads.is_empty())
    })
}

/// Whether the toolbar is somewhere around the field.
fn offers_paste<'a>(field: impl Fn() -> Element<'a, (), Theme, Renderer>, held: Duration) -> bool {
    (80..240).step_by(8).any(|y| {
        (40..240)
            .step_by(16)
            .any(|x| pastes(field(), held, Point::new(x as f32, y as f32)))
    })
}

#[test]
fn a_hold_in_an_empty_field_offers_paste() {
    let content = Content::new();
    let line = || TextInput::new("", "").on_input(|_| ()).into();
    let editor = || TextEditor::new(&content).on_action(|_| ()).into();

    let held = LONG_PRESS + Duration::from_millis(100);
    assert!(offers_paste(line, held));
    assert!(offers_paste(editor, held));
    assert!(!offers_paste(line, Duration::ZERO), "a tap opens none");
}
