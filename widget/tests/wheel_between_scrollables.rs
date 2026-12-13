//! A scroll stays with the scrollable it began to move, as in a browser: past its end,
//! and whatever slides under the pointer. The next one is for what can move then.
use iced_test::runtime::{UserInterface, user_interface::Cache};
use iced_tiny_skia::Renderer;
use iced_widget::core::animation::SmoothScroll;
use iced_widget::core::mouse::ScrollDelta::{self, Lines, Pixels};
use iced_widget::core::mouse::{self, Event::ScrollEnded, Event::ScrollStarted, ScrollLatch};
use iced_widget::core::renderer::Headless;
use iced_widget::core::time::{Duration, Instant};
use iced_widget::core::window;
use iced_widget::core::{Element, Event, Font, Point, Size, Theme};
use iced_widget::scrollable::{Direction, Scrollable, Scrollbar};
use iced_widget::{column, row, scrollable, space};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Moved {
    Page,
    List,
}

use Moved::{List, Page};

const PAGE: f32 = 400.0;
const LIST: f32 = 600.0;

/// Over the list unless the page has space before it.
const AT: Point = Point::new(100.0, 100.0);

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
    size: Size,
    moved: Moved,
) -> Scrollable<'static, Moved, Theme, Renderer> {
    scrollable(content)
        .direction(if across {
            Direction::Horizontal(Scrollbar::default())
        } else {
            Direction::Vertical(Scrollbar::default())
        })
        .width(size.width)
        .height(size.height)
        .on_scroll(move |_| moved)
}

/// A page of space, a list and space again, built again for each event as an app's is.
struct Ui {
    /// Whether the page scrolls sideways, and whether the list does.
    across: [bool; 2],
    before: f32,
    /// How far the list scrolls.
    way: f32,
    after: f32,
    eased: Option<Moved>,
    cursor: Point,
    cache: Cache,
    renderer: Renderer,
}

impl Ui {
    fn new(across: bool, [before, way, after]: [f32; 3]) -> Self {
        SmoothScroll::set_instant(false);

        let renderer = iced_test::futures::futures::executor::block_on(
            <Renderer as Headless>::new(Font::DEFAULT, 16.into(), Some("tiny-skia")),
        )
        .expect("a headless renderer");

        let mut ui = Self {
            across: [across; 2],
            before,
            way,
            after,
            eased: None,
            cursor: AT,
            cache: Cache::default(),
            renderer,
        };
        // Both say where they are once, before anything moves.
        let _ = ui.frame();
        ui
    }

    /// What moved at `event`.
    fn send(&mut self, event: Event) -> Vec<Moved> {
        let [page, list] = self.across;
        let shown = size(page, LIST, PAGE);
        let holds = if list {
            Size::new(shown.width + self.way, 10.0)
        } else {
            Size::new(10.0, shown.height + self.way)
        };
        let list = view(list, block(holds), shown, List).smooth_scroll(self.eased == Some(List));
        let before = block(size(page, self.before, 1.0));
        let after = block(size(page, self.after, 1.0));
        let content = if page {
            row![before, list, after].into()
        } else {
            column![before, list, after].into()
        };
        let window = Size::new(PAGE, PAGE);
        let page = view(page, content, window, Page).smooth_scroll(self.eased == Some(Page));

        let mut ui = UserInterface::build(
            page,
            window,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut moved = Vec::new();
        let _ = ui.update(
            &[event],
            mouse::Cursor::Available(self.cursor),
            &mut self.renderer,
            &mut moved,
        );
        self.cache = ui.into_cache();
        moved
    }

    fn mouse(&mut self, event: mouse::Event) {
        assert_eq!(self.send(Event::Mouse(event)), [], "{event:?}");
    }

    /// Turns the wheel `times`, each far less than a pause after the last.
    fn turn(&mut self, delta: ScrollDelta, times: usize) -> Vec<Moved> {
        (0..times)
            .flat_map(|_| self.send(Event::Mouse(mouse::Event::WheelScrolled { delta })))
            .collect()
    }

    /// Draws a frame once everything has eased to its place.
    fn frame(&mut self) -> Vec<Moved> {
        let late = Instant::now() + Duration::from_secs(1);
        self.send(Event::Window(window::Event::RedrawRequested(late)))
    }
}

fn pause() {
    std::thread::sleep(ScrollLatch::PAUSE + Duration::from_millis(20));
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
fn a_scroll_that_ran_out_of_list_does_not_move_the_page() {
    for across in [false, true] {
        for [on, _] in wheels(across) {
            // A touchpad tells no more than a wheel on X11 and Windows.
            let mut ui = Ui::new(across, [0.0, 10.0, 2000.0]);

            // A wheel that spins freely.
            assert_eq!(ui.turn(on, 40), [List], "{across} {on:?}");
            pause();
            assert_eq!(ui.turn(on, 2), [Page, Page], "{across} {on:?}");
        }
    }
}

#[test]
fn momentum_that_ran_out_of_list_does_not_move_the_page() {
    for across in [false, true] {
        let [_, [on, _]] = wheels(across);
        let mut ui = Ui::new(across, [0.0, 10.0, 2000.0]);

        ui.mouse(ScrollStarted);
        assert_eq!(ui.turn(on, 5), [List], "{across}");
        // Fingers may rest on the touchpad.
        pause();
        assert_eq!(ui.turn(on, 20), [], "{across}");
        ui.mouse(ScrollEnded);

        // The next swipe need not wait.
        ui.mouse(ScrollStarted);
        assert_eq!(ui.turn(on, 2), [Page, Page], "{across}");
    }
}

#[test]
fn momentum_stays_with_the_list_when_the_pointer_leaves_it() {
    let mut ui = Ui::new(false, [0.0, 90.0, 2000.0]);
    let [[notch, _], [swipe, _]] = wheels(false);
    let below = Point::new(100.0, 390.0);

    // The page moves until its space is under the pointer.
    ui.mouse(ScrollStarted);
    ui.cursor = below;
    ui.way = 0.0;
    assert_eq!(ui.turn(swipe, 10).len(), 10);
    ui.mouse(ScrollEnded);
    ui.way = 90.0;
    ui.cursor = AT;

    ui.mouse(ScrollStarted);
    assert_eq!(ui.turn(swipe, 1), [List]);
    ui.cursor = below;
    assert_eq!(ui.turn(swipe, 1), [List]);
    ui.mouse(ScrollEnded);

    // A wheel goes with the pointer.
    ui.way = 900.0;
    ui.cursor = AT;
    assert_eq!(ui.turn(notch, 1), [List]);
    ui.cursor = below;
    assert_eq!(ui.turn(notch, 1), [Page]);
}

#[test]
fn a_scroll_turns_back_where_it_is() {
    for across in [false, true] {
        for [on, back] in wheels(across) {
            let mut ui = Ui::new(across, [0.0, 10.0, 2000.0]);

            // Past the list's end and back, and past its start and back.
            assert_eq!(ui.turn(on, 3), [List], "{across} {on:?}");
            assert_eq!(ui.turn(back, 3), [List], "{across} {on:?}");
            assert_eq!(ui.turn(on, 3), [List], "{across} {on:?}");
        }
    }
}

#[test]
fn a_page_back_at_its_start_keeps_the_scroll() {
    for across in [false, true] {
        for [on, back] in wheels(across) {
            let mut ui = Ui::new(across, [0.0, 10.0, 2000.0]);
            assert_eq!(ui.turn(on, 1), [List], "{across} {on:?}");
            ui.mouse(ScrollEnded);

            assert_eq!(ui.turn(on, 2), [Page, Page], "{across} {on:?}");
            assert_eq!(ui.turn(back, 4), [Page, Page], "{across} {on:?}");
            pause();
            assert_eq!(ui.turn(back, 2), [List], "{across} {on:?}");
        }
    }
}

#[test]
fn a_page_at_its_end_keeps_the_scroll() {
    for across in [false, true] {
        for [on, back] in wheels(across) {
            let mut ui = Ui::new(across, [150.0, 4000.0, 0.0]);
            // The page has 350 to go.
            let way = if matches!(on, Lines { .. }) { 3 } else { 12 };

            assert_eq!(ui.turn(on, way + 3), vec![Page; way], "{across} {on:?}");
            pause();
            // The scroll is the list's now, back the other way too.
            assert_eq!(ui.turn(on, 2), [List, List], "{across} {on:?}");
            assert_eq!(ui.turn(back, 1), [List], "{across} {on:?}");
        }
    }
}

#[test]
fn a_page_that_eased_to_its_end_does_not_take_the_wheel_back() {
    for across in [false, true] {
        let [[on, back], _] = wheels(across);
        let mut ui = Ui::new(across, [150.0, 4000.0, 0.0]);
        ui.eased = Some(Page);

        // It moves as frames come, not at the wheel.
        assert_eq!(ui.turn(on, 4), [], "{across}");
        // Another scroll begins before the page is there.
        ui.mouse(ScrollEnded);
        ui.cursor = Point::new(200.0, 200.0);
        assert_eq!(ui.turn(on, 1), [List], "{across}");
        assert_eq!(ui.frame(), [Page], "{across}");
        assert_eq!(ui.turn(back, 1), [List], "{across}");
    }
}

#[test]
fn a_list_that_eases_to_its_end_leaves_the_next_scroll_to_the_page() {
    for across in [false, true] {
        let [[on, _], _] = wheels(across);
        let mut ui = Ui::new(across, [0.0, 10.0, 2000.0]);
        ui.eased = Some(List);

        assert_eq!(ui.turn(on, 2), [], "{across}");
        ui.mouse(ScrollEnded);
        assert_eq!(ui.turn(on, 1), [Page], "{across}");
    }
}

#[test]
fn a_chat_that_grows_at_its_end_keeps_its_scroll() {
    for [on, _] in wheels(false) {
        let mut ui = Ui::new(false, [0.0, 10.0, 2000.0]);

        assert_eq!(ui.turn(on, 3), [List], "{on:?}");
        for _ in 0..3 {
            ui.way += 5.0;
            assert_eq!(ui.turn(on, 2), [List], "{on:?}");
        }

        // A scroll that began with the page does not go to the chat as it grows.
        pause();
        assert_eq!(ui.turn(on, 1), [Page], "{on:?}");
        ui.way += 5.0;
        assert_eq!(ui.turn(on, 1), [Page], "{on:?}");
    }
}

#[test]
fn a_swipe_that_drifts_stays_with_what_it_began_on() {
    let down = Pixels { x: 1.0, y: -30.0 };
    let drift = Pixels { x: -6.0, y: -4.0 };

    // A list that scrolls down, and a shelf that scrolls sideways.
    for list_across in [false, true] {
        let mut ui = Ui::new(false, [150.0, 1000.0, 2000.0]);
        ui.across = [false, list_across];
        // The list comes under the pointer.
        assert_eq!(ui.turn(down, 3), [Page, Page, Page], "{list_across}");
        assert_eq!(ui.turn(drift, 2), [Page, Page], "{list_across}");
    }
}

#[test]
fn a_swipe_begins_with_what_its_larger_axis_moves() {
    let turned = |list_across, [x, y]: [f32; 2]| {
        let mut ui = Ui::new(false, [0.0, 1000.0, 2000.0]);
        ui.across = [false, list_across];
        ui.turn(Pixels { x, y }, 2)
    };

    // Down over a shelf, a little sideways.
    assert_eq!(turned(true, [-1.0, -30.0]), [Page, Page]);
    assert_eq!(turned(true, [-30.0, -1.0]), [List, List]);
    // A diagonal one is for the list under the pointer.
    assert_eq!(turned(false, [-6.0, -4.0]), [List, List]);
    assert_eq!(turned(true, [-6.0, -4.0]), [List, List]);
}
