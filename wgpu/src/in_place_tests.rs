//! Rounded boxes that clip are drawn in place, without a picture of their own, when that looks
//! the same. These draw each page both ways and compare. They draw on a GPU, so they are
//! ignored by default; run them with `cargo test -p iced_wgpu --features css,image -- --ignored
//! in_place_tests`.
use crate::Renderer;
use crate::core::image::{self, Renderer as _};
use crate::core::renderer::{Group, Headless, Quad};
use crate::core::text::{Alignment, Ellipsis, LineHeight, Renderer as _, Shaping, Text, Wrapping};
use crate::core::{
    Background, Border, Color, Font, Pixels, Point, Radians, Rectangle, Renderer as _, Size,
    Vector, alignment, gradient,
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
    /// A gradient band clear of its corners, on whole pixels.
    Shaded,
    /// The same band, with edges between two pixels.
    ShadedSoft,
    /// The same band, across the top, where the corners cut it.
    ShadedTop,
}

impl Card {
    /// The levels a pixel may differ by in place. Where a corner cuts something, the group's
    /// mask and its own rounded clip round the edge pixels apart: by up to two levels for text,
    /// and by one for a photo on some devices (AMD; none on lavapipe).
    fn levels(self) -> u8 {
        match self {
            Card::Tight => 2,
            Card::Padded => 1,
            Card::Crowded | Card::Shaded | Card::ShadedSoft | Card::ShadedTop => 0,
        }
    }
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
            Card::Shaded | Card::ShadedSoft | Card::ShadedTop => {
                let down = if matches!(card, Card::ShadedTop) {
                    0.0
                } else {
                    8.0
                };
                renderer.fill_quad(
                    Quad {
                        bounds: strip + Vector::new(0.0, down),
                        snap: !matches!(card, Card::ShadedSoft),
                        ..Quad::default()
                    },
                    Background::Gradient(
                        gradient::Linear::new(Radians(0.3))
                            .add_stop(0.0, Color::from_rgb8(40, 120, 220))
                            .add_stop(1.0, Color::from_rgb8(230, 90, 60))
                            .into(),
                    ),
                );
                // A group of one quad is not put on a picture (see `direct`).
                renderer.fill_quad(
                    Quad {
                        bounds: Rectangle::new(at + Vector::new(12.0, 24.0), Size::new(30.0, 4.0)),
                        snap: true,
                        ..Quad::default()
                    },
                    Color::BLACK,
                );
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
        let photos = matches!(card, Card::Padded | Card::Crowded);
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
                    (most > card.levels()).then_some((at % width, at / width, most))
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

/// A gradient dithers as it would on the group's picture.
#[test]
#[ignore = "draws on a GPU"]
fn a_gradient_drawn_in_place_looks_the_same() {
    assert!(same_both_ways(Card::Shaded).iter().all(|left| *left == 0));
}

/// A gradient that covers some pixels in part stays on its picture.
#[test]
#[ignore = "draws on a GPU"]
fn a_gradient_with_soft_edges_keeps_its_group() {
    assert!(same_both_ways(Card::ShadedSoft).contains(&6));
    assert!(
        same_both_ways(Card::ShadedTop)
            .iter()
            .all(|left| *left == 6)
    );
}

#[test]
#[ignore = "draws on a GPU"]
fn two_things_in_a_corner_keep_their_group() {
    assert!(same_both_ways(Card::Crowded).iter().all(|left| *left == 6));
}

/// How the boxes of [`boxes`] are clipped.
#[derive(Clone, Copy, Debug)]
enum Clip {
    Not,
    Rounded,
    RoundedGroup,
    /// A group with square corners, which draws directly.
    Group,
}

/// Forty boxes a fortieth of a pixel apart, and two whose bottom edges are just under a half
/// pixel at 1.1x and 1.9x.
fn boxes() -> impl Iterator<Item = Rectangle> {
    (0..40)
        .map(|i| {
            let (column, row, part) = ((i % 8) as f32, (i / 8) as f32, i as f32 / 40.0);
            Rectangle::new(
                Point::new(4.0 + column * 20.0 + part, 4.0 + row * 20.0 + part),
                Size::new(10.3, 9.7),
            )
        })
        .chain([10.15, 15.75].into_iter().enumerate().map(|(i, y)| {
            Rectangle::new(
                Point::new(166.0 + i as f32 * 18.0, y),
                Size::new(10.0, 40.3),
            )
        }))
}

/// The page of [`boxes`] at `scale`, each a photo or a quad of one colour.
fn draw_boxes(scale: f32, clip: Clip, photos: bool, keep_groups: bool) -> Vec<u8> {
    const INK: [u8; 4] = [255, 0, 255, 255];

    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    renderer.keep_groups = keep_groups;
    renderer.hint(scale);
    let photo = image::Handle::from_rgba(8, 8, INK.repeat(64));
    let page = Size::new(204.0, 106.0);
    let size = Size::new(
        (page.width * scale).round() as u32,
        (page.height * scale).round() as u32,
    );

    for _ in 0..50 {
        renderer.reset(Rectangle::with_size(page));
        renderer.fill_quad(
            Quad {
                bounds: Rectangle::with_size(page),
                ..Quad::default()
            },
            Color::WHITE,
        );
        for bounds in boxes() {
            let around = bounds.expand(3.0);
            if matches!(clip, Clip::Rounded | Clip::RoundedGroup) {
                renderer.start_layer_rounded(around, 2.0.into());
            }
            if matches!(clip, Clip::RoundedGroup | Clip::Group) {
                renderer.start_group(
                    around,
                    &Group {
                        isolated: true,
                        ..Group::default()
                    },
                );
            }
            if photos {
                renderer.draw_image(image::Image::new(photo.clone()), bounds, around);
            } else {
                renderer.fill_quad(
                    Quad {
                        bounds,
                        snap: true,
                        ..Quad::default()
                    },
                    Color::from_rgb8(INK[0], INK[1], INK[2]),
                );
            }
            if matches!(clip, Clip::RoundedGroup | Clip::Group) {
                renderer.end_group();
            }
            if matches!(clip, Clip::Rounded | Clip::RoundedGroup) {
                renderer.end_layer();
            }
        }
        let pixels = renderer.screenshot(&Viewport::with_physical_size(size, scale), Color::WHITE);
        let shown = boxes().all(|bounds| {
            let at = (bounds * scale).center();
            let at = (at.y as usize * size.width as usize + at.x as usize) * 4;
            pixels[at..at + 4] == INK
        });
        if shown {
            return pixels;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("a box is missing at {scale}x");
}

#[test]
#[ignore = "draws on a GPU"]
fn a_photo_and_a_quad_of_the_same_bounds_share_their_edges() {
    let mut wrong = Vec::new();
    for scale in scales() {
        for (clip, keep_groups) in [
            (Clip::Not, false),
            (Clip::Rounded, false),
            (Clip::RoundedGroup, false),
            (Clip::RoundedGroup, true),
            (Clip::Group, false),
            (Clip::Group, true),
        ] {
            let quads = draw_boxes(scale, clip, false, keep_groups);
            let photos = draw_boxes(scale, clip, true, keep_groups);
            let width = (204.0 * scale).round() as usize;
            let differ: Vec<_> = quads
                .chunks(4)
                .zip(photos.chunks(4))
                .enumerate()
                .filter(|(_, (a, b))| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 2))
                .map(|(at, (a, b))| (at % width, at / width, a[1], b[1]))
                .collect();
            if let Some(first) = differ.first() {
                wrong.push(format!(
                    "{scale}x {clip:?}, groups kept {keep_groups}: {} pixels differ, first (x, y, quad, photo) {first:?}, last {:?}",
                    differ.len(),
                    differ.last()
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
