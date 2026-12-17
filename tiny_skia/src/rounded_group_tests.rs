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
