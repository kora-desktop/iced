//! Rounded boxes that clip are drawn in place, without a picture of their own, when that looks
//! the same. These draw each page both ways and compare. They draw on a GPU, so they are
//! ignored by default; run them with `cargo test -p iced_wgpu --features css,image -- --ignored
//! in_place_tests`.
use crate::Renderer;
use crate::core::image::{self, Renderer as _};
use crate::core::renderer::{Group, Headless, Quad};
use crate::core::text::{Alignment, Ellipsis, LineHeight, Renderer as _, Shaping, Text, Wrapping};
use crate::core::{Border, Color, Font, Pixels, Point, Rectangle, Renderer as _, Size, alignment};
use crate::graphics::Viewport;

const SIZE: Size = Size::new(200.0, 90.0);

/// What a card holds.
#[derive(Clone, Copy)]
enum Card {
    /// A photo across its top and a title clear of its corners.
    Padded,
    /// Text down to its bottom corners.
    Tight,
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

/// Draws a row of three cards at `y`, each a rounded box whose group only clips.
fn cards(renderer: &mut Renderer, card: Card, y: f32, photo: &image::Handle, grouped: bool) {
    for column in 0..3 {
        let at = Point::new(4.2 + column as f32 * 64.6, y);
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
            Color::from_rgb8(232, 232, 238),
        );
        let inner = outer.shrink(1.0);
        renderer.start_layer_rounded(inner, 7.0.into());
        if grouped {
            renderer.start_group(
                inner,
                &Group {
                    isolated: true,
                    ..Group::default()
                },
            );
        }
        match card {
            Card::Padded => {
                renderer.draw_image(
                    image::Image::new(photo.clone()),
                    Rectangle::new(inner.position(), Size::new(inner.width, 12.0)),
                    inner,
                );
                text(
                    renderer,
                    "Card",
                    Point::new(at.x + 10.0, at.y + 15.0),
                    inner,
                );
            }
            Card::Tight => {
                // A strip of colour across its top, cut by both top corners.
                renderer.fill_quad(
                    Quad {
                        bounds: Rectangle::new(inner.position(), Size::new(inner.width, 10.0)),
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
        }
        if grouped {
            renderer.end_group();
        }
        renderer.end_layer();
    }
}

/// The page drawn at `scale`, with its groups in place or not, and how many pictures it left.
fn draw(card: Card, scale: f32, keep_groups: bool, grouped: bool) -> (Vec<u8>, usize) {
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    renderer.keep_groups = keep_groups;
    renderer.hint(scale);
    let photo = photo();
    let size = Size::new((SIZE.width * scale) as u32, (SIZE.height * scale) as u32);

    let mut shown = (Vec::new(), 0);
    // An image shows once it is uploaded, a frame or more later.
    for _ in 0..50 {
        renderer.reset(Rectangle::with_size(SIZE));
        renderer.fill_quad(
            Quad {
                bounds: Rectangle::with_size(SIZE),
                ..Quad::default()
            },
            Color::WHITE,
        );
        cards(&mut renderer, card, 3.0, &photo, grouped);
        cards(&mut renderer, card, 47.7, &photo, grouped);
        let pictures = renderer.groups.pictures().len();
        let pixels = renderer.screenshot(&Viewport::with_physical_size(size, scale), Color::WHITE);
        let at = ((4.0 * scale) as usize * size.width as usize + (30.0 * scale) as usize) * 4;
        let uploaded = !matches!(card, Card::Padded) || pixels[at..at + 3] != [232, 232, 238];
        shown = (pixels, pictures);
        if uploaded {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    shown
}

/// Draws `card` both ways at each scale; returns the pictures left in place.
fn same_both_ways(card: Card) -> Vec<usize> {
    [1.0, 1.25, 1.5, 2.0]
        .into_iter()
        .map(|scale| {
            let (kept, all) = draw(card, scale, true, true);
            let (placed, left) = draw(card, scale, false, true);
            assert_eq!(all, 6, "every card is a group when they are kept");
            let width = (SIZE.width * scale) as usize;
            let (at, most) = kept
                .iter()
                .zip(&placed)
                .map(|(a, b)| a.abs_diff(*b))
                .enumerate()
                .max_by_key(|(_, most)| *most)
                .unwrap_or_default();
            let (x, y) = (at / 4 % width, at / 4 / width);
            let differ: Vec<(usize, usize)> = kept
                .chunks(4)
                .zip(placed.chunks(4))
                .enumerate()
                .filter(|(_, (a, b))| a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > 2))
                .map(|(at, _)| (at % width, at / width))
                .collect();
            assert!(
                most <= 2,
                "at {scale}x the pixel at {x}, {y} differs by {most}: {:?} as a group, {:?} in \
                 place; {} pixels differ, first {:?}",
                &kept[at / 4 * 4..at / 4 * 4 + 4],
                &placed[at / 4 * 4..at / 4 * 4 + 4],
                differ.len(),
                &differ[..differ.len().min(12)],
            );
            left
        })
        .collect()
}

#[test]
#[ignore = "draws on a GPU"]
fn padded_cards_are_drawn_in_place_and_look_the_same() {
    assert_eq!(same_both_ways(Card::Padded), [0; 4]);
}

#[test]
#[ignore = "draws on a GPU"]
fn text_a_corner_cuts_keeps_its_group() {
    assert_eq!(same_both_ways(Card::Tight), [6; 4]);
}
