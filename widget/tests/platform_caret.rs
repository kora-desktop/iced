//! Where the platform selects text in the focused field, as iOS does, it draws the caret and the
//! selection, and the field draws neither: there is never a second caret.
use iced_test::runtime::user_interface::{Cache, UserInterface};
use iced_widget::core::input_method;
use iced_widget::core::renderer::Headless;
use iced_widget::core::time::Instant;
use iced_widget::core::widget::operation::focusable::focus;
use iced_widget::core::widget::operation::text_input::select_all;
use iced_widget::core::{
    Color, Element, Event, Font, Pixels, Size, Theme, mouse, renderer, window,
};
use iced_widget::text_editor::{self, TextEditor};
use iced_widget::{TextInput, container, text_input};

type Renderer = iced_tiny_skia::Renderer;

const RED: Color = Color::from_rgb(1.0, 0.0, 0.0);

/// How many pixels of the focused `field` are in the colour of its caret and selection.
fn marked<'a>(field: Element<'a, (), Theme, Renderer>, select: bool, platform: bool) -> usize {
    input_method::set_platform_selects(platform);

    let mut renderer = Renderer::new(Font::default(), Pixels(16.0));
    let page = Element::new(container(field).padding(20));
    let mut ui = UserInterface::build(
        page,
        Size::new(200.0, 100.0),
        Cache::default(),
        &mut renderer,
    );
    ui.operate(&renderer, &mut focus::<()>("field".into()));
    if select {
        ui.operate(&renderer, &mut select_all::<()>("field".into()));
    }
    let at = mouse::Cursor::Unavailable;
    let events = [Event::Window(
        window::Event::RedrawRequested(Instant::now()),
    )];
    let _ = ui.update(&events, at, &mut renderer, &mut Vec::new());
    ui.draw(
        &mut renderer,
        &Theme::Light,
        &renderer::Style::default(),
        at,
    );

    let place = input_method_place(&renderer);
    assert_eq!(place.tint, RED, "the platform is told the colour");

    renderer
        .screenshot(Size::new(200, 100), 1.0, Color::WHITE)
        .chunks_exact(4)
        .filter(|pixel| pixel[0] > 200 && pixel[1] < 180 && pixel[2] < 180)
        .count()
}

fn input_method_place(renderer: &Renderer) -> input_method::Place {
    use iced_widget::core::Renderer as _;

    renderer.input_place().expect("the field has the focus")
}

fn line<'a>() -> Element<'a, (), Theme, Renderer> {
    TextInput::new("", "hello")
        .id("field")
        .on_input(|_| ())
        .style(|theme, status| text_input::Style {
            selection: RED,
            ..text_input::default(theme, status)
        })
        .caret_color(RED)
        .into()
}

#[test]
fn a_single_line_field_has_one_caret() {
    assert!(marked(line(), false, false) > 0, "its own");
    assert_eq!(marked(line(), false, true), 0, "the platform's");
}

#[test]
fn a_single_line_field_has_one_selection() {
    assert!(marked(line(), true, false) > 0, "its own");
    assert_eq!(marked(line(), true, true), 0, "the platform's");
}

#[test]
fn an_editor_has_one_caret_and_one_selection() {
    for select in [false, true] {
        let mut content = text_editor::Content::with_text("hello\nworld");
        if select {
            content.perform(text_editor::Action::SelectAll);
        }
        let editor = || {
            TextEditor::new(&content)
                .id("field")
                .on_action(|_| ())
                .style(|theme, status| text_editor::Style {
                    caret: Some(RED),
                    selection: RED,
                    ..text_editor::default(theme, status)
                })
                .into()
        };
        assert!(marked(editor(), false, false) > 0, "its own");
        assert_eq!(marked(editor(), false, true), 0, "the platform's");
    }
}
