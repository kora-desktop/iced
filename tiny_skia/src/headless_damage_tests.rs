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
        // Fractional places and sizes, so damage lands between pixels too; some beside the
        // window, where only a shadow or a turned corner reaches into it.
        let x = self.unit() * (WIDTH as f32 + 24.0) - 20.0;
        let y = self.unit() * (HEIGHT as f32 + 24.0) - 20.0;
        Rectangle::new(
            Point::new(x, y),
            Size::new(2.0 + self.unit() * 40.0, 2.0 + self.unit() * 30.0),
        )
    }

    /// None, or one that reaches up to 30 past its box.
    fn shadow(&mut self) -> Shadow {
        if self.below(2) == 0 {
            return Shadow::default();
        }
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.2 + 0.8 * self.unit()),
            offset: Vector::new(self.unit() * 16.0 - 8.0, self.unit() * 16.0 - 8.0),
            blur_radius: [0.0, 4.0, 12.0][self.below(3) as usize],
            spread_radius: [0.0, 0.0, 4.0][self.below(3) as usize],
            inset: self.below(4) == 0,
        }
    }

    #[cfg(any(feature = "image", feature = "svg"))]
    fn turn(&mut self) -> f32 {
        [0.0, 0.4, 0.8, 1.6][self.below(4) as usize]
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
        shadow: Shadow,
    },
    /// A box as CSS draws it.
    #[cfg(feature = "css")]
    Panel {
        bounds: Rectangle,
        color: Color,
        border: f32,
    },
    /// Its letters reach past a line of under about 1.2 times their size.
    Text {
        at: Point,
        color: Color,
        words: &'static str,
        line: f32,
    },
    /// A picture turned on its centre and cut to a rounded card in its bounds.
    #[cfg(feature = "image")]
    Picture {
        bounds: Rectangle,
        turned: f32,
        radius: f32,
    },
    /// A vector picture turned on its centre.
    #[cfg(feature = "svg")]
    Drawing { bounds: Rectangle, turned: f32 },
    /// A bent line on a canvas, which cuts it, or a triangle when it has no width.
    #[cfg(feature = "geometry")]
    Stroke {
        canvas: Rectangle,
        points: [Point; 3],
        width: f32,
    },
    /// Its items clipped to `bounds`, moved by `by`, and faded to `opacity` when under one.
    Layer {
        bounds: Rectangle,
        radius: f32,
        by: Vector,
        opacity: f32,
        items: Vec<Item>,
    },
}

impl Item {
    fn random(dice: &mut Dice, depth: u32) -> Self {
        match dice.below(if depth < 2 { 9 } else { 6 }) {
            0 => Self::Text {
                at: Point::new(dice.unit() * 60.0, dice.unit() * 50.0),
                color: dice.color(),
                words: ["Salt", "Grain 42", "Keepers of the tide", "gypÂÅ"][dice.below(4) as usize],
                line: [1.3, 1.0, 0.6, 0.2][dice.below(4) as usize],
            },
            #[cfg(feature = "image")]
            1 => Self::Picture {
                bounds: dice.rectangle(),
                turned: dice.turn(),
                radius: dice.unit() * 10.0,
            },
            #[cfg(feature = "svg")]
            2 => Self::Drawing {
                bounds: dice.rectangle(),
                turned: dice.turn(),
            },
            #[cfg(feature = "geometry")]
            3 => {
                let canvas = dice.rectangle();
                Self::Stroke {
                    canvas,
                    points: std::array::from_fn(|_| {
                        Point::new(
                            dice.unit() * canvas.width * 1.4 - canvas.width * 0.2,
                            dice.unit() * canvas.height * 1.4 - canvas.height * 0.2,
                        )
                    }),
                    width: [0.0, 0.5, 2.0, 7.0][dice.below(4) as usize],
                }
            }
            #[cfg(feature = "css")]
            4 => Self::Panel {
                bounds: dice.rectangle(),
                color: dice.color(),
                border: [0.0, 1.0, 3.0][dice.below(3) as usize],
            },
            6.. => {
                let bounds = dice.rectangle();
                let by = Vector::new(dice.unit() * 6.0 - 3.0, dice.unit() * 6.0 - 3.0);
                #[cfg_attr(not(feature = "svg"), allow(unused_mut))]
                let mut items: Vec<_> = (0..1 + dice.below(3))
                    .map(|_| Self::random(dice, depth + 1))
                    .collect();
                #[cfg(feature = "svg")]
                if dice.below(3) == 0 {
                    // It fills the layer, whose edges are its own.
                    items.push(Self::Drawing {
                        bounds: bounds - by,
                        turned: dice.turn(),
                    });
                }
                Self::Layer {
                    bounds,
                    radius: [0.0, 0.0, 8.0][dice.below(3) as usize],
                    by,
                    opacity: [1.0, 0.5][dice.below(2) as usize],
                    items,
                }
            }
            _ => Self::Quad {
                bounds: dice.rectangle(),
                color: dice.color(),
                radius: [0.0, 3.0, 9.5][dice.below(3) as usize],
                border: [0.0, 1.0, 2.5][dice.below(3) as usize],
                shadow: dice.shadow(),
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
                shadow,
                ..
            } => match dice.below(4) {
                0 => *bounds = *bounds + Vector::new(dice.unit() * 4.0 - 2.0, dice.unit() * 3.0),
                1 => *color = dice.color(),
                2 => *shadow = dice.shadow(),
                _ => *radius = dice.unit() * 10.0,
            },
            #[cfg(feature = "css")]
            Self::Panel { bounds, color, .. } => {
                if dice.below(2) == 0 {
                    *bounds = *bounds + Vector::new(dice.unit() * 4.0 - 2.0, dice.unit() * 3.0);
                } else {
                    *color = dice.color();
                }
            }
            #[cfg(feature = "image")]
            Self::Picture {
                bounds,
                turned,
                radius,
            } => match dice.below(3) {
                0 => *bounds = *bounds + Vector::new(dice.unit() * 4.0 - 2.0, dice.unit() * 3.0),
                1 => *turned = dice.turn(),
                _ => *radius = dice.unit() * 10.0,
            },
            #[cfg(feature = "svg")]
            Self::Drawing { bounds, turned } => {
                if dice.below(2) == 0 {
                    *bounds = *bounds + Vector::new(dice.unit() * 4.0 - 2.0, dice.unit() * 3.0);
                } else {
                    *turned = dice.turn();
                }
            }
            #[cfg(feature = "geometry")]
            Self::Stroke { points, .. } => {
                let at = dice.below(3) as usize;
                points[at] += Vector::new(dice.unit() * 8.0 - 4.0, dice.unit() * 8.0 - 4.0);
            }
            Self::Text { at, color, .. } => {
                if dice.below(2) == 0 {
                    *at += Vector::new(dice.unit() * 5.0 - 2.5, 1.0);
                } else {
                    *color = dice.color();
                }
            }
            Self::Layer {
                radius,
                by,
                opacity,
                items,
                ..
            } => match dice.below(6) {
                0 => *by += Vector::new(dice.unit() * 2.0 - 1.0, dice.unit() * 2.0 - 1.0),
                1 => *opacity = 0.2 + 0.8 * dice.unit(),
                2 => *radius = dice.unit() * 10.0,
                3 => items.insert(
                    dice.below(items.len() as u64 + 1) as usize,
                    Self::random(dice, 2),
                ),
                4 if items.len() > 1 => {
                    drop(items.remove(dice.below(items.len() as u64) as usize));
                }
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
                    shadow: *shadow,
                    ..Quad::default()
                },
                *color,
            ),
            #[cfg(feature = "css")]
            Self::Panel {
                bounds,
                color,
                border,
            } => renderer.fill_panel(crate::core::renderer::Panel {
                bounds: *bounds,
                radii: [Size::new(6.0, 4.0); 4],
                sides: [crate::core::renderer::Side {
                    width: *border,
                    style: crate::core::renderer::SideStyle::Solid,
                    color: Color::BLACK,
                }; 4],
                color: *color,
                exact: false,
            }),
            #[cfg(feature = "image")]
            Self::Picture {
                bounds,
                turned,
                radius,
            } => {
                use crate::core::image::{Handle, Image, Renderer as _};

                static SQUARES: std::sync::LazyLock<Handle> = std::sync::LazyLock::new(|| {
                    Handle::from_rgba(
                        2,
                        2,
                        [[200, 30, 60, 255], [20, 90, 180, 160]].repeat(2).concat(),
                    )
                });
                let mut image = Image::new(SQUARES.clone()).rotation(*turned);
                image.border_radius = (*radius).into();
                renderer.draw_image(image, *bounds, *bounds);
            }
            #[cfg(feature = "svg")]
            Self::Drawing { bounds, turned } => {
                use crate::core::svg::{Handle, Renderer as _, Svg};

                const DISC: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20" preserveAspectRatio="none"><rect width="20" height="20" fill="teal"/></svg>"#;
                let svg = Svg::new(Handle::from_memory(DISC)).rotation(*turned);
                renderer.draw_svg(svg, *bounds, screen());
            }
            #[cfg(feature = "geometry")]
            Self::Stroke {
                canvas,
                points: [from, corner, to],
                width,
            } => {
                use crate::graphics::geometry::frame::Backend as _;
                use crate::graphics::geometry::{Path, Renderer as _, Stroke};

                let mut frame = renderer.new_frame(Rectangle::with_size(canvas.size()));
                let line = Path::new(|path| {
                    path.move_to(*from);
                    path.line_to(*corner);
                    path.line_to(*to);
                });
                if *width > 0.0 {
                    frame.stroke(&line, Stroke::default().with_width(*width));
                } else {
                    frame.fill(&line, Color::BLACK);
                }
                let line = frame.into_geometry();
                renderer.with_translation(Vector::new(canvas.x, canvas.y), |renderer| {
                    renderer.draw_geometry(line);
                });
            }
            Self::Text {
                at,
                color,
                words,
                line,
            } => renderer.fill_text(
                text::Text {
                    content: (*words).to_owned(),
                    bounds: Size::new(80.0, 30.0),
                    size: Pixels(11.0),
                    line_height: LineHeight::Relative(*line),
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
                radius,
                by,
                opacity,
                items,
            } => {
                let inner = |renderer: &mut Renderer| {
                    renderer.with_translation(*by, |renderer| {
                        items.iter().for_each(|item| item.draw(renderer));
                    });
                };
                let faded = |renderer: &mut Renderer| {
                    if *opacity < 1.0 {
                        renderer.with_opacity(*bounds, *opacity, inner);
                    } else {
                        inner(renderer);
                    }
                };
                if *radius > 0.0 {
                    renderer.with_layer_rounded(*bounds, (*radius).into(), faded);
                } else {
                    renderer.with_layer(*bounds, faded);
                }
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
/// redrawing only the damage and from nothing, and compares every pixel. `DAMAGE_SEEDS` says
/// how many scenes; a seed always draws the same one.
fn damage_matches_a_full_redraw(scale: f32) {
    let seeds: u64 = std::env::var("DAMAGE_SEEDS")
        .ok()
        .and_then(|seeds| seeds.parse().ok())
        .unwrap_or(150);
    let (mut frames, mut wrong) = (0, Vec::new());

    'scenes: for seed in 1..=seeds {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut scene: Vec<Item> = (0..3 + dice.below(6))
            .map(|_| Item::random(&mut dice, 0))
            .collect();
        let mut damaged = Renderer::new(Font::DEFAULT, Pixels(16.0));
        for frame in 0..12 {
            let before = format!("{scene:?}");
            for _ in 0..1 + dice.below(2) {
                match dice.below(8) {
                    0 => {
                        let at = dice.below(scene.len() as u64 + 1) as usize;
                        scene.insert(at, Item::random(&mut dice, 0));
                    }
                    1 if scene.len() > 1 => {
                        let at = dice.below(scene.len() as u64) as usize;
                        drop(scene.remove(at));
                    }
                    // Some frames change nothing.
                    2 => {}
                    // Neighbours swap places, as rows that are sorted again.
                    3 if scene.len() > 1 => {
                        let at = dice.below(scene.len() as u64 - 1) as usize;
                        scene.swap(at, at + 1);
                    }
                    _ => {
                        let at = dice.below(scene.len() as u64) as usize;
                        scene[at].mutate(&mut dice);
                    }
                }
            }
            let mut fresh = Renderer::new(Font::DEFAULT, Pixels(16.0));
            let expected = shot(&mut fresh, &scene, scale);
            let drawn = shot(&mut damaged, &scene, scale);
            frames += 1;

            let apart: Vec<_> = expected
                .chunks(4)
                .zip(drawn.chunks(4))
                .enumerate()
                .filter(|(_, (a, b))| a != b)
                .collect();
            if let Some((at, (expected, drawn))) = apart.first() {
                let width = (WIDTH as f32 * scale) as usize;
                wrong.push(format!(
                    "seed {seed}, frame {frame}: {} pixels, the first ({}, {}) is {drawn:?}, a full \
                     redraw {expected:?}\nbefore: {before}\nafter: {scene:?}",
                    apart.len(),
                    at % width,
                    at / width,
                ));
                // The wrong pixels stay: on to the next scene.
                continue 'scenes;
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {seeds} scenes wrong at scale {scale}, {frames} frames drawn\n{}",
        wrong.len(),
        wrong[..wrong.len().min(6)].join("\n\n"),
    );
}

/// A hairline ends at the edge of its faded layer, and is drawn again as it was.
#[test]
#[cfg(feature = "geometry")]
fn a_line_at_the_edge_of_its_layer_keeps_its_shades_when_drawn_again() {
    let scene = [Item::Layer {
        bounds: rectangle(36.280003, 42.92, 31.72, 21.56),
        by: Vector::new(-1.992, -2.928),
        opacity: 0.5,
        radius: 0.0,
        items: vec![Item::Stroke {
            canvas: rectangle(44.079994, 54.536003, 25.32, 19.58),
            points: [
                Point::new(9.64692, 10.886479),
                Point::new(0.60767984, 7.651864),
                Point::new(9.292439, 6.7198553),
            ],
            width: 0.5,
        }],
    }];
    let mut renderer = Renderer::new(Font::DEFAULT, Pixels(16.0));
    let first = shot(&mut renderer, &scene, 2.0);

    assert!(
        first == shot(&mut renderer, &scene, 2.0),
        "drawn again, it differs"
    );
}

/// A slanted hairline goes on past its end to the middle of the pixel there, which can be
/// outside its layer.
#[test]
#[cfg(feature = "geometry")]
fn a_slanted_hairline_stays_in_its_layer() {
    let scene = [Item::Layer {
        bounds: rectangle(8.0, 0.0, 40.0, 64.0),
        by: Vector::ZERO,
        opacity: 1.0,
        radius: 0.0,
        items: vec![Item::Stroke {
            canvas: rectangle(8.08, 43.536, 3.0, 28.19),
            points: [
                Point::new(0.88259995, 17.291744),
                Point::new(1.92, 15.239513),
                Point::new(0.6222, 16.66029),
            ],
            width: 0.5,
        }],
    }];
    let pixels = shot(&mut Renderer::new(Font::DEFAULT, Pixels(16.0)), &scene, 1.0);
    let row = WIDTH as usize * 4;

    assert!(pixels.iter().any(|value| *value != 255), "the line shows");
    assert!(
        pixels.chunks(row).all(|row| row[..8 * 4] == [255; 8 * 4]),
        "it is drawn left of its layer"
    );
}

/// The card is outside its layer, which shows only its shadow.
#[test]
fn a_shadow_that_moves_at_the_edge_of_its_layer_leaves_no_trail() {
    let scene = |down: f32| {
        [Item::Layer {
            bounds: Rectangle::new(Point::new(10.0, 10.0), Size::new(30.0, 40.0)),
            by: Vector::ZERO,
            opacity: 1.0,
            radius: 0.0,
            items: vec![Item::Quad {
                bounds: Rectangle::new(Point::new(42.0, 14.0 + down), Size::new(20.0, 10.0)),
                color: Color::BLACK,
                radius: 0.0,
                border: 0.0,
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.4),
                    offset: Vector::new(1.0, 2.0),
                    blur_radius: 8.0,
                    ..Shadow::default()
                },
            }],
        }]
    };
    let renderer = || Renderer::new(Font::DEFAULT, Pixels(16.0));
    let mut damaged = renderer();
    let first = shot(&mut damaged, &scene(0.0), 1.0);
    let moved = shot(&mut damaged, &scene(16.0), 1.0);
    assert!(first != moved, "the shadow shows");
    assert!(
        moved == shot(&mut renderer(), &scene(16.0), 1.0),
        "a trail is left"
    );
}

#[test]
fn a_damaged_screenshot_matches_a_full_redraw() {
    damage_matches_a_full_redraw(1.0);
}

#[test]
fn a_damaged_screenshot_matches_a_full_redraw_at_twice_the_scale() {
    damage_matches_a_full_redraw(2.0);
}

#[test]
fn a_damaged_screenshot_matches_a_full_redraw_at_a_fractional_scale() {
    damage_matches_a_full_redraw(1.25);
}

/// What each draws reaches past the box it is placed by, or is cut by another's clip.
#[test]
#[cfg(all(feature = "geometry", feature = "image", feature = "svg"))]
fn what_reaches_past_its_box_matches_a_full_redraw() {
    let layer = |bounds, radius, items| Item::Layer {
        bounds,
        radius,
        by: Vector::ZERO,
        opacity: 1.0,
        items,
    };
    let faded = |items| Item::Layer {
        bounds: screen(),
        radius: 0.0,
        by: Vector::ZERO,
        opacity: 0.5,
        items,
    };
    let square = |bounds, shadow| Item::Quad {
        bounds,
        color: Color::BLACK,
        radius: 0.0,
        border: 0.0,
        shadow,
    };
    let dot = |x, y| square(rectangle(x, y, 2.0, 2.0), Shadow::default());
    let shadowed = |y| {
        let shadow = Shadow {
            color: Color::BLACK,
            blur_radius: 8.0,
            ..Shadow::default()
        };
        square(rectangle(6.0, y, 10.0, 10.0), shadow)
    };
    let drawing = |bounds, turned| Item::Drawing { bounds, turned };
    let picture = || Item::Picture {
        bounds: rectangle(4.0, 4.0, 10.0, 10.0),
        turned: 0.0,
        radius: 0.0,
    };
    let stroke = |canvas, points: [(f32, f32); 3], width| Item::Stroke {
        canvas,
        points: points.map(|(x, y)| Point::new(x, y)),
        width,
    };
    let words = Item::Text {
        at: Point::new(40.0, 30.0),
        color: Color::BLACK,
        words: "Salt",
        line: 1.3,
    };
    let tight = |x| Item::Text {
        at: Point::new(x, 30.0),
        color: Color::BLACK,
        words: "gypÂÅ",
        line: 0.2,
    };
    let page = rectangle(20.0, 10.0, 60.0, 40.0);

    let cases = [
        (
            "the shadow of a box outside its layer",
            vec![layer(page, 0.0, vec![shadowed(14.0)])],
            vec![layer(page, 0.0, vec![shadowed(24.0)])],
        ),
        (
            "a corner of a turned drawing beside a change",
            vec![
                drawing(rectangle(20.0, 28.0, 50.0, 6.0), 1.6),
                dot(44.0, 8.0),
            ],
            vec![
                drawing(rectangle(20.0, 28.0, 50.0, 6.0), 1.6),
                dot(45.0, 8.0),
            ],
        ),
        (
            "the corners of a layer",
            vec![layer(page, 2.0, vec![square(page, Shadow::default())])],
            vec![layer(page, 12.0, vec![square(page, Shadow::default())])],
        ),
        (
            "a drawing past the frame, after a picture",
            vec![
                picture(),
                drawing(rectangle(80.0, 20.0, 30.0, 20.0), 0.0),
                dot(90.0, 25.0),
            ],
            vec![
                picture(),
                drawing(rectangle(80.0, 20.0, 30.0, 20.0), 0.0),
                dot(92.0, 25.0),
            ],
        ),
        (
            "a drawing in the corner of a round layer",
            vec![layer(page, 12.0, vec![drawing(page, 0.0)]), dot(20.0, 10.0)],
            vec![layer(page, 12.0, vec![drawing(page, 0.0)]), dot(21.0, 10.0)],
        ),
        (
            "letters past their line",
            vec![tight(20.0)],
            vec![tight(60.0)],
        ),
        (
            "a change under letters past their line",
            vec![tight(20.0), dot(26.0, 36.0)],
            vec![tight(20.0), dot(28.0, 36.0)],
        ),
        (
            "letters past their line in a faded group",
            vec![faded(vec![tight(20.0)])],
            vec![faded(vec![tight(22.0)])],
        ),
        (
            "a text in place of a canvas",
            vec![stroke(
                rectangle(60.0, 2.0, 20.0, 10.0),
                [(0.0, 0.0), (9.0, 9.0), (0.0, 9.0)],
                1.0,
            )],
            vec![words],
        ),
        (
            "a sharp corner past its canvas",
            vec![stroke(page, [(10.0, 34.0), (20.0, 8.0), (30.0, 34.0)], 9.0)],
            vec![stroke(page, [(30.0, 34.0), (40.0, 8.0), (50.0, 34.0)], 9.0)],
        ),
        (
            "a hairline in a pixel its canvas covers in part",
            vec![stroke(
                rectangle(20.6, 10.0, 30.0, 40.0),
                [(0.6, 2.0), (0.6, 20.0), (0.6, 30.0)],
                0.5,
            )],
            vec![stroke(
                rectangle(20.6, 10.0, 30.0, 40.0),
                [(0.6, 2.0), (0.6, 20.0), (0.6, 35.0)],
                0.5,
            )],
        ),
    ];
    let mut wrong = Vec::new();

    for (name, before, after) in cases {
        for scale in [1.0, 1.25, 2.0] {
            let mut damaged = Renderer::new(Font::DEFAULT, Pixels(16.0));
            drop(shot(&mut damaged, &before, scale));
            let drawn = shot(&mut damaged, &after, scale);
            let expected = shot(
                &mut Renderer::new(Font::DEFAULT, Pixels(16.0)),
                &after,
                scale,
            );
            let apart = drawn
                .chunks(4)
                .zip(expected.chunks(4))
                .filter(|(a, b)| a != b);
            let apart = apart.count();
            if apart > 0 {
                wrong.push(format!("{name}, at scale {scale}: {apart} pixels"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A list of which one row is lit, as the one under the pointer is: the light is a box more.
#[test]
fn a_box_that_comes_or_goes_is_redrawn_alone() {
    let mut renderer = Renderer::new(Font::DEFAULT, Pixels(16.0));
    let mut layers = |lit: Option<usize>| {
        renderer.reset(screen());
        for row in 0..200 {
            let mut fill = |x, width, color: Color| {
                let bounds = Rectangle::new(Point::new(x, row as f32 * 0.3), Size::new(width, 0.2));
                renderer.fill_quad(
                    Quad {
                        bounds,
                        ..Quad::default()
                    },
                    color,
                );
            };
            if lit == Some(row) {
                fill(10.0, 80.0, Color::WHITE);
            }
            fill(20.0, 4.0, Color::BLACK);
        }
        renderer.layers().to_vec()
    };
    let (plain, third, last) = (layers(None), layers(Some(2)), layers(Some(199)));
    let changed = |previous: &[crate::Layer], current: &[crate::Layer]| {
        crate::graphics::damage::diff(
            previous,
            current,
            |layer| layer.drawn_area().into_iter().collect(),
            crate::Layer::damage,
        )
        .len()
    };

    assert_eq!(changed(&plain, &plain), 0);
    assert_eq!(changed(&plain, &third), 1);
    assert_eq!(changed(&last, &plain), 1);
    assert_eq!(changed(&third, &last), 2);
}

/// A panel and a box that overlap swap places and back. Only their order changes, so the
/// damage comes from comparing them in the order they are drawn.
#[test]
#[cfg(feature = "css")]
fn a_panel_and_a_box_that_swap_places_match_a_full_redraw() {
    let panel = Item::Panel {
        bounds: rectangle(10.0, 12.4, 40.6, 30.3),
        color: Color::from_rgb(0.9, 0.1, 0.1),
        border: 1.0,
    };
    let quad = Item::Quad {
        bounds: rectangle(22.0, 20.4, 40.6, 30.3),
        color: Color::from_rgb(0.1, 0.1, 0.9),
        radius: 0.0,
        border: 0.0,
        shadow: Shadow::default(),
    };
    let up = [panel.clone(), quad.clone()];
    let down = [quad, panel];

    let mut damaged = Renderer::new(Font::DEFAULT, Pixels(16.0));
    for (frame, scene) in [&up, &down, &up].into_iter().enumerate() {
        let drawn = shot(&mut damaged, scene, 1.0);
        let expected = shot(&mut Renderer::new(Font::DEFAULT, Pixels(16.0)), scene, 1.0);
        assert!(drawn == expected, "frame {frame}");
    }
}

/// A text whose widget is gone when the next frame is drawn, as one that a page replaces.
#[test]
fn a_text_that_is_gone_leaves_nothing_behind() {
    use crate::graphics::text::Paragraph;
    use text::Paragraph as _;

    let paragraph = |words| {
        Paragraph::with_text(text::Text {
            content: words,
            bounds: Size::new(80.0, 30.0),
            size: Pixels(16.0),
            line_height: LineHeight::Relative(0.2),
            font: Font::DEFAULT,
            align_x: Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
            wrapping: Wrapping::Word,
            ellipsis: text::Ellipsis::None,
            hint_factor: None,
            letter_spacing: None,
        })
    };
    for scale in [1.0, 1.25, 2.0] {
        let draw = |renderer: &mut Renderer, words| {
            let paragraph = paragraph(words);
            let size = Size::new(
                (WIDTH as f32 * scale) as u32,
                (HEIGHT as f32 * scale) as u32,
            );
            renderer.reset(screen());
            renderer.fill_paragraph(&paragraph, Point::new(10.0, 30.0), Color::BLACK, screen());
            renderer.screenshot(size, scale, Color::WHITE)
        };
        let new = || Renderer::new(Font::DEFAULT, Pixels(16.0));

        let mut damaged = new();
        let before = draw(&mut damaged, "gypÂÅ");
        let after = draw(&mut damaged, "nnn");
        assert!(before != after, "both are drawn");
        assert!(after == draw(&mut new(), "nnn"), "at scale {scale}");
    }
}

/// Raw text whose letters reach below its own clip, in a layer with and without round
/// corners, as it moves. Nothing is drawn past the clip, so a redraw of what changed leaves nothing behind.
#[test]
fn raw_text_past_its_clip_is_cut_there() {
    use crate::graphics::text::{Raw, Renderer as _, cosmic_text, font_system};
    use std::sync::Arc;

    let buffer = {
        let mut fonts = font_system().write().unwrap();
        let mut buffer =
            cosmic_text::Buffer::new(fonts.raw(), cosmic_text::Metrics::new(30.0, 30.0));
        buffer.set_size(fonts.raw(), Some(60.0), Some(200.0));
        buffer.set_text(
            fonts.raw(),
            "gypj",
            &cosmic_text::Attrs::new(),
            cosmic_text::Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(fonts.raw(), false);
        Arc::new(buffer)
    };
    // The clip ends at y 22; the letters reach about 20 pixels further.
    let draw = |renderer: &mut Renderer, x: f32, radius: f32| {
        renderer.reset(screen());
        let layer = rectangle(4.0, 4.0, 88.0, 56.0);
        let text = |renderer: &mut Renderer| {
            renderer.fill_raw(Raw {
                buffer: Arc::downgrade(&buffer),
                position: Point::new(x, 10.0),
                color: Color::BLACK,
                clip_bounds: rectangle(x, 10.0, 60.0, 12.0),
            });
        };
        if radius > 0.0 {
            renderer.with_layer_rounded(layer, radius.into(), text);
        } else {
            renderer.with_layer(layer, text);
        }
        renderer.screenshot(Size::new(WIDTH, HEIGHT), 1.0, Color::WHITE)
    };
    let new = || Renderer::new(Font::DEFAULT, Pixels(16.0));
    let below_the_clip = |pixels: &[u8]| {
        pixels
            .chunks(4)
            .skip(23 * WIDTH as usize)
            .filter(|pixel| pixel[0] < 255)
            .count()
    };

    for radius in [0.0, 8.0] {
        let mut damaged = new();
        for x in [10.0, 40.0, 10.0] {
            let drawn = draw(&mut damaged, x, radius);
            let at = format!("at x {x} in a layer of radius {radius}");
            assert_eq!(below_the_clip(&drawn), 0, "nothing past the clip {at}");
            assert!(
                drawn == draw(&mut new(), x, radius),
                "as a full redraw {at}"
            );
        }
    }
}

/// A line of letters that reach below it, as a label in a box that clips to its line. The
/// clip cuts the line where it runs out of the box, never the letters below it, whether the
/// frame is drawn whole or in part.
#[test]
fn letters_below_a_line_at_the_edge_of_its_clip_are_drawn_whole() {
    use crate::graphics::text::Paragraph;
    use text::Paragraph as _;

    let paragraph = |words| {
        Paragraph::with_text(text::Text {
            content: words,
            bounds: Size::INFINITE,
            size: Pixels(16.0),
            line_height: LineHeight::Relative(0.8),
            font: Font::DEFAULT,
            align_x: Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
            wrapping: Wrapping::None,
            ellipsis: text::Ellipsis::None,
            hint_factor: None,
            letter_spacing: None,
        })
    };
    let position = Point::new(10.0, 20.0);

    for scale in [1.0, 1.25, 2.0] {
        let size = Size::new(
            (WIDTH as f32 * scale) as u32,
            (HEIGHT as f32 * scale) as u32,
        );
        let draw = |renderer: &mut Renderer, words| {
            let paragraph = paragraph(words);
            let clip = Rectangle::new(position, Size::new(40.0, paragraph.min_bounds().height));
            renderer.reset(screen());
            renderer.fill_paragraph(&paragraph, position, Color::BLACK, clip);
            (renderer.screenshot(size, scale, Color::WHITE), clip * scale)
        };
        let inked = |pixels: &[u8], rows: std::ops::Range<f32>, columns: std::ops::Range<f32>| {
            let width = size.width as usize;
            pixels
                .chunks(4)
                .enumerate()
                .filter(|(at, pixel)| {
                    let (x, y) = ((at % width) as f32, (at / width) as f32);
                    rows.contains(&y) && columns.contains(&x) && pixel[0] < 255
                })
                .count()
        };
        let new = || Renderer::new(Font::DEFAULT, Pixels(16.0));
        let at = format!("at scale {scale}");

        let (drawn, clip) = draw(&mut new(), "jgyp jgyp jgyp");
        let bottom = (clip.y + clip.height).ceil() + 1.0;
        let right = (clip.x + clip.width).ceil() + 1.0;
        assert!(
            inked(&drawn, bottom..f32::MAX, 0.0..f32::MAX) > 0,
            "the letters below the line are drawn {at}"
        );
        assert_eq!(
            inked(&drawn, 0.0..f32::MAX, right..f32::MAX),
            0,
            "the line is cut where it runs out of its box {at}"
        );

        let mut damaged = new();
        let _ = draw(&mut damaged, "nnnn");
        assert!(
            draw(&mut damaged, "jgyp jgyp jgyp").0 == drawn,
            "drawn in part as whole {at}"
        );
        assert!(
            draw(&mut damaged, "nnnn").0 == draw(&mut new(), "nnnn").0,
            "nothing is left below the line {at}"
        );
    }
}

/// A drawing in a layer of its own size, as an icon in a box that clips, at every 64th of a
/// pixel. Its first pixel can begin before the layer does.
#[test]
#[cfg(feature = "svg")]
fn a_drawing_that_fills_its_layer_is_not_cut() {
    let mut wrong = Vec::new();

    for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
        let mut damaged = Renderer::new(Font::DEFAULT, Pixels(16.0));
        let mut count = 0;

        for place in 0..64 {
            for size in (0..64).step_by(9) {
                // Moved by a sum that rounds, and not.
                for by in [Vector::ZERO, Vector::new(1.0 / 3.0, 5.7)] {
                    let part = |of: u32| of as f32 / 64.0;
                    let bounds = rectangle(
                        5.0 + part(place),
                        7.0 + part(63 - place),
                        12.0 + part(size),
                        9.0 + part(place),
                    );
                    let moved = |items| Item::Layer {
                        bounds: screen(),
                        radius: 0.0,
                        by,
                        opacity: 1.0,
                        items,
                    };
                    let drawing = || Item::Drawing {
                        bounds,
                        turned: 0.0,
                    };
                    let filled = || Item::Layer {
                        bounds,
                        radius: 0.0,
                        by: Vector::ZERO,
                        opacity: 1.0,
                        items: vec![drawing()],
                    };
                    let dot = |x| Item::Quad {
                        bounds: rectangle(x, 9.0, 1.0, 1.0),
                        color: Color::BLACK,
                        radius: 0.0,
                        border: 0.0,
                        shadow: Shadow::default(),
                    };
                    let whole = |scene: &[Item]| {
                        shot(
                            &mut Renderer::new(Font::DEFAULT, Pixels(16.0)),
                            scene,
                            scale,
                        )
                    };
                    let expected = whole(&[dot(5.0), moved(vec![drawing()])]);
                    let scene = [dot(5.0), moved(vec![filled()])];

                    drop(shot(
                        &mut damaged,
                        &[dot(2.0), moved(vec![filled()])],
                        scale,
                    ));
                    let part = shot(&mut damaged, &scene, scale) == expected;
                    let whole = whole(&scene) == expected;

                    if !(whole && part) {
                        count += 1;
                        if count == 1 {
                            wrong.push(format!(
                                "{bounds:?} moved {by:?} at scale {scale}: whole {whole}, in part {part}"
                            ));
                        }
                    }
                }
            }
        }
        if count > 1 {
            wrong.push(format!("and {} more at scale {scale}", count - 1));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `value`, `steps` of the smallest float steps further.
#[cfg(any(feature = "image", feature = "svg"))]
fn nudged(value: f32, steps: i32) -> f32 {
    (0..steps.abs()).fold(value, |value, _| {
        if steps < 0 {
            value.next_down()
        } else {
            value.next_up()
        }
    })
}

/// A picture or a drawing in a layer whose edges are meant for the same whole pixels, but come
/// from sums that round a few float steps apart, as in a scrolled list. It is drawn on exactly
/// those pixels, also when something beside an edge is all that changes.
#[test]
#[cfg(any(feature = "image", feature = "svg"))]
fn edges_a_hair_off_a_whole_pixel_land_on_it() {
    let items: &[fn(Rectangle) -> Item] = &[
        #[cfg(feature = "svg")]
        |bounds| Item::Drawing {
            bounds,
            turned: 0.0,
        },
        #[cfg(feature = "image")]
        |bounds| Item::Picture {
            bounds,
            turned: 0.0,
            radius: 0.0,
        },
    ];
    let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
    let mut wrong = Vec::new();

    for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
        let (width, height) = ((WIDTH as f32 * scale) as usize, HEIGHT as f32 * scale);
        let mut damaged = Renderer::new(Font::DEFAULT, Pixels(16.0));

        for index in 0..2_000 {
            // In whole pixels: a layer, and what is in it, which can reach past it on two sides.
            let at = [0; 4].map(|_| dice.below(16) as f32);
            let clip = [12.0 + at[0], 12.0 + at[1], 14.0 + at[2], 14.0 + at[3]];
            let past = if index % 4 == 0 { 3.0 } else { 0.0 };
            let full = [clip[0] - past, clip[1], clip[2] + past, clip[3] + past];
            // Up to four float steps off on any edge, or placed by a scroll offset's sum.
            let mut place = |[x, y, width, height]: [f32; 4], by: Vector| {
                let mut edge =
                    |edge: f32, by: f32| nudged(edge / scale, dice.below(9) as i32 - 4) + by;
                let (left, top) = (edge(x, by.x), edge(y, by.y));
                rectangle(left, top, edge(width, 0.0), edge(height, 0.0))
            };
            let scroll = if index % 2 == 0 {
                Vector::ZERO
            } else {
                Vector::new(index as f32 * 0.3, index as f32 * 4.7)
            };
            let layer = place(clip, Vector::ZERO);
            let item = items[index % items.len()](place(full, scroll));

            // Dots on the pixels beside each edge of the layer, some touching it.
            let mut dots = || {
                let gap = dice.below(2) as f32;
                let along = dice.below(10) as f32;
                let (x, y) = match dice.below(4) {
                    0 => (clip[0] - 2.0 - gap, clip[1] + along),
                    1 => (clip[0] + clip[2] + gap, clip[1] + along),
                    2 => (clip[0] + along, clip[1] - 2.0 - gap),
                    _ => (clip[0] + along, clip[1] + clip[3] + gap),
                };
                rectangle(x / scale, y / scale, 2.0 / scale, 2.0 / scale)
            };
            let (before, after) = (dots(), dots());
            let draw = |renderer: &mut Renderer, dot: Option<Rectangle>| {
                renderer.reset(screen());
                if let Some(dot) = dot {
                    // Cut to its pixels, so that what is redrawn ends at them.
                    renderer.with_layer(dot, |renderer| {
                        Item::Quad {
                            bounds: dot.expand(4.0),
                            color: Color::BLACK,
                            radius: 0.0,
                            border: 0.0,
                            shadow: Shadow::default(),
                        }
                        .draw(renderer);
                    });
                }
                renderer.with_layer(layer, |renderer| {
                    renderer.with_translation(Vector::ZERO - scroll, |renderer| {
                        item.draw(renderer);
                    });
                });
                let size = Size::new(width as u32, height as u32);
                renderer.screenshot(size, scale, Color::WHITE)
            };
            let new = || Renderer::new(Font::DEFAULT, Pixels(16.0));

            drop(draw(&mut damaged, Some(before)));
            let part = draw(&mut damaged, Some(after));
            let whole = draw(&mut new(), Some(after));
            let alone = draw(&mut new(), None);

            let (mut outside, mut missing) = (false, false);
            for (index, pixel) in alone.chunks_exact(4).enumerate() {
                let (x, y) = ((index % width) as f32, (index / width) as f32);
                let is_inside =
                    x >= clip[0] && y >= clip[1] && x < clip[0] + clip[2] && y < clip[1] + clip[3];
                let is_drawn = pixel != [255; 4];
                outside |= is_drawn && !is_inside;
                missing |= !is_drawn && is_inside;
            }
            if outside || missing || part != whole {
                wrong.push(format!(
                    "scale {scale}: {item:?} in {layer:?}, scrolled by {scroll:?}: outside \
                     {outside}, missing {missing}, in part {}",
                    part == whole
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong, as {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(6)]
    );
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
        shadow: Shadow::default(),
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

/// A menu that opens is a layer more, which may draw anywhere in the window.
#[test]
fn a_layer_that_comes_or_goes_is_redrawn_where_it_draws() {
    let mut renderer = Renderer::new(Font::DEFAULT, Pixels(16.0));
    let menu = rectangle(20.0, 10.0, 10.0, 10.0);
    let mut layers = |open: bool| {
        renderer.reset(screen());
        renderer.fill_quad(
            Quad {
                bounds: screen(),
                ..Quad::default()
            },
            Color::WHITE,
        );
        renderer.with_layer(screen(), |renderer| {
            if open {
                renderer.with_layer(screen(), |renderer| {
                    renderer.fill_quad(
                        Quad {
                            bounds: menu,
                            ..Quad::default()
                        },
                        Color::BLACK,
                    );
                });
            }
        });
        renderer.layers().to_vec()
    };
    let (closed, open) = (layers(false), layers(true));

    for (previous, current) in [(&closed, &open), (&open, &closed)] {
        let damage = crate::graphics::damage::diff(
            previous,
            current,
            |layer| layer.drawn_area().into_iter().collect(),
            crate::Layer::damage,
        );
        assert!(!damage.is_empty(), "the menu is redrawn");
        for area in damage {
            assert!(area.is_within(&menu.expand(2.0)), "{area:?}");
        }
    }
}
