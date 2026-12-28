//! A frame with very many render passes goes to the GPU in parts, and looks the same. Those that
//! draw need a GPU, so they are ignored by default; run them with
//! `cargo test -p iced_wgpu -- --ignored commands_tests` on a machine with one.
use crate::commands::{Commands, parts};

fn target(device: &wgpu::Device) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d::default(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

fn pass(commands: &mut Commands, target: &wgpu::TextureView) {
    let _ = commands.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations::default(),
        })],
        ..wgpu::RenderPassDescriptor::default()
    });
}

/// The command buffers of each part of a frame of `passes`, with a copy before each when `copies`.
fn parts_of(passes: usize, copies: bool) -> Vec<usize> {
    let engine = crate::health_tests::noop_engine();
    let target = target(&engine.device);
    let mut commands = Commands::new(&engine.device);

    let _ = parts::take();
    for _ in 0..passes {
        if copies {
            commands.insert_debug_marker("a copy");
        }
        pass(&mut commands, &target);
    }
    let submitted = commands.finish().submit(&engine.queue);

    assert!(submitted.is_some());
    assert_eq!(engine.health().error_count(), 0);
    parts::take()
}

#[test]
fn a_part_ends_after_200_command_buffers() {
    assert_eq!(parts_of(0, false), [0]);
    assert_eq!(parts_of(1, false), [2]);
    assert_eq!(parts_of(100, false), [200]);
    assert_eq!(parts_of(101, false), [200, 2]);
    assert_eq!(parts_of(1500, false), [200; 15]);
}

#[test]
fn copies_between_two_passes_count_once() {
    assert_eq!(parts_of(66, true), [198]);
    // The copy before the 67th pass is recorded already when the part ends.
    assert_eq!(parts_of(67, true), [199, 2]);

    let engine = crate::health_tests::noop_engine();
    let mut commands = Commands::new(&engine.device);
    for _ in 0..500 {
        commands.insert_debug_marker("a copy");
    }
    let _ = commands.finish();

    assert_eq!(parts::take(), [1]);
}

/// Its own passes are not seen, so it is taken for eight with copies between.
#[test]
fn a_primitive_that_records_passes_takes_room_for_them() {
    let engine = crate::health_tests::noop_engine();
    let target = target(&engine.device);
    let mut commands = Commands::new(&engine.device);

    for _ in 0..90 {
        pass(&mut commands, &target);
    }
    let _ = commands.for_primitive();
    pass(&mut commands, &target);
    let _ = commands.finish().submit(&engine.queue);

    assert_eq!(parts::take(), [180, 26]);
}

/// Adreno's kernel driver writes at most eight submissions into its ring at once, the others wait
/// in memory. Which eight, of which frames, windows and programs, is not ours to say.
#[test]
fn the_ring_has_room_for_any_eight_parts() {
    const RING: usize = 8191;
    /// Command buffers wgpu and the driver add to a submission: seven were seen on an Adreno.
    const ADDED: usize = 10;

    let mut waiting: Vec<_> = [(4035, false), (1500, true), (100, false), (66, true)]
        .into_iter()
        .flat_map(|(passes, copies)| parts_of(passes, copies))
        .collect();
    waiting.sort_unstable_by(|a, b| b.cmp(a));

    let words: usize = waiting[..8]
        .iter()
        .map(|buffers| 124 + 4 * (buffers + ADDED))
        .sum();
    assert!(words <= RING, "{words} words of {RING}");
}

#[cfg(all(feature = "css", feature = "geometry"))]
mod drawn {
    use super::parts;
    use crate::Renderer;
    use crate::core::{Color, Point, Rectangle, Renderer as _, Size, Vector};
    use crate::sheet_tests::random::{self, apart, renderer};
    use crate::sheet_tests::{blurred, draw};

    /// The pixels of what `draw` draws in parts of `most` command buffers, and those of each part.
    fn in_parts(most: usize, draw: impl FnOnce() -> Vec<u8>) -> (Vec<u8>, Vec<usize>) {
        let _ = parts::take();
        parts::set_most(Some(most));
        let pixels = draw();
        parts::set_most(None);
        let parts = parts::take();

        // One more where something is copied after the last pass.
        assert!(parts.iter().all(|part| *part <= most + 1), "{parts:?}");
        (pixels, parts)
    }

    /// Blurred shapes, some over one another, each on a texture of its own.
    fn shapes(renderer: &mut Renderer, count: usize) {
        for index in 0..count {
            let at = Point::new((index * 37 % 380) as f32, (index * 53 % 280) as f32);
            let shape = Rectangle::new(at, Size::new(14.0, 10.0));
            let [red, green] = [index % 7, index % 11].map(|part| part as f32 / 11.0);
            let color = Color::from_rgba(red, green, 0.8, 0.7);
            renderer.with_translation(Vector::new(0.3, 0.6), |renderer| {
                blurred(renderer, shape.expand(9.0), shape, 3.0, color);
            });
        }
    }

    #[test]
    #[ignore = "needs a GPU adapter"]
    fn a_frame_of_very_many_blurred_shapes_goes_out_in_parts() {
        let (mut renderer, mut other) = (renderer(), renderer());
        renderer.keep_blurs = true;
        other.keep_blurs = true;

        for count in [1, 130, 400, 1500] {
            let scene = |renderer: &mut Renderer| shapes(renderer, count);
            // Never whole, which is what hangs the GPU: cut at other places.
            let (expected, others) = in_parts(130, || draw(&mut other, &scene, 1.0));
            let (pixels, parts) = in_parts(200, || draw(&mut renderer, &scene, 1.0));
            let all: usize = parts.iter().sum();
            println!("{count} shapes: {all} command buffers, in parts {parts:?}");

            assert_eq!(others.iter().sum::<usize>(), all);
            assert!(all >= count * 4, "{count} shapes take {all}");
            assert_eq!(parts.len() > 1, all > 200, "{parts:?}");
            assert!(
                pixels == expected,
                "{count} shapes differ (pixels, by up to, first): {:?}",
                apart(&pixels, &expected, 0, 400),
            );
        }
        assert_eq!(renderer.engine.health().error_count(), 0);
    }

    #[test]
    #[ignore = "needs a GPU adapter"]
    fn random_drawings_look_the_same_in_parts() {
        let seeds = std::env::var("SHEET_SEEDS")
            .ok()
            .and_then(|seeds| seeds.parse().ok())
            .unwrap_or(4);
        // The two of a pair draw the same scenes in the same order: on some GPUs the first drawing
        // of a scene differs from the next by a rounding, whatever the parts.
        let mut pairs = [false, true].map(|alone| {
            [(); 2].map(|()| {
                let mut renderer = renderer();
                renderer.keep_blurs = alone;
                renderer
            })
        });
        let mut differ = 0;

        for seed in 0..seeds {
            let (scene, scale) = (random::scene(seed), random::scale(seed));
            let draw = |renderer: &mut Renderer, most| {
                in_parts(most, || random::draw(renderer, &scene, scale)).0
            };
            for [renderer, other] in &mut pairs {
                for most in [2, 14, 130] {
                    let (expected, pixels) = (draw(renderer, 200), draw(other, most));
                    if pixels != expected {
                        differ += 1;
                        println!(
                            "seed {seed} in parts of {most} (pixels, by up to, first): {:?}",
                            apart(&pixels, &expected, 0, (random::WIDTH * scale) as u32),
                        );
                    }
                }
            }
        }
        assert_eq!(differ, 0, "drawings differ in other parts");
        for renderer in pairs.iter().flatten() {
            assert_eq!(renderer.engine.health().error_count(), 0);
        }
    }
}
