//! Boxes look the same drawn whole or as a middle and the cells around it. They draw on a GPU,
//! so they are ignored by default; run them with `cargo test -p iced_wgpu -- --ignored box_tests`.
use crate::Renderer;
use crate::cached_tests::renderer;
use crate::core::renderer::Quad;
use crate::core::{Border, Color, Point, Rectangle, Renderer as _, Shadow, Size, Vector};
use crate::damage_tests::random::Dice;
use crate::graphics::Viewport;

const SCREEN: Size = Size::new(480.0, 320.0);

/// Small and large boxes over one another, some see-through.
fn boxes(dice: &mut Dice) -> Vec<(Quad, Color)> {
    let mut color = |least: f32| {
        let alpha = if dice.unit() < 0.5 { 1.0 } else { least };
        Color::from_rgba(dice.unit(), dice.unit(), dice.unit(), alpha)
    };
    let colors: Vec<_> = (0..50).map(|_| (color(0.4), color(0.5))).collect();

    colors
        .into_iter()
        .map(|(fill, edge)| {
            let most = if dice.unit() < 0.2 { 260.0 } else { 60.0 };
            // On quarters of a pixel.
            let mut length = |most: f32| (dice.unit() * most * 4.0).round() / 4.0;
            let quad = Quad {
                bounds: Rectangle::new(
                    Point::new(length(SCREEN.width) - 20.0, length(SCREEN.height) - 20.0),
                    Size::new(3.0 + length(most), 3.0 + length(most)),
                ),
                border: Border {
                    radius: length(30.0).into(),
                    width: (length(6.0) - 2.0).max(0.0),
                    color: edge,
                    ..Border::default()
                },
                ..Quad::default()
            };
            (quad, fill)
        })
        .collect()
}

fn draw(
    renderer: &mut Renderer,
    boxes: &[(Quad, Color)],
    scale: f32,
    whole: bool,
    _css: bool,
) -> Vec<u8> {
    renderer.reset(Rectangle::with_size(SCREEN));
    renderer.hint(scale);
    let far = Rectangle::with_size(SCREEN).expand(500.0);
    let fill = |renderer: &mut Renderer| {
        #[cfg(feature = "css")]
        if _css {
            renderer.start_css();
        }
        for (quad, color) in boxes {
            renderer.fill_quad(*quad, *color);
        }
        #[cfg(feature = "css")]
        if _css {
            renderer.end_css();
        }
    };
    // A layer with round corners draws every box whole. These are far outside the window.
    if whole {
        renderer.with_layer_rounded(far, 8.0.into(), fill);
    } else {
        renderer.with_layer(far, fill);
    }
    let size = Size::new(
        (SCREEN.width * scale) as u32,
        (SCREEN.height * scale) as u32,
    );
    renderer.screenshot(&Viewport::with_physical_size(size, scale), Color::WHITE)
}

#[test]
#[ignore = "draws on a GPU"]
fn boxes_look_the_same_whole_and_in_pieces() {
    let shadow = Quad {
        bounds: Rectangle::with_size(Size::new(40.0, 40.0)),
        shadow: Shadow {
            color: Color::BLACK,
            offset: Vector::new(2.0, 3.0),
            blur_radius: 6.0,
            ..Shadow::default()
        },
        ..Quad::default()
    };
    let mut renderer = renderer();
    let mut dice = Dice(7);
    for scene in 0..48 {
        // Once a shadow was drawn, its pipeline draws every whole box.
        if scene == 24 {
            let _ = draw(&mut renderer, &[(shadow, Color::WHITE)], 1.0, true, false);
        }
        let boxes = boxes(&mut dice);
        for scale in [1.0, 1.25, 2.0] {
            // Every other scene as CSS boxes, whose bordered corners are on whole pixels.
            let css = scene % 2 == 1;
            let whole = draw(&mut renderer, &boxes, scale, true, css);
            let mixed = draw(&mut renderer, &boxes, scale, false, css);
            let differ = whole
                .chunks(4)
                .zip(mixed.chunks(4))
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(differ, 0, "pixels of scene {scene} at {scale}");
        }
    }
}
