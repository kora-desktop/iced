//! A link in rich text takes focus when asked to: Tab walks through the links, the focused one
//! shows it, and Enter or a controller's press clicks it.
//!
//! The tests need a renderer that measures text, which this crate's tests don't build by
//! default, so they return early without one. Run them with:
//!
//! ```sh
//! ICED_TEST_BACKEND=tiny-skia cargo test -p iced_widget --test rich_text_link_focus \
//!     --features iced_renderer/tiny-skia,iced_renderer/wayland,iced_renderer/x11
//! ```
//!
//! Skipped with the `wgpu` feature: it builds the renderer without a backend,
//! so the simulator can't make one.
#![cfg(not(feature = "wgpu"))]
use iced_test::{Simulator, simulator};
use iced_widget::core::keyboard::key::Named;
use iced_widget::core::text::Highlight;
use iced_widget::core::widget::operation::focusable;
use iced_widget::core::widget::{Id, Operation};
use iced_widget::core::{Background, Border, Color, Element, Event, Rectangle, Theme, mouse};
use iced_widget::{rich_text, span};

type Renderer = iced_renderer::Renderer;
type Ui<'a> = Simulator<'a, &'static str, Theme, Renderer>;

fn measures_text() -> bool {
    std::any::TypeId::of::<Renderer>() != std::any::TypeId::of::<()>()
}

fn terms<'a>(takes_focus: bool) -> Element<'a, &'static str, Theme, Renderer> {
    let text = rich_text![
        span("Read the "),
        span("terms").link("terms"),
        span(" and the "),
        span("policy").link("policy"),
    ]
    .on_link_click(|link| link);

    if takes_focus {
        text.link_focus(Highlight {
            background: Background::Color(Color::from_rgb8(255, 0, 255)),
            border: Border::default(),
        })
        .into()
    } else {
        text.into()
    }
}

/// Which of the links has focus.
#[derive(Default)]
struct Focused(Vec<bool>);

impl Operation for Focused {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn focusable::Focusable) {
        self.0.push(state.is_focused());
    }
}

fn focused(ui: &mut Ui<'_>) -> Vec<bool> {
    let mut focused = Focused::default();
    ui.operate(&mut focused);
    focused.0
}

fn tab(ui: &mut Ui<'_>) {
    run(ui, focusable::focus_next());
}

fn run(ui: &mut Ui<'_>, operation: impl Operation + 'static) {
    let mut next: Option<Box<dyn Operation>> = Some(Box::new(operation));
    while let Some(mut operation) = next.take() {
        ui.operate(operation.as_mut());
        if let iced_widget::core::widget::operation::Outcome::Chain(chained) = operation.finish() {
            next = Some(chained);
        }
    }
}

fn pink(ui: &mut Ui<'_>) -> usize {
    let frame = ui.snapshot(&Theme::Dark).expect("a frame");
    frame
        .screenshot()
        .rgba
        .chunks_exact(4)
        .filter(|pixel| pixel[0] > 200 && pixel[1] < 60 && pixel[2] > 200)
        .count()
}

#[test]
fn links_take_focus_only_when_asked() {
    if !measures_text() {
        return;
    }

    assert!(focused(&mut simulator(terms(false))).is_empty());
    assert_eq!(focused(&mut simulator(terms(true))), [false, false]);
}

#[test]
fn tab_walks_through_the_links_and_enter_clicks_one() {
    if !measures_text() {
        return;
    }

    let mut ui = simulator(terms(true));
    assert_eq!(pink(&mut ui), 0);

    tab(&mut ui);
    assert_eq!(focused(&mut ui), [true, false]);
    let first = pink(&mut ui);
    assert!(first > 0, "the focused link shows it");

    tab(&mut ui);
    assert_eq!(focused(&mut ui), [false, true]);
    assert_ne!(pink(&mut ui), first);

    let _ = ui.tap_key(Named::Enter);
    assert_eq!(ui.into_messages().collect::<Vec<_>>(), ["policy"]);
}

#[test]
fn a_controller_presses_the_focused_link_once() {
    if !measures_text() {
        return;
    }

    let mut ui = simulator(terms(true));
    run(&mut ui, focusable::press_focused());
    tab(&mut ui);
    run(&mut ui, focusable::press_focused());
    let _ = ui.simulate([Event::Mouse(mouse::Event::CursorLeft)]);
    let _ = ui.simulate([Event::Mouse(mouse::Event::CursorLeft)]);
    assert_eq!(ui.into_messages().collect::<Vec<_>>(), ["terms"]);
}

#[test]
fn a_click_takes_the_focus_away() {
    if !measures_text() {
        return;
    }

    let mut ui = simulator(terms(true));
    tab(&mut ui);
    let _ = ui.simulate([Event::Mouse(mouse::Event::ButtonPressed(
        mouse::Button::Left,
    ))]);
    assert_eq!(focused(&mut ui), [false, false]);
}
