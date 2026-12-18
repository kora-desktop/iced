//! A pipeline built after start-up that the driver refuses leaves out only its feature.
//!
//! These draw on a GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored refused_tests` on a machine with one.
use crate::Renderer;
use crate::core::renderer::{Headless, Quad};
use crate::core::{
    Color, Font, Pixels, Point, Rectangle, Renderer as _, Shadow, Size, Transformation, Vector,
};
use crate::engine::refuse;
use crate::graphics::Viewport;
use crate::graphics::gradient::{self, Gradient};
use crate::graphics::mesh::{GradientVertex2D, Indexed, Mesh, Renderer as _};

const WIDTH: u32 = 40;
const HEIGHT: u32 = 20;

/// Draws `scene` with the driver refusing `refused`, if any, and returns its pixels and the
/// errors its device recorded.
fn draw(refused: Option<&'static str>, scene: impl Fn(&mut Renderer)) -> (Vec<u8>, u64) {
    refuse::set(refused);
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    renderer.reset(screen());
    scene(&mut renderer);
    let pixels = renderer.screenshot(
        &Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), 1.0),
        Color::BLACK,
    );
    refuse::set(None);

    (pixels, renderer.engine.health().error_count())
}

fn screen() -> Rectangle {
    Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32))
}

fn quad(renderer: &mut Renderer, bounds: Rectangle, color: Color, shadow: Shadow) {
    renderer.fill_quad(
        Quad {
            bounds,
            shadow,
            ..Quad::default()
        },
        color,
    );
}

/// The pixel's colour.
fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * WIDTH + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2]]
}

/// A quad whose shadow needs the full quad pipeline draws with the plain one, without it.
#[test]
#[ignore = "draws on a GPU"]
fn a_quad_draws_without_its_shadow_when_the_full_pipeline_is_refused() {
    let card = Rectangle::new([10.0, 5.0].into(), Size::new(20.0, 10.0));
    let shadowed = |renderer: &mut Renderer| {
        quad(
            renderer,
            card,
            Color::WHITE,
            Shadow {
                color: Color::from_rgb(1.0, 0.0, 0.0),
                offset: Vector::new(0.0, 0.0),
                blur_radius: 4.0,
                ..Shadow::default()
            },
        );
    };

    let (refused, errors) = draw(Some("quad full pipeline"), shadowed);
    let (plain, _) = draw(None, |renderer| {
        quad(renderer, card, Color::WHITE, Shadow::default());
    });
    let (drawn, _) = draw(None, shadowed);

    assert_eq!(errors, 0);
    assert_eq!(refused, plain);
    // Drawn with its pipeline, the shadow reddens the edge around the card.
    assert_ne!(pixel(&drawn, 8, 10), pixel(&plain, 8, 10));
}

/// A gradient mesh is left out, and what is drawn beside it still draws.
#[test]
#[ignore = "draws on a GPU"]
fn a_gradient_mesh_is_left_out_when_its_pipeline_is_refused() {
    let scene = |renderer: &mut Renderer| {
        quad(
            renderer,
            Rectangle::with_size(Size::new(WIDTH as f32 / 2.0, HEIGHT as f32)),
            Color::from_rgb(1.0, 0.0, 0.0),
            Shadow::default(),
        );
        let gradient: Gradient =
            gradient::Linear::new(Point::ORIGIN, Point::new(WIDTH as f32, 0.0))
                .add_stop(0.0, Color::WHITE)
                .add_stop(1.0, Color::WHITE)
                .into();
        let gradient = gradient.pack();
        let (left, right, bottom) = (WIDTH as f32 / 2.0, WIDTH as f32, HEIGHT as f32);
        renderer.draw_mesh(Mesh::Gradient {
            buffers: Indexed {
                vertices: [[left, 0.0], [right, 0.0], [right, bottom], [left, bottom]]
                    .into_iter()
                    .map(|position| GradientVertex2D { position, gradient })
                    .collect(),
                indices: vec![0, 1, 2, 0, 2, 3],
            },
            transformation: Transformation::IDENTITY,
            clip_bounds: screen(),
        });
    };

    let (refused, errors) = draw(Some("triangle gradient pipeline"), scene);
    let (drawn, _) = draw(None, scene);

    assert_eq!(errors, 0);
    assert_eq!(pixel(&refused, 5, 10), [255, 0, 0]);
    assert_eq!(pixel(&refused, 30, 10), [0, 0, 0]);
    assert_eq!(pixel(&drawn, 30, 10), [255, 255, 255]);
}

/// A faded group that cannot be composited draws at full opacity instead of not at all.
#[test]
#[ignore = "draws on a GPU"]
fn a_faded_group_draws_opaque_when_compositing_is_refused() {
    let scene = |renderer: &mut Renderer| {
        quad(renderer, screen(), Color::WHITE, Shadow::default());
        renderer.with_opacity(screen(), 0.5, |renderer| {
            quad(
                renderer,
                Rectangle::new([10.0, 5.0].into(), Size::new(20.0, 10.0)),
                Color::from_rgb(0.0, 0.0, 1.0),
                Shadow::default(),
            );
        });
    };

    let (refused, errors) = draw(Some("cached draw pipeline"), scene);
    let (drawn, _) = draw(None, scene);

    assert_eq!(errors, 0);
    assert_eq!(pixel(&refused, 20, 10), [0, 0, 255]);
    assert_eq!(pixel(&refused, 2, 2), [255, 255, 255]);
    // Composited, the group is half as strong.
    assert_ne!(pixel(&drawn, 20, 10), [0, 0, 255]);
}

/// A group faded out entirely stays out of sight, even with a clip of its own inside.
#[test]
#[ignore = "draws on a GPU"]
fn a_faded_out_group_stays_hidden_when_compositing_is_refused() {
    let scene = |renderer: &mut Renderer| {
        quad(renderer, screen(), Color::WHITE, Shadow::default());
        renderer.with_opacity(screen(), 0.0, |renderer| {
            quad(
                renderer,
                Rectangle::new([0.0, 0.0].into(), Size::new(10.0, 10.0)),
                Color::from_rgb(0.0, 0.0, 1.0),
                Shadow::default(),
            );
            renderer.with_layer(screen(), |renderer| {
                quad(
                    renderer,
                    Rectangle::new([20.0, 5.0].into(), Size::new(10.0, 10.0)),
                    Color::from_rgb(1.0, 0.0, 0.0),
                    Shadow::default(),
                );
            });
        });
        quad(
            renderer,
            Rectangle::new([30.0, 0.0].into(), Size::new(10.0, 10.0)),
            Color::from_rgb(0.0, 1.0, 0.0),
            Shadow::default(),
        );
    };

    let (refused, errors) = draw(Some("cached draw pipeline"), scene);
    let (drawn, _) = draw(None, scene);

    assert_eq!(errors, 0);
    assert_eq!(refused, drawn);
    assert_eq!(pixel(&refused, 5, 5), [255, 255, 255]);
    assert_eq!(pixel(&refused, 25, 10), [255, 255, 255]);
    // What comes after the group still draws.
    assert_eq!(pixel(&refused, 35, 5), [0, 255, 0]);
}
