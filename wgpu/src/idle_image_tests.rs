//! A large image frees its texture once it was off the screen for a while, with or without
//! another frame. These draw on a GPU, so they are ignored by default:
//! `cargo test -p iced_wgpu --features image -- --ignored idle_image_tests`.
use crate::Renderer;
use crate::cached_tests::{frame, page, renderer};
use crate::core::image::{Handle, Image, Renderer as _};
use crate::core::{Bytes, Rectangle, Renderer as _, Size};
use crate::image::large::LINGER;

use std::time::Duration;

const SIDE: u32 = 1024;
const BYTES: u64 = SIDE as u64 * SIDE as u64 * 4;
const KEY: u64 = 9;

fn picture(shade: u8) -> Handle {
    let bytes = vec![shade; BYTES as usize];

    Handle::from_rgba(SIDE, SIDE, Bytes::from(bytes))
}

/// The size of an image, at which all of its pixels are kept.
fn whole() -> Rectangle {
    Rectangle::with_size(Size::new(SIDE as f32, SIDE as f32))
}

fn held(renderer: &Renderer) -> u64 {
    renderer.image_cache.borrow().large_bytes()
}

/// Frames that draw `images` until all of them are on the device, or that draw nothing.
fn show(renderer: &mut Renderer, images: &[&Handle]) {
    let draw = |renderer: &mut Renderer| {
        for image in images {
            renderer.draw_image(Image::new((*image).clone()), whole(), whole());
        }
    };

    for _ in 0..200 {
        let _ = frame(renderer, 1.0, draw);

        let cache = renderer.image_cache.borrow();
        if images.iter().all(|image| !cache.is_pending(image.id())) {
            break;
        }
        drop(cache);
        std::thread::sleep(Duration::from_millis(10));
    }

    let _ = frame(renderer, 1.0, draw);
}

#[test]
#[ignore = "draws on a GPU"]
fn idle_images_go_without_another_frame() {
    let mut renderer = renderer();
    let [one, two, three] = [10, 20, 30].map(picture);
    show(&mut renderer, &[&one, &two]);
    assert_eq!(held(&renderer), 2 * BYTES);

    // What the last frame drew is still on the screen, however long ago that was.
    std::thread::sleep(LINGER + Duration::from_millis(300));
    renderer.tick();
    assert_eq!(held(&renderer), 2 * BYTES);

    show(&mut renderer, &[&three]);
    renderer.tick();
    assert_eq!(
        held(&renderer),
        3 * BYTES,
        "one that left may come right back"
    );

    std::thread::sleep(LINGER + Duration::from_millis(300));
    renderer.tick();
    assert_eq!(held(&renderer), BYTES);

    // One that comes back is there again.
    show(&mut renderer, &[&one, &three]);
    assert_eq!(held(&renderer), 2 * BYTES);
}

#[test]
#[ignore = "draws on a GPU"]
fn an_allocated_image_stays() {
    let mut renderer = renderer();
    let image = picture(40);
    let allocated = std::sync::Arc::new(std::sync::Mutex::new(None));
    let landed = allocated.clone();
    renderer.allocate_image(&image, move |allocation| {
        *landed.lock().expect("Lock the allocation") = allocation.ok();
    });
    show(&mut renderer, &[&image]);
    assert!(allocated.lock().expect("Lock the allocation").is_some());

    show(&mut renderer, &[]);
    std::thread::sleep(LINGER + Duration::from_millis(300));
    renderer.tick();
    assert_eq!(held(&renderer), BYTES);

    *allocated.lock().expect("Lock the allocation") = None;
    show(&mut renderer, &[]);
    std::thread::sleep(LINGER + Duration::from_millis(300));
    renderer.tick();
    assert_eq!(held(&renderer), 0);
}

#[test]
#[ignore = "draws on a GPU"]
fn an_image_in_cached_content_stays() {
    let mut renderer = renderer();
    let image = picture(50);
    let draw = |renderer: &mut Renderer| {
        renderer.with_cached_draw(KEY, page(), |renderer| {
            renderer.draw_image(Image::new(image.clone()), whole(), page());
        });
    };
    for _ in 0..50 {
        let _ = frame(&mut renderer, 1.0, draw);
        std::thread::sleep(Duration::from_millis(10));
    }
    let bytes = held(&renderer);
    assert!(bytes > 0);

    // From here on only the capture is drawn.
    let end = std::time::Instant::now() + LINGER + Duration::from_millis(500);
    while std::time::Instant::now() < end {
        let _ = frame(&mut renderer, 1.0, draw);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(held(&renderer), bytes);

    show(&mut renderer, &[]);
    std::thread::sleep(LINGER + Duration::from_millis(300));
    renderer.tick();
    assert_eq!(held(&renderer), 0);
}

/// Wider than one texture may be, and not as high: every pixel is where it was.
#[test]
#[ignore = "draws on a GPU"]
fn a_wide_image_keeps_its_pixels() {
    const WIDTH: u32 = 3000;
    const HEIGHT: u32 = 300;

    let source: Vec<u8> = (0..WIDTH * HEIGHT)
        .flat_map(|at| {
            let (x, y) = (at % WIDTH, at / WIDTH);
            [(x % 251) as u8, (y % 241) as u8, (x / 251 * 20) as u8, 255]
        })
        .collect();
    let handle = Handle::from_rgba(WIDTH, HEIGHT, Bytes::from(source.clone()));
    let bounds = Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32));
    let viewport = crate::graphics::Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), 1.0);
    let mut renderer = renderer();
    for _ in 0..200 {
        renderer.reset(bounds);
        renderer.draw_image(Image::new(handle.clone()), bounds, bounds);
        let _ = renderer.screenshot(&viewport, crate::core::Color::BLACK);
        if held(&renderer) > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    renderer.reset(bounds);
    renderer.draw_image(Image::new(handle), bounds, bounds);
    let pixels = renderer.screenshot(&viewport, crate::core::Color::BLACK);

    let wrong =
        (pixels.chunks_exact(4).zip(source.chunks_exact(4))).position(|(drawn, own)| drawn != own);
    assert_eq!(wrong, None);
}
