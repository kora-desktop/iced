//! Random scenes of everything a renderer draws, changed a little from frame to frame, drawn
//! again only where they changed and drawn whole: every pixel must match. `DAMAGE_SEEDS` says
//! how many scenes to draw at each scale.
use super::cases::{H, W, all, fill, rect};
use super::{differs, renderer};
use crate::Renderer;
use crate::core::renderer::Quad;
use crate::core::text::editor::{Action, Edit};
use crate::core::text::highlighter::PlainText;
use crate::core::text::{
    Alignment, Editor as _, Ellipsis, LineHeight, Paragraph as _, Renderer as _, Shaping, Text,
    Wrapping,
};
use crate::core::{
    Border, Color, Font, Pixels, Point, Rectangle, Renderer as _, Shadow, Size, Transformation,
    Vector, alignment, font,
};
use crate::graphics::Viewport;
use crate::graphics::text::{Editor, Paragraph, Raw, Renderer as _, cosmic_text, font_system};
use crate::primitive::{self, Renderer as _};

use std::sync::Arc;

/// A small, seeded random source, so a failure repeats.
pub struct Dice(pub u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn pick<T: Copy, const N: usize>(&mut self, of: [T; N]) -> T {
        of[self.below(N)]
    }

    pub fn unit(&mut self) -> f32 {
        self.below(100_000) as f32 / 100_000.0
    }

    fn color(&mut self) -> Color {
        let alpha = self.unit();
        Color::from_rgba(
            self.unit(),
            self.unit(),
            self.unit(),
            self.pick([1.0, 1.0, alpha]),
        )
    }

    fn point(&mut self) -> Point {
        Point::new(self.unit() * W as f32, self.unit() * H as f32)
    }

    fn rect(&mut self) -> Rectangle {
        let at = self.point();
        rect(
            at.x - 10.0,
            at.y - 10.0,
            1.0 + self.unit() * 110.0,
            1.0 + self.unit() * 90.0,
        )
    }

    fn nudge(&mut self) -> Vector {
        Vector::new(self.unit() * 3.0 - 1.5, self.unit() * 3.0 - 1.5)
    }

    fn words(&mut self) -> String {
        // Descenders, stacked accents, colour emoji, right-to-left and joined scripts.
        (0..1 + self.below(4))
            .map(|_| {
                self.pick([
                    "Salt",
                    "jgpqy",
                    "\u{1eaa}\u{c9}\u{c5}",
                    "42",
                    "\u{1f600}",
                    "f\u{fb03}f",
                    "\u{5e9}\u{5dc}\u{5d5}\u{5dd}",
                    "\u{939}\u{93f}\u{928}\u{94d}\u{926}\u{940}",
                    "y\u{323}\u{302}\u{301}",
                    "Keepers",
                    "__|",
                    "two\nlines",
                ])
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// What text is laid out from.
#[derive(Debug, Clone)]
struct Words {
    at: Point,
    words: String,
    bounds: Size,
    size: f32,
    line: f32,
    font: Font,
    align_x: Alignment,
    align_y: alignment::Vertical,
    wrapping: Wrapping,
    spacing: Option<f32>,
    color: Color,
    clip: Option<Rectangle>,
}

impl Words {
    fn random(dice: &mut Dice) -> Self {
        let size = 8.0 + dice.unit() * dice.pick([14.0, 40.0, 90.0]);
        Self {
            at: dice.point(),
            words: dice.words(),
            // Often too small for what it holds.
            bounds: Size::new(
                10.0 + dice.unit() * dice.pick([60.0, 400.0]),
                dice.pick([4.0, size, 200.0]),
            ),
            size,
            line: dice.pick([0.2, 0.7, 1.0, 1.0, 1.3, 2.0]),
            font: Font {
                weight: dice.pick([font::Weight::Normal, font::Weight::Bold]),
                style: dice.pick([font::Style::Normal, font::Style::Italic]),
                family: dice.pick([font::Family::SansSerif, font::Family::Serif]),
                ..Font::DEFAULT
            },
            align_x: dice.pick([Alignment::Left, Alignment::Center, Alignment::Right]),
            align_y: dice.pick([
                alignment::Vertical::Top,
                alignment::Vertical::Center,
                alignment::Vertical::Bottom,
            ]),
            wrapping: dice.pick([Wrapping::None, Wrapping::Word, Wrapping::Glyph]),
            spacing: dice.pick([None, None, Some(-1.5), Some(3.0)]),
            color: dice.color(),
            clip: dice.one_in(4).then(|| dice.rect()),
        }
    }

    fn content<T>(&self, content: T) -> Text<T, Font> {
        Text {
            content,
            bounds: self.bounds,
            size: Pixels(self.size),
            line_height: LineHeight::Relative(self.line),
            font: self.font,
            align_x: self.align_x,
            align_y: self.align_y,
            shaping: Shaping::Advanced,
            wrapping: self.wrapping,
            ellipsis: Ellipsis::default(),
            hint_factor: None,
            letter_spacing: self.spacing,
        }
    }

    fn change(&mut self, dice: &mut Dice) {
        match dice.below(7) {
            0 | 1 => self.words = dice.words(),
            2 => self.size += 0.5,
            3 => self.color = dice.color(),
            4 => self.bounds.width += dice.unit() * 20.0 - 10.0,
            _ => self.at += dice.nudge(),
        }
    }
}

/// The ways a widget draws text.
enum Laid {
    Filled,
    Paragraph(Paragraph),
    /// Two documents, one shown: a program swaps them without a change to either.
    Editors(Box<[Editor; 2]>),
    Raw(Arc<cosmic_text::Buffer>),
}

impl Laid {
    fn out(&mut self, words: &Words) {
        match self {
            Self::Filled => {}
            Self::Paragraph(paragraph) => {
                *paragraph = Paragraph::with_text(words.content(words.words.as_str()));
            }
            Self::Editors(editors) => {
                editors[0] = Editor::with_text(&words.words);
                editors.iter_mut().for_each(|editor| {
                    editor.update(
                        words.bounds,
                        words.font,
                        Pixels(words.size),
                        LineHeight::Relative(words.line),
                        words.wrapping,
                        None,
                        &mut PlainText,
                    );
                });
            }
            Self::Raw(buffer) => {
                let mut fonts = font_system().write().expect("Write font system");
                let mut new = cosmic_text::Buffer::new(
                    fonts.raw(),
                    cosmic_text::Metrics::new(words.size, words.size * words.line),
                );
                new.set_size(fonts.raw(), Some(words.bounds.width), Some(200.0));
                new.set_text(
                    fonts.raw(),
                    &words.words,
                    &cosmic_text::Attrs::new(),
                    cosmic_text::Shaping::Advanced,
                    None,
                );
                new.shape_until_scroll(fonts.raw(), false);
                *buffer = Arc::new(new);
            }
        }
    }
}

/// A pattern drawn by a pipeline of its own, as a `shader` widget does.
#[derive(Debug)]
struct Pattern;

struct Stripes(wgpu::RenderPipeline);

impl primitive::Pipeline for Stripes {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(
                "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
                    return vec4f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
                }
                @fragment fn fs(@builtin(position) at: vec4f) -> @location(0) vec4f {
                    return vec4f(floor(fract(at.xy / 8.0) * 2.0), 0.5, 1.0);
                }"
                .into(),
            ),
        });
        Self(
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: None,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: None,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(format.into())],
                }),
                multiview_mask: None,
                cache: None,
            }),
        )
    }
}

impl primitive::Primitive for Pattern {
    type Pipeline = Stripes;

    fn prepare(
        &self,
        _pipeline: &mut Stripes,
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _bounds: &Rectangle,
        _viewport: &Viewport,
    ) {
    }

    fn draw(&self, pipeline: &Stripes, pass: &mut wgpu::RenderPass<'_>) -> bool {
        pass.set_pipeline(&pipeline.0);
        pass.draw(0..3, 0..1);
        true
    }
}

enum Item {
    Box {
        quad: Quad,
        color: Color,
        to: Option<Color>,
    },
    Words(Words, Laid),
    #[cfg(feature = "image")]
    Picture {
        bounds: Rectangle,
        turn: f32,
        opacity: f32,
        which: usize,
    },
    #[cfg(feature = "geometry")]
    Canvas {
        bounds: Rectangle,
        points: Vec<Point>,
        width: f32,
        color: Color,
        label: Words,
        /// Kept between frames, and drawn anew when it changes.
        kept: Option<crate::geometry::Cache>,
        caches: bool,
    },
    Clip {
        bounds: Rectangle,
        by: Vector,
        scale: f32,
        radius: f32,
        items: Vec<Item>,
    },
    /// A frame with one of these is drawn whole, and so is the next one.
    Blur(Rectangle),
    Shader(Rectangle),
    Group(Rectangle, f32, Vec<Item>),
    Fade(Rectangle, Vec<Item>),
}

#[cfg(feature = "image")]
thread_local! {
    static PICTURES: [crate::core::image::Handle; 2] = {
        let bytes = |len: usize, by: usize| -> Vec<u8> {
            (0..len).map(|i| if i % 4 == 3 { 255 } else { (i * by % 256) as u8 }).collect()
        };
        [
            crate::core::image::Handle::from_rgba(16, 16, bytes(16 * 16 * 4, 37)),
            crate::core::image::Handle::from_rgba(40, 20, bytes(40 * 20 * 4, 11)),
        ]
    };
}

impl Item {
    fn random(dice: &mut Dice, depth: u32) -> Self {
        match dice.below(if depth < 3 { 15 } else { 11 }) {
            0..=2 => Self::Box {
                quad: Quad {
                    bounds: dice.rect(),
                    border: Border {
                        color: dice.color(),
                        width: dice.pick([0.0, 0.0, 1.0, 2.5]),
                        radius: dice.pick([0.0, 0.0, 4.0, 11.3]).into(),
                        ..Border::default()
                    },
                    shadow: Shadow {
                        color: if dice.one_in(2) {
                            Color::TRANSPARENT
                        } else {
                            Color::from_rgba(0.0, 0.0, 0.0, dice.unit())
                        },
                        offset: dice.nudge() * 6.0,
                        blur_radius: dice.unit() * 25.0,
                        spread_radius: dice.unit() * 12.0 - 6.0,
                        inset: dice.one_in(5),
                    },
                    snap: dice.one_in(2),
                    ..Quad::default()
                },
                color: dice.color(),
                to: dice.one_in(3).then(|| dice.color()),
            },
            #[cfg(feature = "image")]
            3 => Self::Picture {
                bounds: dice.rect(),
                turn: if dice.one_in(2) {
                    0.0
                } else {
                    dice.unit() * 3.0
                },
                opacity: if dice.one_in(2) { 1.0 } else { dice.unit() },
                which: dice.below(2),
            },
            #[cfg(feature = "geometry")]
            4 => Self::Canvas {
                bounds: dice.rect(),
                points: (0..4)
                    .map(|_| Point::new(dice.unit() * 120.0 - 10.0, dice.unit() * 100.0 - 10.0))
                    .collect(),
                width: 0.5 + dice.unit() * 6.0,
                color: dice.color(),
                label: Words::random(dice),
                kept: None,
                caches: dice.one_in(2),
            },
            kind @ ..=10 => {
                let words = Words::random(dice);
                let mut laid = match kind {
                    5 | 6 => Laid::Filled,
                    7 | 8 => Laid::Paragraph(Paragraph::new()),
                    9 => Laid::Editors(Box::new([Editor::new(), Editor::with_text(&dice.words())])),
                    _ => Laid::Raw(Arc::new(cosmic_text::Buffer::new_empty(
                        cosmic_text::Metrics::new(1.0, 1.0),
                    ))),
                };
                laid.out(&words);
                Self::Words(words, laid)
            }
            _ => Self::Clip {
                bounds: dice.rect(),
                by: dice.nudge() * 10.0,
                scale: if dice.one_in(3) {
                    0.4 + dice.unit() * 1.4
                } else {
                    1.0
                },
                radius: dice.pick([0.0, 0.0, 9.0]),
                items: Self::some(dice, depth),
            },
        }
    }

    fn some(dice: &mut Dice, depth: u32) -> Vec<Self> {
        (0..1 + dice.below(4))
            .map(|_| Self::random(dice, depth + 1))
            .collect()
    }

    fn effect(dice: &mut Dice) -> Self {
        let area = rect(40.0, 40.0, 100.0 + dice.unit() * 300.0, 200.0);
        match dice.below(4) {
            0 => Self::Blur(area),
            1 => Self::Shader(area),
            2 => Self::Group(area, dice.unit(), Self::some(dice, 2)),
            _ => Self::Fade(area, Self::some(dice, 2)),
        }
    }

    /// Changes one thing about it, as an animation or a script does from frame to frame.
    fn change(&mut self, dice: &mut Dice) {
        match self {
            Self::Box { quad, color, .. } => match dice.below(5) {
                0 => quad.bounds = quad.bounds + dice.nudge(),
                1 => *color = dice.color(),
                2 => quad.shadow.blur_radius = dice.unit() * 25.0,
                3 => quad.shadow.offset += dice.nudge(),
                _ => quad.border.width = dice.unit() * 3.0,
            },
            Self::Words(words, laid) => {
                if let Laid::Editors(editors) = laid
                    && !dice.one_in(3)
                {
                    match dice.below(4) {
                        0 | 1 => editors.swap(0, 1),
                        2 => editors[0].perform(Action::Edit(Edit::Insert('g'))),
                        _ => editors[0].perform(Action::Scroll { lines: 1 }),
                    }
                    return;
                }
                words.change(dice);
                laid.out(words);
            }
            #[cfg(feature = "image")]
            Self::Picture {
                bounds,
                turn,
                opacity,
                which,
            } => match dice.below(4) {
                0 => *bounds = *bounds + dice.nudge(),
                1 => *turn += 0.1,
                2 => *which = 1 - *which,
                _ => *opacity = dice.unit(),
            },
            #[cfg(feature = "geometry")]
            Self::Canvas {
                bounds,
                points,
                color,
                label,
                kept,
                caches,
                ..
            } => {
                match dice.below(4) {
                    0 => points[1] += dice.nudge(),
                    1 => *color = dice.color(),
                    2 => label.change(dice),
                    // Moved as it is.
                    _ => {
                        *bounds = *bounds + dice.nudge();
                        return;
                    }
                }
                *kept = caches.then(|| Self::sketch(points, 2.0, *color, label, kept.take()));
            }
            Self::Clip {
                by, scale, items, ..
            } => match dice.below(4) {
                0 => *by += dice.nudge(),
                1 => *scale = (*scale + 0.013).min(2.0),
                _ => Self::change_one(items, dice),
            },
            Self::Blur(area) | Self::Shader(area) => *area = *area + dice.nudge(),
            Self::Group(_, opacity, _) if dice.one_in(2) => *opacity = dice.unit(),
            Self::Group(_, _, items) | Self::Fade(_, items) => Self::change_one(items, dice),
        }
    }

    fn change_one(items: &mut [Self], dice: &mut Dice) {
        let at = dice.below(items.len());
        items[at].change(dice);
    }

    #[cfg(feature = "geometry")]
    fn frame(points: &[Point], width: f32, color: Color, label: &Words) -> crate::Geometry {
        use crate::graphics::geometry::frame::Backend as _;
        use crate::graphics::geometry::{Path, Stroke};

        let path = Path::new(|path| {
            path.move_to(points[0]);
            path.bezier_curve_to(points[1], points[2], points[3]);
        });
        let mut frame = crate::geometry::Frame::new(Rectangle::with_size(Size::new(600.0, 400.0)));
        frame.fill(
            &path,
            Color {
                a: color.a * 0.4,
                ..color
            },
        );
        frame.stroke(&path, Stroke::default().with_width(width).with_color(color));
        frame.fill_text(crate::graphics::geometry::Text {
            content: label.words.clone(),
            position: points[2],
            max_width: label.bounds.width,
            color: label.color,
            size: Pixels(label.size),
            line_height: LineHeight::Relative(label.line),
            font: label.font,
            align_x: label.align_x,
            align_y: label.align_y,
            shaping: Shaping::Advanced,
            ..crate::graphics::geometry::Text::default()
        });
        frame.into_geometry()
    }

    #[cfg(feature = "geometry")]
    fn sketch(
        points: &[Point],
        width: f32,
        color: Color,
        label: &Words,
        kept: Option<crate::geometry::Cache>,
    ) -> crate::geometry::Cache {
        use crate::graphics::cache::{Cache, Cached as _};

        Self::frame(points, width, color, label).cache(Cache::<()>::new().group(), kept)
    }

    fn draw(&self, r: &mut Renderer) {
        let draw = |items: &[Self], r: &mut Renderer| items.iter().for_each(|item| item.draw(r));

        match self {
            Self::Box { quad, color, to } => match to {
                Some(to) => r.fill_quad(
                    *quad,
                    crate::core::gradient::Linear::new(0.7)
                        .add_stop(0.0, *color)
                        .add_stop(1.0, *to),
                ),
                None => r.fill_quad(*quad, *color),
            },
            Self::Words(words, laid) => {
                let (at, color) = (words.at, words.color);
                let clip = words.clip.unwrap_or_else(all);
                match laid {
                    Laid::Filled => {
                        r.fill_text(words.content(words.words.clone()), at, color, clip);
                    }
                    Laid::Paragraph(paragraph) => r.fill_paragraph(paragraph, at, color, clip),
                    Laid::Editors(editors) => r.fill_editor(&editors[0], at, color, clip),
                    Laid::Raw(buffer) => r.fill_raw(Raw {
                        buffer: Arc::downgrade(buffer),
                        position: at,
                        color,
                        clip_bounds: Rectangle::new(at, words.bounds),
                    }),
                }
            }
            #[cfg(feature = "image")]
            Self::Picture {
                bounds,
                turn,
                opacity,
                which,
            } => {
                use crate::core::image::Renderer as _;
                let handle = PICTURES.with(|pictures| pictures[*which].clone());
                let _ = r.load_image(&handle);
                let mut image = crate::core::Image::new(handle);
                image.rotation = crate::core::Radians(*turn);
                image.opacity = *opacity;
                r.draw_image(image, *bounds, all());
            }
            #[cfg(feature = "geometry")]
            Self::Canvas {
                bounds,
                points,
                width,
                color,
                label,
                kept,
                ..
            } => {
                use crate::graphics::cache::Cached as _;
                use crate::graphics::geometry::Renderer as _;

                let geometry = match kept {
                    Some(kept) => crate::Geometry::load(kept),
                    None => Self::frame(points, *width, *color, label),
                };
                r.with_translation(Vector::new(bounds.x, bounds.y), |r| {
                    r.draw_geometry(geometry);
                });
            }
            Self::Clip {
                bounds,
                by,
                scale,
                radius,
                items,
            } => {
                let inner = |r: &mut Renderer| {
                    r.with_translation(*by, |r| {
                        r.with_transformation(Transformation::scale(*scale), |r| draw(items, r));
                    });
                };
                if *radius > 0.0 {
                    r.with_layer_rounded(*bounds, (*radius).into(), inner);
                } else {
                    r.with_layer(*bounds, inner);
                }
            }
            Self::Blur(area) => {
                r.draw_backdrop_blur(*area, 12.0, [10.0; 4], 0.0, 1.0);
                r.with_post_blur_layer(*area, |r| {
                    fill(r, area.shrink(30.0), Color::from_rgba(1.0, 1.0, 1.0, 0.4));
                });
            }
            Self::Shader(area) => r.with_layer(*area, |r| r.draw_primitive(*area, Pattern)),
            Self::Group(area, opacity, items) => {
                r.with_opacity(*area, *opacity, |r| draw(items, r));
            }
            Self::Fade(area, items) => {
                r.start_gradient_fade(*area, 0, 0.2, 0.8, 0.0);
                draw(items, r);
                r.end_gradient_fade();
            }
        }
    }
}

/// A part may end anywhere: inside a group, between the steps of a blur, before a fade.
#[test]
#[ignore = "needs a GPU adapter"]
fn random_scenes_look_the_same_in_parts() {
    use crate::commands::parts;

    let seeds: u64 = std::env::var("DAMAGE_SEEDS")
        .ok()
        .and_then(|seeds| seeds.parse().ok())
        .unwrap_or(24);
    let (mut renderer, mut whole) = (renderer(), renderer());
    let mut cut = 0;

    for seed in 1..=seeds {
        let mut dice = Dice(seed);
        let scale = dice.pick([1.0, 1.25, 1.5, 2.0]);
        let mut scene: Vec<Item> = (0..5 + dice.below(14))
            .map(|_| Item::random(&mut dice, 0))
            .collect();
        for _ in 0..4 {
            let at = dice.below(scene.len());
            scene.insert(at, Item::effect(&mut dice));
        }
        let size = Size::new((W as f32 * scale) as u32, (H as f32 * scale) as u32);
        let viewport = Viewport::with_physical_size(size, scale);
        let draw = |r: &mut Renderer, most| {
            parts::set_most(Some(most));
            r.reset(all());
            scene.iter().for_each(|item| item.draw(r));
            let pixels = r.screenshot(&viewport, Color::from_rgb(0.2, 0.21, 0.25));
            parts::set_most(None);
            pixels
        };

        let expected = draw(&mut whole, usize::MAX);
        for most in [1, 7] {
            let _ = parts::take();
            let pixels = draw(&mut renderer, most);
            cut += usize::from(parts::take().len() > 1);

            assert!(pixels == expected, "seed {seed} in parts of {most}");
        }
    }

    println!("{cut} frames in parts");
    assert!(cut as u64 > seeds, "too few frames in parts");
    assert_eq!(renderer.engine.health().error_count(), 0);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn random_changes_drawn_again_in_part_match_frames_drawn_whole() {
    let seeds: u64 = std::env::var("DAMAGE_SEEDS")
        .ok()
        .and_then(|seeds| seeds.parse().ok())
        .unwrap_or(3);
    let (mut kept, mut whole) = (renderer(), renderer());
    let (mut frames, mut partial, mut bad) = (0, 0, 0);

    for scale in [
        0.83, 1.0, 1.1, 1.2, 1.25, 1.3333, 1.5, 1.7, 1.75, 2.0, 2.625, 3.0,
    ] {
        for seed in 1..=seeds {
            let mut dice = Dice(seed * 1000 + (scale * 100.0) as u64);
            let mut scene: Vec<Item> = (0..5 + dice.below(14))
                .map(|_| Item::random(&mut dice, 0))
                .collect();
            let ground = dice.one_in(2);
            let effects = dice.one_in(3);
            let mut size = Size::new((W as f32 * scale) as u32 | 1, (H as f32 * scale) as u32);

            for step in 0..16 {
                for _ in 0..if step == 0 { 0 } else { 1 + dice.below(3) } {
                    let at = dice.below(scene.len());
                    match dice.below(24) {
                        0 | 1 => scene.insert(at, Item::random(&mut dice, 0)),
                        2 if scene.len() > 1 => drop(scene.remove(at)),
                        3 => scene.swap(0, at),
                        4 if effects => scene.insert(at, Item::effect(&mut dice)),
                        5 if effects => scene.retain(|item| {
                            !matches!(
                                item,
                                Item::Blur(_) | Item::Shader(_) | Item::Group(..) | Item::Fade(..)
                            )
                        }),
                        // Some frames change nothing.
                        6 => {}
                        7 if dice.one_in(4) => size.width += 3,
                        _ => scene[at].change(&mut dice),
                    }
                }

                let apart = differs(
                    &mut kept,
                    &mut whole,
                    &Viewport::with_physical_size(size, scale),
                    Color::from_rgb(0.2, 0.21, 0.25),
                    |r| {
                        if ground {
                            fill(r, all(), Color::from_rgb(0.96, 0.95, 0.93));
                        }
                        scene.iter().for_each(|item| item.draw(r));
                    },
                );
                frames += 1;
                partial += usize::from(kept.drawn_region.is_some());
                if let Some(apart) = apart {
                    bad += 1;
                    println!("scale {scale} seed {seed} step {step}: {apart}");
                }
            }
        }
    }

    println!("{frames} frames, {partial} drawn again in part, {bad} wrong");
    assert_eq!(bad, 0);
    assert!(partial * 4 > frames, "too few frames were drawn in part");
}
