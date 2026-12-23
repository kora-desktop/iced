//! Fields with Arabic and Hebrew text: the caret and the selection stand where the letters are,
//! a click puts the caret where it points, and Left and Right move it to the left and right.
use iced_test::runtime::user_interface::{Cache, UserInterface};
use iced_test::simulator;
use iced_widget::container;
use iced_widget::core::keyboard::{self, key::Named};
use iced_widget::core::renderer::{self, Headless};
use iced_widget::core::text::bidi::Direction;
use iced_widget::core::time::Instant;
use iced_widget::core::{Color, Element, Event, Font, Pixels, Point, Size, Theme, mouse, window};
use iced_widget::text_editor::{self, Content, TextEditor};
use iced_widget::text_input::{self, TextInput};

type Renderer = iced_tiny_skia::Renderer;

const RED: Color = Color::from_rgb(1.0, 0.0, 0.0);
/// Pixels of the picture for one of the page.
const SCALE: f32 = 1.0;
const SIZE: Size = Size::new(220.0, 100.0);

const HEBREW: &str = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}";
const ARABIC: &str = "\u{633}\u{644}\u{627}\u{645}";

/// What a person does with the field.
#[derive(Debug, Clone, Copy)]
enum Do {
    Click(f32),
    ClickLine(f32, f32),
    /// Presses at one place and lets go at another.
    Drag(f32, f32),
    Key(Named),
    Shift(Named),
    Type(char),
}

/// The field as it is drawn.
#[derive(Debug, Clone)]
struct Shot {
    /// The left and right edge of each red piece: the caret or the selection.
    marks: Vec<(f32, f32)>,
    /// The left and right edge of the text.
    ink: (f32, f32),
    text: String,
}

impl Shot {
    fn caret(&self) -> f32 {
        assert_eq!(self.marks.len(), 1, "one caret: {:?}", self.marks);
        let (left, right) = self.marks[0];
        assert!(
            right - left <= 2.0,
            "a caret, not a selection: {left} to {right}"
        );

        left
    }
}

#[derive(Debug, Clone)]
enum Message {
    Input(String),
    Edit(text_editor::Action),
}

/// Shows `text` in a field of `lines`, or of one line if none, after `steps`.
fn show(text: &str, lines: Option<f32>, steps: &[Do]) -> Shot {
    show_in(None, text, lines, steps)
}

/// The same, with the field of one line read in `direction`.
fn show_in(direction: Option<Direction>, text: &str, lines: Option<f32>, steps: &[Do]) -> Shot {
    show_field(direction, false, text, lines, steps)
}

/// The same, with dots for the letters of the field of one line if it `is_secure`.
fn show_field(
    direction: Option<Direction>,
    is_secure: bool,
    text: &str,
    lines: Option<f32>,
    steps: &[Do],
) -> Shot {
    let mut renderer = Renderer::new(Font::default(), Pixels(16.0));
    let mut cache = Cache::default();
    let mut value = text.to_owned();
    let mut content = Content::with_text(text);
    let steps = steps.iter().copied().map(Some).chain([None]);

    for step in steps {
        let mut messages = Vec::new();
        {
            let field: Element<'_, Message, Theme, Renderer> = if let Some(lines) = lines {
                TextEditor::new(&content)
                    .height(20.8 * lines + 10.0)
                    .on_action(Message::Edit)
                    .style(|theme, status| text_editor::Style {
                        caret: Some(RED),
                        selection: RED,
                        ..text_editor::default(theme, status)
                    })
                    .into()
            } else {
                TextInput::new("", &value)
                    .direction(direction)
                    .secure(is_secure)
                    .on_input(Message::Input)
                    .style(|theme, status| text_input::Style {
                        selection: RED,
                        ..text_input::default(theme, status)
                    })
                    .caret_color(RED)
                    .into()
            };
            let page = Element::new(container(field).padding(10));
            let mut ui = UserInterface::build(page, SIZE, cache, &mut renderer);
            let redraw = Event::Window(window::Event::RedrawRequested(Instant::now()));
            let events = step.map(events).unwrap_or_default();

            for (event, at) in events.into_iter().chain([(redraw, Point::new(-1.0, -1.0))]) {
                let at = mouse::Cursor::Available(at);
                let _ = ui.update(&[event], at, &mut renderer, &mut messages);
            }

            if step.is_none() {
                let style = renderer::Style::default();
                ui.draw(
                    &mut renderer,
                    &Theme::Light,
                    &style,
                    mouse::Cursor::Unavailable,
                );
            }
            cache = ui.into_cache();
        }

        for message in messages {
            match message {
                Message::Input(new) => value = new,
                Message::Edit(action) => content.perform(action),
            }
        }
    }

    let size = Size::new((SIZE.width * SCALE) as u32, (SIZE.height * SCALE) as u32);
    let pixels = renderer.screenshot(size, SCALE, Color::WHITE);
    let text = if lines.is_some() {
        content.text()
    } else {
        value
    };

    read(&pixels, size, text)
}

/// The events of a step, each with where the pointer is.
fn events(step: Do) -> Vec<(Event, Point)> {
    const AWAY: Point = Point::new(-1.0, -1.0);

    let button = mouse::Button::Left;
    let pointer = |event, at| (Event::Mouse(event), at);
    let go = |position| pointer(mouse::Event::CursorMoved { position }, position);
    let key = |name: Named, modifiers: keyboard::Modifiers| {
        let mut press = simulator::press_key(name, None);
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            modifiers: held, ..
        }) = &mut press
        {
            *held = modifiers;
        }
        let hold = |modifiers| Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers));
        let release = simulator::release_key(name);

        [
            hold(modifiers),
            press,
            release,
            hold(keyboard::Modifiers::empty()),
        ]
        .map(|event| (event, AWAY))
        .to_vec()
    };
    let drag = |from, to| {
        vec![
            go(from),
            pointer(mouse::Event::ButtonPressed(button), from),
            go(to),
            pointer(mouse::Event::ButtonReleased(button), to),
        ]
    };

    match step {
        Do::Click(x) => drag(Point::new(x, 25.0), Point::new(x, 25.0)),
        Do::ClickLine(x, y) => drag(Point::new(x, y), Point::new(x, y)),
        Do::Drag(from, to) => drag(Point::new(from, 25.0), Point::new(to, 25.0)),
        Do::Key(name) => key(name, keyboard::Modifiers::empty()),
        Do::Shift(name) => key(name, keyboard::Modifiers::SHIFT),
        Do::Type(c) => {
            let text = c.to_string();
            let key = keyboard::Key::Character(text.as_str().into());

            vec![
                (simulator::press_key(key.clone(), Some(text.into())), AWAY),
                (simulator::release_key(key), AWAY),
            ]
        }
    }
}

/// Finds the red pieces and the dark letters in the first line of the field.
fn read(pixels: &[u8], size: Size<u32>, text: String) -> Shot {
    let is_in = |x: u32, found: &dyn Fn(&[u8]) -> bool| {
        (0..size.height)
            .map(|y| 4 * (y * size.width + x) as usize)
            .any(|at| found(&pixels[at..at + 4]))
    };
    // A caret between two pixels is pale in both.
    let is_red = |pixel: &[u8]| pixel[0] > 200 && pixel[1] < 200 && pixel[2] < 200;
    let is_dark = |pixel: &[u8]| pixel[0] < 90 && pixel[1] < 90 && pixel[2] < 90;

    let mut marks: Vec<(f32, f32)> = Vec::new();
    let mut ink = (f32::MAX, f32::MIN);
    for x in 0..size.width {
        let (left, right) = (x as f32 / SCALE, (x + 1) as f32 / SCALE);
        if is_in(x, &is_red) {
            match marks.last_mut() {
                Some(last) if (last.1 - left).abs() < 0.01 => last.1 = right,
                _ => marks.push((left, right)),
            }
        }
        if is_in(x, &is_dark) {
            ink = (ink.0.min(left), ink.1.max(right));
        }
    }

    Shot { marks, ink, text }
}

const ONE_LINE: Option<f32> = None;
const MORE: Option<f32> = Some(3.0);

/// Where the caret goes with `key`, pressed `times`, from where `first` puts it.
fn walk(text: &str, lines: Option<f32>, first: Do, key: Named, times: usize) -> Vec<f32> {
    (0..=times)
        .map(|presses| {
            let mut steps = vec![first];
            steps.extend((0..presses).map(|_| Do::Key(key)));
            show(text, lines, &steps).caret()
        })
        .collect()
}

#[test]
fn the_caret_stands_at_the_ends_of_right_to_left_text() {
    for lines in [ONE_LINE, MORE] {
        for text in [HEBREW, ARABIC] {
            let (left, right) = show(text, lines, &[]).ink;
            let at = |key| show(text, lines, &[Do::Click(100.0), Do::Key(key)]).caret();

            assert!((at(Named::Home) - right).abs() < 4.0, "{text} {lines:?}");
            assert!((at(Named::End) - left).abs() < 4.0, "{text} {lines:?}");
        }
    }
}

#[test]
fn a_field_starts_where_its_text_is_read_from() {
    let latin = show("hello", ONE_LINE, &[]).ink;
    assert!(latin.0 < 22.0, "{latin:?}");

    for text in [HEBREW, ARABIC, "12 \u{5d0}b"] {
        let ink = show(text, ONE_LINE, &[]).ink;
        assert!(ink.1 > SIZE.width - 22.0, "{text}: {ink:?}");
    }
}

#[test]
fn a_field_is_read_in_the_direction_it_is_given() {
    let mixed = format!("{HEBREW} ab");

    for text in ["hello!", HEBREW, ARABIC, &mixed] {
        for direction in [Direction::LeftToRight, Direction::RightToLeft] {
            let show = |steps: &[Do]| show_in(Some(direction), text, ONE_LINE, steps);
            let (left, right) = show(&[]).ink;
            let (start, end) = if direction == Direction::RightToLeft {
                assert!(right > SIZE.width - 22.0, "{text} {direction:?}: {right}");
                (right, left)
            } else {
                assert!(left < 22.0, "{text} {direction:?}: {left}");
                (left, right)
            };
            let home = show(&[Do::Click(100.0), Do::Key(Named::Home)]).caret();
            let last = show(&[Do::Click(100.0), Do::Key(Named::End)]).caret();

            assert!((home - start).abs() < 4.0, "{text} {direction:?}: {home}");
            assert!((last - end).abs() < 4.0, "{text} {direction:?}: {last}");

            let typed = |key| show(&[Do::Click(100.0), Do::Key(key), Do::Type('x')]).text;
            assert_eq!(typed(Named::Home), format!("x{text}"));
            assert_eq!(typed(Named::End), format!("{text}x"));
        }
    }
}

#[test]
fn a_direction_orders_the_text_and_keys_and_clicks_follow() {
    let right_to_left = |steps: &[Do]| show_in(Some(Direction::RightToLeft), "hello", None, steps);
    let mut steps = vec![Do::Click(100.0), Do::Key(Named::Home)];
    let mut carets = vec![right_to_left(&steps).caret()];

    for _ in 0..5 {
        steps.push(Do::Key(Named::ArrowLeft));
        carets.push(right_to_left(&steps).caret());
    }
    assert!(
        carets.windows(2).all(|pair| pair[1] < pair[0]),
        "{carets:?}"
    );

    let _ = steps.drain(4..);
    steps.push(Do::Type('x'));
    assert_eq!(right_to_left(&steps).text, "helxlo");

    // The letter at the left is the last of the Hebrew word in a line read from left to
    // right, and the first of the English one otherwise.
    let text = format!("{HEBREW} ab");

    for (direction, typed) in [
        (Direction::LeftToRight, format!("{HEBREW}x ab")),
        (Direction::RightToLeft, format!("{HEBREW} xab")),
    ] {
        let show = |steps: &[Do]| show_in(Some(direction), &text, ONE_LINE, steps);
        let left = show(&[]).ink.0;

        assert_eq!(show(&[Do::Click(left + 1.0), Do::Type('x')]).text, typed);
    }
}

#[test]
fn the_keys_of_a_password_follow_its_dots() {
    // One, two and three bytes, where a dot has three.
    let password = "ab\u{e9}d\u{20ac}";
    let show = |steps: &[Do]| {
        let direction = Some(Direction::RightToLeft);
        let steps = [&[Do::Click(100.0)][..], steps].concat();

        show_field(direction, true, password, ONE_LINE, &steps)
    };
    let typed = |steps: &[Do]| show(&[steps, &[Do::Type('x')]].concat()).text;
    let (home, end) = (Do::Key(Named::Home), Do::Key(Named::End));
    let letters: Vec<_> = password.chars().collect();

    for count in 0..=letters.len() {
        let with = |at: usize, removed: usize| {
            let mut letters = letters.clone();
            let _ = letters.splice(at..at + removed, ['x']);

            letters.into_iter().collect::<String>()
        };
        let keys = |key: Do| vec![key; count];
        let left = letters.len() - count;

        let steps = [vec![home], keys(Do::Key(Named::ArrowLeft))].concat();
        assert_eq!(typed(&steps), with(count, 0), "{count} from the start");

        let steps = [vec![end], keys(Do::Key(Named::ArrowRight))].concat();
        assert_eq!(typed(&steps), with(left, 0), "{count} from the end");

        let steps = [vec![home], keys(Do::Shift(Named::ArrowLeft))].concat();
        assert_eq!(typed(&steps), with(0, count), "{count} selected");

        let steps = [vec![end], keys(Do::Shift(Named::ArrowRight))].concat();
        assert_eq!(typed(&steps), with(left, count), "{count} selected back");
    }

    let carets: Vec<_> = (0..=letters.len())
        .map(|count| {
            let keys = vec![Do::Key(Named::ArrowLeft); count];

            show(&[vec![home], keys].concat()).caret()
        })
        .collect();
    assert!(
        carets.windows(2).all(|pair| pair[1] < pair[0]),
        "{carets:?}"
    );
}

#[test]
fn a_long_text_rests_at_the_side_of_its_direction() {
    let text = "\u{5d5}".repeat(100);
    let bounds = (15.0, SIZE.width - 15.0);

    for direction in [Direction::LeftToRight, Direction::RightToLeft] {
        let show = |steps: &[Do]| show_in(Some(direction), &text, ONE_LINE, steps);
        let typed = |steps: &[Do]| show(&[steps, &[Do::Type('x')]].concat()).text;
        let at = |steps: &[Do]| {
            typed(steps)
                .chars()
                .position(|letter| letter == 'x')
                .unwrap()
        };
        let rtl = direction == Direction::RightToLeft;
        let click = Do::Click(110.0);
        let (home, end) = (Do::Key(Named::Home), Do::Key(Named::End));

        // The first letters are at the right end of the text, whatever its direction.
        let resting = at(&[Do::Click(bounds.1 - 1.0)]);
        if rtl {
            assert!(resting <= 1, "{direction:?}: {resting}");
        } else {
            assert!(resting > 20, "{direction:?}: {resting}");
            assert!(at(&[Do::Click(bounds.0 + 1.0)]) >= 99);
        }

        let (start, last) = (show(&[click, home]).caret(), show(&[click, end]).caret());
        let (start_side, end_side) = if rtl {
            (bounds.1, bounds.0)
        } else {
            (bounds.0, bounds.1)
        };
        assert!((start - start_side).abs() < 4.0, "{direction:?}: {start}");
        assert!((last - end_side).abs() < 6.0, "{direction:?}: {last}");

        // The End key scrolls to the other end, and a click goes to what is shown there.
        let scrolled = at(&[
            click,
            end,
            Do::Click(end_side + if rtl { 1.0 } else { -12.0 }),
        ]);
        if rtl {
            assert!(scrolled >= 99, "{direction:?}: {scrolled}");
        } else {
            assert!(scrolled <= 4, "{direction:?}: {scrolled}");
        }
    }
}

#[test]
fn an_empty_field_starts_at_the_side_of_its_direction() {
    let caret = |direction| {
        let click = [Do::Click(100.0)];

        show_in(direction, "", ONE_LINE, &click).caret()
    };

    assert!(caret(None) < 22.0);
    assert!(caret(Some(Direction::LeftToRight)) < 22.0);
    assert!(caret(Some(Direction::RightToLeft)) > SIZE.width - 22.0);
}

#[test]
fn left_and_right_move_the_caret_to_the_left_and_right() {
    for lines in [ONE_LINE, MORE] {
        for text in [
            HEBREW.to_owned(),
            ARABIC.to_owned(),
            format!("ab {HEBREW} cd"),
            format!("{HEBREW} ab {HEBREW}"),
            format!("{ARABIC} 12"),
        ] {
            let letters = text.chars().count();
            // A click beside the text puts the caret at its start or its end.
            let left = walk(&text, lines, Do::Click(208.0), Named::ArrowLeft, letters);
            let right = walk(&text, lines, Do::Click(12.0), Named::ArrowRight, letters);

            for pair in left.windows(2) {
                assert!(pair[1] < pair[0], "{text} {lines:?}: {left:?}");
            }
            for pair in right.windows(2) {
                assert!(pair[1] > pair[0], "{text} {lines:?}: {right:?}");
            }
            let shot = show(&text, lines, &[]);
            assert!((left[letters] - shot.ink.0).abs() < 4.0, "{text}: {left:?}");
            assert!(
                (right[letters] - shot.ink.1).abs() < 4.0,
                "{text}: {right:?}"
            );
        }
    }
}

#[test]
fn a_click_puts_the_caret_where_it_points() {
    let text = format!("ab {HEBREW} cd {ARABIC}");

    for lines in [ONE_LINE, MORE] {
        let (left, right) = show(&text, lines, &[]).ink;
        let mut x = left + 1.0;

        while x < right - 1.0 {
            let caret = show(&text, lines, &[Do::Click(x)]).caret();
            // Half of the widest letter.
            assert!((caret - x).abs() < 9.0, "{caret} for {x} {lines:?}");
            x += 3.0;
        }
    }
}

#[test]
fn a_drag_selects_what_it_covers() {
    for lines in [ONE_LINE, MORE] {
        let (left, right) = show(HEBREW, lines, &[]).ink;
        let middle = f32::midpoint(left, right);
        let marks = show(HEBREW, lines, &[Do::Drag(right + 2.0, middle)]).marks;

        assert_eq!(marks.len(), 1, "{marks:?}");
        assert!(
            (marks[0].1 - right).abs() < 4.0,
            "{marks:?}, not to {right}"
        );
        assert!((marks[0].0 - middle).abs() < 9.0, "{marks:?}, not {middle}");
    }
}

#[test]
fn a_selection_in_mixed_text_has_a_piece_for_each_direction() {
    let text = format!("ab {HEBREW} cd");

    for lines in [ONE_LINE, MORE] {
        // "ab " and the first two Hebrew letters, which are drawn apart from it.
        let mut steps = vec![Do::Click(100.0), Do::Key(Named::Home)];
        steps.extend([Do::Shift(Named::ArrowRight); 3]);
        let one = show(&text, lines, &steps);
        assert_eq!(one.marks.len(), 1, "{:?}", one.marks);

        let all = show(
            &text,
            lines,
            &[
                Do::Click(100.0),
                Do::Key(Named::Home),
                Do::Shift(Named::End),
            ],
        );
        assert_eq!(all.marks.len(), 1, "{:?}", all.marks);

        // From the start to the middle of the Hebrew word.
        let (start, end) = (one.marks[0].1, all.marks[0].1);
        let middle = start + (end - start) * 0.4;
        let two = show(&text, lines, &[Do::Drag(11.0, middle)]);
        assert_eq!(two.marks.len(), 2, "{:?}", two.marks);
    }
}

#[test]
fn what_is_typed_stands_at_the_caret() {
    for lines in [ONE_LINE, MORE] {
        // At the end of Hebrew text, then a Latin word after it.
        let steps = [Do::Click(100.0), Do::Key(Named::End), Do::Type('\u{5d0}')];
        let shot = show(HEBREW, lines, &steps);
        assert_eq!(shot.text.trim_end(), format!("{HEBREW}\u{5d0}"));
        assert!(
            (shot.caret() - shot.ink.0).abs() < 4.0,
            "{:?} {:?}",
            shot.marks,
            shot.ink
        );

        // A Hebrew letter in the middle of a Latin word goes on to the left.
        let steps = [
            Do::Click(100.0),
            Do::Key(Named::Home),
            Do::Key(Named::ArrowRight),
            Do::Type('\u{5d0}'),
            Do::Type('\u{5d1}'),
        ];
        let shot = show("ab", lines, &steps);
        let before = show("ab", lines, &steps[..3]);
        assert_eq!(shot.text.trim_end(), "a\u{5d0}\u{5d1}b");
        assert!(
            (shot.caret() - before.caret()).abs() < 1.5,
            "{:?} {:?}",
            shot.marks,
            shot.ink
        );
    }
}

#[test]
fn left_goes_on_in_the_next_line_of_right_to_left_text() {
    let text = format!("{HEBREW}\n{ARABIC}");
    let shot = show(
        &text,
        MORE,
        &[
            Do::ClickLine(100.0, 25.0),
            Do::Key(Named::End),
            Do::Key(Named::ArrowLeft),
            Do::Type('x'),
        ],
    );

    assert_eq!(shot.text.trim_end(), format!("{HEBREW}\nx{ARABIC}"));
}
