//! A frame clears to its first layer's ground instead of drawing it; these check it draws the
//! same pixels as drawing it. They draw on a GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored ground_tests` on a machine with one.
use crate::Renderer;
use crate::core::renderer::{Headless, Quad};
use crate::core::{Border, Color, Font, Pixels, Rectangle, Renderer as _, Size};
use crate::graphics::Viewport;

const WIDTH: u32 = 60;
const HEIGHT: u32 = 80;

fn renderer(keep_ground: bool) -> Renderer {
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    renderer.keep_ground = keep_ground;
    renderer.reset(screen());
    renderer
}

fn screen() -> Rectangle {
    Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32))
}

fn quad(renderer: &mut Renderer, bounds: Rectangle, radius: f32, color: Color) {
    renderer.fill_quad(
        Quad {
            bounds,
            border: Border::default().rounded(radius),
            ..Quad::default()
        },
        color,
    );
}

/// The window's ground and the pane's, bubbles, a translucent bar and a rounded list.
fn chat(renderer: &mut Renderer) {
    quad(renderer, screen(), 0.0, Color::from_rgb(0.1, 0.1, 0.12));
    quad(renderer, screen(), 0.0, Color::from_rgb(0.1, 0.1, 0.12));
    for row in 0..3 {
        let y = 10.0 + row as f32 * 22.0;
        quad(
            renderer,
            Rectangle::new([4.0, y].into(), Size::new(40.0, 18.0)),
            6.0,
            Color::from_rgb(0.2, 0.3, 0.25),
        );
    }
    quad(
        renderer,
        Rectangle::new([0.0, 0.0].into(), Size::new(60.0, 8.0)),
        0.0,
        Color::from_rgba(1.0, 1.0, 1.0, 0.3),
    );
    renderer.with_layer_rounded(
        Rectangle::new([8.0, 50.0].into(), Size::new(44.0, 26.0)),
        8.0.into(),
        |renderer| {
            quad(renderer, screen(), 0.0, Color::from_rgb(0.6, 0.2, 0.2));
        },
    );
}

/// Draws `scene` with its ground cleared and with it drawn, checks the pixels are the same,
/// and returns how many solids the cleared frame left out.
fn same_with_and_without(scene: impl Fn(&mut Renderer), background: Color) -> usize {
    same_at(scene, background, WIDTH, HEIGHT, 1.0)
}

fn same_at(
    scene: impl Fn(&mut Renderer),
    background: Color,
    width: u32,
    height: u32,
    scale: f32,
) -> usize {
    let (skipped, apart) = apart_at(scene, background, width, height, scale);
    assert_eq!(apart, 0);

    skipped
}

/// How many solids `scene` left out with its ground cleared, and how far any channel is from
/// the same scene with its ground drawn.
fn apart_at(
    scene: impl Fn(&mut Renderer),
    background: Color,
    width: u32,
    height: u32,
    scale: f32,
) -> (usize, u8) {
    let viewport = Viewport::with_physical_size(Size::new(width, height), scale);
    let logical = Rectangle::with_size(viewport.logical_size());

    let mut drawn = renderer(true);
    drawn.reset(logical);
    scene(&mut drawn);
    let mut cleared = renderer(false);
    cleared.reset(logical);
    scene(&mut cleared);

    let expected = drawn.screenshot(&viewport, background);
    assert_eq!(drawn.ground_skipped, 0);
    let pixels = cleared.screenshot(&viewport, background);
    assert_eq!(pixels.len(), expected.len());
    let apart = pixels
        .iter()
        .zip(&expected)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);

    (cleared.ground_skipped, apart)
}

/// One quad over the chat, inside an effect.
fn row(renderer: &mut Renderer) {
    quad(
        renderer,
        Rectangle::new([6.0, 30.0].into(), Size::new(30.0, 12.0)),
        4.0,
        Color::from_rgb(0.8, 0.7, 0.2),
    );
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_chat_draws_the_same_with_its_ground_cleared() {
    assert_eq!(same_with_and_without(chat, Color::TRANSPARENT), 2);
    assert_eq!(same_with_and_without(chat, Color::WHITE), 2);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_ground_in_a_faded_group_is_drawn() {
    let scene = |renderer: &mut Renderer| renderer.with_opacity(screen(), 0.5, chat);

    assert_eq!(same_with_and_without(scene, Color::WHITE), 0);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_ground_under_a_rounded_clip_is_drawn() {
    let scene = |renderer: &mut Renderer| renderer.with_layer_rounded(screen(), 12.0.into(), chat);

    assert_eq!(same_with_and_without(scene, Color::WHITE), 0);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_scaled_frame_draws_the_same() {
    assert_eq!(
        same_at(chat, Color::TRANSPARENT, WIDTH * 2, HEIGHT * 2, 2.0),
        2
    );
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_ground_is_cleared_at_a_size_the_scale_does_not_divide() {
    // 1920 / 1.2 * 1.2 is 1919.9999 in an f32.
    for (width, height, scale) in [(1920, 1200, 1.2), (1921, 1203, 1.75)] {
        let scene = |renderer: &mut Renderer| {
            let window =
                Rectangle::with_size(Size::new(width as f32 / scale, height as f32 / scale));
            quad(renderer, window, 0.0, Color::from_rgb(0.1, 0.1, 0.12));
            quad(renderer, window, 0.0, Color::from_rgb(0.1, 0.1, 0.12));
            row(renderer);
        };

        // A quad that is not snapped covers 0.9999 of its last pixels there: one step of a
        // channel at most.
        let (skipped, apart) = apart_at(scene, Color::WHITE, width, height, scale);
        assert_eq!(skipped, 2, "{width}x{height} at {scale}");
        assert!(apart <= 1, "{apart} apart at {width}x{height} at {scale}");
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn an_effect_above_the_ground_leaves_it_cleared() {
    let bounds = Rectangle::new([4.0, 28.0].into(), Size::new(40.0, 16.0));
    let faded = |renderer: &mut Renderer| {
        chat(renderer);
        renderer.with_gradient_fade(bounds, 0, 0.2, 0.8, 0.0, row);
    };
    let scaled = |renderer: &mut Renderer| {
        chat(renderer);
        renderer.with_cached_scale(bounds, 1.0, 0.9, row);
    };
    let cached = |renderer: &mut Renderer| {
        chat(renderer);
        renderer.with_cached_draw(7, bounds, row);
    };

    assert_eq!(same_with_and_without(faded, Color::WHITE), 2);
    assert_eq!(same_with_and_without(scaled, Color::WHITE), 2);
    assert_eq!(same_with_and_without(cached, Color::WHITE), 2);
}
