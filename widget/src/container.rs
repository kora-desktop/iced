//! Containers let you align a widget inside their boundaries.
//!
//! # Example
//! ```no_run
//! # mod iced { pub mod widget { pub use iced_widget::*; } }
//! # pub type State = ();
//! # pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>;
//! use iced::widget::container;
//!
//! enum Message {
//!     // ...
//! }
//!
//! fn view(state: &State) -> Element<'_, Message> {
//!     container("This text is centered inside a rounded box!")
//!         .padding(10)
//!         .center(800)
//!         .style(container::rounded_box)
//!         .into()
//! }
//! ```
use crate::core::alignment::{self, Alignment};
use crate::core::animation::transition::{self, Eased, Key, Motion, Subject};
use crate::core::border::{self, Border};
use crate::core::gradient::{self, Gradient};
use crate::core::layout;
use crate::core::mouse;
use crate::core::overlay;
use crate::core::renderer;
use crate::core::theme;
use crate::core::widget::tree::{self, Tree};
use crate::core::widget::{self, Operation};
use crate::core::{
    self, Background, Color, Element, Event, Layout, Length, Padding, Pixels, Point, Rectangle,
    Shadow, Shell, Size, Theme, Vector, Widget, color,
};

/// A widget that aligns its contents inside of its boundaries.
///
/// # Example
/// ```no_run
/// # mod iced { pub mod widget { pub use iced_widget::*; } }
/// # pub type State = ();
/// # pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>;
/// use iced::widget::container;
///
/// enum Message {
///     // ...
/// }
///
/// fn view(state: &State) -> Element<'_, Message> {
///     container("This text is centered inside a rounded box!")
///         .padding(10)
///         .center(800)
///         .style(container::rounded_box)
///         .into()
/// }
/// ```
pub struct Container<'a, Message, Theme = crate::Theme, Renderer = crate::Renderer>
where
    Theme: Catalog,
    Renderer: core::Renderer,
{
    id: Option<widget::Id>,
    padding: Padding,
    width: Length,
    height: Length,
    max_width: f32,
    max_height: f32,
    horizontal_alignment: alignment::Horizontal,
    vertical_alignment: alignment::Vertical,
    clip: bool,
    content: Element<'a, Message, Theme, Renderer>,
    class: Theme::Class<'a>,
    key: Option<Key>,
    /// Whether it has a place of its own in the widget tree, to keep its look in.
    is_tracked: bool,
}

impl<'a, Message, Theme, Renderer> Container<'a, Message, Theme, Renderer>
where
    Theme: Catalog,
    Renderer: core::Renderer,
{
    /// Creates a [`Container`] with the given content.
    pub fn new(content: impl Into<Element<'a, Message, Theme, Renderer>>) -> Self {
        let content = content.into();
        let size = content.as_widget().size_hint();

        Container {
            id: None,
            padding: Padding::ZERO,
            width: size.width.fluid(),
            height: size.height.fluid(),
            max_width: f32::INFINITY,
            max_height: f32::INFINITY,
            horizontal_alignment: alignment::Horizontal::Left,
            vertical_alignment: alignment::Vertical::Top,
            clip: false,
            class: Theme::default(),
            key: None,
            is_tracked: false,
            content,
        }
    }

    /// Sets the [`widget::Id`] of the [`Container`].
    pub fn id(mut self, id: impl Into<widget::Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Sets the [`Padding`] of the [`Container`].
    pub fn padding<P: Into<Padding>>(mut self, padding: P) -> Self {
        self.padding = padding.into();
        self
    }

    /// Sets the width of the [`Container`].
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// Sets the height of the [`Container`].
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    /// Sets the maximum width of the [`Container`].
    pub fn max_width(mut self, max_width: impl Into<Pixels>) -> Self {
        self.max_width = max_width.into().0;
        self
    }

    /// Sets the maximum height of the [`Container`].
    pub fn max_height(mut self, max_height: impl Into<Pixels>) -> Self {
        self.max_height = max_height.into().0;
        self
    }

    /// Sets the width of the [`Container`] and centers its contents horizontally.
    pub fn center_x(self, width: impl Into<Length>) -> Self {
        self.width(width).align_x(alignment::Horizontal::Center)
    }

    /// Sets the height of the [`Container`] and centers its contents vertically.
    pub fn center_y(self, height: impl Into<Length>) -> Self {
        self.height(height).align_y(alignment::Vertical::Center)
    }

    /// Sets the width and height of the [`Container`] and centers its contents in
    /// both the horizontal and vertical axes.
    ///
    /// This is equivalent to chaining [`center_x`] and [`center_y`].
    ///
    /// [`center_x`]: Self::center_x
    /// [`center_y`]: Self::center_y
    pub fn center(self, length: impl Into<Length>) -> Self {
        let length = length.into();

        self.center_x(length).center_y(length)
    }

    /// Sets the width of the [`Container`] and aligns its contents to the left.
    pub fn align_left(self, width: impl Into<Length>) -> Self {
        self.width(width).align_x(alignment::Horizontal::Left)
    }

    /// Sets the width of the [`Container`] and aligns its contents to the right.
    pub fn align_right(self, width: impl Into<Length>) -> Self {
        self.width(width).align_x(alignment::Horizontal::Right)
    }

    /// Sets the height of the [`Container`] and aligns its contents to the top.
    pub fn align_top(self, height: impl Into<Length>) -> Self {
        self.height(height).align_y(alignment::Vertical::Top)
    }

    /// Sets the height of the [`Container`] and aligns its contents to the bottom.
    pub fn align_bottom(self, height: impl Into<Length>) -> Self {
        self.height(height).align_y(alignment::Vertical::Bottom)
    }

    /// Sets the content alignment for the horizontal axis of the [`Container`].
    pub fn align_x(mut self, alignment: impl Into<alignment::Horizontal>) -> Self {
        self.horizontal_alignment = alignment.into();
        self
    }

    /// Sets the content alignment for the vertical axis of the [`Container`].
    pub fn align_y(mut self, alignment: impl Into<alignment::Vertical>) -> Self {
        self.vertical_alignment = alignment.into();
        self
    }

    /// Sets whether the contents of the [`Container`] should be clipped on
    /// overflow.
    pub fn clip(mut self, clip: bool) -> Self {
        self.clip = clip;
        self
    }

    /// Sets the style of the [`Container`].
    #[must_use]
    pub fn style(mut self, style: impl Fn(&Theme) -> Style + 'a) -> Self
    where
        Theme::Class<'a>: From<StyleFn<'a, Theme>>,
    {
        self.class = (Box::new(style) as StyleFn<'a, Theme>).into();
        self
    }

    /// Eases the [`Container`] from one look to the next, such as a card the app paints as
    /// hovered or selected.
    ///
    /// `key` says what the [`Container`] stands for, like the id of the card: with another key
    /// it shows its look at once. An index will not do, see [`Key`].
    ///
    /// What is inside eases with it as far as it takes its color from [`Style::text_color`]. A
    /// text, an icon or a row with a color of its own needs a key of its own: in a list, the
    /// next one can look just like it.
    ///
    /// An eased [`Container`] has a place of its own in the widget tree, where a plain one
    /// shares its content's. One that starts or stops easing resets the state of its content,
    /// such as the focus of a text input, so where the key can be missing call
    /// [`eased_maybe`](Self::eased_maybe) every time.
    #[must_use]
    pub fn eased(self, key: impl std::hash::Hash) -> Self {
        self.eased_maybe(Some(key))
    }

    /// Like [`eased`](Self::eased) when there is a `key`. Without one it changes at once, and
    /// its content keeps its state when a key comes or goes.
    #[must_use]
    pub fn eased_maybe(mut self, key: Option<impl std::hash::Hash>) -> Self {
        self.key = key.map(Key::new);
        self.is_tracked = true;
        self
    }

    /// Sets the style class of the [`Container`].
    #[must_use]
    pub fn class(mut self, class: impl Into<Theme::Class<'a>>) -> Self {
        self.class = class.into();
        self
    }
}

impl<Message, Theme, Renderer> Container<'_, Message, Theme, Renderer>
where
    Theme: Catalog,
    Renderer: core::Renderer,
{
    /// What to paint now, on its way to the look its style asks for.
    fn look(&self, tree: &Tree, theme: &Theme, origin: Point) -> Style {
        let resolve = |()| theme.style(&self.class);

        if !self.is_tracked {
            return resolve(());
        }

        tree.state.downcast_ref::<State>().eased.look(
            (),
            resolve,
            Subject::at(origin).keyed(self.key),
            Motion::Default,
        )
    }
}

/// Where the state of the content is: an eased container keeps it below its own.
fn content_tree(is_tracked: bool, tree: &Tree) -> &Tree {
    if is_tracked { &tree.children[0] } else { tree }
}

fn content_tree_mut(is_tracked: bool, tree: &mut Tree) -> &mut Tree {
    if is_tracked {
        &mut tree.children[0]
    } else {
        tree
    }
}

/// The state of an eased [`Container`]: only the look it is leaving.
#[derive(Default)]
struct State {
    eased: Eased<Style>,
}

impl transition::Look for Style {
    // A container has no status: the app picks its look, hovered or selected, by itself.
    type Status = ();

    fn between(from: &Self, to: &Self, amount: f32, fill: f32) -> Self {
        if from.border_only != to.border_only {
            return *to;
        }

        Self {
            text_color: Color::lerp_maybe(from.text_color, to.text_color, fill),
            background: Background::lerp_maybe(from.background, to.background, fill),
            border: from.border.lerp(to.border, amount),
            shadow: from.shadow.lerp(to.shadow, amount),
            ..*to
        }
    }
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for Container<'_, Message, Theme, Renderer>
where
    Theme: Catalog,
    Renderer: core::Renderer,
{
    fn tag(&self) -> tree::Tag {
        if self.is_tracked {
            tree::Tag::of::<State>()
        } else {
            self.content.as_widget().tag()
        }
    }

    fn state(&self) -> tree::State {
        if self.is_tracked {
            tree::State::new(State::default())
        } else {
            self.content.as_widget().state()
        }
    }

    fn children(&self) -> Vec<Tree> {
        if self.is_tracked {
            vec![Tree::new(&self.content)]
        } else {
            self.content.as_widget().children()
        }
    }

    fn diff(&self, tree: &mut Tree) {
        if self.is_tracked {
            tree.diff_children(std::slice::from_ref(&self.content));
        } else {
            self.content.as_widget().diff(tree);
        }
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: self.width,
            height: self.height,
        }
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout(
            limits,
            self.width,
            self.height,
            self.max_width,
            self.max_height,
            self.padding,
            self.horizontal_alignment,
            self.vertical_alignment,
            |limits| {
                self.content.as_widget_mut().layout(
                    content_tree_mut(self.is_tracked, tree),
                    renderer,
                    limits,
                )
            },
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(self.id.as_ref(), layout.bounds());
        operation.traverse(&mut |operation| {
            self.content.as_widget_mut().operate(
                content_tree_mut(self.is_tracked, tree),
                layout.children().next().unwrap(),
                renderer,
                operation,
            );
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            content_tree_mut(self.is_tracked, tree),
            event,
            layout.children().next().unwrap(),
            cursor,
            renderer,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            content_tree(self.is_tracked, tree),
            layout.children().next().unwrap(),
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        renderer_style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let style = self.look(tree, theme, bounds.position());

        if let Some(clipped_viewport) = bounds.intersection(viewport) {
            draw_background(renderer, &style, bounds);

            let mut draw = || {
                self.content.as_widget().draw(
                    content_tree(self.is_tracked, tree),
                    renderer,
                    theme,
                    &renderer::Style {
                        text_color: style.text_color.unwrap_or(renderer_style.text_color),
                    },
                    layout.children().next().unwrap(),
                    cursor,
                    if self.clip {
                        &clipped_viewport
                    } else {
                        viewport
                    },
                );
            };

            // What is inside may be a list, so it does not stand for this container's item.
            if self.key.is_some() {
                transition::draw_item(None, draw);
            } else {
                draw();
            }
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            content_tree_mut(self.is_tracked, tree),
            layout.children().next().unwrap(),
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message, Theme, Renderer> From<Container<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: Catalog + 'a,
    Renderer: core::Renderer + 'a,
{
    fn from(
        container: Container<'a, Message, Theme, Renderer>,
    ) -> Element<'a, Message, Theme, Renderer> {
        Element::new(container)
    }
}

/// Computes the layout of a [`Container`].
pub fn layout(
    limits: &layout::Limits,
    width: Length,
    height: Length,
    max_width: f32,
    max_height: f32,
    padding: Padding,
    horizontal_alignment: alignment::Horizontal,
    vertical_alignment: alignment::Vertical,
    layout_content: impl FnOnce(&layout::Limits) -> layout::Node,
) -> layout::Node {
    layout::positioned(
        &limits.max_width(max_width).max_height(max_height),
        width,
        height,
        padding,
        |limits| layout_content(&limits.loose()),
        |content, size| {
            content.align(
                Alignment::from(horizontal_alignment),
                Alignment::from(vertical_alignment),
                size,
            )
        },
    )
}

/// Draws the background of a [`Container`] given its [`Style`] and its `bounds`.
pub fn draw_background<Renderer>(renderer: &mut Renderer, style: &Style, bounds: Rectangle)
where
    Renderer: core::Renderer,
{
    if style.background.is_some() || style.border.width > 0.0 || style.shadow.color.a > 0.0 {
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                border: style.border,
                shadow: style.shadow,
                snap: style.snap,
                border_only: style.border_only,
            },
            style
                .background
                .unwrap_or(Background::Color(Color::TRANSPARENT)),
        );
    }
}

/// The appearance of a container.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    /// The text [`Color`] of the container.
    pub text_color: Option<Color>,
    /// The [`Background`] of the container.
    pub background: Option<Background>,
    /// The [`Border`] of the container.
    pub border: Border,
    /// The [`Shadow`] of the container.
    pub shadow: Shadow,
    /// Whether the container should be snapped to the pixel grid.
    pub snap: bool,
    /// Whether only the border should be rendered (background fills border area only).
    /// When true, the background gradient fills only the border region, not the interior.
    /// This is useful for gradient borders where you want the gradient to appear
    /// only in the border area.
    pub border_only: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            text_color: None,
            background: None,
            border: Border::default(),
            shadow: Shadow::default(),
            snap: renderer::CRISP,
            border_only: false,
        }
    }
}

impl Style {
    /// Updates the text color of the [`Style`].
    pub fn color(self, color: impl Into<Color>) -> Self {
        Self {
            text_color: Some(color.into()),
            ..self
        }
    }

    /// Updates the border of the [`Style`].
    pub fn border(self, border: impl Into<Border>) -> Self {
        Self {
            border: border.into(),
            ..self
        }
    }

    /// Updates the background of the [`Style`].
    pub fn background(self, background: impl Into<Background>) -> Self {
        Self {
            background: Some(background.into()),
            ..self
        }
    }

    /// Updates the shadow of the [`Style`].
    pub fn shadow(self, shadow: impl Into<Shadow>) -> Self {
        Self {
            shadow: shadow.into(),
            ..self
        }
    }

    /// Sets whether only the border should be rendered.
    /// When true, the background fills only the border region, not the interior.
    /// This is useful for gradient borders.
    pub fn border_only(self, border_only: bool) -> Self {
        Self {
            border_only,
            ..self
        }
    }
}

impl From<Color> for Style {
    fn from(color: Color) -> Self {
        Self::default().background(color)
    }
}

impl From<Gradient> for Style {
    fn from(gradient: Gradient) -> Self {
        Self::default().background(gradient)
    }
}

impl From<gradient::Linear> for Style {
    fn from(gradient: gradient::Linear) -> Self {
        Self::default().background(gradient)
    }
}

impl From<gradient::Conic> for Style {
    fn from(gradient: gradient::Conic) -> Self {
        Self::default().background(gradient)
    }
}

/// The theme catalog of a [`Container`].
pub trait Catalog {
    /// The item class of the [`Catalog`].
    type Class<'a>;

    /// The default class produced by the [`Catalog`].
    fn default<'a>() -> Self::Class<'a>;

    /// The [`Style`] of a class with the given status.
    fn style(&self, class: &Self::Class<'_>) -> Style;
}

/// A styling function for a [`Container`].
pub type StyleFn<'a, Theme> = Box<dyn Fn(&Theme) -> Style + 'a>;

impl<Theme> From<Style> for StyleFn<'_, Theme> {
    fn from(style: Style) -> Self {
        Box::new(move |_theme| style)
    }
}

impl Catalog for Theme {
    type Class<'a> = StyleFn<'a, Self>;

    fn default<'a>() -> Self::Class<'a> {
        Box::new(transparent)
    }

    fn style(&self, class: &Self::Class<'_>) -> Style {
        class(self)
    }
}

/// A transparent [`Container`].
pub fn transparent<Theme>(_theme: &Theme) -> Style {
    Style::default()
}

/// A [`Container`] with the given [`Background`].
pub fn background(background: impl Into<Background>) -> Style {
    Style::default().background(background)
}

/// A rounded [`Container`] with a background.
pub fn rounded_box(theme: &Theme) -> Style {
    let palette = theme.extended_palette();

    Style {
        background: Some(palette.background.weak.color.into()),
        text_color: Some(palette.background.weak.text),
        border: border::rounded(2),
        ..Style::default()
    }
}

/// A bordered [`Container`] with a background.
pub fn bordered_box(theme: &Theme) -> Style {
    let palette = theme.extended_palette();

    Style {
        background: Some(palette.background.weakest.color.into()),
        text_color: Some(palette.background.weakest.text),
        border: Border {
            width: 1.0,
            radius: 5.0.into(),
            color: palette.background.weak.color,
            ..Default::default()
        },
        ..Style::default()
    }
}

/// A [`Container`] with a dark background and white text.
pub fn dark(_theme: &Theme) -> Style {
    style(theme::palette::Pair {
        color: color!(0x111111),
        text: Color::WHITE,
    })
}

/// A [`Container`] with a primary background color.
pub fn primary(theme: &Theme) -> Style {
    let palette = theme.extended_palette();

    style(palette.primary.base)
}

/// A [`Container`] with a secondary background color.
pub fn secondary(theme: &Theme) -> Style {
    let palette = theme.extended_palette();

    style(palette.secondary.base)
}

/// A [`Container`] with a success background color.
pub fn success(theme: &Theme) -> Style {
    let palette = theme.extended_palette();

    style(palette.success.base)
}

/// A [`Container`] with a warning background color.
pub fn warning(theme: &Theme) -> Style {
    let palette = theme.extended_palette();

    style(palette.warning.base)
}

/// A [`Container`] with a danger background color.
pub fn danger(theme: &Theme) -> Style {
    let palette = theme.extended_palette();

    style(palette.danger.base)
}

fn style(pair: theme::palette::Pair) -> Style {
    Style {
        background: Some(pair.color.into()),
        text_color: Some(pair.text),
        border: border::rounded(2),
        ..Style::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::Space;
    use crate::core::time::{Duration, Instant};

    use std::cell::Cell;

    thread_local! {
        static NOW: Cell<Option<Instant>> = const { Cell::new(None) };
    }

    fn held() -> Instant {
        NOW.get().expect("the clock is held")
    }

    fn advance(milliseconds: u64) {
        NOW.set(Some(held() + Duration::from_millis(milliseconds)));
    }

    /// A card the app paints as selected or not, as a row or a card of a list is.
    fn card(selected: bool) -> Container<'static, (), Theme, ()> {
        Container::new(Space::new())
            .eased("card")
            .style(move |_| Style {
                background: selected.then(|| Color::WHITE.into()),
                ..Style::default()
            })
    }

    fn alpha(card: &Container<'_, (), Theme, ()>, tree: &Tree) -> f32 {
        match card.look(tree, &Theme::Dark, Point::ORIGIN).background {
            Some(Background::Color(color)) => color.a,
            _ => 0.0,
        }
    }

    /// The card's fill before it is selected, 40 ms into it, and a second later, and whether it
    /// then still asks for frames.
    fn selected_over_time() -> ([f32; 3], bool) {
        NOW.set(Some(Instant::now()));
        transition::set_clock(held);

        let rest = card(false);
        let mut tree = Tree::new(&rest as &dyn Widget<(), Theme, ()>);
        let _ = alpha(&rest, &tree);
        advance(1000);

        let selected = card(true);
        tree.diff(&selected as &dyn Widget<(), Theme, ()>);
        let first = alpha(&selected, &tree);
        advance(40);
        let halfway = alpha(&selected, &tree);
        advance(1000);
        let _ = transition::take_frame_request();
        let last = alpha(&selected, &tree);

        ([first, halfway, last], transition::take_frame_request())
    }

    #[test]
    fn a_card_the_app_selects_eases_and_then_rests() {
        transition::set_default(transition::built_in);
        transition::enable(true);
        let ([first, halfway, last], asks) = selected_over_time();
        transition::enable(false);

        assert_eq!(first, 0.0);
        assert!(halfway > 0.0 && halfway < 1.0, "{halfway}");
        assert_eq!(last, 1.0);
        assert!(!asks, "a settled card asks for nothing");
    }

    #[test]
    fn a_card_steps_without_an_event_loop() {
        assert_eq!(selected_over_time(), ([1.0; 3], false));
    }

    struct Content;

    impl Widget<(), Theme, ()> for Content {
        fn tag(&self) -> tree::Tag {
            tree::Tag::of::<u32>()
        }

        fn state(&self) -> tree::State {
            tree::State::new(0_u32)
        }

        fn size(&self) -> Size<Length> {
            Size::new(Length::Shrink, Length::Shrink)
        }

        fn layout(&mut self, _: &mut Tree, (): &(), _: &layout::Limits) -> layout::Node {
            layout::Node::new(Size::ZERO)
        }

        fn draw(
            &self,
            _: &Tree,
            (): &mut (),
            _: &Theme,
            _: &renderer::Style,
            _: Layout<'_>,
            _: mouse::Cursor,
            _: &Rectangle,
        ) {
        }
    }

    /// A field that gains or loses a plain container around it keeps its focus and its text.
    #[test]
    fn a_plain_container_shares_the_state_of_its_content() {
        let mut tree = Tree::new(&Content as &dyn Widget<(), Theme, ()>);
        *tree.state.downcast_mut::<u32>() = 7;

        let wrapped: Container<'_, (), Theme, ()> = Container::new(Element::new(Content));
        tree.diff(&wrapped as &dyn Widget<(), Theme, ()>);
        assert_eq!(*tree.state.downcast_ref::<u32>(), 7);

        tree.diff(&Content as &dyn Widget<(), Theme, ()>);
        assert_eq!(*tree.state.downcast_ref::<u32>(), 7);
    }

    /// So does one in a card whose key comes and goes.
    #[test]
    fn a_key_that_may_be_missing_keeps_the_state_of_the_content() {
        let card = |key: Option<u32>| -> Container<'_, (), Theme, ()> {
            Container::new(Element::new(Content)).eased_maybe(key)
        };

        let mut tree = Tree::new(&card(None) as &dyn Widget<(), Theme, ()>);
        *tree.children[0].state.downcast_mut::<u32>() = 7;

        for key in [Some(1), Some(2), None] {
            tree.diff(&card(key) as &dyn Widget<(), Theme, ()>);
            assert_eq!(*tree.children[0].state.downcast_ref::<u32>(), 7);
        }

        tree.diff(&card(None).eased(3) as &dyn Widget<(), Theme, ()>);
        assert_eq!(*tree.children[0].state.downcast_ref::<u32>(), 7);
    }

    /// A renderer that only remembers the colors of the texts and the icons.
    #[derive(Default)]
    struct Recorder {
        labels: Vec<Color>,
        icons: Vec<Color>,
    }

    impl core::Renderer for Recorder {
        fn start_layer(&mut self, _: Rectangle) {}

        fn end_layer(&mut self) {}

        fn start_transformation(&mut self, _: core::Transformation) {}

        fn end_transformation(&mut self) {}

        fn fill_quad(&mut self, _: renderer::Quad, _: impl Into<Background>) {}

        fn allocate_image(
            &mut self,
            _: &core::image::Handle,
            _: impl FnOnce(Result<core::image::Allocation, core::image::Error>) + Send + 'static,
        ) {
        }

        fn hint(&mut self, _: f32) {}

        fn scale_factor(&self) -> Option<f32> {
            None
        }

        fn reset(&mut self, _: Rectangle) {}
    }

    impl core::text::Renderer for Recorder {
        type Font = core::Font;
        type Paragraph = ();
        type Editor = ();

        const ICON_FONT: core::Font = core::Font::DEFAULT;
        const CHECKMARK_ICON: char = '0';
        const ARROW_DOWN_ICON: char = '0';
        const SCROLL_UP_ICON: char = '0';
        const SCROLL_DOWN_ICON: char = '0';
        const SCROLL_LEFT_ICON: char = '0';
        const SCROLL_RIGHT_ICON: char = '0';
        const ICED_LOGO: char = '0';

        fn default_font(&self) -> core::Font {
            core::Font::DEFAULT
        }

        fn default_size(&self) -> Pixels {
            Pixels(16.0)
        }

        fn fill_paragraph(&mut self, (): &(), _: Point, color: Color, _: Rectangle) {
            self.labels.push(color);
        }

        fn fill_editor(&mut self, (): &(), _: Point, _: Color, _: Rectangle) {}

        fn fill_text(&mut self, _: core::Text, _: Point, color: Color, _: Rectangle) {
            self.labels.push(color);
        }
    }

    impl core::svg::Renderer for Recorder {
        fn measure_svg(&self, _: &core::svg::Handle) -> Size<u32> {
            Size::new(16, 16)
        }

        fn draw_svg(&mut self, svg: core::svg::Svg, _: Rectangle, _: Rectangle) {
            self.icons.extend(svg.color);
        }
    }

    type Listed<'a> = Element<'a, (), Theme, Recorder>;

    /// A label with a size, as [`Recorder`] measures none and an empty one is not drawn.
    fn label() -> crate::Text<'static, Theme, Recorder> {
        crate::Text::new("Untitled").width(60).height(16)
    }

    /// The text and the icon every row of the list has, in the color that tells them apart.
    fn untitled(color: Color) -> Listed<'static> {
        let row = crate::Row::new().height(20).push(label().color(color));

        #[cfg(feature = "svg")]
        let row = row.push(
            crate::Svg::new(core::svg::Handle::from_memory(b"<svg/>".as_slice()))
                .width(16)
                .height(16)
                .style(move |_, _| crate::svg::Style { color: Some(color) }),
        );

        row.into()
    }

    /// Draws `view` the way an event loop does, after what `tree` has seen before.
    fn paint(mut view: Container<'_, (), Theme, Recorder>, tree: &mut Tree) -> Recorder {
        let size = Size::new(200.0, 200.0);
        let mut renderer = Recorder::default();

        tree.diff(&view as &dyn Widget<(), Theme, Recorder>);
        let node = view.layout(tree, &renderer, &layout::Limits::new(Size::ZERO, size));
        view.draw(
            tree,
            &mut renderer,
            &Theme::Dark,
            &renderer::Style::default(),
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &Rectangle::with_size(size),
        );

        renderer
    }

    fn hold_and_ease() {
        NOW.set(Some(Instant::now()));
        transition::set_clock(held);
        transition::set_default(transition::built_in);
        transition::enable(true);
    }

    /// The first of two rows that read the same is marked, and deleted. The other takes its
    /// place, and not one frame shows it in the color of the mark.
    #[test]
    fn a_row_never_shows_the_color_of_the_deleted_one_before_it() {
        const MARKED: Color = Color::WHITE;
        const PLAIN: Color = Color::BLACK;

        let rows: [fn(Color) -> Listed<'static>; 5] = [
            untitled,
            |color| Container::new(untitled(color)).into(),
            |color| crate::MouseArea::new(untitled(color)).into(),
            |color| crate::Button::new(untitled(color)).into(),
            |color| {
                crate::Button::new(untitled(color))
                    .eased(color == MARKED)
                    .into()
            },
        ];

        hold_and_ease();
        for (kind, row) in rows.into_iter().enumerate() {
            let list = |colors: &[Color], has_focus: bool| {
                Container::new(crate::Column::with_children(
                    colors.iter().map(|color| row(*color)),
                ))
                .eased("list")
                .style(move |_| Style {
                    background: has_focus.then(|| Color::WHITE.into()),
                    ..Style::default()
                })
            };
            let mut tree = Tree::empty();

            let before = paint(list(&[MARKED, PLAIN], true), &mut tree);
            assert_eq!(before.labels, [MARKED, PLAIN], "row {kind}");
            advance(1000);

            for frame in 0..12 {
                let after = paint(list(&[PLAIN], false), &mut tree);
                let icons = if cfg!(feature = "svg") { 1 } else { 0 };

                assert_eq!(after.labels, [PLAIN], "row {kind}, frame {frame}");
                assert_eq!(after.icons, vec![PLAIN; icons], "row {kind}, frame {frame}");
                advance(16);
            }
        }
        transition::enable(false);
    }

    /// What takes the text color of a card eases with the card, and what a button with a key
    /// shows eases with the button.
    #[test]
    fn a_label_eases_with_the_card_or_the_row_it_names() {
        fn card(is_selected: bool) -> Container<'static, (), Theme, Recorder> {
            let ink = if is_selected {
                Color::WHITE
            } else {
                Color::BLACK
            };

            Container::new(crate::column![
                label(),
                crate::Button::new(untitled(ink)).eased("row"),
            ])
            .eased("card")
            .style(move |_| Style {
                text_color: Some(ink),
                ..Style::default()
            })
        }

        hold_and_ease();
        let mut tree = Tree::empty();
        let _ = paint(card(false), &mut tree);
        advance(1000);
        let _ = paint(card(true), &mut tree);
        advance(40);
        let halfway = paint(card(true), &mut tree);
        advance(1000);
        let settled = paint(card(true), &mut tree);
        transition::enable(false);

        assert_eq!(halfway.labels.len(), 2);
        for color in halfway.labels.into_iter().chain(halfway.icons) {
            assert!(color.r > 0.0 && color.r < 1.0, "{color:?}");
        }
        assert_eq!(settled.labels, [Color::WHITE; 2]);
    }
}
