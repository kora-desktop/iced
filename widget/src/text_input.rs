//! Text inputs display fields that can be filled with text.
//!
//! # Example
//! ```no_run
//! # mod iced { pub mod widget { pub use iced_widget::*; } pub use iced_widget::Renderer; pub use iced_widget::core::*; }
//! # pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>;
//! #
//! use iced::widget::text_input;
//!
//! struct State {
//!    content: String,
//! }
//!
//! #[derive(Debug, Clone)]
//! enum Message {
//!     ContentChanged(String)
//! }
//!
//! fn view(state: &State) -> Element<'_, Message> {
//!     text_input("Type something here...", &state.content)
//!         .on_input(Message::ContentChanged)
//!         .into()
//! }
//!
//! fn update(state: &mut State, message: Message) {
//!     match message {
//!         Message::ContentChanged(content) => {
//!             state.content = content;
//!         }
//!     }
//! }
//! ```
mod editor;
mod value;

#[cfg(all(test, debug_assertions))]
mod tests;

pub mod cursor;

pub use cursor::Cursor;
pub use value::Value;

use editor::Editor;

use crate::core::alignment;
use crate::core::animation::Easing;
use crate::core::animation::transition::{self, Eased, Key, Motion, Subject, Transition};
use crate::core::clipboard;
use crate::core::input_method;
use crate::core::keyboard;
use crate::core::keyboard::key;
use crate::core::layout;
use crate::core::mouse::{self, click};
use crate::core::overlay;
use crate::core::renderer;
use crate::core::text::paragraph::{self, Paragraph as _};
use crate::core::text::{self, Text};
use crate::core::time::{Duration, Instant};
use crate::core::touch;
use crate::core::widget;
use crate::core::widget::operation::accessible::{Accessible, Role, Value as AccessibleValue};
use crate::core::widget::operation::{self, Operation};
use crate::core::widget::tree::{self, Tree};
use crate::core::window;
use crate::core::{
    Alignment, Background, Border, Color, Element, Event, InputMethod, Layout, Length, Outline,
    Padding, Pixels, Point, Rectangle, Shell, Size, Theme, Vector, Widget,
};
use crate::text_editor::touch_selection;

/// A field that can be filled with text.
///
/// # Example
/// ```no_run
/// # mod iced { pub mod widget { pub use iced_widget::*; } pub use iced_widget::Renderer; pub use iced_widget::core::*; }
/// # pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>;
/// #
/// use iced::widget::text_input;
///
/// struct State {
///    content: String,
/// }
///
/// #[derive(Debug, Clone)]
/// enum Message {
///     ContentChanged(String)
/// }
///
/// fn view(state: &State) -> Element<'_, Message> {
///     text_input("Type something here...", &state.content)
///         .on_input(Message::ContentChanged)
///         .into()
/// }
///
/// fn update(state: &mut State, message: Message) {
///     match message {
///         Message::ContentChanged(content) => {
///             state.content = content;
///         }
///     }
/// }
/// ```
pub struct TextInput<'a, Message, Theme = crate::Theme, Renderer = crate::Renderer>
where
    Theme: Catalog,
    Renderer: text::Renderer,
{
    id: Option<widget::Id>,
    pub(crate) placeholder: String,
    value: Value,
    is_secure: bool,
    purpose: input_method::Purpose,
    font: Option<Renderer::Font>,
    width: Length,
    padding: Padding,
    size: Option<Pixels>,
    letter_spacing: Option<Pixels>,
    line_height: text::LineHeight,
    alignment: alignment::Horizontal,
    on_input: Option<Box<dyn Fn(String) -> Message + 'a>>,
    on_paste: Option<Box<dyn Fn(String) -> Message + 'a>>,
    on_submit: Option<Message>,
    on_press: Option<Message>,
    on_focus: Option<Message>,
    on_unfocus: Option<Message>,
    on_escape: Option<Message>,
    navigate_on_boundary: bool,
    icon: Option<Icon<Renderer::Font>>,
    class: Theme::Class<'a>,
    last_status: Option<Status>,
    motion: Motion,
    key: Option<Key>,
    caret: Option<Color>,
}

/// The default [`Padding`] of a [`TextInput`].
pub const DEFAULT_PADDING: Padding = Padding::new(5.0);

impl<'a, Message, Theme, Renderer> TextInput<'a, Message, Theme, Renderer>
where
    Message: Clone,
    Theme: Catalog,
    Renderer: text::Renderer,
{
    /// Creates a new [`TextInput`] with the given placeholder and
    /// its current value.
    pub fn new(placeholder: &str, value: &str) -> Self {
        TextInput {
            id: None,
            placeholder: String::from(placeholder),
            value: Value::new(value),
            is_secure: false,
            purpose: input_method::Purpose::Normal,
            font: None,
            width: Length::Fill,
            padding: DEFAULT_PADDING,
            size: None,
            letter_spacing: None,
            line_height: text::LineHeight::default(),
            alignment: alignment::Horizontal::Left,
            on_input: None,
            on_paste: None,
            on_submit: None,
            on_press: None,
            on_focus: None,
            on_unfocus: None,
            on_escape: None,
            navigate_on_boundary: false,
            icon: None,
            class: Theme::default(),
            last_status: None,
            motion: Motion::default(),
            key: None,
            caret: None,
        }
    }

    /// Sets the [`widget::Id`] of the [`TextInput`].
    pub fn id(mut self, id: impl Into<widget::Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Converts the [`TextInput`] into a secure password input.
    pub fn secure(mut self, is_secure: bool) -> Self {
        self.is_secure = is_secure;
        self
    }

    /// Tells the input method what the [`TextInput`] takes, such as an email address or a
    /// number, so an on-screen keyboard can show the keys for it. A secure input is always
    /// [`Purpose::Secure`](input_method::Purpose::Secure).
    pub fn purpose(mut self, purpose: input_method::Purpose) -> Self {
        self.purpose = purpose;
        self
    }

    /// Sets the message that should be produced when some text is typed into
    /// the [`TextInput`].
    ///
    /// If this method is not called, the [`TextInput`] will be disabled.
    pub fn on_input(mut self, on_input: impl Fn(String) -> Message + 'a) -> Self {
        self.on_input = Some(Box::new(on_input));
        self
    }

    /// Sets the message that should be produced when some text is typed into
    /// the [`TextInput`], if `Some`.
    ///
    /// If `None`, the [`TextInput`] will be disabled.
    pub fn on_input_maybe(mut self, on_input: Option<impl Fn(String) -> Message + 'a>) -> Self {
        self.on_input = on_input.map(|f| Box::new(f) as _);
        self
    }

    /// Sets the message that should be produced when the [`TextInput`] is
    /// focused and the enter key is pressed.
    pub fn on_submit(mut self, message: Message) -> Self {
        self.on_submit = Some(message);
        self
    }

    /// Sets the message that should be produced when the [`TextInput`] is
    /// focused and the enter key is pressed, if `Some`.
    pub fn on_submit_maybe(mut self, on_submit: Option<Message>) -> Self {
        self.on_submit = on_submit;
        self
    }

    /// Sets the message produced when a focused [`TextInput`] is activated
    /// without a pointer — a gamepad Confirm press routed through the
    /// [`press_focused`] operation.
    ///
    /// A device with no keyboard needs this: focusing the field is not enough,
    /// something has to open an on-screen keyboard for it.
    ///
    /// [`press_focused`]: operation::focusable::press_focused
    #[must_use]
    pub fn on_press(mut self, message: Message) -> Self {
        self.on_press = Some(message);
        self
    }

    /// Maybe sets the message produced when a focused [`TextInput`] is
    /// activated. See [`Self::on_press`].
    #[must_use]
    pub fn on_press_maybe(mut self, on_press: Option<Message>) -> Self {
        self.on_press = on_press;
        self
    }

    /// Lets unmodified Left/Right arrows reach spatial navigation when the
    /// caret is already at the corresponding text boundary. Disabled by default.
    #[must_use]
    pub fn navigate_on_boundary(mut self, enabled: bool) -> Self {
        self.navigate_on_boundary = enabled;
        self
    }

    /// Sets the message that should be produced when some text is pasted into
    /// the [`TextInput`].
    pub fn on_paste(mut self, on_paste: impl Fn(String) -> Message + 'a) -> Self {
        self.on_paste = Some(Box::new(on_paste));
        self
    }

    /// Sets the message that should be produced when some text is pasted into
    /// the [`TextInput`], if `Some`.
    pub fn on_paste_maybe(mut self, on_paste: Option<impl Fn(String) -> Message + 'a>) -> Self {
        self.on_paste = on_paste.map(|f| Box::new(f) as _);
        self
    }

    /// Sets the message that should be produced when the [`TextInput`] loses focus.
    pub fn on_unfocus(mut self, message: Message) -> Self {
        self.on_unfocus = Some(message);
        self
    }

    /// Sets the message that should be produced when the [`TextInput`] loses focus, if `Some`.
    pub fn on_unfocus_maybe(mut self, on_unfocus: Option<Message>) -> Self {
        self.on_unfocus = on_unfocus;
        self
    }

    /// Sets the message that should be produced when the [`TextInput`] gains focus.
    pub fn on_focus(mut self, message: Message) -> Self {
        self.on_focus = Some(message);
        self
    }

    /// Sets the message that should be produced when the [`TextInput`] gains focus, if `Some`.
    pub fn on_focus_maybe(mut self, on_focus: Option<Message>) -> Self {
        self.on_focus = on_focus;
        self
    }

    /// Sets the message that should be produced when Escape is pressed while the [`TextInput`] is focused.
    pub fn on_escape(mut self, message: Message) -> Self {
        self.on_escape = Some(message);
        self
    }

    /// Sets the message that should be produced when Escape is pressed while focused, if `Some`.
    pub fn on_escape_maybe(mut self, on_escape: Option<Message>) -> Self {
        self.on_escape = on_escape;
        self
    }

    /// Sets the [`Font`] of the [`TextInput`].
    ///
    /// [`Font`]: text::Renderer::Font
    pub fn font(mut self, font: Renderer::Font) -> Self {
        self.font = Some(font);
        self
    }

    /// Sets the [`Icon`] of the [`TextInput`].
    pub fn icon(mut self, icon: Icon<Renderer::Font>) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Sets the width of the [`TextInput`].
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// Sets the [`Padding`] of the [`TextInput`].
    pub fn padding<P: Into<Padding>>(mut self, padding: P) -> Self {
        self.padding = padding.into();
        self
    }

    /// Sets the text size of the [`TextInput`].
    pub fn size(mut self, size: impl Into<Pixels>) -> Self {
        self.size = Some(size.into());
        self
    }

    /// Sets the letter spacing of the [`TextInput`].
    pub fn letter_spacing(mut self, letter_spacing: impl Into<Pixels>) -> Self {
        self.letter_spacing = Some(letter_spacing.into());
        self
    }

    /// Sets the [`text::LineHeight`] of the [`TextInput`].
    pub fn line_height(mut self, line_height: impl Into<text::LineHeight>) -> Self {
        self.line_height = line_height.into();
        self
    }

    /// Sets the [`Color`] of the caret, which is the value's colour unless set.
    pub fn caret_color(mut self, color: impl Into<Color>) -> Self {
        self.caret = Some(color.into());
        self
    }

    /// Sets the horizontal alignment of the [`TextInput`].
    pub fn align_x(mut self, alignment: impl Into<alignment::Horizontal>) -> Self {
        self.alignment = alignment.into();
        self
    }

    /// Sets how the [`TextInput`] goes from one look to the next when its own status changes:
    /// hovered, focused or disabled.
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
    /// `key` says what the [`TextInput`] stands for, like the id of a row: with another key it
    /// shows its look at once. An index will not do, see [`Key`](transition::Key).
    #[must_use]
    pub fn eased(mut self, key: impl std::hash::Hash) -> Self {
        self.key = Some(Key::new(key));
        self
    }

    /// Sets the style of the [`TextInput`].
    #[must_use]
    pub fn style(mut self, style: impl Fn(&Theme, Status) -> Style + 'a) -> Self
    where
        Theme::Class<'a>: From<StyleFn<'a, Theme>>,
    {
        self.class = (Box::new(style) as StyleFn<'a, Theme>).into();
        self
    }

    /// Sets the style class of the [`TextInput`].
    #[must_use]
    pub fn class(mut self, class: impl Into<Theme::Class<'a>>) -> Self {
        self.class = class.into();
        self
    }

    /// Eases between the looks of the [`TextInput`] (active, hovered, focused) over the given
    /// duration instead of the default one.
    ///
    /// Uses [`Easing::EaseOutExpo`] by default.
    pub fn border_transition(self, duration: Duration) -> Self {
        self.border_transition_with_easing(duration, Easing::EaseOutExpo)
    }

    /// Eases between the looks of the [`TextInput`] over the given duration and [`Easing`].
    pub fn border_transition_with_easing(mut self, duration: Duration, easing: Easing) -> Self {
        self.motion = Motion::Custom(Transition::new(duration, easing));
        self
    }

    /// Lays out the [`TextInput`], overriding its [`Value`] if provided.
    ///
    /// [`Renderer`]: text::Renderer
    pub fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
        value: Option<&Value>,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State<Renderer::Paragraph>>();
        let value = value.unwrap_or(&self.value);

        let font = self.font.unwrap_or_else(|| renderer.default_font());
        let text_size = self.size.unwrap_or_else(|| renderer.default_size());
        let padding = self.padding.fit(Size::ZERO, limits.max());
        let height = self.line_height.to_absolute(text_size);

        let limits = limits.width(self.width).shrink(padding);
        let text_bounds = limits.resolve(self.width, height, Size::ZERO);

        let placeholder_text = Text {
            font,
            line_height: self.line_height,
            content: self.placeholder.as_str(),
            bounds: Size::new(f32::INFINITY, text_bounds.height),
            size: text_size,
            align_x: text::Alignment::Default,
            align_y: alignment::Vertical::Center,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::None,
            ellipsis: text::Ellipsis::None,
            hint_factor: renderer.scale_factor(),
            letter_spacing: self.letter_spacing.map(|p| p.0),
        };

        let _ = state.placeholder.update(placeholder_text);

        let secure_value = self.is_secure.then(|| value.secure());
        let value = secure_value.as_ref().unwrap_or(value);

        let _ = state.value.update(Text {
            content: &value.to_string(),
            ..placeholder_text
        });

        if let Some(icon) = &self.icon {
            let mut content = [0; 4];

            let icon_text = Text {
                line_height: self.line_height,
                content: icon.code_point.encode_utf8(&mut content) as &_,
                font: icon.font,
                size: icon.size.unwrap_or_else(|| renderer.default_size()),
                bounds: Size::new(f32::INFINITY, text_bounds.height),
                align_x: text::Alignment::Center,
                align_y: alignment::Vertical::Center,
                shaping: text::Shaping::Advanced,
                wrapping: text::Wrapping::None,
                ellipsis: text::Ellipsis::None,
                hint_factor: renderer.scale_factor(),
                letter_spacing: None,
            };

            let _ = state.icon.update(icon_text);

            let icon_width = state.icon.min_width();

            let (text_position, icon_position) = match icon.side {
                Side::Left => (
                    Point::new(padding.left + icon_width + icon.spacing, padding.top),
                    Point::new(padding.left, padding.top),
                ),
                Side::Right => (
                    Point::new(padding.left, padding.top),
                    Point::new(padding.left + text_bounds.width - icon_width, padding.top),
                ),
            };

            let text_node =
                layout::Node::new(text_bounds - Size::new(icon_width + icon.spacing, 0.0))
                    .move_to(text_position);

            let icon_node =
                layout::Node::new(Size::new(icon_width, text_bounds.height)).move_to(icon_position);

            layout::Node::with_children(text_bounds.expand(padding), vec![text_node, icon_node])
        } else {
            let text =
                layout::Node::new(text_bounds).move_to(Point::new(padding.left, padding.top));

            layout::Node::with_children(text_bounds.expand(padding), vec![text])
        }
    }

    /// The area of the cursor of the input method, with the text in `text_bounds`.
    fn cursor_area(
        &self,
        state: &State<Renderer::Paragraph>,
        value: &Value,
        text_bounds: Rectangle,
    ) -> Rectangle {
        let caret_index = match state.cursor.state(value) {
            cursor::State::Index(position) => position,
            cursor::State::Selection { start, end } => start.min(end),
        };

        let text = state.value.raw();
        let (cursor_x, scroll_offset) =
            measure_cursor_and_scroll_offset(text, text_bounds, caret_index);
        let scroll_offset = dragged(text_bounds, value, state).unwrap_or(scroll_offset);

        let alignment_offset =
            alignment_offset(text_bounds.width, text.min_width(), self.alignment);

        Rectangle::new(
            Point::new(
                (text_bounds.x + cursor_x).floor() - scroll_offset + alignment_offset,
                text_bounds.y,
            ),
            Size::new(1.0, text_bounds.height),
        )
    }

    fn input_method<'b>(
        &self,
        state: &'b State<Renderer::Paragraph>,
        layout: Layout<'_>,
        value: &Value,
    ) -> InputMethod<&'b str> {
        let Some(Focus {
            is_window_focused: true,
            ..
        }) = &state.is_focused
        else {
            return InputMethod::Disabled;
        };

        let secure_value = self.is_secure.then(|| value.secure());
        let value = secure_value.as_ref().unwrap_or(value);

        let text_bounds = layout.children().next().unwrap().bounds();

        let alignment_offset = alignment_offset(
            text_bounds.width,
            state.value.raw().min_width(),
            self.alignment,
        );

        InputMethod::Enabled {
            cursor: self.cursor_area(state, value, text_bounds),
            purpose: if self.is_secure {
                input_method::Purpose::Secure
            } else {
                self.purpose
            },
            preedit: state.preedit.as_ref().map(input_method::Preedit::as_ref),
            surrounding: (!self.is_secure || touch_selection::SYSTEM).then(|| {
                input_method::Surrounding {
                    layout: touch_selection::SYSTEM
                        .then(|| text_layout(state, value, text_bounds, alignment_offset)),
                    ..surrounding(value, &state.cursor)
                }
            }),
        }
    }

    /// Draws the [`TextInput`] with the given [`Renderer`], overriding its
    /// [`Value`] if provided.
    ///
    /// [`Renderer`]: text::Renderer
    pub fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        value: Option<&Value>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State<Renderer::Paragraph>>();
        let value = value.unwrap_or(&self.value);
        let is_disabled = self.on_input.is_none();

        let secure_value = self.is_secure.then(|| value.secure());
        let value = secure_value.as_ref().unwrap_or(value);

        let bounds = layout.bounds();

        let mut children_layout = layout.children();
        let text_bounds = children_layout.next().unwrap().bounds();

        let status = self.last_status.unwrap_or(Status::Disabled);
        let style = state.eased.look(
            status,
            |status| theme.style(&self.class, status),
            Subject::at(bounds.position()).keyed(self.key),
            self.motion,
        );

        if let Some(outline) = style.outline {
            renderer.draw_outline(bounds, outline);
        }

        renderer.fill_quad(
            renderer::Quad {
                bounds,
                border: style.border,
                ..renderer::Quad::default()
            },
            style.background,
        );

        if self.icon.is_some() {
            let icon_layout = children_layout.next().unwrap();

            let icon = state.icon.raw();

            renderer.fill_paragraph(
                icon,
                icon_layout.bounds().anchor(
                    icon.min_bounds(),
                    Alignment::Center,
                    Alignment::Center,
                ),
                style.icon,
                *viewport,
            );
        }

        if state.is_focused.is_some() {
            renderer.place_input(
                input_method::Place {
                    cursor: self.cursor_area(state, value, text_bounds),
                    text: text_bounds,
                    visible: text_bounds,
                    field: layout.bounds(),
                    touch: touch_selection::touch_area(layout.bounds()),
                    tint: touch_selection::tint(self.caret, style.selection),
                }
                .clip(*viewport),
            );
        }

        let text = value.to_string();

        let (cursor, offset, is_selecting) = if let Some(focus) = state
            .is_focused
            .as_ref()
            .filter(|focus| focus.is_window_focused)
        {
            match state.cursor.state(value) {
                cursor::State::Index(position) => {
                    let (text_value_width, offset) =
                        measure_cursor_and_scroll_offset(state.value.raw(), text_bounds, position);

                    let is_cursor_visible = !is_disabled
                        && ((focus.now - focus.updated_at).as_millis()
                            / CURSOR_BLINK_INTERVAL_MILLIS)
                            .is_multiple_of(2);

                    let cursor = if is_cursor_visible {
                        Some((
                            renderer::Quad {
                                bounds: Rectangle {
                                    x: text_bounds.x + text_value_width,
                                    y: text_bounds.y,
                                    width: if renderer::CRISP {
                                        (1.0 / renderer.scale_factor().unwrap_or(1.0)).max(1.0)
                                    } else {
                                        1.0
                                    },
                                    height: text_bounds.height,
                                },
                                ..renderer::Quad::default()
                            },
                            self.caret.unwrap_or(style.value),
                        ))
                    } else {
                        None
                    };

                    (cursor, offset, false)
                }
                cursor::State::Selection { start, end } => {
                    let left = start.min(end);
                    let right = end.max(start);

                    let (left_position, left_offset) =
                        measure_cursor_and_scroll_offset(state.value.raw(), text_bounds, left);

                    let (right_position, right_offset) =
                        measure_cursor_and_scroll_offset(state.value.raw(), text_bounds, right);

                    let width = right_position - left_position;

                    (
                        Some((
                            renderer::Quad {
                                bounds: Rectangle {
                                    x: text_bounds.x + left_position,
                                    y: text_bounds.y,
                                    width,
                                    height: text_bounds.height,
                                },
                                ..renderer::Quad::default()
                            },
                            style.selection,
                        )),
                        if end == right {
                            right_offset
                        } else {
                            left_offset
                        },
                        true,
                    )
                }
            }
        } else {
            (None, 0.0, false)
        };

        let cursor = cursor.filter(|_| !touch_selection::platform_draws());

        let offset = dragged(text_bounds, value, state).unwrap_or(offset);

        let draw = |renderer: &mut Renderer, viewport| {
            let paragraph = if text.is_empty()
                && state
                    .preedit
                    .as_ref()
                    .map(|preedit| preedit.content.is_empty())
                    .unwrap_or(true)
            {
                state.placeholder.raw()
            } else {
                state.value.raw()
            };

            let alignment_offset =
                alignment_offset(text_bounds.width, paragraph.min_width(), self.alignment);

            if let Some((cursor, color)) = cursor {
                renderer.with_translation(
                    Vector::new(alignment_offset - offset, 0.0),
                    |renderer| {
                        renderer.fill_quad(cursor, color);
                    },
                );
            } else {
                // Drawing an empty quad helps some renderers to track the damage of the blinking cursor
                renderer.fill_quad(renderer::Quad::default(), Color::TRANSPARENT);
            }

            renderer.fill_paragraph(
                paragraph,
                text_bounds.anchor(paragraph.min_bounds(), Alignment::Start, Alignment::Center)
                    + Vector::new(alignment_offset - offset, 0.0),
                if text.is_empty() {
                    style.placeholder
                } else {
                    style.value
                },
                viewport,
            );
        };

        if is_selecting {
            renderer.with_layer(text_bounds, |renderer| draw(renderer, *viewport));
        } else {
            draw(renderer, text_bounds);
        }
    }
}

impl<Message, Theme, Renderer> TextInput<'_, Message, Theme, Renderer>
where
    Message: Clone,
    Theme: Catalog,
    Renderer: text::Renderer,
{
    /// The value as drawn: dots when secure.
    fn shown_value(&self) -> Value {
        if self.is_secure {
            self.value.secure()
        } else {
            self.value.clone()
        }
    }

    /// The text whose bytes the input method counts: as drawn where the platform selects it.
    fn told_value(&self) -> Value {
        if touch_selection::platform_draws() {
            self.shown_value()
        } else {
            self.value.clone()
        }
    }

    /// Drives the touch gestures of `touch_selection` with a finger's `event`.
    fn update_touch(
        &mut self,
        tree: &mut Tree,
        event: &touch::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        shell: &mut Shell<'_, Message>,
    ) {
        if self.on_input.is_none() {
            return;
        }

        let text_bounds = layout.children().next().unwrap().bounds();
        let shown = self.shown_value();
        let state = state::<Renderer>(tree);
        let origin = touch_origin(text_bounds, &shown, state, self.alignment);

        let outcome = match *event {
            touch::Event::FingerPressed { id, position } => {
                match touch_selection::Touch::aim(position, cursor, layout.bounds()) {
                    touch_selection::Aim::Field(at) => {
                        let now = Instant::now();
                        state.touch.anchor(position, at);
                        shell.request_redraw_at(state.touch.press(id, at - origin, now));
                    }
                    touch_selection::Aim::Near(at, distance) => {
                        let now = Instant::now();
                        let reach = shell.reach(distance);
                        let is_focused = state.is_focused.is_some();
                        state.touch.anchor(position, at);
                        shell.request_redraw_at(state.touch.press_near(
                            id,
                            at - origin,
                            now,
                            reach,
                            is_focused,
                        ));
                    }
                    touch_selection::Aim::Outside(at) if state.is_focused.is_some() => {
                        state.touch.anchor(position, at);
                        state.touch.press_outside(id, at - origin);
                    }
                    touch_selection::Aim::Outside(_) | touch_selection::Aim::Cover => {}
                }
                touch_selection::Outcome::None
            }
            touch::Event::FingerMoved { id, position } => {
                // A finger held past the long press selects even if no redraw came.
                let held = state.touch.held(Instant::now(), state.is_focused.is_some());
                self.apply_touch(tree, held, shell);
                let state = self::state::<Renderer>(tree);
                let at = state.touch.follow(position);
                let scroll = offset(text_bounds, &shown, state);
                let furthest = furthest(text_bounds, state);

                let outcome = state.touch.moved(id, at - origin, |by| {
                    // Less than a pixel is rounding, not text out of view.
                    furthest > 0.0
                        && by.x.abs() > by.y.abs()
                        && ((by.x < 0.0 && scroll >= 1.0)
                            || (by.x > 0.0 && furthest - scroll >= 1.0))
                });

                if let touch_selection::Outcome::Scroll(by) = outcome {
                    let to = (scroll + by.x).clamp(0.0, furthest);

                    state.touch.scrolled(Vector::new(to - scroll, 0.0));
                    state.dragged = Some(Dragged {
                        offset: to,
                        cursor: state.cursor,
                        is_focused: state.is_focused(),
                    });
                    shell.capture_event();
                    shell.request_redraw();
                }

                outcome
            }
            touch::Event::FingerLifted { id, position } => {
                let held = state.touch.held(Instant::now(), state.is_focused.is_some());
                self.apply_touch(tree, held, shell);
                let state = self::state::<Renderer>(tree);
                let at = state.touch.follow(position);
                let systems =
                    state.is_focused.is_some() && touch_selection::takes_tap(layout.bounds(), at);
                let touch = &mut state.touch;
                let now = Instant::now();
                let outcome = touch.lifted(id, now);
                // Lifting after a long press opens the menu, which no other event draws.
                if touch.has_menu() {
                    shell.request_redraw();
                }
                // The caret's handle fades out when no finger touches it.
                if let Some(at) = touch.wake(now) {
                    shell.request_redraw_at(at);
                }
                match outcome {
                    touch_selection::Outcome::Click(_) if systems => touch_selection::Outcome::None,
                    outcome => outcome,
                }
            }
            touch::Event::FingerLost { id, .. } => {
                state.touch.lost(id);
                touch_selection::Outcome::None
            }
        };

        self.apply_touch(tree, outcome, shell);
    }

    /// Applies what the touch gestures ask for.
    fn apply_touch(
        &mut self,
        tree: &mut Tree,
        outcome: touch_selection::Outcome,
        shell: &mut Shell<'_, Message>,
    ) {
        use touch_selection::Outcome;

        let shown = self.shown_value();
        let state = state::<Renderer>(tree);
        // The text's own space is the paragraph's.
        let index = |state: &State<Renderer::Paragraph>, at: Point| index_at(state, &shown, at.x);

        match outcome {
            Outcome::None | Outcome::Scroll(_) => return,
            Outcome::Hold => {
                shell.capture_event();
                return;
            }
            Outcome::Unfocus => {
                state.is_focused = None;
                state.touch.hide();
                shell.request_redraw();
                return;
            }
            Outcome::Click(at) => {
                let position = index(state, at);
                touch_focus(state);
                state.cursor.move_to(position);
            }
            Outcome::SelectWord(at) => {
                let position = index(state, at);
                touch_focus(state);
                state.touch_word = if self.is_secure {
                    (0, self.value.len())
                } else {
                    (
                        self.value.previous_start_of_word(position),
                        self.value.next_end_of_word(position),
                    )
                };
                state
                    .cursor
                    .select_range(state.touch_word.0, state.touch_word.1);
            }
            // Only a long press drags here; the handles drag in the overlay.
            Outcome::Drag(at) => {
                let position = index(state, at);
                let (start, end) = state.touch_word;
                if self.is_secure {
                    state.cursor.select_all(&self.value);
                } else if position < start {
                    state
                        .cursor
                        .select_range(end, self.value.previous_start_of_word(position));
                } else {
                    state
                        .cursor
                        .select_range(start, self.value.next_end_of_word(position).max(end));
                }
            }
        }

        shell.capture_event();
        shell.request_redraw();
    }
}

/// Focuses `state` for a finger, keeping the focus it has.
fn touch_focus<P: text::Paragraph>(state: &mut State<P>) {
    let now = Instant::now();

    match &mut state.is_focused {
        Some(focus) => focus.updated_at = now,
        None => {
            state.is_focused = Some(Focus {
                updated_at: now,
                now,
                is_window_focused: true,
            });
        }
    }
}

/// Where the text's own space, as `touch_selection` takes it, starts on the
/// screen: the text's start, moved by its alignment and its scroll.
fn touch_origin<P: text::Paragraph>(
    text_bounds: Rectangle,
    shown: &Value,
    state: &State<P>,
    alignment: alignment::Horizontal,
) -> Vector {
    let shift = alignment_offset(text_bounds.width, state.value.raw().min_width(), alignment)
        - offset(text_bounds, shown, state);

    Vector::new(text_bounds.x + shift, text_bounds.y)
}

/// The grapheme index nearest `x`, in the text's own space.
fn index_at<P: text::Paragraph>(state: &State<P>, shown: &Value, x: f32) -> usize {
    let paragraph = state.value.raw();
    let text = shown.to_string();
    let hit = paragraph
        .hit_test(Point::new(x.max(0.0), paragraph.min_height() / 2.0))
        .map(text::Hit::cursor);

    match hit {
        Some(byte) => unicode_segmentation::UnicodeSegmentation::graphemes(
            &text[..byte.min(text.len())],
            true,
        )
        .count(),
        None if x <= 0.0 => 0,
        None => shown.len(),
    }
}

/// The caret or the selection of `state`, in the text's own space.
fn touch_selection_of<P: text::Paragraph>(
    state: &State<P>,
    shown: &Value,
    line_height: f32,
) -> text::editor::Selection {
    let x = |index: usize| {
        state
            .value
            .raw()
            .grapheme_position(0, index)
            .map_or(0.0, |point| point.x)
    };

    match state.cursor.state(shown) {
        cursor::State::Index(index) => text::editor::Selection::Caret(Point::new(x(index), 0.0)),
        cursor::State::Selection { start, end } => {
            let (low, high) = (x(start.min(end)), x(start.max(end)));
            text::editor::Selection::Range(vec![Rectangle::new(
                Point::new(low, 0.0),
                Size::new(high - low, line_height),
            )])
        }
    }
}

/// A text input, as the touch selection overlay serves it.
struct TouchTarget<'a, P: text::Paragraph, Message> {
    state: &'a mut State<P>,
    value: &'a mut Value,
    shown: Value,
    is_secure: bool,
    line_height: f32,
    on_input: &'a dyn Fn(String) -> Message,
}

impl<P: text::Paragraph, Message> touch_selection::Target<Message> for TouchTarget<'_, P, Message> {
    fn touch(&self) -> &touch_selection::Touch {
        &self.state.touch
    }

    fn touch_mut(&mut self) -> &mut touch_selection::Touch {
        &mut self.state.touch
    }

    fn selection(&self) -> text::editor::Selection {
        touch_selection_of(self.state, &self.shown, self.line_height)
    }

    fn is_secret(&self) -> bool {
        self.is_secure
    }

    fn request(&mut self, request: touch_selection::Request, shell: &mut Shell<'_, Message>) {
        use touch_selection::Request;

        let index = |state: &State<P>, at: Point| index_at(state, &self.shown, at.x);

        match request {
            Request::Click(at) => {
                let position = index(self.state, at);
                self.state.cursor.move_to(position);
            }
            Request::Drag(at) => {
                let position = index(self.state, at);
                let anchor = self.state.cursor.start(self.value);
                self.state.cursor.select_range(anchor, position);
            }
            Request::SelectAll => self.state.cursor.select_all(self.value),
            Request::Copy | Request::Cut => {
                let Some((start, end)) = self.state.cursor.selection(self.value) else {
                    return;
                };
                if !self.is_secure {
                    shell.write_clipboard(clipboard::Content::Text(
                        self.value.select(start, end).to_string(),
                    ));
                }
                if request == Request::Copy || self.is_secure {
                    return;
                }

                let state = &mut *self.state;
                commit_pending_impl(
                    &mut state.pending_entry,
                    &mut state.pending_edit_kind,
                    &mut state.undo_stack,
                );
                state.undo_stack.push(HistoryEntry {
                    value: self.value.clone(),
                    cursor: state.cursor,
                });
                state.redo_stack.clear();

                let mut editor = Editor::new(self.value, &mut state.cursor);
                editor.delete();
                shell.publish((self.on_input)(editor.contents()));
            }
            Request::Paste => {
                self.state.is_pasting = Some(Paste::Reading);
                self.state.touch_paste = true;
                shell.read_clipboard(clipboard::Kind::Text);
            }
        }

        shell.request_redraw();
    }
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for TextInput<'_, Message, Theme, Renderer>
where
    Message: Clone,
    Theme: Catalog,
    Renderer: text::Renderer,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State<Renderer::Paragraph>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::<Renderer::Paragraph>::new())
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State<Renderer::Paragraph>>();

        // Stop pasting if input becomes disabled
        if self.on_input.is_none() {
            state.is_pasting = None;
        }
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
        self.layout(tree, renderer, limits, None)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let on_input = self.on_input.as_deref()?;
        let state = tree.state.downcast_mut::<State<Renderer::Paragraph>>();
        if state.is_focused.is_none() || !state.touch.has_handles() {
            return None;
        }

        let text_bounds = layout.children().next()?.bounds();
        let shown = if self.is_secure {
            self.value.secure()
        } else {
            self.value.clone()
        };
        let origin = touch_origin(text_bounds, &shown, state, self.alignment);
        let clip = (text_bounds + translation).intersection(&(*viewport + translation))?;
        let class = &self.class;
        let font = self.font.unwrap_or_else(|| renderer.default_font());

        Some(overlay::Element::new(Box::new(touch_selection::Overlay {
            target: Box::new(TouchTarget {
                state,
                value: &mut self.value,
                shown,
                is_secure: self.is_secure,
                line_height: text_bounds.height,
                on_input,
            }),
            colors: Box::new(move |theme: &Theme| {
                let style = theme.style(class, Status::Focused { is_hovered: false });
                (style.selection, style.value)
            }),
            origin: origin + translation,
            clip,
            line_height: text_bounds.height,
            font,
        })))
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_mut::<State<Renderer::Paragraph>>();

        // What an input method is composing is drawn at the cursor but not
        // in the value yet; a screen reader reads both.
        let value = if !self.is_secure {
            let mut value = self.value.clone();

            if let Some(preedit) = state.preedit.as_ref().filter(|p| !p.content.is_empty()) {
                let at = match state.cursor.state(&value) {
                    cursor::State::Index(index) => index,
                    cursor::State::Selection { start, end } => start.min(end),
                };
                value.insert_many(at, Value::new(&preedit.content));
            }

            Some(value.to_string())
        } else {
            None
        };

        operation.accessible(
            self.id.as_ref(),
            layout.bounds(),
            &Accessible {
                role: Role::TextInput,
                label: Some(&self.placeholder),
                value: value.as_deref().map(AccessibleValue::Text),
                disabled: self.on_input.is_none(),
                ..Accessible::default()
            },
        );

        operation.text_input(self.id.as_ref(), layout.bounds(), state);
        operation.focusable(self.id.as_ref(), layout.bounds(), state);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        // Track focus state before processing event to detect unfocus
        let was_focused = state::<Renderer>(tree).is_focused();

        if !self.is_secure && ends_selection(event) {
            let state = state::<Renderer>(tree);
            let selected = state
                .is_focused
                .as_ref()
                .and(state.cursor.selection(&self.value))
                .map(|(start, end)| self.value.select(start, end).to_string());

            if let Some(text) = publish_primary(&mut state.primary, selected) {
                shell.write_primary(text);
            }
        }

        if state::<Renderer>(tree).dragged.is_some() {
            let shown = self.shown_value();
            let text_bounds = layout.children().next().unwrap().bounds();
            let state = state::<Renderer>(tree);

            if dragged(text_bounds, &shown, state).is_none() {
                state.dragged = None;
            }
        }

        // Typing hides the selection handles and the menu.
        if matches!(
            event,
            Event::Keyboard(keyboard::Event::KeyPressed { .. })
                | Event::InputMethod(
                    input_method::Event::Commit(_) | input_method::Event::DeleteSurrounding { .. }
                )
        ) {
            state::<Renderer>(tree).touch.hide();
        }

        let update_cache = |state, value| {
            replace_paragraph(
                renderer,
                state,
                layout,
                value,
                self.font,
                self.size,
                self.letter_spacing,
                self.line_height,
            );
        };

        match &event {
            // Fingers select as on phones; see `touch_selection`.
            Event::Touch(event) => {
                self.update_touch(tree, event, layout, cursor, shell);
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let state = state::<Renderer>(tree);
                let cursor_before = state.cursor;

                let click_position = cursor.position_over(layout.bounds());

                state.is_focused = if click_position.is_some() {
                    let now = Instant::now();

                    Some(Focus {
                        updated_at: now,
                        now,
                        is_window_focused: true,
                    })
                } else {
                    None
                };

                if let Some(cursor_position) = click_position {
                    let text_layout = layout.children().next().unwrap();

                    let target = {
                        let text_bounds = text_layout.bounds();

                        let alignment_offset = alignment_offset(
                            text_bounds.width,
                            state.value.raw().min_width(),
                            self.alignment,
                        );

                        cursor_position.x - text_bounds.x - alignment_offset
                    };

                    let click =
                        mouse::Click::new(cursor_position, mouse::Button::Left, state.last_click);

                    match click.kind() {
                        click::Kind::Single => {
                            let position = if target > 0.0 {
                                let value = if self.is_secure {
                                    self.value.secure()
                                } else {
                                    self.value.clone()
                                };

                                find_cursor_position(text_layout.bounds(), &value, state, target)
                            } else {
                                None
                            }
                            .unwrap_or(0);

                            if state.keyboard_modifiers.shift() {
                                state
                                    .cursor
                                    .select_range(state.cursor.start(&self.value), position);
                            } else {
                                state.cursor.move_to(position);
                            }

                            state.is_dragging = Some(Drag::Select);
                        }
                        click::Kind::Double => {
                            if self.is_secure {
                                state.cursor.select_all(&self.value);

                                state.is_dragging = None;
                            } else {
                                let position = find_cursor_position(
                                    text_layout.bounds(),
                                    &self.value,
                                    state,
                                    target,
                                )
                                .unwrap_or(0);

                                state.cursor.select_range(
                                    self.value.previous_start_of_word(position),
                                    self.value.next_end_of_word(position),
                                );

                                state.is_dragging = Some(Drag::SelectWords { anchor: position });
                            }
                        }
                        click::Kind::Triple => {
                            state.cursor.select_all(&self.value);
                            state.is_dragging = None;
                        }
                    }

                    state.last_click = Some(click);

                    if cursor_before != state.cursor {
                        shell.request_redraw();
                    }

                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state::<Renderer>(tree).is_dragging = None;
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                let state = state::<Renderer>(tree);

                if let Some(is_dragging) = &state.is_dragging {
                    let text_layout = layout.children().next().unwrap();

                    let target = {
                        let text_bounds = text_layout.bounds();

                        let alignment_offset = alignment_offset(
                            text_bounds.width,
                            state.value.raw().min_width(),
                            self.alignment,
                        );

                        position.x - text_bounds.x - alignment_offset
                    };

                    let value = if self.is_secure {
                        self.value.secure()
                    } else {
                        self.value.clone()
                    };

                    let position =
                        find_cursor_position(text_layout.bounds(), &value, state, target)
                            .unwrap_or(0);

                    let selection_before = state.cursor.selection(&value);

                    match is_dragging {
                        Drag::Select => {
                            state
                                .cursor
                                .select_range(state.cursor.start(&value), position);
                        }
                        Drag::SelectWords { anchor } => {
                            if position < *anchor {
                                state.cursor.select_range(
                                    self.value.previous_start_of_word(position),
                                    self.value.next_end_of_word(*anchor),
                                );
                            } else {
                                state.cursor.select_range(
                                    self.value.previous_start_of_word(*anchor),
                                    self.value.next_end_of_word(position),
                                );
                            }
                        }
                    }

                    if let Some(focus) = &mut state.is_focused {
                        focus.updated_at = Instant::now();
                    }

                    if selection_before != state.cursor.selection(&value) {
                        shell.request_redraw();
                    }

                    shell.capture_event();
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                text,
                modified_key,
                physical_key,
                repeat,
                ..
            }) => {
                let state = state::<Renderer>(tree);

                if let Some(focus) = &mut state.is_focused {
                    let modifiers = state.keyboard_modifiers;

                    match key.to_latin(*physical_key) {
                        Some('c') if is_editing_shortcut(modifiers) && !self.is_secure => {
                            if let Some((start, end)) = state.cursor.selection(&self.value) {
                                shell.write_clipboard(clipboard::Content::Text(
                                    self.value.select(start, end).to_string(),
                                ));
                            }

                            shell.capture_event();
                            return;
                        }
                        Some('x') if is_editing_shortcut(modifiers) && !self.is_secure => {
                            let Some(on_input) = &self.on_input else {
                                return;
                            };

                            if let Some((start, end)) = state.cursor.selection(&self.value) {
                                shell.write_clipboard(clipboard::Content::Text(
                                    self.value.select(start, end).to_string(),
                                ));
                            }

                            // Save undo state before edit (cut is a single operation)
                            commit_pending_impl(
                                &mut state.pending_entry,
                                &mut state.pending_edit_kind,
                                &mut state.undo_stack,
                            );
                            state.undo_stack.push(HistoryEntry {
                                value: self.value.clone(),
                                cursor: state.cursor,
                            });
                            state.redo_stack.clear();

                            let mut editor = Editor::new(&mut self.value, &mut state.cursor);
                            editor.delete();

                            let message = (on_input)(editor.contents());
                            shell.publish(message);
                            shell.capture_event();

                            focus.updated_at = Instant::now();
                            update_cache(state, &self.value);
                            return;
                        }
                        // `Shift` is deliberately not excluded here, unlike
                        // the arms around it: `Ctrl+Shift+V` means "paste as
                        // plain text" wherever it is bound, and in an input
                        // that holds nothing but plain text it is a paste.
                        Some('v') if modifiers.command() && !modifiers.alt() => {
                            let Some(on_input) = &self.on_input else {
                                return;
                            };

                            let content = match &state.is_pasting {
                                Some(Paste::Pasting(content)) => content,
                                Some(Paste::Reading) => return,
                                None => {
                                    shell.read_clipboard(clipboard::Kind::Text);
                                    state.is_pasting = Some(Paste::Reading);
                                    return;
                                }
                            };

                            // Save undo state before edit (paste is a single operation)
                            commit_pending_impl(
                                &mut state.pending_entry,
                                &mut state.pending_edit_kind,
                                &mut state.undo_stack,
                            );
                            state.undo_stack.push(HistoryEntry {
                                value: self.value.clone(),
                                cursor: state.cursor,
                            });
                            state.redo_stack.clear();

                            let mut editor = Editor::new(&mut self.value, &mut state.cursor);
                            editor.paste(content.clone());

                            let message = if let Some(paste) = &self.on_paste {
                                (paste)(editor.contents())
                            } else {
                                (on_input)(editor.contents())
                            };
                            shell.publish(message);
                            shell.capture_event();

                            focus.updated_at = Instant::now();
                            update_cache(state, &self.value);
                            return;
                        }
                        Some('a') if is_editing_shortcut(modifiers) => {
                            let cursor_before = state.cursor;

                            state.cursor.select_all(&self.value);

                            if cursor_before != state.cursor {
                                focus.updated_at = Instant::now();

                                shell.request_redraw();
                            }

                            shell.capture_event();
                            return;
                        }
                        Some('z') if is_editing_shortcut(modifiers) => {
                            // Undo
                            let Some(on_input) = &self.on_input else {
                                return;
                            };

                            // Commit any pending edit before undo
                            commit_pending_impl(
                                &mut state.pending_entry,
                                &mut state.pending_edit_kind,
                                &mut state.undo_stack,
                            );

                            if let Some(entry) = state.undo_stack.pop() {
                                // Save current state to redo stack
                                state.redo_stack.push(HistoryEntry {
                                    value: self.value.clone(),
                                    cursor: state.cursor,
                                });

                                // Restore previous state
                                self.value = entry.value;
                                state.cursor = entry.cursor;

                                let message = (on_input)(self.value.to_string());
                                shell.publish(message);
                                shell.capture_event();

                                focus.updated_at = Instant::now();
                                update_cache(state, &self.value);
                            }
                            return;
                        }
                        Some('z')
                            if state.keyboard_modifiers.command()
                                && state.keyboard_modifiers.shift() =>
                        {
                            // Redo (Ctrl+Shift+Z)
                            let Some(on_input) = &self.on_input else {
                                return;
                            };

                            // Commit any pending edit before redo
                            commit_pending_impl(
                                &mut state.pending_entry,
                                &mut state.pending_edit_kind,
                                &mut state.undo_stack,
                            );

                            if let Some(entry) = state.redo_stack.pop() {
                                // Save current state to undo stack
                                state.undo_stack.push(HistoryEntry {
                                    value: self.value.clone(),
                                    cursor: state.cursor,
                                });

                                // Restore redo state
                                self.value = entry.value;
                                state.cursor = entry.cursor;

                                let message = (on_input)(self.value.to_string());
                                shell.publish(message);
                                shell.capture_event();

                                focus.updated_at = Instant::now();
                                update_cache(state, &self.value);
                            }
                            return;
                        }
                        Some('y') if is_editing_shortcut(modifiers) => {
                            // Redo (Ctrl+Y)
                            let Some(on_input) = &self.on_input else {
                                return;
                            };

                            // Commit any pending edit before redo
                            commit_pending_impl(
                                &mut state.pending_entry,
                                &mut state.pending_edit_kind,
                                &mut state.undo_stack,
                            );

                            if let Some(entry) = state.redo_stack.pop() {
                                // Save current state to undo stack
                                state.undo_stack.push(HistoryEntry {
                                    value: self.value.clone(),
                                    cursor: state.cursor,
                                });

                                // Restore redo state
                                self.value = entry.value;
                                state.cursor = entry.cursor;

                                let message = (on_input)(self.value.to_string());
                                shell.publish(message);
                                shell.capture_event();

                                focus.updated_at = Instant::now();
                                update_cache(state, &self.value);
                            }
                            return;
                        }
                        _ => {}
                    }

                    if let Some(text) = text {
                        let Some(on_input) = &self.on_input else {
                            return;
                        };

                        state.is_pasting = None;

                        if let Some(c) = text.chars().next().filter(|c| !c.is_control()) {
                            // Record edit with grouping for consecutive inserts
                            record_edit_impl(
                                EditKind::Insert,
                                &self.value,
                                &state.cursor,
                                &mut state.pending_entry,
                                &mut state.pending_edit_kind,
                                &mut state.last_edit_at,
                                &mut state.undo_stack,
                                &mut state.redo_stack,
                            );

                            let mut editor = Editor::new(&mut self.value, &mut state.cursor);

                            editor.insert(c);

                            let message = (on_input)(editor.contents());
                            shell.publish(message);
                            shell.capture_event();

                            focus.updated_at = Instant::now();
                            update_cache(state, &self.value);
                            return;
                        }
                    }

                    #[cfg(target_os = "macos")]
                    let macos_shortcut = crate::text_editor::convert_macos_shortcut(key, modifiers);

                    #[cfg(target_os = "macos")]
                    let modified_key = macos_shortcut.as_ref().unwrap_or(modified_key);

                    match modified_key.as_ref() {
                        keyboard::Key::Named(key::Named::Enter) => {
                            if let Some(on_submit) = self.on_submit.clone() {
                                // A held Enter submits once.
                                if !repeat {
                                    shell.publish(on_submit);
                                }
                                shell.capture_event();
                            }
                        }
                        keyboard::Key::Named(key::Named::Backspace) => {
                            let Some(on_input) = &self.on_input else {
                                return;
                            };

                            if state.cursor.selection(&self.value).is_none() {
                                if (self.is_secure && modifiers.jump()) || modifiers.macos_command()
                                {
                                    state
                                        .cursor
                                        .select_range(state.cursor.start(&self.value), 0);
                                } else if modifiers.jump() {
                                    state.cursor.select_left_by_words(&self.value);
                                }
                            }

                            // Record edit with grouping for consecutive backspaces
                            record_edit_impl(
                                EditKind::Backspace,
                                &self.value,
                                &state.cursor,
                                &mut state.pending_entry,
                                &mut state.pending_edit_kind,
                                &mut state.last_edit_at,
                                &mut state.undo_stack,
                                &mut state.redo_stack,
                            );

                            let mut editor = Editor::new(&mut self.value, &mut state.cursor);
                            editor.backspace();

                            let message = (on_input)(editor.contents());
                            shell.publish(message);
                            shell.capture_event();

                            focus.updated_at = Instant::now();
                            update_cache(state, &self.value);
                        }
                        keyboard::Key::Named(key::Named::Delete) => {
                            let Some(on_input) = &self.on_input else {
                                return;
                            };

                            if state.cursor.selection(&self.value).is_none() {
                                if (self.is_secure && modifiers.jump()) || modifiers.macos_command()
                                {
                                    state.cursor.select_range(
                                        state.cursor.start(&self.value),
                                        self.value.len(),
                                    );
                                } else if modifiers.jump() {
                                    state.cursor.select_right_by_words(&self.value);
                                }
                            }

                            // Record edit with grouping for consecutive deletes
                            record_edit_impl(
                                EditKind::Delete,
                                &self.value,
                                &state.cursor,
                                &mut state.pending_entry,
                                &mut state.pending_edit_kind,
                                &mut state.last_edit_at,
                                &mut state.undo_stack,
                                &mut state.redo_stack,
                            );

                            let mut editor = Editor::new(&mut self.value, &mut state.cursor);
                            editor.delete();

                            let message = (on_input)(editor.contents());
                            shell.publish(message);
                            shell.capture_event();

                            focus.updated_at = Instant::now();
                            update_cache(state, &self.value);
                        }
                        keyboard::Key::Named(key::Named::Home) => {
                            let cursor_before = state.cursor;

                            if modifiers.shift() {
                                state
                                    .cursor
                                    .select_range(state.cursor.start(&self.value), 0);
                            } else {
                                state.cursor.move_to(0);
                            }

                            if cursor_before != state.cursor {
                                focus.updated_at = Instant::now();

                                shell.request_redraw();
                            }

                            shell.capture_event();
                        }
                        keyboard::Key::Named(key::Named::End) => {
                            let cursor_before = state.cursor;

                            if modifiers.shift() {
                                state.cursor.select_range(
                                    state.cursor.start(&self.value),
                                    self.value.len(),
                                );
                            } else {
                                state.cursor.move_to(self.value.len());
                            }

                            if cursor_before != state.cursor {
                                focus.updated_at = Instant::now();

                                shell.request_redraw();
                            }

                            shell.capture_event();
                        }
                        keyboard::Key::Named(key::Named::ArrowLeft) => {
                            let leave = self.navigate_on_boundary
                                && modifiers.is_empty()
                                && matches!(
                                    state.cursor.state(&self.value),
                                    cursor::State::Index(0)
                                );
                            let cursor_before = state.cursor;

                            if (self.is_secure && modifiers.jump()) || modifiers.macos_command() {
                                if modifiers.shift() {
                                    state
                                        .cursor
                                        .select_range(state.cursor.start(&self.value), 0);
                                } else {
                                    state.cursor.move_to(0);
                                }
                            } else if modifiers.jump() {
                                if modifiers.shift() {
                                    state.cursor.select_left_by_words(&self.value);
                                } else {
                                    state.cursor.move_left_by_words(&self.value);
                                }
                            } else if modifiers.shift() {
                                state.cursor.select_left(&self.value);
                            } else {
                                state.cursor.move_left(&self.value);
                            }

                            if cursor_before != state.cursor {
                                focus.updated_at = Instant::now();

                                shell.request_redraw();
                            }

                            if !leave {
                                shell.capture_event();
                            }
                        }
                        keyboard::Key::Named(key::Named::ArrowRight) => {
                            let leave = self.navigate_on_boundary
                                && modifiers.is_empty()
                                && matches!(state.cursor.state(&self.value), cursor::State::Index(i) if i == self.value.len());
                            let cursor_before = state.cursor;

                            if (self.is_secure && modifiers.jump()) || modifiers.macos_command() {
                                if modifiers.shift() {
                                    state.cursor.select_range(
                                        state.cursor.start(&self.value),
                                        self.value.len(),
                                    );
                                } else {
                                    state.cursor.move_to(self.value.len());
                                }
                            } else if modifiers.jump() {
                                if modifiers.shift() {
                                    state.cursor.select_right_by_words(&self.value);
                                } else {
                                    state.cursor.move_right_by_words(&self.value);
                                }
                            } else if modifiers.shift() {
                                state.cursor.select_right(&self.value);
                            } else {
                                state.cursor.move_right(&self.value);
                            }

                            if cursor_before != state.cursor {
                                focus.updated_at = Instant::now();

                                shell.request_redraw();
                            }

                            if !leave {
                                shell.capture_event();
                            }
                        }
                        keyboard::Key::Named(key::Named::Escape) => {
                            // Fire on_escape callback BEFORE unfocusing (so it runs before on_unfocus)
                            if let Some(on_escape) = self.on_escape.clone() {
                                shell.publish(on_escape);
                            }

                            state.is_focused = None;
                            state.is_dragging = None;
                            state.is_pasting = None;

                            state.keyboard_modifiers = keyboard::Modifiers::default();

                            shell.capture_event();
                        }
                        _ => {}
                    }
                }
            }
            Event::Keyboard(keyboard::Event::KeyReleased { key, .. }) => {
                let state = state::<Renderer>(tree);

                // A read still in flight is left alone. The clipboard is
                // answered by another process, so the round trip easily
                // outlasts a quick tap of `Ctrl+V` — and clearing it here made
                // the content arrive to find nothing waiting for it, so the
                // paste silently did not happen. How often that bit depended
                // on how fast the answer came back.
                if !matches!(state.is_pasting, Some(Paste::Reading)) {
                    state.is_pasting = None;
                }

                if state.is_focused.is_some()
                    && let keyboard::Key::Character("v") = key.as_ref()
                {
                    shell.capture_event();
                }
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                let state = state::<Renderer>(tree);

                state.keyboard_modifiers = *modifiers;
            }
            Event::Clipboard(clipboard::Event::Read(Err(_))) => {
                // Nothing is coming. Recovering here rather than on the next
                // key release is what lets the release leave a live read
                // alone: without somewhere for a failure to land, a read that
                // never answered would leave every later `Ctrl+V` returning
                // early against a state that outlived its request.
                state::<Renderer>(tree).is_pasting = None;
            }
            Event::Clipboard(clipboard::Event::Read(Ok(content))) => {
                let Some(on_input) = &self.on_input else {
                    return;
                };

                let state = state::<Renderer>(tree);

                let Some(focus) = &mut state.is_focused else {
                    return;
                };

                if let clipboard::Content::Text(text) = content.as_ref()
                    && let Some(Paste::Reading) = state.is_pasting
                {
                    state.is_pasting = Some(Paste::Pasting(Value::new(text)));

                    // Save undo state before edit (paste is a single operation)
                    commit_pending_impl(
                        &mut state.pending_entry,
                        &mut state.pending_edit_kind,
                        &mut state.undo_stack,
                    );
                    state.undo_stack.push(HistoryEntry {
                        value: self.value.clone(),
                        cursor: state.cursor,
                    });
                    state.redo_stack.clear();

                    let mut editor = Editor::new(&mut self.value, &mut state.cursor);
                    editor.paste(Value::new(text));

                    let message = if let Some(paste) = &self.on_paste {
                        (paste)(editor.contents())
                    } else {
                        (on_input)(editor.contents())
                    };
                    shell.publish(message);
                    shell.capture_event();

                    // A paste from the touch menu has no key release to end it.
                    if std::mem::take(&mut state.touch_paste) {
                        state.is_pasting = None;
                    }

                    focus.updated_at = Instant::now();
                    update_cache(state, &self.value);
                    return;
                }
            }
            Event::InputMethod(event) => match event {
                input_method::Event::Opened | input_method::Event::Closed => {
                    let state = state::<Renderer>(tree);

                    state.preedit = matches!(event, input_method::Event::Opened)
                        .then(input_method::Preedit::new);

                    shell.request_redraw();
                }
                input_method::Event::Preedit(content, selection) => {
                    let state = state::<Renderer>(tree);

                    if state.is_focused.is_some() {
                        state.preedit = Some(input_method::Preedit {
                            content: content.to_owned(),
                            selection: selection.clone(),
                            text_size: self.size,
                        });

                        shell.request_redraw();
                    }
                }
                input_method::Event::Commit(text) => {
                    let state = state::<Renderer>(tree);

                    if let Some(focus) = &mut state.is_focused {
                        let Some(on_input) = &self.on_input else {
                            return;
                        };

                        // Save undo state before edit (IME commit is a single operation)
                        commit_pending_impl(
                            &mut state.pending_entry,
                            &mut state.pending_edit_kind,
                            &mut state.undo_stack,
                        );
                        state.undo_stack.push(HistoryEntry {
                            value: self.value.clone(),
                            cursor: state.cursor,
                        });
                        state.redo_stack.clear();

                        let mut editor = Editor::new(&mut self.value, &mut state.cursor);
                        editor.paste(Value::new(text));

                        focus.updated_at = Instant::now();
                        state.is_pasting = None;

                        let message = (on_input)(editor.contents());
                        shell.publish(message);
                        shell.capture_event();

                        update_cache(state, &self.value);
                    }
                }
                input_method::Event::DeleteSurrounding { before, after } => {
                    let told = self.told_value();
                    let state = state::<Renderer>(tree);

                    if let Some(focus) = &mut state.is_focused {
                        let Some(on_input) = &self.on_input else {
                            return;
                        };
                        if state.cursor.selection(&self.value).is_some() {
                            return;
                        }

                        let caret = state.cursor.end(&self.value);
                        let byte = told.byte_offset(caret);
                        let start = index_at_byte(&told, byte.saturating_sub(*before), false);
                        let end = index_at_byte(&told, byte.saturating_add(*after), true);
                        if start == end {
                            return;
                        }

                        commit_pending_impl(
                            &mut state.pending_entry,
                            &mut state.pending_edit_kind,
                            &mut state.undo_stack,
                        );
                        state.undo_stack.push(HistoryEntry {
                            value: self.value.clone(),
                            cursor: state.cursor,
                        });
                        state.redo_stack.clear();

                        state.cursor.select_range(start, end);
                        let mut editor = Editor::new(&mut self.value, &mut state.cursor);
                        editor.delete();

                        focus.updated_at = Instant::now();
                        let message = (on_input)(editor.contents());
                        shell.publish(message);
                        shell.capture_event();

                        update_cache(state, &self.value);
                    }
                }
                input_method::Event::Select { cursor, anchor } => {
                    let told = self.told_value();
                    let state = state::<Renderer>(tree);

                    if let Some(focus) = &mut state.is_focused {
                        let cursor = index_at_byte(&told, *cursor, false);
                        let anchor = index_at_byte(&told, *anchor, false);

                        state.cursor.select_range(anchor, cursor);
                        focus.updated_at = Instant::now();
                        shell.capture_event();
                        shell.request_redraw();
                    }
                }
            },
            Event::Window(window::Event::Unfocused) => {
                let state = state::<Renderer>(tree);

                if let Some(focus) = &mut state.is_focused {
                    focus.is_window_focused = false;
                }
            }
            Event::Window(window::Event::Focused) => {
                let state = state::<Renderer>(tree);

                if let Some(focus) = &mut state.is_focused {
                    focus.is_window_focused = true;
                    focus.updated_at = Instant::now();

                    shell.request_redraw();
                }
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                let state = state::<Renderer>(tree);

                let held = state.touch.held(*now, state.is_focused.is_some());
                self.apply_touch(tree, held, shell);

                let state = self::state::<Renderer>(tree);
                if let Some(at) = state.touch.wake(*now) {
                    shell.request_redraw_at(at);
                }

                if let Some(focus) = &mut state.is_focused
                    && focus.is_window_focused
                {
                    if !touch_selection::platform_draws()
                        && matches!(state.cursor.state(&self.value), cursor::State::Index(_))
                    {
                        focus.now = *now;

                        let millis_until_redraw = CURSOR_BLINK_INTERVAL_MILLIS
                            - (*now - focus.updated_at).as_millis() % CURSOR_BLINK_INTERVAL_MILLIS;

                        shell.request_redraw_at(
                            *now + Duration::from_millis(millis_until_redraw as u64),
                        );
                    }

                    shell.request_input_method(&self.input_method(state, layout, &self.value));
                }
            }
            _ => {}
        }

        // Emit unfocus callback if focus was just lost
        let state = state::<Renderer>(tree);
        if was_focused
            && !state.is_focused()
            && let Some(on_unfocus) = self.on_unfocus.clone()
        {
            shell.publish(on_unfocus);
        }

        // Emit focus callback if focus was just gained
        if !was_focused
            && state.is_focused()
            && let Some(on_focus) = self.on_focus.clone()
        {
            shell.publish(on_focus);
        }

        // Consume a pending gamepad activation. Cleared unconditionally: a
        // field with no `on_press` would otherwise latch the flag forever and
        // fire it the moment a caller attached one.
        if state.press_pending {
            state.press_pending = false;
            if let Some(on_press) = self.on_press.clone() {
                shell.publish(on_press);
            }
        }

        let is_disabled = self.on_input.is_none();

        let status = if is_disabled {
            Status::Disabled
        } else if state.is_focused() {
            Status::Focused {
                is_hovered: cursor.is_over(layout.bounds()),
            }
        } else if cursor.is_over(layout.bounds()) {
            Status::Hovered
        } else {
            Status::Active
        };

        let is_easing = state.eased.observe(status, self.motion);

        if let Event::Window(window::Event::RedrawRequested(_now)) = event {
            if is_easing {
                shell.request_redraw();
            }

            self.last_status = Some(status);
        } else if self
            .last_status
            .is_some_and(|last_status| status != last_status)
        {
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.draw(tree, renderer, theme, layout, cursor, None, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State<Renderer::Paragraph>>();
        if state.is_focused.is_some() {
            touch_selection::probe(layout.bounds(), cursor);
        }

        if cursor.is_over(layout.bounds()) {
            if self.on_input.is_none() {
                mouse::Interaction::Idle
            } else {
                mouse::Interaction::Text
            }
        } else {
            mouse::Interaction::default()
        }
    }
}

impl<'a, Message, Theme, Renderer> From<TextInput<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: Clone + 'a,
    Theme: Catalog + 'a,
    Renderer: text::Renderer + 'a,
{
    fn from(
        text_input: TextInput<'a, Message, Theme, Renderer>,
    ) -> Element<'a, Message, Theme, Renderer> {
        Element::new(text_input)
    }
}

/// The content of the [`Icon`].
#[derive(Debug, Clone)]
pub struct Icon<Font> {
    /// The font that will be used to display the `code_point`.
    pub font: Font,
    /// The unicode code point that will be used as the icon.
    pub code_point: char,
    /// The font size of the content.
    pub size: Option<Pixels>,
    /// The spacing between the [`Icon`] and the text in a [`TextInput`].
    pub spacing: f32,
    /// The side of a [`TextInput`] where to display the [`Icon`].
    pub side: Side,
}

/// The side of a [`TextInput`].
#[derive(Debug, Clone)]
pub enum Side {
    /// The left side of a [`TextInput`].
    Left,
    /// The right side of a [`TextInput`].
    Right,
}

/// The kind of edit operation for grouping undo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Insert,
    Backspace,
    Delete,
}

/// An entry in the undo/redo history.
#[derive(Debug, Clone)]
struct HistoryEntry {
    value: Value,
    cursor: Cursor,
}

/// Whether `event` ends a selection gesture: a press of the pointer or a key let go.
///
/// A selection is published once it is made rather than on every step of a drag.
pub(crate) fn ends_selection(event: &Event) -> bool {
    matches!(
        event,
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Keyboard(keyboard::Event::KeyReleased { .. })
    )
}

/// The text to publish as the primary selection, if `selected` is new.
///
/// A cleared selection leaves the last one published, as other Linux programs do.
pub(crate) fn publish_primary(
    published: &mut Option<String>,
    selected: Option<String>,
) -> Option<String> {
    let selected = selected.filter(|text| !text.is_empty());

    if selected == *published {
        return None;
    }

    published.clone_from(&selected);
    selected
}

/// Debounce timeout for grouping edits - if user pauses longer than this, start new undo group
const UNDO_DEBOUNCE_TIMEOUT: Duration = Duration::from_millis(500);

/// The state of a [`TextInput`].
#[derive(Debug, Default, Clone)]
pub struct State<P: text::Paragraph> {
    value: paragraph::Plain<P>,
    placeholder: paragraph::Plain<P>,
    icon: paragraph::Plain<P>,
    is_focused: Option<Focus>,
    is_dragging: Option<Drag>,
    is_pasting: Option<Paste>,
    preedit: Option<input_method::Preedit>,
    last_click: Option<mouse::Click>,
    cursor: Cursor,
    keyboard_modifiers: keyboard::Modifiers,
    undo_stack: Vec<HistoryEntry>,
    redo_stack: Vec<HistoryEntry>,
    /// Pending edit being accumulated (not yet on undo_stack)
    pending_entry: Option<HistoryEntry>,
    /// The kind of the pending edit for grouping
    pending_edit_kind: Option<EditKind>,
    /// Timestamp of last edit for time-based debouncing
    last_edit_at: Option<Instant>,
    /// Set by [`operation::Focusable::press`] when a gamepad Confirm reaches
    /// this field; consumed in the next `update()` to publish `on_press`.
    press_pending: bool,
    /// The touch gestures: long press, handles and the floating menu.
    touch: touch_selection::Touch,
    /// Whether the clipboard read under way is the touch menu's paste.
    touch_paste: bool,
    /// The word a long press selected: dragging on extends by whole words.
    touch_word: (usize, usize),
    /// The text last published as the primary selection.
    primary: Option<String>,
    eased: Eased<Style>,
    /// Where a finger scrolled the text to. Otherwise the caret says what shows.
    dragged: Option<Dragged>,
    // TODO: Add stateful horizontal scrolling offset
}

/// A text scrolled by a finger, which stays there until the caret goes out of view.
#[derive(Debug, Clone, Copy)]
struct Dragged {
    offset: f32,
    /// The caret and the focus at the time.
    cursor: Cursor,
    is_focused: bool,
}

/// Whether these modifiers name an editing shortcut a focused input owns.
///
/// The command key, and neither `Shift` nor `Alt`. A chord that merely
/// contains the command key is somebody else's: `Ctrl+Shift+C` is the copy
/// chord of every terminal emulator, because `Ctrl+C` there is an interrupt,
/// and an input that answered to it would take that away from the window it
/// is sitting in. `Alt` is excluded because `AltGr` arrives as `Ctrl+Alt` on
/// Windows, where it types a character rather than naming a command.
fn is_editing_shortcut(modifiers: keyboard::Modifiers) -> bool {
    modifiers.command() && !modifiers.shift() && !modifiers.alt()
}

fn state<Renderer: text::Renderer>(tree: &mut Tree) -> &mut State<Renderer::Paragraph> {
    tree.state.downcast_mut::<State<Renderer::Paragraph>>()
}

#[derive(Debug, Clone)]
struct Focus {
    updated_at: Instant,
    now: Instant,
    is_window_focused: bool,
}

#[derive(Debug, Clone)]
enum Drag {
    Select,
    SelectWords { anchor: usize },
}

#[derive(Debug, Clone)]
enum Paste {
    Reading,
    Pasting(Value),
}

impl<P: text::Paragraph> State<P> {
    /// Creates a new [`State`], representing an unfocused [`TextInput`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns whether the [`TextInput`] is currently focused or not.
    pub fn is_focused(&self) -> bool {
        self.is_focused.is_some()
    }

    /// Returns the [`Cursor`] of the [`TextInput`].
    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    /// Focuses the [`TextInput`].
    pub fn focus(&mut self) {
        let now = Instant::now();

        self.is_focused = Some(Focus {
            updated_at: now,
            now,
            is_window_focused: true,
        });

        self.move_cursor_to_end();
    }

    /// Unfocuses the [`TextInput`].
    pub fn unfocus(&mut self) {
        self.is_focused = None;
    }

    /// Moves the [`Cursor`] of the [`TextInput`] to the front of the input text.
    pub fn move_cursor_to_front(&mut self) {
        self.cursor.move_to(0);
    }

    /// Moves the [`Cursor`] of the [`TextInput`] to the end of the input text.
    pub fn move_cursor_to_end(&mut self) {
        self.cursor.move_to(usize::MAX);
    }

    /// Moves the [`Cursor`] of the [`TextInput`] to an arbitrary location.
    pub fn move_cursor_to(&mut self, position: usize) {
        self.cursor.move_to(position);
    }

    /// Selects all the content of the [`TextInput`].
    pub fn select_all(&mut self) {
        self.cursor.select_range(0, usize::MAX);
    }

    /// Selects the given range of the content of the [`TextInput`].
    pub fn select_range(&mut self, start: usize, end: usize) {
        self.cursor.select_range(start, end);
    }
}

/// Helper function for commit_pending to avoid borrow conflicts.
fn commit_pending_impl(
    pending_entry: &mut Option<HistoryEntry>,
    pending_edit_kind: &mut Option<EditKind>,
    undo_stack: &mut Vec<HistoryEntry>,
) {
    if let Some(entry) = pending_entry.take() {
        undo_stack.push(entry);
    }
    *pending_edit_kind = None;
}

/// Helper function for record_edit to avoid borrow conflicts.
/// Groups consecutive same-type edits, but starts new group if time gap exceeds threshold.
fn record_edit_impl(
    kind: EditKind,
    value: &Value,
    cursor: &Cursor,
    pending_entry: &mut Option<HistoryEntry>,
    pending_edit_kind: &mut Option<EditKind>,
    last_edit_at: &mut Option<Instant>,
    undo_stack: &mut Vec<HistoryEntry>,
    redo_stack: &mut Vec<HistoryEntry>,
) {
    let now = Instant::now();
    let timed_out = last_edit_at
        .map(|t| now.duration_since(t) > UNDO_DEBOUNCE_TIMEOUT)
        .unwrap_or(false);

    // Start new undo group if: different action type OR time gap exceeded
    if *pending_edit_kind != Some(kind) || timed_out {
        commit_pending_impl(pending_entry, pending_edit_kind, undo_stack);
        *pending_entry = Some(HistoryEntry {
            value: value.clone(),
            cursor: *cursor,
        });
        *pending_edit_kind = Some(kind);
    }
    *last_edit_at = Some(now);
    redo_stack.clear();
}

impl<P: text::Paragraph> operation::Focusable for State<P> {
    fn is_focused(&self) -> bool {
        State::is_focused(self)
    }

    fn focus(&mut self) {
        State::focus(self);
    }

    fn unfocus(&mut self) {
        State::unfocus(self);
        // A field that loses focus with a press still latched would fire it on
        // whatever refocuses it next.
        self.press_pending = false;
    }

    fn press(&mut self) -> bool {
        if State::is_focused(self) {
            self.press_pending = true;
            true
        } else {
            false
        }
    }
}

impl<P: text::Paragraph> operation::TextInput for State<P> {
    fn text(&self) -> &str {
        if self.value.content().is_empty() {
            self.placeholder.content()
        } else {
            self.value.content()
        }
    }

    fn move_cursor_to_front(&mut self) {
        State::move_cursor_to_front(self);
    }

    fn move_cursor_to_end(&mut self) {
        State::move_cursor_to_end(self);
    }

    fn move_cursor_to(&mut self, position: usize) {
        State::move_cursor_to(self, position);
    }

    fn select_all(&mut self) {
        State::select_all(self);
    }

    fn select_range(&mut self, start: usize, end: usize) {
        State::select_range(self, start, end);
    }
}

/// How far the text can scroll, with room for the caret after it.
fn furthest<P: text::Paragraph>(text_bounds: Rectangle, state: &State<P>) -> f32 {
    let width = state.value.raw().min_width();

    if width > text_bounds.width {
        width + CARET_ROOM - text_bounds.width
    } else {
        0.0
    }
}

/// Where a finger scrolled the text to, while that stands.
fn dragged<P: text::Paragraph>(
    text_bounds: Rectangle,
    value: &Value,
    state: &State<P>,
) -> Option<f32> {
    let dragged = state.dragged?;
    let offset = dragged.offset.min(furthest(text_bounds, state));

    let is_untouched = dragged.cursor == state.cursor && dragged.is_focused == state.is_focused();

    let shows_caret = || {
        let caret = match state.cursor.state(value) {
            cursor::State::Index(index) => index,
            cursor::State::Selection { end, .. } => end,
        };
        let x = state
            .value
            .raw()
            .grapheme_position(0, caret)
            .map_or(0.0, |position| position.x);

        x >= offset && x <= offset + text_bounds.width
    };

    (is_untouched || (state.is_focused() && shows_caret())).then_some(offset)
}

fn offset<P: text::Paragraph>(text_bounds: Rectangle, value: &Value, state: &State<P>) -> f32 {
    if let Some(dragged) = dragged(text_bounds, value, state) {
        dragged
    } else if state.is_focused() {
        let cursor = state.cursor();

        let focus_position = match cursor.state(value) {
            cursor::State::Index(i) => i,
            cursor::State::Selection { end, .. } => end,
        };

        let (_, offset) =
            measure_cursor_and_scroll_offset(state.value.raw(), text_bounds, focus_position);

        offset
    } else {
        0.0
    }
}

/// The text of `value`, with the byte offsets of the caret and of the
/// selection's other end.
/// The grapheme index at a byte offset of `value`, rounded down, or up when `up`.
fn index_at_byte(value: &Value, byte: usize, up: bool) -> usize {
    let after = (0..=value.len()).find(|&index| value.byte_offset(index) >= byte);

    match after {
        Some(index) if up || value.byte_offset(index) == byte => index,
        Some(index) => index.saturating_sub(1),
        None => value.len(),
    }
}

fn surrounding(value: &Value, cursor: &Cursor) -> input_method::Surrounding {
    let (caret, anchor) = match cursor.state(value) {
        cursor::State::Index(index) => (index, index),
        cursor::State::Selection { start, end } => (end, start),
    };

    input_method::Surrounding {
        text: value.to_string(),
        cursor: value.byte_offset(caret),
        anchor: value.byte_offset(anchor),
        layout: None,
    }
}

/// Where each char of `value` is drawn in `text_bounds`, for platforms that select text
/// themselves. A grapheme's box is its first char's; the others get an empty box after it.
fn text_layout<P: text::Paragraph>(
    state: &State<P>,
    value: &Value,
    text_bounds: Rectangle,
    alignment_offset: f32,
) -> input_method::TextLayout {
    let paragraph = state.value.raw();
    let scroll = offset(text_bounds, value, state);
    let x = |index| {
        let position = paragraph
            .grapheme_position(0, index)
            .map_or(paragraph.min_width(), |position| position.x);

        text_bounds.x + position - scroll + alignment_offset
    };
    let rectangle = |x, width| {
        Rectangle::new(
            Point::new(x, text_bounds.y),
            Size::new(width, text_bounds.height),
        )
    };

    let text = value.to_string();
    let mut boxes = Vec::new();
    let mut count = 0;

    for (index, grapheme) in
        unicode_segmentation::UnicodeSegmentation::graphemes(text.as_str(), true).enumerate()
    {
        let (left, right) = (x(index), x(index + 1));

        boxes.push(rectangle(left, right - left));
        boxes.extend(grapheme.chars().skip(1).map(|_| rectangle(right, 0.0)));
        count = index + 1;
    }

    boxes.push(rectangle(x(count), 0.0));

    input_method::TextLayout {
        tint: Color::default(),
        area: text_bounds,
        touch: text_bounds,
        covers: Vec::new(),
        boxes,
    }
}

/// What stays free after the caret at the end of the field.
const CARET_ROOM: f32 = 5.0;

fn measure_cursor_and_scroll_offset(
    paragraph: &impl text::Paragraph,
    text_bounds: Rectangle,
    cursor_index: usize,
) -> (f32, f32) {
    let grapheme_position = paragraph
        .grapheme_position(0, cursor_index)
        .unwrap_or(Point::ORIGIN);

    let offset = ((grapheme_position.x + CARET_ROOM) - text_bounds.width).max(0.0);

    (grapheme_position.x, offset)
}

/// Computes the position of the text cursor at the given X coordinate of
/// a [`TextInput`].
fn find_cursor_position<P: text::Paragraph>(
    text_bounds: Rectangle,
    value: &Value,
    state: &State<P>,
    x: f32,
) -> Option<usize> {
    let offset = offset(text_bounds, value, state);
    let value = value.to_string();

    let char_offset = state
        .value
        .raw()
        .hit_test(Point::new(x + offset, text_bounds.height / 2.0))
        .map(text::Hit::cursor)?;

    Some(
        unicode_segmentation::UnicodeSegmentation::graphemes(
            &value[..char_offset.min(value.len())],
            true,
        )
        .count(),
    )
}

fn replace_paragraph<Renderer>(
    renderer: &Renderer,
    state: &mut State<Renderer::Paragraph>,
    layout: Layout<'_>,
    value: &Value,
    font: Option<Renderer::Font>,
    text_size: Option<Pixels>,
    letter_spacing: Option<Pixels>,
    line_height: text::LineHeight,
) where
    Renderer: text::Renderer,
{
    let font = font.unwrap_or_else(|| renderer.default_font());
    let text_size = text_size.unwrap_or_else(|| renderer.default_size());

    let mut children_layout = layout.children();
    let text_bounds = children_layout.next().unwrap().bounds();

    state.value = paragraph::Plain::new(Text {
        font,
        line_height,
        content: value.to_string(),
        bounds: Size::new(f32::INFINITY, text_bounds.height),
        size: text_size,
        align_x: text::Alignment::Default,
        align_y: alignment::Vertical::Center,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::None,
        ellipsis: text::Ellipsis::None,
        hint_factor: renderer.scale_factor(),
        letter_spacing: letter_spacing.map(|p| p.0),
    });
}

const CURSOR_BLINK_INTERVAL_MILLIS: u128 = 500;

impl transition::Look for Style {
    type Status = Status;

    fn between(from: &Self, to: &Self, amount: f32, fill: f32) -> Self {
        Self {
            background: from.background.lerp(to.background, fill),
            border: from.border.lerp(to.border, amount),
            outline: Outline::lerp_maybe(from.outline, to.outline, amount),
            icon: from.icon.lerp_premultiplied(to.icon, fill),
            placeholder: from.placeholder.lerp_premultiplied(to.placeholder, fill),
            value: from.value.lerp_premultiplied(to.value, fill),
            selection: from.selection.lerp_premultiplied(to.selection, fill),
        }
    }
}

/// The possible status of a [`TextInput`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The [`TextInput`] can be interacted with.
    Active,
    /// The [`TextInput`] is being hovered.
    Hovered,
    /// The [`TextInput`] is focused.
    Focused {
        /// Whether the [`TextInput`] is hovered, while focused.
        is_hovered: bool,
    },
    /// The [`TextInput`] cannot be interacted with.
    Disabled,
}

/// The appearance of a text input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    /// The [`Background`] of the text input.
    pub background: Background,
    /// The [`Border`] of the text input.
    pub border: Border,
    /// An optional [`Outline`] drawn outside the text input bounds (e.g. focus ring).
    pub outline: Option<Outline>,
    /// The [`Color`] of the icon of the text input.
    pub icon: Color,
    /// The [`Color`] of the placeholder of the text input.
    pub placeholder: Color,
    /// The [`Color`] of the value of the text input.
    pub value: Color,
    /// The [`Color`] of the selection of the text input.
    pub selection: Color,
}

/// The theme catalog of a [`TextInput`].
pub trait Catalog: Sized {
    /// The item class of the [`Catalog`].
    type Class<'a>;

    /// The default class produced by the [`Catalog`].
    fn default<'a>() -> Self::Class<'a>;

    /// The [`Style`] of a class with the given status.
    fn style(&self, class: &Self::Class<'_>, status: Status) -> Style;
}

/// A styling function for a [`TextInput`].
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

/// The default style of a [`TextInput`].
pub fn default(theme: &Theme, status: Status) -> Style {
    let palette = theme.extended_palette();

    let active = Style {
        background: Background::Color(palette.background.base.color),
        border: Border {
            radius: 2.0.into(),
            width: 1.0,
            color: palette.background.strong.color,
            ..Default::default()
        },
        outline: None,
        icon: palette.background.weak.text,
        placeholder: palette.secondary.base.color,
        value: palette.background.base.text,
        selection: palette.primary.weak.color,
    };

    match status {
        Status::Active => active,
        Status::Hovered => Style {
            border: Border {
                color: palette.background.base.text,
                ..active.border
            },
            ..active
        },
        Status::Focused { .. } => Style {
            border: Border {
                color: palette.primary.strong.color,
                ..active.border
            },
            ..active
        },
        Status::Disabled => Style {
            background: Background::Color(palette.background.weak.color),
            value: active.placeholder,
            placeholder: palette.background.strongest.color,
            ..active
        },
    }
}

fn alignment_offset(
    text_bounds_width: f32,
    text_min_width: f32,
    alignment: alignment::Horizontal,
) -> f32 {
    if text_min_width > text_bounds_width {
        0.0
    } else {
        match alignment {
            alignment::Horizontal::Left => 0.0,
            alignment::Horizontal::Center => (text_bounds_width - text_min_width) / 2.0,
            alignment::Horizontal::Right => text_bounds_width - text_min_width,
        }
    }
}
