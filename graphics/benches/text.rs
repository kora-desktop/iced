//! Text layout costs a view pays: making paragraphs, keeping them across
//! rebuilds, resizing them and measuring labels.
//!
//! Run with `cargo bench -p iced_graphics --bench text`. On a busy machine,
//! count instructions instead of time: `TEXT_BENCH=<scenario>:<runs>` runs one
//! scenario that many times without criterion, for `perf stat` (runs `0`
//! counts its setup alone).
#![allow(missing_docs)]
use criterion::Criterion;
use iced_core::text::{
    Alignment, Ellipsis, LineHeight, Paragraph as _, Shaping, Span, Text, Wrapping, paragraph,
};
use iced_core::{Font, Pixels, Size, alignment};
use iced_graphics::text::Paragraph;
use std::hint::black_box;

const WIDTH: f32 = 480.0;
const MESSAGES: usize = 200;

/// Chat-like messages: prose of mixed lengths with bidi, CJK and emoji among them.
fn messages() -> Vec<String> {
    let ipsum = include_str!("../../benches/ipsum.txt");
    let words: Vec<&str> = ipsum.split_whitespace().collect();
    let samples = [
        "مرحبا بالعالم، هذه رسالة قصيرة باللغة العربية مع 42 رقمًا",
        "שלום עולם, זו הודעה קצרה בעברית",
        "今日はいい天気ですね。明日の会議は十時からです。",
        "Ship it 🚀 and tell the team 👍🏽 when the build is green ✅",
        "这是一个中文句子，用来测试换行和字体回退。",
    ];

    (0..MESSAGES)
        .map(|i| {
            if i % 20 == 7 {
                return samples[(i / 20) % samples.len()].to_owned();
            }

            let start = (i * 37) % (words.len() - 120);
            let len = 4 + (i * 13) % 90;
            words[start..start + len].join(" ")
        })
        .collect()
}

fn labels() -> Vec<String> {
    let names = [
        "Inbox",
        "Drafts",
        "Settings",
        "Downloads",
        "Shared with me",
        "Recent",
        "Trash",
        "Projects",
        "Pictures",
        "Music",
    ];

    (0..MESSAGES)
        .map(|i| format!("{} {}", names[i % names.len()], i))
        .collect()
}

fn text(content: &str, width: f32, wrapping: Wrapping, ellipsis: Ellipsis) -> Text<&str> {
    Text {
        content,
        bounds: Size::new(width, f32::INFINITY),
        size: Pixels(15.0),
        line_height: LineHeight::default(),
        font: Font::DEFAULT,
        align_x: Alignment::Default,
        align_y: alignment::Vertical::Top,
        shaping: Shaping::Auto,
        wrapping,
        ellipsis,
        hint_factor: None,
        letter_spacing: None,
    }
}

fn plain(contents: &[String], width: f32) -> Vec<paragraph::Plain<Paragraph>> {
    contents
        .iter()
        .map(|content| {
            let mut paragraph = paragraph::Plain::<Paragraph>::default();
            let _ = paragraph.update(text(content, width, Wrapping::Word, Ellipsis::None));
            paragraph
        })
        .collect()
}

/// A scenario: its setup, run once, returns what each iteration runs.
type Scenario = (&'static str, fn() -> Box<dyn FnMut()>);

const SCENARIOS: &[Scenario] = &[
    // A view rebuilt with new widget state: every paragraph made again.
    ("messages/new", || {
        let messages = messages();
        Box::new(move || drop(black_box(plain(&messages, WIDTH))))
    }),
    // A view rebuilt over the same state: nothing changed.
    ("messages/rebuild-unchanged", || {
        let messages = messages();
        let mut state = plain(&messages, WIDTH);
        Box::new(move || update(&mut state, &messages, WIDTH))
    }),
    // A list gaining and losing its first row: each row's widget state shows
    // the text the row before or after it had.
    ("messages/shift-rows", || {
        let messages = messages();
        let mut state = plain(&messages[1..], WIDTH);
        let mut first = 1;
        Box::new(move || {
            first = 1 - first;
            update(&mut state, &messages[first..], WIDTH);
        })
    }),
    // A window dragged narrower a pixel at a time: every paragraph wraps again.
    ("messages/resize-width", || {
        let messages = messages();
        let mut state = plain(&messages, WIDTH);
        let mut width = WIDTH;
        Box::new(move || {
            width = if width > WIDTH - 100.0 {
                width - 1.0
            } else {
                WIDTH
            };
            update(&mut state, &messages, width);
        })
    }),
    // Two layout passes a frame at two widths, as when a scroll bar shows and
    // the content is laid out again beside it.
    ("messages/two-widths", || {
        let messages = messages();
        let mut state = plain(&messages, WIDTH);
        Box::new(move || {
            update(&mut state, &messages, WIDTH);
            update(&mut state, &messages, WIDTH - 12.0);
        })
    }),
    // A layout pass that offers the same width and another height, as a
    // column does when a sibling grows.
    ("messages/resize-height", || {
        let messages = messages();
        let mut state = plain(&messages, WIDTH);
        let mut height = 2000.0;
        Box::new(move || {
            height = if height == 2000.0 { 1999.0 } else { 2000.0 };
            for (paragraph, content) in state.iter_mut().zip(&messages) {
                let mut text = text(content, WIDTH, Wrapping::Word, Ellipsis::None);
                text.bounds.height = height;
                let _ = black_box(paragraph.update(text));
            }
        })
    }),
    // Labels and chips measured to shrink to their content.
    ("labels/new", || {
        let labels = labels();
        Box::new(move || {
            for label in &labels {
                let paragraph = Paragraph::with_text(text(
                    label,
                    f32::INFINITY,
                    Wrapping::None,
                    Ellipsis::None,
                ));
                let _ = black_box(paragraph.min_bounds());
            }
        })
    }),
    // Titles that end in an ellipsis, resized as a sidebar is dragged.
    ("titles/ellipsis-resize", || {
        let messages = messages();
        let mut state: Vec<_> = messages
            .iter()
            .map(|content| {
                let mut paragraph = paragraph::Plain::<Paragraph>::default();
                let _ = paragraph.update(title(content, 240.0));
                paragraph
            })
            .collect();
        let mut width = 240.0;
        Box::new(move || {
            width = if width > 140.0 { width - 1.0 } else { 240.0 };
            for (paragraph, content) in state.iter_mut().zip(&messages) {
                let _ = black_box(paragraph.update(title(content, width)));
            }
        })
    }),
    // Markdown paragraphs: rich text with code spans.
    ("rich/new", || {
        let messages = messages();
        Box::new(move || {
            for content in &messages {
                let at = |n: usize| {
                    content
                        .char_indices()
                        .nth(content.chars().count() * n / 3)
                        .map_or(content.len(), |(i, _)| i)
                };
                let (first, second) = (at(1), at(2));
                let spans: [Span<'_, ()>; 3] = [
                    Span::new(&content[..first]),
                    Span::new(&content[first..second]).font(Font::MONOSPACE),
                    Span::new(&content[second..]),
                ];

                let _ = black_box(Paragraph::with_spans(
                    text("", WIDTH, Wrapping::Word, Ellipsis::None).with_content(spans.as_slice()),
                ));
            }
        })
    }),
];

fn title(content: &str, width: f32) -> Text<&str> {
    let mut text = text(content, width, Wrapping::None, Ellipsis::End);
    text.bounds.height = 20.0;
    text
}

fn update(state: &mut [paragraph::Plain<Paragraph>], contents: &[String], width: f32) {
    for (paragraph, content) in state.iter_mut().zip(contents) {
        let _ = black_box(paragraph.update(text(content, width, Wrapping::Word, Ellipsis::None)));
    }
}

/// Warms the font system and its caches the way a running app has them.
fn warm() {
    drop(plain(&messages(), WIDTH));
}

fn main() {
    warm();

    if let Ok(only) = std::env::var("TEXT_BENCH") {
        let (name, runs) = only.split_once(':').expect("TEXT_BENCH=<scenario>:<runs>");
        let runs: usize = runs.parse().expect("A number of runs");
        let (_, setup) = SCENARIOS
            .iter()
            .find(|(scenario, _)| *scenario == name)
            .expect("A known scenario");

        let mut run = setup();
        for _ in 0..runs {
            run();
        }

        return;
    }

    let mut criterion = Criterion::default().configure_from_args();
    let mut group = criterion.benchmark_group("text");

    for (name, setup) in SCENARIOS {
        let mut run = setup();
        let _ = group.bench_function(*name, |b| b.iter(&mut run));
    }

    group.finish();
    criterion.final_summary();
}
