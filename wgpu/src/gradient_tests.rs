//! A linear gradient takes the colour of the segment a pixel lies in, and of its end stops
//! beyond them. They draw on a GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored gradient_tests` on a machine with one.
use crate::Renderer;
use crate::core::gradient::Linear;
use crate::core::renderer::{Headless, Quad};
use crate::core::{
    Background, Color, Font, Gradient, Pixels, Radians, Rectangle, Renderer as _, Size,
};
use crate::graphics::Viewport;

const WIDTH: u32 = 200;
const HEIGHT: u32 = 4;

/// The colours along the middle row of a frame filled with `gradient`, left to right.
fn row(gradient: Linear) -> Vec<[u8; 4]> {
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    let screen = Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32));
    renderer.reset(screen);
    renderer.fill_quad(
        Quad {
            bounds: screen,
            ..Quad::default()
        },
        Background::Gradient(Gradient::Linear(gradient)),
    );
    let viewport = Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), 1.0);
    let pixels = renderer.screenshot(&viewport, Color::BLACK);
    let y = (HEIGHT / 2) as usize;
    (0..WIDTH as usize)
        .map(|x| {
            let at = (y * WIDTH as usize + x) * 4;
            [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
        })
        .collect()
}

/// Left to right.
fn across() -> Linear {
    Linear::new(Radians(std::f32::consts::FRAC_PI_2))
}

/// Within a few steps of `expected`, or, near a stop, of it in the light channels: a dark
/// channel is the one sRGB stretches most.
fn near(pixel: [u8; 4], expected: [u8; 4]) -> bool {
    pixel
        .iter()
        .zip(expected)
        .all(|(a, b)| a.abs_diff(b) <= if b == 0 { 32 } else { 4 })
}

#[test]
#[ignore = "needs a GPU"]
fn each_pixel_takes_its_segment() {
    let gradient = across()
        .add_stop(0.2, Color::from_rgb(1.0, 0.0, 0.0))
        .add_stop(0.5, Color::from_rgb(0.0, 1.0, 0.0))
        .add_stop(0.8, Color::from_rgb(0.0, 0.0, 1.0));
    let pixels = row(gradient);

    // The end stops hold beyond them, each stop shows at its offset.
    for (x, expected) in [
        (10, [255, 0, 0, 255]),
        (99, [0, 255, 0, 255]),
        (190, [0, 0, 255, 255]),
    ] {
        assert!(near(pixels[x], expected), "pixel {x}: {:?}", pixels[x]);
    }
    // Between two stops, a blend of the two only.
    for (x, [r, g, b, _]) in [(70, pixels[70]), (130, pixels[130])] {
        let blend = if x < 100 {
            r > 60 && g > 60 && b < 8
        } else {
            r < 8 && g > 60 && b > 60
        };
        assert!(blend, "pixel {x}: {:?}", pixels[x]);
    }
}

#[test]
#[ignore = "needs a GPU"]
fn a_fade_of_many_stops_falls_smoothly() {
    // As a phone's edge fade: seven stops crowded into the last part of the box.
    let ground = Color::from_rgb(1.0, 1.0, 1.0);
    let gradient = (0..=6u8).fold(across(), |fade, step| {
        let t = f32::from(step) / 6.0;
        let left = 1.0 - t * t * (3.0 - 2.0 * t);
        fade.add_stop(0.6 + 0.4 * t, ground.scale_alpha(left))
    });
    let pixels = row(gradient);

    // Solid up to the first stop, then darker step by step to black at the end.
    assert!(near(pixels[50], [255, 255, 255, 255]), "{:?}", pixels[50]);
    assert!(pixels[199][0] < 70, "{:?}", pixels[199]);
    for x in 121..200 {
        assert!(
            u16::from(pixels[x][0]) <= u16::from(pixels[x - 1][0]) + 1,
            "pixel {x} is lighter than the one before: {:?} after {:?}",
            pixels[x],
            pixels[x - 1]
        );
    }
    assert!(
        pixels[140][0] > pixels[180][0] + 40,
        "{:?} {:?}",
        pixels[140],
        pixels[180]
    );
}
