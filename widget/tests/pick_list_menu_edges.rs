//! A pick list's menu stays inside the window, short of its edges by the
//! margin it is given: it opens toward the side with more room, and a list
//! too long for that room shrinks and scrolls.
//!
//! Skipped with the `wgpu` feature: it builds the renderer without a backend,
//! so the simulator can't make one.
#![cfg(not(feature = "wgpu"))]
use iced_test::Simulator;
use iced_widget::core::keyboard::{self, key::Named};
use iced_widget::core::widget::{Id, Operation, operation};
use iced_widget::core::{Element, Length, Rectangle, Settings, Size, Theme, Vector};
use iced_widget::{button, column, pick_list, space};

type Renderer = iced_renderer::Renderer;

const WINDOW: Size = Size::new(320.0, 400.0);
const MARGIN: f32 = 8.0;

#[derive(Debug, Clone)]
struct Picked;

/// Where the open menu's list is: the one scrollable in these views.
#[derive(Default)]
struct MenuBounds(Option<Rectangle>);

impl Operation for MenuBounds {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        _content_bounds: Rectangle,
        _translation: Vector,
        _state: &mut dyn operation::Scrollable,
    ) {
        self.0 = Some(bounds);
    }
}

/// Opens a long pick list placed at the top or the bottom of the window, its menu
/// `gap` off it, and returns the menu's bounds.
fn open_menu(at_bottom: bool, margin: Option<f32>, gap: f32) -> Rectangle {
    let options: Vec<String> = (0..48).map(|i| format!("Option {i}")).collect();
    let mut picker = pick_list(Some(&options[20]), options.as_slice(), String::clone)
        .on_select(|_| Picked)
        .menu_around([gap, 0.0])
        .width(Length::Fill);
    if let Some(margin) = margin {
        picker = picker.menu_edge_margin(margin);
    }
    let filler = space().height(Length::Fill);
    let view: Element<'_, Picked, Theme, Renderer> = if at_bottom {
        column![filler, picker].into()
    } else {
        column![picker, filler].into()
    };

    let mut ui: Simulator<'_, Picked, Theme, Renderer> =
        Simulator::with_size(Settings::default(), WINDOW, view);
    ui.operate(&mut button::style_focus::<()>(true));
    let _ = ui.tap_key(keyboard::Key::Named(Named::Enter));

    let mut menu = MenuBounds::default();
    ui.operate(&mut operation::black_box(&mut menu));
    menu.0.expect("the menu is open")
}

#[test]
fn a_menu_opening_up_stops_short_of_the_top_edge() {
    let menu = open_menu(true, Some(MARGIN), 0.0);

    assert_eq!(menu.y, MARGIN, "{menu:?}");
}

#[test]
fn a_menu_opening_down_stops_short_of_the_bottom_edge() {
    let menu = open_menu(false, Some(MARGIN), 0.0);

    assert!(menu.y > 0.0, "{menu:?} opens below its field");
    assert_eq!(menu.y + menu.height, WINDOW.height - MARGIN, "{menu:?}");
}

#[test]
fn without_a_margin_the_menu_fills_the_room_to_the_edge() {
    let up = open_menu(true, None, 0.0);
    let down = open_menu(false, None, 0.0);

    assert_eq!(up.y, 0.0, "{up:?}");
    assert_eq!(down.y + down.height, WINDOW.height, "{down:?}");
}

/// A pick list without padding, in a box of its parent's that has some.
#[test]
fn a_menu_opens_beside_the_box_around_its_field() {
    let options = ["One", "Two", "Three"].map(String::from);
    for at_bottom in [false, true] {
        let picker = pick_list(Some(&options[0]), options.as_slice(), String::clone)
            .on_select(|_| Picked)
            .width(Length::Fill)
            .text_size(10)
            .line_height(iced_widget::core::Pixels(14.0))
            .padding(0)
            .menu_around([10, 20])
            .option_padding([8, 4]);
        let field = iced_widget::container(picker).padding([10, 20]);
        let filler = space().height(Length::Fill);
        let view: Element<'_, Picked, Theme, Renderer> = if at_bottom {
            column![filler, field].into()
        } else {
            column![field, filler].into()
        };

        let mut ui: Simulator<'_, Picked, Theme, Renderer> =
            Simulator::with_size(Settings::default(), WINDOW, view);
        ui.operate(&mut button::style_focus::<()>(true));
        let _ = ui.tap_key(keyboard::Key::Named(Named::Enter));

        let mut menu = MenuBounds::default();
        ui.operate(&mut operation::black_box(&mut menu));
        let menu = menu.0.expect("the menu is open");

        // The box is 14 high and 10 more on each side, and as wide as the window.
        let top = if at_bottom {
            WINDOW.height - 34.0 - 87.0
        } else {
            34.0
        };
        assert_eq!(
            menu,
            Rectangle::new((0.0, top).into(), Size::new(WINDOW.width, 87.0)),
            "three options of 13 and 8 more on each side, clear of the box"
        );
    }
}

/// A list too long for its side keeps the gap, and its margin at the window's edge.
#[test]
fn a_gap_keeps_the_menu_off_its_field_on_either_side() {
    const GAP: f32 = 6.0;
    for at_bottom in [false, true] {
        let joined = open_menu(at_bottom, Some(MARGIN), 0.0);
        let apart = open_menu(at_bottom, Some(MARGIN), GAP);

        assert_eq!(apart.height, joined.height - GAP, "{apart:?}");
        assert_eq!((apart.x, apart.width), (joined.x, joined.width));
        if at_bottom {
            assert_eq!(apart.y, MARGIN, "{apart:?}");
        } else {
            assert_eq!(apart.y, joined.y + GAP, "{apart:?}");
        }
    }
}
