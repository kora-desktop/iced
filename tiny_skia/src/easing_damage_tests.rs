//! Controls that ease from one look to the next are drawn again where they are, and only there.
use crate::core::{Color, Font, Pixels, Rectangle, Renderer as _, Size, renderer::Headless as _};
use crate::graphics::damage;
use crate::{Layer, Renderer};

#[path = "../../widget/tests/easing/scene.rs"]
mod scene;

fn new() -> Renderer {
    Renderer::new(Font::DEFAULT, Pixels(16.0))
}

#[test]
fn a_look_that_eases_is_drawn_again_in_full_and_nothing_else_is() {
    for scale in [1.0, 1.5] {
        let size = scene::SIZE * scale;
        let size = Size::new(size.width.round() as u32, size.height.round() as u32);
        let screen = Rectangle::with_size(scene::SIZE);
        let mut kept = new();
        let mut last: Option<Vec<Layer>> = None;

        scene::play(&new(), |frame| {
            let mut whole = new();
            whole.reset(screen);
            frame.draw(&mut whole);
            let expected = whole.screenshot(size, scale, Color::WHITE);

            kept.reset(screen);
            frame.draw(&mut kept);
            let layers = kept.layers().to_vec();
            let drawn = kept.screenshot(size, scale, Color::WHITE);
            let apart = drawn
                .chunks(4)
                .zip(expected.chunks(4))
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(apart, 0, "pixels of {:?} at {scale}", frame.change);

            // What the screenshot drew again.
            if let Some(last) = last.replace(layers.clone()) {
                let damage = damage::diff(
                    &last,
                    &layers,
                    |layer| layer.drawn_area().into_iter().collect(),
                    Layer::damage,
                );
                assert!(
                    !damage.is_empty() || !frame.is_halfway(),
                    "{:?} did not move",
                    frame.change
                );
                assert!(
                    damage.is_empty() || !frame.rests(),
                    "{:?} at rest: {damage:?}",
                    frame.change
                );
                for area in damage {
                    assert!(
                        area.is_within(&frame.area),
                        "{:?} drew {area:?} for {:?}",
                        frame.change,
                        frame.area
                    );
                }
            }
        });
    }
}
