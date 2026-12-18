//! Glass over a page: what changes away from it is drawn alone, and the rest of the frame stays.
use super::cases::{H, W, Window, all, fill, rect};
use super::*;

#[derive(Clone, Copy, PartialEq)]
struct Page {
    scroll: f32,
    /// A caret on the page, at this height.
    caret: Option<f32>,
    /// A caret in the bar at the bottom.
    typed: bool,
    /// A line in the bar at the top, which follows what is typed.
    titled: bool,
    blur: f32,
}

const STILL: Page = Page {
    scroll: 0.0,
    caret: None,
    typed: false,
    titled: false,
    blur: 8.0,
};

fn draw(renderer: &mut Renderer, page: Page) {
    fill(renderer, all(), Color::WHITE);
    for row in 0..40 {
        let y = row as f32 * 22.0 - page.scroll;
        let hue = (row * 37 % 100) as f32 / 100.0;
        let color = Color::from_rgb(hue, 1.0 - hue, 0.3);
        fill(renderer, rect(20.0 + hue * 60.0, y, 400.0, 14.0), color);
    }
    if let Some(y) = page.caret {
        fill(renderer, rect(500.0, y, 2.0, 18.0), Color::BLACK);
    }

    let (top, bottom) = (rect(0.0, 0.0, 640.0, 60.0), rect(40.0, 420.0, 560.0, 44.0));
    for (bar, fade, from, to) in [(top, 1, 0.0, 1.0), (bottom, 0, 1.0, 0.0)] {
        renderer.draw_backdrop_blur_with_fade(bar, page.blur, [0.0; 4], fade, from, to, 1.0);
        renderer.start_post_blur_layer(bar);
        fill(
            renderer,
            bar.shrink(12.0),
            Color::from_rgba(1.0, 1.0, 1.0, 0.6),
        );
        if page.typed && bar == bottom {
            fill(renderer, rect(80.0, 430.0, 2.0, 18.0), Color::BLACK);
        }
        if page.titled && bar == top {
            fill(renderer, rect(200.0, 24.0, 90.0, 12.0), Color::BLACK);
        }
        renderer.end_post_blur_layer();
    }
}

#[derive(Debug, PartialEq)]
enum Drawn {
    Whole,
    Part,
    Nothing,
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_change_away_from_glass_is_drawn_alone() {
    let caret = |y| Page {
        caret: Some(y),
        ..STILL
    };
    let scrolled = |scroll| Page { scroll, ..STILL };
    let typed = Page {
        typed: true,
        ..STILL
    };
    let titled = Page {
        typed: true,
        titled: true,
        ..STILL
    };
    let both = Page {
        typed: true,
        caret: Some(200.0),
        ..STILL
    };
    let wider = Page {
        blur: 16.0,
        ..STILL
    };
    let frames = [
        (STILL, Drawn::Whole),
        // Nothing moved since: this one is kept.
        (STILL, Drawn::Whole),
        (STILL, Drawn::Nothing),
        (caret(200.0), Drawn::Part),
        (STILL, Drawn::Part),
        (caret(200.0), Drawn::Part),
        (caret(240.0), Drawn::Part),
        (STILL, Drawn::Part),
        // Under the top bar, then just below it, where its blur still reads.
        (caret(30.0), Drawn::Whole),
        (STILL, Drawn::Whole),
        (STILL, Drawn::Whole),
        (STILL, Drawn::Nothing),
        (caret(64.0), Drawn::Whole),
        (caret(64.0), Drawn::Whole),
        (caret(64.0), Drawn::Nothing),
        // On the glass, as the page changes: the next such frame is kept, with its glass.
        (typed, Drawn::Whole),
        (STILL, Drawn::Whole),
        // On the glass alone: over what was kept of it.
        (typed, Drawn::Part),
        (typed, Drawn::Nothing),
        (STILL, Drawn::Part),
        (typed, Drawn::Part),
        // On both bars.
        (titled, Drawn::Part),
        (typed, Drawn::Part),
        (both, Drawn::Part),
        (both, Drawn::Nothing),
        // Both carets at once.
        (STILL, Drawn::Whole),
        (STILL, Drawn::Whole),
        (STILL, Drawn::Nothing),
        // A scroll, and the page at rest after it.
        (scrolled(3.0), Drawn::Whole),
        (scrolled(6.0), Drawn::Whole),
        (scrolled(9.0), Drawn::Whole),
        (scrolled(9.0), Drawn::Whole),
        (scrolled(9.0), Drawn::Nothing),
        // The glass itself.
        (wider, Drawn::Whole),
        (wider, Drawn::Whole),
        (wider, Drawn::Nothing),
    ];

    for scale in [1.0, 2.0] {
        let viewport = Viewport::with_physical_size(Size::new(W, H) * scale as u32, scale);
        let size = viewport.physical_size();
        let mut kept = renderer();
        let format = kept.engine.format;
        let mut window = Window::new(&kept, size, format, 3);
        for (index, (page, drawn)) in frames.iter().enumerate() {
            let mut whole = renderer();
            let mut other = Window::new(&whole, size, format, 1);
            let present = |window: &mut Window, renderer: &mut Renderer| {
                renderer.reset(Rectangle::with_size(viewport.logical_size()));
                draw(renderer, *page);
                window
                    .present(renderer, &viewport, Color::WHITE, false)
                    .expect("presented")
            };
            let shown = present(&mut window, &mut kept);
            let expected = present(&mut other, &mut whole);
            assert!(shown == expected, "frame {index} at {scale} differs");

            let was = match kept.drawn_region {
                None => Drawn::Whole,
                Some(region) if region.area() < 1.0 => Drawn::Nothing,
                Some(_) => Drawn::Part,
            };
            assert_eq!(was, *drawn, "frame {index} at {scale}");
        }
    }
}

/// What a message box over a page shows; everything in it goes over its glass.
#[derive(Clone, Copy)]
struct Form {
    scroll: f32,
    lines: usize,
    caret: Option<(usize, usize)>,
    words: usize,
    selected: bool,
    /// A dialog of glass over a tint of the whole window, with a caret of its own.
    dialog: bool,
    written: bool,
    /// A second bar of glass, which the box reaches.
    beside: bool,
    /// A bar of glass drawn before the box, whose blur reads under it.
    left: bool,
}

fn draw_form(renderer: &mut Renderer, form: Form) {
    fill(renderer, all(), Color::WHITE);
    for row in 0..40 {
        let y = row as f32 * 22.0 - form.scroll;
        let hue = (row * 37 % 100) as f32 / 100.0;
        let color = Color::from_rgb(hue, 1.0 - hue, 0.3);
        fill(renderer, rect(20.0 + hue * 60.0, y, 400.0, 14.0), color);
    }

    if form.left {
        let bar = rect(0.0, 380.0, 30.0, 84.0);
        renderer.draw_backdrop_blur_with_fade(bar, 6.0, [8.0; 4], 0, 0.0, 0.0, 1.0);
        renderer.start_post_blur_layer(bar);
        fill(
            renderer,
            bar.shrink(8.0),
            Color::from_rgba(1.0, 1.0, 1.0, 0.5),
        );
        renderer.end_post_blur_layer();
    }

    let grown = form.lines as f32 * 20.0;
    let area = rect(40.0, 420.0 - grown, 480.0, 44.0 + grown);
    let faint = Color::from_rgba(1.0, 1.0, 1.0, 0.5);
    renderer.draw_backdrop_blur_with_fade(area, 8.0, [22.0; 4], 0, 0.0, 0.0, 1.0);
    renderer.start_post_blur_layer(area);
    fill(renderer, area.shrink(6.0), faint);
    let line = |at: usize| area.y + 12.0 + at.min(form.lines) as f32 * 20.0;
    if form.selected {
        let selected = rect(60.0, line(0), 120.0, 20.0 + grown);
        fill(renderer, selected, Color::from_rgba(0.2, 0.4, 1.0, 0.3));
    }
    for word in 0..form.words {
        let word = rect(60.0 + word as f32 * 13.0, line(0) + 4.0, 9.0, 11.5);
        fill(renderer, word, Color::from_rgba(0.1, 0.1, 0.1, 0.9));
    }
    if let Some((column, row)) = form.caret {
        let caret = rect(59.5 + column as f32 * 13.0, line(row), 2.0, 18.0);
        fill(renderer, caret, Color::BLACK);
    }
    renderer.end_post_blur_layer();

    if form.beside {
        let bar = rect(500.0, 380.0, 120.0, 84.0);
        renderer.draw_backdrop_blur_with_fade(bar, 6.0, [12.0; 4], 0, 0.0, 0.0, 1.0);
        renderer.start_post_blur_layer(bar);
        fill(renderer, bar.shrink(20.0), faint);
        let count = rect(520.0, 400.0, 4.0 + (form.words % 7) as f32 * 9.0, 10.0);
        fill(renderer, count, Color::BLACK);
        renderer.end_post_blur_layer();
    }
    if form.dialog {
        renderer.start_post_blur_layer(all());
        fill(renderer, all(), Color::from_rgba(0.0, 0.0, 0.0, 0.3));
        renderer.end_post_blur_layer();
        let dialog = rect(180.0, 120.0, 280.0, 160.0);
        renderer.draw_backdrop_blur_with_fade(dialog, 10.0, [30.0; 4], 0, 0.0, 0.0, 1.0);
        renderer.start_post_blur_layer(dialog);
        fill(renderer, dialog.shrink(16.0), faint);
        if form.written {
            fill(renderer, rect(220.0, 180.0, 2.0, 18.0), Color::BLACK);
        }
        renderer.end_post_blur_layer();
    }
}

/// A caret, words, a selection and a growing box, alone or as the page moves under them.
#[test]
#[ignore = "needs a GPU adapter"]
fn what_changes_on_glass_is_drawn_as_a_whole_frame_is() {
    let (mut on_glass, mut after_left) = (0, 0);
    for seed in 0..12 {
        let mut dice = super::random::Dice(seed);
        let mut below = |n: usize| (dice.unit() * n as f32) as usize;
        let scale = [1.0, 1.5, 2.0, 3.0][seed as usize % 4];
        let viewport = Viewport::with_physical_size(
            Size::new((W as f32 * scale) as u32, (H as f32 * scale) as u32),
            scale,
        );
        let size = viewport.physical_size();
        let mut kept = renderer();
        let mut whole = renderer();
        let format = kept.engine.format;
        let mut window = Window::new(&kept, size, format, 3);
        let mut other = Window::new(&whole, size, format, 1);
        let mut form = Form {
            scroll: 0.0,
            lines: 0,
            caret: None,
            words: 3,
            selected: false,
            dialog: false,
            written: false,
            beside: seed % 3 == 0,
            left: seed % 2 == 1,
        };

        for frame in 0..40 {
            for _ in 0..[1, 1, 1, 2][below(4)] {
                match below(16) {
                    0 => form.scroll += 3.0,
                    1 => form.lines = below(3),
                    2 => form.selected = !form.selected,
                    3 => form.dialog = !form.dialog,
                    4 => form.beside = !form.beside,
                    5 => {}
                    6 | 7 => form.written = !form.written,
                    8 | 9 => form.words = below(30),
                    10 | 11 => form.caret = Some((below(34), below(3))),
                    _ => form.caret = form.caret.is_none().then_some((form.words, 0)),
                }
            }
            let present = |window: &mut Window, renderer: &mut Renderer| {
                renderer.reset(Rectangle::with_size(viewport.logical_size()));
                draw_form(renderer, form);
                window
                    .present(renderer, &viewport, Color::WHITE, false)
                    .expect("presented")
            };
            let shown = present(&mut window, &mut kept);
            on_glass += usize::from(kept.over_glass.is_some());
            after_left += usize::from(form.left && kept.over_glass.is_some());
            whole.forget_frame();
            let expected = present(&mut other, &mut whole);
            assert!(shown == expected, "scene {seed}, frame {frame} differs");
        }
    }
    assert!(on_glass > 50, "{on_glass} frames drawn on kept glass");
    assert!(after_left > 20, "{after_left} beside glass drawn before");
}
