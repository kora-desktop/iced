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
    /// An eased [`Container`] has a place of its own in the widget tree, where a plain one
    /// shares its content's. Call this always or never for the same container: one that starts
    /// or stops easing resets the state of its content, such as the focus of a text input.
    #[must_use]
    pub fn eased(mut self, key: impl std::hash::Hash) -> Self {
        self.key = Some(Key::new(key));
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

        if self.key.is_none() {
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
fn content_tree(key: Option<Key>, tree: &Tree) -> &Tree {
    if key.is_some() {
        &tree.children[0]
    } else {
        tree
    }
}

fn content_tree_mut(key: Option<Key>, tree: &mut Tree) -> &mut Tree {
    if key.is_some() {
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
        if self.key.is_some() {
            tree::Tag::of::<State>()
        } else {
            self.content.as_widget().tag()
        }
    }

    fn state(&self) -> tree::State {
        if self.key.is_some() {
            tree::State::new(State::default())
        } else {
            self.content.as_widget().state()
        }
    }

    fn children(&self) -> Vec<Tree> {
        if self.key.is_some() {
            vec![Tree::new(&self.content)]
        } else {
            self.content.as_widget().children()
        }
    }

    fn diff(&self, tree: &mut Tree) {
        if self.key.is_some() {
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
                    content_tree_mut(self.key, tree),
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
                content_tree_mut(self.key, tree),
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
            content_tree_mut(self.key, tree),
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
            content_tree(self.key, tree),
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

            transition::draw_item(self.key, || {
                self.content.as_widget().draw(
                    content_tree(self.key, tree),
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
            });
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
            content_tree_mut(self.key, tree),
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

    /// A field that gains or loses a plain container around it keeps its focus and its text.
    #[test]
    fn a_plain_container_shares_the_state_of_its_content() {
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

        let mut tree = Tree::new(&Content as &dyn Widget<(), Theme, ()>);
        *tree.state.downcast_mut::<u32>() = 7;

        let wrapped: Container<'_, (), Theme, ()> = Container::new(Element::new(Content));
        tree.diff(&wrapped as &dyn Widget<(), Theme, ()>);
        assert_eq!(*tree.state.downcast_ref::<u32>(), 7);

        tree.diff(&Content as &dyn Widget<(), Theme, ()>);
        assert_eq!(*tree.state.downcast_ref::<u32>(), 7);
    }
}
