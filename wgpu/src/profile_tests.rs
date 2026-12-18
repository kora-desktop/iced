//! The frame profiler on a phone's chat page while it scrolls: what each frame may draw.
//!
//! The counters do not depend on the GPU, so these hold on every machine; they draw on a GPU,
//! so they are ignored by default. Run them with
//! `cargo test -p iced_wgpu --features profile -- --ignored profile_tests`.
use crate::Renderer;
use crate::core::profile::{self, Label};
use crate::core::renderer::{Headless, Quad};
use crate::core::{
    Background, Border, Color, Font, Gradient, Pixels, Rectangle, Renderer as _, Size, gradient,
};
use crate::graphics::Viewport;
use crate::graphics::profile::{Frame, set_active, take_frames};

const WIDTH: f32 = 195.0;
const HEIGHT: f32 = 422.0;
const SCALE: f32 = 2.0;

const ROWS: Label = Label::new("virtual_list", "chat_rows");
const TAB_BAR: Label = Label::new("glass", "tab_bar");
const EDGE_FADE: Label = Label::new("edge_fade", "top");

fn renderer() -> Renderer {
    let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter");
    renderer.reset(screen());
    renderer
}

fn screen() -> Rectangle {
    Rectangle::with_size(Size::new(WIDTH, HEIGHT))
}

fn viewport() -> Viewport {
    Viewport::with_physical_size(
        Size::new((WIDTH * SCALE) as u32, (HEIGHT * SCALE) as u32),
        SCALE,
    )
}

/// Chat's page scrolled by `scroll`: rows of bubbles, a fade under the top edge and a glass
/// tab bar over the bottom.
fn chat(renderer: &mut Renderer, scroll: f32) {
    renderer.fill_quad(
        Quad {
            bounds: screen(),
            ..Quad::default()
        },
        Color::from_rgb8(0xf4, 0xf1, 0xec),
    );

    profile::draw(renderer, ROWS, |renderer| {
        renderer.with_layer(screen(), |renderer| {
            for row in 0..12 {
                let y = row as f32 * 44.0 - scroll;
                renderer.fill_quad(
                    Quad {
                        bounds: Rectangle::new(
                            [if row % 2 == 0 { 12.0 } else { 60.0 }, y].into(),
                            Size::new(123.0, 36.0),
                        ),
                        border: Border::default().rounded(14.0),
                        ..Quad::default()
                    },
                    Color::from_rgb8(0xff, 0xff, 0xff),
                );
            }
        });
    });

    profile::draw(renderer, EDGE_FADE, |renderer| {
        renderer.with_layer(
            Rectangle::new([0.0, 0.0].into(), Size::new(WIDTH, 24.0)),
            |r| {
                r.fill_quad(
                    Quad {
                        bounds: Rectangle::new([0.0, 0.0].into(), Size::new(WIDTH, 24.0)),
                        ..Quad::default()
                    },
                    Background::Gradient(Gradient::Linear(
                        gradient::Linear::new(std::f32::consts::FRAC_PI_2)
                            .add_stop(0.0, Color::from_rgba8(0xf4, 0xf1, 0xec, 1.0))
                            .add_stop(1.0, Color::from_rgba8(0xf4, 0xf1, 0xec, 0.0)),
                    )),
                );
            },
        );
    });

    profile::draw(renderer, TAB_BAR, |renderer| {
        let bar = Rectangle::new([16.0, HEIGHT - 72.0].into(), Size::new(WIDTH - 32.0, 56.0));
        renderer.with_layer(bar, |renderer| {
            renderer.draw_backdrop_blur(bar, 16.0, [28.0; 4], 1.0, 1.0);
            renderer.start_post_blur_layer(bar);
            renderer.fill_quad(
                Quad {
                    bounds: bar,
                    border: Border::default().rounded(28.0),
                    ..Quad::default()
                },
                Color::from_rgba8(0xff, 0xff, 0xff, 0.6),
            );
            renderer.end_post_blur_layer();
        });
    });
}

/// Draws the page at each scroll offset, one frame each, and returns their reports.
fn frames(scrolls: &[f32]) -> Vec<Frame> {
    set_active(true);
    let _ = take_frames();
    let mut renderer = renderer();

    let draw = |renderer: &mut Renderer, scroll: Option<f32>| {
        renderer.reset(screen());
        if let Some(scroll) = scroll {
            chat(renderer, scroll);
        }
        renderer.render_offscreen(&viewport(), Color::WHITE);
    };
    for scroll in scrolls {
        draw(&mut renderer, Some(*scroll));
    }

    // Timestamps come back a few frames later.
    let mut frames = Vec::new();
    for _ in 0..16 {
        frames.extend(take_frames());
        if frames
            .iter()
            .filter(|frame| frame.number < scrolls.len() as u64)
            .count()
            == scrolls.len()
        {
            break;
        }
        draw(&mut renderer, None);
    }
    frames.retain(|frame| frame.number < scrolls.len() as u64);
    frames.sort_by_key(|frame| frame.number);
    assert_eq!(frames.len(), scrolls.len(), "a report for every frame");
    frames
}

#[test]
#[ignore = "draws on a GPU"]
fn a_scrolling_chat_frame_stays_within_its_budget() {
    let frames = frames(&[0.0, 8.0, 16.0]);
    let screen_area = u64::from((WIDTH * SCALE) as u32) * u64::from((HEIGHT * SCALE) as u32);

    for frame in &frames[1..] {
        let counters = frame.counters;
        println!("{counters:?}\n{:?} ns: {:?}", frame.gpu_nanos, frame.labels);

        // Only the tab bar's glass blurs: a blur over the whole page, as an edge blur drew on
        // 12-14, costs a phone ~4 ms a frame.
        assert!(
            counters.blurred_area <= screen_area / 4,
            "blurred pixels: {} of a {screen_area} pixel screen",
            counters.blurred_area
        );
        // Today's passes; more means each frame stores and loads the whole target again.
        assert!(counters.blur_passes <= 8, "blur passes: {counters:?}");
        assert!(counters.passes <= 9, "passes: {counters:?}");
        assert!(
            counters.offscreen_passes <= 5,
            "offscreen passes: {counters:?}"
        );
        assert!(counters.draw_calls <= 12, "draw calls: {counters:?}");
        assert_eq!(counters.layers, 4, "layers: {counters:?}");
        assert_eq!(counters.gradients, 1, "one edge fade");
        assert_eq!(
            counters.pipelines, 0,
            "pipelines are built by the first frame"
        );

        for label in [ROWS, EDGE_FADE, TAB_BAR] {
            let spent = frame
                .labels
                .iter()
                .find(|spent| spent.label == Some(label))
                .unwrap_or_else(|| panic!("{label} in {:?}", frame.labels));
            assert!(spent.layers >= 1, "{label} owns its layers");
            assert!(spent.draw_nanos > 0, "{label} drew on the CPU");
        }
        if let Some(gpu) = frame.gpu_nanos {
            let labelled: u64 = frame.labels.iter().map(|spent| spent.gpu_nanos).sum();
            assert!(
                labelled <= gpu,
                "labels split the frame's {gpu} ns, not more"
            );
        }
    }
}

#[test]
#[ignore = "draws on a GPU"]
fn a_frame_writes_a_json_report() {
    let frames = frames(&[0.0]);
    let mut json = String::new();
    frames[0].write_json(&mut json);

    assert!(json.contains("\"label\":\"glass:tab_bar\""), "{json}");
    assert!(json.contains("\"blur_passes\":"), "{json}");
}
