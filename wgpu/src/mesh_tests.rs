//! These draw on a GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored mesh_tests` on a machine with one.
use crate::Renderer;
use crate::core::renderer::Headless;
use crate::core::{Color, Font, Pixels, Point, Rectangle, Renderer as _, Size, Transformation};
use crate::graphics::Viewport;
use crate::graphics::color;
use crate::graphics::gradient;
use crate::graphics::mesh::{GradientVertex2D, Indexed, Mesh, Renderer as _, SolidVertex2D};

const SIDE: u32 = 20;

/// A red square over the whole screen, drawn with the given indices.
fn square(indices: Vec<u32>, clip_bounds: Rectangle) -> Mesh {
    let side = SIDE as f32;
    let red = color::pack(Color::from_rgb(1.0, 0.0, 0.0));

    Mesh::Solid {
        buffers: Indexed {
            vertices: [[0.0, 0.0], [side, 0.0], [side, side], [0.0, side]]
                .into_iter()
                .map(|position| SolidVertex2D {
                    position,
                    color: red,
                })
                .collect(),
            indices,
        },
        transformation: Transformation::IDENTITY,
        clip_bounds,
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_mesh_after_a_clipped_one_draws_its_own_triangles() {
    let screen = Rectangle::with_size(Size::new(SIDE as f32, SIDE as f32));

    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    renderer.reset(screen);

    // Out of view, so it is skipped. Its indices would draw nothing.
    renderer.draw_mesh(square(
        vec![0, 0, 0, 0, 0, 0],
        Rectangle::new(Point::new(100.0, 100.0), Size::new(10.0, 10.0)),
    ));
    renderer.draw_mesh(square(vec![0, 1, 2, 0, 2, 3], screen));

    let pixels = renderer.screenshot(
        &Viewport::with_physical_size(Size::new(SIDE, SIDE), 1.0),
        Color::TRANSPARENT,
    );

    let center = ((SIDE / 2 * SIDE + SIDE / 2) * 4) as usize;
    assert_eq!(pixels[center..center + 4], [255, 0, 0, 255]);
}

/// Draws `gradient` over the whole screen as a mesh and returns the red of a pixel.
fn red_of(gradient: gradient::Gradient) -> impl Fn(u32, u32) -> i32 {
    let side = SIDE as f32;
    let screen = Rectangle::with_size(Size::new(side, side));
    let gradient = gradient.pack();

    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    renderer.reset(screen);
    renderer.draw_mesh(Mesh::Gradient {
        buffers: Indexed {
            vertices: [[0.0, 0.0], [side, 0.0], [side, side], [0.0, side]]
                .into_iter()
                .map(|position| GradientVertex2D { position, gradient })
                .collect(),
            indices: vec![0, 1, 2, 0, 2, 3],
        },
        transformation: Transformation::IDENTITY,
        clip_bounds: screen,
    });

    let pixels = renderer.screenshot(
        &Viewport::with_physical_size(Size::new(SIDE, SIDE), 1.0),
        Color::BLACK,
    );
    move |x, y| i32::from(pixels[((y * SIDE + x) * 4) as usize])
}

const RED: Color = Color::from_rgb(1.0, 0.0, 0.0);

#[track_caller]
/// Gradients are dithered, by up to four levels of a dark color on an sRGB target.
fn assert_near(red: i32, expected: i32) {
    assert!((red - expected).abs() <= 4, "{red} is not near {expected}");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_radial_gradient_is_round() {
    let red = red_of(
        gradient::Radial::elliptical(Point::new(10.0, 10.0), 10.0, 5.0)
            .add_stop(0.0, RED)
            .add_stop(1.0, Color::BLACK)
            .into(),
    );

    // Half a pixel off the centre, then as far left as right.
    assert!(red(10, 10) > 220);
    assert_near(red(4, 10), red(15, 10));
    // Pixel centres 0.559 of the way out to the side and 0.502 of the way down.
    if !color::GAMMA_CORRECTION {
        assert_near(red(15, 10), 112);
        assert_near(red(10, 12), 127);
    }
    assert_near(red(0, 0), 0);
    assert_near(red(10, 18), 0);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_conic_gradient_turns() {
    let red = red_of(
        gradient::Conic::new(Point::new(10.0, 10.0), 0.0)
            .add_stop(0.0, Color::BLACK)
            .add_stop(1.0, RED)
            .into(),
    );

    // An eighth of a turn into each quarter, counterclockwise from the right.
    if !color::GAMMA_CORRECTION {
        for (x, y, eighths) in [(14, 5, 1), (5, 5, 3), (5, 14, 5), (14, 14, 7)] {
            assert_near(red(x, y), 255 * eighths / 8);
        }
    }
    assert!(red(14, 5) < red(5, 5) && red(5, 5) < red(5, 14) && red(5, 14) < red(14, 14));
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_linear_gradient_is_even_and_keeps_its_last_color() {
    let red = red_of(
        gradient::Linear::new(Point::ORIGIN, Point::new(SIDE as f32, 0.0))
            .add_stop(0.0, Color::BLACK)
            .add_stop(0.5, RED)
            .into(),
    );

    if !color::GAMMA_CORRECTION {
        assert_near(red(2, 10), 255 / 4);
        assert_near(red(7, 10), 255 * 3 / 4);
    }
    assert_eq!(red(12, 10), 255);
    assert_eq!(red(19, 10), 255);
}
