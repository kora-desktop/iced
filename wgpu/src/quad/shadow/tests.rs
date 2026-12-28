//! A kept shadow holds to what the shader that blurs it in every pixel draws. These draw on a GPU,
//! so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored shadow::tests`.
use super::{MOST_PIXELS, Shadows};
use crate::Renderer;
use crate::core::renderer::{Headless, Quad};
use crate::core::{
    Background, Border, Color, Font, Pixels, Point, Rectangle, Renderer as _, Shadow, Size, Vector,
};
use crate::graphics::Viewport;

const SIZE: Size<u32> = Size::new(420, 420);

fn renderer() -> Renderer {
    futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter")
}

fn shadows(renderer: &Renderer) -> &Shadows {
    let shared = renderer.quad.shared.as_ref();
    &shared.expect("quads were drawn").shadows
}

/// Draws one frame of `quads` over colored stripes.
fn draw(renderer: &mut Renderer, quads: &[(Quad, Color)], scale: f32) -> Vec<u8> {
    draw_in(renderer, quads, scale, false)
}

/// As [`draw`], but `blurred`, in a layer with a rounded clip: those keep no shadows.
fn draw_in(renderer: &mut Renderer, quads: &[(Quad, Color)], scale: f32, blurred: bool) -> Vec<u8> {
    let screen = Rectangle::with_size(Size::new(
        SIZE.width as f32 / scale,
        SIZE.height as f32 / scale,
    ));
    renderer.reset(screen);
    for row in 0..42 {
        renderer.fill_quad(
            Quad {
                bounds: Rectangle::new(
                    Point::new(0.0, row as f32 * 10.0),
                    Size::new(screen.width, 5.0),
                ),
                ..Quad::default()
            },
            Color::from_rgb8(255 - row * 6, 200, row * 6),
        );
    }
    let fill = |renderer: &mut Renderer| {
        for (quad, fill) in quads {
            renderer.fill_quad(*quad, Background::Color(*fill));
        }
    };
    if blurred {
        // Rounded where nothing shows: square corners are a plain clip with `css`.
        renderer.with_layer_rounded(screen.expand(8.0), 4.0.into(), fill);
    } else {
        fill(renderer);
    }
    renderer.screenshot(
        &Viewport::with_physical_size(SIZE, scale),
        Color::from_rgb8(240, 240, 244),
    )
}

/// Asserts that two pictures are at most 1 apart in each channel, but for a few pixels at the
/// edge of a box, where they round to either side of the exact shadow: 2.
fn assert_alike(a: &[u8], b: &[u8], what: &str) {
    let far = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max();
    let (mut by_one, mut by_two) = (0, 0);
    for (a, b) in a.chunks(4).zip(b.chunks(4)) {
        match far(a, b).unwrap_or_default() {
            0 => {}
            1 => by_one += 1,
            2 => by_two += 1,
            more => panic!("{what}: {more} apart"),
        }
    }

    println!("{what}: {by_one} pixels 1 apart, {by_two} pixels 2 apart");
    assert!(by_two <= 10, "{what}: {by_two} pixels 2 apart");
}

/// A card at `at` of `size`, in pixels of the target.
fn card(at: Point, size: Size, scale: f32, radius: f32, shadow: Shadow) -> Quad {
    Quad {
        bounds: Rectangle::new(
            Point::new(at.x / scale, at.y / scale),
            Size::new(size.width / scale, size.height / scale),
        ),
        border: Border {
            radius: radius.into(),
            ..Border::default()
        },
        shadow,
        snap: false,
        ..Quad::default()
    }
}

fn shadow(alpha: f32, blur_radius: f32) -> Shadow {
    Shadow {
        color: Color::BLACK.scale_alpha(alpha),
        offset: Vector::new(0.0, 4.0),
        blur_radius,
        ..Shadow::default()
    }
}

#[test]
#[ignore = "draws on a GPU"]
fn a_kept_shadow_looks_as_the_blurred_one() {
    let white = Color::WHITE;
    let line = Border {
        color: Color::from_rgba8(60, 80, 200, 0.7),
        width: 2.0,
        radius: 12.0.into(),
        ..Border::default()
    };
    let soft = shadow(0.25, 24.0);
    let at = Point::new(80.0, 90.0);
    let between = Point::new(80.3, 90.7);
    let size = Size::new(240.0, 200.0);
    let round = |at, size, radius, shadow| card(at, size, 1.0, radius, shadow);
    let cases = [
        ("on pixels", round(at, size, 16.0, soft), white),
        ("between pixels", round(between, size, 16.0, soft), white),
        (
            "a size between pixels",
            round(between, Size::new(239.4, 200.8), 16.0, soft),
            white,
        ),
        (
            "snapped",
            Quad {
                snap: true,
                ..round(between, size, 16.0, soft)
            },
            white,
        ),
        ("square corners", round(at, size, 0.0, soft), white),
        (
            "a pill",
            round(between, Size::new(240.0, 48.0), 24.0, soft),
            white,
        ),
        (
            "a circle",
            round(between, Size::new(56.0, 56.0), 28.0, soft),
            white,
        ),
        (
            "smaller than its blur",
            round(at, Size::new(20.0, 14.0), 6.0, shadow(0.5, 40.0)),
            white,
        ),
        (
            "wide",
            round(at, Size::new(300.0, 30.0), 8.0, shadow(0.3, 12.0)),
            white,
        ),
        (
            "tall",
            round(at, Size::new(30.0, 260.0), 8.0, shadow(0.3, 12.0)),
            white,
        ),
        (
            "four radii",
            Quad {
                border: Border {
                    radius: crate::core::border::Radius {
                        top_left: 0.0,
                        top_right: 40.0,
                        bottom_right: 12.0,
                        bottom_left: 90.0,
                    },
                    ..Border::default()
                },
                ..round(at, size, 0.0, soft)
            },
            white,
        ),
        (
            "grown and moved",
            round(
                between,
                size,
                16.0,
                Shadow {
                    offset: Vector::new(-13.0, 21.5),
                    spread_radius: 7.0,
                    ..soft
                },
            ),
            white,
        ),
        (
            "shrunk",
            round(
                at,
                size,
                16.0,
                Shadow {
                    offset: Vector::new(0.0, 14.0),
                    spread_radius: -9.0,
                    ..soft
                },
            ),
            white,
        ),
        (
            "with a border",
            Quad {
                border: line,
                ..round(between, size, 0.0, soft)
            },
            white,
        ),
        (
            "without a fill",
            Quad {
                border: line,
                ..round(at, size, 0.0, soft)
            },
            Color::TRANSPARENT,
        ),
        (
            "a fill one sees through",
            round(between, size, 16.0, soft),
            white.scale_alpha(0.5),
        ),
        (
            "a strong color",
            round(
                at,
                size,
                16.0,
                Shadow {
                    color: Color::from_rgb8(220, 0, 120),
                    ..soft
                },
            ),
            white,
        ),
        ("sharp", round(at, size, 16.0, shadow(0.4, 3.0)), white),
    ];

    for scale in [1.0, 1.75, 3.0] {
        for (name, quad, fill) in cases {
            // The same pixels at each scale, so that the case stays inside the picture.
            let (x, y) = (quad.bounds.x / scale, quad.bounds.y / scale);
            let quad = Quad {
                bounds: Rectangle::new(Point::new(x, y), quad.bounds.size() * (1.0 / scale)),
                ..quad
            };
            let mut renderer = renderer();
            let blurred = draw_in(&mut renderer, &[(quad, fill)], scale, true);
            assert!(shadows(&renderer).masks.is_empty(), "{name}: not blurred");
            let kept = draw(&mut renderer, &[(quad, fill)], scale);
            assert_eq!(shadows(&renderer).masks.len(), 1, "{name}: not kept");
            assert_alike(&blurred, &kept, &format!("{name} at {scale}"));
        }
    }
}

#[test]
#[ignore = "draws on a GPU"]
fn what_no_mask_fits_is_blurred() {
    let mut renderer = renderer();
    let at = Point::new(60.4, 60.6);
    let size = Size::new(200.0, 120.0);
    let sharp = card(at, size, 1.0, 16.0, shadow(0.4, 3.0));
    let far = card(at, size, 1.0, 16.0, shadow(0.4, 180.0));
    let round = card(
        at,
        Size::new(2000.0, 2000.0),
        1.0,
        1000.0,
        shadow(0.4, 24.0),
    );
    let endless = card(
        Point::ORIGIN,
        Size::new(f32::INFINITY, f32::INFINITY),
        1.0,
        f32::INFINITY,
        shadow(0.4, 24.0),
    );
    for quad in [sharp, far, round, endless] {
        for _ in 0..3 {
            let _ = draw(&mut renderer, &[(quad, Color::WHITE)], 1.0);
            assert!(shadows(&renderer).masks.is_empty());
        }
    }
}

#[test]
#[ignore = "draws on a GPU"]
fn a_card_that_moves_or_fades_keeps_its_shadow() {
    let mut renderer = renderer();
    let mut mask = None;
    for frame in 0..20 {
        let step = frame as f32;
        let at = Point::new(60.0 + step * 3.3, 200.0 - step * 5.1);
        let size = Size::new(200.0, 120.0);
        let quad = card(at, size, 1.0, 16.0, shadow(0.3 - step * 0.01, 24.0));
        let frames = [(quad, Color::WHITE)];
        let drawn = draw(&mut renderer, &frames, 1.0);
        let masks = &shadows(&renderer).masks;
        assert_eq!(masks.len(), 1, "frame {frame}");
        let view = masks.values().next().map(|mask| mask.view.clone());
        assert!(mask.is_none() || mask == view, "frame {frame}: a new mask");
        mask = view;

        let blurred = draw_in(&mut self::renderer(), &frames, 1.0, true);
        assert_alike(&drawn, &blurred, &format!("frame {frame}"));
    }
}

/// So a frame drawn again in part, whose shadow has a mask, matches one drawn whole.
#[test]
#[ignore = "draws on a GPU"]
fn the_first_frame_draws_as_every_later_one() {
    let mut renderer = renderer();
    let quad = card(
        Point::new(80.3, 80.7),
        Size::new(200.4, 120.6),
        1.0,
        16.0,
        shadow(0.4, 24.0),
    );
    let first = draw(&mut renderer, &[(quad, Color::WHITE)], 1.0);
    for frame in 1..4 {
        let later = draw(&mut renderer, &[(quad, Color::WHITE)], 1.0);
        assert!(first == later, "frame {frame} differs");
    }
}

#[test]
#[ignore = "draws on a GPU"]
fn cards_longer_than_their_corners_share_a_mask() {
    let mut renderer = renderer();
    let soft = shadow(0.4, 24.0);
    for step in 0..12 {
        let size = Size::new(140.0 + step as f32 * 12.7, 150.0 + step as f32 * 9.3);
        let quad = card(Point::new(60.0, 50.0), size, 1.0, 16.0, soft);
        let far = card(Point::new(40.0, 405.0), size * 40.0, 1.0, 16.0, soft);
        let frames = [(quad, Color::WHITE), (far, Color::WHITE)];
        let drawn = draw(&mut renderer, &frames, 1.0);
        assert_eq!(shadows(&renderer).masks.len(), 1, "size {step}");

        let blurred = draw_in(&mut self::renderer(), &frames, 1.0, true);
        assert_alike(&drawn, &blurred, &format!("size {step}"));
    }
}

#[test]
#[ignore = "draws on a GPU"]
fn a_card_that_grows_never_draws_a_stretched_shadow() {
    let mut renderer = renderer();
    let soft = shadow(0.4, 24.0);
    // At rest, growing, and at rest again.
    let steps = [0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 12, 12, 12];
    let mut most_masks = 0;
    for (frame, step) in steps.into_iter().enumerate() {
        let size = Size::new(80.0 + step as f32 * 7.7, 60.0 + step as f32 * 4.3);
        let quad = card(Point::new(70.0, 70.0), size, 1.0, 16.0, soft);
        let frames = [(quad, Color::WHITE)];
        let drawn = draw(&mut renderer, &frames, 1.0);
        let blurred = draw_in(&mut self::renderer(), &frames, 1.0, true);
        assert_alike(&drawn, &blurred, &format!("frame {frame}, size {step}"));
        most_masks = most_masks.max(shadows(&renderer).masks.len());
    }

    // The one at rest, and the last one on the way.
    assert!(most_masks <= 3, "{most_masks} masks at once");
    assert_eq!(shadows(&renderer).masks.len(), 1);
}

#[test]
#[ignore = "draws on a GPU"]
fn a_shadow_no_longer_drawn_is_let_go() {
    let mut renderer = renderer();
    let quad = card(
        Point::new(80.0, 80.0),
        Size::new(200.0, 120.0),
        1.0,
        16.0,
        shadow(0.3, 24.0),
    );
    let card = [(quad, Color::WHITE)];
    // One drawn once goes at once.
    let _ = draw(&mut renderer, &card, 1.0);
    let _ = draw(&mut renderer, &[], 1.0);
    assert!(shadows(&renderer).masks.is_empty());

    for _ in 0..crate::buffer::CALM {
        let _ = draw(&mut renderer, &card, 1.0);
    }
    let kept = shadows(&renderer).bytes();
    assert!(kept > 0);

    // One that blinks stays.
    for _ in 1..crate::buffer::CALM {
        let _ = draw(&mut renderer, &[], 1.0);
    }
    let _ = draw(&mut renderer, &card, 1.0);
    assert_eq!(shadows(&renderer).bytes(), kept);

    for _ in 0..crate::buffer::CALM {
        let _ = draw(&mut renderer, &[], 1.0);
    }
    assert_eq!(shadows(&renderer).bytes(), 0);
    assert!(shadows(&renderer).masks.is_empty());

    // And it can come back, and go at once when the memory is needed.
    let _ = draw(&mut renderer, &card, 1.0);
    assert_eq!(shadows(&renderer).bytes(), kept);
    renderer.release_memory();
    assert_eq!(shadows(&renderer).bytes(), 0);
    let _ = draw(&mut renderer, &card, 1.0);
}

#[test]
#[ignore = "draws on a GPU"]
fn the_masks_stay_under_their_bound() {
    let mut renderer = renderer();
    // Shapes too different to share a mask, more than the bound has room for.
    let cards: Vec<_> = (0..60)
        .map(|index| {
            let step = index as f32;
            let size = Size::new(260.0 + step * 2.0, 330.0 - step);
            let quad = card(Point::new(20.0, 20.0), size, 1.0, 120.0, shadow(0.1, 40.0));
            (quad, Color::WHITE.scale_alpha(0.05))
        })
        .collect();
    let _ = draw(&mut renderer, &cards, 1.0);
    let shadows = shadows(&renderer);
    let held: u32 = shadows.masks.keys().map(super::Shape::pixels).sum();

    println!(
        "{} of {} kept, {held} bytes",
        shadows.masks.len(),
        cards.len()
    );
    assert!(shadows.masks.len() < cards.len(), "all of them fit");
    assert!(held <= MOST_PIXELS && held * 10 > MOST_PIXELS * 9);
    assert_eq!(shadows.bytes(), u64::from(held));
}
