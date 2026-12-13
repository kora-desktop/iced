//! Controls that ease from one look to the next are drawn again where they are, and only there.
use super::*;

#[path = "../../../widget/tests/easing/scene.rs"]
mod scene;

#[test]
#[ignore = "needs a GPU adapter"]
fn a_look_that_eases_is_drawn_again_in_full_and_nothing_else_is() {
    for scale in [1.0, 1.5] {
        let mut kept = renderer();
        let mut whole = renderer();
        let size = scene::SIZE * scale;
        let viewport = Viewport::with_physical_size(
            Size::new(size.width.round() as u32, size.height.round() as u32),
            scale,
        );
        let mut first = true;

        scene::play(&renderer(), |frame| {
            let apart = differs(&mut kept, &mut whole, &viewport, Color::WHITE, |renderer| {
                frame.draw(renderer);
            });
            assert_eq!(apart, None, "{:?} at {scale}", frame.change);

            let region = kept.drawn_region;
            if std::mem::take(&mut first) {
                assert_eq!(region, None, "the first frame is drawn whole");
                return;
            }
            let region = region.unwrap_or_else(|| panic!("{:?}: drawn whole", frame.change));
            if region.width < 1.0 || region.height < 1.0 {
                assert!(!frame.is_halfway(), "{:?} did not move", frame.change);
                return;
            }
            assert!(!frame.rests(), "{:?} at rest: {region:?}", frame.change);
            assert!(
                region.is_within(&(frame.area * scale).expand(1.0)),
                "{:?} at {scale} drew {region:?} for {:?}",
                frame.change,
                frame.area * scale
            );
        });
    }
}
