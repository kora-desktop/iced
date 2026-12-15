//! Layers share the buffers of their quads and images; these check that a page of many layers
//! draws each where it belongs, and what the buffers take. They draw on a GPU, so they are ignored
//! by default; run them with `cargo test -p iced_wgpu -- --ignored quad_buffer_tests`.
use crate::Renderer;
use crate::core::gradient::Linear;
use crate::core::renderer::{Headless, Quad};
use crate::core::{
    Background, Color, Font, Pixels, Point, Radians, Rectangle, Renderer as _, Size,
};
use crate::graphics::Viewport;

const COLUMNS: usize = 20;
const CELL: f32 = 12.0;
const SIZE: Size<u32> = Size::new(240, 180);

fn renderer() -> Renderer {
    futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter")
}

fn card(index: usize) -> Rectangle {
    let at = Point::new((index % COLUMNS) as f32, (index / COLUMNS) as f32);
    Rectangle::new(
        Point::new(at.x * CELL + 1.0, at.y * CELL + 1.0),
        Size::new(CELL - 2.0, CELL - 2.0),
    )
}

fn color(index: usize) -> Color {
    Color::from_rgb8((index % 16) as u8 * 16, (index / 16) as u8 * 12, 200)
}

/// Draws `cards`, each in a rounded layer of its own and every third a gradient.
fn draw(renderer: &mut Renderer, cards: usize) -> Vec<u8> {
    let screen = Rectangle::with_size(Size::new(SIZE.width as f32, SIZE.height as f32));
    renderer.reset(screen);
    for index in 0..cards {
        let color = color(index);
        let background = if index % 3 == 0 {
            Background::from(
                Linear::new(Radians(0.0))
                    .add_stop(0.0, color)
                    .add_stop(1.0, color),
            )
        } else {
            Background::from(color)
        };
        renderer.with_layer_rounded(card(index), 4.0.into(), |renderer| {
            renderer.fill_quad(
                Quad {
                    bounds: screen,
                    ..Quad::default()
                },
                background,
            );
        });
    }
    renderer.screenshot(&Viewport::with_physical_size(SIZE, 1.0), Color::WHITE)
}

fn pixel(pixels: &[u8], at: Point) -> [u8; 3] {
    let start = (at.y as usize * SIZE.width as usize + at.x as usize) * 4;
    [pixels[start], pixels[start + 1], pixels[start + 2]]
}

#[test]
#[ignore = "draws on a GPU"]
fn each_layer_draws_its_own_quads_in_its_own_clip() {
    let pixels = draw(&mut renderer(), 300);

    for index in 0..300 {
        let card = card(index);
        let [r, g, b, _] = color(index).into_rgba8();
        let drawn = pixel(&pixels, card.center());
        assert!(
            drawn.iter().zip([r, g, b]).all(|(a, b)| a.abs_diff(b) <= 1),
            "card {index} is {drawn:?}, not {:?}",
            [r, g, b]
        );
        // Its corner is cut by its own clip.
        assert_eq!(pixel(&pixels, card.position()), [255; 3], "card {index}");
    }
}

#[test]
#[ignore = "draws on a GPU"]
fn layers_cost_what_their_quads_take() {
    let mut renderer = renderer();
    let _ = draw(&mut renderer, 1);
    let one = renderer.quad.bytes();
    assert!(one < 64 * 1024, "one layer takes {one} bytes");

    let _ = draw(&mut renderer, 300);
    let many = renderer.quad.bytes();
    assert!(many < 512 * 1024, "300 layers take {many} bytes");
}

#[test]
#[ignore = "draws on a GPU"]
fn a_busy_frame_gives_its_memory_back() {
    let mut renderer = renderer();
    let _ = draw(&mut renderer, 300);
    let busy = renderer.quad.bytes();

    // A page that draws all of itself now and then keeps its buffers.
    for _ in 0..3 {
        let _ = draw(&mut renderer, 1);
    }
    let _ = draw(&mut renderer, 300);
    assert_eq!(renderer.quad.bytes(), busy);

    for _ in 0..crate::buffer::CALM {
        let _ = draw(&mut renderer, 0);
    }
    let calm = renderer.quad.bytes();
    assert!(calm * 2 < busy, "{calm} bytes are left of {busy}");
    let _ = draw(&mut renderer, 1);
}

/// Draws `cards` images, each in a layer of its own, until the uploads show.
#[cfg(feature = "image")]
fn draw_images(renderer: &mut Renderer, cards: usize) -> Vec<u8> {
    use crate::core::image::{self, Renderer as _};

    let handles: Vec<_> = (0..16)
        .map(|index| {
            let [r, g, b, _] = color(index).into_rgba8();
            image::Handle::from_rgba(2, 2, [r, g, b, 255].repeat(4))
        })
        .collect();
    let screen = Rectangle::with_size(Size::new(SIZE.width as f32, SIZE.height as f32));

    let mut pixels = Vec::new();
    for _ in 0..100 {
        renderer.reset(screen);
        for index in 0..cards {
            renderer.with_layer(card(index), |renderer| {
                renderer.draw_image(
                    image::Image::new(handles[index % 16].clone()),
                    card(index),
                    screen,
                );
            });
        }
        pixels = renderer.screenshot(&Viewport::with_physical_size(SIZE, 1.0), Color::WHITE);
        if cards == 0 || pixel(&pixels, card(cards - 1).center()) != [255; 3] {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    pixels
}

#[cfg(feature = "image")]
#[test]
#[ignore = "draws on a GPU"]
fn layers_share_the_instances_of_their_images() {
    let mut renderer = renderer();
    let pixels = draw_images(&mut renderer, 300);

    for index in 0..300 {
        let [r, g, b, _] = color(index % 16).into_rgba8();
        let drawn = pixel(&pixels, card(index).center());
        assert!(
            drawn.iter().zip([r, g, b]).all(|(a, b)| a.abs_diff(b) <= 1),
            "image {index} is {drawn:?}, not {:?}",
            [r, g, b]
        );
    }
    let many = renderer.image.bytes();
    // Each layer had a buffer for 20 images of its own, half a megabyte for these.
    assert!(many <= 64 * 1024, "300 layers of images take {many} bytes");
}
