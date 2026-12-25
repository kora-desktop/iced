//! Togglers let users make binary choices by toggling a switch.
//!
//! # Example
//! ```no_run
//! # mod iced { pub mod widget { pub use iced_widget::*; } pub use iced_widget::Renderer; pub use iced_widget::core::*; }
//! # pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>;
//! #
//! use iced::widget::toggler;
//!
//! struct State {
//!    is_checked: bool,
//! }
//!
//! enum Message {
//!     TogglerToggled(bool),
//! }
//!
//! fn view(state: &State) -> Element<'_, Message> {
//!     toggler(state.is_checked)
//!         .label("Toggle me!")
//!         .on_toggle(Message::TogglerToggled)
//!         .into()
//! }
//!
//! fn update(state: &mut State, message: Message) {
//!     match message {
//!         Message::TogglerToggled(is_checked) => {
//!             state.is_checked = is_checked;
//!         }
//!     }
//! }
//! ```
use crate::core::alignment;
use crate::core::animation::transition::{self, Eased, Key, Marked, Motion, Subject, Turn};
use crate::core::border;
use crate::core::layout;
use crate::core::mouse;
use crate::core::renderer;
use crate::core::text;
use crate::core::touch;
use crate::core::widget;
use crate::core::widget::operation::accessible::{Accessible, Role};
use crate::core::widget::tree::{self, Tree};
use crate::core::window;
use crate::core::{
    Background, Border, Color, Element, Event, Layout, Length, Pixels, Rectangle, Shell, Size,
    Theme, Widget,
};

/// A toggler widget.
///
/// # Example
/// ```no_run
/// # mod iced { pub mod widget { pub use iced_widget::*; } pub use iced_widget::Renderer; pub use iced_widget::core::*; }
/// # pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>;
/// #
/// use iced::widget::toggler;
///
/// struct State {
///    is_checked: bool,
/// }
///
/// enum Message {
///     TogglerToggled(bool),
/// }
///
/// fn view(state: &State) -> Element<'_, Message> {
///     toggler(state.is_checked)
///         .label("Toggle me!")
///         .on_toggle(Message::TogglerToggled)
///         .into()
/// }
///
/// fn update(state: &mut State, message: Message) {
///     match message {
///         Message::TogglerToggled(is_checked) => {
///             state.is_checked = is_checked;
///         }
///     }
/// }
/// ```
pub struct Toggler<'a, Message, Theme = crate::Theme, Renderer = crate::Renderer>
where
    Theme: Catalog,
    Renderer: text::Renderer,
{
    is_toggled: bool,
    on_toggle: Option<Box<dyn Fn(bool) -> Message + 'a>>,
    label: Option<text::Fragment<'a>>,
    width: Length,
    size: f32,
    text_size: Option<Pixels>,
    letter_spacing: Option<Pixels>,
    line_height: text::LineHeight,
    alignment: text::Alignment,
    text_shaping: text::Shaping,
    wrapping: text::Wrapping,
    spacing: f32,
    font: Option<Renderer::Font>,
    class: Theme::Class<'a>,
    last_status: Option<Status>,
    motion: Motion,
    key: Option<Key>,
}

impl<'a, Message, Theme, Renderer> Toggler<'a, Message, Theme, Renderer>
where
    Theme: Catalog,
    Renderer: text::Renderer,
{
    /// The default size of a [`Toggler`].
    pub const DEFAULT_SIZE: f32 = 16.0;

    /// Creates a new [`Toggler`].
    ///
    /// It expects:
    ///   * a boolean describing whether the [`Toggler`] is checked or not
    ///   * An optional label for the [`Toggler`]
    ///   * a function that will be called when the [`Toggler`] is toggled. It
    ///     will receive the new state of the [`Toggler`] and must produce a
    ///     `Message`.
    pub fn new(is_toggled: bool) -> Self {
        Toggler {
            is_toggled,
            on_toggle: None,
            label: None,
            width: Length::Shrink,
            size: Self::DEFAULT_SIZE,
            text_size: None,
            letter_spacing: None,
            line_height: text::LineHeight::default(),
            alignment: text::Alignment::Default,
            text_shaping: text::Shaping::default(),
            wrapping: text::Wrapping::default(),
            spacing: Self::DEFAULT_SIZE / 2.0,
            font: None,
            class: Theme::default(),
            last_status: None,
            motion: Motion::default(),
            key: None,
        }
    }

    /// Sets the label of the [`Toggler`].
    pub fn label(mut self, label: impl text::IntoFragment<'a>) -> Self {
        self.label = Some(label.into_fragment());
        self
    }

    /// Sets the message that should be produced when a user toggles
    /// the [`Toggler`].
    ///
    /// If this method is not called, the [`Toggler`] will be disabled.
    pub fn on_toggle(mut self, on_toggle: impl Fn(bool) -> Message + 'a) -> Self {
        self.on_toggle = Some(Box::new(on_toggle));
        self
    }

    /// Sets the message that should be produced when a user toggles
    /// the [`Toggler`], if `Some`.
    ///
    /// If `None`, the [`Toggler`] will be disabled.
    pub fn on_toggle_maybe(mut self, on_toggle: Option<impl Fn(bool) -> Message + 'a>) -> Self {
        self.on_toggle = on_toggle.map(|on_toggle| Box::new(on_toggle) as _);
        self
    }

    /// Sets the size of the [`Toggler`].
    pub fn size(mut self, size: impl Into<Pixels>) -> Self {
        self.size = size.into().0;
        self
    }

    /// Sets the width of the [`Toggler`].
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// Sets the text size o the [`Toggler`].
    pub fn text_size(mut self, text_size: impl Into<Pixels>) -> Self {
        self.text_size = Some(text_size.into());
        self
    }

    /// Sets the letter spacing of the text of the [`Toggler`].
    pub fn letter_spacing(mut self, letter_spacing: impl Into<Pixels>) -> Self {
        self.letter_spacing = Some(letter_spacing.into());
        self
    }

    /// Sets the text [`text::LineHeight`] of the [`Toggler`].
    pub fn line_height(mut self, line_height: impl Into<text::LineHeight>) -> Self {
        self.line_height = line_height.into();
        self
    }

    /// Sets the horizontal alignment of the text of the [`Toggler`]
    pub fn alignment(mut self, alignment: impl Into<text::Alignment>) -> Self {
        self.alignment = alignment.into();
        self
    }

    /// Sets the [`text::Shaping`] strategy of the [`Toggler`].
    pub fn shaping(mut self, shaping: text::Shaping) -> Self {
        self.text_shaping = shaping;
        self
    }

    /// Sets the [`text::Wrapping`] strategy of the [`Toggler`].
    pub fn wrapping(mut self, wrapping: text::Wrapping) -> Self {
        self.wrapping = wrapping;
        self
    }

    /// Sets the spacing between the [`Toggler`] and the text.
    pub fn spacing(mut self, spacing: impl Into<Pixels>) -> Self {
        self.spacing = spacing.into().0;
        self
    }

    /// Sets the [`Renderer::Font`] of the text of the [`Toggler`]
    ///
    /// [`Renderer::Font`]: crate::core::text::Renderer
    pub fn font(mut self, font: impl Into<Renderer::Font>) -> Self {
        self.font = Some(font.into());
        self
    }

    /// Sets how the [`Toggler`] goes from one look to the next when its own status changes:
    /// hovered, toggled or disabled.
    ///
    /// By default it eases over the [process-wide transition](transition::set_default);
    /// [`Motion::Snap`] steps, for a look that must never lag behind what it shows.
    #[must_use]
    pub fn motion(mut self, motion: Motion) -> Self {
        self.motion = motion;
        self
    }

    /// Eases the changes the app makes to the look too, such as a selection.
    ///
    /// `key` says what the [`Toggler`] stands for, like the id of a row: with another key it
    /// shows its look at once. An index will not do, see [`Key`](transition::Key).
    ///
    /// Without a key, its label is what tells it from the next one. One without either eases
    /// only when it was pressed itself: the app may as well show another item in its place.
    #[must_use]
    pub fn eased(mut self, key: impl std::hash::Hash) -> Self {
        self.key = Some(Key::new(key));
        self
    }

    /// Whether anything tells it from another one that takes its place.
    fn is_named(&self) -> bool {
        self.key.is_some() || self.label.as_deref().is_some_and(|label| !label.is_empty())
    }

    /// What to paint now, on its way to the look its style asks for.
    fn look(&self, tree: &Tree, theme: &Theme, origin: crate::core::Point) -> Marked<Style> {
        let status = self.last_status.unwrap_or(Status::Disabled {
            is_toggled: self.is_toggled,
        });

        let state = tree.state.downcast_ref::<State<Renderer::Paragraph>>();
        let motion = state
            .turn
            .motion(status.is_toggled(), self.is_named(), self.motion);

        state.eased.look(
            status,
            |status| Marked::new(theme.style(&self.class, status), status.is_toggled()),
            Subject::at(origin)
                .keyed(self.key)
                .labelled(self.label.as_deref()),
            motion,
        )
    }

    /// Sets the style of the [`Toggler`].
    #[must_use]
    pub fn style(mut self, style: impl Fn(&Theme, Status) -> Style + 'a) -> Self
    where
        Theme::Class<'a>: From<StyleFn<'a, Theme>>,
    {
        self.class = (Box::new(style) as StyleFn<'a, Theme>).into();
        self
    }

    /// Sets the style class of the [`Toggler`].
    #[cfg(feature = "advanced")]
    #[must_use]
    pub fn class(mut self, class: impl Into<Theme::Class<'a>>) -> Self {
        self.class = class.into();
        self
    }
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for Toggler<'_, Message, Theme, Renderer>
where
    Theme: Catalog,
    Renderer: text::Renderer,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State<Renderer::Paragraph>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::<Renderer::Paragraph>::default())
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: self.width,
            height: Length::Shrink,
        }
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let limits = limits.width(self.width);

        layout::next_to_each_other(
            &limits,
            if self.label.is_some() {
                self.spacing
            } else {
                0.0
            },
            |_| {
                let size = if renderer::CRISP {
                    let scale_factor = renderer.scale_factor().unwrap_or(1.0);

                    (self.size * scale_factor).round() / scale_factor
                } else {
                    self.size
                };

                layout::Node::new(Size::new(2.0 * size, size))
            },
            |limits| {
                if let Some(label) = self.label.as_deref() {
                    let state = tree.state.downcast_mut::<State<Renderer::Paragraph>>();

                    widget::text::layout(
                        &mut state.label,
                        renderer,
                        limits,
                        label,
                        widget::text::Format {
                            width: self.width,
                            height: Length::Shrink,
                            line_height: self.line_height,
                            size: self.text_size,
                            font: self.font,
                            align_x: self.alignment,
                            align_y: alignment::Vertical::Top,
                            shaping: self.text_shaping,
                            wrapping: self.wrapping,
                            ellipsis: text::Ellipsis::None,
                            max_lines: None,
                            letter_spacing: self.letter_spacing.map(|p| p.0),
                        },
                    )
                } else {
                    layout::Node::new(Size::ZERO)
                }
            },
        )
    }

    fn operate(
        &mut self,
        _tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        operation.accessible(
            None,
            layout.bounds(),
            &Accessible {
                role: Role::Switch,
                label: self.label.as_deref(),
                toggled: Some(self.is_toggled),
                disabled: self.on_toggle.is_none(),
                ..Accessible::default()
            },
        );

        if let Some(label) = self.label.as_deref() {
            operation.text(None, layout.bounds(), label);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let turn = &mut tree.state.downcast_mut::<State<Renderer::Paragraph>>().turn;
        turn.observe(event);

        let Some(on_toggle) = &self.on_toggle else {
            return;
        };

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                let mouse_over = cursor.is_over(layout.bounds());

                if mouse_over && !shell.is_event_captured() {
                    turn.ask(!self.is_toggled);
                    shell.publish(on_toggle(!self.is_toggled));
                    shell.capture_event();
                }
            }
            _ => {}
        }

        let current_status = if self.on_toggle.is_none() {
            Status::Disabled {
                is_toggled: self.is_toggled,
            }
        } else if cursor.is_over(layout.bounds()) {
            Status::Hovered {
                is_toggled: self.is_toggled,
            }
        } else {
            Status::Active {
                is_toggled: self.is_toggled,
            }
        };

        let is_easing = tree
            .state
            .downcast_ref::<State<Renderer::Paragraph>>()
            .eased
            .observe(current_status, self.motion);

        if let Event::Window(window::Event::RedrawRequested(_now)) = event {
            if is_easing {
                shell.request_redraw();
            }

            self.last_status = Some(current_status);
        } else if self
            .last_status
            .is_some_and(|status| status != current_status)
        {
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            if self.on_toggle.is_some() {
                mouse::Interaction::Pointer
            } else {
                mouse::Interaction::NotAllowed
            }
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        defaults: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let mut children = layout.children();
        let toggler_layout = children.next().unwrap();

        let Marked { style, mark } = self.look(tree, theme, layout.position());

        if self.label.is_some() {
            let label_layout = children.next().unwrap();
            let state: &State<Renderer::Paragraph> = tree.state.downcast_ref();

            crate::text::draw(
                renderer,
                defaults,
                label_layout.bounds(),
                state.label.raw(),
                crate::text::Style {
                    color: style.text_color,
                },
                viewport,
            );
        }

        let scale_factor = renderer.scale_factor().unwrap_or(1.0);
        let bounds = toggler_layout.bounds();

        let border_radius = style
            .border_radius
            .unwrap_or_else(|| border::Radius::new(bounds.height / 2.0));

        renderer.fill_quad(
            renderer::Quad {
                bounds,
                border: Border {
                    radius: border_radius,
                    width: style.background_border_width,
                    color: style.background_border_color,
                    ..Default::default()
                },
                ..renderer::Quad::default()
            },
            style.background,
        );

        let toggle_bounds = {
            // Try to align toggle to the pixel grid
            let bounds = if renderer::CRISP {
                (bounds * scale_factor).round()
            } else {
                bounds
            };

            let padding = (style.padding_ratio * bounds.height).round();

            Rectangle {
                x: bounds.x + padding + (bounds.width - bounds.height) * mark,
                y: bounds.y + padding,
                width: bounds.height - (2.0 * padding),
                height: bounds.height - (2.0 * padding),
            } * (1.0 / scale_factor)
        };

        renderer.fill_quad(
            renderer::Quad {
                bounds: toggle_bounds,
                border: Border {
                    radius: border_radius,
                    width: style.foreground_border_width,
                    color: style.foreground_border_color,
                    ..Default::default()
                },
                ..renderer::Quad::default()
            },
            style.foreground,
        );
    }
}

impl<'a, Message, Theme, Renderer> From<Toggler<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: Catalog + 'a,
    Renderer: text::Renderer + 'a,
{
    fn from(
        toggler: Toggler<'a, Message, Theme, Renderer>,
    ) -> Element<'a, Message, Theme, Renderer> {
        Element::new(toggler)
    }
}

struct State<P: text::Paragraph> {
    label: widget::text::State<P>,
    eased: Eased<Marked<Style>>,
    turn: Turn,
}

impl<P: text::Paragraph> Default for State<P> {
    fn default() -> Self {
        Self {
            label: widget::text::State::default(),
            eased: Eased::default(),
            turn: Turn::default(),
        }
    }
}

impl transition::Look for Style {
    type Status = Status;

    fn between(from: &Self, to: &Self, amount: f32, fill: f32) -> Self {
        Self {
            background: from.background.lerp(to.background, fill),
            background_border_width: from.background_border_width
                + (to.background_border_width - from.background_border_width) * amount,
            background_border_color: from
                .background_border_color
                .lerp_premultiplied(to.background_border_color, amount),
            foreground: from.foreground.lerp(to.foreground, fill),
            foreground_border_width: from.foreground_border_width
                + (to.foreground_border_width - from.foreground_border_width) * amount,
            foreground_border_color: from
                .foreground_border_color
                .lerp_premultiplied(to.foreground_border_color, amount),
            text_color: Color::lerp_maybe(from.text_color, to.text_color, fill),
            ..*to
        }
    }
}

/// The possible status of a [`Toggler`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The [`Toggler`] can be interacted with.
    Active {
        /// Indicates whether the [`Toggler`] is toggled.
        is_toggled: bool,
    },
    /// The [`Toggler`] is being hovered.
    Hovered {
        /// Indicates whether the [`Toggler`] is toggled.
        is_toggled: bool,
    },
    /// The [`Toggler`] is disabled.
    Disabled {
        /// Indicates whether the [`Toggler`] is toggled.
        is_toggled: bool,
    },
}

impl Status {
    fn is_toggled(self) -> bool {
        match self {
            Self::Active { is_toggled }
            | Self::Hovered { is_toggled }
            | Self::Disabled { is_toggled } => is_toggled,
        }
    }
}

/// The appearance of a toggler.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    /// The background [`Color`] of the toggler.
    pub background: Background,
    /// The width of the background border of the toggler.
    pub background_border_width: f32,
    /// The [`Color`] of the background border of the toggler.
    pub background_border_color: Color,
    /// The foreground [`Color`] of the toggler.
    pub foreground: Background,
    /// The width of the foreground border of the toggler.
    pub foreground_border_width: f32,
    /// The [`Color`] of the foreground border of the toggler.
    pub foreground_border_color: Color,
    /// The text [`Color`] of the toggler.
    pub text_color: Option<Color>,
    /// The border radius of the toggler.
    ///
    /// If `None`, the toggler will be perfectly round.
    pub border_radius: Option<border::Radius>,
    /// The ratio of separation between the background and the toggle in relative height.
    pub padding_ratio: f32,
}

/// The theme catalog of a [`Toggler`].
pub trait Catalog: Sized {
    /// The item class of the [`Catalog`].
    type Class<'a>;

    /// The default class produced by the [`Catalog`].
    fn default<'a>() -> Self::Class<'a>;

    /// The [`Style`] of a class with the given status.
    fn style(&self, class: &Self::Class<'_>, status: Status) -> Style;
}

/// A styling function for a [`Toggler`].
///
/// This is just a boxed closure: `Fn(&Theme, Status) -> Style`.
pub type StyleFn<'a, Theme> = Box<dyn Fn(&Theme, Status) -> Style + 'a>;

impl Catalog for Theme {
    type Class<'a> = StyleFn<'a, Self>;

    fn default<'a>() -> Self::Class<'a> {
        Box::new(default)
    }

    fn style(&self, class: &Self::Class<'_>, status: Status) -> Style {
        class(self, status)
    }
}

/// The default style of a [`Toggler`].
pub fn default(theme: &Theme, status: Status) -> Style {
    let palette = theme.extended_palette();

    let background = match status {
        Status::Active { is_toggled } | Status::Hovered { is_toggled } => {
            if is_toggled {
                palette.primary.base.color
            } else {
                palette.background.strong.color
            }
        }
        Status::Disabled { is_toggled } => {
            if is_toggled {
                palette.background.strong.color
            } else {
                palette.background.weak.color
            }
        }
    };

    let foreground = match status {
        Status::Active { is_toggled } => {
            if is_toggled {
                palette.primary.base.text
            } else {
                palette.background.base.color
            }
        }
        Status::Hovered { is_toggled } => {
            if is_toggled {
                Color {
                    a: 0.5,
                    ..palette.primary.base.text
                }
            } else {
                palette.background.weak.color
            }
        }
        Status::Disabled { .. } => palette.background.weakest.color,
    };

    Style {
        background: background.into(),
        foreground: foreground.into(),
        foreground_border_width: 0.0,
        foreground_border_color: Color::TRANSPARENT,
        background_border_width: 0.0,
        background_border_color: Color::TRANSPARENT,
        text_color: None,
        border_radius: None,
        padding_ratio: 0.1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::core::Point;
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

    /// As an app with a toolkit and an event loop draws it.
    fn ease() {
        NOW.set(Some(Instant::now()));
        transition::set_clock(held);
        transition::set_default(transition::built_in);
        transition::enable(true);
    }

    use crate::core::widget::Id;

    #[derive(Default)]
    struct Texts(Vec<(String, Rectangle)>);

    impl widget::Operation for Texts {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn widget::Operation)) {
            operate(self);
        }

        fn text(&mut self, _id: Option<&Id>, bounds: Rectangle, text: &str) {
            self.0.push((text.to_owned(), bounds));
        }
    }

    fn texts(mut toggler: Toggler<'_, bool, Theme, ()>) -> Texts {
        let mut tree = Tree::new(&toggler as &dyn Widget<bool, Theme, ()>);
        let bounds = Rectangle::new(Point::new(5.0, 6.0), Size::new(200.0, 24.0));
        let node = layout::Node::new(bounds.size()).move_to(bounds.position());
        let mut texts = Texts::default();

        toggler.operate(&mut tree, Layout::new(&node), &(), &mut texts);

        texts
    }

    #[test]
    fn reports_its_label_so_it_can_be_found_by_text() {
        let bounds = Rectangle::new(Point::new(5.0, 6.0), Size::new(200.0, 24.0));

        assert_eq!(
            texts(Toggler::new(false).label("Wi-Fi")).0,
            vec![("Wi-Fi".to_owned(), bounds)]
        );
    }

    #[test]
    fn reports_nothing_without_a_label() {
        assert!(texts(Toggler::new(false)).0.is_empty());
    }

    type TestToggler = Toggler<'static, bool, Theme, ()>;

    /// One that is drawn as `is_on`, and how far in its mark is.
    fn mark(toggler: &mut TestToggler, tree: &Tree, is_on: bool) -> f32 {
        toggler.is_toggled = is_on;
        toggler.last_status = Some(Status::Active { is_toggled: is_on });
        toggler.look(tree, &Theme::Dark, Point::ORIGIN).mark
    }

    /// Its mark before it turns on, right after, 40 ms into it and a second later.
    fn turned_on(mut toggler: TestToggler, is_pressed: bool) -> [f32; 4] {
        ease();
        let mut tree = Tree::new(&toggler as &dyn Widget<bool, Theme, ()>);
        let off = mark(&mut toggler, &tree, false);
        advance(1000);

        if is_pressed {
            let bounds = Rectangle::with_size(Size::new(20.0, 20.0));
            let mut messages = Vec::new();

            toggler.update(
                &mut tree,
                &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Layout::new(&layout::Node::new(bounds.size())),
                mouse::Cursor::Available(Point::new(10.0, 10.0)),
                &(),
                &mut Shell::new(&mut messages),
                &bounds,
            );
            assert_eq!(messages, [true]);
        }

        let first = mark(&mut toggler, &tree, true);
        advance(40);
        let halfway = mark(&mut toggler, &tree, true);
        advance(1000);
        let _ = transition::take_frame_request();
        let settled = mark(&mut toggler, &tree, true);
        transition::enable(false);

        assert!(!transition::take_frame_request(), "it comes to rest");
        [off, first, halfway, settled]
    }

    fn assert_eases([off, first, halfway, settled]: [f32; 4]) {
        assert_eq!([off, first, settled], [0.0, 0.0, 1.0]);
        assert!(halfway > 0.0 && halfway < 1.0, "{halfway}");
    }

    #[test]
    fn its_knob_slides_across() {
        assert_eases(turned_on(
            Toggler::new(false).label("Wi-Fi").on_toggle(|on| on),
            false,
        ));
        assert_eases(turned_on(
            Toggler::new(false).on_toggle(|on| on).eased("milk"),
            false,
        ));
    }

    /// An item is deleted above one that is done: the box there is on from the first frame.
    #[test]
    fn without_a_name_it_eases_only_when_it_was_pressed() {
        assert_eq!(
            turned_on(Toggler::new(false).on_toggle(|on| on), false),
            [0.0, 1.0, 1.0, 1.0]
        );
        assert_eases(turned_on(Toggler::new(false).on_toggle(|on| on), true));
    }
}
