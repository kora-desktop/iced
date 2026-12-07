//! Draws the same scenes with both renderers and compares them.
//!
//! The GPU half needs an adapter, so it is ignored by default. Run it on a
//! software driver, which draws the same everywhere:
//!
//! ```sh
//! VK_DRIVER_FILES=<lvp_icd.json> WGPU_BACKEND=vulkan \
//!     cargo test -p iced_renderer --features css --test css -- --ignored
//! ```
//!
//! With `ICED_CSS_OUT` set to a directory, each scene is written there as it
//! was drawn, next to the HTML that draws it in a browser.
#![cfg(feature = "css")]
#[path = "css/grids.rs"]
mod grids;
#[path = "css/scenes.rs"]
mod scenes;

use iced_graphics::core::renderer::{Group, Headless};
use iced_graphics::core::{Color, Degrees, Font, Matrix, Pixels, Rectangle, Size};
use scenes::{Scene, Target};

const SIZE: Size<u32> = Size::new(320, 200);
const SCALES: [f32; 4] = [1.0, 1.25, 1.5, 2.0];

fn physical_size(scale: f32) -> Size<u32> {
    Size::new(
        (SIZE.width as f32 * scale) as u32,
        (SIZE.height as f32 * scale) as u32,
    )
}

fn load_font() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let mut fonts = iced_graphics::text::font_system()
            .write()
            .expect("Write font system");
        // The system may have another version of it.
        let db = fonts.raw().db_mut();
        for id in db.faces().map(|face| face.id).collect::<Vec<_>>() {
            db.remove_face(id);
        }
        fonts.load_font(std::borrow::Cow::Borrowed(scenes::FONT));
    });
}

fn paint<R: Target + Headless>(name: &str, scale: f32, scene: impl FnOnce(&mut R)) -> Vec<u8> {
    load_font();
    scenes::SCALE.set(scale);
    let mut renderer = futures::executor::block_on(<R as Headless>::new(
        Font::with_name("Fira Sans"),
        Pixels(16.0),
        Some(name),
    ))
    .expect("a renderer");
    let frame = Rectangle::with_size(Size::new(SIZE.width as f32, SIZE.height as f32));

    renderer.hint(scale);
    renderer.reset(frame);
    renderer.start_layer(frame);
    scene(&mut renderer);
    renderer.end_layer();

    renderer.screenshot(physical_size(scale), scale, Color::WHITE)
}

fn draw<R: Target + Headless>(scene: &Scene, name: &str, scale: f32) -> Vec<u8> {
    let pixels = paint::<R>(name, scale, |renderer| scenes::draw(scene.name, renderer));
    let size = physical_size(scale);

    if let Some(out) = std::env::var_os("ICED_CSS_OUT") {
        let out = std::path::Path::new(&out);
        image::save_buffer(
            out.join(format!("{}@{scale}-{name}.png", scene.name)),
            &pixels,
            size.width,
            size.height,
            image::ExtendedColorType::Rgba8,
        )
        .expect("write the picture");
        let (picture, width, height) = scenes::picture();
        image::save_buffer(
            out.join("picture.png"),
            &picture,
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )
        .expect("write the picture");
        std::fs::write(
            out.join(format!("{}.html", scene.name)),
            format!("{}{}", scenes::HEAD, scene.html),
        )
        .expect("write the page");
    }

    pixels
}

/// The share of pixels that differ by more than `by` in any channel.
fn differing(a: &[u8], b: &[u8], by: u8) -> f32 {
    let differing = a
        .chunks(4)
        .zip(b.chunks(4))
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > by))
        .count();

    differing as f32 * 4.0 / a.len() as f32
}

#[test]
fn every_scene_draws() {
    for scene in &scenes::all() {
        let pixels = draw::<iced_tiny_skia::Renderer>(scene, "tiny-skia", 2.0);
        assert!(
            pixels.chunks(4).any(|pixel| pixel != [255; 4]),
            "{} is blank",
            scene.name
        );
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn both_renderers_draw_the_same() {
    let mut failed = Vec::new();

    for scene in &scenes::all() {
        let software = draw::<iced_tiny_skia::Renderer>(scene, "tiny-skia", 2.0);
        let gpu = draw::<iced_wgpu::Renderer>(scene, "wgpu", 2.0);
        let some = differing(&software, &gpu, 24);
        let most = differing(&software, &gpu, 96);
        println!(
            "{}: {:.2}% differ, {:.2}% by much",
            scene.name,
            some * 100.0,
            most * 100.0
        );
        if some > scene.tolerance || most > scene.tolerance / 4.0 {
            failed.push(scene.name);
        }
    }

    assert!(failed.is_empty(), "differ: {failed:?}");
}

/// Far more groups than fit in memory, side by side and inside one another.
fn crowd(renderer: &mut impl Target) {
    let bounds = scenes::rect(-500.0, -500.0, 2000.0, 2000.0);
    let group = Group {
        transform: Matrix::rotate(Degrees(1.0)),
        opacity: 0.9,
        ..Group::default()
    };
    for _ in 0..1500 {
        renderer.start_group(bounds, &group);
        renderer.end_group();
    }
    for _ in 0..300 {
        renderer.start_group(bounds, &group);
        scenes::fill(renderer, bounds, scenes::hex(0xff0000));
    }
    for _ in 0..300 {
        renderer.end_group();
    }
    scenes::fill(
        renderer,
        scenes::rect(0.0, 0.0, 10.0, 10.0),
        scenes::hex(0x0000ff),
    );
}

#[test]
fn too_many_groups_still_draw() {
    let pixels = paint::<iced_tiny_skia::Renderer>("tiny-skia", 2.0, crowd);
    assert_eq!(pixels[..4], [0, 0, 255, 255]);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn too_many_groups_still_draw_on_a_gpu() {
    let pixels = paint::<iced_wgpu::Renderer>("wgpu", 2.0, crowd);
    assert_eq!(pixels[..4], [0, 0, 255, 255]);
}

/// Writes what both renderers draw of every scene at every scale.
#[test]
#[ignore = "needs a GPU adapter"]
fn write_pictures() {
    scenes::NO_TEXT.set(std::env::var_os("ICED_CSS_NO_TEXT").is_some());
    let only = std::env::var("ICED_CSS_ONLY").unwrap_or_default();
    for scene in scenes::all()
        .iter()
        .filter(|scene| scene.name.contains(&only))
    {
        for scale in SCALES {
            let _ = draw::<iced_tiny_skia::Renderer>(scene, "tiny-skia", scale);
            let _ = draw::<iced_wgpu::Renderer>(scene, "wgpu", scale);
        }
    }
}
