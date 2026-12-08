//! A turned image is turned on its own centre, as wgpu turns it, even when
//! it is clipped to a larger area such as a canvas.
use crate::Renderer;
use crate::core::image::{Handle, Image, Renderer as _};
use crate::core::{Color, Font, Pixels, Point, Radians, Rectangle, Renderer as _, Size};
use crate::graphics::Viewport;

const SCREEN: u32 = 64;
const SIDE: u32 = 16;

fn screen() -> Rectangle {
    Rectangle::with_size(Size::new(SCREEN as f32, SCREEN as f32))
}

/// A 16px square at (8, 8), opaque in its top half, turned by `radians` and
/// clipped to the whole screen.
fn drawn(radians: f32) -> tiny_skia::Pixmap {
    let rgba: Vec<u8> = (0..SIDE * SIDE)
        .flat_map(|i| {
            let alpha = if i / SIDE < SIDE / 2 { 255 } else { 0 };
            [0, 0, 0, alpha]
        })
        .collect();
    let mut image = Image::new(Handle::from_rgba(SIDE, SIDE, rgba));
    image.rotation = Radians(radians);
    let bounds = Rectangle::new(Point::new(8.0, 8.0), Size::new(SIDE as f32, SIDE as f32));

    let mut renderer = Renderer::new(Font::DEFAULT, Pixels(16.0));
    renderer.reset(screen());
    renderer.draw_image(image, bounds, screen());

    let viewport = Viewport::with_physical_size(Size::new(SCREEN, SCREEN), 1.0);
    let mut pixels = tiny_skia::Pixmap::new(SCREEN, SCREEN).unwrap();
    let mut mask = tiny_skia::Mask::new(SCREEN, SCREEN).unwrap();
    renderer.draw(
        &mut pixels.as_mut(),
        &mut mask,
        &viewport,
        &[screen()],
        Color::TRANSPARENT,
    );
    pixels
}

fn inked(pixels: &tiny_skia::Pixmap, x: u32, y: u32) -> bool {
    pixels.pixel(x, y).unwrap().alpha() > 200
}

#[test]
fn an_upright_image_is_drawn_as_it_is() {
    let pixels = drawn(0.0);
    assert!(inked(&pixels, 16, 11), "the top half is inked");
    assert!(!inked(&pixels, 16, 20), "the bottom half is clear");
}

#[test]
fn a_half_turn_stays_in_the_image_bounds() {
    let pixels = drawn(std::f32::consts::PI);
    assert!(!inked(&pixels, 16, 11), "the top half is clear");
    assert!(inked(&pixels, 16, 20), "the bottom half is inked");
    assert!(
        !inked(&pixels, 48, 52),
        "nothing is turned about the clip's centre"
    );
}

#[test]
fn a_quarter_turn_puts_the_top_on_the_right() {
    let pixels = drawn(std::f32::consts::FRAC_PI_2);
    assert!(inked(&pixels, 20, 16), "the right half is inked");
    assert!(!inked(&pixels, 11, 16), "the left half is clear");
}
