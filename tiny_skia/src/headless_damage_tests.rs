//! A screenshot that redraws only what changed since the last one has the same pixels as
//! one drawn from nothing, whatever changed.
use crate::Renderer;
use crate::core::renderer::Quad;
use crate::core::text::{self, Alignment, LineHeight, Shaping, Wrapping};
use crate::core::{
    Background, Border, Color, Font, Pixels, Point, Rectangle, Renderer as _, Shadow, Size, Vector,
    alignment, renderer::Headless as _, text::Renderer as _,
};

const WIDTH: u32 = 96;
const HEIGHT: u32 = 64;

/// How many random boxes are compared.
const RANDOM_FRAMES: usize = 2000;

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

/// A page that moves and ends a part of a pixel past the frame, which cuts it. At these scales
/// the sum of where the damage starts and its width can round to more than the frame's width.
#[test]
fn a_page_cut_by_the_edge_of_the_frame_matches_a_full_redraw() {
    let mut wrong = Vec::new();

    for scale in [1.25, 1.5, 1.75] {
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
        let mut damaged = Renderer::new(Font::DEFAULT, Pixels(16.0));

        for frame in 0..400 {
            let x = dice.unit() * 31.7;
            let page = rectangle(x, 10.3, WIDTH as f32 + 0.4 - x, 30.0);
            let draw = |renderer: &mut Renderer| {
                renderer.reset(screen());
                renderer.with_layer(page, |renderer| {
                    renderer.fill_quad(
                        Quad {
                            bounds: page,
                            snap: false,
                            ..Quad::default()
                        },
                        Color::BLACK,
                    );
                });
                let size = screen().size() * scale;
                renderer.screenshot(
                    Size::new(size.width as u32, size.height as u32),
                    scale,
                    Color::WHITE,
                )
            };
            let expected = draw(&mut Renderer::new(Font::DEFAULT, Pixels(16.0)));
            if draw(&mut damaged) != expected {
                wrong.push((scale, frame, x));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:?}", wrong.len());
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

/// A stroke reaches past its path, by half its width and further at corners and square ends: one
/// that changes leaves nothing of the last one behind.
#[cfg(feature = "geometry")]
#[test]
fn strokes_that_change_match_a_full_redraw() {
    use crate::core::{Degrees, Radians};
    use crate::graphics::geometry::frame::Backend as _;
    use crate::graphics::geometry::path::{Arc, Path};
    use crate::graphics::geometry::{LineCap, LineJoin, Renderer as _, Stroke};

    let ring = |step: usize| {
        Path::new(|path| {
            path.arc(Arc {
                center: Point::new(48.0, 32.0),
                radius: 18.0,
                start_angle: Radians::from(Degrees(0.0)),
                end_angle: Radians::from(Degrees(300.0 - 70.0 * step as f32)),
            });
        })
    };
    let corner = |step: usize| {
        Path::new(|path| {
            path.move_to(Point::new(30.0, 24.0));
            path.line_to(Point::new(56.0 - 5.0 * step as f32, 32.0));
            path.line_to(Point::new(30.0, 40.0));
        })
    };
    let line = |step: usize| {
        Path::line(
            Point::new(30.0, 20.0),
            Point::new(60.0 - 8.0 * step as f32, 44.0),
        )
    };
    let paths: [(&str, &dyn Fn(usize) -> Path); 3] =
        [("ring", &ring), ("corner", &corner), ("line", &line)];
    let mut wrong = Vec::new();

    for (name, path) in paths {
        for line_join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
            for line_cap in [LineCap::Butt, LineCap::Square, LineCap::Round] {
                let mut damaged = Renderer::new(Font::DEFAULT, Pixels(16.0));
                for step in 0..4 {
                    let draw = |renderer: &mut Renderer| {
                        renderer.reset(screen());
                        let mut frame = renderer.new_frame(screen());
                        frame.stroke(
                            &path(step),
                            Stroke {
                                width: 10.0,
                                line_join,
                                line_cap,
                                ..Stroke::default()
                            },
                        );
                        renderer.draw_geometry(frame.into_geometry());
                        renderer.screenshot(Size::new(WIDTH, HEIGHT), 1.0, Color::WHITE)
                    };
                    let expected = draw(&mut Renderer::new(Font::DEFAULT, Pixels(16.0)));
                    let drawn = draw(&mut damaged);
                    let apart = expected
                        .iter()
                        .zip(&drawn)
                        .map(|(a, b)| a.abs_diff(*b))
                        .max()
                        .unwrap_or_default();
                    if apart > 0 {
                        wrong.push(format!(
                            "{name} {line_join:?} {line_cap:?} step {step}: {apart} levels"
                        ));
                    }
                }
            }
        }
    }

    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Draws `steps` frames into one renderer, each with `draw`, and reports those that differ from
/// the same frame drawn whole.
#[cfg(feature = "geometry")]
fn frames_apart(
    scale: f32,
    steps: usize,
    draw: &dyn Fn(&mut crate::graphics::geometry::Frame<Renderer>, usize),
) -> Vec<(usize, u8)> {
    use crate::graphics::geometry::Renderer as _;

    let size = Size::new(
        (WIDTH as f32 * scale) as u32,
        (HEIGHT as f32 * scale) as u32,
    );
    let shoot = |renderer: &mut Renderer, step: usize| {
        renderer.reset(screen());
        let mut frame = crate::graphics::geometry::Frame::new(renderer, screen().size());
        draw(&mut frame, step);
        renderer.draw_geometry(frame.into_geometry());
        renderer.screenshot(size, scale, Color::WHITE)
    };
    let mut damaged = Renderer::new(Font::DEFAULT, Pixels(16.0));

    (0..steps)
        .filter_map(|step| {
            let expected = shoot(&mut Renderer::new(Font::DEFAULT, Pixels(16.0)), step);
            let drawn = shoot(&mut damaged, step);
            let apart = expected
                .iter()
                .zip(&drawn)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or_default();
            (apart > 0).then_some((step, apart))
        })
        .collect()
}

/// A line no wider than a pixel is drawn as a hairline, which inks a pixel to each side.
#[cfg(feature = "geometry")]
#[test]
fn hairlines_that_change_match_a_full_redraw() {
    use crate::graphics::geometry::{LineCap, Path, Stroke};

    let mut wrong = Vec::new();
    for scale in [1.0, 1.25, 2.0] {
        for zoom in [1.0_f32, 0.4] {
            for width in [0.0, 0.2, 0.5, 1.0, 1.5] {
                for line_cap in [LineCap::Butt, LineCap::Square, LineCap::Round] {
                    for (name, along) in [
                        ("level", Vector::new(26.0, 0.0)),
                        ("upright", Vector::new(0.0, 31.0)),
                        ("slanted", Vector::new(26.0, 9.3)),
                        ("steep", Vector::new(7.0, 31.0)),
                    ] {
                        let apart = frames_apart(scale, 12, &|frame, step| {
                            frame.scale(zoom);
                            let step = step as f32;
                            let start = Point::new(22.0 + 0.37 * step, 12.0 + 1.13 * step);
                            frame.stroke(
                                &Path::line(start, start + along),
                                Stroke {
                                    width,
                                    line_cap,
                                    ..Stroke::default()
                                },
                            );
                        });
                        if !apart.is_empty() {
                            wrong.push(format!(
                                "{name} {width} wide {line_cap:?} at {scale} x {zoom}: {apart:?}"
                            ));
                        }
                    }
                }
            }
        }
    }

    assert!(wrong.is_empty(), "{} of 360: {wrong:#?}", wrong.len());
}

/// A fill thinner than a pixel still inks the pixel it is in.
#[cfg(feature = "geometry")]
#[test]
fn thin_fills_that_change_match_a_full_redraw() {
    let apart = frames_apart(1.0, 12, &|frame, step| {
        let step = step as f32;
        for size in [Size::new(30.0, 0.4), Size::new(0.4, 12.0)] {
            let top_left = Point::new(20.0 + 1.3 * step, 14.0 + 2.1 * step);
            frame.fill_rectangle(top_left, size, Color::BLACK);
        }
    });

    assert!(apart.is_empty(), "{apart:?}");
}

/// Something that changes beside a stroke draws the part of the stroke it uncovers again, and no
/// more.
#[cfg(feature = "geometry")]
#[test]
fn a_stroke_beside_a_change_matches_a_full_redraw() {
    use crate::graphics::geometry::{Path, Stroke};

    let mut wrong = Vec::new();
    for width in [0.5, 1.0, 10.0] {
        for step_size in [1.0, 2.5] {
            let apart = frames_apart(1.0, 24, &|frame, step| {
                let corner = Path::new(|path| {
                    path.move_to(Point::new(26.0, 20.0));
                    path.line_to(Point::new(52.0, 30.0));
                    path.line_to(Point::new(26.0, 40.0));
                });
                frame.stroke(
                    &corner,
                    Stroke {
                        width,
                        ..Stroke::default()
                    },
                );
                frame.fill_rectangle(
                    Point::new(8.0 + step_size * step as f32, 12.0),
                    Size::new(12.0, 30.0),
                    Color::from_rgb(0.9, 0.3, 0.2),
                );
            });
            // A stroke cut by the redraw goes through the mask, which rounds it up to two levels off.
            if apart.iter().any(|(_, levels)| *levels > 2) {
                wrong.push(format!("{width} wide, {step_size} a step: {apart:?}"));
            }
        }
    }

    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A quad that the damage cuts is drawn again in the colours it had.
#[test]
fn a_rounded_quad_redrawn_in_part_matches_a_full_redraw() {
    let gray = Color::from_rgb8(0x2B, 0x2D, 0x31);
    let blue = Color::from_rgb8(0x67, 0x71, 0xF3);
    let fade = crate::core::gradient::Linear::new(0.7)
        .add_stop(0.0, blue)
        .add_stop(1.0, gray);
    let looks: [(Background, Color, f32); 6] = [
        (gray.into(), blue, 1.0),
        (gray.into(), Color::from_rgb8(0x58, 0x65, 0xF2), 1.0),
        (gray.into(), Color { a: 0.6, ..blue }, 1.0),
        (blue.into(), gray, 3.0),
        (Color { a: 0.5, ..blue }.into(), gray, 0.0),
        (fade.into(), blue, 1.5),
    ];
    // All of the width, as it ends on a fraction of a pixel, and cut by its layer.
    let fields = [
        (rectangle(0.0, 0.0, WIDTH as f32, 31.0), screen()),
        (rectangle(3.3, 2.0, 50.0, 27.0), screen()),
        (
            rectangle(3.0, 2.0, 50.0, 27.0),
            rectangle(5.0, 0.0, 30.0, 31.0),
        ),
    ];
    // Each damages a part of the field: from its corner, its left side or inside it.
    let carets = [
        rectangle(0.0, 0.0, 40.0, 20.0),
        rectangle(1.5, 1.5, 1.0, 20.0),
        rectangle(14.0, 12.0, 4.0, 5.0),
    ];
    let mut wrong = Vec::new();
    for (look, (background, border, width)) in looks.into_iter().enumerate() {
        for (place, (field, layer)) in fields.into_iter().enumerate() {
            for radius in [0.0, 2.0, 8.0] {
                let draw = |renderer: &mut Renderer, caret: Option<Rectangle>| {
                    renderer.reset(screen());
                    renderer.with_layer(layer, |renderer| {
                        renderer.fill_quad(
                            Quad {
                                bounds: field,
                                border: Border::default()
                                    .rounded(radius)
                                    .width(width)
                                    .color(border),
                                ..Quad::default()
                            },
                            background,
                        );
                    });
                    if let Some(bounds) = caret {
                        renderer.fill_quad(
                            Quad {
                                bounds,
                                ..Quad::default()
                            },
                            Color::WHITE,
                        );
                    }
                };
                for scale in [1.0, 1.25, 1.5, 2.0, 2.67] {
                    let size = Size::new(
                        (WIDTH as f32 * scale) as u32,
                        (HEIGHT as f32 * scale) as u32,
                    );
                    let mut fresh = Renderer::new(Font::DEFAULT, Pixels(16.0));
                    draw(&mut fresh, None);
                    let whole = fresh.screenshot(size, scale, gray);

                    for (index, caret) in carets.into_iter().enumerate() {
                        let mut damaged = Renderer::new(Font::DEFAULT, Pixels(16.0));
                        draw(&mut damaged, Some(caret));
                        let _ = damaged.screenshot(size, scale, gray);
                        draw(&mut damaged, None);
                        let part = damaged.screenshot(size, scale, gray);

                        let furthest = whole.iter().zip(&part).map(|(a, b)| a.abs_diff(*b)).max();
                        if furthest != Some(0) {
                            wrong.push(format!(
                                "look {look}, field {place}, radius {radius}, caret {index}, \
                                 scale {scale}: {furthest:?} at most"
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// The most any colour differs between `draw` drawn whole and the same with `damage` drawn
/// again over it.
fn levels_apart(scale: f32, damage: &[Rectangle], draw: impl FnOnce(&mut Renderer)) -> u8 {
    let size = Size::new(
        (WIDTH as f32 * scale) as u32,
        (HEIGHT as f32 * scale) as u32,
    );
    let viewport = crate::graphics::Viewport::with_physical_size(size, scale);
    let mut renderer = Renderer::new(Font::DEFAULT, Pixels(16.0));
    renderer.reset(screen());
    draw(&mut renderer);

    let mut mask = tiny_skia::Mask::new(size.width, size.height).expect("Create mask");
    let mut whole = tiny_skia::Pixmap::new(size.width, size.height).expect("Create pixmap");
    let mut draw = |pixmap: &mut tiny_skia::Pixmap, damage: &[Rectangle]| {
        renderer.draw(
            &mut pixmap.as_mut(),
            &mut mask,
            &viewport,
            damage,
            Color::from_rgb8(0x2B, 0x2D, 0x31),
        );
    };
    draw(&mut whole, &[Rectangle::with_size(viewport.logical_size())]);
    let mut part = whole.clone();
    draw(&mut part, damage);

    whole
        .data()
        .iter()
        .zip(part.data())
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or_default()
}

/// The sides of a box between two pixels fall where they did when all of it was drawn.
#[test]
fn a_box_between_pixels_redrawn_in_part_matches_a_full_redraw() {
    let blue = Color::from_rgb8(0x67, 0x71, 0xF3);
    let mut wrong = Vec::new();
    for scale in [1.25, 1.5, 1.75] {
        for width in [0.0, 1.0] {
            for (x, y) in (0..64).map(|at| (at % 8, at / 8)) {
                let bounds = rectangle(
                    3.0 + x as f32 * 0.75,
                    3.5 + y as f32 * 0.25,
                    59.5 + y as f32 * 0.5,
                    38.0 + x as f32 * 0.25,
                );
                // Across both sides, and from the top to the bottom.
                let damage = [
                    rectangle(0.0, 20.0, 90.0, 4.0),
                    rectangle(30.0, 0.0, 4.0, 60.0),
                ];
                let apart = levels_apart(scale, &damage, |renderer| {
                    renderer.fill_quad(
                        Quad {
                            bounds,
                            border: Border::default().rounded(8.0).width(width).color(blue),
                            snap: false,
                            ..Quad::default()
                        },
                        Color::WHITE,
                    );
                });
                if apart > 0 {
                    wrong.push(format!(
                        "{bounds:?}, border {width}, scale {scale}: {apart}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// Inside a bottom border taller than half the box, the fill is thinner than its corners.
#[test]
fn a_box_with_a_thick_side_redrawn_in_part_matches_a_full_redraw() {
    let mut wrong = Vec::new();
    for at in 0..160 {
        let bounds = rectangle(
            4.6,
            (30 + at % 40) as f32 / 10.0,
            60.0,
            (196 + at / 40) as f32 / 10.0,
        );
        for scale in [1.0, 1.25, 1.5, 1.75] {
            let apart = levels_apart(scale, &[rectangle(30.0, 0.0, 4.0, 60.0)], |renderer| {
                renderer.fill_quad(
                    Quad {
                        bounds,
                        border: Border {
                            sides: Some([1.0, 1.0, 20.0, 1.0]),
                            ..Border::default()
                                .rounded(4.0)
                                .color(Color::from_rgb8(0x67, 0x71, 0xF3))
                        },
                        snap: false,
                        ..Quad::default()
                    },
                    Color::WHITE,
                );
            });
            if apart > 0 {
                wrong.push(format!("{bounds:?}, scale {scale}: {apart}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// Boxes on halves, quarters and eighths of a pixel, where rounding goes either way, and
/// anywhere else, with any corners and borders, some in a layer that cuts them.
#[test]
fn random_boxes_redrawn_in_part_match_a_full_redraw() {
    let mut dice = Dice(0x1234_5678_9ABC_DEF1);
    let mut wrong = Vec::new();
    for frame in 0..RANDOM_FRAMES {
        let scale = [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.67][dice.below(7) as usize];
        let parts = [1.0, 2.0, 4.0, 8.0, 0.0][dice.below(5) as usize];
        let length = |dice: &mut Dice, from: f32, to: f32| {
            let length = from + dice.unit() * (to - from);
            if parts > 0.0 {
                (length * parts).round() / parts
            } else {
                length
            }
        };
        let boxes: Vec<_> = (0..2)
            .map(|_| {
                let bounds = rectangle(
                    length(&mut dice, -3.0, 30.0),
                    length(&mut dice, -3.0, 20.0),
                    length(&mut dice, 10.0, 85.0),
                    length(&mut dice, 8.0, 58.0),
                );
                let mut corner = || [0.0, 1.5, 4.0, 9.0, 30.0][dice.below(5) as usize];
                let radius = crate::core::border::Radius {
                    top_left: corner(),
                    top_right: corner(),
                    bottom_right: corner(),
                    bottom_left: corner(),
                };
                let mut width = || [0.0_f32, 1.0, 1.6, 3.0, 20.0][dice.below(5) as usize];
                let sides = [width(), width(), width(), width()];
                let border = Border {
                    radius,
                    width: sides[0].min(3.0),
                    sides: (dice.below(3) == 0).then_some(sides),
                    color: Color {
                        a: [1.0, 1.0, 0.5][dice.below(3) as usize],
                        ..Color::from_rgb8(0x67, 0x71, 0xF3)
                    },
                    ..Border::default()
                };
                let fill = Color {
                    r: dice.unit(),
                    g: dice.unit(),
                    b: dice.unit(),
                    a: [1.0, 1.0, 0.4][dice.below(3) as usize],
                };
                let layer = (dice.below(3) == 0).then(|| {
                    rectangle(
                        length(&mut dice, 0.0, 30.0),
                        length(&mut dice, 0.0, 20.0),
                        length(&mut dice, 20.0, 66.0),
                        length(&mut dice, 15.0, 44.0),
                    )
                });
                let quad = Quad {
                    bounds,
                    border,
                    snap: dice.below(3) == 0,
                    ..Quad::default()
                };
                (quad, fill, layer)
            })
            .collect();
        // A patch, and strips across the sides of the boxes.
        let damage = [
            rectangle(
                dice.unit() * 80.0,
                dice.unit() * 50.0,
                1.0 + dice.unit() * 15.0,
                1.0 + dice.unit() * 14.0,
            ),
            rectangle(0.0, dice.unit() * 50.0, WIDTH as f32, 3.0),
            rectangle(dice.unit() * 80.0, 0.0, 3.0, HEIGHT as f32),
        ];

        let apart = levels_apart(scale, &damage, |renderer| {
            for (quad, fill, layer) in &boxes {
                renderer.with_layer(layer.unwrap_or(screen()), |renderer| {
                    renderer.fill_quad(*quad, *fill);
                });
            }
        });
        if apart > 0 {
            wrong.push(format!(
                "frame {frame}, scale {scale}: {apart} levels, {boxes:#?}, {damage:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {}", wrong.len(), wrong[0]);
}

fn rectangle(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
    Rectangle::new(Point::new(x, y), Size::new(width, height))
}
