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
    kept_windows_match(scene, steps, |_| (viewport(scale), background))
}

/// [`kept_frames_match`], in a window whose size, scale and background `window` tells by step.
fn kept_windows_match(
    scene: impl Fn(&mut Renderer, usize),
    steps: impl IntoIterator<Item = usize>,
    window: impl Fn(usize) -> (Viewport, Color),
) -> Vec<Option<Rectangle>> {
    let mut kept = renderer();
    let mut whole = renderer();
    let mut regions = Vec::new();

    for step in steps {
        let (viewport, background) = window(step);
        let logical = Rectangle::with_size(viewport.logical_size());
        let width = viewport.physical_width();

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
            .map(|(index, _)| (index as u32 % width, index as u32 / width))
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

/// A laid-out paragraph draws from its top left corner, however it is aligned.
#[test]
#[ignore = "needs a GPU adapter"]
fn an_aligned_paragraph_that_changes_leaves_nothing_behind() {
    use crate::core::text::Paragraph as _;

    for (align_x, align_y) in [
        (Alignment::Center, alignment::Vertical::Top),
        (Alignment::Right, alignment::Vertical::Center),
        (Alignment::Left, alignment::Vertical::Bottom),
    ] {
        // A renderer holds only a weak reference to a paragraph.
        let alive = std::cell::RefCell::new(Vec::new());
        let regions = kept_frames_match(
            |renderer, step| {
                quad(renderer, screen(), 0.0, Color::WHITE);
                let paragraph = crate::graphics::text::Paragraph::with_text(Text {
                    content: ["$262.75", "$262.83", "$491.06"][step],
                    bounds: Size::new(200.0, 60.0),
                    size: Pixels(40.0),
                    line_height: LineHeight::default(),
                    font: Font::DEFAULT,
                    align_x,
                    align_y,
                    shaping: Shaping::default(),
                    wrapping: Wrapping::None,
                    ellipsis: Ellipsis::default(),
                    hint_factor: None,
                    letter_spacing: None,
                });
                let at = Rectangle::new([150.0, 120.0].into(), Size::new(200.0, 60.0)).anchor(
                    paragraph.min_bounds(),
                    align_x,
                    align_y,
                );
                renderer.fill_paragraph(&paragraph, at, Color::BLACK, screen());
                alive.borrow_mut().push(paragraph);
            },
            [0, 1, 2],
            1.0,
            Color::WHITE,
        );

        assert!(regions[1..].iter().all(partial), "{regions:?}");
    }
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
        Rectangle::new(
            Point::new(
                self.unit() * (WIDTH as f32 - 20.0) - 10.0,
                self.unit() * (HEIGHT as f32 - 20.0) - 10.0,
            ),
            Size::new(4.0 + self.unit() * 120.0, 4.0 + self.unit() * 90.0),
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
        shadow: f32,
    },
    Text {
        at: Point,
        words: &'static str,
    },
    /// Its items clipped to `bounds` and moved by `by`.
    Layer {
        bounds: Rectangle,
        by: Vector,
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
                shadow: [0.0, 0.0, 6.0][dice.below(3) as usize],
            },
            2 => Self::Text {
                at: Point::new(dice.unit() * 300.0, dice.unit() * 280.0),
                words: ["Salt", "Grain 42", "Keepers"][dice.below(3) as usize],
            },
            _ => Self::Layer {
                bounds: dice.rectangle(),
                by: Vector::new(dice.unit() * 6.0 - 3.0, dice.unit() * 6.0 - 3.0),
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
            Self::Text { at, .. } => *at += Vector::new(dice.unit() * 5.0 - 2.5, 1.0),
            Self::Layer { by, items, .. } => {
                if dice.below(2) == 0 {
                    *by += Vector::new(dice.unit() * 2.0 - 1.0, dice.unit() * 2.0 - 1.0);
                } else {
                    let at = dice.below(items.len() as u64) as usize;
                    items[at].mutate(dice);
                }
            }
        }
    }

    fn draw(&self, renderer: &mut Renderer) {
        match self {
            Self::Quad {
                bounds,
                color,
                radius,
                shadow,
            } => renderer.fill_quad(
                Quad {
                    bounds: *bounds,
                    border: Border::default().rounded(*radius),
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
            Self::Text { at, words } => text(renderer, words, *at, Alignment::Default),
            Self::Layer { bounds, by, items } => {
                renderer.with_layer(*bounds, |renderer| {
                    renderer.with_translation(*by, |renderer| {
                        items.iter().for_each(|item| item.draw(renderer));
                    });
                });
            }
        }
    }
}

/// Random scenes, each frame a few random changes from the last, drawn again only where they
/// changed and drawn whole, compared pixel for pixel.
fn random_frames_match(scale: f32) {
    for seed in 1..=12_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut scene: Vec<Item> = (0..4 + dice.below(8))
            .map(|_| Item::random(&mut dice, 0))
            .collect();
        let mut scenes = vec![scene.clone()];
        for _ in 1..12 {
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
            scenes.push(scene.clone());
        }

        let regions = kept_frames_match(
            |renderer, step| scenes[step].iter().for_each(|item| item.draw(renderer)),
            0..scenes.len(),
            scale,
            Color::WHITE,
        );
        assert!(
            regions[1..].iter().any(partial),
            "seed {seed}: no frame was drawn in part: {regions:?}"
        );
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn random_changes_drawn_again_in_part_match_frames_drawn_whole() {
    random_frames_match(1.0);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn random_changes_at_a_fractional_scale_match_frames_drawn_whole() {
    random_frames_match(1.25);
}

/// A card whose shadow reaches far outside `bounds`.
fn card(renderer: &mut Renderer, bounds: Rectangle) {
    renderer.fill_quad(
        Quad {
            bounds,
            border: Border::default().rounded(8.0),
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.5),
                offset: Vector::new(4.0, 6.0),
                blur_radius: 10.0,
                ..Shadow::default()
            },
            ..Quad::default()
        },
        Color::from_rgb(0.9, 0.7, 0.4),
    );
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_moving_cached_layer_leaves_nothing_behind() {
    const KEY: u64 = 7;
    let at = |step: usize| {
        Rectangle::new(
            [40.0 + step as f32 * 13.0, 60.0 + step as f32 * 9.0].into(),
            Size::new(90.0, 60.0),
        )
    };
    let regions = kept_frames_match(
        |renderer, step| {
            page(renderer, step);
            match step {
                // Drawn as it is, then kept as a texture and moved, then drawn as it is again.
                2 => renderer.with_cached_draw(KEY, at(2), |renderer| {
                    renderer.with_layer(screen(), |renderer| card(renderer, at(2)));
                }),
                3..=6 => renderer.draw_cached(KEY, at(step), 1.0 - step as f32 * 0.05),
                _ => renderer.with_layer(screen(), |renderer| card(renderer, at(step))),
            }
        },
        0..11,
        1.0,
        Color::WHITE,
    );

    // The frame that takes the capture is drawn whole, and so is the one after.
    assert_eq!(regions[2..4], [None; 2]);
    assert!(
        partial(&regions[1]) && regions[4..].iter().all(partial),
        "{regions:?}"
    );
}

#[test]
#[ignore = "needs a GPU adapter"]
fn effects_and_window_changes_between_kept_frames_leave_nothing_behind() {
    let popup = Rectangle::new([90.0, 40.0].into(), Size::new(150.0, 110.0));
    let regions = kept_windows_match(
        |renderer, step| {
            page(renderer, step);
            match step {
                3 | 4 => {
                    renderer.draw_backdrop_blur(popup, 12.0, [10.0; 4], 0.0, 1.0);
                    renderer.with_post_blur_layer(popup, |renderer| {
                        quad(renderer, popup, 10.0, Color::from_rgba(1.0, 1.0, 1.0, 0.4));
                    });
                }
                6 | 7 => renderer.with_opacity(popup, 0.3 * (step - 5) as f32, |renderer| {
                    card(renderer, popup);
                    quad(renderer, popup.shrink(20.0), 4.0, Color::BLACK);
                }),
                9 | 10 => renderer.with_layer(screen(), |renderer| card(renderer, popup)),
                _ => {}
            }
        },
        0..20,
        |step| {
            let (size, scale) = match step {
                12 | 13 => (Size::new(WIDTH + 70, HEIGHT - 40), 1.0),
                16 | 17 => (Size::new(WIDTH, HEIGHT), 1.5),
                _ => (Size::new(WIDTH, HEIGHT), 1.0),
            };
            let background = if step < 15 {
                Color::WHITE
            } else {
                Color::BLACK
            };
            (Viewport::with_physical_size(size, scale), background)
        },
    );

    for step in [1, 2, 10, 13, 19] {
        assert!(partial(&regions[step]), "step {step}: {regions:?}");
    }
    for step in [0, 3, 4, 5, 6, 7, 8, 12, 14, 15, 16, 18] {
        assert_eq!(regions[step], None, "step {step}");
    }
}
