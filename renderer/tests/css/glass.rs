//! Glass (`backdrop-filter`) in every kind of group: it sees what is below it, wherever that was
//! drawn, and what comes after it is drawn over it. Each scene is drawn by both renderers.
use super::{differing, paint, physical_size};
use crate::scenes::Target;

use iced_graphics::core::renderer::{Filter, Group, Headless, Quad};
use iced_graphics::core::{Color, Degrees, Matrix, Point, Rectangle, Size, Vector, border};

const SCALES: [f32; 3] = [1.0, 1.5, 2.0];

/// Each scene, and how much of it may differ between the renderers.
const SCENES: [(&str, f32); 12] = [
    ("plain", 0.002),
    ("round", 0.002),
    ("nested", 0.002),
    ("in glass", 0.002),
    ("overlapping", 0.002),
    ("moved", 0.002),
    ("scaled", 0.01),
    ("turned", 0.01),
    ("turned glass", 0.01),
    ("faded", 0.004),
    ("scrolled", 0.002),
    ("recolored", 0.002),
];

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
    Rectangle::new(Point::new(x, y), Size::new(width, height))
}

fn quad<R: Target>(renderer: &mut R, bounds: Rectangle, radius: f32, color: Color) {
    renderer.fill_quad(
        Quad {
            bounds,
            border: border::rounded(radius),
            snap: true,
            ..Quad::default()
        },
        color,
    );
}

/// Bars, which a blur melts together.
fn bars<R: Target>(renderer: &mut R, bounds: Rectangle) {
    let colors = [
        Color::from_rgb8(0xff, 0x2d, 0x55),
        Color::from_rgb8(0x34, 0xc7, 0x59),
        Color::from_rgb8(0x34, 0x78, 0xf6),
        Color::WHITE,
    ];
    let mut x = 0.0;
    for color in colors.iter().cycle() {
        if x >= bounds.width {
            break;
        }
        let width = 10.0_f32.min(bounds.width - x);
        quad(
            renderer,
            rect(bounds.x + x, bounds.y, width, bounds.height),
            0.0,
            *color,
        );
        x += 10.0;
    }
}

fn glass<R: Target>(renderer: &mut R, bounds: Rectangle, radius: f32) {
    renderer.draw_backdrop_filters(bounds, [radius; 4], &[Filter::Blur(6.0)]);
    quad(
        renderer,
        bounds,
        radius,
        Color::from_rgba8(255, 255, 255, 0.2),
    );
}

fn group<R: Target>(
    renderer: &mut R,
    bounds: Rectangle,
    transform: Matrix,
    draw: impl FnOnce(&mut R),
) {
    let group = Group {
        transform,
        ..Group::default()
    };
    renderer.with_group(bounds, &group, draw);
}

/// Where a mark drawn after the glass is in every scene that has one.
const MARK: Rectangle = Rectangle {
    x: 60.0,
    y: 60.0,
    width: 30.0,
    height: 20.0,
};

fn draw<R: Target>(scene: &str, renderer: &mut R) {
    let card = rect(40.0, 30.0, 240.0, 140.0);
    let pane = rect(60.0, 50.0, 200.0, 100.0);
    match scene {
        "plain" => {
            bars(renderer, card);
            glass(renderer, pane, 20.0);
            quad(renderer, MARK, 0.0, Color::BLACK);
        }
        // A card that cuts its corners, with glass out to its edges.
        "round" => {
            bars(renderer, rect(0.0, 0.0, 320.0, 60.0));
            renderer.with_layer_rounded(card, 40.0.into(), |renderer| {
                bars(renderer, rect(80.0, 40.0, 100.0, 100.0));
                glass(renderer, card, 0.0);
                quad(renderer, MARK, 0.0, Color::BLACK);
                quad(
                    renderer,
                    rect(40.0, 30.0, 30.0, 30.0),
                    0.0,
                    Color::from_rgb8(0xff, 0xcc, 0),
                );
            });
        }
        "nested" => {
            bars(renderer, card);
            renderer.with_layer_rounded(card, 40.0.into(), |renderer| {
                renderer.with_layer_rounded(rect(70.0, 40.0, 180.0, 130.0), 30.0.into(), |r| {
                    glass(r, rect(60.0, 30.0, 200.0, 130.0), 50.0);
                    quad(r, rect(200.0, 90.0, 30.0, 20.0), 0.0, Color::BLACK);
                });
            });
        }
        "in glass" => {
            bars(renderer, card);
            glass(renderer, rect(50.0, 40.0, 220.0, 120.0), 20.0);
            quad(renderer, rect(90.0, 60.0, 40.0, 80.0), 0.0, Color::BLACK);
            glass(renderer, rect(80.0, 55.0, 100.0, 60.0), 16.0);
            quad(renderer, MARK, 0.0, Color::BLACK);
        }
        "overlapping" => {
            bars(renderer, card);
            for step in 0..4 {
                let step = step as f32;
                glass(
                    renderer,
                    rect(50.0 + 40.0 * step, 40.0 + 20.0 * step, 70.0, 50.0),
                    12.0,
                );
            }
        }
        "moved" => {
            bars(renderer, card);
            renderer.with_layer_rounded(card, 40.0.into(), |renderer| {
                let moved = Matrix::translate(60.0, 30.0);
                group(renderer, pane, moved, |renderer| {
                    glass(renderer, pane, 20.0);
                });
            });
        }
        "scaled" | "turned" => {
            bars(renderer, card);
            let transform = match scene {
                "scaled" => Matrix::scale(1.2, 1.2),
                _ => Matrix::rotate(Degrees(12.0)),
            }
            .around(Point::new(160.0, 100.0));
            group(renderer, pane, transform, |renderer| {
                renderer.with_layer_rounded(pane, 24.0.into(), |renderer| {
                    quad(renderer, rect(60.0, 50.0, 60.0, 100.0), 0.0, Color::BLACK);
                    glass(renderer, rect(60.0, 50.0, 140.0, 100.0), 0.0);
                    quad(
                        renderer,
                        rect(130.0, 80.0, 30.0, 30.0),
                        0.0,
                        Color::from_rgb8(0xff, 0xcc, 0),
                    );
                });
            });
        }
        "turned glass" => {
            bars(renderer, card);
            renderer.with_layer_rounded(card, 40.0.into(), |renderer| {
                let turned = Matrix::rotate(Degrees(-10.0)).around(Point::new(160.0, 100.0));
                group(renderer, pane, turned, |renderer| {
                    glass(renderer, pane, 20.0);
                });
            });
        }
        // Glass in a faded group sees only the group.
        "faded" => {
            bars(renderer, card);
            let faded = Group {
                opacity: 0.6,
                backdrop_root: true,
                ..Group::default()
            };
            renderer.with_group(card, &faded, |renderer| {
                quad(renderer, rect(70.0, 40.0, 60.0, 80.0), 0.0, Color::BLACK);
                glass(renderer, pane, 20.0);
            });
        }
        "scrolled" => {
            renderer.with_layer_rounded(card, 30.0.into(), |renderer| {
                renderer.with_translation(Vector::new(0.0, -37.0), |renderer| {
                    bars(renderer, rect(40.0, 30.0, 240.0, 400.0));
                    for row in 0..5 {
                        let top = 50.0 + 45.0 * row as f32;
                        glass(renderer, rect(50.0, top, 220.0, 35.0), 10.0);
                    }
                });
            });
        }
        "recolored" => {
            bars(renderer, card);
            renderer.draw_backdrop_filters(
                pane,
                [20.0, 0.0, 40.0, 5.0],
                &[
                    Filter::Blur(3.0),
                    Filter::Saturate(1.8),
                    Filter::Brightness(0.8),
                ],
            );
        }
        _ => unreachable!("no scene is named {scene}"),
    }
}

fn pixels<R: Target + Headless>(renderer: &str, scene: &str, scale: f32) -> Vec<u8> {
    let pixels = paint::<R>(renderer, scale, |renderer| {
        renderer.with_css(|renderer| draw(scene, renderer));
    });
    if let Some(out) = std::env::var_os("ICED_CSS_OUT") {
        let size = physical_size(scale);
        let name = format!("glass-{}@{scale}-{renderer}.png", scene.replace(' ', "-"));
        image::save_buffer(
            std::path::Path::new(&out).join(name),
            &pixels,
            size.width,
            size.height,
            image::ExtendedColorType::Rgba8,
        )
        .expect("Save a scene");
    }
    pixels
}

fn at(pixels: &[u8], scale: f32, x: f32, y: f32) -> [u8; 3] {
    let width = physical_size(scale).width as usize;
    let index = ((y * scale) as usize * width + (x * scale) as usize) * 4;
    [pixels[index], pixels[index + 1], pixels[index + 2]]
}

/// What has to be true of each scene, whatever draws it.
fn holds<R: Target + Headless>(renderer: &str) {
    for scale in SCALES {
        let of = |scene| pixels::<R>(renderer, scene, scale);

        // What comes after glass is as sharp over a corner as anywhere, and cut by it.
        let round = of("round");
        for (x, y) in [(60.5, 60.5), (88.5, 60.5), (60.5, 78.5), (88.5, 78.5)] {
            assert_eq!(
                at(&round, scale, x, y),
                [0; 3],
                "{renderer}@{scale} {x} {y}"
            );
        }
        assert_eq!(
            at(&round, scale, 41.0, 100.0),
            [255; 3],
            "{renderer}@{scale}: nothing is below the glass there"
        );
        assert_eq!(at(&round, scale, 66.0, 50.0), [255, 204, 0]);
        // It melts the bars of the card together.
        let bar = |x| at(&round, scale, x, 100.0);
        for x in [100, 110, 120, 130, 140] {
            let (one, next) = (bar(x as f32 + 5.0), bar(x as f32 + 15.0));
            let apart = one.iter().zip(next).map(|(a, b)| a.abs_diff(b)).max();
            assert!(apart < Some(120), "{renderer}@{scale}: {one:?} {next:?}");
        }

        // Glass moved past the round card that holds it stays in the card.
        let moved = of("moved");
        let without = paint::<R>(renderer, scale, |renderer| {
            bars(renderer, rect(40.0, 30.0, 240.0, 140.0));
        });
        for (x, y) in [(284.0, 100.0), (278.0, 166.0), (200.0, 172.0), (60.0, 90.0)] {
            let (found, expected) = (at(&moved, scale, x, y), at(&without, scale, x, y));
            assert_eq!(found, expected, "{renderer}@{scale} {x} {y}");
        }

        // Glass in a faded group lets the page through as sharp as it is.
        let faded = of("faded");
        let bar = |x| at(&faded, scale, x, 140.0);
        let apart = bar(205.0)
            .iter()
            .zip(bar(215.0))
            .map(|(a, b)| a.abs_diff(b))
            .max();
        assert!(apart > Some(60), "{renderer}@{scale}: {apart:?}");

        // Glass over glass sees the one below, and what is drawn on it.
        let nested = of("in glass");
        let [r, g, b] = at(&nested, scale, 128.0, 85.0);
        assert!(
            r > 30 && g > 30 && b > 30,
            "{renderer}@{scale}: the bar is soft"
        );
        assert_eq!(at(&nested, scale, 110.0, 130.0), [0; 3]);
    }
}

#[test]
fn glass_holds() {
    holds::<iced_tiny_skia::Renderer>("tiny-skia");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn glass_holds_on_a_gpu() {
    holds::<iced_wgpu::Renderer>("wgpu");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn both_renderers_draw_the_same_glass() {
    let mut failed = Vec::new();
    for (scene, tolerance) in SCENES {
        for scale in SCALES {
            let software = pixels::<iced_tiny_skia::Renderer>("tiny-skia", scene, scale);
            let gpu = pixels::<iced_wgpu::Renderer>("wgpu", scene, scale);
            let some = differing(&software, &gpu, 16);
            println!("{scene}@{scale}: {:.3}% differ", some * 100.0);
            if some > tolerance {
                failed.push((scene, scale, some));
            }
        }
    }
    assert!(failed.is_empty(), "differ: {failed:?}");
}
