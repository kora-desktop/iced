//! A page with `backdrop-filter` is drawn whole, and leaves nothing behind in the frames around
//! it, whether those were kept or drawn straight to the window.
use super::cases::{H, W, Window, all, fill, rect};
use super::*;
use crate::core::renderer::Filter;

#[derive(Clone, Copy, Default)]
struct Page {
    /// Where a mark is on the page.
    mark: f32,
    /// A bar whose widget blurs the page.
    bar: bool,
    /// A card of CSS glass, turned when it is not 0.
    glass: Option<f32>,
}

fn draw(renderer: &mut Renderer, page: Page) {
    fill(renderer, all(), Color::WHITE);
    for row in 0..40 {
        let hue = (row * 37 % 100) as f32 / 100.0;
        let color = Color::from_rgb(hue, 1.0 - hue, 0.3);
        fill(renderer, rect(20.0, row as f32 * 22.0, 400.0, 14.0), color);
    }
    fill(renderer, rect(page.mark, 200.0, 12.0, 18.0), Color::BLACK);

    if let Some(angle) = page.glass {
        let card = rect(100.0, 120.0, 200.0, 160.0);
        let group = crate::core::renderer::Group {
            transform: crate::core::Matrix::rotate(crate::core::Degrees(angle))
                .around(card.center()),
            ..Default::default()
        };
        renderer.with_css(|renderer| {
            renderer.with_group(card, &group, |renderer| {
                renderer.draw_backdrop_filters(card, [20.0; 4], &[Filter::Blur(8.0)]);
                fill(renderer, rect(120.0, 140.0, 40.0, 10.0), Color::BLACK);
            });
        });
    }
    if page.bar {
        let bar = rect(0.0, 420.0, 640.0, 60.0);
        renderer.draw_backdrop_blur(bar, 8.0, [0.0; 4], 1.0, 1.0);
        renderer.with_post_blur_layer(bar, |renderer| {
            fill(
                renderer,
                bar.shrink(20.0),
                Color::from_rgba(1.0, 1.0, 1.0, 0.6),
            );
        });
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn frames_with_glass_and_around_them_leave_nothing_behind() {
    let (beside, at_the_edge, under) = (500.0, 301.0, 200.0);
    let page = |mark, glass, bar| Page { mark, bar, glass };
    let frames = [
        page(beside, None, false),
        page(beside + 20.0, None, false),
        // It comes, and the page moves beside it, at its edge and under it.
        page(beside, Some(0.0), false),
        page(beside + 20.0, Some(0.0), false),
        page(at_the_edge, Some(0.0), false),
        page(under, Some(0.0), false),
        page(under + 10.0, Some(0.0), false),
        page(under + 10.0, Some(0.0), false),
        page(under + 10.0, Some(6.0), false),
        // It goes.
        page(under + 10.0, None, false),
        page(under, None, false),
        // Right after frames with a widget's blur, which the window alone holds.
        page(under, None, true),
        page(under + 10.0, None, true),
        page(under + 10.0, Some(0.0), true),
        page(under, Some(0.0), true),
        page(beside, Some(0.0), true),
        page(beside, Some(0.0), false),
        page(beside, None, true),
        page(beside, None, true),
        page(under, None, true),
        page(under, Some(0.0), false),
        page(under, None, false),
    ];

    for scale in [1.0, 2.0] {
        let viewport = Viewport::with_physical_size(Size::new(W, H) * scale as u32, scale);
        let size = viewport.physical_size();
        let mut kept = renderer();
        let format = kept.engine.format;
        let mut window = Window::new(&kept, size, format, 3);
        for (index, page) in frames.iter().enumerate() {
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
            if page.glass.is_some() {
                assert_eq!(kept.drawn_region, None, "frame {index} at {scale}");
            }
        }
    }
}
