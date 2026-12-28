//! A frame drawn again only where it changed holds the same pixels as the frame drawn whole.
//! They draw on a GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored damage_tests` on a machine with one.
use crate::Renderer;
use crate::core::renderer::{Headless, Quad};
use crate::core::text::{Alignment, Ellipsis, LineHeight, Renderer as _, Shaping, Text, Wrapping};
use crate::core::{
    Border, Color, Font, Pixels, Point, Rectangle, Renderer as _, Shadow, Size, Transformation,
    Vector, alignment,
};
use crate::graphics::Viewport;

#[cfg(feature = "geometry")]
mod canvas;
mod cases;
#[cfg(feature = "css")]
mod css_glass;
mod easing;
mod glass;
#[cfg(feature = "geometry")]
mod meshes;
#[cfg(all(feature = "image", feature = "svg"))]
mod pictures;
pub mod random;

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

/// Draws a frame into the `kept` renderer's texture and a `whole` one, and tells how they
/// differ, if they do.
fn differs(
    kept: &mut Renderer,
    whole: &mut Renderer,
    viewport: &Viewport,
    background: Color,
    draw: impl Fn(&mut Renderer),
) -> Option<String> {
    let logical = Rectangle::with_size(viewport.logical_size());
    let width = viewport.physical_width();

    kept.reset(logical);
    draw(kept);
    let pixels = kept.screenshot_kept(viewport, background);

    whole.reset(logical);
    draw(whole);
    let expected = whole.screenshot(viewport, background);

    let apart: Vec<_> = pixels
        .chunks(4)
        .zip(expected.chunks(4))
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(index, _)| (index as u32 % width, index as u32 / width))
        .collect();

    (!apart.is_empty()).then(|| {
        format!(
            "{} pixels differ, from {:?} to {:?} (drawn again: {:?})",
            apart.len(),
            apart.first(),
            apart.last(),
            kept.drawn_region,
        )
    })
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
        let apart = differs(&mut kept, &mut whole, &viewport, background, |renderer| {
            scene(renderer, step);
        });
        regions.push(kept.drawn_region);
        assert!(
            apart.is_none(),
            "step {step}: {}",
            apart.unwrap_or_default()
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

/// A list of which one row is lit, as the one under the pointer is: the light is a box more.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_box_that_comes_or_goes_is_drawn_again_alone() {
    let regions = kept_frames_match(
        |renderer, step| {
            quad(renderer, screen(), 0.0, Color::WHITE);
            for row in 0..20 {
                let y = row as f32 * 16.0;
                if [None, Some(4), None, Some(9), Some(10)][step] == Some(row) {
                    let bounds = Rectangle::new([0.0, y].into(), Size::new(400.0, 16.0));
                    quad(renderer, bounds, 4.0, Color::from_rgb(0.6, 0.8, 1.0));
                }
                let bounds = Rectangle::new([8.0, y + 4.0].into(), Size::new(8.0, 8.0));
                quad(renderer, bounds, 2.0, Color::BLACK);
            }
        },
        0..5,
        1.0,
        Color::WHITE,
    );

    for (region, rows) in regions[1..].iter().zip([1.0, 1.0, 1.0, 2.0]) {
        let height = region.expect("a part of the frame").height;
        assert!(height <= rows * 16.0 + 4.0, "{regions:?}");
    }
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

/// The damage of the layer cuts the boxes under it, whose sides fall between two pixels.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_moving_cached_layer_redraws_boxes_between_pixels_as_they_were() {
    const KEY: u64 = 7;
    let bounds = Rectangle::new([30.0, 20.0].into(), Size::new(90.0, 60.0));

    for scale in [1.25, 1.5, 1.75] {
        let regions = kept_frames_match(
            |renderer, step| {
                quad(renderer, screen(), 0.0, Color::from_rgb(0.2, 0.5, 0.4));
                for (x, y, width, height, border) in [
                    (5.5, 7.5, 151.0, 99.5, 0.0),
                    (12.5, 14.5, 99.5, 70.0, 1.0),
                    (60.75, 40.25, 88.5, 60.5, 1.5),
                ] {
                    renderer.fill_quad(
                        Quad {
                            bounds: Rectangle::new([x, y].into(), Size::new(width, height)),
                            border: Border::default()
                                .rounded(8.0)
                                .width(border)
                                .color(Color::from_rgb(0.4, 0.4, 0.95)),
                            snap: false,
                            ..Quad::default()
                        },
                        Color::from_rgba(1.0, 1.0, 1.0, 0.7),
                    );
                }

                let at = step as f32;
                let by = Transformation::translate(at * 4.3 - 14.0, at * 2.1 - 8.0);
                renderer.with_transformation(by, |renderer| {
                    if renderer.is_cached(KEY) {
                        renderer.draw_cached(KEY, bounds, 0.6);
                    } else {
                        renderer.with_cached_draw(KEY, bounds, |renderer| {
                            card(renderer, bounds.shrink(12.0));
                        });
                    }
                });
            },
            [0, 1, 2, 3, 4, 6, 9, 9, 7, 3, 0],
            scale,
            Color::WHITE,
        );

        assert!(regions[2..].iter().all(partial), "{scale}: {regions:?}");
    }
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

/// A dialog with a button that is not ready, and a caret that blinks in its field.
fn dialog(renderer: &mut Renderer, caret: Option<Point>, opacity: f32, label: &str) {
    page(renderer, 0);
    let button = Rectangle::new([210.0, 220.0].into(), Size::new(150.0, 40.0));
    renderer.with_opacity(button, opacity, |renderer| {
        card(renderer, button);
        text(renderer, label, button.position(), Alignment::Left);
    });
    if let Some(at) = caret {
        let caret = Rectangle::new(at, Size::new(1.0, 18.0));
        quad(renderer, caret, 0.0, Color::BLACK);
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_faded_group_that_stays_lets_the_rest_be_drawn_again_in_part() {
    for scale in [1.0, 1.25, 1.5] {
        let beside = Point::new(20.0, 180.0);
        let regions = kept_frames_match(
            |renderer, step| {
                let caret = step.is_multiple_of(2).then_some(beside);
                dialog(renderer, caret, 0.5, "Create");
            },
            0..6,
            scale,
            Color::WHITE,
        );

        assert!(regions[1..].iter().all(partial), "{scale}: {regions:?}");
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_faded_group_that_changes_or_is_reached_is_drawn_whole() {
    let beside = Point::new(20.0, 180.0);
    let (inside, at_its_edge) = (Point::new(230.0, 230.0), Point::new(209.5, 225.0));
    let frames = [
        (Some(beside), 0.5, "Create"),
        // Only the opacity.
        (Some(beside), 0.6, "Create"),
        // Only what is in it.
        (Some(beside), 0.6, "Draft"),
        (Some(inside), 0.6, "Draft"),
        (Some(at_its_edge), 0.6, "Draft"),
        // It comes to full opacity, then goes on as before.
        (Some(beside), 1.0, "Draft"),
        (None, 1.0, "Draft"),
        (None, 0.4, "Draft"),
    ];
    let regions = kept_frames_match(
        |renderer, step| {
            let (caret, opacity, label) = frames[step];
            dialog(renderer, caret, opacity, label);
        },
        0..frames.len(),
        1.0,
        Color::WHITE,
    );

    for step in [1, 2, 3, 4, 5, 7] {
        assert_eq!(regions[step], None, "step {step}: {regions:?}");
    }
    assert!(partial(&regions[6]), "{regions:?}");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_layer_for_over_a_blur_is_drawn_on_a_frame_without_one() {
    let mut renderer = renderer();
    let viewport = viewport(1.0);
    let bar = Rectangle::new([100.0, 100.0].into(), Size::new(80.0, 40.0));
    renderer.reset(screen());
    renderer.with_post_blur_layer(bar, |renderer| {
        quad(renderer, bar, 0.0, Color::from_rgb(1.0, 0.0, 0.0));
    });

    let pixels = renderer.screenshot(&viewport, Color::WHITE);
    let middle = ((120 * WIDTH + 140) * 4) as usize;

    assert_eq!(&pixels[middle..middle + 4], &[255, 0, 0, 255]);
}
