//! Random scenes of drawings, blurred shapes and the groups and clips around them, drawn on shared
//! textures and each on its own. `SHEET_SEEDS` says how many scenes to draw.
use crate::Renderer;
use crate::core::renderer::{Blend, Filter, Group, Headless, Quad};
use crate::core::{Color, Font, Pixels, Point, Rectangle, Renderer as _, Size, Vector};
use crate::geometry::Frame;
use crate::graphics::Viewport;
use crate::graphics::geometry::frame::Backend as _;
use crate::graphics::geometry::{Path, Renderer as _, Stroke};
use crate::graphics::gradient;

pub const WIDTH: f32 = 400.0;
pub const HEIGHT: f32 = 300.0;

/// A small, seeded random source, so a failure repeats.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n as u64) as usize
    }

    fn between(&mut self, from: f32, to: f32) -> f32 {
        from + (to - from) * self.below(100_000) as f32 / 100_000.0
    }

    fn color(&mut self) -> Color {
        let alpha = if self.below(2) == 0 {
            1.0
        } else {
            self.between(0.3, 0.9)
        };
        Color::from_rgba(
            self.between(0.0, 1.0),
            self.between(0.0, 1.0),
            self.between(0.0, 1.0),
            alpha,
        )
    }

    /// A box that may start off the frame, on a whole pixel or between two.
    fn bounds(&mut self, least: f32, most: f32) -> Rectangle {
        let bounds = Rectangle::new(
            Point::new(
                self.between(-50.0, WIDTH - 10.0),
                self.between(-50.0, HEIGHT - 10.0),
            ),
            Size::new(self.between(least, most), self.between(least, most)),
        );
        if self.below(2) == 0 {
            bounds.round()
        } else {
            bounds
        }
    }
}

/// A shape, as a canvas draws it.
#[derive(Debug, Clone)]
pub struct Shape {
    form: Form,
    color: Color,
}

#[derive(Debug, Clone)]
pub enum Form {
    Circle(Point, f32),
    Shaded(Point, f32, Color),
    Ring(Point, f32, f32),
    Rectangle(Rectangle),
    Polygon(Vec<Point>),
}

impl Shape {
    fn random(dice: &mut Dice, bounds: Rectangle) -> Self {
        let radius = bounds.width.min(bounds.height) * dice.between(0.2, 0.5);
        let form = match dice.below(6) {
            0 | 1 => Form::Circle(bounds.center(), radius),
            2 => Form::Rectangle(bounds),
            3 => Form::Polygon(
                (0..3 + dice.below(4))
                    .map(|_| {
                        Point::new(
                            bounds.x + dice.between(0.0, bounds.width),
                            bounds.y + dice.between(0.0, bounds.height),
                        )
                    })
                    .collect(),
            ),
            4 => Form::Shaded(bounds.center(), radius, dice.color()),
            _ => Form::Ring(bounds.center(), radius, dice.between(1.0, 6.0)),
        };
        Self {
            form,
            color: dice.color(),
        }
    }

    fn draw(&self, renderer: &mut Renderer) {
        // The canvas reaches past the frame on every side.
        let canvas = Rectangle::with_size(Size::new(WIDTH, HEIGHT)).expand(400.0);
        let mut drawing = Frame::new(canvas);
        match &self.form {
            Form::Circle(center, radius) => {
                drawing.fill(&Path::circle(*center, *radius), self.color);
            }
            Form::Shaded(center, radius, end) => {
                let across = Vector::new(*radius, *radius);
                let linear = gradient::Linear::new(*center - across, *center + across)
                    .add_stop(0.0, self.color)
                    .add_stop(1.0, *end);
                drawing.fill(&Path::circle(*center, *radius), linear);
            }
            Form::Ring(center, radius, width) => drawing.stroke(
                &Path::circle(*center, *radius),
                Stroke::default().with_color(self.color).with_width(*width),
            ),
            Form::Rectangle(bounds) => {
                drawing.fill_rectangle(bounds.position(), bounds.size(), self.color);
            }
            Form::Polygon(points) => {
                let path = Path::new(|path| {
                    path.move_to(points[0]);
                    for point in &points[1..] {
                        path.line_to(*point);
                    }
                    path.close();
                });
                drawing.fill(&path, self.color);
            }
        }
        renderer.draw_geometry(drawing.into_geometry());
    }
}

/// What a scene draws, each over the ones before it.
#[derive(Debug, Clone)]
pub enum Item {
    Shape(Shape),
    Quad(Rectangle, Color),
    Group(Rectangle, Group, Vec<Item>),
    Clip(Rectangle, Option<f32>, Vec<Item>),
    Moved(Vector, Vec<Item>),
}

impl Item {
    fn random(dice: &mut Dice, depth: usize, most: f32) -> Self {
        let several = |dice: &mut Dice| {
            (0..1 + dice.below(4))
                .map(|_| Self::random(dice, depth + 1, most))
                .collect()
        };
        match dice.below(if depth < 3 { 20 } else { 13 }) {
            // Shapes blurred alike by a little, as a canvas's filter does. They may reach past
            // the group.
            0..=8 => {
                let bounds = dice.bounds(4.0, most);
                let group = Group {
                    filters: vec![Filter::Blur([0.6, 1.0, 1.7, 2.5, 4.0, 7.0][dice.below(6)])],
                    opacity: [1.0, 1.0, 0.6][dice.below(3)],
                    ..Group::default()
                };
                let shapes = (0..1 + dice.below(3))
                    .map(|_| {
                        let grown = bounds.expand([0.0, 0.0, 20.0][dice.below(3)]);
                        Self::Shape(Shape::random(dice, grown))
                    })
                    .collect();
                Self::Group(bounds, group, shapes)
            }
            9 | 10 => {
                let bounds = dice.bounds(4.0, most);
                Self::Shape(Shape::random(dice, bounds))
            }
            11 => Self::Quad(dice.bounds(4.0, 40.0).round(), dice.color()),
            // A group that cannot share a texture.
            12 | 13 => {
                let bounds = dice.bounds(8.0, most * 1.5);
                let group = Group {
                    filters: vec![
                        Filter::Saturate(dice.between(0.0, 2.0)),
                        Filter::Blur([0.0, 1.0, 20.0][dice.below(3)]),
                    ],
                    ..Group::default()
                };
                let shape = Self::Shape(Shape::random(dice, bounds));
                Self::Group(bounds, group, vec![shape])
            }
            14 | 15 => {
                let bounds = dice.bounds(40.0, 260.0);
                let group = Group {
                    opacity: [1.0, 0.5][dice.below(2)],
                    blend: [Blend::Normal, Blend::Multiply, Blend::Screen][dice.below(3)],
                    isolated: true,
                    ..Group::default()
                };
                Self::Group(bounds, group, several(dice))
            }
            16 | 17 => Self::Clip(dice.bounds(30.0, 220.0), None, several(dice)),
            18 => {
                let radius = dice.between(2.0, 20.0);
                Self::Clip(dice.bounds(40.0, 220.0), Some(radius), several(dice))
            }
            _ => {
                let by = Vector::new(dice.between(-60.0, 60.0), dice.between(-60.0, 60.0));
                Self::Moved(by, several(dice))
            }
        }
    }

    fn draw(&self, renderer: &mut Renderer) {
        let all = |renderer: &mut Renderer, items: &[Self]| {
            for item in items {
                item.draw(renderer);
            }
        };
        match self {
            Self::Shape(shape) => {
                let whole = Rectangle::with_size(Size::new(WIDTH, HEIGHT));
                renderer.with_layer(whole, |renderer| shape.draw(renderer));
            }
            Self::Quad(bounds, color) => renderer.fill_quad(
                Quad {
                    bounds: *bounds,
                    ..Quad::default()
                },
                *color,
            ),
            Self::Group(bounds, group, items) => {
                renderer.with_group(*bounds, group, |renderer| all(renderer, items));
            }
            Self::Clip(bounds, None, items) => {
                renderer.with_layer(*bounds, |renderer| all(renderer, items));
            }
            Self::Clip(bounds, Some(radius), items) => {
                renderer.with_layer_rounded(*bounds, (*radius).into(), |renderer| {
                    all(renderer, items);
                });
            }
            Self::Moved(by, items) => {
                renderer.with_translation(*by, |renderer| all(renderer, items));
            }
        }
    }
}

pub fn scale(seed: u64) -> f32 {
    [1.0, 1.25, 1.5, 2.0][(seed % 4) as usize]
}

pub fn scene(seed: u64) -> Vec<Item> {
    let mut dice = Dice(seed);
    // Every third scene fills many shared textures.
    let (items, most) = if seed.is_multiple_of(3) {
        (60 + dice.below(60), 160.0)
    } else {
        (8 + dice.below(50), 90.0)
    };
    (0..items)
        .map(|_| Item::random(&mut dice, 0, most))
        .collect()
}

pub fn draw(renderer: &mut Renderer, scene: &[Item], scale: f32) -> Vec<u8> {
    let whole = Rectangle::with_size(Size::new(WIDTH, HEIGHT));
    renderer.reset(whole);
    renderer.hint(scale);
    renderer.fill_quad(
        Quad {
            bounds: whole,
            ..Quad::default()
        },
        Color::from_rgb(0.12, 0.13, 0.16),
    );
    for item in scene {
        item.draw(renderer);
    }

    let size = Size::new((WIDTH * scale) as u32, (HEIGHT * scale) as u32);
    renderer.screenshot(&Viewport::with_physical_size(size, scale), Color::WHITE)
}

pub fn renderer() -> Renderer {
    futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter")
}

/// How many pixels differ by more than `levels`, by how much at most, and the first one.
pub fn apart(a: &[u8], b: &[u8], levels: u8, width: u32) -> (usize, u8, Option<(u32, u32)>) {
    assert_eq!(a.len(), b.len());
    let mut found = (0, 0, None);
    for (at, (a, b)) in a.chunks_exact(4).zip(b.chunks_exact(4)).enumerate() {
        let most = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max();
        let most = most.unwrap_or_default();
        found.1 = found.1.max(most);
        if most > levels {
            found.0 += 1;
            let _ = found
                .2
                .get_or_insert((at as u32 % width, at as u32 / width));
        }
    }
    found
}

#[test]
#[ignore = "needs a GPU adapter"]
fn random_scenes_match_groups_drawn_on_their_own() {
    let seeds = std::env::var("SHEET_SEEDS")
        .ok()
        .and_then(|seeds| seeds.parse().ok())
        .unwrap_or(24);
    let (mut shared, mut alone, mut behind) = (renderer(), renderer(), renderer());
    alone.keep_blurs = true;
    // Shapes drawn where they come, not ahead of the frame.
    behind.keep_blurs = true;
    behind.triangle.behind = true;

    let mut wrong = Vec::new();
    for seed in 0..seeds {
        let (scene, scale) = (scene(seed), scale(seed));
        let pixels = draw(&mut shared, &scene, scale);
        for (how, other) in [("alone", &mut alone), ("behind", &mut behind)] {
            let other = draw(other, &scene, scale);
            let (count, most, first) = apart(&pixels, &other, 3, (WIDTH * scale) as u32);
            if count > 0 {
                wrong.push(format!(
                    "seed {seed} {how}: {count} pixels, by {most}, from {first:?}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
