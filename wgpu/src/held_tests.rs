//! What a held layer cuts. This draws on a GPU, so it is ignored by default; run it with
//! `cargo test -p iced_wgpu -- --ignored held_tests`.
use crate::Renderer;
use crate::core::renderer::{BackdropFilter, Headless, Quad};
use crate::core::{Color, Font, Pixels, Point, Rectangle, Renderer as _, Size};
use crate::graphics::Viewport;

const SIZE: Size<u32> = Size::new(120, 100);
const CARD: Rectangle = Rectangle {
    x: 20.0,
    y: 10.0,
    width: 80.0,
    height: 70.0,
};
const ROUND: f32 = 16.0;

fn quad(renderer: &mut Renderer, bounds: Rectangle, color: Color) {
    let quad = Quad {
        bounds,
        ..Quad::default()
    };
    renderer.fill_quad(quad, color);
}

/// Stripes, and over them a card whose ground, foot and blur each have a layer of their own.
fn page(renderer: &mut Renderer, card: bool) -> Vec<u8> {
    renderer.reset(Rectangle::with_size(Size::new(120.0, 100.0)));
    for row in 0..20 {
        let stripe = Rectangle::new(Point::new(0.0, row as f32 * 5.0), Size::new(120.0, 2.0));
        quad(renderer, stripe, Color::from_rgb8(200, 80, 10 * row));
    }
    if card {
        let foot = Rectangle {
            y: CARD.y + CARD.height - 30.0,
            height: 30.0,
            ..CARD
        };
        renderer.with_held_layer_rounded(CARD, ROUND.into(), |renderer| {
            renderer.with_layer(CARD, |renderer| quad(renderer, CARD, Color::BLACK));
            renderer.draw_backdrop_filter(BackdropFilter {
                bounds: foot,
                radius: 6.0,
                border_radius: [0.0; 4],
                fade_direction: 1,
                fade_start: 0.0,
                fade_end: 0.5,
                saturation: 1.0,
                software: true,
                snap: true,
            });
            renderer.with_post_blur_layer(foot, |renderer| {
                quad(renderer, foot, Color::from_rgba8(0, 0, 90, 0.5));
            });
        });
    }
    renderer.screenshot(
        &Viewport::with_physical_size(SIZE, 1.0),
        Color::from_rgb8(120, 120, 130),
    )
}

/// How far `at` is from the card's rounded edge, above 0 outside it.
fn outside(at: Point) -> f32 {
    let half = Size::new(CARD.width / 2.0, CARD.height / 2.0);
    let from = at - CARD.center();
    let x = from.x.abs() - (half.width - ROUND);
    let y = from.y.abs() - (half.height - ROUND);
    x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - ROUND
}

#[test]
#[ignore = "draws on a GPU"]
fn a_held_layer_rounds_the_layers_and_the_blur_in_it() {
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    let bare = page(&mut renderer, false);
    let carded = page(&mut renderer, true);
    let mut inside = 0;
    for (index, (bare, carded)) in bare.chunks(4).zip(carded.chunks(4)).enumerate() {
        let (x, y) = (index as u32 % SIZE.width, index as u32 / SIZE.width);
        let gap = outside(Point::new(x as f32 + 0.5, y as f32 + 0.5));
        if gap > 1.0 {
            assert_eq!(bare, carded, "({x}, {y}) is beside the card");
        } else if gap < -1.0 {
            assert!(carded[0] < 90, "({x}, {y}) is in the card: {carded:?}");
            inside += 1;
        }
    }
    assert!(inside > 4_000, "{inside}");
}

/// The lightest pixel of a blurred band across a black card that stands on a white page.
fn lightest_in_a_band(renderer: &mut Renderer, radius: f32) -> u8 {
    let page = Size::new(400.0, 300.0);
    let card = Rectangle::new(Point::new(101.0, 30.0), Size::new(198.0, 240.0));
    let band = Rectangle {
        y: 130.0,
        height: 40.0,
        ..card
    };
    renderer.reset(Rectangle::with_size(page));
    quad(renderer, Rectangle::with_size(page), Color::WHITE);
    renderer.with_held_layer_rounded(card, 8.0.into(), |renderer| {
        renderer.with_layer(card, |renderer| quad(renderer, card, Color::BLACK));
        renderer.draw_backdrop_blur(band, radius, [0.0; 4], 1.0, 1.0);
        renderer.with_post_blur_layer(band, |renderer| {
            quad(renderer, band, Color::TRANSPARENT);
        });
    });
    let shot = renderer.screenshot(
        &Viewport::with_physical_size(Size::new(400, 300), 1.0),
        Color::WHITE,
    );
    let rows = shot.chunks(4 * 400).skip(130).take(40);
    rows.flat_map(|row| &row[4 * 101..4 * 299])
        .copied()
        .enumerate()
        .filter_map(|(index, value)| (index % 4 != 3).then_some(value))
        .max()
        .expect("a band")
}

#[test]
#[ignore = "draws on a GPU"]
fn a_blur_in_a_held_layer_shows_nothing_beside_it() {
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    // The second is blurred on a halved copy where that is done.
    for radius in [6.0, 20.0] {
        assert_eq!(
            lightest_in_a_band(&mut renderer, radius),
            0,
            "radius {radius}"
        );
    }
}
