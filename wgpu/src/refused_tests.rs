//! A pipeline built after start-up that the driver refuses leaves out only its feature.
//!
//! These draw on a GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored refused_tests` on a machine with one.
use crate::Renderer;
use crate::core::renderer::{Headless, Quad};
use crate::core::{
    Color, Font, Pixels, Point, Rectangle, Renderer as _, Shadow, Size, Transformation, Vector,
};
use crate::engine::refuse;
use crate::graphics::Viewport;
use crate::graphics::gradient::{self, Gradient};
use crate::graphics::mesh::{GradientVertex2D, Indexed, Mesh, Renderer as _};

const WIDTH: u32 = 40;
const HEIGHT: u32 = 20;

/// Draws `scene` with the driver refusing `refused`, if any, and returns its pixels and the
/// errors its device recorded.
fn draw(refused: Option<&'static str>, scene: impl Fn(&mut Renderer)) -> (Vec<u8>, u64) {
    refuse::set(refused);
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    renderer.reset(screen());
    scene(&mut renderer);
    let pixels = renderer.screenshot(
        &Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), 1.0),
        Color::BLACK,
    );
    refuse::set(None);

    (pixels, renderer.engine.health().error_count())
}

fn screen() -> Rectangle {
    Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32))
}

fn quad(renderer: &mut Renderer, bounds: Rectangle, color: Color, shadow: Shadow) {
    renderer.fill_quad(
        Quad {
            bounds,
            shadow,
            ..Quad::default()
        },
        color,
    );
}

/// The pixel's colour.
fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * WIDTH + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2]]
}

/// A card with a red shadow, which is kept outside a rounded clip only.
fn shadowed(renderer: &mut Renderer, clipped: bool) {
    let shadow = Shadow {
        color: Color::from_rgb(1.0, 0.0, 0.0),
        offset: Vector::new(0.0, 0.0),
        blur_radius: 4.0,
        ..Shadow::default()
    };
    if clipped {
        renderer.with_layer_rounded(screen().expand(8.0), 4.0.into(), |renderer| {
            quad(renderer, CARD, Color::WHITE, shadow);
        });
    } else {
        quad(renderer, CARD, Color::WHITE, shadow);
    }
}

/// A quad whose shadow needs the full quad pipeline draws with the plain one, without it.
#[test]
#[ignore = "draws on a GPU"]
fn a_quad_draws_without_its_shadow_when_the_full_pipeline_is_refused() {
    let (refused, errors) = draw(Some("quad full pipeline"), |r| shadowed(r, true));
    let (plain, _) = draw(None, |renderer| {
        quad(renderer, CARD, Color::WHITE, Shadow::default());
    });
    let (drawn, _) = draw(None, |r| shadowed(r, true));

    assert_eq!(errors, 0);
    assert_eq!(refused, plain);
    // Drawn with its pipeline, the shadow reddens the edge around the card.
    assert_ne!(pixel(&drawn, 8, 10), pixel(&plain, 8, 10));
}

/// A shadow that cannot be kept is blurred in every pixel, and one that can needs no more than
/// the pipeline of kept ones.
#[test]
#[ignore = "draws on a GPU"]
fn a_shadow_draws_when_either_of_its_pipelines_is_refused() {
    let (refused, errors) = draw(Some("quad shadow pipeline"), |r| shadowed(r, false));
    let (blurred, _) = draw(None, |r| shadowed(r, true));
    assert_eq!(errors, 0);
    assert_eq!(refused, blurred);

    let (refused, errors) = draw(Some("quad full pipeline"), |r| shadowed(r, false));
    let (kept, _) = draw(None, |r| shadowed(r, false));
    assert_eq!(errors, 0);
    assert_eq!(refused, kept);
}

/// A gradient mesh is left out, and what is drawn beside it still draws.
#[test]
#[ignore = "draws on a GPU"]
fn a_gradient_mesh_is_left_out_when_its_pipeline_is_refused() {
    let scene = |renderer: &mut Renderer| {
        quad(
            renderer,
            Rectangle::with_size(Size::new(WIDTH as f32 / 2.0, HEIGHT as f32)),
            Color::from_rgb(1.0, 0.0, 0.0),
            Shadow::default(),
        );
        let gradient: Gradient =
            gradient::Linear::new(Point::ORIGIN, Point::new(WIDTH as f32, 0.0))
                .add_stop(0.0, Color::WHITE)
                .add_stop(1.0, Color::WHITE)
                .into();
        let gradient = gradient.pack();
        let (left, right, bottom) = (WIDTH as f32 / 2.0, WIDTH as f32, HEIGHT as f32);
        renderer.draw_mesh(Mesh::Gradient {
            buffers: Indexed {
                vertices: [[left, 0.0], [right, 0.0], [right, bottom], [left, bottom]]
                    .into_iter()
                    .map(|position| GradientVertex2D { position, gradient })
                    .collect(),
                indices: vec![0, 1, 2, 0, 2, 3],
            },
            transformation: Transformation::IDENTITY,
            clip_bounds: screen(),
        });
    };

    let (refused, errors) = draw(Some("triangle gradient pipeline"), scene);
    let (drawn, _) = draw(None, scene);

    assert_eq!(errors, 0);
    assert_eq!(pixel(&refused, 5, 10), [255, 0, 0]);
    assert_eq!(pixel(&refused, 30, 10), [0, 0, 0]);
    assert_eq!(pixel(&drawn, 30, 10), [255, 255, 255]);
}

/// A faded group that cannot be composited draws at full opacity instead of not at all.
#[test]
#[ignore = "draws on a GPU"]
fn a_faded_group_draws_opaque_when_compositing_is_refused() {
    let scene = |renderer: &mut Renderer| {
        quad(renderer, screen(), Color::WHITE, Shadow::default());
        renderer.with_opacity(screen(), 0.5, |renderer| {
            quad(
                renderer,
                Rectangle::new([10.0, 5.0].into(), Size::new(20.0, 10.0)),
                Color::from_rgb(0.0, 0.0, 1.0),
                Shadow::default(),
            );
        });
    };

    let (refused, errors) = draw(Some("cached draw pipeline"), scene);
    let (drawn, _) = draw(None, scene);

    assert_eq!(errors, 0);
    assert_eq!(pixel(&refused, 20, 10), [0, 0, 255]);
    assert_eq!(pixel(&refused, 2, 2), [255, 255, 255]);
    // Composited, the group is half as strong.
    assert_ne!(pixel(&drawn, 20, 10), [0, 0, 255]);
}

/// A group faded out entirely stays out of sight, even with a clip of its own inside.
#[test]
#[ignore = "draws on a GPU"]
fn a_faded_out_group_stays_hidden_when_compositing_is_refused() {
    let scene = |renderer: &mut Renderer| {
        quad(renderer, screen(), Color::WHITE, Shadow::default());
        renderer.with_opacity(screen(), 0.0, |renderer| {
            quad(
                renderer,
                Rectangle::new([0.0, 0.0].into(), Size::new(10.0, 10.0)),
                Color::from_rgb(0.0, 0.0, 1.0),
                Shadow::default(),
            );
            renderer.with_layer(screen(), |renderer| {
                quad(
                    renderer,
                    Rectangle::new([20.0, 5.0].into(), Size::new(10.0, 10.0)),
                    Color::from_rgb(1.0, 0.0, 0.0),
                    Shadow::default(),
                );
            });
        });
        quad(
            renderer,
            Rectangle::new([30.0, 0.0].into(), Size::new(10.0, 10.0)),
            Color::from_rgb(0.0, 1.0, 0.0),
            Shadow::default(),
        );
    };

    let (refused, errors) = draw(Some("cached draw pipeline"), scene);
    let (drawn, _) = draw(None, scene);

    assert_eq!(errors, 0);
    assert_eq!(refused, drawn);
    assert_eq!(pixel(&refused, 5, 5), [255, 255, 255]);
    assert_eq!(pixel(&refused, 25, 10), [255, 255, 255]);
    // What comes after the group still draws.
    assert_eq!(pixel(&refused, 35, 5), [0, 255, 0]);
}

const CARD: Rectangle = Rectangle {
    x: 10.0,
    y: 5.0,
    width: 20.0,
    height: 10.0,
};

fn white(renderer: &mut Renderer) {
    quad(renderer, screen(), Color::WHITE, Shadow::default());
}

fn blue_card(renderer: &mut Renderer) {
    quad(
        renderer,
        CARD,
        Color::from_rgb(0.0, 0.0, 1.0),
        Shadow::default(),
    );
}

/// What a gradient fade covers is drawn plain, where it is, without the fade.
#[test]
#[ignore = "draws on a GPU"]
fn a_faded_list_draws_plain_when_the_fade_pipeline_is_refused() {
    let list = |renderer: &mut Renderer| {
        quad(
            renderer,
            screen(),
            Color::from_rgb(1.0, 0.0, 0.0),
            Shadow::default(),
        );
        blue_card(renderer);
    };
    let faded = |renderer: &mut Renderer| {
        white(renderer);
        renderer.with_gradient_fade(screen(), 0, 0.2, 0.8, 0.0, |renderer| {
            renderer.with_layer(screen(), list);
        });
    };
    let plain = |renderer: &mut Renderer| {
        white(renderer);
        renderer.with_layer(screen(), list);
    };

    let (refused, errors) = draw(Some("gradient fade pipeline"), faded);
    let (plain, _) = draw(None, plain);
    let (drawn, _) = draw(None, faded);

    assert_eq!(errors, 0);
    assert_eq!(refused, plain);
    // Drawn with its pipeline, the list fades out towards the bottom.
    assert_eq!(pixel(&plain, 20, 19), [255, 0, 0]);
    assert_ne!(pixel(&drawn, 20, 19), [255, 0, 0]);
}

/// What a cached scale covers is drawn plain, where it is, at its own size.
#[test]
#[ignore = "draws on a GPU"]
fn a_scaled_card_draws_plain_when_the_scale_pipeline_is_refused() {
    let scaled = |renderer: &mut Renderer| {
        white(renderer);
        renderer.with_cached_scale(CARD, 2.0, 1.5, blue_card);
    };
    let plain = |renderer: &mut Renderer| {
        white(renderer);
        blue_card(renderer);
    };

    let (refused, errors) = draw(Some("cached scale pipeline"), scaled);
    let (plain, _) = draw(None, plain);
    let (drawn, _) = draw(None, scaled);

    assert_eq!(errors, 0);
    assert_eq!(refused, plain);
    // Drawn with its pipeline, the card grows past its bounds.
    assert_eq!(pixel(&drawn, 8, 10), [0, 0, 255]);
    assert_eq!(pixel(&plain, 8, 10), [255, 255, 255]);
}

/// A gradient quad is drawn in the average of its colors, and what is beside it still draws.
#[test]
#[ignore = "draws on a GPU"]
fn a_gradient_quad_draws_flat_when_its_pipeline_is_refused() {
    let scene = |renderer: &mut Renderer| {
        quad(
            renderer,
            Rectangle::new(Point::ORIGIN, Size::new(10.0, 10.0)),
            Color::from_rgb(0.0, 1.0, 0.0),
            Shadow::default(),
        );
        let gradient = crate::core::gradient::Linear::new(crate::core::Radians(0.0))
            .add_stop(0.0, Color::from_rgb(1.0, 0.0, 0.0))
            .add_stop(1.0, Color::from_rgb(0.0, 0.0, 1.0));
        renderer.fill_quad(
            Quad {
                bounds: CARD,
                ..Quad::default()
            },
            crate::core::Gradient::Linear(gradient),
        );
    };

    let (refused, errors) = draw(Some("quad gradient pipeline"), scene);

    assert_eq!(errors, 0);
    assert_eq!(pixel(&refused, 5, 5), [0, 255, 0]);
    let [red, green, blue] = pixel(&refused, 20, 10);
    assert!(
        red > 100 && green == 0 && blue > 100,
        "{:?}",
        [red, green, blue]
    );
    assert_eq!(pixel(&refused, 11, 6), pixel(&refused, 28, 13));
}

/// A screenshot whose color pipeline is refused is read as it is, red and blue put back.
#[test]
#[ignore = "draws on a GPU"]
fn a_screenshot_reads_as_it_is_when_its_color_pipeline_is_refused() {
    let renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    let device = &renderer.engine.device;
    let source = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());

    refuse::set(Some("screenshot color pipeline"));
    let (texture, swapped) = crate::color::convert(
        device,
        &mut encoder,
        source.clone(),
        wgpu::TextureFormat::Rgba8UnormSrgb,
    );
    refuse::set(None);
    let _ = renderer.engine.queue.submit([encoder.finish()]);
    let _ = device.poll(wgpu::PollType::wait_indefinitely());

    assert_eq!(renderer.engine.health().error_count(), 0);
    assert!(swapped);
    assert_eq!(texture, source);
}

#[cfg(feature = "css")]
mod css {
    use super::*;
    use crate::core::renderer::{Filter, Group, Panel, Side, SideStyle};

    /// Draws `scene` in CSS, as [`draw`] does.
    fn draw_css(refused: Option<&'static str>, scene: impl Fn(&mut Renderer)) -> (Vec<u8>, u64) {
        draw(refused, |renderer| {
            renderer.with_css(&scene);
        })
    }

    /// A group that cannot be composited draws its content plain, unless it is faded out.
    #[test]
    #[ignore = "draws on a GPU"]
    fn a_group_draws_plain_when_the_group_pipeline_is_refused() {
        let grouped = |renderer: &mut Renderer| {
            white(renderer);
            let half = Group {
                opacity: 0.5,
                ..Group::default()
            };
            renderer.with_group(screen(), &half, blue_card);
            let gone = Group {
                opacity: 0.0,
                ..Group::default()
            };
            renderer.with_group(screen(), &gone, |renderer| {
                quad(
                    renderer,
                    Rectangle::new(Point::ORIGIN, Size::new(5.0, 5.0)),
                    Color::from_rgb(1.0, 0.0, 0.0),
                    Shadow::default(),
                );
            });
        };
        let plain = |renderer: &mut Renderer| {
            white(renderer);
            blue_card(renderer);
        };

        let (refused, errors) = draw_css(Some("group pipeline"), grouped);
        let (plain, _) = draw_css(None, plain);
        let (drawn, _) = draw_css(None, grouped);

        assert_eq!(errors, 0);
        assert_eq!(refused, plain);
        // Composited, the group is half as strong.
        assert_ne!(pixel(&drawn, 20, 10), [0, 0, 255]);
    }

    /// A group in rounded corners that cannot have its picture draws each thing in it cut at
    /// the corners on its own, as it would without the group.
    #[test]
    #[ignore = "draws on a GPU"]
    fn a_rounded_group_draws_plain_when_its_pipeline_or_texture_is_refused() {
        let plate = |renderer: &mut Renderer| {
            quad(
                renderer,
                CARD,
                Color::from_rgb(1.0, 0.0, 0.0),
                Shadow::default(),
            );
            blue_card(renderer);
        };
        let rounded = |grouped: bool| {
            move |renderer: &mut Renderer| {
                white(renderer);
                renderer.with_layer_rounded(CARD, 5.0.into(), |renderer| {
                    if grouped {
                        let group = Group {
                            isolated: true,
                            ..Group::default()
                        };
                        renderer.with_group(CARD, &group, plate);
                    } else {
                        plate(renderer);
                    }
                });
            }
        };

        let (plain, _) = draw_css(None, rounded(false));
        let (drawn, _) = draw_css(None, rounded(true));
        // Cut once as a picture, no red shows at the corners.
        assert_ne!(drawn, plain);

        for name in ["group pipeline", "group texture"] {
            let (refused, errors) = draw_css(Some(name), rounded(true));

            assert_eq!(errors, 0, "{name}");
            assert_eq!(refused, plain, "{name}");
        }
    }

    /// A filtered group draws unfiltered.
    #[test]
    #[ignore = "draws on a GPU"]
    fn a_group_draws_unfiltered_when_the_filter_pipeline_is_refused() {
        let with = |group: Group| {
            move |renderer: &mut Renderer| {
                white(renderer);
                renderer.with_group(screen(), &group, blue_card);
            }
        };
        let blurred = with(Group {
            filters: vec![Filter::Blur(3.0)],
            ..Group::default()
        });

        let (refused, errors) = draw_css(Some("filter pipeline"), &blurred);
        let (plain, _) = draw_css(
            None,
            with(Group {
                isolated: true,
                ..Group::default()
            }),
        );
        let (drawn, _) = draw_css(None, &blurred);

        assert_eq!(errors, 0);
        assert_eq!(refused, plain);
        assert_eq!(pixel(&refused, 20, 10), [0, 0, 255]);
        assert_ne!(drawn, plain);
    }

    fn stripes(renderer: &mut Renderer) {
        for bar in 0..(WIDTH / 4) {
            let color = if bar % 2 == 0 {
                Color::BLACK
            } else {
                Color::WHITE
            };
            let bounds = Rectangle::new(
                Point::new(bar as f32 * 4.0, 0.0),
                Size::new(4.0, HEIGHT as f32),
            );
            quad(renderer, bounds, color, Shadow::default());
        }
    }

    fn label(renderer: &mut Renderer) {
        quad(
            renderer,
            Rectangle::new(Point::new(14.0, 8.0), Size::new(4.0, 4.0)),
            Color::from_rgb(1.0, 0.0, 0.0),
            Shadow::default(),
        );
    }

    /// Glass is left out, and what is drawn on it and around it still draws.
    #[test]
    #[ignore = "draws on a GPU"]
    fn glass_is_left_out_when_its_pipeline_is_refused() {
        let glass = |renderer: &mut Renderer| {
            stripes(renderer);
            renderer.draw_backdrop_filters(CARD, [3.0; 4], &[Filter::Blur(3.0)]);
            label(renderer);
        };
        let plain = |renderer: &mut Renderer| {
            stripes(renderer);
            label(renderer);
        };

        let (refused, errors) = draw_css(Some("glass pipeline"), glass);
        let (plain, _) = draw_css(None, plain);
        let (drawn, _) = draw_css(None, glass);

        assert_eq!(errors, 0);
        assert_eq!(refused, plain);
        assert_eq!(pixel(&refused, 15, 9), [255, 0, 0]);
        // Drawn with its pipeline, the stripes under the glass blur.
        assert_ne!(drawn, plain);
    }

    /// A panel is drawn as a quad with the border of its top side.
    #[test]
    #[ignore = "draws on a GPU"]
    fn a_panel_draws_as_a_quad_when_its_pipeline_is_refused() {
        let red = Color::from_rgb(1.0, 0.0, 0.0);
        let blue = Color::from_rgb(0.0, 0.0, 1.0);
        let panel = |renderer: &mut Renderer| {
            white(renderer);
            renderer.fill_panel(Panel {
                bounds: CARD,
                radii: [Size::ZERO; 4],
                sides: [Side {
                    width: 2.0,
                    style: SideStyle::Solid,
                    color: red,
                }; 4],
                color: blue,
                exact: false,
            });
        };
        let quad = |renderer: &mut Renderer| {
            white(renderer);
            renderer.fill_quad(
                Quad {
                    bounds: CARD,
                    border: crate::core::Border {
                        color: red,
                        width: 2.0,
                        ..crate::core::Border::default()
                    },
                    ..Quad::default()
                },
                blue,
            );
        };

        let (refused, errors) = draw_css(Some("quad panel pipeline"), panel);
        let (quad, _) = draw_css(None, quad);

        assert_eq!(errors, 0);
        assert_eq!(refused, quad);
        assert_eq!(pixel(&refused, 20, 10), [0, 0, 255]);
        assert_eq!(pixel(&refused, 10, 10), [255, 0, 0]);
    }

    /// Blurred shapes that cannot share a texture are blurred one by one, and look the same.
    #[test]
    #[ignore = "draws on a GPU"]
    fn blurred_shapes_draw_apart_when_the_sheet_pipeline_is_refused() {
        use crate::graphics::color;
        use crate::graphics::mesh::SolidVertex2D;

        let wedges = |renderer: &mut Renderer| {
            quad(
                renderer,
                screen(),
                Color::from_rgb(0.1, 0.1, 0.12),
                Shadow::default(),
            );
            for index in 0..4 {
                let bounds = Rectangle::new(
                    Point::new(2.0 + index as f32 * 9.0, 4.0),
                    Size::new(12.0, 12.0),
                );
                let group = Group {
                    filters: vec![Filter::Blur(1.0)],
                    ..Group::default()
                };
                renderer.with_group(bounds, &group, |renderer| {
                    let vertex = |x: f32, y: f32| SolidVertex2D {
                        position: [bounds.x + x * bounds.width, bounds.y + y * bounds.height],
                        color: color::pack(Color::from_rgb(0.9, 0.3, 0.2)),
                    };
                    renderer.draw_mesh(Mesh::Solid {
                        buffers: Indexed {
                            vertices: vec![vertex(0.1, 0.9), vertex(0.5, 0.05), vertex(0.95, 0.7)],
                            indices: vec![0, 1, 2],
                        },
                        transformation: Transformation::IDENTITY,
                        clip_bounds: Rectangle::INFINITE,
                    });
                });
            }
        };

        let (refused, errors) = draw_css(Some("sheet pipeline"), wedges);
        let (drawn, _) = draw_css(None, wedges);

        assert_eq!(errors, 0);
        let apart = refused
            .iter()
            .zip(&drawn)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(apart <= 1, "{apart} apart");
        assert_ne!(pixel(&refused, 8, 12), [26, 26, 31]);
    }
}
