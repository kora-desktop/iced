//! In a page that scrolls, a text editor takes the wheel only while its own text
//! can move that way, as in a browser. A text input never does.
use iced_test::runtime::{UserInterface, user_interface::Cache};
use iced_tiny_skia::Renderer;
use iced_widget::core::animation::SmoothScroll;
use iced_widget::core::keyboard::{self, Modifiers};
use iced_widget::core::mouse::ScrollDelta::{self, Lines, Pixels};
use iced_widget::core::renderer::Headless;
use iced_widget::core::time::Duration;
use iced_widget::core::{Element, Event, Font, Length, Point, Size, Theme, Vector, mouse};
use iced_widget::scrollable::{Direction, Scrollbar};
use iced_widget::text_editor::{Action, Content, TextEditor};
use iced_widget::{column, scrollable, space, text_input};

const DOWN: ScrollDelta = Lines { x: 0.0, y: -1.0 };
const UP: ScrollDelta = Lines { x: 0.0, y: 1.0 };
const SWIPE_DOWN: ScrollDelta = Pixels { x: 0.0, y: -40.0 };
const SWIPE_UP: ScrollDelta = Pixels { x: 0.0, y: 40.0 };

/// The page's size, and where its fields are before it scrolls.
const PAGE: Size = Size::new(400.0, 400.0);
const ABOVE: Point = Point::new(50.0, 100.0);
const EDITOR: Point = Point::new(50.0, 250.0);
const INPUT: Point = Point::new(50.0, 315.0);

/// More lines than the editor shows.
static LONG: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| "line\n".repeat(40));

#[derive(Clone)]
enum Message {
    Edit(Action),
    Typed,
    Scrolled(Vector),
}

/// A page that scrolls both ways, with a 100px editor and an input on it, drawn
/// again after each event as an app's is.
struct Page {
    content: Content<Renderer>,
    /// The lines the editor was asked to scroll.
    lines: i32,
    offset: Vector,
    cursor: Point,
    cache: Cache,
    renderer: Renderer,
    /// How far the page goes on under its fields.
    below: u32,
    /// Whether the page scrolls sideways too.
    is_sideways: bool,
}

impl Page {
    fn new(text: &str) -> Self {
        SmoothScroll::set_instant(true);

        let renderer = iced_test::futures::futures::executor::block_on(
            <Renderer as Headless>::new(Font::DEFAULT, 16.into(), Some("tiny-skia")),
        )
        .expect("a headless renderer");

        let mut page = Self {
            content: Content::with_text(text),
            lines: 0,
            offset: Vector::ZERO,
            cursor: EDITOR,
            cache: Cache::default(),
            renderer,
            below: 2000,
            is_sideways: true,
        };
        // The first event finds the text laid out.
        page.rest();
        page
    }

    fn send(&mut self, event: Event) {
        let view: Element<'_, Message, Theme, Renderer> = scrollable(
            column![
                space::vertical().height(200),
                TextEditor::new(&self.content)
                    .height(100)
                    .on_action(Message::Edit),
                text_input("", "words").on_input(|_| Message::Typed),
                space::vertical().height(self.below),
            ]
            .width(2000),
        )
        .direction(if self.is_sideways {
            Direction::Both {
                vertical: Scrollbar::default(),
                horizontal: Scrollbar::default(),
            }
        } else {
            Direction::Vertical(Scrollbar::default())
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
        let _ = ui.update(
            &[event],
            mouse::Cursor::Available(self.cursor),
            &mut self.renderer,
            &mut messages,
        );
        self.cache = ui.into_cache();

        for message in messages {
            match message {
                Message::Edit(action) => {
                    if let Action::Scroll { lines } = action {
                        self.lines += lines;
                    }
                    self.content.perform(action);
                }
                Message::Typed => {}
                Message::Scrolled(offset) => self.offset = offset,
            }
        }
    }

    /// Turns the wheel, and returns how far that moved the page.
    fn wheel(&mut self, delta: ScrollDelta) -> Vector {
        let before = self.offset;
        self.send(Event::Mouse(mouse::Event::WheelScrolled { delta }));
        self.offset - before
    }

    /// Ends the scroll under way, as a pause does.
    fn rest(&mut self) {
        self.send(Event::Mouse(mouse::Event::CursorLeft));
    }

    /// Scrolls the text to its end, and ends that scroll.
    fn scroll_to_the_end(&mut self) {
        for _ in 0..60 {
            assert_eq!(self.wheel(DOWN), Vector::ZERO);
        }
        self.rest();
    }
}

#[test]
fn an_editor_with_nothing_to_scroll_leaves_the_wheel_to_the_page() {
    for text in ["", "a line that fits"] {
        for (down, up) in [(DOWN, UP), (SWIPE_DOWN, SWIPE_UP)] {
            let mut page = Page::new(text);

            assert!(page.wheel(down).y > 0.0, "{text:?} {down:?}");
            page.rest();
            assert!(page.wheel(up).y < 0.0, "{text:?} {up:?}");
            assert_eq!(page.lines, 0);
        }
    }
}

#[test]
fn an_editor_takes_the_wheel_while_its_text_can_move() {
    for (down, up) in [(DOWN, UP), (SWIPE_DOWN, SWIPE_UP)] {
        let mut page = Page::new(&LONG);

        assert_eq!(page.wheel(down), Vector::ZERO);
        assert!(page.lines > 0);
        page.rest();
        assert_eq!(page.wheel(up), Vector::ZERO);
        assert_eq!(page.lines, 0);
    }
}

#[test]
fn an_editor_scrolled_to_an_end_leaves_the_wheel_to_the_page() {
    for (down, up) in [(DOWN, UP), (SWIPE_DOWN, SWIPE_UP)] {
        let mut page = Page::new(&LONG);

        page.scroll_to_the_end();
        assert_eq!(page.offset, Vector::ZERO);
        let at_the_end = page.lines;
        assert!(page.wheel(down).y > 0.0, "{down:?} at the end");
        assert_eq!(page.lines, at_the_end);

        // The other way, the text moves again.
        page.rest();
        page.cursor = EDITOR - page.offset;
        assert_eq!(page.wheel(up), Vector::ZERO);
        assert!(page.lines < at_the_end);

        let mut page = Page::new(&LONG);
        page.cursor = ABOVE;
        assert!(page.wheel(SWIPE_DOWN).y > 0.0);
        page.rest();
        page.cursor = EDITOR;
        assert!(page.wheel(up).y < 0.0, "{up:?} at the top");
        assert_eq!(page.lines, 0);
    }
}

#[test]
fn the_rest_of_a_scroll_that_ran_out_of_text_does_not_move_the_page() {
    for (down, up) in [(DOWN, UP), (SWIPE_DOWN, SWIPE_UP)] {
        let mut page = Page::new(&LONG);
        page.scroll_to_the_end();
        let at_the_end = page.lines;

        // Back into the text and past its end again.
        assert_eq!(page.wheel(up), Vector::ZERO);
        assert!(page.lines < at_the_end, "{up:?}");
        for _ in 0..20 {
            assert_eq!(page.wheel(down), Vector::ZERO, "{down:?}");
        }

        std::thread::sleep(mouse::ScrollLatch::PAUSE + Duration::from_millis(20));
        assert!(page.wheel(down).y > 0.0, "{down:?} after a pause");
    }
}

#[test]
fn a_touchpads_momentum_past_the_text_does_not_move_the_page() {
    let mut page = Page::new(&LONG);
    page.send(Event::Mouse(mouse::Event::ScrollStarted));
    for _ in 0..60 {
        assert_eq!(page.wheel(SWIPE_DOWN), Vector::ZERO);
    }
    std::thread::sleep(mouse::ScrollLatch::PAUSE + Duration::from_millis(20));
    assert_eq!(page.wheel(SWIPE_DOWN), Vector::ZERO);

    // The next swipe need not wait.
    page.send(Event::Mouse(mouse::Event::ScrollEnded));
    page.send(Event::Mouse(mouse::Event::ScrollStarted));
    assert!(page.wheel(SWIPE_DOWN).y > 0.0);
}

#[test]
fn a_page_at_its_end_leaves_the_next_scroll_to_the_text() {
    for down in [DOWN, SWIPE_DOWN] {
        let mut page = Page::new(&LONG);
        page.below = 200;
        page.cursor = ABOVE;
        assert!(page.wheel(down).y > 0.0, "{down:?}");
        while page.wheel(down).y > 0.0 {}

        // The editor slid under the pointer.
        assert!(page.offset.y > 100.0 && page.offset.y < 200.0);
        assert_eq!(page.lines, 0, "{down:?}");

        page.rest();
        assert_eq!(page.wheel(down), Vector::ZERO);
        assert!(page.lines > 0, "{down:?}");
    }
}

#[test]
fn a_swipe_that_drifts_sideways_stays_with_the_page() {
    let mut page = Page::new(&LONG);
    page.cursor = ABOVE;
    while page.offset.y < 120.0 {
        assert!(page.wheel(SWIPE_DOWN).y > 0.0);
    }

    let moved = page.wheel(Pixels { x: -6.0, y: -4.0 });
    assert_eq!((moved.x, moved.y), (6.0, 4.0));
    assert_eq!(page.lines, 0);
}

#[test]
fn a_swipe_down_at_a_slant_scrolls_what_a_straight_one_does() {
    // 49 degrees off, over a page that only scrolls down.
    let slanted = Pixels { x: -46.0, y: -40.0 };
    for swipe in [SWIPE_DOWN, slanted] {
        let mut page = Page::new(&LONG);
        page.is_sideways = false;
        page.cursor = ABOVE;

        // The editor is under the pointer once the page moved 100px.
        for _ in 0..4 {
            assert_eq!(page.wheel(swipe), Vector::new(0.0, 40.0), "{swipe:?}");
        }
        assert_eq!(page.lines, 0);

        // Begun over it, the editor has the swipe.
        page.rest();
        assert_eq!(page.wheel(swipe), Vector::ZERO, "{swipe:?}");
        assert!(page.lines > 0, "{swipe:?}");
    }
}

#[test]
fn a_scroll_of_the_page_goes_on_over_an_editor() {
    for down in [DOWN, SWIPE_DOWN] {
        let mut page = Page::new(&LONG);
        page.cursor = ABOVE;

        // The editor is under the pointer once the page moved 100px.
        while page.offset.y < 180.0 {
            assert!(page.wheel(down).y > 0.0, "{down:?} at {:?}", page.offset);
        }
        assert_eq!(page.lines, 0);

        // A new scroll there is the editor's.
        if page.offset.y < 200.0 {
            page.rest();
            assert_eq!(page.wheel(down), Vector::ZERO);
            assert!(page.lines > 0);
        }
    }
}

#[test]
fn a_sideways_wheel_over_an_editor_moves_the_page() {
    for right in [Lines { x: -1.0, y: 0.0 }, Pixels { x: -40.0, y: 0.0 }] {
        let mut page = Page::new(&LONG);

        assert!(page.wheel(right).x > 0.0, "{right:?}");
        assert_eq!(page.lines, 0);
    }
}

#[test]
#[cfg(not(target_os = "macos"))]
fn shift_turns_the_wheel_sideways_over_an_editor() {
    let mut page = Page::new(&LONG);
    page.send(Event::Keyboard(keyboard::Event::ModifiersChanged(
        Modifiers::SHIFT,
    )));

    let moved = page.wheel(DOWN);
    assert!(moved.x > 0.0 && moved.y == 0.0, "{moved:?}");
    assert_eq!(page.lines, 0);
}

#[test]
fn a_text_input_leaves_the_wheel_to_the_page() {
    for down in [DOWN, SWIPE_DOWN] {
        let mut page = Page::new("");
        page.cursor = INPUT;

        assert!(page.wheel(down).y > 0.0, "{down:?}");
    }
}

#[test]
fn a_wheel_up_scrolls_back() {
    let mut page = Page::new(&LONG);
    let _ = page.wheel(DOWN);
    assert_eq!(page.lines, 4);

    for _ in 0..8 {
        let _ = page.wheel(Lines { x: 0.0, y: 0.125 });
    }
    assert_eq!(page.lines, 0);
}
