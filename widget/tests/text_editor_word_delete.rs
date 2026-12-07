//! Ctrl+Backspace and Ctrl+Delete delete a word of a text editor, with Alt on macOS,
//! as they do in a text input.
//!
//! It needs a renderer with a real editor, which this crate's tests don't build by
//! default, so it returns early without one. Run it like `baseline_alignment`:
//!
//! ```sh
//! ICED_TEST_BACKEND=tiny-skia cargo test -p iced_widget --test text_editor_word_delete \
//!     --features iced_renderer/tiny-skia,iced_renderer/wayland,iced_renderer/x11
//! ```
#![cfg(not(feature = "wgpu"))]
use iced_test::{Simulator, simulator};
use iced_widget::core::keyboard::key::{self, Named};
use iced_widget::core::keyboard::{self, Location, Modifiers};
use iced_widget::core::text::editor::{Cursor, Position};
use iced_widget::core::{Element, Event, Point, Settings, Theme};
use iced_widget::text_editor::{Action, Content, Edit, TextEditor};

type Renderer = iced_renderer::Renderer;

const WORD: Modifiers = if cfg!(target_os = "macos") {
    Modifiers::ALT
} else {
    Modifiers::CTRL
};

/// Whether the renderer draws; the null one this crate builds by default doesn't.
fn draws() -> bool {
    std::any::TypeId::of::<Renderer>() != std::any::TypeId::of::<()>()
}

/// An editor of `text`, its cursor at the byte where `|` is and its selection from there
/// to where `<` is, if anywhere.
fn editor(text: &str) -> Content<Renderer> {
    let at = |mark| {
        let before = &text[..text.find(mark)?].replace(['|', '<'], "");
        let start = before.rfind('\n').map_or(0, |end| end + 1);

        Some(Position {
            line: before.matches('\n').count(),
            column: before.len() - start,
        })
    };

    let mut content = Content::with_text(&text.replace(['|', '<'], ""));
    content.move_to(Cursor {
        position: at('|').expect("a cursor"),
        selection: at('<'),
    });
    content
}

/// What a press of `key` with `modifiers` does to the text of `content`.
fn press(content: &mut Content<Renderer>, key: Named, modifiers: Modifiers) -> String {
    let element: Element<'_, Action, Theme, Renderer> =
        TextEditor::new(content).on_action(|action| action).into();
    let mut ui = Simulator::with_size(Settings::default(), (300.0, 100.0), element);

    // The click focuses the editor. Its action is never performed, so the cursor stays.
    ui.point_at(Point::new(150.0, 20.0));
    let _ = ui.simulate(simulator::click());
    let _ = ui.simulate([Event::Keyboard(keyboard::Event::KeyPressed {
        key: keyboard::Key::Named(key),
        modified_key: keyboard::Key::Named(key),
        physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
        location: Location::Standard,
        modifiers,
        text: None,
        repeat: false,
    })]);

    let edits: Vec<_> = ui.into_messages().filter(Action::is_edit).collect();
    for edit in edits {
        content.perform(edit);
    }

    content.text()
}

#[test]
fn a_word_is_deleted_with_the_modifier() {
    if !draws() {
        return;
    }

    for (text, key, left) in [
        ("one two three|", Named::Backspace, "one two "),
        ("one two |three", Named::Backspace, "one three"),
        ("one t|wo", Named::Backspace, "one wo"),
        ("caf\u{e9} na\u{ef}ve|", Named::Backspace, "caf\u{e9} "),
        ("|one two", Named::Delete, " two"),
        ("one| two three", Named::Delete, "one three"),
        ("on|e two", Named::Delete, "on two"),
        // Before the cursor in the text, which is right of it on screen.
        (
            "\u{5d0}\u{5d1} \u{5d2}\u{5d3}|",
            Named::Backspace,
            "\u{5d0}\u{5d1} ",
        ),
        (
            "|\u{5d0}\u{5d1} \u{5d2}\u{5d3}",
            Named::Delete,
            " \u{5d2}\u{5d3}",
        ),
    ] {
        assert_eq!(press(&mut editor(text), key, WORD), left, "{text}");
    }
}

#[test]
fn a_line_break_is_deleted_alone() {
    if !draws() {
        return;
    }

    assert_eq!(
        press(&mut editor("one two\n|three"), Named::Backspace, WORD),
        "one twothree"
    );
    assert_eq!(
        press(&mut editor("one two|\nthree"), Named::Delete, WORD),
        "one twothree"
    );
}

#[test]
fn a_selection_is_deleted_alone() {
    if !draws() {
        return;
    }

    for key in [Named::Backspace, Named::Delete] {
        assert_eq!(
            press(&mut editor("one <two| three"), key, WORD),
            "one  three"
        );
    }
}

#[test]
fn one_character_is_deleted_without_it() {
    if !draws() {
        return;
    }

    assert_eq!(
        press(
            &mut editor("one two|"),
            Named::Backspace,
            Modifiers::empty()
        ),
        "one tw"
    );
    assert_eq!(
        press(&mut editor("|one two"), Named::Delete, Modifiers::empty()),
        "ne two"
    );
}

#[test]
fn a_deleted_word_comes_back_whole() {
    if !draws() {
        return;
    }

    let mut content = editor("one two|");
    let _ = press(&mut content, Named::Backspace, WORD);
    content.perform(Action::Edit(Edit::Undo));

    assert_eq!(content.text(), "one two");
}
