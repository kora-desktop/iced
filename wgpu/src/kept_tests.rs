//! A drawing kept as a canvas keeps its shapes and words, at two places of one frame: each is
//! drawn as one made anew. They draw on a GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored kept_tests` on a machine with one.
use crate::cached_tests::{assert_same, frame, page, renderer};
use crate::core::{Color, Pixels, Rectangle, Renderer as _, Size, Transformation};
use crate::graphics::Viewport;
use crate::graphics::cache::{Cache, Cached as _};
use crate::graphics::geometry::frame::Backend as _;
use crate::graphics::geometry::{Path, Renderer as _, Text};
use crate::{Geometry, Renderer};

const KEY: u64 = 7;

fn shapes() -> Geometry {
    let mut frame = crate::geometry::Frame::new(page());
    frame.fill(&Path::circle(page().center(), 20.0), Color::BLACK);
    frame.into_geometry()
}

fn words() -> Geometry {
    let mut frame = crate::geometry::Frame::new(page());
    frame.fill_text(Text {
        content: "Pond".to_owned(),
        position: page().position(),
        color: Color::BLACK,
        size: Pixels(24.0),
        ..Text::default()
    });
    frame.into_geometry()
}

/// Checks that `scene` draws what `drawing` makes the same when it is kept.
fn assert_kept_as_anew(
    drawing: fn() -> Geometry,
    scene: impl Fn(&mut Renderer, usize, &dyn Fn(&mut Renderer)),
) {
    for scale in [1.0, 1.5] {
        let cache = drawing().cache(Cache::<()>::new().group(), None);
        let (mut kept, mut anew) = (renderer(), renderer());

        for step in 0..4 {
            let a = frame(&mut kept, scale, |renderer| {
                scene(renderer, step, &|renderer| {
                    renderer.draw_geometry(Geometry::load(&cache));
                });
            });
            let b = frame(&mut anew, scale, |renderer| {
                scene(renderer, step, &|renderer| {
                    renderer.draw_geometry(drawing());
                });
            });

            assert!(a.iter().any(|level| *level < 100), "step {step} is empty");
            assert_same(&a, &b, &format!("step {step} at {scale}"));
        }
    }
}

/// A page that slides in from the edge: captured whole while it is partly off the frame, and
/// drawn there too, then drawn from the capture.
fn slides(renderer: &mut Renderer, step: usize, draw: &dyn Fn(&mut Renderer)) {
    let by = Transformation::translate(step as f32 * 30.0 - 50.0, 0.0);

    renderer.with_transformation(by, |renderer| {
        if renderer.is_cached(KEY) {
            renderer.draw_cached(KEY, page(), 1.0);
        } else {
            renderer.with_cached_draw(KEY, page(), draw);
        }
    });
}

/// One drawing twice, of which one moves.
fn doubled(renderer: &mut Renderer, step: usize, draw: &dyn Fn(&mut Renderer)) {
    for x in [0.0, 100.0 + step as f32 * 7.3] {
        renderer.with_transformation(Transformation::translate(x, 0.0), draw);
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn kept_shapes_are_captured_partly_off_the_frame() {
    assert_kept_as_anew(shapes, slides);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn kept_words_are_captured_partly_off_the_frame() {
    assert_kept_as_anew(words, slides);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn kept_shapes_are_drawn_twice() {
    assert_kept_as_anew(shapes, doubled);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn kept_words_are_drawn_twice() {
    assert_kept_as_anew(words, doubled);
}

/// A page in the corner of a rounded window is captured where it is shown. Its words changed
/// before they were first drawn.
#[test]
#[ignore = "needs a GPU adapter"]
fn changed_words_are_captured_where_they_are_shown() {
    let group = Cache::<()>::new().group();
    let before = words().cache(group, None);
    let changed = words().cache(group, Some(before));
    let corner = page().position();
    let window = Rectangle::with_size(Size::new(400.0, 320.0));

    let pixels = frame(&mut renderer(), 1.0, |renderer| {
        renderer.with_layer_rounded(window, 12.0.into(), |renderer| {
            let to = Transformation::translate(-corner.x, -corner.y);
            renderer.with_transformation(to, |renderer| {
                renderer.with_cached_draw(KEY, page(), |renderer| {
                    renderer.draw_geometry(Geometry::load(&changed));
                });
            });
        });
    });

    assert!(pixels.iter().any(|level| *level < 100), "no words");
}

/// Draws `draw` on a window of this size, on white.
fn window(
    renderer: &mut Renderer,
    size: Size,
    scale: f32,
    draw: impl FnOnce(&mut Renderer),
) -> Vec<u8> {
    let physical = Size::new((size.width * scale) as u32, (size.height * scale) as u32);
    renderer.reset(Rectangle::with_size(size));
    renderer.hint(scale);
    draw(renderer);
    renderer.screenshot(&Viewport::with_physical_size(physical, scale), Color::WHITE)
}

/// Words that the edge of the window, or of a box in it, cuts are whole once it moves away.
#[test]
#[ignore = "needs a GPU adapter"]
fn kept_words_are_whole_once_the_edge_that_cut_them_moves() {
    let (small, large) = (Size::new(44.0, 34.0), Size::new(200.0, 100.0));

    for scale in [1.0, 1.5] {
        for boxed in [false, true] {
            let cache = words().cache(Cache::<()>::new().group(), None);
            let (mut kept, mut anew) = (renderer(), renderer());

            // Cut by the edge, whole, cut again, and whole.
            for (step, size) in [small, large, small, large].into_iter().enumerate() {
                let show = |renderer: &mut Renderer, draw: &dyn Fn(&mut Renderer)| {
                    if boxed {
                        window(renderer, large, scale, |renderer| {
                            renderer.with_layer(Rectangle::with_size(size), draw);
                        })
                    } else {
                        window(renderer, size, scale, draw)
                    }
                };
                let a = show(&mut kept, &|renderer| {
                    renderer.draw_geometry(Geometry::load(&cache));
                });
                let b = show(&mut anew, &|renderer| renderer.draw_geometry(words()));

                assert_same(&a, &b, &format!("step {step} at {scale}, boxed: {boxed}"));
            }
        }
    }
}

/// One drawing twice at one place, first through a small box and then through a large one.
#[test]
#[ignore = "needs a GPU adapter"]
fn kept_words_are_drawn_through_two_boxes() {
    assert_kept_as_anew(words, |renderer, _, draw| {
        for width in [44.0, 200.0] {
            renderer.with_layer(Rectangle::with_size(Size::new(width, 100.0)), draw);
        }
    });
}
