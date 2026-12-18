//! These draw on a GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored blur_tests` on a machine with one, and
//! with `WGPU_BACKEND=gl` for the GL backend.
use crate::Renderer;
use crate::blur::Halving;
use crate::core::renderer::{Headless, Quad};
use crate::core::{Color, Font, Pixels, Rectangle, Renderer as _, Size};
use crate::graphics::Viewport;
use crate::pass_tests;

const WIDTH: u32 = 64;
const HEIGHT: u32 = 32;

fn renderer() -> Renderer {
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    renderer.reset(Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32)));
    renderer
}

/// Black and white stripes, four pixels wide, with a blurred panel over the
/// middle.
fn draw(renderer: &mut Renderer) {
    stripes(renderer);
    renderer.draw_backdrop_blur(
        Rectangle::new([16.0, 4.0].into(), Size::new(32.0, 24.0)),
        8.0,
        [0.0; 4],
        1.0,
        1.0,
    );
}

/// Black and white stripes, four pixels wide.
fn stripes(renderer: &mut Renderer) {
    for i in 0..WIDTH / 4 {
        renderer.fill_quad(
            Quad {
                bounds: Rectangle::new([(i * 4) as f32, 0.0].into(), Size::new(4.0, HEIGHT as f32)),
                ..Quad::default()
            },
            if i % 2 == 0 {
                Color::BLACK
            } else {
                Color::WHITE
            },
        );
    }
}

fn screenshot(frame_usage: wgpu::TextureUsages) -> Vec<u8> {
    let mut renderer = renderer();
    draw(&mut renderer);
    renderer.screenshot_from(
        &Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), 1.0),
        Color::TRANSPARENT,
        frame_usage,
    )
}

fn red(pixels: &[u8], x: u32, y: u32) -> u8 {
    pixels[((y * WIDTH + x) * 4) as usize]
}

/// A GL surface cannot be copied from, so the blur is drawn offscreen there.
/// Copying from it anyway was a validation error that crashed every app with
/// a glass surface on a GL-only machine.
#[test]
#[ignore = "draws on a GPU"]
fn a_frame_that_cannot_be_copied_from_is_blurred_the_same() {
    let copied = screenshot(wgpu::TextureUsages::COPY_SRC);
    let offscreen = screenshot(wgpu::TextureUsages::empty());

    assert_eq!(copied, offscreen);
    // Inside the panel neighbouring stripes run together; outside they stay
    // black and white.
    assert!(red(&offscreen, 32, 16).abs_diff(red(&offscreen, 36, 16)) < 64);
    assert_eq!(red(&offscreen, 2, 16), 0);
    assert_eq!(red(&offscreen, 6, 16), 255);
}

/// A white page under a modal's tint, which is a post-blur layer with no blur
/// of its own; a red dialog over it on an identity blur, as a dialog that
/// keeps nested blurs off itself has; and, when `toast`, a blurred blue panel
/// between the two.
fn modal(renderer: &mut Renderer, toast: bool) {
    let screen = Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32));
    renderer.fill_quad(
        Quad {
            bounds: screen,
            ..Quad::default()
        },
        Color::WHITE,
    );
    renderer.start_post_blur_layer(screen);
    renderer.fill_quad(
        Quad {
            bounds: screen,
            ..Quad::default()
        },
        Color::from_rgba(0.0, 0.0, 0.0, 0.6),
    );
    renderer.end_post_blur_layer();
    if toast {
        let card = Rectangle::new([0.0, 24.0].into(), Size::new(16.0, 8.0));
        renderer.draw_backdrop_blur(card, 8.0, [0.0; 4], 1.0, 1.0);
        renderer.start_post_blur_layer(card);
        renderer.fill_quad(
            Quad {
                bounds: card,
                ..Quad::default()
            },
            Color::from_rgb(0.0, 0.0, 1.0),
        );
        renderer.end_post_blur_layer();
    }
    renderer.draw_backdrop_blur(screen, 0.0, [0.0; 4], 1.0, 1.0);
    renderer.start_post_blur_layer(screen);
    renderer.fill_quad(
        Quad {
            bounds: Rectangle::new([24.0, 4.0].into(), Size::new(32.0, 16.0)),
            ..Quad::default()
        },
        Color::from_rgb(1.0, 0.0, 0.0),
    );
    renderer.end_post_blur_layer();
}

fn modal_screenshot(toast: bool, frame_usage: wgpu::TextureUsages) -> Vec<u8> {
    let mut renderer = renderer();
    modal(&mut renderer, toast);
    renderer.screenshot_from(
        &Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), 1.0),
        Color::TRANSPARENT,
        frame_usage,
    )
}

fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * WIDTH + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
}

/// A modal's tint is drawn before every blurred surface above it. With a
/// second surface on screen, such as a toast, it used to be drawn after them
/// all, and dimmed the dialog and the toast as it dims the page.
#[test]
#[ignore = "draws on a GPU"]
fn a_tint_under_two_blurred_surfaces_stays_under_them() {
    for usage in [wgpu::TextureUsages::COPY_SRC, wgpu::TextureUsages::empty()] {
        let alone = modal_screenshot(false, usage);
        let with_toast = modal_screenshot(true, usage);

        assert_eq!(pixel(&alone, 40, 12), [255, 0, 0, 255], "{usage:?}");
        assert_eq!(pixel(&with_toast, 40, 12), [255, 0, 0, 255], "{usage:?}");
        // The page under the tint, away from the toast, is unchanged by it.
        assert_eq!(pixel(&with_toast, 60, 2), pixel(&alone, 60, 2), "{usage:?}");
        // The toast, above the tint, is not tinted either.
        assert_eq!(pixel(&with_toast, 8, 28), [0, 0, 255, 255], "{usage:?}");
    }
}

/// Stripes under a panel blurred 16 pixels wide, drawn with the backdrop halved
/// or not.
fn wide_blur(downsample: bool) -> Vec<u8> {
    let mut renderer = renderer();
    renderer.blur_halving = if downsample {
        Halving::Fully
    } else {
        Halving::Never
    };
    stripes(&mut renderer);
    renderer.draw_backdrop_blur(
        Rectangle::new([16.0, 4.0].into(), Size::new(32.0, 24.0)),
        16.0,
        [0.0; 4],
        1.0,
        1.0,
    );
    renderer.screenshot_from(
        &Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), 1.0),
        Color::TRANSPARENT,
        wgpu::TextureUsages::empty(),
    )
}

/// A wide blur on a halved backdrop looks like the full-resolution one, and
/// leaves everything outside its region alone.
#[test]
#[ignore = "draws on a GPU"]
fn a_halved_wide_blur_matches_the_full_one() {
    let full = wide_blur(false);
    let halved = wide_blur(true);

    for y in (6..26).step_by(4) {
        for x in (18..46).step_by(3) {
            let (a, b) = (pixel(&full, x, y), pixel(&halved, x, y));
            for channel in 0..4 {
                assert!(
                    a[channel].abs_diff(b[channel]) <= 16,
                    "{a:?} vs {b:?} at {x},{y}"
                );
            }
        }
    }
    assert_eq!(pixel(&halved, 2, 16), pixel(&full, 2, 16));
    assert_eq!(pixel(&halved, 6, 16), pixel(&full, 6, 16));
}

/// A glass card in a glass page: what is on the card is sharp, with no blurred copy under it.
#[test]
#[ignore = "draws on a GPU"]
fn a_blur_inside_another_one_does_not_reach_its_own_content() {
    let mut renderer = renderer();
    let screen = Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32));
    let card = Rectangle::new([16.0, 4.0].into(), Size::new(32.0, 24.0));
    let fill = |renderer: &mut Renderer, bounds: Rectangle, color: Color| {
        renderer.fill_quad(
            Quad {
                bounds,
                ..Quad::default()
            },
            color,
        );
    };

    fill(&mut renderer, screen, Color::WHITE);
    renderer.draw_backdrop_blur(screen, 8.0, [0.0; 4], 1.0, 1.0);
    renderer.start_post_blur_layer(screen);
    renderer.draw_backdrop_blur(card, 8.0, [0.0; 4], 1.0, 1.0);
    renderer.start_post_blur_layer(card);
    let mark = Rectangle::new([28.0, 4.0].into(), Size::new(8.0, 24.0));
    fill(&mut renderer, mark, Color::BLACK);
    renderer.end_post_blur_layer();
    renderer.end_post_blur_layer();

    let pixels = renderer.screenshot(
        &Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), 1.0),
        Color::TRANSPARENT,
    );
    assert_eq!(red(&pixels, 32, 16), 0);
    assert!(red(&pixels, 25, 16) > 250, "a blurred copy is beside it");
}

const PAGE: Size<u32> = Size::new(360, 640);

fn bar(renderer: &mut Renderer, bounds: Rectangle, radius: f32, fade: (u8, f32, f32)) {
    let corners = [bounds.height.min(bounds.width) / 2.0; 4];
    renderer.draw_backdrop_blur_with_fade(bounds, radius, corners, fade.0, fade.1, fade.2, 1.4);
    renderer.start_post_blur_layer(bounds);
    renderer.fill_quad(
        Quad {
            bounds: bounds.shrink(6.0),
            ..Quad::default()
        },
        Color::from_rgba(1.0, 1.0, 1.0, 0.5),
    );
    renderer.end_post_blur_layer();
}

/// A page of colored rows, scrolled by `offset`, under the glass of `bars`.
fn glass(renderer: &mut Renderer, offset: f32, bars: &[(Rectangle, f32, (u8, f32, f32))]) {
    let screen = Rectangle::with_size(Size::new(PAGE.width as f32, PAGE.height as f32));
    renderer.fill_quad(
        Quad {
            bounds: screen,
            ..Quad::default()
        },
        Color::WHITE,
    );
    for row in 0..60 {
        let y = row as f32 * 13.0 - offset;
        let hue = (row * 37 % 100) as f32 / 100.0;
        renderer.fill_quad(
            Quad {
                bounds: Rectangle::new([hue * 90.0, y].into(), Size::new(200.0, 9.0)),
                ..Quad::default()
            },
            Color::from_rgb(hue, 1.0 - hue, 0.3),
        );
    }
    for (bounds, radius, fade) in bars {
        bar(renderer, *bounds, *radius, *fade);
    }
}

/// Glass drawn in place, only where it is, holds the same pixels as the whole window copied for
/// each, whatever the blurs share, and takes no more passes.
#[test]
#[ignore = "draws on a GPU"]
fn glass_drawn_in_place_matches_the_window_copied_for_each() {
    let rect = |x: f32, y: f32, width: f32, height: f32| {
        Rectangle::new([x, y].into(), Size::new(width, height))
    };
    let (even, faded) = ((0, 1.0, 0.0), (1, 0.0, 1.0));
    let header = (rect(0.0, 0.0, 360.0, 60.0), 12.0, faded);
    let tabs = (rect(40.0, 560.0, 280.0, 56.0), 12.0, even);
    let scenes: [(&str, Vec<_>, u32); 7] = [
        ("a header", vec![header], 10),
        // Apart: they share their passes.
        ("a header and tabs", vec![header, tabs], 11),
        // The second reads what the first draws.
        (
            "two buttons side by side",
            vec![
                (rect(10.0, 300.0, 44.0, 44.0), 12.0, even),
                (rect(60.0, 300.0, 44.0, 44.0), 12.0, even),
            ],
            17,
        ),
        (
            "glass on glass",
            vec![tabs, (rect(60.0, 570.0, 60.0, 30.0), 12.0, even), header],
            19,
        ),
        (
            "blurred more and less",
            vec![header, (rect(0.0, 500.0, 360.0, 140.0), 40.0, even)],
            19,
        ),
        // Too little to halve, which needs passes of its own.
        ("a small blur", vec![(header.0, 3.0, faded), tabs], 19),
        (
            "past the window's edges",
            vec![
                (rect(-30.0, -20.0, 100.0, 60.0), 12.0, even),
                (rect(300.0, 600.0, 100.0, 60.0), 12.0, even),
                (rect(0.0, 700.0, 100.0, 60.0), 12.0, even),
            ],
            11,
        ),
    ];

    let mut counts = Vec::new();
    let mut within = true;
    for halving in [Halving::Fully, Halving::Once, Halving::Never] {
        for scale in [1.0, 2.0, 3.0] {
            let viewport = Viewport::with_physical_size(
                Size::new(
                    (PAGE.width as f32 * scale) as u32,
                    (PAGE.height as f32 * scale) as u32,
                ),
                scale,
            );
            for (name, bars, passes) in &scenes {
                let mut place = renderer();
                let mut apart = renderer();
                let mut full = renderer();
                place.blur_halving = halving;
                apart.blur_halving = halving;
                full.blur_halving = Halving::Never;
                for offset in [0.0, 3.5, 120.0] {
                    let drawn = |renderer: &mut Renderer, usage| {
                        renderer.reset(Rectangle::with_size(viewport.logical_size()));
                        glass(renderer, offset, bars);
                        renderer.screenshot_from(&viewport, Color::WHITE, usage)
                    };
                    let off =
                        |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max();
                    let _ = pass_tests::take();
                    let pixels = drawn(&mut place, wgpu::TextureUsages::COPY_SRC);
                    let taken = pass_tests::take();
                    let expected = drawn(&mut apart, wgpu::TextureUsages::empty());
                    let before = pass_tests::take();
                    // Within one level: the two lay their blurs out on textures of other sizes,
                    // and a sampler that does not snap to its subtexel grid, as lavapipe's,
                    // can round a texel's position the other way.
                    let apart_by = off(&pixels, &expected).unwrap_or_default();
                    assert!(
                        apart_by <= 1,
                        "{name} at {scale}, scrolled {offset}, halved {halving:?}: off by {apart_by}"
                    );
                    if halving != Halving::Never {
                        let fine = drawn(&mut full, wgpu::TextureUsages::COPY_SRC);
                        let off = off(&pixels, &fine).unwrap_or_default();
                        eprintln!(
                            "HALVED {halving:?} {name} at {scale}, scrolled {offset}: off by {off}"
                        );
                        // Halved once, the eye cannot tell.
                        assert!(
                            halving == Halving::Fully || off <= 3,
                            "{name} at {scale} is off by {off}"
                        );
                    }
                    if scale == 2.0 && offset == 0.0 {
                        eprintln!("PASSES halved {halving:?} {name}: {taken}, before {before}");
                        counts.push((*name, taken, before));
                        within &= halving != Halving::Fully || taken <= *passes;
                    }
                }
            }
        }
    }
    assert!(within, "passes now and before: {counts:?}");
}

/// The GPU time a frame of a phone-sized window takes with each kind of glass, measured on
/// this machine's GPU: `cargo test -p iced_wgpu --lib blur_cost -- --ignored --nocapture`.
/// It asserts nothing; it prints one `BLUR-COST` line per case.
#[test]
#[ignore = "measures a GPU"]
fn blur_cost_on_a_phone_frame() {
    use std::time::Instant;

    let rect = |x: f32, y: f32, width: f32, height: f32| {
        Rectangle::new([x, y].into(), Size::new(width, height))
    };
    let size = Size::new(1080, 2400);
    let viewport = Viewport::with_physical_size(size, 3.0);
    let logical = viewport.logical_size();
    // A top edge fading out (120 px), a tab bar of glass, a sheet over the whole window.
    let edge = (
        rect(0.0, 0.0, logical.width, 40.0),
        8.0,
        (0, 0.6, 1.0),
        [0.0; 4],
    );
    let tabs = (
        rect(16.0, 730.0, 328.0, 56.0),
        12.0,
        (0, 1.0, 0.0),
        [28.0; 4],
    );
    let sheet = (
        rect(0.0, 0.0, logical.width, logical.height),
        20.0,
        (0, 1.0, 0.0),
        [0.0; 4],
    );
    let cases: [(&str, Vec<(Rectangle, f32, (u8, f32, f32), [f32; 4])>); 5] = [
        ("none", vec![]),
        ("edge", vec![edge]),
        ("tabs", vec![tabs]),
        ("edge+tabs", vec![edge, tabs]),
        ("sheet", vec![sheet]),
    ];
    let frames: u32 = 120;

    // Frames back to back with one wait at the end, so the GPU stays busy and clocked up: the
    // time per frame is what the slower of the CPU and the GPU takes. Three rounds, the fastest.
    let mut best = vec![f64::MAX; 2 * cases.len()];
    let mut passes = vec![0; 2 * cases.len()];
    let mut blurred = vec![0; 2 * cases.len()];
    for _round in 0..3 {
        for (h, halving) in [Halving::Fully, Halving::Never].into_iter().enumerate() {
            for (c, (_, bars)) in cases.iter().enumerate() {
                let mut renderer = renderer();
                renderer.blur_halving = halving;
                let texture = renderer
                    .engine
                    .device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: None,
                        size: wgpu::Extent3d {
                            width: size.width,
                            height: size.height,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: renderer.engine.format,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::COPY_SRC,
                        view_formats: &[],
                        texture_binding_view_dimension: None,
                    });
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let device = renderer.engine.device.clone();
                let queue = renderer.engine.queue.clone();
                let timed = device
                    .features()
                    .contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
                let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: None,
                    ty: wgpu::QueryType::Timestamp,
                    count: 2 * frames,
                });
                let resolved = device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: 16 * u64::from(frames),
                    usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                });
                let read = device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: 16 * u64::from(frames),
                    usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let stamp = |index: u32| {
                    if timed {
                        let mut encoder = device
                            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                        encoder.write_timestamp(&queries, index);
                        let _ = queue.submit([encoder.finish()]);
                    }
                };
                let mut start = Instant::now();
                let mut submission = None;
                for frame in 0..frames + 10 {
                    if frame == 10 {
                        let _ = renderer.engine.device.poll(wgpu::PollType::Wait {
                            submission_index: submission.take(),
                            timeout: None,
                        });
                        start = Instant::now();
                    }
                    renderer.reset(Rectangle::with_size(logical));
                    glass(&mut renderer, frame as f32 * 7.0, &[]);
                    for (bounds, radius, fade, corners) in bars {
                        renderer.draw_backdrop_blur_with_fade(
                            *bounds, *radius, *corners, fade.0, fade.1, fade.2, 1.0,
                        );
                    }
                    let _ = pass_tests::take();
                    let _ = pass_tests::take_blurred();
                    // Encoded first, so the GPU's time leaves out the CPU's.
                    let commands = renderer.encode(Some(Color::WHITE), &view, &texture, &viewport);
                    if frame >= 10 {
                        stamp(2 * (frame - 10));
                    }
                    submission = queue.submit([commands]);
                    if frame >= 10 {
                        stamp(2 * (frame - 10) + 1);
                    }
                    passes[h * cases.len() + c] = pass_tests::take();
                    blurred[h * cases.len() + c] = pass_tests::take_blurred();
                }
                let _ = renderer.engine.device.poll(wgpu::PollType::Wait {
                    submission_index: submission,
                    timeout: None,
                });
                let mut each = start.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
                if timed {
                    let mut encoder =
                        device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                    encoder.resolve_query_set(&queries, 0..2 * frames, &resolved, 0);
                    encoder.copy_buffer_to_buffer(&resolved, 0, &read, 0, 16 * u64::from(frames));
                    let _ = queue.submit([encoder.finish()]);
                    read.slice(..).map_async(wgpu::MapMode::Read, |_| {});
                    let _ = device.poll(wgpu::PollType::Wait {
                        submission_index: None,
                        timeout: None,
                    });
                    let stamps: Vec<u64> =
                        bytemuck::cast_slice(&read.slice(..).get_mapped_range().expect("mapped"))
                            .to_vec();
                    let period = f64::from(queue.get_timestamp_period());
                    let mut gpu: Vec<f64> = stamps
                        .chunks(2)
                        .map(|pair| pair[1].saturating_sub(pair[0]) as f64 * period / 1e6)
                        .collect();
                    gpu.sort_by(f64::total_cmp);
                    // The GPU's own time, its median frame.
                    each = gpu[gpu.len() / 2];
                }
                let best = &mut best[h * cases.len() + c];
                *best = best.min(each);
            }
        }
    }
    println!("BLUR-COST times are the GPU's own when it has timestamps, else a frame's wall time");
    for (h, halving) in [Halving::Fully, Halving::Never].into_iter().enumerate() {
        let base = best[h * cases.len()];
        for (c, (name, _)) in cases.iter().enumerate() {
            let each = best[h * cases.len() + c];
            println!(
                "BLUR-COST {halving:?} {name}: {each:.3} ms a frame, {:.3} ms over none, {} passes, \
                 blur passes drew on {} pixels",
                each - base,
                passes[h * cases.len() + c],
                blurred[h * cases.len() + c]
            );
        }
    }
}
