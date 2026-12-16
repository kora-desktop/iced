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
    blur: f32,
}

const STILL: Page = Page {
    scroll: 0.0,
    caret: None,
    typed: false,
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
        // On the glass: over what was kept of it.
        (typed, Drawn::Part),
        (typed, Drawn::Nothing),
        (caret(64.0), Drawn::Whole),
        (typed, Drawn::Whole),
        (STILL, Drawn::Whole),
        (typed, Drawn::Part),
        (STILL, Drawn::Part),
        (typed, Drawn::Part),
        (both, Drawn::Whole),
        (both, Drawn::Whole),
        (both, Drawn::Nothing),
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
