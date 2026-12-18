//! How many render passes a frame and its groups begin. On a tiled GPU every pass stores the
//! whole target and the next one loads it again, so a frame stays in one. The tests draw on a
//! GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored pass_tests` on a machine with one.
use crate::Renderer;
use crate::core::renderer::{Headless, Quad};
use crate::core::{
    Background, Border, Color, Font, Pixels, Point, Rectangle, Renderer as _, Size, gradient,
};
use crate::graphics::Viewport;

use std::cell::Cell;

const WIDTH: u32 = 60;
const HEIGHT: u32 = 80;

thread_local! {
    static BEGUN: Cell<u32> = const { Cell::new(0) };
    static RESUMED: Cell<u32> = const { Cell::new(0) };
}

/// Counts a pass that the frame or one of its groups begins.
pub(crate) fn began() {
    BEGUN.with(|begun| begun.set(begun.get() + 1));
}

/// Counts a pass that stopped for something else and goes on.
pub(crate) fn resumed() {
    RESUMED.with(|resumed| resumed.set(resumed.get() + 1));
}

/// The passes that went on since the last call.
#[cfg(feature = "css")]
pub(crate) fn take_resumed() -> u32 {
    RESUMED.with(|resumed| resumed.replace(0))
}

/// The passes counted since the last call.
pub(crate) fn take() -> u32 {
    BEGUN.with(|begun| begun.replace(0))
}

fn renderer(keep_groups: bool) -> Renderer {
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    renderer.keep_groups = keep_groups;
    renderer.reset(screen());
    renderer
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

/// A window's ground, and rows scrolled part of the way under a clip.
fn list(renderer: &mut Renderer) {
    quad(renderer, screen(), 0.0, Color::from_rgb(0.1, 0.1, 0.12));
    renderer.with_layer(
        Rectangle::new([0.0, 4.0].into(), Size::new(60.0, 56.0)),
        |renderer| {
            for row in 0..5 {
                let y = -6.0 + row as f32 * 14.0;
                quad(
                    renderer,
                    Rectangle::new([4.0, y].into(), Size::new(44.0, 11.0)),
                    5.0,
                    Color::from_rgb(0.2, 0.3, 0.25),
                );
            }
        },
    );
}

/// A dimmed button under the list: a mark over a plate, faded as one.
fn button(renderer: &mut Renderer, x: f32, opacity: f32) {
    let plate = Rectangle::new([x, 64.0].into(), Size::new(20.0, 12.0));
    renderer.with_opacity(plate, opacity, |renderer| {
        quad(renderer, plate, 6.0, Color::from_rgb(0.3, 0.4, 0.9));
        quad(
            renderer,
            Rectangle::new([x + 7.0, 67.0].into(), Size::new(6.0, 6.0)),
            1.0,
            Color::WHITE,
        );
    });
}

/// One quad faded on its own.
fn mark(renderer: &mut Renderer) {
    let bounds = Rectangle::new([36.0, 64.0].into(), Size::new(20.0, 12.0));
    renderer.with_opacity(bounds, 0.5, |renderer| {
        quad(renderer, bounds, 6.0, Color::from_rgb(0.9, 0.4, 0.3));
    });
}

/// The passes the frame takes, and its pixels.
fn frame(renderer: &mut Renderer, scale: u32) -> (u32, Vec<u8>) {
    let viewport =
        Viewport::with_physical_size(Size::new(WIDTH * scale, HEIGHT * scale), scale as f32);
    BEGUN.with(|begun| begun.set(0));
    let pixels = renderer.screenshot(&viewport, Color::WHITE);

    (BEGUN.with(Cell::get), pixels)
}

/// The passes `scene` takes, and how far any channel of it is from the same scene with every
/// group composited where its layers come.
fn against_kept(scene: impl Fn(&mut Renderer), scale: u32) -> (u32, u8) {
    against_kept_after(|renderer, _| scene(renderer), 1, scale)
}

/// [`against_kept`] for the last of `frames` frames, each drawn by `scene` with its number.
fn against_kept_after(scene: impl Fn(&mut Renderer, u32), frames: u32, scale: u32) -> (u32, u8) {
    let draw = |renderer: &mut Renderer| {
        let mut last = (0, Vec::new());
        for number in 0..frames {
            renderer.reset(screen());
            scene(renderer, number);
            last = frame(renderer, scale);
        }
        last
    };

    let (passes, pixels) = draw(&mut renderer(false));
    let (_, expected) = draw(&mut renderer(true));

    assert_eq!(pixels.len(), expected.len());
    let apart = pixels
        .iter()
        .zip(&expected)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);

    (passes, apart)
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_plain_list_frame_is_one_pass() {
    let mut renderer = renderer(false);
    list(&mut renderer);

    assert_eq!(frame(&mut renderer, 1).0, 1);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_faded_quad_stays_in_the_pass_of_the_frame() {
    let scene = |renderer: &mut Renderer| {
        list(renderer);
        mark(renderer);
    };
    let (passes, apart) = against_kept(scene, 1);

    assert_eq!(passes, 1);
    // Faded once in its colour, not rounded to a texture first.
    assert!(apart <= 2, "{apart} apart");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_faded_button_is_drawn_ahead_of_the_frame() {
    let scene = |renderer: &mut Renderer| {
        list(renderer);
        button(renderer, 8.0, 0.5);
    };

    // Its texture, then the frame.
    assert_eq!(against_kept(scene, 1), (2, 0));
    assert_eq!(against_kept(scene, 2), (2, 0));
}

#[test]
#[ignore = "needs a GPU adapter"]
fn layers_after_a_group_drawn_ahead_keep_their_place() {
    let scene = |renderer: &mut Renderer| {
        list(renderer);
        button(renderer, 4.0, 0.5);
        mark(renderer);
        button(renderer, 32.0, 0.8);
        quad(
            renderer,
            Rectangle::new([0.0, 60.0].into(), Size::new(60.0, 2.0)),
            0.0,
            Color::from_rgba(1.0, 1.0, 1.0, 0.3),
        );
    };
    let (passes, apart) = against_kept(scene, 1);

    // The buttons do not overlap, so one texture holds both.
    assert_eq!(passes, 2);
    assert!(apart <= 2, "{apart} apart");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn groups_that_overlap_are_drawn_on_textures_of_their_own() {
    let scene = |renderer: &mut Renderer| {
        list(renderer);
        button(renderer, 8.0, 0.5);
        button(renderer, 18.0, 0.7);
    };

    assert_eq!(against_kept(scene, 1), (3, 0));
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_bordered_quad_is_faded_on_a_texture() {
    // Faded apart, the fill would show through the border.
    for background in [
        Background::Color(Color::WHITE),
        Background::Gradient(
            gradient::Linear::new(0.0)
                .add_stop(0.0, Color::WHITE)
                .add_stop(1.0, Color::from_rgb(0.8, 0.9, 1.0))
                .into(),
        ),
    ] {
        let scene = |renderer: &mut Renderer| {
            list(renderer);
            let bounds = Rectangle::new([8.0, 60.0].into(), Size::new(40.0, 16.0));
            renderer.with_opacity(bounds, 0.45, |renderer| {
                renderer.fill_quad(
                    Quad {
                        bounds,
                        border: Border::default()
                            .color(Color::BLACK)
                            .width(3.0)
                            .rounded(4.0),
                        ..Quad::default()
                    },
                    background,
                );
            });
        };

        let (passes, apart) = against_kept(scene, 2);
        assert_eq!(passes, 2);
        assert!(apart <= 2, "{apart} apart");
    }
}

/// Draws `content` and keeps it as `key`.
fn capture(renderer: &mut Renderer, key: u64, content: impl Fn(&mut Renderer)) {
    renderer.with_cached_draw(key, screen(), content);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_replay_in_a_faded_group_is_faded() {
    let scene = |renderer: &mut Renderer, number: u32| {
        list(renderer);
        if number == 0 {
            capture(renderer, 1, |renderer| button(renderer, 8.0, 1.0));
        } else {
            renderer.with_opacity(screen(), 0.45, |renderer| {
                renderer.draw_cached(1, screen(), 1.0);
            });
        }
    };

    let (_, apart) = against_kept_after(scene, 2, 1);
    assert!(apart <= 2, "{apart} apart");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_capture_in_a_faded_group_is_kept_unfaded() {
    let scene = |renderer: &mut Renderer, number: u32| {
        list(renderer);
        if number == 0 {
            renderer.with_opacity(screen(), 0.45, |renderer| {
                capture(renderer, 2, mark);
            });
        } else {
            renderer.draw_cached(2, screen(), 1.0);
        }
    };

    let (_, apart) = against_kept_after(scene, 2, 1);
    assert!(apart <= 2, "{apart} apart");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_group_off_the_frame_takes_no_pass() {
    let off = Rectangle::new([200.0, 300.0].into(), Size::new(40.0, 20.0));
    // A clip of no size.
    let nothing = Rectangle::new([30.0, 30.0].into(), Size::ZERO);
    let scene = |renderer: &mut Renderer| {
        list(renderer);
        renderer.with_opacity(off, 0.5, |renderer| {
            quad(renderer, off, 6.0, Color::from_rgb(0.3, 0.4, 0.9));
            quad(renderer, off, 2.0, Color::WHITE);
        });
        renderer.with_layer(nothing, |renderer| button(renderer, 8.0, 0.5));
    };

    assert_eq!(against_kept(scene, 1), (1, 0));
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_group_of_quads_of_no_width_is_drawn() {
    // Each smooths the pixels by its edge.
    let line = |x: f32| Rectangle::new([x, 20.0].into(), Size::new(0.0, 30.0));
    let scene = |renderer: &mut Renderer| {
        list(renderer);
        renderer.with_opacity(screen(), 0.8, |renderer| {
            quad(renderer, line(20.5), 0.0, Color::from_rgb(0.9, 0.1, 0.1));
            quad(renderer, line(30.25), 0.0, Color::WHITE);
        });
    };

    for scale in [1, 2] {
        let (_, apart) = against_kept(scene, scale);
        assert!(apart <= 2, "{apart} apart at {scale}");
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_group_faded_to_nothing_takes_no_pass() {
    let scene = |renderer: &mut Renderer| {
        list(renderer);
        button(renderer, 8.0, 0.0);
    };

    assert_eq!(against_kept(scene, 1), (1, 0));
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_group_inside_a_group_is_composited_where_it_comes() {
    let scene = |renderer: &mut Renderer| {
        list(renderer);
        renderer.with_opacity(screen(), 0.5, |renderer| {
            button(renderer, 8.0, 0.5);
            button(renderer, 32.0, 0.5);
        });
    };
    let (passes, apart) = against_kept(scene, 1);

    assert!(passes > 2);
    assert_eq!(apart, 0);
}

/// A line of white text, its top left at `at`.
fn line(renderer: &mut Renderer, at: Point, size: f32, font: Font, content: &str) {
    use crate::core::alignment;
    use crate::core::text::{
        Alignment, Ellipsis, LineHeight, Renderer as _, Shaping, Text, Wrapping,
    };

    renderer.fill_text(
        Text {
            content: content.to_owned(),
            bounds: Size::new(200.0, size * 2.0),
            size: Pixels(size),
            line_height: LineHeight::default(),
            font,
            align_x: Alignment::Left,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
            wrapping: Wrapping::None,
            ellipsis: Ellipsis::default(),
            hint_factor: None,
            letter_spacing: None,
        },
        at,
        Color::WHITE,
        screen(),
    );
}

/// A line of text in a group faded to `opacity`, its top at `y`, drawn over a row.
fn faded_line(renderer: &mut Renderer, y: f32, size: f32, font: Font, content: &str, opacity: f32) {
    let row = Rectangle::new([4.0, y].into(), Size::new(44.0, size + 4.0));
    renderer.with_opacity(row, opacity, |renderer| {
        quad(renderer, row, 4.0, Color::from_rgb(0.2, 0.3, 0.25));
        line(renderer, Point::new(6.0, y + 2.0), size, font, content);
    });
}

#[test]
#[ignore = "needs a GPU adapter"]
fn faded_rows_of_text_share_a_texture() {
    // Each row's text reaches only around its glyphs, not the whole clip of the list.
    let scene = |renderer: &mut Renderer| {
        list(renderer);
        renderer.with_layer(
            Rectangle::new([0.0, 4.0].into(), Size::new(60.0, 56.0)),
            |renderer| {
                for (row, opacity) in [0.3, 0.6, 0.8].into_iter().enumerate() {
                    faded_line(
                        renderer,
                        6.0 + row as f32 * 20.0,
                        8.0,
                        Font::DEFAULT,
                        "row",
                        opacity,
                    );
                }
            },
        );
        button(renderer, 8.0, 0.5);
    };

    let (passes, apart) = against_kept(scene, 1);

    assert_eq!(passes, 2);
    assert!(apart <= 2, "{apart} apart");
}

/// Whether the host has a font of `family`. A scene that needs one the host lacks says so and
/// draws nothing, except on CI, which installs them.
fn has_font(family: &str) -> bool {
    let found = crate::graphics::text::font_system()
        .write()
        .expect("Write font system")
        .raw()
        .db()
        .faces()
        .any(|face| face.families.iter().any(|(name, _)| name == family));

    assert!(
        found || std::env::var_os("CI").is_none(),
        "no {family} font: the test workflow installs fonts-noto-core"
    );

    if !found {
        eprintln!("skipped: no {family} font on this host");
    }

    found
}

/// How far `scene` is at twice the scale from the same scene drawn in place, with a faded
/// button beside it, so that its group is drawn on a texture of its own.
fn apart_beside_a_button(scene: impl Fn(&mut Renderer)) -> u8 {
    let (_, apart) = against_kept(
        |renderer| {
            list(renderer);
            scene(renderer);
            button(renderer, 36.0, 0.5);
        },
        2,
    );

    apart
}

#[test]
#[ignore = "needs a GPU adapter"]
fn faded_italic_text_keeps_what_leans_past_its_sides() {
    let font = Font {
        style: crate::core::font::Style::Italic,
        ..Font::with_name("Noto Serif")
    };
    if !has_font("Noto Serif") {
        return;
    }

    let apart = apart_beside_a_button(|renderer| {
        faded_line(renderer, 4.0, 24.0, font, "fj", 0.5);
        faded_line(renderer, 34.0, 24.0, font, "ƒʃ", 0.7);
    });

    assert!(apart <= 2, "{apart} apart");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn faded_stacked_accents_keep_their_tops() {
    // Its vowel signs stack furthest above the line.
    if !has_font("Noto Serif Tibetan") {
        return;
    }

    let apart = apart_beside_a_button(|renderer| {
        faded_line(
            renderer,
            24.0,
            30.0,
            Font::with_name("Noto Serif Tibetan"),
            "ཨོཾ ཧཱུྃ",
            0.6,
        );
    });

    assert!(apart <= 2, "{apart} apart");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn faded_burmese_keeps_its_stacked_letters() {
    // Its letters stack furthest below the line of any script.
    if !has_font("Noto Serif Myanmar") {
        return;
    }

    let apart = apart_beside_a_button(|renderer| {
        faded_line(
            renderer,
            0.0,
            30.0,
            Font::with_name("Noto Serif Myanmar"),
            "ကျွှဲ",
            0.6,
        );
    });

    assert!(apart <= 2, "{apart} apart");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_faded_shadow_beside_text_is_drawn_whole() {
    let apart = apart_beside_a_button(|renderer| {
        let bounds = Rectangle::new([10.0, 14.0].into(), Size::new(24.0, 16.0));
        renderer.with_opacity(bounds, 0.6, |renderer| {
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border::default().rounded(4.0),
                    shadow: crate::core::Shadow {
                        color: Color::from_rgba(0.0, 0.0, 0.0, 0.8),
                        offset: crate::core::Vector::new(4.0, 6.0),
                        blur_radius: 8.0,
                        ..crate::core::Shadow::default()
                    },
                    ..Quad::default()
                },
                Color::from_rgb(0.9, 0.4, 0.3),
            );
            line(renderer, Point::new(12.0, 16.0), 10.0, Font::DEFAULT, "hi");
        });
    });

    assert!(apart <= 2, "{apart} apart");
}

#[cfg(feature = "image")]
#[test]
#[ignore = "needs a GPU adapter"]
fn a_faded_turned_picture_keeps_its_corners() {
    use crate::core::image::{self, Renderer as _};

    let pixels: Vec<u8> = (0..16 * 16)
        .flat_map(|index| [(index * 16 % 256) as u8, 120, 200, 255])
        .collect();
    let handle = image::Handle::from_rgba(16, 16, pixels);
    let apart = apart_beside_a_button(|renderer| {
        let bounds = Rectangle::new([8.0, 20.0].into(), Size::new(40.0, 14.0));
        renderer.with_opacity(bounds, 0.6, |renderer| {
            renderer.draw_image(
                image::Image::new(handle.clone()).rotation(crate::core::Radians(0.6)),
                bounds,
                screen(),
            );
            // A second thing to draw, so the group is drawn on a texture.
            quad(
                renderer,
                Rectangle::new([24.0, 24.0].into(), Size::new(6.0, 6.0)),
                0.0,
                Color::WHITE,
            );
        });
    });

    assert!(apart <= 2, "{apart} apart");
}

/// Boxes turned and faded, as a CSS animation leaves them, each one quad.
#[cfg(feature = "css")]
fn turned(renderer: &mut Renderer) {
    use crate::core::renderer::Group;
    use crate::core::{Matrix, Radians};

    list(renderer);
    for (index, opacity) in [0.3, 0.6, 0.9].into_iter().enumerate() {
        let bounds = Rectangle::new(
            [6.0 + index as f32 * 18.0, 62.0].into(),
            Size::new(14.0, 14.0),
        );
        let group = Group {
            transform: Matrix::rotate(Radians(0.4 + index as f32)) * Matrix::scale(0.8, 0.8),
            opacity,
            ..Group::default()
        };
        renderer.with_group(bounds, &group, |renderer| {
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border::default().rounded(3.0),
                    ..Quad::default()
                },
                Background::Gradient(
                    gradient::Linear::new(0.0)
                        .add_stop(0.0, Color::from_rgb(0.3, 0.5, 1.0))
                        .add_stop(1.0, Color::from_rgb(0.7, 0.4, 1.0))
                        .into(),
                ),
            );
        });
    }
}

#[cfg(feature = "css")]
#[test]
#[ignore = "needs a GPU adapter"]
fn turned_faded_boxes_stay_in_the_pass_of_the_frame() {
    for scale in [1, 2] {
        let (passes, apart) = against_kept(turned, scale);

        assert_eq!(passes, 1, "at {scale}");
        // Faded in the draw, not resampled from a texture.
        assert!(apart <= 8, "{apart} apart at {scale}");
    }
}

mod meshes {
    use super::*;
    use crate::core::Transformation;
    use crate::graphics::color;
    use crate::graphics::mesh::{self, Indexed, Mesh, Renderer as _, SolidVertex2D};

    /// A slanted triangle in `bounds`, so its edges are antialiased.
    fn wedge(renderer: &mut Renderer, bounds: Rectangle, color: Color) {
        let vertex = |x: f32, y: f32| SolidVertex2D {
            position: [bounds.x + x * bounds.width, bounds.y + y * bounds.height],
            color: color::pack(color),
        };

        renderer.draw_mesh(Mesh::Solid {
            buffers: Indexed {
                vertices: vec![vertex(0.1, 0.9), vertex(0.5, 0.05), vertex(0.95, 0.7)],
                indices: vec![0, 1, 2],
            },
            transformation: Transformation::IDENTITY,
            clip_bounds: Rectangle::INFINITE,
        });
    }

    /// The middle of a wedge in `bounds` in the frame's `pixels`.
    fn middle(pixels: &[u8], bounds: Rectangle) -> [u8; 3] {
        let (x, y) = (bounds.center_x() as u32, bounds.center_y() as u32);
        let at = ((y * WIDTH + x) * 4) as usize;
        [pixels[at], pixels[at + 1], pixels[at + 2]]
    }

    #[test]
    #[ignore = "needs a GPU adapter"]
    fn a_shape_with_an_endless_clip_is_drawn() {
        let bounds = Rectangle::new([10.0, 10.0].into(), Size::new(30.0, 30.0));
        for behind in [false, true] {
            let mut renderer = renderer(false);
            renderer.triangle.behind = behind;
            quad(&mut renderer, screen(), 0.0, Color::BLACK);
            wedge(&mut renderer, bounds, Color::WHITE);

            let (_, pixels) = frame(&mut renderer, 1);
            assert_eq!(middle(&pixels, bounds), [255; 3]);
        }
    }

    /// The third shape needs a second page of its own, and the fourth goes back to the first.
    #[test]
    #[ignore = "needs a GPU adapter"]
    fn a_shape_on_an_earlier_page_leaves_the_later_ones() {
        let size = Size::new(24.0, 24.0);
        let places = [[16.0, 4.0], [28.0, 8.0], [22.0, 14.0], [2.0, 4.0]];
        let scene = |behind: bool| {
            let mut renderer = super::renderer(false);
            renderer.triangle.behind = behind;
            quad(&mut renderer, screen(), 0.0, Color::BLACK);
            for (index, at) in places.into_iter().enumerate() {
                renderer.with_layer(screen(), |renderer| {
                    let corner = Rectangle::with_size(Size::new(1.0, 1.0));
                    quad(renderer, corner, 0.0, Color::BLACK);
                    wedge(renderer, Rectangle::new(at.into(), size), shade(index));
                });
            }
            frame(&mut renderer, 1).1
        };
        let ahead = scene(false);

        assert_eq!(ahead, scene(true));
        for at in places {
            assert_ne!(
                middle(&ahead, Rectangle::new(at.into(), size)),
                [0; 3],
                "{at:?}"
            );
        }
    }

    /// Cards with a chart each, one chart drawn over another, and quads above and below.
    fn charts(renderer: &mut Renderer) {
        quad(renderer, screen(), 0.0, Color::from_rgb(0.1, 0.1, 0.12));

        for (index, y) in [2.0, 22.0, 42.0].into_iter().enumerate() {
            let card = Rectangle::new([4.0, y].into(), Size::new(52.0, 18.0));
            renderer.with_layer(card, |renderer| {
                quad(renderer, card, 3.0, Color::from_rgb(0.2, 0.2, 0.25));
                wedge(renderer, card, Color::from_rgba(0.3, 0.8, 0.5, 0.8));
            });

            // A label over the chart of the second card.
            if index == 1 {
                renderer.with_layer(card, |renderer| {
                    quad(
                        renderer,
                        Rectangle::new([10.0, y + 4.0].into(), Size::new(20.0, 6.0)),
                        2.0,
                        Color::from_rgb(0.9, 0.9, 0.2),
                    );
                });
            }
        }

        // A chart across the first two cards draws over them.
        let across = Rectangle::new([20.0, 10.0].into(), Size::new(30.0, 30.0));
        renderer.with_layer(across, |renderer| {
            wedge(renderer, across, Color::from_rgba(0.9, 0.3, 0.4, 0.7));
        });

        // A cached chart.
        let cache = mesh::Cache::new(std::sync::Arc::from(vec![Mesh::Solid {
            buffers: Indexed {
                vertices: vec![
                    SolidVertex2D {
                        position: [0.0, 0.0],
                        color: color::pack(Color::from_rgb(0.4, 0.5, 1.0)),
                    },
                    SolidVertex2D {
                        position: [16.0, 3.0],
                        color: color::pack(Color::from_rgb(0.4, 0.5, 1.0)),
                    },
                    SolidVertex2D {
                        position: [5.0, 12.0],
                        color: color::pack(Color::from_rgb(0.4, 0.5, 1.0)),
                    },
                ],
                indices: vec![0, 1, 2],
            },
            transformation: Transformation::IDENTITY,
            clip_bounds: Rectangle::INFINITE,
        }]));

        let bounds = Rectangle::new([36.0, 62.0].into(), Size::new(20.0, 16.0));
        renderer.with_layer(bounds, |renderer| {
            renderer.with_translation(crate::core::Vector::new(36.0, 62.0), |renderer| {
                renderer.draw_mesh_cache(cache);
            });
        });

        quad(
            renderer,
            Rectangle::new([0.0, 58.0].into(), Size::new(60.0, 2.0)),
            0.0,
            Color::WHITE,
        );
    }

    /// The MSAA passes of the frame, and its pixels.
    fn pixels(behind: bool, scale: u32) -> (u32, Vec<u8>) {
        let mut renderer = renderer(false);
        renderer.triangle.behind = behind;
        renderer.triangle.passes = 0;
        charts(&mut renderer);
        let (_, pixels) = frame(&mut renderer, scale);
        (renderer.triangle.passes, pixels)
    }

    #[test]
    #[ignore = "needs a GPU adapter"]
    fn charts_drawn_ahead_match_a_pass_per_chart() {
        for scale in [1, 2] {
            let (_, ahead) = pixels(false, scale);
            let (_, behind) = pixels(true, scale);

            assert_eq!(ahead, behind, "scale {scale}");
        }
    }

    #[test]
    #[ignore = "needs a GPU adapter"]
    fn charts_apart_share_one_msaa_pass() {
        // The cards and the cached chart are drawn ahead in one pass; the chart
        // across two cards takes one of its own.
        assert_eq!(pixels(false, 2).0, 2);
        assert_eq!(pixels(true, 2).0, 5);
    }

    /// A canvas with many shapes over one another, each on a layer of its own.
    fn pile(renderer: &mut Renderer) {
        quad(renderer, screen(), 0.0, Color::from_rgb(0.1, 0.1, 0.12));
        for index in 0..24 {
            let bounds = Rectangle::new(
                [
                    2.0 + (index % 6) as f32 * 7.0,
                    4.0 + (index / 6) as f32 * 9.0,
                ]
                .into(),
                Size::new(20.0, 24.0),
            );
            // The clip is the whole canvas, as a canvas leaves it.
            renderer.with_layer(screen(), |renderer| {
                // Under the shape and over the one before, so the layers stay apart.
                quad(
                    renderer,
                    Rectangle::new(bounds.center(), Size::new(3.0, 3.0)),
                    0.0,
                    Color::WHITE,
                );
                wedge(renderer, bounds, shade(index));
            });
        }
    }

    /// A frame with a blur in it is never drawn in part, so its shapes may move on the pages.
    fn blurred_corner(renderer: &mut Renderer) {
        let corner = Rectangle::with_size(Size::new(8.0, 8.0));
        #[cfg(feature = "css")]
        {
            use crate::core::renderer::{Filter, Group};

            let group = Group {
                filters: vec![Filter::Blur(0.5)],
                ..Group::default()
            };
            renderer.with_group(corner, &group, |renderer| {
                quad(renderer, corner, 0.0, Color::WHITE);
            });
        }
        #[cfg(not(feature = "css"))]
        quad(renderer, corner, 0.0, Color::WHITE);
    }

    fn shade(index: usize) -> Color {
        Color::from_rgba(
            0.2 + (index % 4) as f32 * 0.25,
            0.9 - (index % 5) as f32 * 0.15,
            0.3 + (index % 3) as f32 * 0.3,
            0.6,
        )
    }

    /// A browser softens an edge once for each shape that ends on it, so two that meet there
    /// cover three quarters of a pixel they each half cover.
    #[cfg(feature = "geometry")]
    #[test]
    #[ignore = "needs a GPU adapter"]
    fn drawings_that_meet_each_soften_the_edge() {
        use crate::geometry::Frame;
        use crate::graphics::geometry::Renderer as _;
        use crate::graphics::geometry::frame::Backend as _;

        let mut renderer = renderer(false);
        quad(&mut renderer, screen(), 0.0, Color::BLACK);
        for _ in 0..2 {
            let mut drawing = Frame::new(screen());
            drawing.fill_rectangle(Point::new(10.0, 10.0), Size::new(20.5, 20.0), Color::WHITE);
            renderer.with_layer(screen(), |renderer| {
                renderer.draw_geometry(drawing.into_geometry());
            });
        }
        let (_, pixels) = frame(&mut renderer, 1);

        let edge = pixels[((20 * WIDTH + 30) * 4) as usize];
        assert!((185..=197).contains(&edge), "{edge}");
    }

    #[test]
    #[ignore = "needs a GPU adapter"]
    fn shapes_over_one_another_share_msaa_pages() {
        for (group, most) in [(false, 14), (cfg!(feature = "css"), 5)] {
            let most = if group { most } else { 14 };
            for scale in [1, 2] {
                let draw = |behind| {
                    let mut renderer = renderer(false);
                    renderer.triangle.behind = behind;
                    renderer.triangle.passes = 0;
                    pile(&mut renderer);
                    if group {
                        blurred_corner(&mut renderer);
                    }
                    let (_, pixels) = frame(&mut renderer, scale);
                    (renderer.triangle.passes, pixels)
                };
                let (passes, ahead) = draw(false);
                let (each, behind) = draw(true);

                assert!(passes <= most, "{passes} passes at {scale}");
                assert_eq!(each, 24);
                assert_eq!(ahead, behind, "scale {scale}");
            }
        }
    }

    /// An edge may round another way once moved, so a shape that stays put would change where a
    /// frame drawn in part finds other room for it.
    #[test]
    #[ignore = "needs a GPU adapter"]
    fn a_frame_that_may_be_drawn_in_part_moves_no_shape() {
        for group in [false, cfg!(feature = "css")] {
            let mut renderer = renderer(false);
            pile(&mut renderer);
            if group {
                blurred_corner(&mut renderer);
            }
            let _ = frame(&mut renderer, 1);

            assert_eq!(renderer.triangle.moved > 0, group);
        }

        // Beside a faded group that stays as it is, a frame is drawn in part too.
        let mut renderer = renderer(false);
        pile(&mut renderer);
        let corner = Rectangle::with_size(Size::new(8.0, 8.0));
        renderer.with_opacity(corner, 0.5, |renderer| {
            // Two over each other, which cannot just be faded each.
            quad(renderer, corner, 0.0, Color::WHITE);
            quad(renderer, corner, 2.0, Color::BLACK);
        });
        let _ = frame(&mut renderer, 1);
        assert_eq!(renderer.triangle.moved, 0);
    }

    /// The rasterizer puts corners on a grid, and a shape drawn elsewhere on a page must not round
    /// to another step of it than in its place.
    #[cfg(feature = "css")]
    #[test]
    #[ignore = "needs a GPU adapter"]
    fn a_shape_moved_on_its_page_covers_the_same_samples() {
        let size = Size::new(1600, 900);
        let whole = Rectangle::with_size(Size::new(1600.0, 900.0));
        let scene = |moves: bool| {
            let mut renderer = renderer(false);
            renderer.reset(whole);
            quad(&mut renderer, whole, 0.0, Color::BLACK);
            // Two over each other in each cell, anywhere between the pixels.
            for index in 0..2400_u16 {
                let (column, row) = (index / 2 % 40, index / 80);
                let part = |step: f32| (f32::from(index) * step).fract();
                let bounds = Rectangle::new(
                    [
                        f32::from(column) * 40.0 + 8.0 * part(0.618),
                        f32::from(row) * 30.0 + 6.0 * part(0.414),
                    ]
                    .into(),
                    Size::new(24.0 + 6.0 * part(0.732), 18.0 + 4.0 * part(0.236)),
                );
                renderer.with_layer(whole, |renderer| {
                    let dot = Rectangle::new(bounds.center(), Size::new(1.0, 1.0));
                    quad(renderer, dot, 0.0, Color::WHITE);
                    wedge(renderer, bounds, shade(index.into()));
                });
            }
            if moves {
                blurred_corner(&mut renderer);
            }
            let viewport = Viewport::with_physical_size(size, 1.0);
            let pixels = renderer.screenshot(&viewport, Color::WHITE);
            assert_eq!(renderer.triangle.moved > 1000, moves);
            pixels
        };
        let (stays, moved) = (scene(false), scene(true));

        // Past the rows the blur reaches.
        let first = 16 * size.width as usize * 4;
        let apart = stays[first..]
            .chunks_exact(4)
            .zip(moved[first..].chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(apart, 0, "pixels differ");
    }

    /// The pile again, every shape blurred on its own, as a canvas's filter does.
    #[cfg(feature = "css")]
    fn blurred_pile(renderer: &mut Renderer) {
        blurs(renderer, [1.0, 0.5]);
    }

    #[cfg(feature = "css")]
    fn blurs(renderer: &mut Renderer, sigmas: [f32; 2]) {
        use crate::core::renderer::{Filter, Group};

        quad(renderer, screen(), 0.0, Color::from_rgb(0.1, 0.1, 0.12));
        for index in 0..24 {
            let bounds = Rectangle::new(
                [
                    2.0 + (index % 6) as f32 * 7.0,
                    4.0 + (index / 6) as f32 * 9.0,
                ]
                .into(),
                Size::new(12.0, 12.0),
            );
            let group = Group {
                filters: vec![Filter::Blur(sigmas[index % 2])],
                ..Group::default()
            };
            renderer.with_group(bounds, &group, |renderer| {
                wedge(renderer, bounds, shade(index));
            });
            // Between them, a shape that is not blurred keeps its place.
            if index == 12 {
                renderer.with_layer(screen(), |renderer| {
                    wedge(renderer, bounds, Color::WHITE);
                });
            }
        }
    }

    #[cfg(feature = "css")]
    #[test]
    #[ignore = "needs a GPU adapter"]
    fn blurred_shapes_are_blurred_together() {
        for scale in [1, 2] {
            let (passes, apart) = against_kept(blurred_pile, scale);

            // The frame, and for each of the two blurs its shapes and the two ways it spreads.
            assert!(passes <= 13, "{passes} passes at {scale}");
            assert!(apart <= 1, "{apart} apart at {scale}");
        }
    }

    /// Blurs halved first share a texture too, each on the pixels it is halved on alone.
    #[cfg(feature = "css")]
    #[test]
    #[ignore = "needs a GPU adapter"]
    fn wide_blurs_are_blurred_together() {
        for (sigmas, scale) in [([1.5, 1.1], 3), ([1.1, 1.4], 4)] {
            let scene = |renderer: &mut Renderer| blurs(renderer, sigmas);
            let (passes, apart) = against_kept(scene, scale);
            let (alone, _) = {
                let mut renderer = renderer(true);
                renderer.reset(screen());
                scene(&mut renderer);
                frame(&mut renderer, scale)
            };

            assert!(passes * 2 < alone, "{passes} passes of {alone} at {scale}");
            assert!(apart <= 1, "{apart} apart for {sigmas:?} at {scale}");
        }
    }

    #[cfg(feature = "css")]
    #[test]
    #[ignore = "needs a GPU adapter"]
    fn blurred_shapes_in_a_group_stay_in_it() {
        use crate::core::renderer::{Blend, Group};

        let scene = |renderer: &mut Renderer| {
            quad(renderer, screen(), 0.0, Color::from_rgb(0.2, 0.5, 0.4));
            let bounds = Rectangle::new([3.0, 5.0].into(), Size::new(50.0, 60.0));
            let group = Group {
                opacity: 0.5,
                blend: Blend::Multiply,
                ..Group::default()
            };
            renderer.with_group(bounds, &group, blurred_pile);
        };
        for scale in [1, 2] {
            let (_, apart) = against_kept(scene, scale);

            assert!(apart <= 1, "{apart} apart at {scale}");
        }
    }
}
