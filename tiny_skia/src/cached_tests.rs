//! Captured content drawn again where it has moved: the same pixels as drawing the content
//! there, and no trail left behind when only the damage is drawn.
use crate::core::border::Radius;
use crate::core::renderer::{BackdropFilter, Headless as _, Quad};
use crate::core::text::{self, Editor as _, Paragraph as _, Renderer as _};
use crate::core::{
    Border, Color, Font, Pixels, Point, Rectangle, Renderer as _, Shadow, Size, Transformation,
    Vector, alignment,
};
use crate::graphics::text::{Editor, Paragraph};
use crate::{Layer, Renderer};

const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;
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
    Renderer::new(Font::DEFAULT, Pixels(16.0))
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

fn screenshot(renderer: &mut Renderer, scale_factor: f32) -> Vec<u8> {
    renderer.screenshot(
        Size::new(
            (WIDTH as f32 * scale_factor) as u32,
            (HEIGHT as f32 * scale_factor) as u32,
        ),
        scale_factor,
        Color::WHITE,
    )
}

fn frame(renderer: &mut Renderer, scale_factor: f32, draw: impl FnOnce(&mut Renderer)) -> Vec<u8> {
    renderer.reset(rectangle(0.0, 0.0, WIDTH as f32, HEIGHT as f32));
    draw(renderer);
    screenshot(renderer, scale_factor)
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
fn a_moving_layer_with_a_shadow_leaves_no_trail() {
    for scale_factor in SCALES {
        let mut partial = renderer();
        let mut whole = renderer();

        // There and back, with a frame held still.
        for step in [0, 1, 2, 3, 4, 8, 8, 7, 5, 2, 0] {
            whole.shot = None;
            assert_same(
                &frame(&mut partial, scale_factor, |r| moving(r, step)),
                &frame(&mut whole, scale_factor, |r| moving(r, step)),
                &format!("step {step} at {scale_factor}"),
            );
        }
    }
}

/// The damage of the layer cuts the boxes under it, whose sides fall between two pixels.
#[test]
fn a_moving_layer_redraws_boxes_between_pixels_as_they_were() {
    let frame_at = |renderer: &mut Renderer, step: usize| {
        let blue = Color::from_rgb8(0x67, 0x71, 0xF3);
        for (bounds, radius, width) in [
            (rectangle(5.5, 7.5, 141.0, 99.5), 12.0, 0.0),
            (rectangle(12.5, 14.5, 99.5, 70.0), 8.0, 1.0),
            (rectangle(60.75, 40.25, 88.5, 60.5), 8.0, 1.5),
            (rectangle(30.5, 50.5, 24.5, 24.5), 0.0, 1.0),
        ] {
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border::default().rounded(radius).width(width).color(blue),
                    snap: false,
                    ..Quad::default()
                },
                Color::from_rgba(1.0, 1.0, 1.0, 0.7),
            );
        }

        let at = step as f32;
        let by = Transformation::translate(at * 4.3 - 14.0, at * 2.1 - 8.0);
        renderer.with_transformation(by, |renderer| {
            renderer.with_layer_rounded(page(), Radius::from(10.0), |renderer| {
                if renderer.is_cached(KEY) {
                    renderer.draw_cached(KEY, page(), 0.6);
                } else {
                    renderer.with_cached_draw(KEY, page(), content);
                }
            });
        });
    };

    for scale_factor in [1.25, 1.5, 1.75] {
        let mut partial = renderer();
        let mut whole = renderer();

        for step in [0, 1, 2, 3, 4, 6, 9, 12, 12, 10, 7, 3, 0] {
            whole.shot = None;
            assert_same(
                &frame(&mut partial, scale_factor, |r| frame_at(r, step)),
                &frame(&mut whole, scale_factor, |r| frame_at(r, step)),
                &format!("step {step} at {scale_factor}"),
            );
        }
    }
}

#[test]
fn a_moving_layer_damages_where_it_was_and_where_it_is() {
    let layers = |renderer: &mut Renderer, by: Transformation| -> Vec<Layer> {
        renderer.reset(rectangle(0.0, 0.0, WIDTH as f32, HEIGHT as f32));
        renderer.with_transformation(by, |renderer| renderer.draw_cached(KEY, page(), 1.0));
        renderer.layers().to_vec()
    };
    let mut renderer = renderer();
    let _ = frame(&mut renderer, 1.0, |renderer| {
        renderer.with_cached_draw(KEY, page(), content);
    });
    let from = layers(&mut renderer, Transformation::translate(5.0, 0.0));
    let grown = Transformation::translate(20.0, 4.0) * Transformation::scale(1.25);
    let to = layers(&mut renderer, grown);

    let damage: Vec<_> = from
        .iter()
        .zip(&to)
        .flat_map(|(from, to)| Layer::damage(from, to))
        .collect();
    assert_eq!(damage.len(), 2, "{damage:?}");
    for bounds in [page() + Vector::new(5.0, 0.0), page() * grown] {
        assert!(
            damage.iter().any(|damage| bounds.is_within(damage)
                && damage.area() < bounds.expand(4.0).area()),
            "{bounds:?} in {damage:?}"
        );
    }

    let still: usize = to
        .iter()
        .zip(&to)
        .map(|(from, to)| Layer::damage(from, to).len())
        .sum();
    assert_eq!(still, 0);
}

#[test]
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
        let furthest = moved
            .iter()
            .zip(&drawn)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        // Drawn over one another in 8 bits, then over the frame: off by rounding.
        assert!(furthest <= 2, "{furthest} apart at {scale_factor}");
    }
}

#[test]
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
    let furthest = there.iter().zip(&drawn).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(furthest.is_some_and(|by| by <= 2), "{furthest:?} apart");
}

#[test]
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
    let [red, green, ..] = pixel(&faded, 40, 40);
    assert_eq!(red, 255);
    assert!((126..=129).contains(&green), "{green}");
}

#[test]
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
                    whole.shot = None;
                    assert_same(
                        &frame(&mut partial, scale_factor, |r| {
                            changing(r, step, |r| label.draw(r));
                        }),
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
fn a_capture_keeps_the_text_of_widgets_that_are_gone() {
    let mut cached = renderer();
    let paragraph = Paragraph::with_text(line("gone"));
    let mut editor = Editor::with_text("typed");
    let draw = |r: &mut Renderer, paragraph: &Paragraph, editor: &Editor| {
        r.fill_paragraph(paragraph, Point::new(24.0, 20.0), Color::BLACK, page());
        r.fill_editor(editor, Point::new(24.0, 50.0), Color::BLACK, page());
    };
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
    update(&mut editor);

    let drawn = frame(&mut cached, 1.0, |r| {
        r.with_cached_draw(KEY, page(), |r| draw(r, &paragraph, &editor));
    });
    assert!(drawn.iter().any(|value| *value < 100), "text shows");

    // Typing while a capture holds the text changes the editor and not the capture.
    editor.perform(text::editor::Action::SelectAll);
    editor.perform(text::editor::Action::Edit(text::editor::Edit::Insert('x')));
    assert_eq!(editor.buffer().lines[0].text(), "x");
    drop(paragraph);
    drop(editor);

    let kept = frame(&mut cached, 1.0, |r| r.draw_cached(KEY, page(), 1.0));
    let furthest = kept.iter().zip(&drawn).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(furthest.is_some_and(|by| by <= 2), "{furthest:?} apart");
}

#[test]
fn a_capture_holds_only_the_lines_a_long_text_shows() {
    let mut cached = renderer();
    let text: String = (0..2000).map(|line| format!("{line}\n")).collect();
    let mut editor = Editor::with_text(&text);
    // The first layout gives the lines the height that scrolling counts in.
    for lines in [0, 900] {
        editor.perform(text::editor::Action::Scroll { lines });
        editor.update(
            Size::new(70.0, 50.0),
            Font::DEFAULT,
            Pixels(16.0),
            text::LineHeight::default(),
            text::Wrapping::default(),
            None,
            &mut text::highlighter::PlainText,
        );
    }
    assert!(editor.buffer().scroll().line > 800);
    let draw =
        |r: &mut Renderer| r.fill_editor(&editor, Point::new(24.0, 30.0), Color::BLACK, page());

    let plain = frame(&mut cached, 1.0, draw);
    let _ = frame(&mut cached, 1.0, |r| r.with_cached_draw(KEY, page(), draw));
    {
        let super::State::Recorded(recorded) = &*cached.cached.kept[&KEY]
            .content
            .state
            .lock()
            .expect("Read a capture")
        else {
            panic!("the capture was drawn already");
        };
        let lines: Vec<_> = recorded
            .layers
            .iter()
            .flat_map(|layer| layer.text.iter().flat_map(crate::layer::Item::as_slice))
            .filter_map(|text| match text {
                crate::graphics::Text::Editor { editor, .. } => editor.upgrade(),
                _ => None,
            })
            .map(|editor| editor.buffer().lines.len())
            .collect();
        assert!(matches!(lines[..], [1..=5]), "{lines:?}");
    }

    let kept = frame(&mut cached, 1.0, |r| r.draw_cached(KEY, page(), 1.0));
    let furthest = kept.iter().zip(&plain).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(furthest.is_some_and(|by| by <= 2), "{furthest:?} apart");
}

#[test]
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
fn a_kept_capture_outlives_the_frames_that_do_not_draw_it() {
    let mut cached = renderer();
    let _ = frame(&mut cached, 1.0, |r| {
        r.with_cached_draw(KEY, page(), content);
    });
    for _ in 0..3 {
        let _ = frame(&mut cached, 1.0, |r| {
            content(r);
            let _ = r.keep_cached(KEY);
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
fn the_layers_of_past_frames_do_not_keep_pixels() {
    let mut cached = renderer();
    let _ = frame(&mut cached, 1.0, |r| {
        r.with_cached_draw(KEY, page(), content);
    });
    let _ = frame(&mut cached, 1.0, |r| r.draw_cached(KEY, page(), 1.0));
    let past = cached.layers().to_vec();
    let captures = || past.iter().filter_map(|layer| layer.cached.as_ref());
    assert!(captures().any(|cached| cached.content.upgrade().is_some()));

    // The last frame before the window goes idle.
    let _ = frame(&mut cached, 1.0, content);
    assert!(captures().all(|cached| cached.content.upgrade().is_none()));
}

#[test]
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
                        r.with_transformation(by, draw);
                    }),
                    &format!("{bounds:?} under {by:?} at {scale_factor}"),
                );
                assert!(cached.is_cached(KEY));
            }
        }
    }
}

/// A capture holds the text it was taken with, next to the one the widget changed.
#[test]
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
    let draw = |r: &mut Renderer, editor: &Editor| {
        r.fill_editor(editor, Point::new(24.0, 50.0), Color::BLACK, page());
    };
    let mut editor = Editor::with_text("typed");
    update(&mut editor);

    let mut partial = renderer();
    let _ = frame(&mut partial, 1.0, |r| {
        r.with_cached_draw(KEY, page(), |r| draw(r, &editor));
    });
    let before = partial.layers().to_vec();
    editor.perform(text::editor::Action::Edit(text::editor::Edit::Insert('W')));
    update(&mut editor);

    let _ = frame(&mut partial, 1.0, |r| {
        let _ = r.keep_cached(KEY);
        draw(r, &editor);
    });
    let shown = before
        .iter()
        .flat_map(|layer| layer.text.iter().flat_map(crate::layer::Item::as_slice));
    for text in partial.layers().iter().flat_map(|layer| &layer.text) {
        for text in text.as_slice() {
            assert!(shown.clone().all(|shown| shown != text), "{text:?}");
        }
    }
}

#[test]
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
    let furthest = again.iter().zip(&plain).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(furthest.is_some_and(|by| by <= 2), "{furthest:?} apart");
}

/// Strokes reach past their path, by half their width and further at square ends and corners.
#[cfg(feature = "geometry")]
#[test]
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
                    whole.shot = None;
                    assert_same(
                        &frame(&mut partial, scale_factor, |r| changing(r, step, draw)),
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
fn glass_is_live_for_the_whole_transition_and_the_rest_is_captured() {
    for blurs in [true, false] {
        let mut partial = renderer();
        let mut live = renderer();
        // In, at rest, and out again.
        for (index, step) in [0, 1, 2, 3, 4, 5, 6, 6, 6, 5, 3, 1].into_iter().enumerate() {
            let mut captured = false;
            let pixels = frame(&mut partial, 1.0, |r| captured = gliding(r, step, blurs));
            live.shot = None;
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
    frame(renderer, scale_factor, draw)
}

/// A frame drawn whole.
fn whole(renderer: &mut Renderer, scale_factor: f32, draw: impl FnOnce(&mut Renderer)) -> Vec<u8> {
    renderer.shot = None;
    frame(renderer, scale_factor, draw)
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
                    &whole(&mut full, scale_factor, draw),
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
            &whole(&mut full, 1.0, draw),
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
            &whole(&mut full, 1.0, |r| layers(r, step)),
            &format!("layers, step {step}"),
        );
    }
}

#[test]
fn a_frame_after_one_that_was_never_drawn_is_whole() {
    for undrawn in [0, 1, 4] {
        let mut partial = renderer();
        let mut full = renderer();
        for step in 0..8 {
            if step == undrawn {
                for renderer in [&mut partial, &mut full] {
                    renderer.reset(rectangle(0.0, 0.0, WIDTH as f32, HEIGHT as f32));
                    moving(renderer, step + 1);
                }
            }
            assert_same(
                &part(&mut partial, 1.0, |r| moving(r, step)),
                &whole(&mut full, 1.0, |r| moving(r, step)),
                &format!("step {step}, after the frame at {undrawn} was not drawn"),
            );
        }
    }
}

/// A page turned by a group around its capture.
#[cfg(feature = "css")]
#[test]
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
            &whole(&mut full, 1.0, draw),
            &format!("step {step}"),
        );
    }
}

/// Keeping captures that nothing draws any more takes no more memory with each frame.
#[test]
fn captures_are_held_only_while_they_are_kept() {
    let mut cached = renderer();
    // A box that moves, so every frame has something to draw.
    let mut at = 0.0_f32;
    let mut moves = |r: &mut Renderer| {
        at = (at + 1.0) % 50.0;
        fill(r, rectangle(at, 0.0, 9.0, 9.0), 0.0, Color::BLACK);
    };
    let _ = frame(&mut cached, 1.0, |r| {
        for key in 0..20 {
            r.with_cached_draw(key, page(), content);
        }
    });
    // Drawn once, so each holds its pixels.
    let _ = frame(&mut cached, 1.0, |r| {
        for key in 0..20 {
            r.draw_cached(key, page(), 1.0);
        }
    });
    let held = |r: &Renderer| {
        let kept = &r.cached.kept;
        let bytes: usize = kept
            .values()
            .map(
                |kept| match &*kept.content.state.lock().expect("Read a capture") {
                    super::State::Drawn(picture) => picture.pixmap.data().len(),
                    _ => 0,
                },
            )
            .sum();
        (kept.len(), r.cached.replaced.len(), bytes)
    };
    let first = held(&cached);
    for _ in 0..500 {
        let _ = frame(&mut cached, 1.0, |r| {
            moves(r);
            (0..20).for_each(|key| {
                let _ = r.keep_cached(key);
            });
        });
    }
    assert_eq!(held(&cached), first);
    let _ = frame(&mut cached, 1.0, |r| {
        moves(r);
        (0..5).for_each(|key| {
            let _ = r.keep_cached(key);
        });
    });
    assert_eq!(held(&cached).0, 5);
    let _ = frame(&mut cached, 1.0, &mut moves);
    assert_eq!(held(&cached), (0, 0, 0));
    // A key that was never captured holds nothing.
    let _ = frame(&mut cached, 1.0, |r| {
        moves(r);
        (0..9).for_each(|key| {
            let _ = r.keep_cached(key);
        });
    });
    assert_eq!(held(&cached), (0, 0, 0));
}

/// What is drawn in and after a capture or a fade is ordered as it is without them.
#[test]
fn captures_and_fades_keep_the_order() {
    let corner = rectangle(22.0, 18.0, 12.0, 12.0);
    let card = |r: &mut Renderer| {
        fill(r, corner, 0.0, Color::BLACK);
        fill(r, corner.shrink(3.0), 0.0, Color::WHITE);
    };
    let after = |r: &mut Renderer| {
        r.with_layer(rectangle(30.0, 30.0, 20.0, 20.0), |r| {
            fill(r, page(), 0.0, Color::from_rgb(1.0, 0.0, 0.0));
        });
        fill(
            r,
            rectangle(40.0, 40.0, 20.0, 20.0),
            0.0,
            Color::from_rgb(0.0, 0.0, 1.0),
        );
    };
    let plain = frame(&mut renderer(), 1.0, |r| {
        card(r);
        after(r);
    });
    let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
    assert_eq!((pixel(&plain, 45, 45), pixel(&plain, 55, 55)), (red, blue));

    let mut cached = renderer();
    let taken = frame(&mut cached, 1.0, |r| {
        r.with_cached_draw(1, corner, card);
        after(r);
    });
    assert_same(&taken, &plain, "after a capture is taken");
    let placed = frame(&mut cached, 1.0, |r| {
        r.draw_cached(1, corner, 1.0);
        after(r);
    });
    assert_same(&placed, &plain, "after a capture is drawn");

    let mut cached = renderer();
    let inside = frame(&mut cached, 1.0, |r| {
        r.with_cached_draw(2, page(), |r| {
            card(r);
            after(r);
        });
    });
    assert_same(&inside, &plain, "in a capture");
    let placed = frame(&mut cached, 1.0, |r| r.draw_cached(2, page(), 1.0));
    assert_same(&placed, &plain, "from a capture");

    let faded = frame(&mut renderer(), 1.0, |r| {
        r.with_opacity(corner, 0.5, card);
        after(r);
    });
    assert_ne!(pixel(&faded, 23, 19), pixel(&plain, 23, 19));
    assert_eq!((pixel(&faded, 45, 45), pixel(&faded, 55, 55)), (red, blue));

    let stretched = frame(&mut renderer(), 1.0, |r| {
        r.with_stretch(corner, Vector::new(0.0, 0.3), card);
        after(r);
    });
    assert_eq!(
        (pixel(&stretched, 45, 45), pixel(&stretched, 55, 55)),
        (red, blue)
    );
}

/// A page that is captured is over what came before it and under what follows in every frame: in
/// the one that captures it, also where the window cuts it, and in those that draw the capture.
#[test]
fn a_captured_page_has_its_place_in_the_order_in_every_frame() {
    let before = rectangle(80.0, 60.0, 10.0, 10.0);
    let cover = rectangle(55.0, 35.0, 10.0, 10.0);

    for x in [0.0, -30.0] {
        let mut cached = renderer();
        for step in 0..3_u8 {
            let x = x + f32::from(step);
            let pixels = frame(&mut cached, 1.0, |r| {
                r.with_translation(Vector::new(x, 0.0), |r| {
                    r.with_layer(before, |r| fill(r, before, 0.0, Color::BLACK));
                    if r.is_cached(KEY) {
                        r.draw_cached(KEY, page(), 1.0);
                    } else {
                        r.with_cached_draw(KEY, page(), |r| {
                            r.with_layer(page(), |r| {
                                fill(r, page(), 0.0, Color::from_rgb(1.0, 0.0, 0.0));
                            });
                        });
                    }
                    fill(r, cover, 0.0, Color::BLACK);
                });
            });
            let at = |left: f32, y| pixel(&pixels, (left + x) as u32, y);
            assert_eq!(at(85.0, 65), [255, 0, 0, 255], "before the page, at {x}");
            assert_eq!(at(60.0, 40), [0, 0, 0, 255], "after the page, at {x}");
        }
    }
}
