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
/// each, whatever the blurs share, and takes fewer passes.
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
                    assert_eq!(
                        off(&pixels, &expected),
                        Some(0),
                        "{name} at {scale}, scrolled {offset}, halved {halving:?}"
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

#[allow(clippy::type_complexity)]
fn probe_scenes() -> Vec<(&'static str, Vec<(Rectangle, f32, (u8, f32, f32))>)> {
    let rect = |x: f32, y: f32, width: f32, height: f32| {
        Rectangle::new([x, y].into(), Size::new(width, height))
    };
    let (even, faded) = ((0, 1.0, 0.0), (1, 0.0, 1.0));
    let header = (rect(0.0, 0.0, 360.0, 60.0), 12.0, faded);
    let tabs = (rect(40.0, 560.0, 280.0, 56.0), 12.0, even);
    vec![
        ("a header", vec![header]),
        ("a header and tabs", vec![header, tabs]),
        (
            "glass on glass",
            vec![tabs, (rect(60.0, 570.0, 60.0, 30.0), 12.0, even), header],
        ),
    ]
}

#[test]
#[ignore = "probe"]
fn probe_second_frame() {
    let runs: usize = std::env::var("PROBE_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20);
    let viewport = Viewport::with_physical_size(Size::new(PAGE.width, PAGE.height), 1.0);
    let drawn = |renderer: &mut Renderer, offset: f32, bars: &[_], usage| {
        renderer.reset(Rectangle::with_size(viewport.logical_size()));
        glass(renderer, offset, bars);
        renderer.screenshot_from(&viewport, Color::WHITE, usage)
    };
    let diff = |a: &[u8], b: &[u8]| {
        let (mut x0, mut y0, mut x1, mut y1, mut max, mut n) = (u32::MAX, u32::MAX, 0, 0, 0u8, 0);
        let mut worst = (0, 0, [0u8; 4], [0u8; 4]);
        for (i, (p, q)) in a.chunks(4).zip(b.chunks(4)).enumerate() {
            let d = p.iter().zip(q).map(|(p, q)| p.abs_diff(*q)).max().unwrap();
            if d > 0 {
                let (x, y) = (i as u32 % PAGE.width, i as u32 / PAGE.width);
                n += 1;
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
                if d > max {
                    max = d;
                    worst = (x, y, p.try_into().unwrap(), q.try_into().unwrap());
                }
            }
        }
        (max > 0).then(|| format!("max {max} px {n} box {x0},{y0}..{x1},{y1} worst {worst:?}"))
    };
    let mut fails = 0;
    for run in 0..runs {
        for halving in [Halving::Fully, Halving::Once, Halving::Never] {
            for (name, bars) in probe_scenes() {
                for (mode, usage) in [
                    ("place", wgpu::TextureUsages::COPY_SRC),
                    ("apart", wgpu::TextureUsages::empty()),
                ] {
                    let mut fresh = renderer();
                    fresh.blur_halving = halving;
                    let reference = drawn(&mut fresh, 3.5, &bars, usage);
                    let mut second = renderer();
                    second.blur_halving = halving;
                    let _ = drawn(&mut second, 0.0, &bars, usage);
                    let got = drawn(&mut second, 3.5, &bars, usage);
                    if let Some(d) = diff(&got, &reference) {
                        fails += 1;
                        eprintln!("PROBE run {run} {halving:?} {name} {mode}: second vs fresh {d}");
                    }
                    let again = drawn(&mut fresh, 3.5, &bars, usage);
                    if let Some(d) = diff(&again, &reference) {
                        fails += 1;
                        eprintln!("PROBE run {run} {halving:?} {name} {mode}: same twice {d}");
                    }
                }
            }
        }
    }
    assert_eq!(fails, 0);
}

#[test]
#[ignore = "probe"]
fn probe_rows_only() {
    let runs: usize = std::env::var("PROBE_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(200);
    if std::env::var("PROBE_NOSPLIT").is_ok() {
        crate::quad::NO_SPLIT.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let offset: f32 = std::env::var("PROBE_OFFSET")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3.5);
    let viewport = Viewport::with_physical_size(Size::new(PAGE.width, PAGE.height), 1.0);
    let mut renderer = renderer();
    let mut first: Option<Vec<u8>> = None;
    let mut fails = 0;
    let mut digests = Vec::new();
    for run in 0..runs {
        renderer.reset(Rectangle::with_size(viewport.logical_size()));
        glass(&mut renderer, offset, &[]);
        crate::buffer::PROBE_DIGEST.with(|d| d.set(0xcbf29ce484222325));
        let got = renderer.screenshot_from(&viewport, Color::WHITE, wgpu::TextureUsages::COPY_SRC);
        let digest = crate::buffer::PROBE_DIGEST.with(std::cell::Cell::get);
        digests.push(digest);
        let Some(first) = &first else {
            first = Some(got);
            continue;
        };
        if got != *first {
            eprintln!(
                "PROBE hole frame {run} digest {digest:x} first {:x}",
                digests[0]
            );
        }
        for (i, (p, q)) in got.chunks(4).zip(first.chunks(4)).enumerate() {
            if p != q {
                fails += 1;
                if fails < 12 {
                    eprintln!(
                        "PROBE frame {run} at {},{}: {p:?} first {q:?}",
                        i as u32 % PAGE.width,
                        i as u32 / PAGE.width
                    );
                }
            }
        }
    }
    digests.sort_unstable();
    digests.dedup();
    eprintln!(
        "PROBE pixels off: {fails}, distinct digests {}",
        digests.len()
    );
    assert_eq!(fails, 0);
}

fn probe_read(
    renderer: &Renderer,
    texture: &wgpu::Texture,
    encoder: Option<wgpu::CommandEncoder>,
) -> Vec<u8> {
    let device = &renderer.engine.device;
    let size = texture.size();
    let row = (size.width * 4).div_ceil(256) * 256;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (row * size.height) as u64,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = encoder.unwrap_or_else(|| device.create_command_encoder(&Default::default()));
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        size,
    );
    let index = renderer.engine.queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    let _ = device.poll(wgpu::PollType::Wait {
        submission_index: index,
        timeout: None,
    });
    let mapped = slice.get_mapped_range().unwrap();
    mapped
        .chunks(row as usize)
        .flat_map(|r| r[..(size.width * 4) as usize].to_vec())
        .collect()
}

#[test]
#[ignore = "probe"]
fn probe_read_twice() {
    let runs: usize = std::env::var("PROBE_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let viewport = Viewport::with_physical_size(Size::new(PAGE.width, PAGE.height), 1.0);
    let mut renderer = renderer();
    let mut first: Option<Vec<u8>> = None;
    let (mut a, mut b) = (0, 0);
    for run in 0..runs {
        renderer.reset(Rectangle::with_size(viewport.logical_size()));
        glass(&mut renderer, 3.5, &[]);
        renderer.open_image_uploads();
        let texture = renderer
            .engine
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: PAGE.width,
                    height: PAGE.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: renderer.engine.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
        let view = texture.create_view(&Default::default());
        let encoder = renderer.draw(Some(Color::WHITE), &view, Some(&texture), &viewport);
        renderer.staging_belt.finish();
        let once = probe_read(&renderer, &texture, Some(encoder));
        renderer.staging_belt.recall();
        let twice = probe_read(&renderer, &texture, None);
        let Some(first) = &first else {
            first = Some(once);
            continue;
        };
        let count = |got: &[u8]| {
            got.chunks(4)
                .zip(first.chunks(4))
                .filter(|(p, q)| p != q)
                .count()
        };
        let (x, y) = (count(&once), count(&twice));
        if x + y > 0 {
            eprintln!("PROBE frame {run}: same submission off {x}, read again off {y}");
        }
        a += x;
        b += y;
    }
    eprintln!("PROBE totals: same submission {a}, read again {b}");
    assert_eq!(a + b, 0);
}

/// Plain wgpu: rows as a middle drawn without blending and a bottom strip drawn blended,
/// sharing an edge that lies on pixel centers.
#[test]
#[ignore = "probe"]
fn probe_plain_wgpu() {
    let runs: usize = std::env::var("PROBE_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(500);
    let one_pipeline = std::env::var("PROBE_ONE").is_ok();
    let batched = std::env::var("PROBE_BATCHED").is_ok();
    let renderer = renderer();
    let device = &renderer.engine.device;
    let format = match std::env::var("PROBE_FORMAT").as_deref() {
        Ok("rgba8") => wgpu::TextureFormat::Rgba8Unorm,
        Ok("bgra8") => wgpu::TextureFormat::Bgra8Unorm,
        Ok("rgba8s") => wgpu::TextureFormat::Rgba8UnormSrgb,
        Ok("bgra8s") => wgpu::TextureFormat::Bgra8UnormSrgb,
        Ok("rgb10a2") => wgpu::TextureFormat::Rgb10a2Unorm,
        _ => renderer.engine.format,
    };
    eprintln!("PROBE format {format:?}");
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(
            format!(
                "const BATCHED: bool = {batched};\nconst WIDTH: u32 = {}u;\n{}",
                PAGE.width,
                r#"
struct Out { @builtin(position) position: vec4<f32>, @location(0) color: vec4<f32>, @location(1) pos: vec2<f32>, @location(2) size: vec2<f32>, @location(3) radius: vec4<f32>, @location(4) widths: vec4<f32>, @location(5) border_color: vec4<f32> }
@vertex fn vs(@builtin(vertex_index) v: u32, @builtin(instance_index) i: u32) -> Out {
    let n = select(i / 2u, i % 60u, BATCHED);
    let row = f32(n);
    let part = select(i % 2u, i / 60u, BATCHED);
    let hue = f32(n * 37u % 100u) / 100.0;
    let top = row * 13.0 - 3.5;
    let x0 = hue * 90.0 + 1.0;
    let x1 = hue * 90.0 + 199.0;
    // Middle: top+1 .. top+8; bottom: top+8 .. top+9.5
    let y0 = select(top + 1.0, top + 8.0, part == 1u);
    let y1 = select(top + 8.0, top + 9.5, part == 1u);
    let corner = vec2<f32>((vec2(1u, 2u) + v) % vec2(6u) < vec2(3u));
    let p = mix(vec2(x0, y0), vec2(x1, y1), corner);
    var out: Out;
    out.position = vec4(p.x / 180.0 - 1.0, 1.0 - p.y / 320.0, 0.0, 1.0);
    out.color = vec4(hue, 1.0 - hue, 0.3, 1.0 - f32(i) * 1e-9);
    out.pos = vec2(hue * 90.0, top);
    out.size = vec2(200.0, 9.0);
    out.radius = vec4(0.0);
    out.widths = vec4(0.0);
    out.border_color = vec4(0.0);
    return out;
}
@fragment fn fs(input: Out) -> @location(0) vec4<f32> { return input.color; }
fn sdf(p: vec2<f32>, size: vec2<f32>, corners: vec4<f32>) -> f32 {
    var box_half = select(corners.yz, corners.xw, p.x > 0.0);
    var corner = select(box_half.y, box_half.x, p.y > 0.0);
    var q = abs(p) - size + corner;
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2(0.0))) - corner;
}
@fragment fn fs_pos_rgb(input: Out) -> @location(0) vec4<f32> {
    return vec4(input.color.rgb * clamp(input.pos.y + 9.5 - input.position.y, 0.0, 1.0), 1.0);
}
@fragment fn fs_pos_alpha(input: Out) -> @location(0) vec4<f32> {
    return vec4(input.color.rgb, clamp(input.pos.y + 9.5 - input.position.y, 0.0, 1.0));
}
@fragment fn fs_099(input: Out) -> @location(0) vec4<f32> {
    return vec4(input.color.rgb * 0.99, 0.99);
}
@fragment fn fs_mixed(input: Out) -> @location(0) vec4<f32> {
    let a = select(1.0, 0.99, input.position.y > input.pos.y + 8.5);
    return vec4(input.color.rgb * a, a);
}
@fragment fn fs_cov_capped(input: Out) -> @location(0) vec4<f32> {
    return input.color * min(clamp(input.pos.y + 9.5 - input.position.y, 0.0, 1.0), 0.999);
}
@fragment fn fs_mixed05(input: Out) -> @location(0) vec4<f32> {
    let a = select(1.0, 0.5, input.position.y > input.pos.y + 8.5);
    return vec4(input.color.rgb * a, a);
}
@fragment fn fs_half(input: Out) -> @location(0) vec4<f32> {
    return vec4(input.color.rgb * 0.5, 0.5);
}
@group(0) @binding(0) var<storage, read_write> counts: array<atomic<u32>>;
@fragment fn fs_count(input: Out) -> @location(0) vec4<f32> {
    atomicAdd(&counts[u32(input.position.y) * WIDTH + u32(input.position.x)], 1u);
    return vec4(input.color.rgb, clamp(input.pos.y + 9.5 - input.position.y, 0.0, 1.0));
}
@fragment fn fs_one(input: Out) -> @location(0) vec4<f32> {
    return vec4(input.color.rgb, 1.0);
}
@fragment fn fs_cov(input: Out) -> @location(0) vec4<f32> {
    return input.color * clamp(input.pos.y + 9.5 - input.position.y, 0.0, 1.0);
}
@fragment fn fs_sdf(input: Out) -> @location(0) vec4<f32> {
    let at = input.position.xy;
    let dist = sdf(-(at - input.pos - input.size * 0.5) * 2.0, input.size, input.radius * 2.0) / 2.0;
    var color = input.color;
    let bw = input.widths;
    if max(max(bw.x, bw.y), max(bw.z, bw.w)) > 0.0 {
        color = mix(color, input.border_color, clamp(dist + bw.x + 0.5, 0.0, 1.0));
    }
    let clip = clamp(0.5 - sdf(-(at - vec2(5000.0)) * 2.0, vec2(20000.0), vec4(0.0)) / 2.0, 0.0, 1.0);
    return color * clamp(0.5 - dist, 0.0, 1.0) * clip;
}
"#
            )
            .into(),
        ),
    });
    let pipeline = |blend: Option<wgpu::BlendState>| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(
                    std::env::var("PROBE_FS").map_or("fs", |name| String::leak(name)),
                ),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        })
    };
    let opaque = pipeline(
        std::env::var("PROBE_ALLBLEND")
            .is_ok()
            .then_some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
    );
    let no_middle = std::env::var("PROBE_NOMIDDLE").is_ok();
    let clear = std::env::var("PROBE_CLEAR")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .map_or(wgpu::Color::WHITE, |v| wgpu::Color {
            r: v,
            g: v,
            b: v,
            a: 1.0,
        });
    let mut blend = if std::env::var("PROBE_BLEND_ALPHA").is_ok() {
        wgpu::BlendState::ALPHA_BLENDING
    } else {
        wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING
    };
    match std::env::var("PROBE_ALPHA_OP").as_deref() {
        Ok("max") => {
            blend.alpha = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Max,
            }
        }
        Ok("under") => {
            blend.alpha = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::OneMinusDstAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            }
        }
        Ok("add") => {
            blend.alpha = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            }
        }
        _ => {}
    }
    let blended = pipeline(Some(blend));
    let mut first: Option<Vec<u8>> = None;
    let mut fails = 0;
    let counting = std::env::var("PROBE_FS").as_deref() == Ok("fs_count");
    let count_bytes = u64::from(PAGE.width * PAGE.height * 4);
    let counts = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: count_bytes,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let counts_read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: count_bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let counts_group = counting.then(|| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &blended.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: counts.as_entire_binding(),
            }],
        })
    });
    for run in 0..runs {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: PAGE.width,
                height: PAGE.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.clear_buffer(&counts, 0, None);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if batched {
                if !no_middle {
                    pass.set_pipeline(&opaque);
                    pass.draw(0..6, 0..60);
                }
                pass.set_pipeline(if one_pipeline { &opaque } else { &blended });
                if let Some(group) = &counts_group {
                    pass.set_bind_group(0, group, &[]);
                }
                pass.draw(0..6, 60..120);
            } else {
                for row in 0..50u32 {
                    pass.set_pipeline(&opaque);
                    pass.draw(0..6, row * 2..row * 2 + 1);
                    pass.set_pipeline(if one_pipeline { &opaque } else { &blended });
                    pass.draw(0..6, row * 2 + 1..row * 2 + 2);
                }
            }
        }
        encoder.copy_buffer_to_buffer(&counts, 0, &counts_read, 0, count_bytes);
        let got = probe_read(&renderer, &texture, Some(encoder));
        let shaded: Vec<u32> = if counting {
            let slice = counts_read.slice(..);
            slice.map_async(wgpu::MapMode::Read, |_| {});
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            let words = bytemuck::cast_slice(&slice.get_mapped_range().unwrap()).to_vec();
            counts_read.unmap();
            words
        } else {
            Vec::new()
        };
        let Some(first) = &first else {
            first = Some(got);
            continue;
        };
        for (i, (p, q)) in got.chunks(4).zip(first.chunks(4)).enumerate() {
            if p != q {
                fails += 1;
                if fails < 8 {
                    eprintln!(
                        "PROBE frame {run} at {},{}: {p:?} first {q:?} shaded {:?}",
                        i as u32 % PAGE.width,
                        i as u32 / PAGE.width,
                        shaded.get(i)
                    );
                }
            }
        }
    }
    eprintln!("PROBE pixels off: {fails}");
    assert_eq!(fails, 0);
}
