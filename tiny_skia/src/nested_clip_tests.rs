//! A layer in a rounded clip is cut to it and its corners, as what is drawn in it directly.
use crate::Renderer;
use crate::core::renderer::Quad;
use crate::core::{Color, Font, Pixels, Rectangle, Renderer as _, Size, Transformation, Vector};
use crate::graphics::Viewport;

const SIDE: u32 = 60;
const RED: Color = Color::from_rgb(1.0, 0.0, 0.0);
const BLUE: Color = Color::from_rgb(0.0, 0.0, 1.0);

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
    Rectangle::new([x, y].into(), Size::new(width, height))
}

fn frame() -> Rectangle {
    rect(0.0, 0.0, SIDE as f32, SIDE as f32)
}

fn card() -> Rectangle {
    rect(10.0, 10.0, 40.0, 40.0)
}

/// Shorter than the corners of the card.
fn foot() -> Rectangle {
    rect(10.0, 42.0, 40.0, 8.0)
}

fn fill(renderer: &mut Renderer, bounds: Rectangle, color: Color) {
    renderer.fill_quad(
        Quad {
            bounds,
            ..Quad::default()
        },
        color,
    );
}

/// Draws a red foot in a rounded card, over a white page.
fn in_card(renderer: &mut Renderer, foot: impl FnOnce(&mut Renderer)) {
    renderer.reset(frame());
    fill(renderer, frame(), Color::WHITE);
    renderer.with_layer_rounded(card(), 14.0.into(), foot);
}

fn render(renderer: &mut Renderer, scale: f32, damage: &[Rectangle]) -> tiny_skia::Pixmap {
    let side = (SIDE as f32 * scale) as u32;
    let mut pixels = tiny_skia::Pixmap::new(side, side).unwrap();
    renderer.draw(
        &mut pixels.as_mut(),
        &mut tiny_skia::Mask::new(side, side).unwrap(),
        &Viewport::with_physical_size(Size::new(side, side), scale),
        damage,
        Color::TRANSPARENT,
    );
    pixels
}

/// The whole page, with the foot of its card drawn by `foot`.
fn page(scale: f32, foot: impl FnOnce(&mut Renderer)) -> tiny_skia::Pixmap {
    let mut renderer = Renderer::new(Font::DEFAULT, Pixels(16.0));
    in_card(&mut renderer, foot);
    render(&mut renderer, scale, &[frame() * scale])
}

#[test]
fn a_layer_in_a_rounded_clip_keeps_its_corners() {
    for scale in [1.0, 2.0] {
        let expected = page(scale, |renderer| fill(renderer, foot(), RED));
        let at = |pixels: &tiny_skia::Pixmap, x: f32, y: f32| {
            let pixel = pixels.pixel((x * scale) as u32, (y * scale) as u32);
            pixel.unwrap().demultiply().green()
        };
        assert_eq!(at(&expected, 10.0, 49.0), 255, "the corner is cut");
        assert_eq!(at(&expected, 30.0, 49.0), 0, "the foot is filled");

        let own = page(scale, |renderer| {
            renderer.with_layer(foot(), |renderer| fill(renderer, foot(), RED));
        });
        assert!(
            own.data() == expected.data(),
            "a layer of its own, {scale}x"
        );

        let past = page(scale, |renderer| {
            renderer.with_layer(foot().expand(6.0), |renderer| {
                fill(renderer, rect(0.0, 42.0, 60.0, 18.0), RED);
            });
        });
        assert!(
            past.data() == expected.data(),
            "one past the clip, {scale}x"
        );

        let moved = page(scale, |renderer| {
            renderer.with_translation(Vector::new(-7.0, 30.0), |renderer| {
                renderer.with_transformation(Transformation::scale(2.0), |renderer| {
                    // (8.5, 6, 20, 4) lands on the foot.
                    let foot = rect(8.5, 6.0, 20.0, 4.0);
                    renderer.with_layer(foot, |renderer| fill(renderer, foot, RED));
                });
            });
        });
        assert!(
            moved.data() == expected.data(),
            "one that lands there, {scale}x"
        );
    }
}

#[test]
fn a_part_of_a_layer_in_a_rounded_clip_is_drawn_as_in_the_whole() {
    let mut renderer = Renderer::new(Font::DEFAULT, Pixels(16.0));
    let draw = |renderer: &mut Renderer| {
        renderer.with_layer(foot(), |renderer| fill(renderer, foot(), RED));
    };
    in_card(&mut renderer, draw);
    let whole = render(&mut renderer, 1.0, &[frame()]);
    let parts = [rect(0.0, 0.0, 20.0, 60.0), rect(20.0, 0.0, 40.0, 60.0)];
    assert!(render(&mut renderer, 1.0, &parts).data() == whole.data());
}

#[test]
fn content_captured_in_a_rounded_clip_is_whole_where_it_moves() {
    let row = |renderer: &mut Renderer| {
        renderer.with_layer(foot(), |renderer| {
            fill(renderer, foot(), RED);
            fill(renderer, rect(10.0, 46.0, 40.0, 1.0), BLUE);
        });
    };
    let scrolled = |renderer: &mut Renderer, by: f32, cached: bool| {
        in_card(renderer, |renderer| {
            renderer.with_translation(Vector::new(0.0, -by), |renderer| {
                if cached {
                    renderer.with_cached_draw(1, foot(), row);
                } else {
                    row(renderer);
                }
            });
        });
        render(renderer, 1.0, &[frame()])
    };

    let mut cached = Renderer::new(Font::DEFAULT, Pixels(16.0));
    let mut live = Renderer::new(Font::DEFAULT, Pixels(16.0));
    for by in [0.0, 0.0, 16.0, 16.0, 0.0] {
        assert!(
            scrolled(&mut cached, by, true).data() == scrolled(&mut live, by, false).data(),
            "scrolled by {by}"
        );
    }
}
