//! Blurred shapes drawn side by side on shared textures: each lands where it does drawn on its
//! own, cut as it is there, whatever else the frame draws. They draw on a GPU, so they are ignored
//! by default; run them with `cargo test -p iced_wgpu -- --ignored sheet_tests` on a machine with
//! one.
pub mod random;

use crate::Renderer;
use crate::core::renderer::{Blend, Filter, Group, Quad};
use crate::core::{Color, Font, Pixels, Point, Rectangle, Renderer as _, Size};
use crate::geometry::Frame;
use crate::graphics::Viewport;
use crate::graphics::geometry::Renderer as _;
use crate::graphics::geometry::frame::Backend as _;
use crate::group::physical_size;
use crate::sheet;
use crate::triangle::pages_made;

use random::{HEIGHT, WIDTH, apart, renderer};

const GROUND: Color = Color::from_rgb(0.1, 0.1, 0.12);

fn frame() -> Rectangle {
    Rectangle::with_size(Size::new(WIDTH, HEIGHT))
}

fn at(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
    Rectangle::new(Point::new(x, y), Size::new(width, height))
}

fn fill(renderer: &mut Renderer, bounds: Rectangle, color: Color) {
    let mut drawing = Frame::new(Rectangle::INFINITE);
    drawing.fill_rectangle(bounds.position(), bounds.size(), color);
    renderer.draw_geometry(drawing.into_geometry());
}

/// `shape` filled in a group on `bounds` that blurs it.
pub fn blurred(
    renderer: &mut Renderer,
    bounds: Rectangle,
    shape: Rectangle,
    sigma: f32,
    color: Color,
) {
    let group = Group {
        filters: vec![Filter::Blur(sigma)],
        ..Group::default()
    };
    renderer.with_group(bounds, &group, |renderer| fill(renderer, shape, color));
}

pub fn draw(renderer: &mut Renderer, scene: &dyn Fn(&mut Renderer), scale: f32) -> Vec<u8> {
    renderer.reset(frame());
    renderer.hint(scale);
    renderer.fill_quad(
        Quad {
            bounds: frame(),
            ..Quad::default()
        },
        GROUND,
    );
    scene(renderer);
    let size = Size::new((WIDTH * scale) as u32, (HEIGHT * scale) as u32);
    renderer.screenshot(&Viewport::with_physical_size(size, scale), Color::WHITE)
}

/// The pixels of `scene`, once they are checked against its groups drawn on their own.
fn as_alone(scene: &dyn Fn(&mut Renderer), scale: f32) -> Vec<u8> {
    let mut alone = renderer();
    alone.keep_groups = true;
    let (a, b) = (
        draw(&mut renderer(), scene, scale),
        draw(&mut alone, scene, scale),
    );
    let (pixels, most, first) = apart(&a, &b, 1, (WIDTH * scale) as u32);
    assert_eq!(
        pixels, 0,
        "pixels differ at {scale}, by {most}, from {first:?}"
    );
    a
}

/// How many pixels outside of `inside` are not the ground's.
fn spilled(pixels: &[u8], inside: Rectangle, scale: f32) -> usize {
    let width = (WIDTH * scale) as usize;
    let ground = GROUND.into_rgba8();
    // A clip between pixels may round out by one.
    let inside = (inside * scale).expand(1.0);
    pixels
        .chunks_exact(4)
        .enumerate()
        .filter(|(index, pixel)| {
            let place = Point::new((index % width) as f32 + 0.5, (index / width) as f32 + 0.5);
            !inside.contains(place) && pixel[..3] != ground[..3]
        })
        .count()
}

/// Two blurred shapes larger than `clip`, cut to it.
fn cut(renderer: &mut Renderer, clip: Rectangle) {
    renderer.with_layer(clip, |renderer| {
        for (index, sigma) in [1.0, 2.5].into_iter().enumerate() {
            let shape = clip.expand(30.0) + crate::core::Vector::new(index as f32 * 20.0, 5.0);
            blurred(
                renderer,
                shape,
                shape,
                sigma,
                Color::from_rgb(0.9, 0.5, 0.3),
            );
        }
    });
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_clip_that_starts_off_the_frame_cuts_shared_blurs() {
    let clips = [
        at(-40.0, -40.0, 120.0, 110.0),
        at(-33.3, 50.4, 120.5, 60.0),
        at(60.7, -21.6, 50.0, 90.9),
        at(350.0, 260.0, 120.0, 110.0),
    ];
    for scale in [1.0, 1.25, 1.5, 2.0] {
        for clip in clips {
            let pixels = as_alone(&|renderer| cut(renderer, clip), scale);

            assert_eq!(spilled(&pixels, clip, scale), 0, "{clip:?} at {scale}");
            let shown = clip.intersection(&frame()).expect("on the frame");
            let middle = (shown * scale).center();
            let place = (middle.y as usize * (WIDTH * scale) as usize + middle.x as usize) * 4;
            assert!(pixels[place] > 150, "{clip:?} is empty at {scale}");
        }
    }
}

/// A clip that starts left of and above the group it is in, one and two groups deep.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_clip_that_starts_off_its_group_cuts_shared_blurs() {
    let outer = at(80.0, 60.0, 260.0, 200.0);
    let inner = at(130.0, 90.0, 120.0, 90.0);
    let clip = at(90.0, 65.0, 100.0, 80.0);
    let group = |blend| Group {
        blend,
        opacity: 0.8,
        isolated: true,
        ..Group::default()
    };
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let one = as_alone(
            &|renderer| {
                renderer.with_group(inner, &group(Blend::Normal), |renderer| {
                    // Something else keeps the group from being drawn straight through.
                    fill(renderer, at(135.0, 95.0, 10.0, 10.0), Color::WHITE);
                    cut(renderer, clip);
                });
            },
            scale,
        );
        assert_eq!(spilled(&one, clip, scale), 0, "one deep at {scale}");

        let two = as_alone(
            &|renderer| {
                renderer.with_group(outer, &group(Blend::Screen), |renderer| {
                    fill(renderer, at(95.0, 70.0, 10.0, 10.0), Color::WHITE);
                    renderer.with_group(inner, &group(Blend::Normal), |renderer| {
                        fill(renderer, at(135.0, 95.0, 10.0, 10.0), Color::WHITE);
                        cut(renderer, clip);
                    });
                });
            },
            scale,
        );
        assert_eq!(spilled(&two, clip, scale), 0, "two deep at {scale}");
    }
}

/// A card that holds its clip rounds what is cut to it, blurs on shared textures too.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_held_card_cuts_shared_blurs() {
    let card = at(60.0, 40.0, 240.0, 180.0);
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let scene = |renderer: &mut Renderer| {
            renderer.with_held_layer_rounded(card, 40.0.into(), |renderer| {
                cut(renderer, card);
                cut(renderer, at(120.0, 80.0, 90.0, 60.0));
            });
        };
        let pixels = as_alone(&scene, scale);
        assert_eq!(spilled(&pixels, card, scale), 0, "at {scale}");
        let corner = [card.x, card.y].map(|edge| ((edge + 3.0) * scale) as usize);
        let place = (corner[1] * (WIDTH * scale) as usize + corner[0]) * 4;
        assert_eq!(pixels[place..place + 3], GROUND.into_rgba8()[..3]);
    }
}

/// Between two pictures on a texture there is room for what each one's blur spreads and reads, at
/// every size it is halved to. A blur leaves little that far out, so no pixel would show it.
/// A blur over a few pixels is made at a smaller size, where the edge of a texture shows.
#[test]
#[ignore = "needs a GPU adapter"]
fn shapes_that_leave_their_group_blur_as_on_their_own() {
    let group = at(120.3, 90.0, 61.0, 47.7);
    for scale in [1.0, 1.25, 1.5, 2.0] {
        for sigma in [2.5, 4.0, 7.0] {
            for shape in [group, group.expand(9.0), group.expand(60.0)] {
                let scene = |renderer: &mut Renderer| {
                    blurred(renderer, group, shape, sigma, Color::WHITE);
                };
                let _ = as_alone(&scene, scale);
            }
        }
    }
}

/// A wide blur is made on a smaller copy and enlarged. What lies past the edge of that copy is not up
/// to the texture an earlier frame left for it.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_wide_blur_looks_the_same_after_any_frame() {
    let (mut first, mut later) = (renderer(), renderer());
    let ground = |_: &mut Renderer| {};
    for height in 80..92 {
        let group = at(120.0, 90.0, 160.0, height as f32);
        let scene = |renderer: &mut Renderer| {
            blurred(renderer, group, group.expand(60.0), 7.0, Color::WHITE);
        };
        let larger = |renderer: &mut Renderer| {
            let group = group.expand(30.0);
            blurred(renderer, group, group, 7.0, Color::WHITE);
        };
        // Long enough for every other texture to go.
        for _ in 0..4 {
            let _ = draw(&mut first, &ground, 1.0);
            let _ = draw(&mut later, &larger, 1.0);
        }
        let (a, b) = (draw(&mut first, &scene, 1.0), draw(&mut later, &scene, 1.0));
        let (pixels, most, place) = apart(&a, &b, 1, WIDTH as u32);
        assert_eq!(pixels, 0, "{height} high, by {most}, from {place:?}");
    }
}

/// A group draws nothing outside of its bounds, also when it is drawn in place.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_group_cuts_shapes_that_leave_it() {
    let bounds = at(120.3, 90.0, 61.0, 47.7);
    let group = Group {
        isolated: true,
        ..Group::default()
    };
    for scale in [1.0, 1.25, 1.5, 2.0] {
        for shape in [
            bounds.expand(20.0),
            at(20.0, 30.0, 70.0, 40.0),
            at(170.0, 80.0, 90.0, 30.0),
        ] {
            let scene = |renderer: &mut Renderer| {
                renderer.with_group(bounds, &group, |renderer| {
                    renderer.with_layer(frame(), |renderer| fill(renderer, shape, Color::WHITE));
                });
            };
            let pixels = as_alone(&scene, scale);
            assert_eq!(spilled(&pixels, bounds, scale), 0, "{shape:?} at {scale}");
        }
    }
}

/// Shapes that find no room ahead of the frame are drawn where they come, cut alike.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_clip_cuts_shapes_drawn_where_they_come() {
    let clip = at(60.7, 50.4, 90.0, 70.5);
    let scene = |renderer: &mut Renderer| {
        cut(renderer, at(330.0, 230.0, 120.0, 110.0));
        renderer.with_layer(clip, |renderer| {
            fill(renderer, clip.expand(20.0), Color::from_rgb(0.4, 0.8, 0.5));
        });
        // Past the frame, the blur would bring it back in.
        let edge = at(WIDTH - 40.0, 40.0, 80.0, 60.0);
        blurred(renderer, edge, edge, 7.0, Color::WHITE);
    };
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let mut behind = renderer();
        behind.triangle.behind = true;
        let (a, b) = (
            draw(&mut renderer(), &scene, scale),
            draw(&mut behind, &scene, scale),
        );
        let (pixels, most, first) = apart(&a, &b, 1, (WIDTH * scale) as u32);
        assert_eq!(pixels, 0, "at {scale}, by {most}, from {first:?}");
    }
}

/// More shapes over one another than there is room for ahead of the frame, after a group that is
/// drawn on a texture of its own: each is still the one that belongs there.
#[test]
#[ignore = "needs a GPU adapter"]
fn shapes_without_room_ahead_keep_their_place() {
    let shape = |renderer: &mut Renderer, bounds: Rectangle, green: f32| {
        renderer.with_layer(frame(), |renderer| {
            fill(renderer, bounds, Color::from_rgb(0.8, green, 0.4));
        });
    };
    let scene = |renderer: &mut Renderer| {
        let faded = Group {
            opacity: 0.5,
            isolated: true,
            ..Group::default()
        };
        renderer.with_group(at(20.0, 20.0, 60.0, 60.0), &faded, |renderer| {
            for index in 0..3 {
                let x = 20.0 + index as f32 * 15.0;
                shape(renderer, at(x, 20.0, 30.0, 40.0), 0.3 * index as f32);
            }
        });
        // In a group smaller than the frame, one that has room comes after ones that have none.
        let blur = Group {
            filters: vec![Filter::Saturate(0.5), Filter::Blur(1.0)],
            ..Group::default()
        };
        renderer.with_group(at(150.0, 10.0, 110.0, 80.0), &blur, |renderer| {
            for index in 0..6 {
                let x = 150.0 + index as f32 * 4.0;
                shape(renderer, at(x, 10.0, 60.0, 70.0), 0.15 * index as f32);
            }
            shape(renderer, at(243.0, 14.0, 12.0, 12.0), 1.0);
        });
        // Three of these fill a page.
        for index in 0..16 {
            let x = 270.0 + index as f32;
            shape(renderer, at(x, 0.0, 130.0, HEIGHT), 0.06 * index as f32);
        }
    };
    for scale in [1.0, 1.5] {
        let mut behind = renderer();
        behind.triangle.behind = true;
        let (a, b) = (
            draw(&mut renderer(), &scene, scale),
            draw(&mut behind, &scene, scale),
        );
        let (pixels, most, first) = apart(&a, &b, 1, (WIDTH * scale) as u32);
        assert_eq!(pixels, 0, "at {scale}, by {most}, from {first:?}");
    }
}

/// A shape that finds room on its page right where it lands is not moved, also after one that was.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_shape_that_stays_keeps_its_place_after_one_that_moved() {
    let shape = |renderer: &mut Renderer, bounds: Rectangle, color: Color| {
        renderer.with_layer(frame(), |renderer| fill(renderer, bounds, color));
    };
    let scene = |renderer: &mut Renderer| {
        shape(renderer, frame(), Color::from_rgb8(0, 80, 0));
        shape(renderer, at(10.0, 20.0, 30.0, 40.0), Color::WHITE);
        // The one before it takes 32 pixels of the page, and one stays free.
        shape(renderer, at(34.0, 0.0, 20.0, 20.0), Color::BLACK);
        // With a blur, a frame moves its shapes.
        let dot = at(350.0, 250.0, 12.0, 12.0);
        blurred(renderer, dot, dot, 1.0, Color::WHITE);
    };
    let pixels = draw(&mut renderer(), &scene, 1.0);
    let place = (10 * WIDTH as usize + 44) * 4;

    assert_eq!(pixels[place..place + 3], [0, 0, 0]);
}

/// How far `scene` is from itself with each shape in a pass of its own.
fn from_behind(scene: &dyn Fn(&mut Renderer)) -> (usize, u8, Option<(u32, u32)>) {
    let mut behind = renderer();
    behind.triangle.behind = true;
    let (a, b) = (
        draw(&mut renderer(), scene, 1.0),
        draw(&mut behind, scene, 1.0),
    );
    apart(&a, &b, 1, WIDTH as u32)
}

/// A shape that its group cuts stands on the page where the group starts, beside whatever is there
/// on the frame. Some drivers let a sample of it past the cut.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_shape_cut_by_its_group_leaves_nothing_beside_another() {
    let card = at(220.0, 150.0, 60.3, 90.0);
    let (pixels, most, first) = from_behind(&|renderer| {
        let group = Group {
            filters: vec![Filter::Saturate(1.0), Filter::Blur(1.0)],
            ..Group::default()
        };
        renderer.with_group(card, &group, |renderer| {
            renderer.with_layer(card, |renderer| {
                fill(renderer, card.expand(25.0), Color::WHITE);
            });
        });
        for step in 0..6_u8 {
            let step = f32::from(step);
            let dot = at(60.0 + step * 0.5, 10.0 + step * 12.0, 14.0, 8.0);
            renderer.with_layer(dot, |renderer| {
                fill(renderer, dot, Color::from_rgb8(200, 90, 20));
            });
        }
    });

    assert_eq!(pixels, 0, "by {most}, from {first:?}");
}

/// Shapes side by side, each cut by its layer, in a frame that moves none: the first ones have
/// the main page, and those over the wide one the pages after it.
#[test]
#[ignore = "needs a GPU adapter"]
fn shapes_that_touch_leave_nothing_in_one_another() {
    let (pixels, most, first) = from_behind(&|renderer| {
        renderer.with_layer(at(0.0, 100.0, WIDTH, 100.0), |renderer| {
            fill(renderer, frame(), Color::from_rgb8(0, 80, 0));
        });
        for y in [10.0, 110.0] {
            for index in 0..24_u8 {
                let cell = at(f32::from(index) * 16.0, y, 16.0, 16.0);
                renderer.with_layer(cell, |renderer| {
                    let shape = cell.expand(f32::from(index) * 0.7);
                    fill(renderer, shape, Color::from_rgba8(200, 10 * index, 20, 0.6));
                });
            }
        }
    });

    assert_eq!(pixels, 0, "by {most}, from {first:?}");
}

/// Shapes that end where the next one starts leave nothing past their edge: one page holds them.
#[test]
#[ignore = "needs a GPU adapter"]
fn shapes_that_touch_uncut_share_a_page() {
    let mut renderer = renderer();
    let _ = draw(
        &mut renderer,
        &|renderer| {
            for index in 0..40_u8 {
                let (column, row) = (f32::from(index % 8), f32::from(index / 8));
                let cell = at(column * 50.0, row * 60.0, 50.0, 60.0);
                renderer.with_layer(cell, |renderer| {
                    fill(renderer, cell, Color::from_rgb8(200, 6 * index, 20));
                });
            }
        },
        1.0,
    );

    assert_eq!(renderer.triangle.passes, 1);
}

#[test]
#[ignore = "needs a GPU adapter"]
fn shared_blurs_are_out_of_reach_of_one_another() {
    for scale in [1.0, 1.5, 2.0] {
        for sigma in [0.6, 1.0, 2.5, 4.0, 7.5] {
            let mut renderer = renderer();
            renderer.reset(frame());
            renderer.hint(scale);
            for index in 0..40_u8 {
                let bounds = at(
                    f32::from(index % 8) * 45.0,
                    f32::from(index / 8) * 50.0,
                    9.0 + f32::from(index % 5) * 4.3,
                    7.0 + f32::from(index % 7) * 3.1,
                );
                blurred(&mut renderer, bounds, bounds, sigma, Color::WHITE);
            }

            let pictures = renderer.groups.pictures();
            let found: Vec<_> = renderer
                .groups
                .regions()
                .iter()
                .filter_map(|region| {
                    let picture = &pictures[region.picture()?];
                    let landing = sheet::shares(picture, scale)?;
                    Some((*region, physical_size(picture, scale), landing))
                })
                .collect();
            assert_eq!(found.len(), 40);
            let size = Size::new((WIDTH * scale) as u32, (HEIGHT * scale) as u32);
            let plan = sheet::Plan::new(found, pictures, size, scale);
            // Something shares, or nothing is checked.
            assert!(plan.entries.len() > 2 * plan.sheets.len());

            let reach = (3.0 * sigma * scale).ceil() as u32;
            for (index, a) in plan.entries.iter().enumerate() {
                for b in &plan.entries[index + 1..] {
                    let beside = |a_at: u32, a_size: u32, b_at: u32, b_size: u32| {
                        a_at + a_size + reach <= b_at || b_at + b_size + reach <= a_at
                    };
                    assert!(
                        a.sheet != b.sheet
                            || beside(a.at.x, a.size.width, b.at.x, b.size.width)
                            || beside(a.at.y, a.size.height, b.at.y, b.size.height),
                        "blur {sigma} at {scale}: {a:?} and {b:?}"
                    );
                }
            }
        }
    }
}

/// Six blurs that fill a shared texture each, under groups of `sizes` that cannot share, each
/// with a white dot in its last corner, inside `depth` groups as large as the frame.
fn crowd(renderer: &mut Renderer, sizes: &[(f32, f32)], depth: usize) {
    if depth > 0 {
        let group = Group {
            opacity: 0.95,
            ..Group::default()
        };
        renderer.with_group(frame(), &group, |renderer| {
            fill(renderer, at(0.0, 0.0, 4.0, 4.0), Color::WHITE);
            crowd(renderer, sizes, depth - 1);
        });
        return;
    }
    for sigma in [0.6, 0.8, 1.0, 1.2, 1.4, 1.6] {
        for index in 0..5_u8 {
            let bounds = at(
                f32::from(index % 3) * 130.0,
                f32::from(index / 3) * 145.0,
                125.0,
                140.0,
            );
            blurred(
                renderer,
                bounds,
                bounds,
                sigma,
                Color::from_rgb(0.1, 0.2, 0.2),
            );
        }
    }
    for (width, height) in sizes {
        let group = Group {
            filters: vec![Filter::Brightness(1.0), Filter::Blur(0.5)],
            ..Group::default()
        };
        renderer.with_group(at(0.0, 0.0, *width, *height), &group, |renderer| {
            fill(renderer, dot(*width, *height), Color::WHITE);
        });
    }
}

fn dot(width: f32, height: f32) -> Rectangle {
    at(width - 14.0, height - 14.0, 8.0, 8.0)
}

/// No group is left out once the textures of a frame reach their limit.
#[test]
#[ignore = "needs a GPU adapter"]
fn groups_past_the_texture_limit_are_drawn() {
    // Each larger than the ones before it one way, so that no texture serves two of them.
    let sizes: Vec<_> = (1..=5_u8)
        .flat_map(|row| (1..=7_u8).map(move |column| (row, column)))
        .map(|(row, column)| {
            (
                f32::from(column) * 55.0 + 10.0,
                f32::from(row) * 55.0 + 10.0,
            )
        })
        .collect();
    for scale in [1.0, 1.5] {
        for depth in 0..4 {
            let mut renderer = renderer();
            // The second frame starts with the textures of the first.
            for _ in 0..2 {
                let pixels = draw(
                    &mut renderer,
                    &|renderer| crowd(renderer, &sizes, depth),
                    scale,
                );
                let missing: Vec<_> = sizes
                    .iter()
                    .filter(|(width, height)| {
                        let middle = (dot(*width, *height) * scale).center();
                        let row = middle.y as usize * (WIDTH * scale) as usize;
                        pixels[(row + middle.x as usize) * 4] < 180
                    })
                    .collect();
                assert!(missing.is_empty(), "{depth} deep at {scale}: {missing:?}");
            }
        }
    }
}

/// Windows share the antialiased pages: one that needs none leaves the others' alone, and so does
/// one of another shape. They go with the last drawing, or with their window.
#[test]
#[ignore = "needs a GPU adapter"]
fn windows_share_pages_without_making_them_again() {
    let pile = |renderer: &mut Renderer| {
        for index in 0..20_u8 {
            let bounds = at(20.0 + f32::from(index) * 9.0, 30.0, 90.0, 120.0);
            blurred(
                renderer,
                bounds,
                bounds,
                1.0,
                Color::from_rgb(0.4, 0.5, 0.6),
            );
        }
    };
    let single = |renderer: &mut Renderer| {
        renderer.with_layer(frame(), |renderer| {
            fill(renderer, at(10.5, 10.5, 40.0, 40.0), Color::WHITE);
        });
    };
    let show = |renderer: &mut Renderer, size: Size<u32>, scene: &dyn Fn(&mut Renderer)| {
        renderer.reset(frame());
        scene(renderer);
        let _ = renderer.screenshot(&Viewport::with_physical_size(size, 1.0), Color::WHITE);
    };
    let mut first = renderer();
    let mut second = Renderer::new(first.engine.clone(), Font::DEFAULT, Pixels(16.0));
    let (wide, tall) = (Size::new(400, 300), Size::new(300, 400));

    for _ in 0..3 {
        show(&mut first, wide, &pile);
        show(&mut second, tall, &single);
    }
    let made = pages_made();
    for _ in 0..60 {
        show(&mut first, wide, &pile);
        show(&mut second, tall, &single);
    }
    assert_eq!(pages_made(), made, "made again");

    let extra = |renderer: &Renderer| renderer.engine.triangle_pipeline.extra_pages();
    assert!(extra(&first) > 0);

    // The first window's drawing leaves, while it goes on drawing.
    for _ in 0..8 {
        show(&mut first, wide, &|_| {});
    }
    assert_eq!(extra(&first), 0, "kept after the last drawing");

    // And with a window that closes.
    show(&mut first, wide, &pile);
    assert!(extra(&second) > 0);
    drop(first);
    show(&mut second, tall, &single);
    assert_eq!(extra(&second), 0, "kept after the window closed");

    // And when the memory is needed.
    show(&mut second, wide, &pile);
    assert!(extra(&second) > 0);
    second.release_memory();
    assert_eq!(extra(&second), 0, "kept after the memory was released");
    show(&mut second, wide, &pile);
}
