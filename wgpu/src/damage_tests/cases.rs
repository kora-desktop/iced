//! Frames that once left pixels behind, and the windows and grounds they are drawn on.
use super::{differs, renderer};
use crate::Renderer;
use crate::core::renderer::Quad;
use crate::core::text::{
    Alignment, Editor as _, Ellipsis, LineHeight, Paragraph as _, Renderer as _, Shaping, Text,
    Wrapping,
};
use crate::core::{
    Border, Color, Font, Pixels, Point, Rectangle, Renderer as _, Shadow, Size, Vector, alignment,
};
use crate::graphics::Viewport;
use crate::graphics::text::{Editor, Paragraph};
use std::cell::RefCell;

pub const W: u32 = 640;
pub const H: u32 = 480;

pub fn all() -> Rectangle {
    Rectangle::with_size(Size::new(4000.0, 4000.0))
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rectangle {
    Rectangle::new(Point::new(x, y), Size::new(w, h))
}

pub fn fill(r: &mut Renderer, b: Rectangle, c: Color) {
    r.fill_quad(
        Quad {
            bounds: b,
            ..Quad::default()
        },
        c,
    );
}

fn content<T>(content: T, bounds: Size, size: f32, line: f32, align_x: Alignment) -> Text<T, Font> {
    Text {
        content,
        bounds,
        size: Pixels(size),
        line_height: LineHeight::Relative(line),
        font: Font::DEFAULT,
        align_x,
        align_y: alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::None,
        ellipsis: Ellipsis::default(),
        hint_factor: None,
        letter_spacing: None,
    }
}

/// Draws the steps kept and whole; tells how many frames differ.
fn check(
    name: &str,
    scene: impl Fn(&mut Renderer, usize),
    steps: impl IntoIterator<Item = usize>,
    window: impl Fn(usize) -> (Viewport, Color),
) -> usize {
    let (mut kept, mut whole) = (renderer(), renderer());
    steps
        .into_iter()
        .filter(|step| {
            let (viewport, background) = window(*step);
            let apart = differs(&mut kept, &mut whole, &viewport, background, |r| {
                scene(r, *step);
            });
            if let Some(apart) = &apart {
                println!("{name}: step {step}: {apart}");
            }
            apart.is_some()
        })
        .count()
}

fn at(scale: f32) -> impl Fn(usize) -> (Viewport, Color) {
    move |_| {
        (
            Viewport::with_physical_size(Size::new(W, H), scale),
            Color::WHITE,
        )
    }
}

/// Text whose descenders reach past a tight line box, over something that changes under it.
#[test]
#[ignore = "needs a GPU adapter"]
fn descenders_stay_over_a_change_below_their_line() {
    let mut bad = 0;
    for (size, line, gap) in [
        (16.0, 1.0, 2.0),
        (16.0, 0.8, 3.0),
        (40.0, 1.0, 4.0),
        (60.0, 0.8, 6.0),
        (100.0, 0.9, 6.0),
        (100.0, 1.0, 5.0),
        (100.0, 0.8, 10.0),
        (100.0, 1.3, 1.0),
    ] {
        for paragraphs in [true, false] {
            let p = Paragraph::with_text(content(
                "gypqj",
                Size::new(500.0, 400.0),
                size,
                line,
                Alignment::Left,
            ));
            let bottom = 100.0 + size * line;
            bad += check(
                &format!("size={size} line={line} gap={gap} paragraph={paragraphs}"),
                |r, step| {
                    fill(r, all(), Color::WHITE);
                    // An underline that changes color just below the line.
                    let c = [
                        Color::from_rgb(0.9, 0.9, 0.5),
                        Color::from_rgb(0.6, 0.9, 0.9),
                    ][step % 2];
                    fill(r, rect(20.0, bottom + gap, 300.0, 6.0), c);
                    if paragraphs {
                        r.fill_paragraph(&p, Point::new(20.0, 100.0), Color::BLACK, all());
                    } else {
                        r.fill_text(
                            content(
                                "gypqj".to_owned(),
                                Size::new(500.0, 400.0),
                                size,
                                line,
                                Alignment::Left,
                            ),
                            Point::new(20.0, 100.0),
                            Color::BLACK,
                            all(),
                        );
                    }
                },
                0..4,
                at(1.0),
            );
        }
    }
    assert_eq!(bad, 0);
}

/// Text with a tight line height that changes.
#[test]
#[ignore = "needs a GPU adapter"]
fn text_on_tight_lines_changes_whole() {
    let mut bad = 0;
    for (size, line) in [
        (16.0, 1.0),
        (16.0, 0.2),
        (40.0, 0.5),
        (100.0, 0.7),
        (100.0, 0.8),
        (100.0, 1.0),
        (250.0, 1.0),
    ] {
        for paragraphs in [true, false] {
            let alive = RefCell::new(Vec::new());
            bad += check(
                &format!("size={size} line={line} paragraph={paragraphs}"),
                |r, step| {
                    fill(r, all(), Color::WHITE);
                    let words = ["\u{c9}gj", "xx", "\u{1eaa}y", "--"][step % 4];
                    if paragraphs {
                        let p = Paragraph::with_text(content(
                            words,
                            Size::new(250.0, 60.0),
                            size,
                            line,
                            Alignment::Left,
                        ));
                        r.fill_paragraph(&p, Point::new(60.0, 120.0), Color::BLACK, all());
                        alive.borrow_mut().push(p);
                    } else {
                        r.fill_text(
                            content(
                                words.to_owned(),
                                Size::new(250.0, 60.0),
                                size,
                                line,
                                Alignment::Left,
                            ),
                            Point::new(60.0, 120.0),
                            Color::BLACK,
                            all(),
                        );
                    }
                },
                0..5,
                at(1.0),
            );
        }
    }
    assert_eq!(bad, 0);
}

/// Text wider than the box it is given, not wrapped, so it runs out of it.
#[test]
#[ignore = "needs a GPU adapter"]
fn text_wider_than_its_box_changes_whole() {
    let mut bad = 0;
    for align in [Alignment::Left, Alignment::Center, Alignment::Right] {
        for paragraphs in [true, false] {
            let alive = RefCell::new(Vec::new());
            bad += check(
                &format!("{align:?} paragraph={paragraphs}"),
                |r, step| {
                    fill(r, all(), Color::WHITE);
                    let words = [
                        "A label that is long 11",
                        "A label that is long 47",
                        "Short",
                    ][step % 3];
                    let t = content(words, Size::new(60.0, 24.0), 18.0, 1.3, align);
                    if paragraphs {
                        let p = Paragraph::with_text(t);
                        r.fill_paragraph(&p, Point::new(300.0, 200.0), Color::BLACK, all());
                        alive.borrow_mut().push(p);
                    } else {
                        r.fill_text(
                            content(words.to_owned(), Size::new(60.0, 24.0), 18.0, 1.3, align),
                            Point::new(300.0, 200.0),
                            Color::BLACK,
                            all(),
                        );
                    }
                },
                0..6,
                at(1.0),
            );
        }
    }
    assert_eq!(bad, 0);
}

/// Two live editors of one size, as two open documents, and paragraphs kept the same way.
#[test]
#[ignore = "needs a GPU adapter"]
fn one_live_text_replaces_another() {
    let editor = |words: &str| {
        let mut e = Editor::with_text(words);
        e.update(
            Size::new(300.0, 80.0),
            Font::DEFAULT,
            Pixels(18.0),
            LineHeight::default(),
            Wrapping::Word,
            None,
            &mut crate::core::text::highlighter::PlainText,
        );
        e
    };
    let editors = [editor("First document"), editor("Second, quite different")];
    let bad = check(
        "editors",
        |r, step| {
            fill(r, all(), Color::WHITE);
            r.fill_editor(
                &editors[step % 2],
                Point::new(50.0, 50.0),
                Color::BLACK,
                all(),
            );
        },
        0..4,
        at(1.0),
    );
    let paragraph = |w| {
        Paragraph::with_text(content(
            w,
            Size::new(200.0, 40.0),
            18.0,
            1.3,
            Alignment::Left,
        ))
    };
    let paragraphs = [paragraph("12:21"), paragraph("21:12")];
    let bad_p = check(
        "paragraphs",
        |r, step| {
            fill(r, all(), Color::WHITE);
            r.fill_paragraph(
                &paragraphs[step % 2],
                Point::new(50.0, 50.0),
                Color::BLACK,
                all(),
            );
        },
        0..4,
        at(1.0),
    );
    assert_eq!((bad, bad_p), (0, 0));
}

/// Raw text, as a terminal draws, in a moved layer.
#[test]
#[ignore = "needs a GPU adapter"]
fn raw_text_changes_where_it_is_moved_to() {
    use crate::graphics::text::{Raw, Renderer as _, cosmic_text, font_system};
    let buffers: Vec<_> = ["First line", "Other text"]
        .iter()
        .map(|words| {
            let mut fonts = font_system().write().unwrap();
            let mut b =
                cosmic_text::Buffer::new(fonts.raw(), cosmic_text::Metrics::new(18.0, 24.0));
            b.set_size(fonts.raw(), Some(200.0), Some(30.0));
            b.set_text(
                fonts.raw(),
                words,
                &cosmic_text::Attrs::new(),
                cosmic_text::Shaping::Advanced,
                None,
            );
            b.shape_until_scroll(fonts.raw(), false);
            std::sync::Arc::new(b)
        })
        .collect();
    let bad = check(
        "raw text under a translation",
        |r, step| {
            fill(r, all(), Color::WHITE);
            r.with_translation(Vector::new(150.0, 200.0), |r| {
                r.fill_raw(Raw {
                    buffer: std::sync::Arc::downgrade(&buffers[step % 2]),
                    position: Point::new(10.0, 10.0),
                    color: Color::BLACK,
                    clip_bounds: rect(10.0, 10.0, 200.0, 30.0),
                });
            });
        },
        0..4,
        at(1.0),
    );
    assert_eq!(bad, 0);
}

/// A window, as `present` draws it: into a texture that can be copied onto.
pub struct Window {
    chain: Vec<wgpu::Texture>,
    next: usize,
}

impl Window {
    pub fn new(r: &Renderer, size: Size<u32>, format: wgpu::TextureFormat, images: usize) -> Self {
        let chain = (0..images)
            .map(|_| {
                r.engine.device.create_texture(&wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d {
                        width: size.width,
                        height: size.height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::COPY_SRC
                        | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
            })
            .collect();
        Self { chain, next: 0 }
    }

    /// The frame presented, read back; `None` when it is dropped before it is submitted, as
    /// `present` does when memory ran out.
    pub fn present(
        &mut self,
        r: &mut Renderer,
        v: &Viewport,
        background: Color,
        dropped: bool,
    ) -> Option<Vec<u8>> {
        let texture = self.chain[self.next % self.chain.len()].clone();
        self.next += 1;
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let commands = r.encode(Some(background), &view, &texture, v);
        if dropped {
            drop(commands);
            r.release_memory();
            return None;
        }
        let _ = r.engine.queue.submit([commands]);
        Some(read(r, &texture))
    }
}

fn read(r: &Renderer, texture: &wgpu::Texture) -> Vec<u8> {
    let size = texture.size();
    let row = (size.width * 4).next_multiple_of(256);
    let buffer = r.engine.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row * size.height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = r
        .engine
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        size,
    );
    let index = r.engine.queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    let _ = r.engine.device.poll(wgpu::PollType::Wait {
        submission_index: index,
        timeout: None,
    });
    let mapped = buffer.slice(..).get_mapped_range().unwrap();
    mapped
        .chunks(row as usize)
        .flat_map(|line| line[..(size.width * 4) as usize].to_vec())
        .collect()
}

fn clock(r: &mut Renderer, step: usize) {
    fill(r, all(), Color::WHITE);
    fill(
        r,
        rect(40.0 + step as f32 * 20.0, 40.0, 30.0, 30.0),
        Color::from_rgb(0.8, 0.2, 0.1),
    );
}

/// A frame that was encoded and dropped, then the same scene again, as the window loop retries.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_dropped_frame_is_drawn_again() {
    let mut kept = renderer();
    let mut whole = renderer();
    let v = Viewport::with_physical_size(Size::new(W, H), 1.0);
    let format = kept.engine.format;
    let mut window = Window::new(&kept, Size::new(W, H), format, 3);
    let mut bad = Vec::new();
    for (frame, (step, dropped)) in [
        (0, false),
        (1, false),
        (2, true),
        (2, false),
        (2, false),
        (3, false),
    ]
    .into_iter()
    .enumerate()
    {
        kept.reset(Rectangle::with_size(v.logical_size()));
        clock(&mut kept, step);
        let shown = window.present(&mut kept, &v, Color::WHITE, dropped);
        whole.reset(Rectangle::with_size(v.logical_size()));
        clock(&mut whole, step);
        let mut other = Window::new(&whole, Size::new(W, H), format, 1);
        whole.history = None;
        whole.kept = None;
        let expected = other.present(&mut whole, &v, Color::WHITE, false).unwrap();
        if let Some(shown) = shown {
            let wrong = shown
                .chunks(4)
                .zip(expected.chunks(4))
                .filter(|(a, b)| a != b)
                .count();
            if wrong > 0 {
                bad.push((frame, step, wrong));
            }
        }
    }
    assert!(bad.is_empty(), "wrong (frame, step, pixels): {bad:?}");
}

/// Swapchains of one to four images, windows that share a renderer, resizes, formats.
#[test]
#[ignore = "needs a GPU adapter"]
fn windows_share_a_renderer() {
    let mut total = 0;
    for images in 1..=4 {
        let mut kept = renderer();
        let format = kept.engine.format;
        let sizes = [Size::new(W, H), Size::new(W, H), Size::new(501, 333)];
        let mut windows: Vec<_> = sizes
            .iter()
            .map(|s| Window::new(&kept, *s, format, images))
            .collect();
        let mut bad = 0;
        for frame in 0..40 {
            // The windows show different things at different times.
            let w = [0, 0, 1, 0, 1, 1, 2, 2, 0, 2][frame % 10];
            let scale = if frame >= 30 { 1.5 } else { 1.0 };
            let v = Viewport::with_physical_size(sizes[w], scale);
            let draw = |r: &mut Renderer| {
                r.reset(Rectangle::with_size(v.logical_size()));
                clock(r, frame % 7 + w);
                fill(
                    r,
                    rect(200.0, 100.0 + w as f32 * 30.0, 50.0, 20.0),
                    Color::from_rgba(0.1, 0.2, 0.9, 0.5),
                );
            };
            // A headless frame in between, as a screenshot or a capture takes.
            if frame % 9 == 8 {
                draw(&mut kept);
                let _ = kept.screenshot_kept(&v, Color::WHITE);
            }
            if frame % 11 == 10 {
                draw(&mut kept);
                let _ = kept.screenshot(&v, Color::WHITE);
            }
            draw(&mut kept);
            let shown = windows[w]
                .present(&mut kept, &v, Color::WHITE, false)
                .unwrap();
            let mut whole = renderer();
            let mut other = Window::new(&whole, sizes[w], format, 1);
            draw(&mut whole);
            let expected = other.present(&mut whole, &v, Color::WHITE, false).unwrap();
            bad += usize::from(shown != expected);
        }
        total += bad;
    }
    assert_eq!(total, 0);
}

/// Transparent windows, opaque ones without a ground, and a layer that covers part of the frame.
#[test]
#[ignore = "needs a GPU adapter"]
fn frames_on_any_ground_match() {
    let mut bad = 0;
    let backgrounds = [
        ("transparent", Color::TRANSPARENT),
        ("half", Color::from_rgba(0.2, 0.3, 0.4, 0.5)),
        ("odd", Color::from_rgb(0.1234, 0.4567, 0.7891)),
        ("dark", Color::from_rgb(0.0123, 0.0021, 0.0309)),
    ];
    for (name, background) in backgrounds {
        for scale in [1.0, 1.1, 1.3, 1.75] {
            for ground in [false, true] {
                bad += check(
                    &format!("{name} scale={scale} ground={ground}"),
                    |r, step| {
                        if ground {
                            // A window's rounded body inside its shadow.
                            r.fill_quad(
                                Quad {
                                    bounds: rect(20.3, 20.7, 300.4, 200.2),
                                    border: Border {
                                        radius: 12.0.into(),
                                        width: 1.0,
                                        color: Color::BLACK,
                                        ..Border::default()
                                    },
                                    shadow: Shadow {
                                        color: Color::from_rgba(0.0, 0.0, 0.0, 0.4),
                                        offset: Vector::new(0.0, 8.0),
                                        blur_radius: 24.0,
                                        ..Shadow::default()
                                    },
                                    ..Quad::default()
                                },
                                Color::from_rgb(0.93, 0.94, 0.96),
                            );
                        }
                        // At the corners of the frame too, where the last pixels may be cut.
                        let (w, h) = (W as f32 / scale, H as f32 / scale);
                        let c = Color::from_rgba(0.9, 0.1, 0.3, 0.2 + 0.1 * step as f32);
                        fill(r, rect(w - 30.0 - step as f32, h - 20.0, 40.0, 40.0), c);
                        fill(r, rect(60.0 + step as f32 * 0.37, 60.0, 40.0, 10.0), c);
                    },
                    0..6,
                    move |_| {
                        (
                            Viewport::with_physical_size(Size::new(W + 1, H + 1), scale),
                            background,
                        )
                    },
                );
            }
        }
    }
    assert_eq!(bad, 0);
}

/// Solid grounds, cleared when drawn whole and shaded when drawn in part: every level of every
/// channel, the colors halfway to the next level, and random ones.
#[test]
#[ignore = "needs a GPU adapter"]
fn grounds_of_any_color_match() {
    let random = std::env::var("DAMAGE_COLORS")
        .ok()
        .and_then(|colors| colors.parse().ok())
        .unwrap_or(200);
    let mut dice = super::random::Dice(77);
    // An odd factor takes each level once, so the channels hold different ones.
    let colors: Vec<_> = [0.0, 0.5]
        .into_iter()
        .flat_map(|off| (0..256).map(move |level| (off, level)))
        .map(|(off, level)| {
            let channel = |level: u32| ((level % 256) as f32 + off).min(255.0) / 255.0;
            Color::from_rgb(
                channel(level),
                channel(level * 37 + 11),
                channel(level * 91 + 128),
            )
        })
        .chain((0..random).map(|_| Color::from_rgb(dice.unit(), dice.unit(), dice.unit())))
        .collect();
    // Small frames do not show it on AMD.
    let v = Viewport::with_physical_size(Size::new(W, H), 1.0);
    let (mut kept, mut whole) = (renderer(), renderer());
    let (mut wrong, mut off) = (Vec::new(), Vec::new());

    for ground in [true, false] {
        for color in &colors {
            let background = if ground { Color::WHITE } else { *color };
            let draw = |r: &mut Renderer, step: usize| {
                r.reset(Rectangle::with_size(v.logical_size()));
                if ground {
                    fill(r, all(), *color);
                }
                let x = 40.0 + step as f32;
                fill(r, rect(x, 40.0, 60.0, 60.0), Color::BLACK);
                r.fill_quad(
                    Quad {
                        bounds: rect(x, 160.0, 60.0, 60.0),
                        border: Border::default().rounded(8.0),
                        shadow: Shadow {
                            color: Color::BLACK,
                            blur_radius: 10.0,
                            ..Shadow::default()
                        },
                        ..Quad::default()
                    },
                    Color::from_rgba(1.0, 1.0, 1.0, 0.5),
                );
            };
            kept.forget_frame();
            draw(&mut kept, 0);
            let _ = kept.screenshot_kept(&v, background);
            draw(&mut kept, 1);
            let shown = kept.screenshot_kept(&v, background);
            assert!(kept.drawn_region.is_some(), "it is drawn in part");
            draw(&mut whole, 1);
            if shown != whole.screenshot(&v, background) {
                wrong.push(*color);
            }
            let nearest = [color.r, color.g, color.b]
                .iter()
                .zip(&shown)
                .all(|(exact, shown)| (exact * 255.0 - f32::from(*shown)).abs() < 0.51);
            if !nearest {
                off.push(*color);
            }
        }
    }
    println!("{} grounds, {} wrong", colors.len() * 2, wrong.len());
    assert!(wrong.is_empty(), "{} wrong, {:?}", wrong.len(), wrong[0]);
    assert!(off.is_empty(), "{} off, {:?}", off.len(), off[0]);
}

/// The same words in two boxes of one size, laid out another way in each, where only the second
/// is drawn again.
#[test]
#[ignore = "needs a GPU adapter"]
fn the_same_words_keep_their_own_layout() {
    let words = |(wrapping, ellipsis)| Text {
        wrapping,
        ellipsis,
        ..content(
            "Some words that wrap".to_owned(),
            Size::new(120.0, 60.0),
            30.0,
            1.0,
            Alignment::Left,
        )
    };
    let mut bad = Vec::new();
    for (first, second) in [
        (
            (Wrapping::None, Ellipsis::None),
            (Wrapping::Word, Ellipsis::None),
        ),
        (
            (Wrapping::None, Ellipsis::None),
            (Wrapping::None, Ellipsis::End),
        ),
        (
            (Wrapping::None, Ellipsis::Start),
            (Wrapping::None, Ellipsis::End),
        ),
    ] {
        let name = format!("{first:?} then {second:?}");
        let wrong = check(
            &name,
            |r, step| {
                fill(r, all(), Color::WHITE);
                let x = 40.0 + step.saturating_sub(1) as f32 * 20.0;
                fill(
                    r,
                    rect(x, 310.0, 50.0, 50.0),
                    Color::from_rgb(0.8, 0.9, 1.0),
                );
                for (y, layout) in [(100.0, first), (300.0, second)] {
                    // Layers apart, so that the first is not laid out with the second.
                    r.with_layer(rect(0.0, y - 20.0, 600.0, 160.0), |r| {
                        let at = Point::new(40.0, y);
                        r.fill_text(words(layout), at, Color::BLACK, all());
                    });
                }
            },
            0..6,
            at(1.0),
        );
        if wrong > 0 {
            bad.push(name);
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// Text the atlas had no room for shows up once there is, though nothing about it changed.
#[test]
#[ignore = "needs a GPU adapter"]
fn text_left_out_of_a_full_atlas_comes_back() {
    let glyphs: String = ('!'..='~').collect();
    let regions = super::kept_windows_match(
        |r, step| {
            fill(r, all(), Color::WHITE);
            if step == 0 {
                for size in 0..8 {
                    r.fill_text(
                        content(
                            glyphs.clone(),
                            Size::new(f32::INFINITY, 2000.0),
                            1000.0 + size as f32 * 50.0,
                            1.0,
                            Alignment::Left,
                        ),
                        Point::new(300.0, 0.0),
                        Color::BLACK,
                        rect(300.0, 0.0, 300.0, 480.0),
                    );
                }
            }
            r.fill_text(
                content(
                    "Left out".to_owned(),
                    Size::new(200.0, 60.0),
                    30.0,
                    1.2,
                    Alignment::Left,
                ),
                Point::new(20.0, 100.0),
                Color::BLACK,
                all(),
            );
        },
        0..3,
        at(1.0),
    );

    assert_eq!(regions[1], None, "the atlas was full");
    assert!(regions[2].is_some(), "and is not any more");
}

/// The text atlas grows and drops glyphs while most of the page is not drawn again.
#[test]
#[ignore = "needs a GPU adapter"]
fn text_survives_a_busy_atlas() {
    let p: Vec<_> = (0..12)
        .map(|i| {
            Paragraph::with_text(content(
                "Kept text Qg",
                Size::new(300.0, 60.0),
                12.0 + i as f32,
                1.2,
                Alignment::Left,
            ))
        })
        .collect();
    let bad = check(
        "atlas",
        |r, step| {
            fill(r, all(), Color::WHITE);
            for (i, p) in p.iter().enumerate() {
                r.fill_paragraph(
                    p,
                    Point::new(10.0, 10.0 + 36.0 * i as f32),
                    Color::BLACK,
                    all(),
                );
            }
            // New glyphs every frame, big ones too.
            let words: String = (0..6)
                .map(|i| char::from_u32(0x21 + (step as u32 * 7 + i * 13) % 90).unwrap())
                .collect();
            let size = 20.0 + (step as f32 * 17.3) % 150.0;
            r.with_layer(rect(330.0, 100.0, 300.0, 200.0), |r| {
                r.fill_text(
                    content(words, Size::new(300.0, 200.0), size, 1.2, Alignment::Left),
                    Point::new(330.0, 100.0),
                    Color::BLACK,
                    all(),
                );
            });
            // Then each kept line changes place, so it is drawn again with what the atlas holds.
            fill(
                r,
                rect(5.0, 10.0 + 36.0 * (step % 12) as f32, 4.0, 30.0),
                Color::from_rgb(0.2, 0.4, (step % 5) as f32 / 5.0),
            );
            fill(
                r,
                rect(10.0, 10.0 + 36.0 * (step % 12) as f32, 200.0, 30.0),
                Color::from_rgba(0.2, 0.4, 0.5, 0.2),
            );
        },
        0..150,
        at(1.0),
    );
    assert_eq!(bad, 0);
}

/// A picture that decodes after the frames that first show it.
#[cfg(feature = "image")]
#[test]
#[ignore = "needs a GPU adapter"]
fn a_picture_that_arrives_late_is_drawn() {
    use crate::core::image::{Handle, Renderer as _};

    let pixels: Vec<u8> = (0..2000 * 1500 * 4).map(|i| (i % 251) as u8 | 3).collect();
    let picture = Handle::from_rgba(2000, 1500, pixels);
    let v = Viewport::with_physical_size(Size::new(W, H), 1.0);
    let mut kept = renderer();
    let format = kept.engine.format;
    let mut window = Window::new(&kept, Size::new(W, H), format, 3);
    let draw = |r: &mut Renderer, picture: Option<&Handle>| {
        r.reset(Rectangle::with_size(v.logical_size()));
        fill(r, all(), Color::WHITE);
        if let Some(picture) = picture {
            r.draw_image(
                crate::core::Image::new(picture.clone()),
                rect(60.0, 50.0, 200.0, 150.0),
                all(),
            );
        }
    };

    draw(&mut kept, Some(&picture));
    let _ = window.present(&mut kept, &v, Color::WHITE, false).unwrap();
    let loaded = kept.load_image(&picture).expect("the picture decodes");
    draw(&mut kept, Some(&picture));
    let late = window.present(&mut kept, &v, Color::WHITE, false).unwrap();

    kept.forget_frame();
    draw(&mut kept, Some(&picture));
    let expected = window.present(&mut kept, &v, Color::WHITE, false).unwrap();
    assert!(late.iter().any(|byte| *byte != 255), "it is drawn");
    assert!(late == expected, "the frame after it loaded shows it");
    drop(loaded);

    draw(&mut kept, None);
    let gone = window.present(&mut kept, &v, Color::WHITE, false).unwrap();
    assert!(gone.iter().all(|byte| *byte == 255), "and it goes");
}

/// Frames drawn while a thread still builds the pipelines they are the first to need, as after
/// a window's first frame: each waits for its own and is drawn whole or in part as any other.
#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "needs a GPU adapter"]
fn frames_match_while_the_pipelines_are_built() {
    let scene = |r: &mut Renderer, step: usize| {
        fill(r, all(), Color::WHITE);
        fill(r, rect(20.0, 20.0, 60.0, 40.0), Color::BLACK);

        // Plain at first, so a later frame is the first to need each pipeline.
        let card = Quad {
            bounds: rect(120.0 + step as f32, 60.0, 90.0, 60.0),
            ..Quad::default()
        };
        let card = match step {
            0 => card,
            _ => Quad {
                border: Border::default().rounded(8.0),
                shadow: Shadow {
                    color: Color::BLACK,
                    blur_radius: 12.0,
                    ..Shadow::default()
                },
                ..card
            },
        };
        r.fill_quad(card, Color::from_rgb(0.2, 0.5, 0.9));

        if step > 1 {
            r.with_layer(rect(300.0, 50.0, 80.0, 100.0), |r| {
                r.fill_quad(
                    Quad {
                        bounds: rect(300.0, 60.0, 80.0, 60.0 + step as f32),
                        ..Quad::default()
                    },
                    crate::core::gradient::Linear::new(0.7)
                        .add_stop(0.0, Color::BLACK)
                        .add_stop(1.0, Color::WHITE),
                );
            });
        }
        // Drawn whole, and so is the one after it.
        if step == 3 {
            r.with_opacity(all(), 0.5, |r| r.fill_quad(card, Color::BLACK));
        }
    };
    let (viewport, background) = at(1.0)(0);
    let mut whole = renderer();

    for _ in 0..4 {
        let mut kept = renderer();
        let mut warming = None;

        for step in 0..7 {
            let apart = differs(&mut kept, &mut whole, &viewport, background, |r| {
                scene(r, step);
            });
            assert!(
                apart.is_none(),
                "step {step}: {}",
                apart.unwrap_or_default()
            );
            assert_eq!(
                kept.drawn_region.is_some(),
                ![0, 3, 4].contains(&step),
                "step {step}"
            );

            if step == 0 {
                warming = kept.engine.presented();
                assert!(warming.is_some() || cfg!(any(target_os = "android", target_os = "ios")));
            }
        }
        if let Some(warming) = warming {
            warming.join().expect("the pipelines build");
        }
    }
}
