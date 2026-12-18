//! What glass costs: how often the frame's pass stops for it, and what it holds. The tests draw
//! on a GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu --features css -- --ignored glass_tests` on a machine with one.
#![cfg(feature = "css")]
use crate::Renderer;
use crate::core::renderer::{Filter, Group, Headless, Quad};
use crate::core::{
    Color, Font, Matrix, Pixels, Point, Rectangle, Renderer as _, Size, Vector, border,
};
use crate::graphics::Viewport;
use crate::pass_tests;

const WIDTH: u32 = 500;
const HEIGHT: u32 = 400;

fn renderer() -> Renderer {
    futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter")
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
    Rectangle::new(Point::new(x, y), Size::new(width, height))
}

fn quad(renderer: &mut Renderer, bounds: Rectangle, color: Color) {
    renderer.fill_quad(
        Quad {
            bounds,
            border: border::rounded(2.0),
            ..Quad::default()
        },
        color,
    );
}

/// Draws a frame. Returns how often a pass stopped in it, and its pixels.
fn frame(renderer: &mut Renderer, draw: impl Fn(&mut Renderer)) -> (u32, Vec<u8>) {
    let screen = rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32);
    renderer.reset(screen);
    renderer.with_css(|renderer| {
        for bar in 0..25 {
            let color = [Color::BLACK, Color::WHITE, Color::from_rgb(0.9, 0.2, 0.3)][bar % 3];
            quad(renderer, rect(bar as f32 * 20.0, 0.0, 20.0, 400.0), color);
        }
        draw(renderer);
    });
    let viewport = Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), 1.0);
    let _ = pass_tests::take_resumed();
    let pixels = renderer.screenshot(&viewport, Color::WHITE);
    (pass_tests::take_resumed(), pixels)
}

/// The frame, drawn by a renderer that drew nothing before.
fn fresh(draw: impl Fn(&mut Renderer)) -> (u32, Vec<u8>) {
    frame(&mut renderer(), draw)
}

/// Where card `index` of twenty is.
fn slot(index: usize) -> Rectangle {
    rect(
        10.0 + (index % 5) as f32 * 98.0,
        10.0 + (index / 5) as f32 * 98.0,
        88.0,
        88.0,
    )
}

fn glass(renderer: &mut Renderer, bounds: Rectangle) {
    renderer.draw_backdrop_filters(bounds, [12.0; 4], &[Filter::Blur(6.0)]);
    quad(
        renderer,
        rect(bounds.x + 20.0, bounds.y + 20.0, 30.0, 10.0),
        Color::BLACK,
    );
}

fn twenty(renderer: &mut Renderer) {
    for index in 0..20 {
        glass(renderer, slot(index));
    }
}

/// Twenty cards that cut their corners, each with glass in it.
fn twenty_round(renderer: &mut Renderer) {
    for index in 0..20 {
        let card = slot(index);
        renderer.with_layer_rounded(card, 20.0.into(), |renderer| {
            renderer.with_group(card, &Group::default(), |renderer| {
                glass(renderer, card);
            });
        });
    }
}

/// Twenty cards drawn through a matrix, each with glass in it.
fn twenty_moved(renderer: &mut Renderer, matrix: Matrix) {
    for index in 0..20 {
        let card = slot(index);
        let group = Group {
            transform: matrix.around(card.center()),
            ..Group::default()
        };
        renderer.with_group(card, &group, |renderer| {
            renderer.with_layer_rounded(card, 20.0.into(), |renderer| {
                glass(renderer, card);
            });
        });
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn glass_apart_stops_the_frame_once() {
    assert_eq!(fresh(|_| {}).0, 0);
    assert_eq!(fresh(|renderer| glass(renderer, slot(0))).0, 1);
    assert_eq!(fresh(twenty).0, 1);
    assert_eq!(fresh(twenty_round).0, 1);
    for matrix in [
        Matrix::translate(3.0, 2.0),
        Matrix::scale(0.9, 0.9),
        Matrix::rotate(crate::core::Degrees(5.0)),
    ] {
        assert_eq!(fresh(|renderer| twenty_moved(renderer, matrix)).0, 1);
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn glass_over_glass_stops_for_each() {
    let overlapping = |renderer: &mut Renderer| {
        for index in 0..20 {
            let step = index as f32 * 10.0;
            glass(renderer, rect(step, step, 120.0, 120.0));
        }
    };
    assert_eq!(fresh(overlapping).0, 20);

    // Two rows apart, each of two over one another: the rows look together.
    let pairs = |renderer: &mut Renderer| {
        for top in [0.0, 200.0] {
            glass(renderer, rect(10.0, top, 120.0, 120.0));
        }
        for top in [0.0, 200.0] {
            glass(renderer, rect(60.0, top, 120.0, 120.0));
        }
    };
    assert_eq!(fresh(pairs).0, 2);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn glass_over_what_did_not_change_is_kept() {
    let scene = |mark: f32, under: f32| {
        move |renderer: &mut Renderer| {
            quad(renderer, rect(20.0, under, 8.0, 8.0), Color::BLACK);
            quad(renderer, rect(mark, 200.0, 20.0, 20.0), Color::BLACK);
            glass(renderer, rect(10.0, 10.0, 100.0, 100.0));
            renderer.with_layer_rounded(rect(10.0, 250.0, 100.0, 100.0), 20.0.into(), |renderer| {
                glass(renderer, rect(0.0, 240.0, 100.0, 100.0));
            });
        }
    };
    let mut renderer = renderer();
    let mut next = |scene: &dyn Fn(&mut Renderer)| {
        let (stops, pixels) = frame(&mut renderer, scene);
        assert_eq!(pixels, fresh(scene).1, "what is kept is what is drawn anew");
        stops
    };
    assert_eq!(next(&scene(200.0, 40.0)), 1);
    assert_eq!(next(&scene(200.0, 40.0)), 0);
    // Something moves next to them.
    assert_eq!(next(&scene(210.0, 40.0)), 0);
    assert_eq!(next(&scene(220.0, 40.0)), 0);
    // Something moves under one.
    assert_eq!(next(&scene(220.0, 50.0)), 1);
    assert_eq!(next(&scene(220.0, 50.0)), 0);
    // A group elsewhere moves.
    let moved = |by: f32| {
        move |renderer: &mut Renderer| {
            let group = Group {
                transform: Matrix::rotate(crate::core::Degrees(by))
                    .around(Point::new(300.0, 300.0)),
                ..Group::default()
            };
            let card = rect(250.0, 250.0, 100.0, 100.0);
            renderer.with_group(card, &group, |renderer| {
                quad(renderer, card, Color::WHITE);
                glass(renderer, card);
            });
            glass(renderer, rect(10.0, 10.0, 100.0, 100.0));
        }
    };
    assert_eq!(next(&moved(5.0)), 1);
    assert_eq!(next(&moved(5.0)), 0);
    let _ = next(&moved(10.0));
    assert_eq!(renderer.glass.reused(), 1);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn what_glass_holds_stays_flat_and_goes_with_it() {
    let mut renderer = renderer();
    let mut most = Vec::new();
    for number in 0..1000 {
        let (_, _) = frame(&mut renderer, |renderer| {
            renderer.with_layer_rounded(rect(0.0, 0.0, 500.0, 400.0), 30.0.into(), |renderer| {
                let scrolled = Vector::new(0.0, -(number as f32 * 7.0) % 980.0);
                renderer.with_translation(scrolled, |renderer| {
                    for row in 0..16 {
                        glass(renderer, rect(20.0, 20.0 + row as f32 * 98.0, 400.0, 80.0));
                    }
                });
            });
        });
        most.push(renderer.group_pool.pixels() + renderer.glass.held());
    }
    let peak = |frames: &[u64]| frames.iter().max().copied().unwrap_or_default();
    let (early, late) = (peak(&most[..150]), peak(&most[850..]));
    println!("held: {early} pixels by frame 150, {late} by frame 1000");
    assert!(late <= early, "{late} > {early}");
    // Each is no larger than the glass, so together they are a few frames at most.
    assert!(early <= 4 * u64::from(WIDTH * HEIGHT), "{early}");

    for _ in 0..5 {
        let _ = frame(&mut renderer, |_| {});
    }
    assert_eq!(renderer.group_pool.pixels() + renderer.glass.held(), 0);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn glass_over_a_widgets_blur_sees_what_is_under_it() {
    let screen = rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32);
    let card = rect(100.0, 100.0, 200.0, 200.0);
    let draw = |glassy: bool| {
        move |renderer: &mut Renderer| {
            glass(renderer, rect(350.0, 50.0, 100.0, 100.0));
            renderer.draw_backdrop_blur(screen, 8.0, [0.0; 4], 1.0, 1.0);
            renderer.with_post_blur_layer(screen, |renderer| {
                for bar in 0..10 {
                    let color = [Color::BLACK, Color::WHITE][bar % 2];
                    let x = card.x + bar as f32 * 20.0;
                    quad(renderer, rect(x, card.y, 20.0, card.height), color);
                }
                if glassy {
                    let low = rect(card.x, 200.0, card.width, 100.0);
                    renderer.draw_backdrop_filters(low, [0.0; 4], &[Filter::Blur(12.0)]);
                }
            });
        }
    };
    let bars = |pixels: &[u8], y: u32| {
        let at = |x: u32| pixels[((y * WIDTH + x) * 4) as usize];
        at(190).abs_diff(at(210))
    };
    let mut tested = renderer();
    for _ in 0..3 {
        let (_, pixels) = frame(&mut tested, draw(true));
        assert!(bars(&pixels, 150) > 200, "{}", bars(&pixels, 150));
        assert!(bars(&pixels, 250) < 60, "{}", bars(&pixels, 250));
    }
    let (_, pixels) = frame(&mut tested, draw(false));
    assert!(bars(&pixels, 250) > 200, "{}", bars(&pixels, 250));
}
