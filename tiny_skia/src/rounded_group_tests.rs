use crate::Renderer;
use crate::core::border::Radius;
use crate::core::renderer::{Group, Quad};
use crate::core::{Color, Font, Pixels, Rectangle, Renderer as _, Size};
use crate::graphics::Viewport;

const SIDE: u32 = 40;

fn renderer() -> Renderer {
    let mut renderer = Renderer::new(Font::DEFAULT, Pixels(16.0));
    renderer.reset(frame());
    renderer
}

fn frame() -> Rectangle {
    Rectangle::with_size(Size::new(SIDE as f32, SIDE as f32))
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

fn isolated() -> Group {
    Group {
        isolated: true,
        ..Group::default()
    }
}

fn render(renderer: &mut Renderer) -> tiny_skia::Pixmap {
    let mut pixels = tiny_skia::Pixmap::new(SIDE, SIDE).unwrap();
    let viewport = Viewport::with_physical_size(Size::new(SIDE, SIDE), 1.0);
    let mut mask = tiny_skia::Mask::new(SIDE, SIDE).unwrap();
    renderer.draw(
        &mut pixels.as_mut(),
        &mut mask,
        &viewport,
        &[frame()],
        Color::TRANSPARENT,
    );
    pixels
}

/// Green: none in the red fill, all of it in the white page.
fn green(pixels: &tiny_skia::Pixmap, x: u32, y: u32) -> u8 {
    pixels.pixel(x, y).unwrap().demultiply().green()
}

/// A rounded box whose content sits in a clip of its own, a pixel past the box, as
/// icetron's rounded `overflow: hidden` draws it: the group around the content is what
/// cuts it to the corners.
fn rounded_box(renderer: &mut Renderer) {
    let own = Rectangle::new([10.0, 10.0].into(), Size::new(20.0, 20.0));
    renderer.start_layer_rounded(own, Radius::from(8.0));
    renderer.start_group(own, &isolated());
    renderer.start_layer(own.expand(1.0));
    fill(renderer, own.expand(1.0), Color::from_rgb(1.0, 0.0, 0.0));
    renderer.end_layer();
    renderer.end_group();
    renderer.end_layer();
}

#[test]
fn a_rounded_box_keeps_its_corners_in_a_picture_of_its_own() {
    let mut renderer = renderer();
    fill(&mut renderer, frame(), Color::WHITE);
    rounded_box(&mut renderer);
    let pixels = render(&mut renderer);

    assert_eq!(green(&pixels, 20, 20), 0, "the middle is filled");
    assert_eq!(green(&pixels, 10, 10), 255, "the corner is cut");
    assert_eq!(green(&pixels, 9, 20), 255, "the side is cut");
}

/// Opens pictures as large as the frame, which take all the room there is, then draws.
fn without_room(renderer: &mut Renderer, draw: impl FnOnce(&mut Renderer)) {
    for _ in 0..4 {
        renderer.start_group(frame(), &isolated());
    }
    draw(renderer);
    for _ in 0..4 {
        renderer.end_group();
    }
}

/// A square box holding a rounded one that reaches past it.
fn rounded_past_a_square(renderer: &mut Renderer) {
    let held = Rectangle::new([10.0, 10.0].into(), Size::new(20.0, 20.0));
    renderer.start_layer(held);
    renderer.start_group(held, &isolated());
    let inner = Rectangle::new([20.0, 20.0].into(), Size::new(20.0, 20.0));
    renderer.start_layer_rounded(inner, Radius::from(8.0));
    fill(renderer, inner, Color::from_rgb(1.0, 0.0, 0.0));
    renderer.end_layer();
    renderer.end_group();
    renderer.end_layer();
}

#[test]
fn a_rounded_clip_cut_by_a_group_without_room_rounds_only_its_own_corners() {
    let mut picture = renderer();
    fill(&mut picture, frame(), Color::WHITE);
    rounded_past_a_square(&mut picture);
    let picture = render(&mut picture);

    let mut held = renderer();
    fill(&mut held, frame(), Color::WHITE);
    without_room(&mut held, rounded_past_a_square);
    let held = render(&mut held);

    for (x, y) in [(20, 20), (27, 20), (29, 20), (20, 27), (29, 29), (35, 35)] {
        assert_eq!(
            green(&held, x, y),
            green(&picture, x, y),
            "({x}, {y}) as in a picture"
        );
    }
    assert_eq!(green(&held, 20, 20), 255, "its own corner is round");
    // An 8 px corner on a 10 px box stays 8 px: (21, 22) is past its curve, not a 5 px one's.
    assert!(
        green(&held, 21, 22) > 200,
        "its own corner keeps its radius"
    );
    assert!(green(&picture, 21, 22) > 200, "as in a picture");
    assert_eq!(
        green(&held, 29, 20),
        0,
        "the corner the cut makes is square"
    );
}

#[test]
fn a_rounded_box_keeps_its_corners_when_the_frame_has_no_room_for_its_picture() {
    let mut renderer = renderer();
    fill(&mut renderer, frame(), Color::WHITE);
    // Pictures as large as the frame, open around the box, take all the room there is.
    for _ in 0..4 {
        renderer.start_group(frame(), &isolated());
    }
    rounded_box(&mut renderer);
    for _ in 0..4 {
        renderer.end_group();
    }
    let pixels = render(&mut renderer);

    assert_eq!(green(&pixels, 20, 20), 0, "the middle is filled");
    assert_eq!(green(&pixels, 10, 10), 255, "the corner is cut");
    assert_eq!(green(&pixels, 9, 20), 255, "the side is cut");
}
