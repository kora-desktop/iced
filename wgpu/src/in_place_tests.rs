//! Rounded boxes that clip are drawn in place, without a picture of their own, when that looks
//! the same. These draw each page both ways and compare. They draw on a GPU, so they are
//! ignored by default; run them with `cargo test -p iced_wgpu --features css,image -- --ignored
//! in_place_tests`.
use crate::Renderer;
use crate::core::image::{self, Renderer as _};
use crate::core::renderer::{Group, Headless, Quad};
use crate::core::text::{Alignment, Ellipsis, LineHeight, Renderer as _, Shaping, Text, Wrapping};
use crate::core::{
    Border, Color, Font, Pixels, Point, Rectangle, Renderer as _, Size, Vector, alignment,
};
use crate::graphics::Viewport;

const SIZE: Size = Size::new(200.0, 90.0);
const CARD: Color = Color::from_rgb8(232, 232, 238);

/// What a card holds.
#[derive(Clone, Copy)]
enum Card {
    /// A photo across its top and a title clear of its corners.
    Padded,
    /// A strip across its top, and text down to its bottom corners.
    Tight,
    /// A photo across its top, and text over it in its top left corner.
    Crowded,
}

fn text(renderer: &mut Renderer, content: &str, at: Point, clip: Rectangle) {
    renderer.fill_text(
        Text {
            content: content.to_owned(),
            bounds: Size::new(200.0, 40.0),
            size: Pixels(11.0),
            line_height: LineHeight::default(),
            font: Font::DEFAULT,
            align_x: Alignment::Left,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
            wrapping: Wrapping::None,
            ellipsis: Ellipsis::None,
            hint_factor: None,
            letter_spacing: None,
        },
        at,
        Color::BLACK,
        clip,
    );
}

fn photo() -> image::Handle {
    let pixels = (0..32 * 8u32)
        .flat_map(|i| [(i % 32 * 8) as u8, 90, (i / 32 * 30) as u8, 255])
        .collect::<Vec<u8>>();
    image::Handle::from_rgba(32, 8, pixels)
}

/// The corners of the three cards of a row at `y`, moved by `by`.
fn row(y: f32, by: Vector) -> impl Iterator<Item = Point> {
    (0..3).map(move |column| Point::new(4.2 + column as f32 * 64.6, y) + by)
}

/// Draws a row of three cards, each a rounded box whose group only clips.
fn cards(
    renderer: &mut Renderer,
    card: Card,
    corners: impl Iterator<Item = Point>,
    photo: &image::Handle,
) {
    for at in corners {
        let outer = Rectangle::new(at, Size::new(60.0, 36.4));
        renderer.fill_quad(
            Quad {
                bounds: outer,
                border: Border {
                    color: Color::from_rgb8(120, 120, 130),
                    width: 1.0,
                    radius: 8.0.into(),
                    ..Border::default()
                },
                ..Quad::default()
            },
            CARD,
        );
        let inner = outer.shrink(1.0);
        renderer.start_layer_rounded(inner, 7.0.into());
        renderer.start_group(
            inner,
            &Group {
                isolated: true,
                ..Group::default()
            },
        );
        let strip = Rectangle::new(inner.position(), Size::new(inner.width, 12.0));
        match card {
            Card::Padded => {
                renderer.draw_image(image::Image::new(photo.clone()), strip, inner);
                text(
                    renderer,
                    "Card",
                    Point::new(at.x + 10.0, at.y + 15.0),
                    inner,
                );
            }
            Card::Tight => {
                renderer.fill_quad(
                    Quad {
                        bounds: strip,
                        ..Quad::default()
                    },
                    Color::from_rgb8(40, 120, 220),
                );
                text(
                    renderer,
                    "Words to the end",
                    Point::new(at.x + 2.0, at.y + 24.0),
                    inner,
                );
            }
            Card::Crowded => {
                renderer.draw_image(image::Image::new(photo.clone()), strip, inner);
                text(renderer, "Over", Point::new(at.x, at.y), inner);
            }
        }
        renderer.end_group();
        renderer.end_layer();
    }
}

/// The page drawn at `scale` with its cards moved by `by`, with its groups in place or not,
/// and how many pictures it left.
fn draw(card: Card, scale: f32, by: Vector, keep_groups: bool) -> (Vec<u8>, usize) {
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    renderer.keep_groups = keep_groups;
    renderer.hint(scale);
    let photo = photo();
    let size = Size::new(
        (SIZE.width * scale).round() as u32,
        (SIZE.height * scale).round() as u32,
    );
    let corners = || row(3.0, by).chain(row(47.7, by));

    let mut shown = (Vec::new(), 0);
    // An image shows once it is uploaded at its size, a frame or more later.
    for _ in 0..50 {
        renderer.reset(Rectangle::with_size(SIZE));
        renderer.fill_quad(
            Quad {
                bounds: Rectangle::with_size(SIZE),
                ..Quad::default()
            },
            Color::WHITE,
        );
        cards(&mut renderer, card, corners(), &photo);
        let pictures = renderer.groups.pictures().len();
        let pixels = renderer.screenshot(&Viewport::with_physical_size(size, scale), Color::WHITE);
        let photos = !matches!(card, Card::Tight);
        let uploaded = corners().all(|at| {
            let (x, y) = ((at.x + 40.0) * scale, (at.y + 8.0) * scale);
            let at = (y as usize * size.width as usize + x as usize) * 4;
            !photos || pixels[at..at + 3] != [232, 232, 238]
        });
        shown = (pixels, pictures);
        if uploaded {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    shown
}

/// Every scale from 1 to 2 in twentieths.
fn scales() -> impl Iterator<Item = f32> {
    (20..=40).map(|twentieths| twentieths as f32 / 20.0)
}

/// Where the cards are moved to: on whole pixels, and between them.
const MOVES: [Vector; 4] = [
    Vector::new(0.0, 0.0),
    Vector::new(0.25, 0.1),
    Vector::new(0.5, 0.5),
    Vector::new(0.8, 0.35),
];

/// Draws `card` both ways at each scale and move; returns the pictures left in place.
fn same_both_ways(card: Card) -> Vec<usize> {
    let mut left = Vec::new();
    let mut wrong = Vec::new();
    for scale in scales() {
        for by in MOVES {
            let (kept, all) = draw(card, scale, by, true);
            let (placed, pictures) = draw(card, scale, by, false);
            assert_eq!(all, 6, "every card is a group when they are kept");
            let width = (SIZE.width * scale).round() as usize;
            let differ: Vec<(usize, usize, u8)> = kept
                .chunks(4)
                .zip(placed.chunks(4))
                .enumerate()
                .filter_map(|(at, (a, b))| {
                    let most = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max()?;
                    (most > 2).then_some((at % width, at / width, most))
                })
                .collect();
            if !differ.is_empty() {
                wrong.push(format!(
                    "{scale}x moved {by:?}: {} pixels differ, first {:?}",
                    differ.len(),
                    &differ[..differ.len().min(6)]
                ));
            }
            left.push(pictures);
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    left
}

#[test]
#[ignore = "draws on a GPU"]
fn padded_cards_are_drawn_in_place_and_look_the_same() {
    assert!(same_both_ways(Card::Padded).iter().all(|left| *left == 0));
}

#[test]
#[ignore = "draws on a GPU"]
fn text_a_corner_cuts_is_cut_in_place_and_looks_the_same() {
    assert!(same_both_ways(Card::Tight).iter().all(|left| *left == 0));
}

#[test]
#[ignore = "draws on a GPU"]
fn two_things_in_a_corner_keep_their_group() {
    assert!(same_both_ways(Card::Crowded).iter().all(|left| *left == 6));
}
