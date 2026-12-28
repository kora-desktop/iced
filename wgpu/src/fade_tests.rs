//! A fade is drawn as strips whose colors the GPU blends; these hold it to what the general
//! gradient shader draws. They draw on a GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored fade_tests`.
use crate::Renderer;
use crate::core::gradient::Linear;
use crate::core::renderer::{Headless, Quad};
use crate::core::{Color, Font, Pixels, Point, Radians, Rectangle, Renderer as _, Size};
use crate::graphics::Viewport;

use std::f32::consts::{FRAC_PI_2, PI};

const SIZE: Size<u32> = Size::new(210, 350);

fn renderer() -> Renderer {
    futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter")
}

/// Draws `fade` over colored stripes. Clipped to more than the window, it is a layer the
/// general shader draws.
fn draw(renderer: &mut Renderer, quad: Quad, fade: Linear, scale: f32, general: bool) -> Vec<u8> {
    let screen = Rectangle::with_size(Size::new(
        SIZE.width as f32 / scale,
        SIZE.height as f32 / scale,
    ));
    renderer.reset(screen);
    for row in 0..35 {
        renderer.fill_quad(
            Quad {
                bounds: Rectangle::new(
                    Point::new(0.0, row as f32 * 10.0),
                    Size::new(screen.width, 5.0),
                ),
                ..Quad::default()
            },
            Color::from_rgb8(255 - row * 7, 90, row * 7),
        );
    }
    if general {
        renderer.with_layer_rounded(screen.expand(8.0), 4.0.into(), |renderer| {
            renderer.fill_quad(quad, fade);
        });
    } else {
        renderer.with_layer(screen, |renderer| renderer.fill_quad(quad, fade));
    }
    renderer.screenshot(
        &Viewport::with_physical_size(SIZE, scale),
        Color::from_rgb8(20, 20, 24),
    )
}

/// The largest difference of a channel, and how many pixels differ at all.
fn apart(a: &[u8], b: &[u8]) -> (u8, usize) {
    let most = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max();
    let pixels = a.chunks(4).zip(b.chunks(4)).filter(|(a, b)| a != b).count();

    (most.unwrap_or_default(), pixels)
}

fn stops(angle: f32, stops: &[(f32, Color)]) -> Linear {
    stops
        .iter()
        .fold(Linear::new(Radians(angle)), |fade, (at, color)| {
            fade.add_stop(*at, *color)
        })
}

/// A ground that lets go of the page in a smooth curve, as a bar floating over it fades.
fn veil(angle: f32) -> Linear {
    let ground = Color::from_rgb8(22, 22, 26);
    let curve: Vec<_> = (0..=6)
        .map(|step| {
            let t = step as f32 / 6.0;
            let left = 1.0 - t * t * (3.0 - 2.0 * t);
            (0.6 + 0.4 * t, ground.scale_alpha(left))
        })
        .collect();

    stops(angle, &curve)
}

#[test]
#[ignore = "draws on a GPU"]
fn a_fade_looks_as_the_general_shader_draws_it() {
    let red = Color::from_rgb8(230, 40, 30);
    let blue = Color::from_rgba8(30, 60, 220, 0.4);
    let fades = [
        ("down", veil(PI)),
        ("up", veil(0.0)),
        ("right", veil(FRAC_PI_2)),
        ("left", veil(-FRAC_PI_2)),
        ("two stops", stops(PI, &[(0.0, red), (1.0, blue)])),
        ("one stop", stops(0.0, &[(0.3, red)])),
        ("inside", stops(PI, &[(0.25, red), (0.6, blue)])),
        (
            "a hard edge",
            stops(0.0, &[(0.0, red), (0.5, red), (0.5, blue), (1.0, blue)]),
        ),
        (
            "eight stops",
            stops(
                FRAC_PI_2,
                &[0.0, 0.1, 0.25, 0.4, 0.5, 0.7, 0.8, 1.0].map(|at| {
                    let shade = Color::from_rgb(at, 1.0 - at, 0.5);
                    (at, shade.scale_alpha(1.0 - at * 0.7))
                }),
            ),
        ),
    ];
    let mut renderer = renderer();

    for (scale, snap) in [(1.0, false), (1.75, false), (1.75, true), (3.0, false)] {
        for (name, fade) in fades {
            let quad = Quad {
                bounds: Rectangle::new(
                    Point::new(4.3, 7.6),
                    Size::new(190.3 / scale, 320.4 / scale),
                ),
                snap,
                ..Quad::default()
            };
            let strips = draw(&mut renderer, quad, fade, scale, false);
            let general = draw(&mut renderer, quad, fade, scale, true);
            let (most, pixels) = apart(&strips, &general);

            println!("{name} at {scale}, snapped {snap}: {most} apart, {pixels} pixels");
            assert!(
                most <= 1,
                "{name} at {scale}, snapped {snap}: {most} apart in {pixels} pixels"
            );
        }
    }
}
