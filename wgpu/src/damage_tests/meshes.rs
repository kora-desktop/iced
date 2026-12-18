//! A canvas without a cache records its meshes anew each frame: the same ones are left alone.
use super::*;
use crate::graphics::geometry::frame::Backend as _;
use crate::graphics::geometry::{Path, Renderer as _, Stroke};

#[derive(Debug, Clone, Copy)]
struct Chart {
    at: Point,
    top: f32,
    color: Color,
    /// How many lines it draws.
    lines: usize,
}

const CHART: Chart = Chart {
    at: Point::new(220.0, 180.0),
    top: 10.0,
    color: Color::BLACK,
    lines: 1,
};

fn draw(renderer: &mut Renderer, chart: Chart, caret: bool) {
    page(renderer, 0);
    renderer.with_translation(Vector::new(chart.at.x, chart.at.y), |renderer| {
        let mut frame = crate::geometry::Frame::new(Rectangle::with_size(Size::new(120.0, 40.0)));
        for line in 0..chart.lines {
            let path = Path::new(|path| {
                path.move_to(Point::new(4.0, 36.0));
                path.line_to(Point::new(60.0, chart.top + line as f32 % 8.0));
                path.line_to(Point::new(116.0, 20.0));
            });
            let stroke = Stroke::default().with_width(2.0).with_color(chart.color);
            frame.stroke(&path, stroke);
        }
        renderer.draw_geometry(frame.into_geometry());
    });
    if caret {
        let caret = Rectangle::new(Point::new(20.0, 180.0), Size::new(1.0, 18.0));
        quad(renderer, caret, 0.0, Color::BLACK);
    }
}

#[test]
#[ignore = "needs a GPU adapter"]
fn a_chart_that_stays_is_left_alone() {
    let (mut kept, mut whole) = (renderer(), renderer());
    let mut drawn = |chart: Chart, caret: bool| {
        let apart = differs(
            &mut kept,
            &mut whole,
            &viewport(1.0),
            Color::WHITE,
            |renderer| draw(renderer, chart, caret),
        );
        assert_eq!(apart, None, "{chart:?}, {caret}");
        kept.drawn_region.map(|region| region.area())
    };

    assert_eq!(drawn(CHART, false), None);
    assert_eq!(drawn(CHART, false), Some(0.0));
    // A caret elsewhere is drawn alone.
    for caret in [true, false, true] {
        let area = drawn(CHART, caret);
        assert!(area.is_some_and(|area| area < 400.0), "{area:?}");
    }

    let moved = Chart {
        at: Point::new(221.5, 181.0),
        ..CHART
    };
    let turned = Chart { top: 30.0, ..CHART };
    let red = Chart {
        color: Color::from_rgb(0.8, 0.1, 0.1),
        ..CHART
    };
    let two = Chart { lines: 2, ..CHART };
    for chart in [moved, turned, red, two, CHART] {
        let area = drawn(chart, true);
        assert!(area.is_none_or(|area| area > 400.0), "{chart:?}: {area:?}");
        assert_eq!(drawn(chart, true), Some(0.0), "{chart:?}");
    }

    // Many lines are compared too: the frame shares their meshes rather than copying them.
    let many = Chart {
        lines: 4000,
        ..CHART
    };
    assert_ne!(drawn(many, true), Some(0.0));
    assert_eq!(drawn(many, true), Some(0.0));
}
