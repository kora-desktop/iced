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
                        // Halved once, the eye cannot tell. Only at scale 2 does a radius of 12
                        // halve once (sigma 24); there its box spans 23 halved texels, 46 full
                        // ones, where the full blur's spans 45. That leaves 2 to 3 levels on
                        // RADV, and 3 to 4 on lavapipe, whose filter rounds differently.
                        assert!(
                            halving == Halving::Fully || off <= 4,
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

/// A blur pipeline the driver refuses leaves the panel plain. Drawing with it anyway voided
/// every command of the frame, so nothing else drew either.
#[test]
#[ignore = "draws on a GPU"]
fn a_refused_blur_pipeline_draws_the_rest_of_the_frame() {
    let viewport = Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), 1.0);

    for usage in [wgpu::TextureUsages::COPY_SRC, wgpu::TextureUsages::empty()] {
        crate::engine::refuse::set(Some("blur pipeline"));
        let mut refused = renderer();
        draw(&mut refused);
        let pixels = refused.screenshot_from(&viewport, Color::TRANSPARENT, usage);
        crate::engine::refuse::set(None);

        assert!(refused.engine.blur_pipeline().is_none());
        assert_eq!(refused.engine.health().error_count(), 0);
        // A frame that cannot be copied from (a GL surface) is drawn into, not offscreen: only
        // the blur pipeline could copy that back. A screenshot of it needs that pipeline too.
        assert!(
            refused.blur_cache.get_scene_copy_texture().is_none(),
            "drawn offscreen with {usage:?}"
        );
        if usage.contains(wgpu::TextureUsages::COPY_SRC) {
            let mut plain = renderer();
            stripes(&mut plain);
            let stripes = plain.screenshot_from(&viewport, Color::TRANSPARENT, usage);

            assert_eq!(pixels, stripes);
            // Inside the panel the stripes stay black and white.
            assert_eq!((red(&pixels, 32, 16), red(&pixels, 28, 16)), (0, 255));
        }
    }
}
