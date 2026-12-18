//! A field lower than a fingertip also takes a press just beside it, unless something else does.
//!
//! Skipped with the `wgpu` feature: it builds the renderer without a backend,
//! so the simulator can't make one.
#![cfg(not(feature = "wgpu"))]
use iced_test::Simulator;
use iced_widget::core::widget::Id;
use iced_widget::core::widget::operation::{Focusable, Operation};
use iced_widget::core::{Element, Event, Font, Point, Rectangle, Settings, Size, Theme, touch};
use iced_widget::text_editor::{self, TextEditor};
use iced_widget::{Space, TextInput, button, column, container, opaque, scrollable, stack};

type Renderer = iced_renderer::Renderer;
type Page<'a> = Element<'a, (), Theme, Renderer>;

const SIZE: Size = Size::new(400.0, 300.0);
const FINGER: touch::Finger = touch::Finger(1);
/// A field of this height reaches 12 further up and down.
const HEIGHT: f32 = 20.0;

/// The id of the focused field.
#[derive(Default)]
struct Focused(Option<Id>);

impl Operation for Focused {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(&mut self, id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
        if state.is_focused() {
            self.0 = id.cloned();
        }
    }
}

struct Hand<'a>(Simulator<'a, (), Theme, Renderer>);

impl<'a> Hand<'a> {
    fn on(page: impl Into<Page<'a>>) -> Self {
        Self(Simulator::with_size(Settings::default(), SIZE, page))
    }

    fn sends(&mut self, event: touch::Event) {
        self.0.touch_at(event.position());
        let _ = self.0.simulate([Event::Touch(event)]);
    }

    /// Presses at `from` and lifts at `to`, 50 from the left. Returns the focused field.
    fn drag(&mut self, from: f32, to: f32) -> Option<Id> {
        self.drag_at(50.0, from, to)
    }

    fn drag_at(&mut self, x: f32, from: f32, to: f32) -> Option<Id> {
        let id = FINGER;
        let [from, to] = [from, to].map(|y| Point::new(x, y));
        self.sends(touch::Event::FingerPressed { id, position: from });
        if from != to {
            self.sends(touch::Event::FingerMoved { id, position: to });
        }
        self.sends(touch::Event::FingerLifted { id, position: to });

        let mut focused = Focused::default();
        self.0.operate(&mut focused);
        focused.0
    }

    fn tap(&mut self, y: f32) -> Option<Id> {
        self.drag(y, y)
    }

    /// Taps far right of the text: a focused field's caret handle takes a finger near it.
    fn tap_off_the_caret(&mut self, y: f32) -> Option<Id> {
        self.drag_at(300.0, y, y)
    }
}

fn input<'a>(id: &'static str) -> Page<'a> {
    TextInput::new("", "Some text")
        .id(id)
        .padding([2, 0])
        .size(16)
        .line_height(1.0)
        .font(Font::DEFAULT)
        .on_input(|_| ())
        .into()
}

fn space<'a>(height: f32) -> Page<'a> {
    Space::new().width(400).height(height).into()
}

/// The one-line and the many-line field, each [`HEIGHT`] high.
fn fields(content: &text_editor::Content<Renderer>) -> [Page<'_>; 2] {
    let editor = TextEditor::new(content)
        .id("field")
        .padding(0)
        .height(HEIGHT)
        .on_action(|_| ());
    [input("field"), editor.into()]
}

fn content() -> text_editor::Content<Renderer> {
    text_editor::Content::with_text("Some text")
}

fn field() -> Option<Id> {
    Some(Id::new("field"))
}

#[test]
fn a_finger_just_beside_a_low_field_takes_the_focus() {
    let text = content();
    for (y, focused) in [
        (87.0, None),
        (89.0, field()),
        (99.0, field()),
        (121.0, field()),
        (131.0, field()),
        (133.0, None),
    ] {
        for page in fields(&text) {
            let mut hand = Hand::on(column![space(100.0), page]);
            assert_eq!(hand.tap(y), focused, "at {y}");
            assert_eq!(hand.tap(y), focused, "the second tap at {y}");
        }
    }
}

#[test]
fn a_drag_that_starts_just_beside_a_field_is_no_tap() {
    let text = content();
    for page in fields(&text) {
        let mut hand = Hand::on(column![space(100.0), page]);
        assert_eq!(hand.drag(125.0, 160.0), None);
    }
}

#[test]
fn a_button_just_beside_a_field_keeps_its_press() {
    let text = content();
    let key = || button(space(10.0)).padding(0).width(400).on_press(());
    for page in fields(&text) {
        let mut hand = Hand::on(column![space(90.0), key(), page, key()]);
        assert_eq!(hand.tap(95.0), None, "the button above");
        assert_eq!(hand.tap(125.0), None, "the button below");
        assert_eq!(hand.tap(110.0), field(), "the field");
        assert_eq!(
            hand.tap_off_the_caret(125.0),
            None,
            "a button's tap drops the focus"
        );
    }
}

#[test]
fn a_row_just_beside_a_field_keeps_its_press_in_a_list_too() {
    let row = || iced_widget::mouse_area(space(10.0)).on_press(());
    let page = column![space(90.0), row(), input("field"), row()];
    let mut hand = Hand::on(scrollable(page));
    assert_eq!(hand.tap(95.0), None, "the row above");
    assert_eq!(hand.tap(125.0), None, "the row below");
    assert_eq!(hand.tap(110.0), field(), "the field");
}

#[test]
fn a_press_the_whole_page_listens_to_still_reaches_its_field() {
    let text = content();
    for field in fields(&text) {
        let page = iced_widget::mouse_area(column![space(100.0), field]).on_press(());
        let mut hand = Hand::on(page);
        assert_eq!(hand.tap(95.0), self::field());
    }
}

#[test]
fn the_nearer_of_two_fields_takes_the_press_between_them() {
    let page = column![space(100.0), input("above"), space(10.0), input("below")];
    let mut hand = Hand::on(page);
    assert_eq!(hand.tap(123.0), Some(Id::new("above")));
    assert_eq!(hand.tap_off_the_caret(127.0), Some(Id::new("below")));
    assert_eq!(hand.tap_off_the_caret(123.0), Some(Id::new("above")));
}

#[test]
fn a_layer_over_the_room_beside_a_field_keeps_the_press() {
    let text = content();
    for page in fields(&text) {
        let cover = opaque(container(space(200.0)).width(400));
        let mut hand = Hand::on(stack![column![space(100.0), page], cover]);
        assert_eq!(hand.tap(95.0), None);
    }
}

#[test]
fn a_field_does_not_reach_out_of_its_scrolled_area() {
    let text = content();
    for page in fields(&text) {
        let list = scrollable(column![page, space(400.0)]).height(100);
        let mut hand = Hand::on(column![space(100.0), list]);
        assert_eq!(hand.tap(95.0), None, "above the list");
        assert_eq!(hand.tap(125.0), field(), "in the list");
    }
}
