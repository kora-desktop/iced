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

fn render(renderer: &mut Renderer, background: Color) -> Vec<u8> {
    renderer.screenshot(
        &Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), 1.0),
        background,
    )
}

fn same_with_and_without(scene: impl Fn(&mut Renderer), background: Color) {
    let mut drawn = renderer(true);
    scene(&mut drawn);
    let mut cleared = renderer(false);
    scene(&mut cleared);

    assert_eq!(
        render(&mut cleared, background),
        render(&mut drawn, background)
    );
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_chat_draws_the_same_with_its_ground_cleared() {
    same_with_and_without(chat, Color::TRANSPARENT);
    same_with_and_without(chat, Color::WHITE);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_ground_in_a_faded_group_draws_the_same() {
    same_with_and_without(
        |renderer| renderer.with_opacity(screen(), 0.5, chat),
        Color::WHITE,
    );
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_ground_under_a_rounded_clip_keeps_its_corners() {
    same_with_and_without(
        |renderer| renderer.with_layer_rounded(screen(), 12.0.into(), chat),
        Color::WHITE,
    );
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_scaled_frame_draws_the_same() {
    let viewport = Viewport::with_physical_size(Size::new(WIDTH * 2, HEIGHT * 2), 2.0);
    let mut drawn = renderer(true);
    chat(&mut drawn);
    let mut cleared = renderer(false);
    chat(&mut cleared);
    assert_eq!(
        cleared.screenshot(&viewport, Color::TRANSPARENT),
        drawn.screenshot(&viewport, Color::TRANSPARENT)
    );
}
