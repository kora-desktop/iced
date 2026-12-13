//! A screenshot that redraws only what changed since the last one has the same pixels as
//! one drawn from nothing, whatever changed.
use crate::Renderer;
use crate::core::renderer::Quad;
use crate::core::text::{self, Alignment, LineHeight, Shaping, Wrapping};
use crate::core::{
    Border, Color, Font, Pixels, Point, Rectangle, Renderer as _, Shadow, Size, Vector, alignment,
    renderer::Headless as _, text::Renderer as _,
};

const WIDTH: u32 = 96;
const HEIGHT: u32 = 64;

/// A small, seeded random source, so a failure repeats.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn unit(&mut self) -> f32 {
        (self.below(1000) as f32) / 1000.0
    }

    fn color(&mut self) -> Color {
        Color::from_rgba(
            self.unit(),
            self.unit(),
            self.unit(),
            0.3 + 0.7 * self.unit(),
        )
    }

    fn rectangle(&mut self) -> Rectangle {
        // Fractional places and sizes, so damage lands between pixels too.
        let x = self.unit() * (WIDTH as f32 - 8.0) - 4.0;
        let y = self.unit() * (HEIGHT as f32 - 8.0) - 4.0;
        Rectangle::new(
            Point::new(x, y),
            Size::new(2.0 + self.unit() * 40.0, 2.0 + self.unit() * 30.0),
        )
    }
}

/// One thing on the screen.
#[derive(Debug, Clone)]
enum Item {
    Quad {
        bounds: Rectangle,
        color: Color,
        radius: f32,
        border: f32,
        shadow: f32,
    },
    Text {
        at: Point,
        color: Color,
        words: &'static str,
    },
    /// Its items clipped to `bounds`, moved by `by`, and faded to `opacity` when under one.
    Layer {
        bounds: Rectangle,
        by: Vector,
        opacity: f32,
        items: Vec<Item>,
    },
}

impl Item {
    fn random(dice: &mut Dice, depth: u32) -> Self {
        match dice.below(if depth < 2 { 5 } else { 3 }) {
            0 | 1 => Self::Quad {
                bounds: dice.rectangle(),
                color: dice.color(),
                radius: [0.0, 3.0, 9.5][dice.below(3) as usize],
                border: [0.0, 1.0, 2.5][dice.below(3) as usize],
                shadow: [0.0, 0.0, 4.0][dice.below(3) as usize],
            },
            2 => Self::Text {
                at: Point::new(dice.unit() * 60.0, dice.unit() * 50.0),
                color: dice.color(),
                words: ["Salt", "Grain 42", "Keepers of the tide"][dice.below(3) as usize],
            },
            _ => Self::Layer {
                bounds: dice.rectangle(),
                by: Vector::new(dice.unit() * 6.0 - 3.0, dice.unit() * 6.0 - 3.0),
                opacity: [1.0, 0.5][dice.below(2) as usize],
                items: (0..1 + dice.below(3))
                    .map(|_| Self::random(dice, depth + 1))
                    .collect(),
            },
        }
    }

    /// Changes one thing about it, as an animation or a script does from frame to frame.
    fn mutate(&mut self, dice: &mut Dice) {
        match self {
            Self::Quad {
                bounds,
                color,
                radius,
                ..
            } => match dice.below(3) {
                0 => *bounds = *bounds + Vector::new(dice.unit() * 4.0 - 2.0, dice.unit() * 3.0),
                1 => *color = dice.color(),
                _ => *radius = dice.unit() * 10.0,
            },
            Self::Text { at, color, .. } => {
                if dice.below(2) == 0 {
                    *at += Vector::new(dice.unit() * 5.0 - 2.5, 1.0);
                } else {
                    *color = dice.color();
                }
            }
            Self::Layer {
                by, opacity, items, ..
            } => match dice.below(3) {
                0 => *by += Vector::new(dice.unit() * 2.0 - 1.0, dice.unit() * 2.0 - 1.0),
                1 => *opacity = 0.2 + 0.8 * dice.unit(),
                _ => {
                    let at = dice.below(items.len() as u64) as usize;
                    items[at].mutate(dice);
                }
            },
        }
    }

    fn draw(&self, renderer: &mut Renderer) {
        match self {
            Self::Quad {
                bounds,
                color,
                radius,
                border,
                shadow,
            } => renderer.fill_quad(
                Quad {
                    bounds: *bounds,
                    border: Border {
                        color: Color::BLACK,
                        width: *border,
                        radius: (*radius).into(),
                        ..Border::default()
                    },
                    shadow: Shadow {
                        color: Color::from_rgba(0.0, 0.0, 0.0, 0.4),
                        offset: Vector::new(1.0, 2.0),
                        blur_radius: *shadow,
                        ..Shadow::default()
                    },
                    ..Quad::default()
                },
                *color,
            ),
            Self::Text { at, color, words } => renderer.fill_text(
                text::Text {
                    content: (*words).to_owned(),
                    bounds: Size::new(80.0, 30.0),
                    size: Pixels(11.0),
                    line_height: LineHeight::default(),
                    font: Font::DEFAULT,
                    align_x: Alignment::Default,
                    align_y: alignment::Vertical::Top,
                    shaping: Shaping::Advanced,
                    wrapping: Wrapping::Word,
                    ellipsis: text::Ellipsis::None,
                    hint_factor: None,
                    letter_spacing: None,
                },
                *at,
                *color,
                screen(),
            ),
            Self::Layer {
                bounds,
                by,
                opacity,
                items,
            } => {
                let inner = |renderer: &mut Renderer| {
                    renderer.with_translation(*by, |renderer| {
                        items.iter().for_each(|item| item.draw(renderer));
                    });
                };
                renderer.with_layer(*bounds, |renderer| {
                    if *opacity < 1.0 {
                        renderer.with_opacity(*bounds, *opacity, inner);
                    } else {
                        inner(renderer);
                    }
                });
            }
        }
    }
}

fn screen() -> Rectangle {
    Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32))
}

fn shot(renderer: &mut Renderer, scene: &[Item], scale: f32) -> Vec<u8> {
    renderer.reset(screen());
    scene.iter().for_each(|item| item.draw(renderer));
    let size = Size::new(
        (WIDTH as f32 * scale) as u32,
        (HEIGHT as f32 * scale) as u32,
    );
    renderer.screenshot(size, scale, Color::WHITE)
}

/// Draws many frames of random scenes, each a few random changes from the last, both
/// redrawing only the damage and from nothing, and compares every pixel.
fn damage_matches_a_full_redraw(scale: f32) {
    for seed in 1..=24_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut scene: Vec<Item> = (0..3 + dice.below(6))
            .map(|_| Item::random(&mut dice, 0))
            .collect();
        let mut damaged = Renderer::new(Font::DEFAULT, Pixels(16.0));
        for frame in 0..12 {
            let before = format!("{scene:#?}");
            for _ in 0..1 + dice.below(2) {
                match dice.below(8) {
                    0 => scene.push(Item::random(&mut dice, 0)),
                    1 if scene.len() > 1 => {
                        let at = dice.below(scene.len() as u64) as usize;
                        drop(scene.remove(at));
                    }
                    // Some frames change nothing.
                    2 => {}
                    _ => {
                        let at = dice.below(scene.len() as u64) as usize;
                        scene[at].mutate(&mut dice);
                    }
                }
            }
            let mut fresh = Renderer::new(Font::DEFAULT, Pixels(16.0));
            let expected = shot(&mut fresh, &scene, scale);
            let drawn = shot(&mut damaged, &scene, scale);
            let wrong = expected
                .chunks(4)
                .zip(drawn.chunks(4))
                .position(|(a, b)| a != b);
            if let Some(at) = wrong {
                let width = (WIDTH as f32 * scale) as usize;
                panic!(
                    "seed {seed}, frame {frame}: pixel ({}, {}) is {:?}, a full redraw {:?}\n\
                     before: {before}\nafter: {scene:#?}",
                    at % width,
                    at / width,
                    &drawn[at * 4..at * 4 + 4],
                    &expected[at * 4..at * 4 + 4],
                );
            }
        }
    }
}

#[test]
fn a_damaged_screenshot_matches_a_full_redraw() {
    damage_matches_a_full_redraw(1.0);
}

#[test]
fn a_damaged_screenshot_matches_a_full_redraw_at_twice_the_scale() {
    damage_matches_a_full_redraw(2.0);
}

/// How a piece of text reaches the renderer.
#[derive(Debug, Clone, Copy)]
enum Given {
    /// Already laid out, as a text widget gives it.
    Paragraph,
    /// Laid out by the renderer, in these bounds.
    Text(Size),
    /// On a canvas this wide at most, drawn anew each frame or kept, as a chart's labels are.
    #[cfg(feature = "geometry")]
    Canvas { max_width: f32, kept: bool },
}

const BOX: Rectangle = Rectangle {
    x: 10.0,
    y: 12.0,
    width: 76.0,
    height: 40.0,
};

fn draw_label(
    renderer: &mut Renderer,
    content: &str,
    align_x: Alignment,
    align_y: alignment::Vertical,
    given: Given,
) -> Vec<u8> {
    use crate::core::text::Paragraph as _;

    let text = text::Text {
        content,
        bounds: BOX.size(),
        size: Pixels(18.0),
        line_height: LineHeight::default(),
        font: Font::DEFAULT,
        align_x,
        align_y,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::Word,
        ellipsis: text::Ellipsis::None,
        hint_factor: None,
        letter_spacing: None,
    };
    let paragraph = crate::graphics::text::Paragraph::with_text(text);
    let anchor = BOX.anchor(Size::ZERO, align_x, align_y);

    renderer.reset(screen());
    match given {
        Given::Paragraph => {
            let corner = BOX.anchor(paragraph.min_bounds(), align_x, align_y);
            renderer.fill_paragraph(&paragraph, corner, Color::BLACK, screen());
        }
        Given::Text(bounds) => {
            let text = text::Text {
                bounds,
                ..text.with_content(content.to_owned())
            };
            renderer.fill_text(text, anchor, Color::BLACK, screen());
        }
        #[cfg(feature = "geometry")]
        Given::Canvas { max_width, kept } => {
            use crate::graphics::cache::{Cached as _, Group};
            use crate::graphics::geometry::frame::Backend as _;
            use crate::graphics::geometry::{self, Renderer as _};

            let mut frame = renderer.new_frame(screen());
            frame.fill_text(geometry::Text {
                content: content.to_owned(),
                position: anchor,
                max_width,
                size: Pixels(18.0),
                align_x,
                align_y,
                ..geometry::Text::default()
            });
            let mut geometry = frame.into_geometry();
            if kept {
                geometry = crate::Geometry::load(&geometry.cache(Group::unique(), None));
            }
            renderer.draw_geometry(geometry);
        }
    }
    renderer.screenshot(Size::new(WIDTH, HEIGHT), 1.0, Color::WHITE)
}

/// Text hangs off its anchor and a paragraph starts at its top left corner, however either is
/// aligned: a label that changes leaves nothing of the last one behind.
#[test]
fn aligned_text_that_changes_matches_a_full_redraw() {
    let given = [
        Given::Paragraph,
        Given::Text(BOX.size()),
        Given::Text(Size::INFINITE),
        #[cfg(feature = "geometry")]
        Given::Canvas {
            max_width: f32::INFINITY,
            kept: false,
        },
        #[cfg(feature = "geometry")]
        Given::Canvas {
            max_width: BOX.width,
            kept: true,
        },
    ];
    let mut wrong = Vec::new();

    for given in given {
        for align_x in [Alignment::Left, Alignment::Center, Alignment::Right] {
            for align_y in [
                alignment::Vertical::Top,
                alignment::Vertical::Center,
                alignment::Vertical::Bottom,
            ] {
                let mut damaged = Renderer::new(Font::DEFAULT, Pixels(16.0));
                for content in ["$2.75", "$2.83", "$41.06", "$1"] {
                    let mut fresh = Renderer::new(Font::DEFAULT, Pixels(16.0));
                    let expected = draw_label(&mut fresh, content, align_x, align_y, given);
                    let drawn = draw_label(&mut damaged, content, align_x, align_y, given);
                    let apart = expected
                        .chunks(4)
                        .zip(drawn.chunks(4))
                        .filter(|(a, b)| a != b)
                        .count();
                    if apart > 0 {
                        wrong.push(format!(
                            "{given:?} {align_x:?} {align_y:?} {content}: {apart} pixels"
                        ));
                    }
                }
            }
        }
    }

    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_new_size_or_background_draws_everything() {
    let scene = [Item::Quad {
        bounds: Rectangle::new(Point::new(4.0, 4.0), Size::new(20.0, 20.0)),
        color: Color::BLACK,
        radius: 0.0,
        border: 0.0,
        shadow: 0.0,
    }];
    let mut renderer = Renderer::new(Font::DEFAULT, Pixels(16.0));
    drop(shot(&mut renderer, &scene, 1.0));
    renderer.reset(screen());
    scene.iter().for_each(|item| item.draw(&mut renderer));
    let red = renderer.screenshot(
        Size::new(WIDTH, HEIGHT),
        1.0,
        Color::from_rgb(1.0, 0.0, 0.0),
    );
    assert_eq!(
        &red[..4],
        &[255, 0, 0, 255],
        "the new background is drawn everywhere"
    );
}
