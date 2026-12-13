//! The first page that moves finds its pipelines built. These draw on a GPU, so they are
//! ignored by default; run them with `cargo test -p iced_wgpu -- --ignored warm_tests` on a
//! machine with one.
use crate::Renderer;
use crate::core::renderer::{Headless, Quad};
use crate::core::{Border, Color, Font, Pixels, Rectangle, Renderer as _, Shadow, Size, Vector};
use crate::graphics::Viewport;

use std::cell::Cell;

thread_local! {
    static BUILT: Cell<u32> = const { Cell::new(0) };
}

/// Counts a lazy pipeline this thread built.
pub(crate) fn built() {
    BUILT.with(|built| built.set(built.get() + 1));
}

const WINDOW: Size = Size::new(60.0, 80.0);

fn renderer() -> Renderer {
    futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter")
}

fn card(renderer: &mut Renderer, shadow: Shadow) {
    renderer.fill_quad(
        Quad {
            bounds: Rectangle::new([10.0, 10.0].into(), Size::new(30.0, 40.0)),
            border: Border::default().rounded(6.0),
            shadow,
            ..Quad::default()
        },
        Color::WHITE,
    );
}

/// How many pipelines this thread builds to draw a frame.
fn builds(renderer: &mut Renderer, frame: impl FnOnce(&mut Renderer)) -> u32 {
    let before = BUILT.with(Cell::get);
    renderer.reset(Rectangle::with_size(WINDOW));
    frame(renderer);
    renderer.render_offscreen(
        &Viewport::with_physical_size(Size::new(60, 80), 1.0),
        Color::BLACK,
    );
    BUILT.with(Cell::get) - before
}

/// A card lifted over the page beneath, its content fading: the first frame of a zoom.
fn lifted(renderer: &mut Renderer) {
    card(
        renderer,
        Shadow {
            color: Color::BLACK,
            offset: Vector::new(0.0, 4.0),
            blur_radius: 8.0,
            ..Shadow::default()
        },
    );
    renderer.with_opacity(Rectangle::with_size(WINDOW), 0.5, |renderer| {
        card(renderer, Shadow::default());
    });
}

#[test]
#[ignore = "needs a GPU adapter"]
fn the_first_shadow_and_group_build_no_pipeline() {
    let still = |renderer: &mut Renderer| card(renderer, Shadow::default());

    let mut cold = renderer();
    let _ = builds(&mut cold, still);
    assert!(builds(&mut cold, lifted) > 0, "the frame needs lazy ones");

    let mut warm = renderer();
    let _ = builds(&mut warm, still);
    if let Some(warming) = warm.engine.presented() {
        warming.join().expect("the pipelines build");
    }
    assert!(
        warm.engine.presented().is_none(),
        "only the first frame starts it"
    );
    assert_eq!(builds(&mut warm, lifted), 0);
}
