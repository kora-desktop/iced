//! The window is told which parts of the focused field something else lies over, as the hit
//! test of a mouse finds it.
use iced_test::runtime::user_interface::{Cache, UserInterface};
use iced_widget::core::time::Instant;
use iced_widget::core::widget::operation::focusable::focus;
use iced_widget::core::{
    Color, Element, Event, Font, Length, Pixels, Point, Rectangle, Size, Theme, Vector, mouse,
    renderer, window,
};
use iced_widget::{
    Container, Space, TextInput, column, container, float, mouse_area, opaque, pin, scrollable,
    stack,
};

type Renderer = iced_tiny_skia::Renderer;
type Page<'a> = Element<'a, (), Theme, Renderer>;

const SIZE: Size = Size::new(400.0, 300.0);

/// Draws each of `pages` once, one after the other, with the focus on the field of the first.
/// Returns where the field is and what lies over it in each.
fn covers(pages: Vec<Page<'_>>) -> Vec<(Rectangle, Vec<Rectangle>)> {
    use iced_widget::core::Renderer as _;

    let mut renderer = Renderer::new(Font::default(), Pixels(16.0));
    let mut cache = Cache::default();

    pages
        .into_iter()
        .enumerate()
        .map(|(frame, page)| {
            let mut ui =
                UserInterface::build(page, SIZE, std::mem::take(&mut cache), &mut renderer);
            if frame == 0 {
                ui.operate(&renderer, &mut focus::<()>("field".into()));
            }
            let redraw = [Event::Window(
                window::Event::RedrawRequested(Instant::now()),
            )];
            let at = mouse::Cursor::Unavailable;
            let _ = ui.update(&redraw, at, &mut renderer, &mut Vec::new());
            ui.draw(
                &mut renderer,
                &Theme::Light,
                &renderer::Style::default(),
                at,
            );
            let covers = ui.input_covers(&renderer);
            cache = ui.into_cache();

            (renderer.input_place().expect("a place").field, covers)
        })
        .collect()
}

/// A page with a field 20 from the top and the sides.
fn page<'a>() -> Page<'a> {
    container(TextInput::new("", "a song").id("field").on_input(|_| ()))
        .padding(20)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn painted<'a>(width: f32, height: f32) -> Container<'a, (), Theme, Renderer> {
    container(Space::new())
        .width(width)
        .height(height)
        .style(|_| container::background(Color::BLACK))
}

#[test]
fn a_field_on_top_has_nothing_over_it() {
    let (field, covers) = covers(vec![page()]).remove(0);
    assert_eq!(field.x, 20.0);
    assert_eq!(field.width, 360.0);
    assert_eq!(covers, []);
}

#[test]
fn a_layer_over_the_field_covers_it_until_it_closes() {
    let under = || stack![page(), Space::new()].into();
    let over = || stack![page(), opaque(painted(400.0, 300.0))].into();
    let frames = covers(vec![under(), over(), under()]);

    assert_eq!(frames[0].1, []);
    assert_eq!(frames[1].1, [Rectangle::with_size(SIZE)]);
    assert_eq!(frames[2].1, []);
}

#[test]
fn a_notice_covers_the_part_it_lies_over() {
    let notice = pin(opaque(painted(150.0, 100.0))).x(250.0);
    let (_, covers) = covers(vec![stack![page(), notice].into()]).remove(0);
    assert_eq!(
        covers,
        [Rectangle::new([250.0, 0.0].into(), Size::new(150.0, 100.0))]
    );
}

#[test]
fn an_overlay_covers_the_part_it_lies_over() {
    let menu = float(opaque(painted(150.0, 100.0))).translate(|_, _| Vector::new(250.0, 0.0));
    let (_, covers) = covers(vec![stack![page(), menu].into()]).remove(0);
    assert_eq!(
        covers,
        [Rectangle::new([250.0, 0.0].into(), Size::new(150.0, 100.0))]
    );
}

#[test]
fn a_scrim_that_paints_nothing_covers_the_field() {
    let scrim = opaque(mouse_area(Space::new().width(400).height(300)).on_press(()));
    let (field, covers) = covers(vec![stack![page(), scrim].into()]).remove(0);
    assert!(
        covers.iter().any(|cover| field.is_within(cover)),
        "{covers:?}"
    );
}

#[test]
fn a_shade_that_lets_touches_through_covers_nothing() {
    let shade = painted(400.0, 300.0);
    let (_, covers) = covers(vec![stack![page(), shade].into()]).remove(0);
    assert_eq!(covers, []);
}

#[test]
fn a_field_in_the_dialog_is_on_top() {
    let behind = container(TextInput::new("", "behind").on_input(|_| ()))
        .padding(20)
        .width(Length::Fill)
        .height(Length::Fill);
    let dialog = opaque(container(page()).style(|_| container::background(Color::WHITE)));
    let (field, covers) = covers(vec![stack![behind, dialog].into()]).remove(0);
    assert!(
        (20.0..44.0).contains(&field.height),
        "a low field: {field:?}"
    );
    assert_eq!(covers, [], "nor over its margin");
}

#[test]
fn a_button_beside_a_low_field_keeps_its_own_touches() {
    let page = |above: Page<'static>| {
        let field = TextInput::new("", "a song")
            .id("field")
            .on_input(|_| ())
            .padding(0);
        column![above, field].width(200).into()
    };
    let label = page(Space::new().width(100).height(40).into());
    let button = mouse_area(Space::new().width(100).height(40)).on_press(());
    let button = page(button.interaction(mouse::Interaction::Pointer).into());
    let frames = covers(vec![label, button]);

    assert_eq!(frames[0].1, [], "nothing there takes the touch");
    let (field, covers) = &frames[1];
    assert_eq!(covers.len(), 1, "{covers:?}");
    assert_eq!(
        (covers[0].x, covers[0].y + covers[0].height),
        (0.0, field.y)
    );
    assert!((90.0..=120.0).contains(&covers[0].width), "{covers:?}");
}

#[test]
fn a_scrolled_field_is_looked_for_where_it_shows() {
    let list = scrollable(column![page(), Space::new().height(2000)]).height(300);
    let (field, covers) = covers(vec![pin(list).position(Point::new(0.0, 40.0)).into()]).remove(0);
    assert_eq!(field.y, 60.0);
    assert_eq!(covers, []);
}
