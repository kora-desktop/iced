//! A rounded image's edge: an app's own image keeps it whether `css` is on or
//! off, and only an image in a CSS box is half covered on the edge itself, as
//! Firefox draws it. These draw on a GPU, so they are ignored by default:
//! `cargo test -p iced_wgpu --features image -- --ignored image_edge_tests`.
use crate::Renderer;
use crate::core::image::{Handle, Image, Renderer as _};
use crate::core::renderer::Headless;
use crate::core::{Color, Font, Pixels, Point, Rectangle, Renderer as _, Size};
use crate::graphics::Viewport;

const SCREEN: u32 = 80;
const ORIGIN: f32 = 8.0;
const SIZE: f32 = 64.0;
const RADIUS: f32 = 16.0;

/// The screen's pixels with a white rounded image drawn, in a CSS box or not.
/// It is clipped to its own bounds, which its corners are rounded to.
fn drawn(in_css_box: bool) -> Vec<u8> {
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    let screen = Rectangle::with_size(Size::new(SCREEN as f32, SCREEN as f32));
    let bounds = Rectangle::new(Point::new(ORIGIN, ORIGIN), Size::new(SIZE, SIZE));
    let side = SIZE as u32;
    let handle = Handle::from_rgba(side, side, vec![255; (side * side * 4) as usize]);
    let mut image = Image::new(handle);
    image.border_radius = RADIUS.into();
    let mut pixels = Vec::new();
    // An image goes up to the atlas off the frame that first draws it.
    for _ in 0..100 {
        renderer.reset(screen);
        if in_css_box {
            #[cfg(feature = "css")]
            renderer.with_css(|renderer| renderer.draw_image(image.clone(), bounds, bounds));
        } else {
            renderer.draw_image(image.clone(), bounds, bounds);
        }
        pixels = renderer.screenshot(
            &Viewport::with_physical_size(Size::new(SCREEN, SCREEN), 1.0),
            Color::TRANSPARENT,
        );
        if alpha(&pixels, SCREEN / 2, SCREEN / 2) == 255 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    pixels
}

fn alpha(pixels: &[u8], x: u32, y: u32) -> u8 {
    pixels[((y * SCREEN + x) * 4 + 3) as usize]
}

/// How much of the pixel at `(x, y)` the image covers when a pixel whose
/// centre is on the rounded edge is `edge` covered.
fn coverage(x: u32, y: u32, edge: f32) -> f32 {
    let inside = |v: u32| (ORIGIN..ORIGIN + SIZE).contains(&(v as f32));
    if !inside(x) || !inside(y) {
        return 0.0;
    }
    let centre = ORIGIN + SIZE / 2.0;
    let q = |v: u32| (v as f32 + 0.5 - centre).abs() - (SIZE / 2.0 - RADIUS);
    let (qx, qy) = (q(x), q(y));
    let d = qx.max(qy).min(0.0) + qx.max(0.0).hypot(qy.max(0.0)) - RADIUS;
    (edge - d).clamp(0.0, 1.0)
}

/// Fails on every pixel more than 2 of 255 away from `edge`'s coverage.
fn assert_edge(pixels: &[u8], edge: f32) {
    let wrong: Vec<_> = (0..SCREEN)
        .flat_map(|y| (0..SCREEN).map(move |x| (x, y)))
        .filter_map(|(x, y)| {
            let want = (coverage(x, y, edge) * 255.0).round() as i32;
            let got = i32::from(alpha(pixels, x, y));
            ((got - want).abs() > 2).then_some((x, y, got, want))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} pixels off, first (x, y, got, want): {:?}",
        wrong.len(),
        &wrong[..wrong.len().min(8)]
    );
}

#[test]
#[ignore = "needs a GPU adapter"]
fn an_apps_rounded_image_keeps_its_edge() {
    assert_edge(&drawn(false), 1.0);
}

#[cfg(feature = "css")]
#[test]
#[ignore = "needs a GPU adapter"]
fn a_css_boxs_rounded_image_is_half_covered_on_its_edge() {
    assert_edge(&drawn(true), 0.5);
}
