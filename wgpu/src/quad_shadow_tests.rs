//! The quad shaders draw every kind of shadow as they did before the blur had one call site.
//!
//! These draw on a GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored quad_shadow_tests` on a machine with one.
use crate::Renderer;
use crate::core::renderer::{Headless, Quad};
use crate::core::{
    Background, Border, Color, Font, Gradient, Pixels, Radians, Rectangle, Renderer as _, Shadow,
    Size, Vector, gradient, border,
};
use crate::graphics::Viewport;

const WIDTH: u32 = 360;
const HEIGHT: u32 = 240;

/// A shadow of every kind, outset and inset, sharp and blurred, grown and shrunk, on rounded and
/// square boxes, over solid and gradient fills.
fn scene(renderer: &mut Renderer) {
    let shadows = [
        (Vector::new(4.0, 6.0), 12.0, 0.0, false),
        (Vector::new(-3.0, 2.0), 0.0, 3.0, false),
        (Vector::new(0.0, 0.0), 30.0, -4.0, false),
        (Vector::new(2.0, 3.0), 10.0, 0.0, true),
        (Vector::new(-4.0, 0.0), 0.0, 2.0, true),
        (Vector::new(0.0, 5.0), 24.0, 6.0, true),
    ];
    let radii = [0.0, 6.0, 40.0];

    for (row, gradient) in [false, true].into_iter().enumerate() {
        for (column, (offset, blur_radius, spread_radius, inset)) in
            shadows.into_iter().enumerate()
        {
            let radius = radii[(row + column) % radii.len()];
            let bounds = Rectangle::new(
                [12.0 + column as f32 * 58.0, 24.0 + row as f32 * 110.0].into(),
                Size::new(40.0, 70.0),
            );
            let background = if gradient {
                Background::Gradient(Gradient::Linear(
                    gradient::Linear::new(Radians(0.7))
                        .add_stop(0.0, Color::from_rgb(0.9, 0.3, 0.2))
                        .add_stop(1.0, Color::from_rgb(0.2, 0.4, 0.9)),
                ))
            } else {
                Background::Color(Color::from_rgb(0.95, 0.9, 0.6))
            };

            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border {
                        color: Color::from_rgb(0.1, 0.5, 0.3),
                        width: (column % 3) as f32,
                        radius: border::Radius::from(radius),
                        ..Border::default()
                    },
                    shadow: Shadow {
                        color: Color::from_rgba(0.0, 0.0, 0.2, 0.6),
                        offset,
                        blur_radius,
                        spread_radius,
                        inset,
                    },
                    ..Quad::default()
                },
                background,
            );
        }
    }
}

fn render() -> Vec<u8> {
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    renderer.reset(Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32)));
    scene(&mut renderer);
    renderer.screenshot(
        &Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), 1.0),
        Color::WHITE,
    )
}

#[test]
#[ignore = "needs a GPU adapter"]
fn shadows_draw_as_before() {
    let now = render();
    let before = crate::shader::lab::before(render);

    assert_eq!(now.len(), before.len());

    let mut worst = 0;
    let mut different = 0;
    for (a, b) in now.iter().zip(&before) {
        let difference = a.abs_diff(*b);
        worst = worst.max(difference);
        different += usize::from(difference > 0);
    }

    // Some shadow must be drawn, or the comparison proves nothing.
    assert!(now.iter().any(|&channel| channel < 200));
    assert!(
        worst <= 1,
        "{different} channels differ, by up to {worst}"
    );
}
