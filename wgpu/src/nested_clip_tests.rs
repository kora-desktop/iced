//! A layer in a rounded clip is cut to it and its corners, as what is drawn in it directly.
//! These draw on a GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored nested_clip_tests` on a machine with one.
use crate::Renderer;
use crate::core::renderer::{Headless, Quad};
use crate::core::{Color, Font, Pixels, Rectangle, Renderer as _, Size};
use crate::graphics::Viewport;

const SIDE: u32 = 60;
const RED: Color = Color::from_rgb(1.0, 0.0, 0.0);

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
    Rectangle::new([x, y].into(), Size::new(width, height))
}

fn frame() -> Rectangle {
    rect(0.0, 0.0, SIDE as f32, SIDE as f32)
}

/// Shorter than the corners of the card it is in.
fn foot() -> Rectangle {
    rect(10.0, 42.0, 40.0, 8.0)
}

fn fill(renderer: &mut Renderer, bounds: Rectangle, color: Color) {
    renderer.fill_quad(
        Quad {
            bounds,
            ..Quad::default()
        },
        color,
    );
}

/// A page of black and white stripes, with a rounded card whose foot `foot` draws.
fn page(scale: f32, foot: impl FnOnce(&mut Renderer)) -> Vec<u8> {
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    renderer.reset(frame());
    fill(&mut renderer, frame(), Color::WHITE);
    for stripe in 0..8 {
        let stripe = rect(stripe as f32 * 8.0, 0.0, 4.0, SIDE as f32);
        fill(&mut renderer, stripe, Color::BLACK);
    }
    renderer.with_layer_rounded(rect(10.0, 10.0, 40.0, 40.0), 14.0.into(), foot);
    let side = (SIDE as f32 * scale) as u32;
    let viewport = Viewport::with_physical_size(Size::new(side, side), scale);
    renderer.screenshot(&viewport, Color::WHITE)
}

/// The pixel at `x` and `y` of the page.
fn at(pixels: &[u8], scale: f32, x: f32, y: f32) -> &[u8] {
    let side = (SIDE as f32 * scale) as usize;
    let start = ((y * scale) as usize * side + (x * scale) as usize) * 4;
    &pixels[start..start + 4]
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_layer_in_a_rounded_clip_keeps_its_corners() {
    for scale in [1.0, 2.0] {
        let expected = page(scale, |renderer| fill(renderer, foot(), RED));
        let empty = page(scale, |_| {});
        let corner = at(&expected, scale, 10.0, 49.0);
        assert_eq!(corner, at(&empty, scale, 10.0, 49.0), "the corner is cut");
        assert_eq!(at(&expected, scale, 30.0, 49.0), [255, 0, 0, 255]);

        for bounds in [foot(), foot().expand(6.0)] {
            let layered = page(scale, |renderer| {
                renderer.with_layer(bounds, |renderer| fill(renderer, foot(), RED));
            });
            assert!(layered == expected, "a layer at {bounds:?}, {scale}x");
        }

        let after_a_blur = page(scale, |renderer| {
            renderer.with_post_blur_layer(foot(), |renderer| fill(renderer, foot(), RED));
        });
        assert_eq!(
            at(&after_a_blur, scale, 10.0, 49.0),
            corner,
            "a post-blur layer, {scale}x"
        );
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_blur_in_a_rounded_clip_keeps_its_corners() {
    for scale in [1.0, 2.0] {
        let empty = page(scale, |_| {});
        let blurred = page(scale, |renderer| {
            renderer.with_layer(foot(), |renderer| {
                renderer.draw_backdrop_blur(foot(), 8.0, [0.0; 4], 1.0, 1.0);
            });
        });
        for x in [10.0, 49.0] {
            assert_eq!(
                at(&blurred, scale, x, 49.0),
                at(&empty, scale, x, 49.0),
                "the corner at {x}, {scale}x"
            );
        }
        assert_ne!(
            at(&blurred, scale, 30.0, 46.0),
            at(&empty, scale, 30.0, 46.0),
            "the middle is blurred"
        );
    }
}
