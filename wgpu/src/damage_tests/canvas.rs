//! Canvases that record their shapes anew each frame, drawn again only where a shape changed.
use super::cases::{H, W, all, fill, rect};
use super::{differs, renderer};
use crate::Renderer;
use crate::core::{Color, Pixels, Point, Rectangle, Renderer as _, Size};
use crate::graphics::Viewport;
use crate::graphics::geometry::frame::Backend as _;
use crate::graphics::geometry::{Path, Renderer as _, Stroke, Text};
use crate::graphics::gradient::Linear;

const PAPER: Rectangle = Rectangle {
    x: 20.0,
    y: 10.0,
    width: 560.0,
    height: 440.0,
};

fn disc(index: usize, step: usize) -> (Point, f32) {
    // Only every ninth disc moves.
    let turn = index as f32 * 0.7
        + if index.is_multiple_of(9) {
            step as f32 * 0.13
        } else {
            0.0
        };
    let reach = 20.0 + index as f32 * 2.6;

    (
        Point::new(
            130.0 + reach * 0.8 * turn.cos(),
            130.0 + reach * 0.8 * turn.sin(),
        ),
        3.0 + (index % 5) as f32,
    )
}

/// A sky, discs of which some move, a ring that comes and goes, and a line of text.
fn sky(r: &mut Renderer, step: usize) {
    fill(r, all(), Color::from_rgb(0.9, 0.92, 0.95));

    r.with_layer(PAPER, |r| {
        r.with_translation([PAPER.x, PAPER.y].into(), |r| {
            let mut frame = crate::geometry::Frame::new(Rectangle::with_size(PAPER.size()));
            frame.fill_rectangle(
                Point::ORIGIN,
                PAPER.size(),
                Linear::new(Point::ORIGIN, Point::new(0.0, PAPER.height))
                    .add_stop(0.0, Color::from_rgb(0.1, 0.1, 0.3))
                    .add_stop(1.0, Color::from_rgb(0.5, 0.3, 0.2)),
            );
            for index in 0..48 {
                let (center, radius) = disc(index, step);
                frame.fill(
                    &Path::circle(center, radius),
                    Color::from_rgba(0.9, 0.2 + (index % 7) as f32 * 0.1, 0.4, 0.7),
                );
                if index == 20 && step % 3 == 1 {
                    frame.stroke(
                        &Path::circle(Point::new(200.0, 90.0), 24.0),
                        Stroke::default().with_width(1.5).with_color(Color::WHITE),
                    );
                }
            }
            frame.fill_text(Text {
                content: format!("Day {}", step / 2),
                position: Point::new(12.0, 8.0),
                color: Color::WHITE,
                size: Pixels(14.0),
                ..Text::default()
            });
            r.draw_geometry(frame.into_geometry());
        });
    });
}

fn viewport(scale: f32) -> Viewport {
    let pixels = |length: u32| (length as f32 * scale) as u32;

    Viewport::with_physical_size(Size::new(pixels(W), pixels(H)), scale)
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_canvas_is_drawn_again_where_its_shapes_changed() {
    for scale in [1.0, 1.25, 2.0] {
        let viewport = viewport(scale);
        let (mut kept, mut whole) = (renderer(), renderer());

        for step in 0..12 {
            let apart = differs(&mut kept, &mut whole, &viewport, Color::WHITE, |r| {
                sky(r, step);
            });
            assert!(apart.is_none(), "{step} at {scale}: {apart:?}");

            if step > 0 {
                let region = kept
                    .drawn_region
                    .unwrap_or_else(|| panic!("{step} at {scale}: all"));
                let size = viewport.physical_size();
                let share = region.area() / (size.width * size.height) as f32;
                assert!(share > 0.0 && share < 0.5, "{step}: {region:?}");
            }
        }

        // The same drawing again changes nothing.
        let apart = differs(&mut kept, &mut whole, &viewport, Color::WHITE, |r| {
            sky(r, 11);
        });
        assert!(apart.is_none(), "{apart:?}");
        assert_eq!(kept.drawn_region.map(|region| region.area()), Some(0.0));
    }
}

/// Drawings over one another take several pages, and a frame drawn in part holds fewer of them
/// than a whole one. Their edges land on the same pixels either way.
#[test]
#[ignore = "needs a GPU adapter"]
fn drawings_over_one_another_look_the_same_drawn_in_part() {
    let scene = |r: &mut Renderer, step: usize| {
        fill(r, all(), Color::from_rgb(0.1, 0.1, 0.12));
        for index in 0..18 {
            r.with_layer(PAPER, |r| {
                let mut frame = crate::geometry::Frame::new(all());
                // One of them moves.
                let by = if index == 7 { step as f32 * 3.3 } else { 0.0 };
                let at = Point::new(
                    40.0 + (index % 6) as f32 * 31.7 + by,
                    40.0 + (index / 6) as f32 * 43.3,
                );
                let path = Path::new(|path| {
                    path.move_to(at);
                    path.line_to(Point::new(at.x + 88.3, at.y + 21.7));
                    path.line_to(Point::new(at.x + 37.1, at.y + 93.9));
                    path.close();
                });
                let color = Color::from_rgba(
                    0.3 + (index % 3) as f32 * 0.3,
                    0.9 - (index % 5) as f32 * 0.15,
                    0.4,
                    0.7,
                );
                frame.fill(&path, color);
                frame.stroke(&path, Stroke::default().with_color(Color::WHITE));
                r.draw_geometry(frame.into_geometry());
            });
        }
    };
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let viewport = viewport(scale);
        let (mut kept, mut whole) = (renderer(), renderer());

        for step in 0..10 {
            let apart = differs(&mut kept, &mut whole, &viewport, Color::WHITE, |r| {
                scene(r, step);
            });
            assert!(apart.is_none(), "{step} at {scale}: {apart:?}");
            if step > 0 {
                let region = kept
                    .drawn_region
                    .unwrap_or_else(|| panic!("{step} at {scale}: all"));
                assert!(region.area() > 0.0, "{step} at {scale}");
            }
        }
    }
}

/// A drawing kept as a texture, over a canvas that moves: each redraws its own area alone.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_canvas_beside_a_kept_drawing_is_drawn_again_where_it_changed() {
    const KEY: u64 = 7;
    let paper = rect(300.0, 60.0, 120.0, 120.0);

    for scale in [1.0, 1.25, 2.0] {
        let viewport = viewport(scale);
        let (mut kept, mut whole) = (renderer(), renderer());

        for step in 0..12 {
            // At rest at first, then on its way.
            let by = step.max(6) as f32 - 6.0;
            let apart = differs(&mut kept, &mut whole, &viewport, Color::WHITE, |r| {
                sky(r, step);
                r.with_translation([by * -6.0, by * -4.0].into(), |r| {
                    if r.is_cached(KEY) {
                        return r.draw_cached(KEY, paper, 0.8);
                    }
                    r.with_cached_draw(KEY, paper, |r| {
                        fill(r, paper, Color::from_rgb(0.2, 0.5, 0.4));
                        r.with_translation([paper.x, paper.y].into(), |r| {
                            let mut frame =
                                crate::geometry::Frame::new(Rectangle::with_size(paper.size()));
                            for index in 0..6 {
                                frame.fill(
                                    &Path::circle(
                                        Point::new(60.0, 60.0),
                                        50.0 - index as f32 * 8.0,
                                    ),
                                    Color::from_rgba(1.0, 0.8, index as f32 * 0.2, 0.6),
                                );
                            }
                            r.draw_geometry(frame.into_geometry());
                        });
                    });
                });
            });
            assert!(apart.is_none(), "{step} at {scale}: {apart:?}");

            // The frame that takes the drawing is drawn whole, and so is the one after.
            if step > 1 {
                let region = kept
                    .drawn_region
                    .unwrap_or_else(|| panic!("{step} at {scale}: all"));
                let size = viewport.physical_size();
                let share = region.area() / (size.width * size.height) as f32;
                assert!(share > 0.0 && share < 0.6, "{step}: {region:?}");
            }
        }
    }
}

/// Shapes blurred on their own share textures. Neither what another canvas nor what an earlier
/// frame left there may show.
#[cfg(feature = "css")]
fn glints(r: &mut Renderer, step: usize, canvases: usize) {
    use crate::core::renderer::{Filter, Group};

    sky(r, step);
    for canvas in 0..canvases {
        let paper = rect(30.0 + canvas as f32 * 270.0, 250.0, 250.0, 180.0);
        r.with_layer(paper, |r| {
            for index in 0..30 {
                let at = (index * 37 + step * 11 + canvas * 5) as f32;
                let size = 6.0 + ((index + step + canvas) % 7) as f32 * 9.0;
                let ink = rect(
                    paper.x + at % (paper.width - size),
                    paper.y + (at * 1.7) % (paper.height - size),
                    size,
                    size,
                );
                let blur = [0.75, 1.5][(index + canvas) % 2];
                let group = Group {
                    filters: vec![Filter::Blur(blur)],
                    ..Group::default()
                };
                r.with_group(ink, &group, |r| {
                    r.with_translation([ink.x, ink.y].into(), |r| {
                        let mut frame =
                            crate::geometry::Frame::new(Rectangle::with_size(ink.size()));
                        frame.fill(
                            &Path::circle(Point::new(size / 2.0, size / 2.0), size / 2.0 - 1.0),
                            Color::from_rgba(1.0, 0.8, (index % 4) as f32 * 0.3, 0.6),
                        );
                        r.draw_geometry(frame.into_geometry());
                    });
                });
            }
        });
    }
}

#[cfg(feature = "css")]
#[test]
#[ignore = "needs a GPU adapter"]
fn blurred_shapes_leave_nothing_for_the_next_frame() {
    for scale in [1.0, 1.25, 2.0] {
        let mut kept = renderer();

        // Canvases come and go, and the frames without one are drawn in part.
        for (step, canvases) in [2, 1, 0, 0, 2, 2, 0, 1, 0, 0].into_iter().enumerate() {
            // One that never drew another frame.
            let mut whole = renderer();
            let apart = differs(&mut kept, &mut whole, &viewport(scale), Color::WHITE, |r| {
                glints(r, step, canvases);
            });
            assert!(apart.is_none(), "{step} at {scale}: {apart:?}");
        }
    }
}
