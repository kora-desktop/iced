//! A finger is a text field's only where the field's cursor is: what holds the field hides the
//! cursor under a dialog and moves it with a scroll, and the event's own position knows neither.
//!
//! Skipped with the `wgpu` feature: it builds the renderer without a backend,
//! so the simulator can't make one.
#![cfg(not(feature = "wgpu"))]
use iced_test::Simulator;
use iced_widget::core::layout::{self, Layout};
use iced_widget::core::widget::operation::{Focusable, Operation};
use iced_widget::core::widget::{Id, Tree, Widget};
use iced_widget::core::{
    Element, Event, Font, Length, Point, Rectangle, Settings, Shell, Size, Theme, Vector, mouse,
    renderer, touch,
};
use iced_widget::text_editor::{self, TextEditor};
use iced_widget::{Space, TextInput, column, container, opaque, scrollable, stack};

type Renderer = iced_renderer::Renderer;
type Page<'a> = Element<'a, (), Theme, Renderer>;

const SIZE: Size = Size::new(400.0, 300.0);
const FINGER: touch::Finger = touch::Finger(1);

#[derive(Debug, Clone, Copy, PartialEq)]
enum Holds {
    /// Hides the cursor, as a dialog does for the page behind it.
    Cover,
    /// Shows its content this much higher, as a scroll or a placed dialog does.
    Moved(f32),
}

/// Passes every event on, and changes only the cursor.
struct Holder<'a> {
    content: Page<'a>,
    holds: Holds,
}

impl Widget<(), Theme, Renderer> for Holder<'_> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let content = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        layout::Node::with_children(content.size(), vec![content])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            operation,
        );
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, ()>,
        viewport: &Rectangle,
    ) {
        let cursor = match self.holds {
            Holds::Cover => mouse::Cursor::Unavailable,
            Holds::Moved(up) => cursor + Vector::new(0.0, up),
        };
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout.children().next().unwrap(),
            cursor,
            renderer,
            shell,
            viewport,
        );
    }

    fn draw(
        &self,
        _tree: &Tree,
        _renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
    }
}

/// Whether the field `id` is focused, after giving it the focus if asked.
struct Focus {
    id: Id,
    give: bool,
    has: bool,
}

impl Operation for Focus {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(&mut self, id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
        if id == Some(&self.id) {
            if self.give {
                state.focus();
            }
            self.has = state.is_focused();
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

    fn press(&mut self, position: Point) {
        self.sends(touch::Event::FingerPressed {
            id: FINGER,
            position,
        });
    }

    fn lift(&mut self, position: Point) {
        self.sends(touch::Event::FingerLifted {
            id: FINGER,
            position,
        });
    }

    fn tap(&mut self, position: Point) {
        self.press(position);
        self.lift(position);
    }

    fn focus(&mut self, give: bool) -> bool {
        let mut focus = Focus {
            id: Id::new("field"),
            give,
            has: false,
        };
        self.0.operate(&mut focus);
        focus.has
    }

    fn is_focused(&mut self) -> bool {
        self.focus(false)
    }
}

/// The one-line and the many-line field, each 400x60 and `top` from the page's top.
fn fields(content: &text_editor::Content<Renderer>, top: f32) -> [Page<'_>; 2] {
    let input = TextInput::new("", "Some text")
        .id("field")
        .padding(20)
        .size(16)
        .font(Font::DEFAULT)
        .on_input(|_| ());
    let editor = TextEditor::new(content)
        .id("field")
        .height(60)
        .on_action(|_| ());
    [input.into(), editor.into()]
        .map(|field: Page<'_>| column![Space::new().height(top), field].into())
}

fn content() -> text_editor::Content<Renderer> {
    text_editor::Content::with_text("Some text")
}

const IN_FIELD: Point = Point::new(50.0, 30.0);

#[test]
fn a_tap_on_a_field_takes_the_focus_and_a_tap_beside_it_drops_it() {
    let text = content();
    for page in fields(&text, 0.0) {
        let mut hand = Hand::on(page);
        hand.tap(IN_FIELD);
        assert!(hand.is_focused());
        hand.tap(Point::new(50.0, 200.0));
        assert!(!hand.is_focused());
    }
}

#[test]
fn a_tap_on_what_covers_a_field_is_not_the_fields() {
    let text = content();
    for content in fields(&text, 0.0) {
        let holds = Holds::Cover;
        let mut hand = Hand::on(Element::new(Holder { content, holds }));
        hand.tap(IN_FIELD);
        assert!(!hand.is_focused(), "it took the focus");

        assert!(hand.focus(true));
        hand.tap(IN_FIELD);
        assert!(hand.is_focused(), "it dropped the focus");
    }
}

#[test]
fn a_layer_stacked_over_a_field_takes_the_tap() {
    let text = content();
    for field in fields(&text, 0.0) {
        let cover = opaque(container(Space::new()).width(200).height(60));
        let mut hand = Hand::on(stack![field, cover]);
        hand.tap(IN_FIELD);
        assert!(!hand.is_focused(), "the covered half took the tap");
        hand.tap(Point::new(300.0, 30.0));
        assert!(hand.is_focused(), "the other half is the field's");
    }
}

#[test]
fn a_field_shown_elsewhere_than_laid_out_is_tapped_where_it_shows() {
    let text = content();
    for content in fields(&text, 200.0) {
        let holds = Holds::Moved(180.0);
        let mut hand = Hand::on(Element::new(Holder { content, holds }));
        // Shown at 20 to 80, laid out at 200 to 260.
        hand.tap(Point::new(50.0, 230.0));
        assert!(!hand.is_focused(), "it took a tap where it is laid out");
        hand.tap(Point::new(50.0, 50.0));
        assert!(hand.is_focused(), "it missed a tap where it shows");
        // Neither the press nor the lift is taken for one beside the field.
        hand.tap(Point::new(50.0, 50.0));
        assert!(hand.is_focused(), "the second tap dropped the focus");
    }
}

#[test]
fn a_drag_that_starts_on_a_moved_field_is_no_tap() {
    let text = content();
    for content in fields(&text, 200.0) {
        let holds = Holds::Moved(180.0);
        let mut hand = Hand::on(Element::new(Holder { content, holds }));
        hand.press(Point::new(50.0, 50.0));
        hand.sends(touch::Event::FingerMoved {
            id: FINGER,
            position: Point::new(50.0, 70.0),
        });
        hand.lift(Point::new(50.0, 70.0));
        assert!(!hand.is_focused());
    }
}

#[test]
fn a_field_in_a_scrolled_list_is_tapped_where_it_shows() {
    let text = content();
    for field in fields(&text, 200.0) {
        let page = column![field, Space::new().height(400)];
        let mut hand = Hand::on(scrollable(page).height(300).width(400));
        hand.0.point_at(Point::new(50.0, 150.0));
        let _ = hand.0.simulate([Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -180.0 },
        })]);
        hand.tap(Point::new(50.0, 50.0));
        assert!(hand.is_focused());
    }
}
