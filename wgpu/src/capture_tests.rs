//! What captures hold, what they cost, and what they leave on the frame.
use crate::cached_tests::{assert_same, content, frame, page, pixel, rectangle, renderer};
use crate::core::renderer::Quad;
use crate::core::{Color, Rectangle, Renderer as _, Shadow, Size, Transformation, Vector};
use crate::graphics::Viewport;
use crate::primitive::{self, Primitive, Renderer as _};
use crate::{Renderer, wgpu};

use std::sync::atomic::{AtomicUsize, Ordering};

const KEY: u64 = 7;

fn fill(renderer: &mut Renderer, bounds: Rectangle, color: Color) {
    let quad = Quad {
        bounds,
        ..Quad::default()
    };
    renderer.fill_quad(quad, color);
}

/// A primitive that counts its draws to find what it prepared, as a video does.
#[derive(Debug)]
struct Film;

struct FilmPipeline {
    pipeline: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    group: wgpu::BindGroup,
    prepared: AtomicUsize,
    rendered: AtomicUsize,
}

impl primitive::Pipeline for FilmPipeline {
    fn new(device: &wgpu::Device, _: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(
                "@group(0) @binding(0) var<uniform> rect: vec4<f32>;
                @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                    var at = array<vec2<f32>, 6>(vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(0.0, 1.0),
                        vec2(1.0, 0.0), vec2(1.0, 1.0), vec2(0.0, 1.0));
                    return vec4<f32>(mix(rect.xy, rect.zw, at[i]), 0.0, 1.0);
                }
                @fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0, 0.0, 0.0, 1.0); }"
                    .into(),
            ),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256 * 256,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &uniforms,
                    offset: 0,
                    size: std::num::NonZero::new(16),
                }),
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                targets: &[Some(format.into())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            pipeline,
            uniforms,
            group,
            prepared: AtomicUsize::new(0),
            rendered: AtomicUsize::new(0),
        }
    }
}

impl Primitive for Film {
    type Pipeline = FilmPipeline;

    fn prepare(
        &self,
        pipeline: &mut FilmPipeline,
        _: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        let size = viewport.logical_size();
        let x = |x: f32| x / size.width * 2.0 - 1.0;
        let y = |y: f32| 1.0 - y / size.height * 2.0;
        let rect = [
            x(bounds.x),
            y(bounds.y),
            x(bounds.x + bounds.width),
            y(bounds.y + bounds.height),
        ];
        let slot = pipeline.prepared.fetch_add(1, Ordering::Relaxed);
        queue.write_buffer(
            &pipeline.uniforms,
            slot as u64 * 256,
            bytemuck::cast_slice(&rect),
        );
        pipeline.rendered.store(0, Ordering::Relaxed);
    }

    fn render(
        &self,
        pipeline: &FilmPipeline,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        clip: &Rectangle<u32>,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&pipeline.pipeline);
        let slot = pipeline.rendered.fetch_add(1, Ordering::Relaxed);
        pipeline.prepared.store(0, Ordering::Relaxed);
        pass.set_bind_group(0, &pipeline.group, &[slot as u32 * 256]);
        pass.set_scissor_rect(clip.x, clip.y, clip.width, clip.height);
        pass.draw(0..6, 0..1);
    }
}

/// Videos in a page that is captured at rest, beside it, and in a capture in the page.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_primitive_that_counts_its_draws_is_drawn_in_a_capture_and_on_the_frame() {
    let inner = rectangle(60.0, 50.0, 30.0, 20.0);
    let draw_inner = |r: &mut Renderer| r.draw_primitive(inner, Film);
    let draw = |r: &mut Renderer, cached: bool| {
        fill(r, page(), Color::from_rgb(0.0, 0.0, 1.0));
        r.draw_primitive(rectangle(30.0, 24.0, 20.0, 12.0), Film);
        if cached {
            r.with_cached_draw(KEY + 1, inner, draw_inner);
        } else {
            draw_inner(r);
        }
    };
    let scene = |r: &mut Renderer, by: f32, cached: bool| {
        r.draw_primitive(rectangle(200.0, 100.0, 20.0, 10.0), Film);
        r.with_translation(Vector::new(by, 0.0), |r| {
            if cached {
                r.with_cached_draw(KEY, page(), |r| draw(r, true));
            } else {
                draw(r, false);
            }
        });
        r.draw_primitive(rectangle(240.0, 100.0, 20.0, 10.0), Film);
    };

    for by in [0.0, -25.0] {
        let plain = frame(&mut renderer(), 1.0, |r| scene(r, by, false));
        assert_eq!(pixel(&plain, 210, 105), [255, 0, 0, 255]);
        let mut cached = renderer();
        for step in 0..3 {
            let captured = frame(&mut cached, 1.0, |r| scene(r, by, true));
            assert_same(&captured, &plain, &format!("{by}, frame {step}"));
        }
        let moved = frame(&mut cached, 1.0, |r| r.draw_cached(KEY, page(), 1.0));
        assert_eq!(pixel(&moved, 40, 30), [255, 0, 0, 255]);
        assert_eq!(pixel(&moved, 75, 60), [255, 0, 0, 255]);
        assert_eq!(pixel(&moved, 55, 40), [0, 0, 255, 255]);
    }
}

/// A picture that goes up on the worker, as an encoded one is also decoded there.
#[cfg(all(feature = "image", not(target_arch = "wasm32")))]
#[test]
#[ignore = "needs a GPU adapter"]
fn a_capture_is_taken_again_when_an_image_it_lacks_arrives() {
    use crate::core::image::{Handle, Image, Renderer as _};

    let image = Image::new(Handle::from_rgba(1024, 1024, vec![255; 1024 * 1024 * 4]));
    let draw = |r: &mut Renderer| {
        fill(r, page(), Color::from_rgb(0.0, 0.0, 1.0));
        let bounds = Rectangle::new(page().position(), Size::new(1024.0, 1024.0));
        r.draw_image(image.clone(), bounds, page().shrink(10.0));
    };
    let mut cached = renderer();
    let first = frame(&mut cached, 1.0, |r| r.with_cached_draw(KEY, page(), draw));
    assert_eq!(pixel(&first, 60, 48), [0, 0, 255, 255]);

    let mut taken = 0;
    for _ in 0..50 {
        let shown = frame(&mut cached, 1.0, |r| {
            let by = Vector::new(taken as f32, 0.0);
            r.with_translation(by, |r| {
                if r.is_cached(KEY) {
                    r.draw_cached(KEY, page(), 1.0);
                } else {
                    assert!(!r.keep_cached(KEY));
                    taken += 1;
                    r.with_cached_draw(KEY, page(), draw);
                }
            });
        });
        if taken > 0 && cached.is_cached(KEY) && pixel(&shown, 60, 48) == [255; 4] {
            // It has all of it now, and is not taken again.
            let before = taken;
            for _ in 0..3 {
                let _ = frame(&mut cached, 1.0, |r| {
                    assert!(r.is_cached(KEY) && r.keep_cached(KEY));
                });
            }
            assert_eq!(taken, before);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("the image never reached the capture, taken {taken} times again");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_shadow_reaches_outside_content_that_is_captured_at_rest() {
    let draw = |r: &mut Renderer| {
        let quad = Quad {
            bounds: page(),
            shadow: Shadow {
                color: Color::BLACK,
                offset: Vector::new(0.0, 6.0),
                blur_radius: 8.0,
                ..Shadow::default()
            },
            ..Quad::default()
        };
        r.fill_quad(quad, Color::from_rgb(0.0, 0.0, 1.0));
    };
    for by in [0.0, -25.0] {
        let by = Vector::new(by, 0.0);
        let plain = frame(&mut renderer(), 1.0, |r| r.with_translation(by, draw));
        assert_ne!(pixel(&plain, 50, 84), [255; 4]);
        let mut cached = renderer();
        let captured = frame(&mut cached, 1.0, |r| {
            r.with_translation(by, |r| r.with_cached_draw(KEY, page(), draw));
        });
        assert_same(&captured, &plain, &format!("{by:?}"));

        // The capture itself is only what is inside the bounds.
        let placed = frame(&mut cached, 1.0, |r| r.draw_cached(KEY, page(), 1.0));
        assert_eq!(pixel(&placed, 50, 84), [255; 4]);
        assert_eq!(pixel(&placed, 50, 78), [0, 0, 255, 255]);
    }
}

/// Content drawn after an inner layer goes back under it, captured or not.
#[test]
#[ignore = "needs a GPU adapter"]
fn content_is_ordered_the_same_while_it_is_captured() {
    let draw = |r: &mut Renderer| {
        fill(r, page(), Color::from_rgb(0.0, 0.0, 1.0));
        r.with_layer(rectangle(50.0, 30.0, 30.0, 30.0), |r| {
            fill(r, page(), Color::from_rgb(1.0, 0.0, 0.0));
        });
        fill(r, rectangle(60.0, 40.0, 35.0, 35.0), Color::WHITE);
    };
    for by in [0.0, -25.0] {
        let moved = Vector::new(by, 0.0);
        let plain = frame(&mut renderer(), 1.0, |r| r.with_translation(moved, draw));
        let captured = frame(&mut renderer(), 1.0, |r| {
            r.with_translation(moved, |r| r.with_cached_draw(KEY, page(), draw));
        });
        assert_same(&captured, &plain, &format!("{by}"));
    }

    // What follows the content is over all of it.
    let covered = frame(&mut renderer(), 1.0, |r| {
        r.with_cached_draw(KEY, page(), draw);
        fill(r, rectangle(55.0, 35.0, 10.0, 10.0), Color::BLACK);
    });
    assert_eq!(pixel(&covered, 58, 38), [0, 0, 0, 255]);
}

/// A page that is captured is over what came before it and under what follows in every frame: in
/// the one that captures it, also where the window or a rounded clip cuts it, in those that draw
/// the capture, and in those that draw it live for its glass.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_captured_page_has_its_place_in_the_order_in_every_frame() {
    let window = rectangle(0.0, 0.0, 400.0, 320.0);
    let before = rectangle(80.0, 40.0, 10.0, 10.0);
    let cover = rectangle(55.0, 35.0, 10.0, 10.0);

    for (glass, rounded, x) in [
        (false, false, 0.0),
        (false, false, -30.0),
        (false, true, 0.0),
        (true, false, -30.0),
    ] {
        let mut cached = renderer();
        for step in 0..4_u8 {
            let x = x + f32::from(step);
            let page_and_cover = |r: &mut Renderer| {
                r.with_translation(Vector::new(x, 0.0), |r| {
                    r.with_layer(before, |r| fill(r, before, Color::BLACK));
                    if r.is_cached(KEY) {
                        r.draw_cached(KEY, page(), 1.0);
                    } else {
                        r.with_cached_draw(KEY, page(), |r| {
                            if glass {
                                r.draw_backdrop_blur(
                                    rectangle(70.0, 60.0, 20.0, 10.0),
                                    4.0,
                                    [0.0; 4],
                                    1.0,
                                    1.0,
                                );
                            }
                            r.with_layer(page(), |r| {
                                fill(r, page(), Color::from_rgb(1.0, 0.0, 0.0));
                            });
                        });
                    }
                    fill(r, cover, Color::BLACK);
                });
            };
            let pixels = frame(&mut cached, 1.0, |r| {
                if rounded {
                    r.with_layer_rounded(window, 12.0.into(), page_and_cover);
                } else {
                    page_and_cover(r);
                }
            });
            let what = format!("glass {glass}, rounded {rounded}, at {x}");
            let at = |left: f32, y| pixel(&pixels, (left + x) as u32, y);
            assert_eq!(at(85.0, 45), [255, 0, 0, 255], "before the page, {what}");
            assert_eq!(at(60.0, 40), [0, 0, 0, 255], "after the page, {what}");
        }
    }
}

/// What is drawn after a capture or a fade is ordered as it is without them.
#[test]
#[ignore = "needs a GPU adapter"]
fn content_after_a_capture_or_a_fade_keeps_its_order() {
    let corner = rectangle(200.0, 200.0, 20.0, 20.0);
    let card = |r: &mut Renderer| {
        fill(r, corner, Color::BLACK);
        fill(r, corner.shrink(4.0), Color::WHITE);
    };
    let after = |r: &mut Renderer| {
        r.with_layer(rectangle(50.0, 30.0, 30.0, 30.0), |r| {
            fill(r, page(), Color::from_rgb(1.0, 0.0, 0.0));
        });
        fill(
            r,
            rectangle(60.0, 40.0, 35.0, 35.0),
            Color::from_rgb(0.0, 0.0, 1.0),
        );
    };
    let plain = frame(&mut renderer(), 1.0, |r| {
        card(r);
        after(r);
    });
    assert_eq!(pixel(&plain, 70, 50), [255, 0, 0, 255]);
    assert_eq!(pixel(&plain, 90, 70), [0, 0, 255, 255]);

    let mut cached = renderer();
    let _ = frame(&mut cached, 1.0, |r| r.with_cached_draw(KEY, corner, card));
    let placed = frame(&mut cached, 1.0, |r| {
        r.draw_cached(KEY, corner, 1.0);
        after(r);
    });
    assert_same(&placed, &plain, "after a capture");

    let faded = frame(&mut renderer(), 1.0, |r| {
        r.with_opacity(corner, 0.5, card);
        after(r);
    });
    let shown = |pixels: &[u8]| pixels[..pixels.len() / 2].to_vec();
    assert_ne!(pixel(&faded, 201, 201), pixel(&plain, 201, 201));
    assert_same(&shown(&faded), &shown(&plain), "after a fade");

    let within = |opacity: f32| {
        frame(&mut renderer(), 1.0, |r| {
            r.with_opacity(page(), opacity, after);
        })
    };
    let (whole, faded) = (within(1.0), within(0.5));
    assert_eq!(pixel(&whole, 70, 50), [255, 0, 0, 255]);
    let faded = pixel(&faded, 70, 50);
    assert!(faded[0] == 255 && faded[1] == faded[2], "{faded:?}");
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_capture_drawn_fully_clear_is_there_when_it_fades_in() {
    let mut cached = renderer();
    let _ = frame(&mut cached, 1.0, |r| {
        r.with_cached_draw(KEY, page(), |r| fill(r, page(), Color::BLACK));
    });
    for _ in 0..3 {
        let clear = frame(&mut cached, 1.0, |r| r.draw_cached(KEY, page(), 0.0));
        assert_eq!(pixel(&clear, 60, 45), [255; 4]);
    }
    let shown = frame(&mut cached, 1.0, |r| r.draw_cached(KEY, page(), 1.0));
    assert_eq!(pixel(&shown, 60, 45), [0, 0, 0, 255]);
}

/// Primitives that their layer, or the window, cuts away before one that is shown.
#[test]
#[ignore = "needs a GPU adapter"]
fn a_primitive_that_is_cut_away_leaves_the_next_one_in_its_place() {
    let film = rectangle(40.0, 30.0, 20.0, 20.0);
    let draw = |r: &mut Renderer| {
        r.with_layer(page(), |r| {
            r.draw_primitive(rectangle(300.0, 200.0, 20.0, 20.0), Film);
            r.draw_primitive(rectangle(-50.0, 30.0, 20.0, 20.0), Film);
            // Less than a pixel of this one is in the layer.
            r.draw_primitive(rectangle(99.7, 30.0, 20.0, 20.0), Film);
            r.draw_primitive(film, Film);
        });
    };
    let check = |pixels: &[u8], what: &str| {
        assert_eq!(pixel(pixels, 50, 40), [255, 0, 0, 255], "{what}");
        assert_eq!(pixel(pixels, 30, 40), [255; 4], "{what}");
    };
    check(&frame(&mut renderer(), 1.0, draw), "plain");

    let mut cached = renderer();
    for step in 0..2 {
        let captured = frame(&mut cached, 1.0, |r| r.with_cached_draw(KEY, page(), draw));
        check(&captured, &format!("captured, frame {step}"));
    }
    let placed = frame(&mut cached, 1.0, |r| r.draw_cached(KEY, page(), 1.0));
    check(&placed, "from the capture");
}

/// Small cards on the window of a phone.
#[test]
#[ignore = "needs a GPU adapter"]
fn small_captures_take_small_textures() {
    let viewport = Viewport::with_physical_size(Size::new(1080, 2400), 2.625);
    let window = Rectangle::with_size(viewport.logical_size());
    let mut cached = renderer();
    let mut step = |draw: &dyn Fn(&mut Renderer, u64, Rectangle)| {
        cached.reset(window);
        cached.hint(2.625);
        for card in 0..20 {
            let bounds = rectangle(10.0, 10.0 + card as f32 * 42.0, 180.0, 36.0);
            draw(&mut cached, card, bounds);
        }
        cached.render_offscreen(&viewport, Color::WHITE);
        cached.cached_draw_state.held()
    };
    let frame = 1080 * 2400;
    let card = 474 * 96;
    let captured = step(&|r, card, bounds| {
        r.with_cached_draw(card, bounds, |r| fill(r, bounds, Color::BLACK));
    });
    assert!(captured <= frame + 20 * card, "{captured} pixels");
    let drawn = step(&|r, card, bounds| r.draw_cached(card, bounds, 0.9));
    assert!(drawn >= frame / 4 && drawn <= 20 * card, "{drawn} pixels");
    let _ = step(&|_, _, _| {});
    assert_eq!(step(&|_, _, _| {}), 0);
}

/// Out of memory, a texture may hold nothing: it is not drawn from again, and not taken again
/// for as long as the content moves.
#[test]
#[ignore = "needs a GPU adapter"]
fn content_is_drawn_live_after_the_gpu_ran_out_of_memory() {
    let slide = |r: &mut Renderer, step: usize, capture: bool| {
        let by = Transformation::translate(step as f32 * 3.3 - 12.0, 4.0);
        r.with_transformation(by, |r| {
            if !capture {
                content(r);
            } else if r.is_cached(KEY) {
                r.draw_cached(KEY, page(), 1.0);
            } else {
                r.with_cached_draw(KEY, page(), content);
            }
        });
    };
    let mut cached = renderer();
    for step in 0..8 {
        if step == 3 {
            assert!(cached.is_cached(KEY));
            cached.release_memory();
        }
        let shown = frame(&mut cached, 1.0, |r| slide(r, step, true));
        if step >= 3 {
            let live = frame(&mut renderer(), 1.0, |r| slide(r, step, false));
            assert_same(&shown, &live, &format!("step {step}"));
            assert!(!cached.is_cached(KEY));
        }
    }

    // A window of another size has other needs.
    let _ = frame(&mut cached, 1.5, |r| slide(r, 8, true));
    let _ = frame(&mut cached, 1.5, |r| slide(r, 8, true));
    assert!(cached.is_cached(KEY));

    // And what a frame has no use for is free again.
    cached.release_memory();
    let _ = frame(&mut cached, 1.5, |r| slide(r, 9, true));
    assert!(!cached.is_cached(KEY));
    let _ = frame(&mut cached, 1.5, |_| {});
    let _ = frame(&mut cached, 1.5, |r| slide(r, 10, true));
    assert!(cached.is_cached(KEY));
}
