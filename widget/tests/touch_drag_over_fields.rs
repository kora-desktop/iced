//! A finger's drag that starts on a field scrolls the page around it, unless the field's
//! own text can move that way: then it moves the text, and only that, until the finger lifts.
use iced_test::runtime::{
    UserInterface,
    user_interface::{Cache, State},
};
use iced_tiny_skia::Renderer;
use iced_widget::core::animation::SmoothScroll;
use iced_widget::core::input_method::InputMethod;
use iced_widget::core::renderer::Headless;
use iced_widget::core::time::Instant;
use iced_widget::core::touch::{self, Finger};
use iced_widget::core::{Element, Event, Font, Length, Point, Size, Theme, Vector, mouse, window};
use iced_widget::scrollable::{Direction, Scrollbar};
use iced_widget::text_editor::{Action, Content, TextEditor};
use iced_widget::{column, scrollable, space, text_input};

const PAGE: Size = Size::new(400.0, 400.0);
/// Where a finger lands on the fields, before the page scrolls.
const EDITOR: Point = Point::new(150.0, 250.0);
const INPUT: Point = Point::new(150.0, 315.0);

const UP: Vector = Vector::new(0.0, -60.0);
const DOWN: Vector = Vector::new(0.0, 60.0);
const LEFT: Vector = Vector::new(-60.0, 0.0);
const RIGHT: Vector = Vector::new(60.0, 0.0);

#[derive(Clone)]
enum Message {
    Edit(Action),
    Typed,
    Scrolled(Vector),
}

/// A page that scrolls both ways, with a 100px editor and a 200px input on it.
struct Page {
    content: Content<Renderer>,
    value: String,
    actions: Vec<Action>,
    offset: Vector,
    /// Where the focused field has its caret on the screen.
    caret: Option<f32>,
    cache: Cache,
    renderer: Renderer,
}

impl Page {
    fn new(text: &str, value: &str) -> Self {
        SmoothScroll::set_instant(true);

        let renderer = iced_test::futures::futures::executor::block_on(
            <Renderer as Headless>::new(Font::DEFAULT, 16.into(), Some("tiny-skia")),
        )
        .expect("a headless renderer");

        let mut page = Self {
            content: Content::with_text(text),
            value: value.to_owned(),
            actions: Vec::new(),
            offset: Vector::ZERO,
            caret: None,
            cache: Cache::default(),
            renderer,
        };
        page.redraw();
        page
    }

    fn send(&mut self, event: Event, at: Point) {
        let view: Element<'_, Message, Theme, Renderer> = scrollable(
            column![
                space::vertical().height(200),
                TextEditor::new(&self.content)
                    .height(100)
                    .on_action(Message::Edit),
                text_input("", &self.value)
                    .width(200)
                    .on_input(|_| Message::Typed),
                space::vertical().height(2000),
            ]
            .width(2000),
        )
        .direction(Direction::Both {
            vertical: Scrollbar::default(),
            horizontal: Scrollbar::default(),
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .on_scroll(|viewport| {
            let offset = viewport.absolute_offset();
            Message::Scrolled(Vector::new(offset.x, offset.y))
        })
        .into();

        let mut ui = UserInterface::build(
            view,
            PAGE,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut messages = Vec::new();
        let (state, _) = ui.update(
            &[event],
            mouse::Cursor::Available(at),
            &mut self.renderer,
            &mut messages,
        );
        if let State::Updated { input_method, .. } = state {
            self.caret = match input_method {
                InputMethod::Enabled { cursor, .. } => Some(cursor.x),
                InputMethod::Disabled => None,
            };
        }
        self.cache = ui.into_cache();

        for message in messages {
            match message {
                Message::Edit(action) => {
                    self.content.perform(action.clone());
                    self.actions.push(action);
                }
                Message::Typed => {}
                Message::Scrolled(offset) => self.offset = offset,
            }
        }
    }

    fn redraw(&mut self) {
        let now = Event::Window(window::Event::RedrawRequested(Instant::now()));
        self.send(now, Point::ORIGIN);
    }

    fn touch(&mut self, at: Point, event: fn(Finger, Point) -> touch::Event) {
        self.send(Event::Touch(event(Finger(1), at)), at);
    }

    fn press(&mut self, at: Point) {
        self.touch(at, |id, position| touch::Event::FingerPressed {
            id,
            position,
        });
    }

    fn move_to(&mut self, at: Point) {
        self.touch(at, |id, position| touch::Event::FingerMoved {
            id,
            position,
        });
    }

    fn lift(&mut self, at: Point) {
        self.touch(at, |id, position| touch::Event::FingerLifted {
            id,
            position,
        });
        self.redraw();
    }

    /// Goes `by` from `at` in steps as small as a screen tells them, and returns how far that
    /// moved the page and how many lines it scrolled the text.
    fn moves(&mut self, at: Point, by: Vector) -> (Vector, i32) {
        let (offset, lines) = (self.offset, self.lines());
        for step in 1..=20 {
            self.move_to(at + by * (step as f32 / 20.0));
        }
        (self.offset - offset, self.lines() - lines)
    }

    fn drag(&mut self, at: Point, by: Vector) -> (Vector, i32) {
        self.press(at);
        let moved = self.moves(at, by);
        self.lift(at + by);
        moved
    }

    fn lines(&self) -> i32 {
        self.actions
            .iter()
            .map(|action| match action {
                Action::Scroll { lines } => *lines,
                _ => 0,
            })
            .sum()
    }
}

/// More lines than the editor shows.
fn long() -> String {
    "line\n".repeat(40)
}

/// More words than the input shows.
fn wide() -> String {
    "words ".repeat(60)
}

#[test]
fn a_text_that_fits_leaves_the_drag_to_the_page() {
    for text in ["", "a line that fits"] {
        let mut page = Page::new(text, "");

        assert_eq!(page.drag(EDITOR, UP), (Vector::new(0.0, 60.0), 0));
        let editor = EDITOR - page.offset;
        assert_eq!(page.drag(editor, DOWN), (Vector::new(0.0, -60.0), 0));
        assert_eq!(page.actions, [], "{text:?}");
    }
}

#[test]
fn a_text_with_more_to_show_takes_the_drag() {
    let mut page = Page::new(&long(), "");

    let (moved, lines) = page.drag(EDITOR, UP);
    assert_eq!(moved, Vector::ZERO, "not even before the drag is one");
    assert!(lines > 0);

    let (moved, back) = page.drag(EDITOR, DOWN);
    assert_eq!((moved, back), (Vector::ZERO, -lines));
}

#[test]
fn a_text_at_its_end_leaves_the_next_drag_to_the_page() {
    let mut page = Page::new(&long(), "");

    // At its top already.
    page.press(EDITOR);
    let _ = page.moves(EDITOR, DOWN);
    assert_eq!(page.lines(), 0);
    page.lift(EDITOR + DOWN);

    // One drag goes past the end of the text: the page stays.
    page.press(EDITOR);
    let (moved, lines) = page.moves(EDITOR, UP * 20.0);
    assert!(lines > 30, "{lines}");
    assert_eq!(moved, Vector::ZERO);
    page.lift(EDITOR + UP * 20.0);

    assert_eq!(page.drag(EDITOR, UP), (Vector::new(0.0, 60.0), 0));
    // And back up, the text goes first.
    let editor = EDITOR - page.offset;
    let (moved, lines) = page.drag(editor, DOWN);
    assert_eq!(moved, Vector::ZERO);
    assert!(lines < 0);
}

#[test]
fn a_drag_the_page_has_stays_the_pages() {
    let mut page = Page::new(&long(), "");

    // Down, where the text has nowhere to go, then up past where it began.
    page.press(EDITOR);
    let _ = page.moves(EDITOR, DOWN);
    let (moved, lines) = page.moves(EDITOR + DOWN, UP * 2.0);
    assert!(moved.y > 0.0, "{moved:?}");
    assert_eq!(lines, 0);
}

#[test]
fn a_sideways_drag_over_an_editor_is_the_pages() {
    let mut page = Page::new(&long(), "");

    assert_eq!(page.drag(EDITOR, LEFT), (Vector::new(60.0, 0.0), 0));
}

#[test]
fn no_drag_selects_or_moves_the_caret() {
    for (text, by) in [
        (long(), UP),
        (long(), DOWN),
        (long(), LEFT),
        (String::new(), UP),
    ] {
        let mut page = Page::new(&text, "");
        let _ = page.drag(EDITOR, by);

        let other = page
            .actions
            .iter()
            .find(|action| !matches!(action, Action::Scroll { .. }));
        assert_eq!(other, None, "{by:?}");
        assert_eq!(page.caret, None, "{by:?}");
    }
}

#[test]
fn a_tap_still_places_the_caret() {
    let mut page = Page::new("hello", "");

    page.press(EDITOR);
    page.move_to(EDITOR + Vector::new(2.0, -3.0));
    page.lift(EDITOR);

    assert!(matches!(page.actions[..], [Action::Click(_)]));
    assert!(page.caret.is_some());
}

#[test]
fn an_input_leaves_up_and_down_to_the_page() {
    for value in [String::new(), wide()] {
        let mut page = Page::new("", &value);

        assert_eq!(page.drag(INPUT, UP).0, Vector::new(0.0, 60.0));
        assert_eq!(page.caret, None, "it has no focus");
    }
}

#[test]
fn an_input_that_shows_all_its_text_leaves_sideways_to_the_page() {
    let mut page = Page::new("", "words");

    assert_eq!(page.drag(INPUT, LEFT).0, Vector::new(60.0, 0.0));
}

#[test]
fn an_input_with_more_text_moves_it_sideways_under_the_finger() {
    let mut page = Page::new("", &wide());
    page.press(INPUT);
    page.lift(INPUT);
    let caret = page.caret.expect("a tap focuses it");

    // At its start, there is nothing to the left of it.
    assert_eq!(page.drag(INPUT, LEFT).0, Vector::ZERO);
    assert_eq!(
        page.caret,
        Some(caret - 60.0),
        "the text went with the finger"
    );
    assert_eq!(page.drag(INPUT, RIGHT).0, Vector::ZERO);
    assert_eq!(page.caret, Some(caret));

    // Past the end in one drag the page stays, and takes the next.
    assert_eq!(page.drag(INPUT, LEFT * 100.0).0, Vector::ZERO);
    assert_eq!(page.drag(INPUT, LEFT).0, Vector::new(60.0, 0.0));
}

#[test]
fn a_text_turns_with_the_finger_at_its_start() {
    let mut page = Page::new("", &wide());
    page.press(INPUT);
    page.lift(INPUT);
    let caret = page.caret.expect("a tap focuses it");

    page.press(INPUT);
    let _ = page.moves(INPUT, LEFT);
    // Back past the start by as much, then left again: the text goes at once.
    let _ = page.moves(INPUT + LEFT, RIGHT * 2.0);
    let _ = page.moves(INPUT + RIGHT, LEFT);
    page.lift(INPUT);

    assert_eq!(page.caret, Some(caret - 60.0));
}

#[test]
fn a_tap_in_a_dragged_text_goes_where_the_finger_is() {
    let mut page = Page::new("", &wide());
    let _ = page.drag(INPUT, LEFT * 3.0);

    page.press(INPUT);
    page.lift(INPUT);

    let caret = page.caret.expect("a tap focuses it");
    assert!((caret - INPUT.x).abs() < 10.0, "{caret}");
}
