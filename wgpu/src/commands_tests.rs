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

#[test]
fn a_part_ends_after_400_passes() {
    let engine = crate::health_tests::noop_engine();
    let target = target(&engine.device);

    for (passes, expected) in [
        (0, vec![0]),
        (1, vec![1]),
        (400, vec![400]),
        (401, vec![400, 1]),
        (1500, vec![400, 400, 400, 300]),
    ] {
        let mut commands = Commands::new(&engine.device);
        for _ in 0..passes {
            pass(&mut commands, &target);
        }
        let submitted = commands.finish().submit(&engine.queue);

        assert!(submitted.is_some());
        assert_eq!(parts::take(), expected, "{passes} passes");
    }
    assert_eq!(engine.health().error_count(), 0);
}

/// Its own passes are not seen, so it is taken for eight.
#[test]
fn a_primitive_that_records_passes_takes_room_for_them() {
    let engine = crate::health_tests::noop_engine();
    let target = target(&engine.device);
    let mut commands = Commands::new(&engine.device);

    for _ in 0..395 {
        pass(&mut commands, &target);
    }
    let _ = commands.for_primitive();
    pass(&mut commands, &target);
    let _ = commands.finish().submit(&engine.queue);

    assert_eq!(parts::take(), [395, 9]);
}

#[cfg(all(feature = "css", feature = "geometry"))]
mod drawn {
    use super::parts;
    use crate::Renderer;
    use crate::core::{Color, Point, Rectangle, Renderer as _, Size, Vector};
    use crate::sheet_tests::random::{self, renderer};
    use crate::sheet_tests::{blurred, draw};

    /// The pixels of what `draw` draws in parts of `most` passes, and the passes of each.
    fn in_parts(most: usize, draw: impl FnOnce() -> Vec<u8>) -> (Vec<u8>, Vec<usize>) {
        let _ = parts::take();
        parts::set_most(Some(most));
        let pixels = draw();
        parts::set_most(None);

        (pixels, parts::take())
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
        let (mut renderer, mut whole) = (renderer(), renderer());
        renderer.keep_blurs = true;
        whole.keep_blurs = true;

        for count in [1, 130, 400, 1500] {
            let scene = |renderer: &mut Renderer| shapes(renderer, count);
            let (expected, all) = in_parts(usize::MAX, || draw(&mut whole, &scene, 1.0));
            let _ = parts::take();
            let pixels = draw(&mut renderer, &scene, 1.0);
            let parts = parts::take();
            println!("{count} shapes: {all:?} passes, in parts {parts:?}");

            assert_eq!(all.len(), 1);
            assert_eq!(all[0], parts.iter().sum::<usize>());
            assert!(all[0] >= count * 2, "{count} shapes take {all:?} passes");
            let (last, full) = parts.split_last().expect("a part");
            assert!(full.iter().all(|passes| *passes == 400), "{parts:?}");
            assert!((1..=400).contains(last), "{parts:?}");
            assert!(pixels == expected, "{count} shapes differ in parts");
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
        let (mut shared, mut alone) = (renderer(), renderer());
        alone.keep_blurs = true;

        for seed in 0..seeds {
            let (scene, scale) = (random::scene(seed), random::scale(seed));
            for renderer in [&mut shared, &mut alone] {
                let mut draw = |most| in_parts(most, || random::draw(renderer, &scene, scale));
                let (expected, all) = draw(usize::MAX);
                for most in [1, 7, 400] {
                    let (pixels, parts) = draw(most);

                    assert_eq!(parts.len(), all[0].div_ceil(most).max(1));
                    assert!(pixels == expected, "seed {seed} in parts of {most}");
                }
            }
        }
        for renderer in [shared, alone] {
            assert_eq!(renderer.engine.health().error_count(), 0);
        }
    }
}
