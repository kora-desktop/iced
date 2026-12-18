//! The input method is told where the focused input is drawn in each frame, whatever moved it
//! there: iOS puts its own selection, menu and touches at that place.
use iced_test::runtime::user_interface::{Cache, State, UserInterface};
use iced_widget::core::input_method::InputMethod;
use iced_widget::core::layout::{self, Layout};
use iced_widget::core::time::Instant;
use iced_widget::core::widget::operation::focusable::focus;
use iced_widget::core::widget::{Operation, Tree, Widget};
use iced_widget::core::{
    Element, Event, Font, Length, Pixels, Rectangle, Shell, Size, Theme, Vector, mouse, renderer,
    window,
};
use iced_widget::text_editor::{self, TextEditor};
use iced_widget::{TextInput, container};

type Renderer = iced_tiny_skia::Renderer;

const SIZE: Size = Size::new(400.0, 1000.0);

/// Draws its content moved up, as a scrolled list, a sheet or a sliding page does, and says
/// nothing of it to the reports that pass.
struct Moved<'a> {
    content: Element<'a, (), Theme, Renderer>,
    up: f32,
}

impl Widget<(), Theme, Renderer> for Moved<'_> {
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
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout.children().next().unwrap(),
            cursor + Vector::new(0.0, self.up),
            renderer,
            shell,
            &(*viewport + Vector::new(0.0, self.up)),
        );
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced_widget::core::Renderer as _;

        renderer.with_layer(*viewport, |renderer| {
            renderer.with_translation(Vector::new(0.0, -self.up), |renderer| {
                self.content.as_widget().draw(
                    &tree.children[0],
                    renderer,
                    theme,
                    style,
                    layout.children().next().unwrap(),
                    cursor + Vector::new(0.0, self.up),
                    &(*viewport + Vector::new(0.0, self.up)),
                );
            });
        });
    }
}

/// Where the window's input method is told the cursor is, and whether any of the text shows,
/// in a frame for each of `ups`.
fn frames<'a>(
    field: impl Fn() -> Element<'a, (), Theme, Renderer>,
    ups: &[f32],
) -> Vec<(Rectangle, bool)> {
    use iced_widget::core::Renderer as _;

    let mut renderer = Renderer::new(Font::default(), Pixels(16.0));
    let mut cache = Cache::default();

    ups.iter()
        .enumerate()
        .map(|(frame, up)| {
            let page = Element::new(Moved {
                content: container(field()).padding([300, 20]).into(),
                up: *up,
            });
            let mut ui =
                UserInterface::build(page, SIZE, std::mem::take(&mut cache), &mut renderer);
            if frame == 0 {
                ui.operate(&renderer, &mut focus::<()>("field".into()));
            }
            let events = [Event::Window(
                window::Event::RedrawRequested(Instant::now()),
            )];
            let at = mouse::Cursor::Unavailable;
            let (state, _) = ui.update(&events, at, &mut renderer, &mut Vec::new());
            ui.draw(
                &mut renderer,
                &Theme::Light,
                &renderer::Style::default(),
                at,
            );
            let place = renderer.input_place();
            cache = ui.into_cache();

            let State::Updated {
                mut input_method, ..
            } = state
            else {
                panic!("an updated interface");
            };
            input_method.place(place, Vec::new());
            let InputMethod::Enabled { cursor, .. } = input_method else {
                panic!("the field has the focus");
            };
            (
                cursor,
                place.is_some_and(|place| place.visible.height > 0.0),
            )
        })
        .collect()
}

fn follows<'a>(field: impl Fn() -> Element<'a, (), Theme, Renderer>) {
    let ups = [0.0, 1.0, 40.0, 120.0, 213.0, 213.0, 90.0, 0.0];
    let places = frames(field, &ups);
    let (still, _) = places[0];

    for (up, (cursor, shows)) in ups.iter().zip(&places) {
        assert_eq!(*cursor, still - Vector::new(0.0, *up), "moved up by {up}");
        assert!(shows);
    }
}

#[test]
fn an_editor_is_told_where_each_frame_draws_it() {
    let content = text_editor::Content::with_text("Song about a mocking bird ");
    follows(|| {
        TextEditor::new(&content)
            .id("field")
            .on_action(|_| ())
            .into()
    });
}

#[test]
fn an_input_is_told_where_each_frame_draws_it() {
    follows(|| {
        TextInput::new("Name", "a song")
            .id("field")
            .on_input(|_| ())
            .into()
    });
}

#[test]
fn a_field_moved_out_of_sight_shows_nothing() {
    let places = frames(
        || {
            TextInput::new("Name", "a song")
                .id("field")
                .on_input(|_| ())
                .into()
        },
        &[0.0, 500.0, 0.0],
    );
    let shows: Vec<bool> = places.iter().map(|(_, shows)| *shows).collect();
    assert_eq!(shows, [true, false, true]);
}
