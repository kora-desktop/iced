//! Captured content drawn again where it has moved: the same pixels as drawing the content
//! there, and no trail left behind when only the damage is drawn.
//! They draw on a GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored cached_tests` on a machine with one.
use crate::Renderer;
use crate::core::border::Radius;
use crate::core::renderer::{BackdropFilter, Headless, Quad};
use crate::core::text::{self, Editor as _, Paragraph as _, Renderer as _};
use crate::core::{
    Border, Color, Font, Pixels, Point, Rectangle, Renderer as _, Shadow, Size, Transformation,
    Vector, alignment,
};
use crate::graphics::Viewport;
use crate::graphics::text::{Editor, Paragraph};

const WIDTH: u32 = 400;
const HEIGHT: u32 = 320;
const KEY: u64 = 7;
const SCALES: [f32; 5] = [1.0, 1.25, 1.5, 2.0, 2.67];

fn rectangle(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
    Rectangle::new(Point::new(x, y), Size::new(width, height))
}

/// What the captured content fills.
fn page() -> Rectangle {
    rectangle(20.0, 16.0, 80.0, 64.0)
}

fn renderer() -> Renderer {
    futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter")
}

fn viewport(scale_factor: f32) -> Viewport {
    Viewport::with_physical_size(
        Size::new(
            (WIDTH as f32 * scale_factor) as u32,
            (HEIGHT as f32 * scale_factor) as u32,
        ),
        scale_factor,
    )
}

fn start(renderer: &mut Renderer, scale_factor: f32) {
    renderer.reset(rectangle(0.0, 0.0, WIDTH as f32, HEIGHT as f32));
    renderer.hint(scale_factor);
}

/// A frame drawn whole.
fn frame(renderer: &mut Renderer, scale_factor: f32, draw: impl FnOnce(&mut Renderer)) -> Vec<u8> {
    start(renderer, scale_factor);
    draw(renderer);
    renderer.screenshot(&viewport(scale_factor), Color::WHITE)
}

fn fill(renderer: &mut Renderer, bounds: Rectangle, radius: f32, color: Color) {
    renderer.fill_quad(
        Quad {
            bounds,
            border: Border::default().rounded(radius),
            ..Quad::default()
        },
        color,
    );
}

/// A backdrop with edges, so content left behind or missing shows.
fn backdrop(renderer: &mut Renderer) {
    for column in 0..16 {
        let x = column as f32 * 10.0;
        let shade = if column % 2 == 0 { 0.2 } else { 0.8 };
        fill(
            renderer,
            rectangle(x, 0.0, 10.0, HEIGHT as f32),
            0.0,
            Color::from_rgb(shade, 1.0 - shade, 0.5),
        );
    }
}

fn shadow(blur: f32) -> Shadow {
    Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.8),
        offset: Vector::new(3.0, 5.0),
        blur_radius: blur,
        ..Shadow::default()
    }
}

/// A page with a shadow of its own and a card that casts one inside it.
fn content(renderer: &mut Renderer) {
    fill(
        renderer,
        page().shrink(8.0),
        6.0,
        Color::from_rgb(0.9, 0.9, 1.0),
    );
    renderer.fill_quad(
        Quad {
            bounds: rectangle(40.0, 32.0, 24.0, 20.0),
            border: Border::default().rounded(4.0),
            shadow: shadow(6.0),
            ..Quad::default()
        },
        Color::from_rgb(0.8, 0.1, 0.1),
    );
    renderer.with_layer(rectangle(70.0, 30.0, 10.0, 40.0), |renderer| {
        fill(
            renderer,
            rectangle(66.0, 34.0, 30.0, 10.0),
            0.0,
            Color::from_rgba(0.0, 0.4, 0.0, 0.5),
        );
    });
}

fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let at = ((y * WIDTH + x) * 4) as usize;
    [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
}

fn assert_same(a: &[u8], b: &[u8], what: &str) {
    assert_eq!(a.len(), b.len(), "{what}");
    let differ = a
        .chunks_exact(4)
        .zip(b.chunks_exact(4))
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(differ, 0, "{what}: {differ} pixels differ");
}

/// Drawn over one another in 8 bits, then over the frame, content is off by rounding.
fn assert_close(a: &[u8], b: &[u8], what: &str) {
    assert_eq!(a.len(), b.len(), "{what}");
    let furthest = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(
        furthest.is_some_and(|by| by <= 2),
        "{what}: {furthest:?} apart"
    );
}

/// One frame of a page that slides, grows, fades and is clipped to rounded corners, over a
/// shadow that reaches outside it.
fn moving(renderer: &mut Renderer, step: usize) {
    let at = step as f32;
    let by = Transformation::translate(at * 3.3 - 12.0, at * 1.7 - 6.0)
        * Transformation::scale(0.8 + at * 0.03);

    backdrop(renderer);
    renderer.with_transformation(by, |renderer| {
        renderer.fill_quad(
            Quad {
                bounds: page(),
                border: Border::default().rounded(10.0),
                shadow: shadow(12.0),
                ..Quad::default()
            },
            Color::from_rgb(0.3, 0.3, 0.9),
        );
        renderer.with_layer_rounded(page(), Radius::from(10.0), |renderer| {
            if renderer.is_cached(KEY) {
                renderer.draw_cached(KEY, page(), 1.0 - at * 0.05);
            } else {
                renderer.with_cached_draw(KEY, page(), content);
            }
        });
    });
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_moving_layer_with_a_shadow_leaves_no_trail() {
    for scale_factor in SCALES {
        let mut partial = renderer();
        let mut whole = renderer();
        let mut parts = 0;

        // There and back, with a frame held still.
        for step in [0, 1, 2, 3, 4, 8, 8, 7, 5, 2, 0] {
            start(&mut partial, scale_factor);
            moving(&mut partial, step);
            let pixels = partial.screenshot_kept(&viewport(scale_factor), Color::WHITE);
            parts += usize::from(partial.drawn_region.is_some());

            assert_same(
                &pixels,
                &frame(&mut whole, scale_factor, |r| moving(r, step)),
                &format!("step {step} at {scale_factor}"),
            );
        }

        // The first frame after the capture still draws all of it.
        assert!(parts >= 9, "{parts} frames drawn in part at {scale_factor}");
    }
}

/// A GPU shades pixels two by two: a part that starts on an odd column can draw its edge a
/// level off.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_moving_layer_that_starts_on_an_odd_column_matches_a_whole_frame() {
    for scale_factor in SCALES {
        for zoom in [1.0, 1.1] {
            let draw = |renderer: &mut Renderer, column: f32| {
                let by = Transformation::translate(column / scale_factor, column / scale_factor)
                    * Transformation::scale(zoom)
                    * Transformation::translate(-page().x, -page().y);
                backdrop(renderer);
                renderer.with_transformation(by, |renderer| {
                    if renderer.is_cached(KEY) {
                        renderer.draw_cached(KEY, page(), 0.7);
                    } else {
                        renderer.with_cached_draw(KEY, page(), content);
                    }
                });
            };
            let mut partial = renderer();
            let mut whole = renderer();
            let mut parts = 0;

            for column in [41.0, 43.0, 49.0, 50.0, 51.0, 41.0] {
                start(&mut partial, scale_factor);
                draw(&mut partial, column);
                let pixels = partial.screenshot_kept(&viewport(scale_factor), Color::WHITE);
                parts += usize::from(partial.drawn_region.is_some());

                assert_same(
                    &pixels,
                    &frame(&mut whole, scale_factor, |r| draw(r, column)),
                    &format!("column {column} at {scale_factor}, zoomed {zoom}"),
                );
            }
            assert!(parts >= 4, "{parts} frames drawn in part at {scale_factor}");
        }
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_moving_layer_is_drawn_in_the_frames_own_pass() {
    let mut cached = renderer();
    let _ = frame(&mut cached, 1.0, |r| moving(r, 0));
    let _ = crate::pass_tests::take();
    let _ = frame(&mut cached, 1.0, |r| moving(r, 1));
    assert_eq!(crate::pass_tests::take(), 1);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_capture_moved_by_whole_pixels_is_the_content_drawn_there() {
    for (scale_factor, by) in [(1.0, 17.0), (2.0, -8.5), (1.25, 8.0)] {
        let by = Vector::new(by, 8.0);
        let mut cached = renderer();
        let plain = frame(&mut cached, scale_factor, |r| {
            backdrop(r);
            content(r);
        });
        let captured = frame(&mut cached, scale_factor, |r| {
            backdrop(r);
            r.with_cached_draw(KEY, page(), content);
        });
        assert_same(&captured, &plain, "capturing changes nothing");

        let moved = frame(&mut cached, scale_factor, |r| {
            backdrop(r);
            r.with_translation(by, |r| r.draw_cached(KEY, page(), 1.0));
        });
        let drawn = frame(&mut renderer(), scale_factor, |r| {
            backdrop(r);
            r.with_translation(by, content);
        });
        assert_close(&moved, &drawn, &format!("moved at {scale_factor}"));
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_capture_taken_outside_the_window_is_whole() {
    let mut cached = renderer();
    let first = frame(&mut cached, 1.0, |r| {
        r.with_translation(Vector::new(-(WIDTH as f32), 0.0), |r| {
            r.with_cached_draw(KEY, page(), content);
        });
    });
    assert!(first.iter().all(|value| *value == 255), "nothing shows yet");

    let there = frame(&mut cached, 1.0, |r| r.draw_cached(KEY, page(), 1.0));
    let drawn = frame(&mut renderer(), 1.0, content);
    assert_close(&there, &drawn, "the content drawn there");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_capture_scales_about_its_transformation_and_keeps_its_colours() {
    let red = Color::from_rgb(1.0, 0.0, 0.0);
    let mut cached = renderer();
    // Captured while drawn at a quarter, it is still as sharp as at full size.
    let quarter = Transformation::translate(40.0, 30.0) * Transformation::scale(0.25);
    let draw = |r: &mut Renderer| {
        fill(r, page(), 0.0, red);
        fill(r, rectangle(59.0, 16.0, 2.0, 64.0), 0.0, Color::BLACK);
    };
    let small = frame(&mut cached, 1.0, |r| {
        r.with_transformation(quarter, |r| r.with_cached_draw(KEY, page(), draw));
    });
    // The page lands on 45..65 by 34..50.
    assert_eq!(pixel(&small, 50, 40), [255, 0, 0, 255]);
    assert_eq!(pixel(&small, 43, 40), [255; 4]);
    assert_eq!(pixel(&small, 67, 40), [255; 4]);

    let full = frame(&mut cached, 1.0, |r| r.draw_cached(KEY, page(), 1.0));
    assert_eq!(pixel(&full, 58, 40), [255, 0, 0, 255]);
    assert_eq!(pixel(&full, 59, 40), [0, 0, 0, 255]);
    assert_eq!(pixel(&full, 61, 40), [255, 0, 0, 255]);

    let faded = frame(&mut cached, 1.0, |r| r.draw_cached(KEY, page(), 0.5));
    let half = frame(&mut cached, 1.0, |r| {
        fill(r, page(), 0.0, Color { a: 0.5, ..red });
    });
    for (faded, half) in pixel(&faded, 40, 40).into_iter().zip(pixel(&half, 40, 40)) {
        assert!(faded.abs_diff(half) <= 2, "{faded} for {half}");
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_rounded_layer_cuts_the_corners_of_a_capture() {
    let mut cached = renderer();
    let draw = |r: &mut Renderer| fill(r, page(), 0.0, Color::BLACK);
    let _ = frame(&mut cached, 1.0, |r| r.with_cached_draw(KEY, page(), draw));
    let clipped = frame(&mut cached, 1.0, |r| {
        r.with_translation(Vector::new(10.0, 10.0), |r| {
            r.with_layer_rounded(page(), Radius::from(16.0), |r| {
                r.draw_cached(KEY, page(), 1.0);
            });
        });
    });
    assert_eq!(pixel(&clipped, 31, 27), [255; 4], "corner");
    assert_eq!(pixel(&clipped, 70, 27), [0, 0, 0, 255], "edge");
    assert_eq!(pixel(&clipped, 31, 60), [0, 0, 0, 255], "side");
}

fn line(content: &str) -> text::Text<&str, Font> {
    text::Text {
        content,
        bounds: Size::new(80.0, 40.0),
        size: Pixels(16.0),
        line_height: text::LineHeight::default(),
        font: Font::DEFAULT,
        align_x: text::Alignment::Default,
        align_y: alignment::Vertical::Top,
        shaping: text::Shaping::Basic,
        wrapping: text::Wrapping::default(),
        ellipsis: text::Ellipsis::None,
        hint_factor: None,
        letter_spacing: None,
    }
}

/// A number aligned in the page, alone: damage around anything else could cover for it.
struct Label {
    number: &'static str,
    align_x: text::Alignment,
    /// Laid out by a widget, or plain text when `None`.
    paragraph: Option<Paragraph>,
}

impl Label {
    fn new(step: usize, align_x: text::Alignment, laid_out: bool) -> Self {
        let number = ["8", "1111", "90210", "7"][step % 4];
        Self {
            number,
            align_x,
            paragraph: laid_out.then(|| {
                Paragraph::with_text(text::Text {
                    align_x,
                    ..line(number)
                })
            }),
        }
    }

    fn draw(&self, renderer: &mut Renderer) {
        let anchor = |size: Size| page().anchor(size, self.align_x, alignment::Vertical::Top);
        if let Some(paragraph) = &self.paragraph {
            let at = anchor(paragraph.min_bounds());
            renderer.fill_paragraph(paragraph, at, Color::BLACK, page());
        } else {
            let text = text::Text {
                align_x: self.align_x,
                ..line("").with_content(self.number.to_owned())
            };
            renderer.fill_text(text, anchor(Size::ZERO), Color::BLACK, page());
        }
    }
}

/// Content that changes each step: captured twice in a row, in place and moved, then drawn from the
/// capture, further on and larger.
fn changing(renderer: &mut Renderer, step: usize, draw: impl Fn(&mut Renderer)) {
    let moves = (step / 3 + usize::from(step % 6 != 1 && !step.is_multiple_of(3))) as f32;
    let by = Transformation::translate(moves * 3.5, moves * 2.5)
        * Transformation::scale([1.0, 1.0, 1.1, 1.1, 1.2, 1.3, 0.8, 0.8, 0.9][step % 9]);

    backdrop(renderer);
    renderer.with_transformation(by, |renderer| {
        if step % 3 < 2 {
            renderer.with_cached_draw(KEY, page(), &draw);
        } else {
            renderer.draw_cached(KEY, page(), 1.0);
        }
    });
}

#[test]
#[ignore = "needs a GPU adapter"]
fn aligned_text_that_changes_in_a_moving_layer_leaves_no_trail() {
    let alignments = [
        text::Alignment::Left,
        text::Alignment::Center,
        text::Alignment::Right,
    ];
    for scale_factor in SCALES {
        for align_x in alignments {
            for laid_out in [true, false] {
                let mut partial = renderer();
                let mut whole = renderer();

                for step in 0..18 {
                    let label = Label::new(step, align_x, laid_out);
                    start(&mut partial, scale_factor);
                    changing(&mut partial, step, |r| label.draw(r));
                    let pixels = partial.screenshot_kept(&viewport(scale_factor), Color::WHITE);
                    assert_same(
                        &pixels,
                        &frame(&mut whole, scale_factor, |r| {
                            changing(r, step, |r| label.draw(r));
                        }),
                        &format!(
                            "{align_x:?}, laid out: {laid_out}, step {step} at {scale_factor}"
                        ),
                    );
                }
            }
        }
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_capture_holds_meshes_and_fades() {
    use crate::core::renderer::Renderer as _;
    use crate::graphics::color;
    use crate::graphics::mesh::{self, Indexed, Mesh, SolidVertex2D};

    let draw = |r: &mut Renderer| {
        fill(r, page(), 0.0, Color::from_rgb(0.2, 0.5, 0.9));
        let corner = |x: f32, y: f32| SolidVertex2D {
            position: [x, y],
            color: color::pack(Color::BLACK),
        };
        mesh::Renderer::draw_mesh(
            r,
            Mesh::Solid {
                buffers: Indexed {
                    vertices: vec![corner(30.0, 20.0), corner(90.0, 20.0), corner(60.0, 40.0)],
                    indices: vec![0, 1, 2],
                },
                transformation: Transformation::IDENTITY,
                clip_bounds: page(),
            },
        );
        r.with_gradient_fade(rectangle(20.0, 40.0, 80.0, 40.0), 0, 0.2, 0.8, 0.0, |r| {
            fill(r, rectangle(20.0, 40.0, 80.0, 40.0), 0.0, Color::BLACK);
        });
    };

    let drawn = frame(&mut renderer(), 1.0, |r| {
        backdrop(r);
        draw(r);
    });
    for outside in [0.0, WIDTH as f32] {
        let mut cached = renderer();
        let _ = frame(&mut cached, 1.0, |r| {
            r.with_translation(Vector::new(outside, 0.0), |r| {
                r.with_cached_draw(KEY, page(), draw);
            });
        });
        let again = frame(&mut cached, 1.0, |r| {
            backdrop(r);
            r.draw_cached(KEY, page(), 1.0);
        });
        assert_close(&again, &drawn, &format!("captured {outside} away"));
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_capture_is_freed_after_a_frame_without_it() {
    let mut cached = renderer();
    assert!(!cached.is_cached(KEY));
    let _ = frame(&mut cached, 1.0, |r| {
        r.with_cached_draw(KEY, page(), content);
    });
    let _ = frame(&mut cached, 1.0, |r| {
        assert!(r.is_cached(KEY));
        r.draw_cached(KEY, page(), 1.0);
    });
    let _ = frame(&mut cached, 1.0, |r| assert!(r.is_cached(KEY)));
    let _ = frame(&mut cached, 1.0, |r| assert!(!r.is_cached(KEY)));
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_kept_capture_outlives_the_frames_that_do_not_draw_it() {
    let mut cached = renderer();
    let _ = frame(&mut cached, 1.0, |r| {
        r.with_cached_draw(KEY, page(), content);
    });
    for _ in 0..3 {
        let _ = frame(&mut cached, 1.0, |r| {
            content(r);
            r.keep_cached(KEY);
        });
    }
    let kept = frame(&mut cached, 1.0, |r| {
        assert!(r.is_cached(KEY));
        r.draw_cached(KEY, page(), 1.0);
    });
    let drawn = frame(&mut renderer(), 1.0, content);
    let furthest = kept.iter().zip(&drawn).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(furthest.is_some_and(|by| by <= 2), "{furthest:?} apart");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_capture_replaced_in_a_frame_is_still_drawn_where_it_was() {
    let green = Color::from_rgb(0.0, 1.0, 0.0);
    let mut cached = renderer();
    let _ = frame(&mut cached, 1.0, |r| {
        r.with_cached_draw(KEY, page(), |r| fill(r, page(), 0.0, green));
    });
    let both = frame(&mut cached, 1.0, |r| {
        r.draw_cached(KEY, page() + Vector::new(50.0, 30.0), 1.0);
        r.with_cached_draw(KEY, page(), |r| fill(r, page(), 0.0, Color::BLACK));
    });
    assert_eq!(pixel(&both, 140, 100), [0, 255, 0, 255]);
    assert_eq!(pixel(&both, 40, 40), [0, 0, 0, 255]);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn content_the_window_cuts_is_drawn_as_it_is_and_captured_whole() {
    let tall = rectangle(20.0, 16.0, 80.0, 400.0);
    let small = Transformation::translate(30.0, 20.0) * Transformation::scale(0.6);
    let label = Paragraph::with_text(line("Sharp"));
    for scale_factor in SCALES {
        for (bounds, by) in [
            (tall, Transformation::IDENTITY),
            (page(), Transformation::translate(-40.3, 0.0)),
            (page(), small),
        ] {
            let draw = |r: &mut Renderer| {
                fill(r, bounds, 8.0, Color::from_rgb(0.9, 0.9, 1.0));
                r.fill_paragraph(&label, Point::new(30.0, 30.0), Color::BLACK, bounds);
            };
            let mut cached = renderer();
            let mut plain = renderer();
            for _ in 0..2 {
                assert_same(
                    &frame(&mut cached, scale_factor, |r| {
                        r.with_transformation(by, |r| r.with_cached_draw(KEY, bounds, draw));
                    }),
                    &frame(&mut plain, scale_factor, |r| {
                        r.with_transformation(by, draw)
                    }),
                    &format!("{bounds:?} under {by:?} at {scale_factor}"),
                );
                assert!(cached.is_cached(KEY));
            }
        }
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn the_history_does_not_keep_textures() {
    let mut cached = renderer();
    let _ = part(&mut cached, 1.0, |r| {
        r.with_cached_draw(KEY, page(), content);
    });
    let _ = part(&mut cached, 1.0, |r| r.draw_cached(KEY, page(), 1.0));
    let texture = cached
        .layers
        .as_slice()
        .iter()
        .find_map(|layer| layer.cached.as_ref())
        .expect("the capture is placed")
        .content
        .clone();
    assert!(texture.upgrade().is_some());

    // The last frame before the window goes idle.
    let _ = part(&mut cached, 1.0, content);
    assert!(texture.upgrade().is_none());
}

/// A capture holds the text it was taken with, next to the one the widget changed.
#[test]
#[ignore = "needs a GPU adapter"]
fn an_editor_that_changed_since_its_capture_is_drawn_again() {
    let update = |editor: &mut Editor| {
        editor.update(
            Size::new(70.0, 30.0),
            Font::DEFAULT,
            Pixels(16.0),
            text::LineHeight::default(),
            text::Wrapping::default(),
            None,
            &mut text::highlighter::PlainText,
        );
    };
    let mut partial = renderer();
    let mut full = renderer();
    let mut editor = Editor::with_text("typed");
    update(&mut editor);

    // The frame after a capture is drawn whole, and the one after that in part.
    for step in 0..4 {
        if step == 3 {
            editor.perform(text::editor::Action::Edit(text::editor::Edit::Insert('W')));
            update(&mut editor);
        }
        let draw = |r: &mut Renderer| {
            let text = |r: &mut Renderer| {
                r.fill_editor(&editor, Point::new(24.0, 50.0), Color::BLACK, page());
            };
            backdrop(r);
            if step == 0 {
                r.with_cached_draw(KEY, page(), text);
            } else {
                r.keep_cached(KEY);
                r.with_layer(page(), text);
            }
        };
        assert_same(
            &part(&mut partial, 1.0, draw),
            &frame(&mut full, 1.0, draw),
            &format!("step {step}"),
        );
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn groups_in_a_capture_are_drawn_as_groups() {
    let faded = |r: &mut Renderer| {
        r.with_opacity(page(), 0.5, |r| {
            fill(r, page(), 0.0, Color::BLACK);
            fill(r, page().shrink(10.0), 0.0, Color::from_rgb(1.0, 0.0, 0.0));
        });
    };
    let mut cached = renderer();
    let plain = frame(&mut cached, 1.0, |r| {
        backdrop(r);
        faded(r);
    });
    let captured = frame(&mut cached, 1.0, |r| {
        backdrop(r);
        r.with_cached_draw(KEY, page(), faded);
    });
    assert_same(&captured, &plain, "capturing changes nothing");
    let again = frame(&mut cached, 1.0, |r| {
        backdrop(r);
        r.draw_cached(KEY, page(), 1.0);
    });
    assert_close(&again, &plain, "the content drawn there");
}

/// Strokes reach past their path, by half their width and further at square ends and corners.
#[cfg(feature = "geometry")]
#[test]
#[ignore = "needs a GPU adapter"]
fn strokes_that_change_in_a_moving_layer_leave_no_trail() {
    use crate::graphics::geometry::frame::Backend as _;
    use crate::graphics::geometry::{LineCap, LineJoin, Path, Renderer as _, Stroke};

    // A corner of about 34 degrees, and a slanted line.
    let corner = |step: usize| {
        Path::new(|path| {
            path.move_to(Point::new(36.0, 32.0));
            path.line_to(Point::new(64.0 - (step % 3) as f32 * 6.0, 40.0));
            path.line_to(Point::new(36.0, 48.0));
        })
    };
    let line = |step: usize| {
        Path::line(
            Point::new(36.0, 30.0),
            Point::new(80.0 - (step % 3) as f32 * 9.0, 60.0),
        )
    };
    let paths: [(&str, &dyn Fn(usize) -> Path); 2] = [("corner", &corner), ("line", &line)];

    for scale_factor in SCALES {
        for (name, path) in paths {
            for (line_join, line_cap) in [
                (LineJoin::Miter, LineCap::Butt),
                (LineJoin::Miter, LineCap::Square),
                (LineJoin::Round, LineCap::Round),
                (LineJoin::Bevel, LineCap::Square),
            ] {
                let mut partial = renderer();
                let mut whole = renderer();
                for step in 0..12 {
                    let draw = |renderer: &mut Renderer| {
                        let mut frame = renderer.new_frame(page());
                        let stroke = Stroke {
                            width: 10.0,
                            line_join,
                            line_cap,
                            ..Stroke::default()
                        };
                        frame.stroke(&path(step), stroke);
                        renderer.draw_geometry(frame.into_geometry());
                    };
                    start(&mut partial, scale_factor);
                    changing(&mut partial, step, draw);
                    assert_same(
                        &partial.screenshot_kept(&viewport(scale_factor), Color::WHITE),
                        &frame(&mut whole, scale_factor, |r| changing(r, step, draw)),
                        &format!(
                            "{name}, {line_join:?}, {line_cap:?}, step {step} at {scale_factor}"
                        ),
                    );
                }
            }
        }
    }
}

/// A see-through page with a glass header, or the same without the glass.
fn panel(renderer: &mut Renderer, blurs: bool) {
    fill(
        renderer,
        rectangle(20.0, 40.0, 80.0, 40.0),
        0.0,
        Color::from_rgba(0.9, 0.9, 1.0, 0.6),
    );
    let header = rectangle(24.0, 20.0, 70.0, 30.0);
    if blurs {
        renderer.draw_backdrop_filter(BackdropFilter {
            bounds: header,
            radius: 6.0,
            border_radius: [0.0; 4],
            fade_direction: 0,
            fade_start: 1.0,
            fade_end: 1.0,
            saturation: 1.0,
            software: true,
            snap: true,
        });
    }
    renderer.start_post_blur_layer(header);
    fill(
        renderer,
        rectangle(30.0, 26.0, 20.0, 10.0),
        0.0,
        Color::from_rgb(0.8, 0.1, 0.1),
    );
    renderer.end_post_blur_layer();
}

/// A transition: content comes in from outside the window, small, and comes to rest.
fn glide(renderer: &mut Renderer, step: usize, draw: impl FnOnce(&mut Renderer)) {
    let left = 6.0 - step.min(6) as f32;
    let by = Transformation::translate(left * -9.0, left * 2.0)
        * Transformation::scale(1.0 - left * 0.05);
    backdrop(renderer);
    renderer.with_transformation(by, |renderer| renderer.with_layer(page(), draw));
}

/// Returns whether it was drawn from a capture.
fn gliding(renderer: &mut Renderer, step: usize, blurs: bool) -> bool {
    let captured = renderer.is_cached(KEY);
    glide(renderer, step, |renderer| {
        if captured {
            renderer.draw_cached(KEY, page(), 1.0);
        } else {
            renderer.with_cached_draw(KEY, page(), |renderer| panel(renderer, blurs));
        }
    });
    captured
}

#[test]
#[ignore = "needs a GPU adapter"]
fn glass_is_live_for_the_whole_transition_and_the_rest_is_captured() {
    for blurs in [true, false] {
        let mut partial = renderer();
        let mut live = renderer();
        // In, at rest, and out again.
        for (index, step) in [0, 1, 2, 3, 4, 5, 6, 6, 6, 5, 3, 1].into_iter().enumerate() {
            start(&mut partial, 1.0);
            let captured = gliding(&mut partial, step, blurs);
            let pixels = partial.screenshot_kept(&viewport(1.0), Color::WHITE);
            let live = frame(&mut live, 1.0, |r| glide(r, step, |r| panel(r, blurs)));

            assert_eq!(captured, !blurs && index > 0, "step {step}, glass {blurs}");
            if blurs {
                assert_same(&pixels, &live, &format!("glass, step {step}"));
            }
        }
    }
}

/// What was left behind is drawn as it was at rest, not as it came in.
#[test]
#[ignore = "needs a GPU adapter"]
fn glass_at_rest_is_captured_again() {
    let mut renderer = renderer();
    let mut glass = |step: usize, color: Color| {
        let _ = frame(&mut renderer, 1.0, |r| {
            glide(r, step, |r| {
                r.with_cached_draw(KEY, page(), |r| {
                    panel(r, true);
                    fill(r, rectangle(60.0, 60.0, 20.0, 10.0), 0.0, color);
                });
            });
        });
    };
    let (red, blue) = (
        Color::from_rgb(1.0, 0.0, 0.0),
        Color::from_rgb(0.0, 0.0, 1.0),
    );
    glass(0, red);
    glass(6, red);
    glass(6, blue);

    let gone = frame(&mut renderer, 1.0, |r| r.draw_cached(KEY, page(), 1.0));
    assert_eq!(pixel(&gone, 70, 65), [0, 0, 255, 255]);
}

/// A frame drawn only where it changed.
fn part(renderer: &mut Renderer, scale_factor: f32, draw: impl FnOnce(&mut Renderer)) -> Vec<u8> {
    start(renderer, scale_factor);
    draw(renderer);
    renderer.screenshot_kept(&viewport(scale_factor), Color::WHITE)
}

/// Lines whose glyphs reach past the box of the text, above, below or beside it.
fn overflowing() -> Vec<Paragraph> {
    let italic = Font {
        style: crate::core::font::Style::Italic,
        ..Font::DEFAULT
    };
    [
        ("Ågjpq", Font::DEFAULT, 0.4),
        ("fWjf", italic, 0.5),
        ("A\u{302}\u{301}\u{30a}g\u{323}\u{324}", Font::DEFAULT, 0.6),
        ("g🎉j", Font::DEFAULT, 0.4),
    ]
    .into_iter()
    .map(|(content, font, line_height)| {
        Paragraph::with_text(text::Text {
            font,
            size: Pixels(22.0),
            line_height: text::LineHeight::Relative(line_height),
            shaping: text::Shaping::Advanced,
            ..line(content)
        })
    })
    .collect()
}

fn overflow(renderer: &mut Renderer, paragraph: &Paragraph) {
    renderer.fill_paragraph(paragraph, Point::new(40.0, 42.0), Color::BLACK, page());
}

#[test]
#[ignore = "needs a GPU adapter"]
fn glyphs_past_the_box_of_their_text_move_with_the_layer() {
    for (index, paragraph) in overflowing().iter().enumerate() {
        let bounds = Rectangle::new(Point::new(40.0, 42.0), paragraph.min_bounds());
        let drawn = frame(&mut renderer(), 1.0, |r| overflow(r, paragraph));
        let past = (0..HEIGHT)
            .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
            .filter(|(x, y)| {
                !bounds
                    .expand(1.0)
                    .contains(Point::new(*x as f32, *y as f32))
            })
            .any(|(x, y)| pixel(&drawn, x, y)[0] < 128);
        assert!(past, "text {index} reaches past its box");

        for scale_factor in SCALES {
            let mut partial = renderer();
            let mut full = renderer();
            for step in [0, 1, 2, 4, 4, 1] {
                let at = step as f32;
                let by = Transformation::translate(at * 4.0, at * 3.0)
                    * Transformation::scale(1.0 + (step % 2) as f32 * 0.15);
                let draw = |renderer: &mut Renderer| {
                    backdrop(renderer);
                    renderer.with_transformation(by, |renderer| {
                        if renderer.is_cached(KEY) {
                            renderer.draw_cached(KEY, page(), 1.0);
                        } else {
                            renderer.with_cached_draw(KEY, page(), |r| overflow(r, paragraph));
                        }
                    });
                };
                assert_same(
                    &part(&mut partial, scale_factor, draw),
                    &frame(&mut full, scale_factor, draw),
                    &format!("text {index}, step {step} at {scale_factor}"),
                );
            }
        }

        // The capture holds all of it.
        let mut captured = renderer();
        let live = frame(&mut captured, 1.0, |r| {
            r.with_cached_draw(KEY, page(), |r| overflow(r, paragraph));
        });
        let placed = frame(&mut captured, 1.0, |r| r.draw_cached(KEY, page(), 1.0));
        let furthest = live.iter().zip(&placed).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(
            furthest.is_some_and(|by| by <= 2),
            "text {index}: {furthest:?} apart"
        );
    }
}

/// Captured on its own each time, with other text in boxes of the same size.
#[test]
#[ignore = "needs a GPU adapter"]
fn layers_and_text_that_swap_show_the_new_ones() {
    let editor = |content: &str| {
        let mut editor = Editor::with_text(content);
        editor.update(
            Size::new(60.0, 20.0),
            Font::DEFAULT,
            Pixels(16.0),
            text::LineHeight::default(),
            text::Wrapping::default(),
            None,
            &mut text::highlighter::PlainText,
        );
        editor
    };
    let editors = [editor("first"), editor("other")];
    let places = [Point::new(24.0, 20.0), Point::new(24.0, 50.0)];

    let mut partial = renderer();
    let mut full = renderer();
    let mut seen = Vec::new();
    for step in 0..6 {
        let draw = |renderer: &mut Renderer| {
            backdrop(renderer);
            renderer.with_transformation(Transformation::scale(0.8), |renderer| {
                renderer.with_cached_draw(KEY, page(), |renderer| {
                    for (index, editor) in editors.iter().enumerate() {
                        let at = places[(index + step) % 2];
                        renderer.fill_editor(editor, at, Color::BLACK, page());
                    }
                });
            });
        };
        let pixels = part(&mut partial, 1.0, draw);
        assert_same(
            &pixels,
            &frame(&mut full, 1.0, draw),
            &format!("editors, step {step}"),
        );
        seen.push(pixels);
    }
    assert!(seen[0] != seen[1], "the text swaps places");

    let layers = |renderer: &mut Renderer, step: usize| {
        backdrop(renderer);
        for index in 0..2 {
            let key = KEY + index as u64;
            let color = [Color::BLACK, Color::WHITE][index];
            let by = Transformation::translate(((index + step) % 2) as f32 * 70.0 - 20.0, 0.0)
                * Transformation::scale(0.7);
            renderer.with_transformation(by, |renderer| {
                if renderer.is_cached(key) {
                    renderer.draw_cached(key, page(), 1.0);
                } else {
                    renderer.with_cached_draw(key, page(), |r| fill(r, page(), 8.0, color));
                }
            });
        }
    };
    for step in 0..6 {
        assert_same(
            &part(&mut partial, 1.0, |r| layers(r, step)),
            &frame(&mut full, 1.0, |r| layers(r, step)),
            &format!("layers, step {step}"),
        );
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_frame_after_one_that_was_never_drawn_is_whole() {
    for undrawn in [0, 1, 4] {
        let mut partial = renderer();
        let mut full = renderer();
        for step in 0..8 {
            if step == undrawn {
                start(&mut partial, 1.0);
                moving(&mut partial, step + 1);
            }
            assert_same(
                &part(&mut partial, 1.0, |r| moving(r, step)),
                &frame(&mut full, 1.0, |r| moving(r, step)),
                &format!("step {step}, after the frame at {undrawn} was not drawn"),
            );
        }
    }
}

/// A page turned by a group around its capture.
#[cfg(feature = "css")]
#[test]
#[ignore = "needs a GPU adapter"]
fn a_turned_layer_leaves_no_trail() {
    use crate::core::renderer::Group;
    use crate::core::{Matrix, Radians};

    let paragraph = &overflowing()[1];
    let mut partial = renderer();
    let mut full = renderer();
    for step in 0..6 {
        let draw = |renderer: &mut Renderer| {
            backdrop(renderer);
            let group = Group {
                transform: Matrix::rotate(Radians(step as f32 * 0.3)),
                ..Group::default()
            };
            renderer.with_group(page(), &group, |renderer| {
                if renderer.is_cached(KEY) {
                    renderer.draw_cached(KEY, page(), 1.0);
                } else {
                    renderer.with_cached_draw(KEY, page(), |renderer| {
                        content(renderer);
                        overflow(renderer, paragraph);
                    });
                }
            });
        };
        assert_same(
            &part(&mut partial, 1.0, draw),
            &frame(&mut full, 1.0, draw),
            &format!("step {step}"),
        );
    }
}

/// Out of memory, a texture may hold nothing: it is not drawn from again.
#[test]
#[ignore = "needs a GPU adapter"]
fn captures_are_taken_again_after_the_gpu_ran_out_of_memory() {
    let mut partial = renderer();
    let mut full = renderer();
    for step in 0..6 {
        if step == 3 {
            partial.release_memory();
            assert!(!partial.is_cached(KEY));
        }
        // The window's history goes with the memory.
        let pixels = if step == 3 {
            frame(&mut partial, 1.0, |r| moving(r, step))
        } else {
            part(&mut partial, 1.0, |r| moving(r, step))
        };
        let whole = frame(&mut full, 1.0, |r| moving(r, step));
        // Taken again, it is drawn in its full opacity.
        if step == 3 {
            assert!(partial.is_cached(KEY));
        } else {
            assert_same(&pixels, &whole, &format!("step {step}"));
        }
    }
}
