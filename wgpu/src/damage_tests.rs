//! A frame drawn again only where it changed holds the same pixels as the frame drawn whole.
//! They draw on a GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored damage_tests` on a machine with one.
use crate::Renderer;
use crate::core::renderer::{Headless, Quad};
use crate::core::text::{Alignment, Ellipsis, LineHeight, Renderer as _, Shaping, Text, Wrapping};
use crate::core::{
    Border, Color, Font, Pixels, Point, Rectangle, Renderer as _, Shadow, Size, Vector, alignment,
};
use crate::graphics::Viewport;

/// Twice the page each way: a page that changes all over is drawn whole.
const WIDTH: u32 = 400;
const HEIGHT: u32 = 320;

fn renderer() -> Renderer {
    futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter")
}

fn screen() -> Rectangle {
    Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32))
}

fn quad(renderer: &mut Renderer, bounds: Rectangle, radius: f32, color: Color) {
    renderer.fill_quad(
        Quad {
            bounds,
            border: Border::default().rounded(radius),
            ..Quad::default()
        },
        color,
    );
}

fn text(renderer: &mut Renderer, content: &str, position: Point, align_x: Alignment) {
    renderer.fill_text(
        Text {
            content: content.to_owned(),
            bounds: Size::new(120.0, 24.0),
            size: Pixels(18.0),
            line_height: LineHeight::default(),
            font: Font::DEFAULT,
            align_x,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::default(),
            wrapping: Wrapping::None,
            ellipsis: Ellipsis::default(),
            hint_factor: None,
            letter_spacing: None,
        },
        position,
        Color::BLACK,
        screen(),
    );
}

/// A page: its ground, cards with shadows, a line of text in each, and a rounded panel in a
/// layer of its own. `step` moves, recolors and rewrites some of it.
fn page(renderer: &mut Renderer, step: usize) {
    quad(renderer, screen(), 0.0, Color::from_rgb(0.95, 0.95, 0.97));
    for row in 0..4 {
        let y = 8.0 + row as f32 * 36.0;
        let x = if row == 1 {
            8.0 + step as f32 * 7.0
        } else {
            8.0
        };
        renderer.fill_quad(
            Quad {
                bounds: Rectangle::new([x, y].into(), Size::new(110.0, 28.0)),
                border: Border::default().rounded(6.0),
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.3),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 4.0,
                    ..Shadow::default()
                },
                ..Quad::default()
            },
            if row == 2 && step % 2 == 1 {
                Color::from_rgb(0.8, 0.3, 0.3)
            } else {
                Color::WHITE
            },
        );
        let label = if row == 3 {
            format!("Item {}", step * 7)
        } else {
            format!("Item {row}")
        };
        text(
            renderer,
            &label,
            Point::new(x + 6.0, y + 4.0),
            Alignment::Left,
        );
    }
    text(
        renderer,
        if step.is_multiple_of(2) {
            "left"
        } else {
            "right side"
        },
        Point::new(190.0, 140.0),
        Alignment::Right,
    );
    renderer.with_layer_rounded(
        Rectangle::new([130.0, 8.0].into(), Size::new(62.0, 100.0)),
        8.0.into(),
        |renderer| {
            for i in 0..4 {
                let color = if i == step % 4 {
                    Color::from_rgb(0.2, 0.5, 0.9)
                } else {
                    Color::from_rgb(0.85, 0.88, 0.92)
                };
                quad(
                    renderer,
                    Rectangle::new([130.0, 8.0 + i as f32 * 25.0].into(), Size::new(62.0, 24.0)),
                    0.0,
                    color,
                );
            }
        },
    );
    if step >= 2 {
        renderer.with_layer(
            Rectangle::new([20.0, 120.0].into(), Size::new(60.0, 30.0)),
            |renderer| quad(renderer, screen(), 0.0, Color::from_rgb(0.3, 0.7, 0.4)),
        );
    }
}

fn viewport(scale: f32) -> Viewport {
    Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), scale)
}

/// Draws `steps` frames into the kept texture and checks each against a whole frame; returns
/// where each was drawn again.
fn kept_frames_match(
    scene: impl Fn(&mut Renderer, usize),
    steps: impl IntoIterator<Item = usize>,
    scale: f32,
    background: Color,
) -> Vec<Option<Rectangle>> {
    let viewport = viewport(scale);
    let logical = Rectangle::with_size(viewport.logical_size());
    let mut kept = renderer();
    let mut whole = renderer();
    let mut regions = Vec::new();

    for step in steps {
        kept.reset(logical);
        scene(&mut kept, step);
        let pixels = kept.screenshot_kept(&viewport, background);
        regions.push(kept.drawn_region);

        whole.reset(logical);
        scene(&mut whole, step);
        let expected = whole.screenshot(&viewport, background);

        let apart = pixels
            .chunks(4)
            .zip(expected.chunks(4))
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(index, _)| (index as u32 % WIDTH, index as u32 / WIDTH))
            .collect::<Vec<_>>();
        assert!(
            apart.is_empty(),
            "step {step}: {} pixels differ, first at {:?} (drawn again: {:?})",
            apart.len(),
            apart.first(),
            kept.drawn_region,
        );
    }

    regions
}

fn partial(region: &Option<Rectangle>) -> bool {
    region.is_some_and(|region| region.area() < (WIDTH * HEIGHT) as f32)
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_frame_drawn_again_where_it_changed_matches_one_drawn_whole() {
    let regions = kept_frames_match(page, [0, 1, 2, 3, 4, 4, 5], 1.0, Color::WHITE);

    assert_eq!(regions[0], None, "the first frame is drawn whole");
    assert!(regions[1..].iter().all(partial), "{regions:?}");
    assert!(
        regions[5].is_some_and(|region| region.area() == 0.0),
        "an unchanged frame draws nothing: {regions:?}"
    );
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_frame_drawn_again_at_a_fractional_scale_matches_one_drawn_whole() {
    let regions = kept_frames_match(page, [0, 1, 2, 3], 1.25, Color::WHITE);

    assert!(regions[1..].iter().all(partial), "{regions:?}");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_frame_without_a_ground_is_drawn_whole() {
    let regions = kept_frames_match(
        |renderer, step| {
            quad(
                renderer,
                Rectangle::new(
                    [10.0 + step as f32 * 5.0, 10.0].into(),
                    Size::new(40.0, 40.0),
                ),
                8.0,
                Color::from_rgba(0.2, 0.4, 0.8, 0.7),
            );
        },
        [0, 1, 2],
        1.0,
        Color::TRANSPARENT,
    );

    assert_eq!(regions, vec![None; 3]);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_frame_on_an_opaque_background_is_drawn_again_in_part() {
    let regions = kept_frames_match(
        |renderer, step| {
            quad(
                renderer,
                Rectangle::new(
                    [10.0 + step as f32 * 5.0, 10.0].into(),
                    Size::new(40.0, 40.0),
                ),
                8.0,
                Color::from_rgba(0.2, 0.4, 0.8, 0.7),
            );
            text(
                renderer,
                &format!("{step}"),
                Point::new(300.0, 200.0),
                Alignment::Center,
            );
        },
        [0, 1, 2, 2, 3],
        1.0,
        Color::from_rgb(0.9, 0.95, 1.0),
    );

    assert_eq!(regions[0], None);
    assert!(regions[1..].iter().all(partial), "{regions:?}");
}
