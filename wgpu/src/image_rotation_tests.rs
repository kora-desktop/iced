//! A turned image is turned on its own centre, as tiny-skia turns it, even
//! when it is clipped to a larger area such as a canvas. These draw on a GPU,
//! so they are ignored by default:
//! `cargo test -p iced_wgpu --features image -- --ignored image_rotation_tests`.
use crate::Renderer;
use crate::core::image::{Handle, Image, Renderer as _};
use crate::core::renderer::Headless;
use crate::core::{Color, Font, Pixels, Point, Radians, Rectangle, Renderer as _, Size};
use crate::graphics::Viewport;

const SCREEN: u32 = 64;
const SIDE: u32 = 16;

/// The screen's pixels with a 16px square at (8, 8), opaque in its top half,
/// turned by `radians` and clipped to the whole screen.
fn drawn(radians: f32) -> Vec<u8> {
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    let screen = Rectangle::with_size(Size::new(SCREEN as f32, SCREEN as f32));
    let bounds = Rectangle::new(Point::new(8.0, 8.0), Size::new(SIDE as f32, SIDE as f32));
    let rgba: Vec<u8> = (0..SIDE * SIDE)
        .flat_map(|i| {
            let alpha = if i / SIDE < SIDE / 2 { 255 } else { 0 };
            [0, 0, 0, alpha]
        })
        .collect();
    let mut image = Image::new(Handle::from_rgba(SIDE, SIDE, rgba));
    image.rotation = Radians(radians);
    let mut pixels = Vec::new();
    // An image goes up to the atlas off the frame that first draws it.
    for _ in 0..100 {
        renderer.reset(screen);
        renderer.draw_image(image.clone(), bounds, screen);
        pixels = renderer.screenshot(
            &Viewport::with_physical_size(Size::new(SCREEN, SCREEN), 1.0),
            Color::TRANSPARENT,
        );
        if pixels.chunks(4).any(|pixel| pixel[3] == 255) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    pixels
}

fn inked(pixels: &[u8], x: u32, y: u32) -> bool {
    pixels[((y * SCREEN + x) * 4 + 3) as usize] > 200
}

#[test]
#[ignore = "needs a GPU adapter"]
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
#[ignore = "needs a GPU adapter"]
fn a_quarter_turn_puts_the_top_on_the_right() {
    let pixels = drawn(std::f32::consts::FRAC_PI_2);
    assert!(inked(&pixels, 20, 16), "the right half is inked");
    assert!(!inked(&pixels, 11, 16), "the left half is clear");
}
