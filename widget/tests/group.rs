//! A group's content answers where it is drawn, not where it is laid out.
//!
//! Skipped with the `wgpu` feature: it builds the renderer without a backend,
//! so the simulator can't make one.
#![cfg(all(feature = "css", not(feature = "wgpu")))]
use iced_test::Simulator;
use iced_widget::core::{Degrees, Element, Matrix, Point, Settings, Size, Theme};
use iced_widget::{Space, button, container, group};

type Renderer = iced_renderer::Renderer;

/// A 100x40 button at 100, 100.
fn simulator(transform: Matrix) -> Simulator<'static, (), Theme, Renderer> {
    let content: Element<'static, (), Theme, Renderer> = container(
        group(
            button(Space::new())
                .width(100)
                .height(40)
                .padding(0)
                .on_press(()),
        )
        .transform(transform),
    )
    .padding(100)
    .into();

    Simulator::with_size(Settings::default(), Size::new(400.0, 300.0), content)
}

fn pressed(transform: Matrix, x: f32, y: f32) -> bool {
    let mut ui = simulator(transform);
    ui.point_at(Point::new(x, y));
    let _ = ui.simulate(iced_test::simulator::click());
    ui.into_messages().count() > 0
}

#[test]
fn a_still_button_answers_where_it_is() {
    assert!(pressed(Matrix::IDENTITY, 105.0, 120.0));
    assert!(!pressed(Matrix::IDENTITY, 150.0, 165.0));
}

#[test]
fn a_turned_button_answers_where_it_is_drawn() {
    let upright = Matrix::rotate(Degrees(90.0));
    assert!(pressed(upright, 150.0, 120.0));
    assert!(pressed(upright, 150.0, 165.0));
    assert!(!pressed(upright, 105.0, 120.0));
}

#[test]
fn a_tilted_button_answers_where_it_is_drawn() {
    // Its left edge comes to the viewer, and its right one goes away.
    let tilted = Matrix::perspective(100.0) * Matrix::rotate_3d(0.0, 1.0, 0.0, Degrees(60.0));
    let corner = tilted
        .around(Point::new(150.0, 120.0))
        .project(Point::new(102.0, 102.0))
        .expect("in front of the viewer");
    assert!(pressed(tilted, corner.x, corner.y));
    assert!(!pressed(tilted, 195.0, 120.0));
}
