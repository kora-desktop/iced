#![allow(missing_docs)]
use criterion::{Bencher, Criterion, criterion_group, criterion_main};

use iced::alignment;
use iced::mouse;
use iced::widget::{canvas, scrollable, stack, text};
use iced::{Color, Element, Font, Length, Pixels, Point, Rectangle, Size, Theme};
use iced_wgpu::Renderer;
use iced_wgpu::wgpu;

criterion_main!(benches);
criterion_group!(benches, wgpu_benchmark);

#[allow(unused_results)]
pub fn wgpu_benchmark(c: &mut Criterion) {
    use iced_futures::futures::executor;
    use iced_wgpu::wgpu;

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::all(),
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });

    let adapter = executor::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .expect("request adapter");

    let (device, queue) = executor::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: None,
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        trace: wgpu::Trace::Off,
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        default_queue: wgpu::QueueDescriptor::default(),
    }))
    .expect("request device");

    c.bench_function("wgpu — canvas (light)", |b| {
        benchmark(b, &adapter, &device, &queue, |_| scene(10));
    });
    c.bench_function("wgpu — canvas (heavy)", |b| {
        benchmark(b, &adapter, &device, &queue, |_| scene(1_000));
    });

    c.bench_function("wgpu - solid quads (heavy)", |b| {
        benchmark(b, &adapter, &device, &queue, |_| quads(32, false));
    });
    c.bench_function("wgpu - gradient quads (light)", |b| {
        benchmark(b, &adapter, &device, &queue, |_| quads(1, true));
    });
    c.bench_function("wgpu - gradient quads (heavy)", |b| {
        benchmark(b, &adapter, &device, &queue, |_| quads(32, true));
    });

    c.bench_function("wgpu - solid quads, presented again (heavy)", |b| {
        benchmark_with(b, &adapter, &device, &queue, false, |_| quads(32, false));
    });
    c.bench_function("wgpu - gradient quads, presented again (heavy)", |b| {
        benchmark_with(b, &adapter, &device, &queue, false, |_| quads(32, true));
    });

    c.bench_function("wgpu - layered text (light)", |b| {
        benchmark(b, &adapter, &device, &queue, |_| layered_text(10));
    });
    c.bench_function("wgpu - layered text (heavy)", |b| {
        benchmark(b, &adapter, &device, &queue, |_| layered_text(1_000));
    });

    c.bench_function("wgpu - dynamic text (light)", |b| {
        benchmark(b, &adapter, &device, &queue, |i| dynamic_text(1_000, i));
    });
    c.bench_function("wgpu - dynamic text (heavy)", |b| {
        benchmark(b, &adapter, &device, &queue, |i| dynamic_text(100_000, i));
    });

    c.bench_function("wgpu - advanced shaping (light)", |b| {
        benchmark(b, &adapter, &device, &queue, |i| advanced_shaping(1_000, i));
    });
    c.bench_function("wgpu - advanced shaping (heavy)", |b| {
        benchmark(b, &adapter, &device, &queue, |i| {
            advanced_shaping(100_000, i)
        });
    });
}

fn benchmark<'a>(
    bencher: &mut Bencher<'_>,
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    view: impl Fn(usize) -> Element<'a, (), Theme, Renderer>,
) {
    benchmark_with(bencher, adapter, device, queue, true, view);
}

/// With `redraw` off the scene is built and drawn once, and each iteration only
/// presents it again: layout and widget drawing drop out and what is left is the
/// renderer's own work, preparation plus the GPU.
fn benchmark_with<'a>(
    bencher: &mut Bencher<'_>,
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    redraw: bool,
    view: impl Fn(usize) -> Element<'a, (), Theme, Renderer>,
) {
    use iced_wgpu::graphics;
    use iced_wgpu::graphics::{Antialiasing, Shell};
    use iced_wgpu::wgpu;
    use iced_winit::core;
    use iced_winit::runtime;

    let format = wgpu::TextureFormat::Bgra8UnormSrgb;

    let engine = iced_wgpu::Engine::new(
        adapter,
        device.clone(),
        queue.clone(),
        format,
        Some(Antialiasing::MSAAx4),
        Shell::headless(),
    );

    let mut renderer = Renderer::new(engine, Font::DEFAULT, Pixels::from(16));

    let viewport = graphics::Viewport::with_physical_size(Size::new(3840, 2160), 2.0);

    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 3840,
            height: 2160,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });

    let texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());

    let mut i = 0;
    let mut cache = Some(runtime::user_interface::Cache::default());

    let mut draw = |renderer: &mut Renderer, i: usize| {
        let mut user_interface = runtime::UserInterface::build(
            view(i),
            viewport.logical_size(),
            cache.take().unwrap(),
            renderer,
        );

        user_interface.draw(
            renderer,
            &Theme::Dark,
            &core::renderer::Style {
                text_color: Color::WHITE,
            },
            mouse::Cursor::Unavailable,
        );

        cache = Some(user_interface.into_cache());
    };

    if !redraw {
        draw(&mut renderer, 0);
    }

    bencher.iter(|| {
        if redraw {
            draw(&mut renderer, i);
        }

        let submission = renderer.present(Some(Color::BLACK), format, &texture_view, &viewport);

        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: submission,
            timeout: None,
        });

        i += 1;
    });
}

fn scene<'a, Message: 'a>(n: usize) -> Element<'a, Message, Theme, Renderer> {
    struct Scene {
        n: usize,
    }

    impl<Message, Theme> canvas::Program<Message, Theme, Renderer> for Scene {
        type State = canvas::Cache<Renderer>;

        fn draw(
            &self,
            cache: &Self::State,
            renderer: &Renderer,
            _theme: &Theme,
            bounds: Rectangle,
            _cursor: mouse::Cursor,
        ) -> Vec<canvas::Geometry<Renderer>> {
            vec![cache.draw(renderer, bounds.size(), |frame| {
                for i in 0..self.n {
                    frame.fill_rectangle(
                        Point::new(0.0, i as f32),
                        Size::new(10.0, 10.0),
                        Color::WHITE,
                    );
                }

                for i in 0..self.n {
                    frame.fill_text(canvas::Text {
                        content: i.to_string(),
                        position: Point::new(0.0, i as f32),
                        color: Color::BLACK,
                        size: Pixels::from(16),
                        line_height: text::LineHeight::default(),
                        font: Font::DEFAULT,
                        align_x: text::Alignment::Left,
                        align_y: alignment::Vertical::Top,
                        shaping: text::Shaping::Basic,
                        wrapping: text::Wrapping::default(),
                        ellipsis: text::Ellipsis::default(),
                        letter_spacing: None,
                        max_width: f32::INFINITY,
                    });
                }
            })]
        }
    }

    canvas(Scene { n })
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn layered_text<'a, Message: 'a>(n: usize) -> Element<'a, Message, Theme, Renderer> {
    stack((0..n).map(|i| text!("I am paragraph {i}!").into()))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn dynamic_text<'a, Message: 'a>(n: usize, i: usize) -> Element<'a, Message, Theme, Renderer> {
    const LOREM_IPSUM: &str = include_str!("ipsum.txt");

    scrollable(
        text!(
            "{}... Iteration {i}",
            std::iter::repeat(LOREM_IPSUM.chars())
                .flatten()
                .take(n)
                .collect::<String>(),
        )
        .size(10),
    )
    .into()
}

fn advanced_shaping<'a, Message: 'a>(n: usize, i: usize) -> Element<'a, Message, Theme, Renderer> {
    const LOREM_IPSUM: &str = include_str!("ipsum.txt");

    scrollable(
        text!(
            "{}... Iteration {i} 😎",
            std::iter::repeat(LOREM_IPSUM.chars())
                .flatten()
                .take(n)
                .collect::<String>(),
        )
        .shaping(text::Shaping::Advanced)
        .size(10),
    )
    .into()
}

/// Rounded, bordered cells filling the viewport, `layers` deep. The gradient
/// variant paints every cell with a four-stop linear gradient, the solid one
/// with a flat colour, so the pair differs only in the quad pipeline used.
fn quads<'a, Message: 'a>(layers: usize, gradient: bool) -> Element<'a, Message, Theme, Renderer> {
    use iced::widget::{column, container, row};
    use iced::{Background, Border, Gradient, gradient};

    const COLUMNS: usize = 8;
    const ROWS: usize = 4;

    let cell = move |layer: usize, x: usize, y: usize| {
        let t = ((x + y + layer) % 7) as f32 / 7.0;
        let background = if gradient {
            Background::Gradient(Gradient::Linear(
                gradient::Linear::new(0.5 + t)
                    .add_stop(0.0, Color::from_rgb(0.9, 0.2 + t * 0.5, 0.2))
                    .add_stop(0.35, Color::from_rgb(0.9, 0.8, 0.2 + t * 0.5))
                    .add_stop(0.7, Color::from_rgb(0.2, 0.8, 0.5))
                    .add_stop(1.0, Color::from_rgb(0.2 + t * 0.5, 0.3, 0.9)),
            ))
        } else {
            Background::Color(Color::from_rgb(0.9, 0.5 + t * 0.4, 0.3))
        };

        container("")
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(background),
                border: Border {
                    color: Color::WHITE,
                    width: 2.0,
                    radius: 10.0.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            })
    };

    let layer = move |layer: usize| {
        column((0..ROWS).map(|y| {
            row((0..COLUMNS).map(|x| cell(layer, x, y).into()))
                .height(Length::Fill)
                .into()
        }))
        .width(Length::Fill)
        .height(Length::Fill)
    };

    stack((0..layers).map(|i| layer(i).into())).into()
}
