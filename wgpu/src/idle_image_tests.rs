//! A large image frees its texture once it was off the screen for a while, with or without
//! another frame. These draw on a GPU, so they are ignored by default:
//! `cargo test -p iced_wgpu --features image -- --ignored idle_image_tests`.
use crate::cached_tests::{frame, page, renderer};
use crate::core::image::{Handle, Image, Renderer as _};
use crate::core::{Bytes, Font, Pixels, Rectangle, Renderer as _, Size};
use crate::graphics::Shell;
use crate::image::large::{LINGER, TOGETHER};
use crate::{Engine, Renderer};

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SIDE: u32 = 1024;
const BYTES: u64 = SIDE as u64 * SIDE as u64 * 4;
const KEY: u64 = 9;

fn picture(shade: u8) -> Handle {
    let bytes = vec![shade; BYTES as usize];

    Handle::from_rgba(SIDE, SIDE, Bytes::from(bytes))
}

/// An image as a file holds it, `side` pixels wide and high.
fn encoded(side: u32, shade: u8) -> Handle {
    let pixels = image::RgbaImage::from_pixel(side, side, image::Rgba([shade, shade, shade, 255]));
    let mut file = std::io::Cursor::new(Vec::new());
    pixels
        .write_to(&mut file, image::ImageFormat::Png)
        .expect("Encode the image");

    Handle::from_bytes(file.into_inner())
}

/// The size of an image, at which all of its pixels are kept.
fn whole() -> Rectangle {
    Rectangle::with_size(Size::new(SIDE as f32, SIDE as f32))
}

/// How many images have a texture of their own.
fn held(renderer: &Renderer) -> usize {
    renderer.image_cache.borrow().raster().textures()
}

/// Long enough for what the last frame did not draw to go.
fn wait(renderer: &mut Renderer) {
    std::thread::sleep(LINGER + Duration::from_millis(300));
    renderer.tick();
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
    assert_eq!(held(&renderer), 2);

    // What the last frame drew is still on the screen, however long ago that was.
    wait(&mut renderer);
    assert_eq!(held(&renderer), 2);

    show(&mut renderer, &[&three]);
    renderer.tick();
    assert_eq!(held(&renderer), 3, "one that left may come right back");

    wait(&mut renderer);
    assert_eq!(held(&renderer), 1);
    let counted = renderer.image_cache.borrow().raster().counted();
    assert_eq!(counted, 0, "nothing is left of those that went");

    // One that comes back is there again.
    show(&mut renderer, &[&one, &three]);
    assert_eq!(held(&renderer), 2);
}

/// An icon given as a file has a texture of its own as well, and stays as one that is given as
/// pixels does.
#[test]
#[ignore = "draws on a GPU"]
fn a_small_encoded_image_stays() {
    let mut renderer = renderer();
    let icon = encoded(64, 80);
    show(&mut renderer, &[&icon]);
    assert_eq!(held(&renderer), 1);

    show(&mut renderer, &[]);
    wait(&mut renderer);
    assert_eq!(held(&renderer), 1);
}

/// A page keeps the room of an image that went, and loads it again once it is drawn.
#[test]
#[ignore = "draws on a GPU"]
fn an_image_that_went_is_still_as_large() {
    let mut renderer = renderer();
    let photo = encoded(SIDE, 90);
    let size = Some(Size::new(SIDE, SIDE));
    show(&mut renderer, &[&photo]);
    assert_eq!(renderer.measure_image(&photo), size);

    // Laid out in each frame, and not drawn.
    show(&mut renderer, &[]);
    for _ in 0..30 {
        let _ = renderer.measure_image(&photo);
        show(&mut renderer, &[]);
        std::thread::sleep(LINGER / 20);
    }
    renderer.tick();
    assert_eq!(held(&renderer), 0);
    assert_eq!(renderer.measure_image(&photo), size);
    assert!(!renderer.image_cache.borrow().is_pending(photo.id()));

    show(&mut renderer, &[&photo]);
    assert_eq!(held(&renderer), 1);
}

/// Counts what the worker asks of the shell.
#[derive(Default)]
struct Ticks(AtomicUsize);

struct Counts(Arc<Ticks>);

impl crate::graphics::shell::Notifier for Counts {
    fn tick(&self) {
        let _ = self.0.0.fetch_add(1, Ordering::Relaxed);
    }

    fn request_redraw(&self) {}

    fn invalidate_layout(&self) {}
}

/// The worker asks for one tick when idle images are due, and for none while nothing is.
#[test]
#[ignore = "draws on a GPU"]
fn the_shell_is_woken_once_for_images_that_leave_together() {
    let ticks = Arc::new(Ticks::default());
    let engine = {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = futures::executor::block_on(
            instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
        )
        .expect("a GPU adapter");
        let (device, queue) =
            futures::executor::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("a device");
        let format = if crate::graphics::color::GAMMA_CORRECTION {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let shell = Shell::new(Counts(ticks.clone()));

        Engine::new(&adapter, device, queue, format, None, shell)
    };
    let mut renderer = Renderer::new(engine, Font::DEFAULT, Pixels(16.0));
    let woken = || ticks.0.load(Ordering::Relaxed);
    let images = [100, 110, 120].map(picture);

    // They leave one frame after another.
    for shown in (0..=images.len()).rev() {
        show(&mut renderer, &images[..shown].iter().collect::<Vec<_>>());
    }
    assert_eq!(woken(), 0);
    let end = Instant::now() + LINGER + TOGETHER + Duration::from_secs(1);
    while woken() == 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(woken(), 1);
    renderer.tick();
    assert_eq!(held(&renderer), 0);

    std::thread::sleep(2 * LINGER);
    assert_eq!(woken(), 1, "nothing wakes a window at rest");
}

#[test]
#[ignore = "draws on a GPU"]
fn an_allocated_image_stays() {
    let mut renderer = renderer();
    let image = picture(40);
    let allocated = Arc::new(Mutex::new(None));
    let landed = allocated.clone();
    renderer.allocate_image(&image, move |allocation| {
        *landed.lock().expect("Lock the allocation") = allocation.ok();
    });
    show(&mut renderer, &[&image]);
    assert!(allocated.lock().expect("Lock the allocation").is_some());

    show(&mut renderer, &[]);
    wait(&mut renderer);
    assert_eq!(held(&renderer), 1);

    *allocated.lock().expect("Lock the allocation") = None;
    show(&mut renderer, &[]);
    wait(&mut renderer);
    assert_eq!(held(&renderer), 0);
}

/// Halving a large image takes longer than a frame has, so the thread that draws leaves it to the
/// one that uploads.
#[test]
#[cfg(target_os = "linux")]
#[ignore = "draws on a GPU"]
fn a_frame_does_not_wait_for_an_image_to_be_halved() {
    /// The processor time this thread has used.
    fn worked() -> Duration {
        let stat = std::fs::read_to_string("/proc/thread-self/schedstat").expect("the time");
        let nanos = stat.split(' ').next().and_then(|time| time.parse().ok());
        Duration::from_nanos(nanos.expect("a number"))
    }

    let mut renderer = renderer();
    // What only the first frames take.
    let first = picture(20);
    show(&mut renderer, &[&first]);

    let side = 4 * SIDE;
    let pixels = Bytes::from(vec![70; 16 * BYTES as usize]);
    let start = worked();
    let image = crate::graphics::image::Buffer::from_raw(side, side, pixels.clone());
    let _ = crate::graphics::image::reduce(&image.expect("an image"), 1);
    let halving = worked() - start;

    let image = Handle::from_rgba(side, side, pixels);
    let half = Rectangle::with_size(Size::new(2.0 * SIDE as f32, 2.0 * SIDE as f32));
    let mut longest = Duration::ZERO;
    for _ in 0..500 {
        let start = worked();
        let _ = frame(&mut renderer, 1.0, |renderer| {
            renderer.draw_image(Image::new(first.clone()), whole(), whole());
            renderer.draw_image(Image::new(image.clone()), half, half);
        });
        longest = longest.max(worked() - start);
        if held(&renderer) == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(held(&renderer), 2, "it is there in the end");
    assert!(
        longest < halving / 2,
        "a frame took {longest:?}, halving the image {halving:?}"
    );
}

/// One drawn small is there halved, and lands anew once it is drawn large.
#[test]
#[ignore = "draws on a GPU"]
fn a_finer_copy_of_an_allocated_image_stays() {
    let mut renderer = renderer();
    let image = Handle::from_rgba(2 * SIDE, 2 * SIDE, vec![60; 4 * BYTES as usize]);
    let draw = |renderer: &mut Renderer, side: f32| {
        let bounds = Rectangle::with_size(Size::new(side, side));
        for _ in 0..40 {
            let _ = frame(renderer, 1.0, |renderer| {
                renderer.draw_image(Image::new(image.clone()), bounds, bounds);
            });
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    draw(&mut renderer, SIDE as f32);
    assert_eq!(held(&renderer), 1);

    let allocated = Arc::new(Mutex::new(None));
    let landed = allocated.clone();
    renderer.allocate_image(&image, move |allocation| {
        *landed.lock().expect("Lock the allocation") = allocation.ok();
    });
    assert!(allocated.lock().expect("Lock the allocation").is_some());
    draw(&mut renderer, 2.0 * SIDE as f32);

    show(&mut renderer, &[]);
    wait(&mut renderer);
    assert_eq!(held(&renderer), 1);
    drop(allocated);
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
    assert_eq!(held(&renderer), 1);

    // From here on only the capture is drawn.
    let end = Instant::now() + LINGER + Duration::from_millis(500);
    while Instant::now() < end {
        let _ = frame(&mut renderer, 1.0, draw);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(held(&renderer), 1);

    show(&mut renderer, &[]);
    wait(&mut renderer);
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
