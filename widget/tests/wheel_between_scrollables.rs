//! A scroll goes on with the scrollable it began to move while that can move that
//! way. From its end the wheel is for the scrollable under the pointer, or the one
//! around it, at once.
//!
//! Skipped with the `wgpu` feature: it builds the renderer without a backend,
//! so the simulator can't make one.
#![cfg(not(feature = "wgpu"))]
use iced_test::Simulator;
use iced_widget::core::animation::SmoothScroll;
use iced_widget::core::mouse::ScrollDelta::{self, Lines, Pixels};
use iced_widget::core::{Element, Event, Point, Settings, Size, Theme, mouse};
use iced_widget::scrollable::{Direction, Scrollable, Scrollbar};
use iced_widget::{column, row, scrollable, space};

type Renderer = iced_renderer::Renderer;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Moved {
    Page,
    List,
}

use Moved::{List, Page};

const PAGE: f32 = 400.0;
const LIST: f32 = 600.0;

fn size(across: bool, along: f32, other: f32) -> Size {
    if across {
        Size::new(along, other)
    } else {
        Size::new(other, along)
    }
}

fn block(size: Size) -> Element<'static, Moved, Theme, Renderer> {
    space().width(size.width).height(size.height).into()
}

fn view(
    across: bool,
    content: Element<'static, Moved, Theme, Renderer>,
    along: f32,
    moved: Moved,
) -> Scrollable<'static, Moved, Theme, Renderer> {
    let Size { width, height } = size(across, along, PAGE);

    scrollable(content)
        .direction(if across {
            Direction::Horizontal(Scrollbar::default())
        } else {
            Direction::Vertical(Scrollbar::default())
        })
        .width(width)
        .height(height)
        .on_scroll(move |_| moved)
}

/// Turns the wheel over a page of space, a list with `way` to scroll, and space
/// again. Returns what moved, and what took the wheel for the first time. No frame
/// comes, so the `eased` one does not move.
fn turned(
    across: bool,
    [before, way, after]: [f32; 3],
    eased: Option<Moved>,
    turns: &[ScrollDelta],
) -> Vec<Moved> {
    let list = view(across, block(size(across, LIST + way, 10.0)), LIST, List)
        .smooth_scroll(eased == Some(List));
    let before = block(size(across, before, 1.0));
    let after = block(size(across, after, 1.0));
    let content = if across {
        row![before, list, after].into()
    } else {
        column![before, list, after].into()
    };
    let page = view(across, content, PAGE, Page).smooth_scroll(eased == Some(Page));

    let mut ui = Simulator::with_size(Settings::default(), Size::new(PAGE, PAGE), page);
    SmoothScroll::set_instant(false);
    ui.point_at(Point::new(100.0, 100.0));

    for delta in turns {
        let _ = ui.simulate([Event::Mouse(mouse::Event::WheelScrolled { delta: *delta })]);
    }

    ui.into_messages().collect()
}

/// A notch and a touchpad's movement, forwards and back.
fn wheels(across: bool) -> [[ScrollDelta; 2]; 2] {
    let along = |by| if across { (by, 0.0) } else { (0.0, by) };
    let notch = |by| {
        let (x, y) = along(by);
        Lines { x, y }
    };
    let pixels = |by| {
        let (x, y) = along(by);
        Pixels { x, y }
    };

    [[notch(-1.0), notch(1.0)], [pixels(-30.0), pixels(30.0)]]
}

#[test]
fn a_page_back_at_its_start_hands_the_wheel_to_the_list() {
    for across in [false, true] {
        for [on, back] in wheels(across) {
            assert_eq!(
                turned(
                    across,
                    [0.0, 10.0, 2000.0],
                    None,
                    &[on, on, on, back, back, back]
                ),
                [List, Page, Page, Page, Page, List],
                "{across} {on:?}"
            );
        }
    }
}

#[test]
fn a_page_at_its_end_hands_the_wheel_to_the_list() {
    for across in [false, true] {
        for [on, back] in wheels(across) {
            // The page has 350 to go.
            let turns = if matches!(on, Lines { .. }) { 3 } else { 12 };
            let mut wheel = vec![on; turns + 2];
            // The scroll is the list's now, back the other way too.
            wheel.push(back);
            let mut expected = vec![Page; turns];
            expected.extend([List, List, List]);

            assert_eq!(
                turned(across, [150.0, 4000.0, 0.0], None, &wheel),
                expected,
                "{across} {on:?}"
            );
        }
    }
}

#[test]
fn one_that_eases_to_its_end_hands_the_wheel_on() {
    for across in [false, true] {
        let [[notch, notch_back], [pixels, _]] = wheels(across);

        assert_eq!(
            turned(across, [0.0, 10.0, 2000.0], Some(List), &[notch, notch]),
            [List, Page],
            "{across}"
        );
        assert_eq!(
            turned(
                across,
                [0.0, 10.0, 2000.0],
                Some(Page),
                &[pixels, pixels, notch_back, notch_back]
            ),
            [List, Page, List],
            "{across}"
        );
    }
}
