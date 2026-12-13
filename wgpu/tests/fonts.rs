//! A font that loads while text in it is shown. The fonts are the whole process's, so this test
//! has a process of its own. It draws on a GPU, so it is ignored by default; run it with
//! `cargo test -p iced_wgpu --features geometry --test fonts -- --ignored`.
use iced_wgpu::Renderer;
use iced_wgpu::core::renderer::{Headless, Quad};
use iced_wgpu::core::text::{
    Alignment, Ellipsis, LineHeight, Renderer as _, Shaping, Text, Wrapping,
};
use iced_wgpu::core::{Color, Font, Pixels, Point, Rectangle, Renderer as _, Size, alignment};
use iced_wgpu::graphics::text::font_system;

const GEIST: &[u8] = include_bytes!("../../examples/letter_spacing/fonts/Geist-Regular.ttf");
const SIZE: Size<u32> = Size::new(640, 480);

fn renderer() -> Renderer {
    futures::executor::block_on(<Renderer as Headless>::new(
        Font::DEFAULT,
        Pixels(16.0),
        None,
    ))
    .expect("a GPU adapter")
}

fn fill(renderer: &mut Renderer, x: f32, y: f32, size: Size, color: Color) {
    renderer.fill_quad(
        Quad {
            bounds: Rectangle::new(Point::new(x, y), size),
            ..Quad::default()
        },
        color,
    );
}

#[cfg(feature = "geometry")]
fn canvas() -> iced_wgpu::geometry::Cache {
    use iced_wgpu::graphics::cache::{Cache, Cached as _};
    use iced_wgpu::graphics::geometry::{self, frame::Backend as _};

    let mut frame = iced_wgpu::geometry::Frame::new(Rectangle::with_size(Size::new(640.0, 480.0)));
    frame.fill_text(geometry::Text {
        content: "Regular &Qg 37".to_owned(),
        position: Point::new(40.0, 300.0),
        size: Pixels(40.0),
        font: Font::with_name("Geist"),
        shaping: Shaping::Advanced,
        ..geometry::Text::default()
    });
    frame
        .into_geometry()
        .cache(Cache::<()>::new().group(), None)
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_font_that_loads_changes_whole_labels() {
    {
        // A machine can have it already.
        let mut fonts = font_system().write().unwrap();
        let ids: Vec<_> = fonts
            .raw()
            .db()
            .faces()
            .filter(|face| face.families.iter().any(|(name, _)| name == "Geist"))
            .map(|face| face.id)
            .collect();
        for id in ids {
            fonts.raw().db_mut().remove_face(id);
        }
    }

    #[cfg(feature = "geometry")]
    let canvas = canvas();
    let label = |renderer: &mut Renderer| {
        renderer.fill_text(
            Text {
                content: "Regular &Qg 37".to_owned(),
                bounds: Size::new(500.0, 60.0),
                size: Pixels(40.0),
                line_height: LineHeight::default(),
                font: Font::with_name("Geist"),
                align_x: Alignment::Left,
                align_y: alignment::Vertical::Top,
                shaping: Shaping::Advanced,
                wrapping: Wrapping::default(),
                ellipsis: Ellipsis::default(),
                hint_factor: None,
                letter_spacing: None,
            },
            Point::new(40.0, 100.0),
            Color::BLACK,
            Rectangle::with_size(Size::new(640.0, 480.0)),
        );
    };
    let draw = |renderer: &mut Renderer, step: usize| {
        renderer.reset(Rectangle::with_size(Size::new(640.0, 480.0)));
        fill(renderer, 0.0, 0.0, Size::new(640.0, 480.0), Color::WHITE);
        // Nothing changes at first but the font, then a bar slides under half of the labels.
        let x = 40.0 + step.saturating_sub(4) as f32 * 20.0;
        let bar = Color::from_rgb(0.8, 0.9, 1.0);
        fill(renderer, x, 110.0, Size::new(50.0, 240.0), bar);
        label(renderer);
        #[cfg(feature = "geometry")]
        {
            use iced_wgpu::graphics::cache::Cached as _;
            use iced_wgpu::graphics::geometry::Renderer as _;

            renderer.draw_geometry(iced_wgpu::Geometry::load(&canvas));
        }
    };

    // Unlike the one of its own, the `screenshot` of `Headless` draws on the last frame.
    let mut kept = renderer();
    let page = Rectangle::with_size(Size::new(640.0, 480.0));
    let mut moving = renderer();
    let mut shown = Vec::new();
    for step in 0..8 {
        if step == 2 {
            font_system().write().unwrap().load_font(GEIST.into());
            assert!(!moving.keep_cached(1), "a picture in the old font is kept");
        }

        // A picture of the labels is taken again in the font that loaded, and only then.
        assert_eq!(moving.is_cached(1), step != 0 && step != 2, "step {step}");
        moving.reset(page);
        if moving.is_cached(1) {
            moving.draw_cached(1, page, 1.0);
        } else {
            moving.with_cached_draw(1, page, |renderer| label(renderer));
        }
        let _ = Headless::screenshot(&mut moving, SIZE, 1.0, Color::WHITE);

        draw(&mut kept, step);
        let frame = Headless::screenshot(&mut kept, SIZE, 1.0, Color::WHITE);

        // A new renderer draws all of its first frame, in the fonts loaded now.
        let mut new = renderer();
        draw(&mut new, step);
        assert!(
            frame == Headless::screenshot(&mut new, SIZE, 1.0, Color::WHITE),
            "step {step}: part of a label is in the font it had"
        );
        shown.push(frame);
    }
    assert!(shown[0] == shown[1], "nothing changed yet");
    assert!(
        shown[1] != shown[2],
        "the labels are in the font that loaded"
    );
}
