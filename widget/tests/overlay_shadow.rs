//! A menu's shadow falls on what is around the menu, also when the menu is the only overlay.
use iced_test::Simulator;
use iced_widget::core::keyboard::{self, key::Named};
use iced_widget::core::{Color, Element, Settings, Shadow, Size, Theme, Vector};
use iced_widget::overlay::menu;
use iced_widget::{button, column, container, pick_list};

type Renderer = iced_tiny_skia::Renderer;

#[derive(Debug, Clone)]
struct Picked;

/// The pixels of an open menu with a shadow at `scale`. In a column its overlay is one of a
/// group; `alone` it is the only one.
fn open_menu(alone: bool, scale: f32) -> Vec<u8> {
    let options = ["One", "Two", "Three"];
    let picker = pick_list(Some("Two"), options, ToString::to_string)
        .on_select(|_| Picked)
        .width(120)
        .menu_style(|theme: &Theme| menu::Style {
            shadow: Shadow {
                color: Color::BLACK,
                offset: Vector::new(0.0, 4.0),
                blur_radius: 16.0,
                ..Shadow::default()
            },
            ..menu::default(theme)
        });
    let content: Element<'_, Picked, Theme, Renderer> = if alone {
        picker.into()
    } else {
        column![picker].into()
    };

    let mut ui: Simulator<'_, Picked, Theme, Renderer> = Simulator::with_size(
        Settings::default(),
        Size::new(200.0, 200.0),
        container(content).padding(40),
    )
    .scale_factor(scale);
    ui.operate(&mut button::style_focus::<()>(true));
    let _ = ui.tap_key(keyboard::Key::Named(Named::Enter));

    let snapshot = ui.snapshot(&Theme::Light).expect("a frame");
    snapshot.screenshot().rgba.to_vec()
}

#[test]
fn a_menu_alone_has_the_shadow_it_has_in_a_group() {
    for scale in [1.0, 1.25, 1.5] {
        let (alone, grouped) = (open_menu(true, scale), open_menu(false, scale));
        let pixel = |x: f32, y: f32| {
            let at = ((y * scale) as usize * (200.0 * scale) as usize + (x * scale) as usize) * 4;
            &grouped[at..at + 4]
        };
        assert_ne!(pixel(36.0, 110.0), pixel(2.0, 2.0), "no shadow at {scale}");

        let apart = alone
            .chunks(4)
            .zip(grouped.chunks(4))
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(apart, 0, "pixels apart at scale {scale}");
    }
}
