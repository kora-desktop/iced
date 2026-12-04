//! Images of one layer must draw in the order they were drawn, whatever their
//! kind (raster or vector) or filter: tiny-skia does, and stacked layers with
//! the same bounds are merged into one. These draw on a GPU, so they are
//! ignored by default:
//! `cargo test -p iced_wgpu --features image,svg -- --ignored image_order_tests`.
use crate::Renderer;
use crate::core::image::{self, FilterMethod, Renderer as _};
use crate::core::renderer::Headless;
use crate::core::svg::{self, Renderer as _};
use crate::core::{Color, Font, Pixels, Point, Rectangle, Renderer as _, Size};
use crate::graphics::Viewport;

const SIZE: u32 = 60;

fn renderer() -> Renderer {
    futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter")
}

fn screen() -> Rectangle {
    Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32))
}

fn square(at: f32, size: f32) -> Rectangle {
    Rectangle::new(Point::new(at, at), Size::new(size, size))
}

enum Draw {
    Raster([u8; 3], FilterMethod),
    Vector([u8; 3]),
}

fn raster(rgb: [u8; 3]) -> image::Handle {
    let pixels = [rgb[0], rgb[1], rgb[2], 255].repeat(16);
    image::Handle::from_rgba(4, 4, pixels)
}

fn vector(rgb: [u8; 3]) -> svg::Handle {
    let [r, g, b] = rgb;
    svg::Handle::from_memory(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="#{r:02x}{g:02x}{b:02x}"/></svg>"##
    ).into_bytes())
}

/// The screen with each image drawn in its square, in order, in one layer;
/// redrawn until `(x, y)` shows something, since uploads can take a frame.
fn draw(images: &[(Draw, Rectangle)], probe: (u32, u32)) -> Vec<u8> {
    let mut renderer = renderer();
    let rasters: Vec<_> = images
        .iter()
        .map(|(draw, _)| match draw {
            Draw::Raster(rgb, _) => Some(raster(*rgb)),
            Draw::Vector(_) => None,
        })
        .collect();
    let vectors: Vec<_> = images
        .iter()
        .map(|(draw, _)| match draw {
            Draw::Vector(rgb) => Some(vector(*rgb)),
            Draw::Raster(..) => None,
        })
        .collect();

    let mut pixels = Vec::new();

    for _ in 0..100 {
        renderer.reset(screen());

        for (i, (draw, bounds)) in images.iter().enumerate() {
            match draw {
                Draw::Raster(_, filter) => renderer.draw_image(
                    image::Image::new(rasters[i].clone().expect("a raster")).filter_method(*filter),
                    *bounds,
                    screen(),
                ),
                Draw::Vector(_) => renderer.draw_svg(
                    svg::Svg::new(vectors[i].clone().expect("a vector")),
                    *bounds,
                    screen(),
                ),
            }
        }

        pixels = renderer.screenshot(
            &Viewport::with_physical_size(Size::new(SIZE, SIZE), 1.0),
            Color::TRANSPARENT,
        );

        if every_image_drawn(&pixels, images) && at(&pixels, probe.0, probe.1)[3] > 0 {
            break;
        }

        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    pixels
}

/// Each image shows at its own top left corner, or under a later one.
fn every_image_drawn(pixels: &[u8], images: &[(Draw, Rectangle)]) -> bool {
    images
        .iter()
        .all(|(_, bounds)| at(pixels, bounds.x as u32 + 1, bounds.y as u32 + 1)[3] > 0)
}

fn at(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * SIZE + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
}

fn rgb(pixels: &[u8], x: u32, y: u32) -> [u8; 3] {
    let [r, g, b, _] = at(pixels, x, y);
    [r, g, b]
}

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];

#[test]
#[ignore = "needs a GPU adapter"]
fn an_icon_drawn_over_a_picture_stays_on_top() {
    let pixels = draw(
        &[
            (Draw::Raster(RED, FilterMethod::Linear), square(0.0, 60.0)),
            (Draw::Vector(BLUE), square(20.0, 20.0)),
        ],
        (30, 30),
    );

    assert_eq!(rgb(&pixels, 30, 30), BLUE, "the icon");
    assert_eq!(rgb(&pixels, 5, 5), RED, "the picture around it");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn vector_raster_vector_draw_in_order() {
    let pixels = draw(
        &[
            (Draw::Vector(GREEN), square(0.0, 60.0)),
            (Draw::Raster(RED, FilterMethod::Linear), square(10.0, 40.0)),
            (Draw::Vector(BLUE), square(20.0, 20.0)),
        ],
        (30, 30),
    );

    assert_eq!(rgb(&pixels, 3, 3), GREEN, "the bottom vector");
    assert_eq!(rgb(&pixels, 14, 14), RED, "the raster over it");
    assert_eq!(rgb(&pixels, 30, 30), BLUE, "the top vector");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_nearest_picture_drawn_over_a_linear_one_stays_on_top() {
    let pixels = draw(
        &[
            (Draw::Raster(RED, FilterMethod::Linear), square(0.0, 60.0)),
            (
                Draw::Raster(BLUE, FilterMethod::Nearest),
                square(20.0, 20.0),
            ),
            (
                Draw::Raster(GREEN, FilterMethod::Linear),
                square(25.0, 10.0),
            ),
        ],
        (30, 30),
    );

    assert_eq!(rgb(&pixels, 5, 5), RED, "the bottom picture");
    assert_eq!(rgb(&pixels, 22, 22), BLUE, "the nearest picture over it");
    assert_eq!(rgb(&pixels, 30, 30), GREEN, "the linear picture on top");
}
