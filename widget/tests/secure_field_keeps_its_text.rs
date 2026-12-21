//! What a password field holds reaches no log, at any level, and the field says it is
//! protected.
//!
//! The log test needs a renderer that lays out text, which this crate's tests don't build by
//! default, so it returns early without one. Run it with:
//!
//! ```sh
//! ICED_TEST_BACKEND=tiny-skia cargo test -p iced_widget --test secure_field_keeps_its_text \
//!     --features iced_renderer/tiny-skia,iced_renderer/wayland,iced_renderer/x11
//! ```
#![cfg(not(feature = "wgpu"))]
use iced_test::Simulator;
use iced_widget::core::widget::operation::accessible::Accessible;
use iced_widget::core::widget::{Id, Operation};
use iced_widget::core::{Element, Point, Rectangle, Theme};
use iced_widget::{container, text_input};
use std::sync::Mutex;

type Renderer = iced_renderer::Renderer;

/// Every line logged by this process.
struct Lines(Mutex<Vec<String>>);

static LINES: Lines = Lines(Mutex::new(Vec::new()));

impl log::Log for Lines {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        self.0.lock().unwrap().push(record.args().to_string());
    }

    fn flush(&self) {}
}

fn field<'a>(value: &'a str, secure: bool) -> Element<'a, String, Theme, Renderer> {
    container(text_input("", value).on_input(|text| text).secure(secure))
        .height(40)
        .into()
}

/// Types `text` at the start of a field holding `held`, and returns the lines logged.
fn logged_while_typing(held: &str, text: &str, secure: bool) -> Vec<String> {
    LINES.0.lock().unwrap().clear();

    let mut ui = Simulator::new(field(held, secure));
    ui.point_at(Point::new(2.0, 20.0));
    let _ = ui.simulate(iced_test::simulator::click());
    let _ = ui.typewrite(text);

    let typed: Vec<_> = ui.into_messages().collect();
    assert!(!typed.is_empty(), "the field took the text");

    LINES.0.lock().unwrap().clone()
}

#[test]
fn a_password_reaches_no_log() {
    if std::any::TypeId::of::<Renderer>() == std::any::TypeId::of::<()>() {
        return;
    }

    log::set_logger(&LINES).unwrap();
    log::set_max_level(log::LevelFilter::Trace);

    let shows = |lines: &[String], text: &str| lines.iter().any(|line| line.contains(text));

    // Each field gets its own text: one that is laid out already isn't logged again.
    assert!(
        shows(&logged_while_typing("visible", "2", false), "2visible"),
        "a plain field's text is logged, so this test can see one"
    );

    let lines = logged_while_typing("hunter", "2", true);
    assert!(!shows(&lines, "hunter"), "{lines:#?}");
}

#[test]
fn only_a_password_field_says_it_is_protected() {
    struct Protected(Vec<bool>);

    impl Operation for Protected {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }

        fn accessible(&mut self, _: Option<&Id>, _: Rectangle, accessible: &Accessible<'_>) {
            self.0.push(accessible.protected);
        }
    }

    for secure in [true, false] {
        let mut found = Protected(Vec::new());
        Simulator::new(field("hunter", secure)).operate(&mut found);
        assert_eq!(found.0, [secure]);
    }
}
