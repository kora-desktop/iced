//! How many render passes a frame and its groups begin. On a tiled GPU every pass stores the
//! whole target and the next one loads it again, so a frame stays in one. The tests draw on a
//! GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored pass_tests` on a machine with one.
use crate::Renderer;
use crate::core::renderer::{Headless, Quad};
use crate::core::{Border, Color, Font, Pixels, Rectangle, Renderer as _, Size};
use crate::graphics::Viewport;

use std::cell::Cell;

const WIDTH: u32 = 60;
const HEIGHT: u32 = 80;

thread_local! {
    static BEGUN: Cell<u32> = const { Cell::new(0) };
}

/// Counts a pass that the frame or one of its groups begins.
pub(crate) fn began() {
    BEGUN.with(|begun| begun.set(begun.get() + 1));
}

fn renderer(keep_groups: bool) -> Renderer {
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    renderer.keep_groups = keep_groups;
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

/// A window's ground, and rows scrolled part of the way under a clip.
fn list(renderer: &mut Renderer) {
    quad(renderer, screen(), 0.0, Color::from_rgb(0.1, 0.1, 0.12));
    renderer.with_layer(
        Rectangle::new([0.0, 4.0].into(), Size::new(60.0, 56.0)),
        |renderer| {
            for row in 0..5 {
                let y = -6.0 + row as f32 * 14.0;
                quad(
                    renderer,
                    Rectangle::new([4.0, y].into(), Size::new(44.0, 11.0)),
                    5.0,
                    Color::from_rgb(0.2, 0.3, 0.25),
                );
            }
        },
    );
}

/// A dimmed button under the list: a mark over a plate, faded as one.
fn button(renderer: &mut Renderer, x: f32, opacity: f32) {
    let plate = Rectangle::new([x, 64.0].into(), Size::new(20.0, 12.0));
    renderer.with_opacity(plate, opacity, |renderer| {
        quad(renderer, plate, 6.0, Color::from_rgb(0.3, 0.4, 0.9));
        quad(
            renderer,
            Rectangle::new([x + 7.0, 67.0].into(), Size::new(6.0, 6.0)),
            1.0,
            Color::WHITE,
        );
    });
}

/// One quad faded on its own.
fn mark(renderer: &mut Renderer) {
    let bounds = Rectangle::new([36.0, 64.0].into(), Size::new(20.0, 12.0));
    renderer.with_opacity(bounds, 0.5, |renderer| {
        quad(renderer, bounds, 6.0, Color::from_rgb(0.9, 0.4, 0.3));
    });
}

/// The passes the frame takes, and its pixels.
fn frame(renderer: &mut Renderer, scale: u32) -> (u32, Vec<u8>) {
    let viewport =
        Viewport::with_physical_size(Size::new(WIDTH * scale, HEIGHT * scale), scale as f32);
    BEGUN.with(|begun| begun.set(0));
    let pixels = renderer.screenshot(&viewport, Color::WHITE);

    (BEGUN.with(Cell::get), pixels)
}

/// The passes `scene` takes, and how far any channel of it is from the same scene with every
/// group composited where its layers come.
fn against_kept(scene: impl Fn(&mut Renderer), scale: u32) -> (u32, u8) {
    let mut ahead = renderer(false);
    scene(&mut ahead);
    let (passes, pixels) = frame(&mut ahead, scale);

    let mut kept = renderer(true);
    scene(&mut kept);
    let (_, expected) = frame(&mut kept, scale);

    assert_eq!(pixels.len(), expected.len());
    let apart = pixels
        .iter()
        .zip(&expected)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);

    (passes, apart)
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_plain_list_frame_is_one_pass() {
    let mut renderer = renderer(false);
    list(&mut renderer);

    assert_eq!(frame(&mut renderer, 1).0, 1);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_faded_quad_stays_in_the_pass_of_the_frame() {
    let scene = |renderer: &mut Renderer| {
        list(renderer);
        mark(renderer);
    };
    let (passes, apart) = against_kept(scene, 1);

    assert_eq!(passes, 1);
    // Faded once in its colour, not rounded to a texture first.
    assert!(apart <= 2, "{apart} apart");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_faded_button_is_drawn_ahead_of_the_frame() {
    let scene = |renderer: &mut Renderer| {
        list(renderer);
        button(renderer, 8.0, 0.5);
    };

    // Its texture, then the frame.
    assert_eq!(against_kept(scene, 1), (2, 0));
    assert_eq!(against_kept(scene, 2), (2, 0));
}

#[test]
#[ignore = "needs a GPU adapter"]
fn layers_after_a_group_drawn_ahead_keep_their_place() {
    let scene = |renderer: &mut Renderer| {
        list(renderer);
        button(renderer, 4.0, 0.5);
        mark(renderer);
        button(renderer, 32.0, 0.8);
        quad(
            renderer,
            Rectangle::new([0.0, 60.0].into(), Size::new(60.0, 2.0)),
            0.0,
            Color::from_rgba(1.0, 1.0, 1.0, 0.3),
        );
    };
    let (passes, apart) = against_kept(scene, 1);

    assert_eq!(passes, 3);
    assert!(apart <= 2, "{apart} apart");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_group_faded_to_nothing_takes_no_pass() {
    let scene = |renderer: &mut Renderer| {
        list(renderer);
        button(renderer, 8.0, 0.0);
    };

    assert_eq!(against_kept(scene, 1), (1, 0));
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_group_inside_a_group_is_composited_where_it_comes() {
    let scene = |renderer: &mut Renderer| {
        list(renderer);
        renderer.with_opacity(screen(), 0.5, |renderer| {
            button(renderer, 8.0, 0.5);
            button(renderer, 32.0, 0.5);
        });
    };
    let (passes, apart) = against_kept(scene, 1);

    assert!(passes > 2);
    assert_eq!(apart, 0);
}
