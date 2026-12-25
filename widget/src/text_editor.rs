//! Text editors display a multi-line text input for text editing.
//!
//! # Example
//! ```no_run
//! # mod iced { pub mod widget { pub use iced_widget::*; } pub use iced_widget::Renderer; pub use iced_widget::core::*; }
//! # pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>;
//! #
//! use iced::widget::text_editor;
//!
//! struct State {
//!    content: text_editor::Content,
//! }
//!
//! #[derive(Debug, Clone)]
//! enum Message {
//!     Edit(text_editor::Action)
//! }
//!
//! fn view(state: &State) -> Element<'_, Message> {
//!     text_editor(&state.content)
//!         .placeholder("Type something here...")
//!         .on_action(Message::Edit)
//!         .into()
//! }
//!
//! fn update(state: &mut State, message: Message) {
//!     match message {
//!         Message::Edit(action) => {
//!             state.content.perform(action);
//!         }
//!     }
//! }
//! ```
pub mod drag;
pub mod touch_selection;

use crate::core::alignment;
use crate::core::animation::transition::{self, Eased, Key, Subject};
use crate::core::clipboard;
use crate::core::dnd;
use crate::core::input_method;
use crate::core::keyboard;
use crate::core::keyboard::key;
use crate::core::layout::{self, Layout};
use crate::core::mouse;
use crate::core::overlay;
use crate::core::renderer;
use crate::core::text::editor::Editor as _;
use crate::core::text::highlighter::{self, Highlighter};
use crate::core::text::{self, LineHeight, Text, Wrapping};
use crate::core::theme;
use crate::core::time::{Duration, Instant};
use crate::core::touch;
use crate::core::widget::operation;
use crate::core::widget::operation::accessible::{Accessible, Role, Value};
use crate::core::widget::{self, Widget};
use crate::core::window;
use crate::core::{
    Background, Border, Color, Element, Event, InputMethod, Length, Outline, Padding, Pixels,
    Point, Rectangle, Shell, Size, SmolStr, Theme, Vector,
};

use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt;
use std::ops;
use std::ops::DerefMut;
use std::sync::Arc;

pub use text::editor::{Action, Cursor, Edit, Line, LineEnding, Motion, Position, Selection};

/// A multi-line text input.
///
/// # Example
/// ```no_run
/// # mod iced { pub mod widget { pub use iced_widget::*; } pub use iced_widget::Renderer; pub use iced_widget::core::*; }
/// # pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>;
/// #
/// use iced::widget::text_editor;
///
/// struct State {
///    content: text_editor::Content,
/// }
///
/// #[derive(Debug, Clone)]
/// enum Message {
///     Edit(text_editor::Action)
/// }
///
/// fn view(state: &State) -> Element<'_, Message> {
///     text_editor(&state.content)
///         .placeholder("Type something here...")
///         .on_action(Message::Edit)
///         .into()
/// }
///
/// fn update(state: &mut State, message: Message) {
///     match message {
///         Message::Edit(action) => {
///             state.content.perform(action);
///         }
///     }
/// }
/// ```
pub struct TextEditor<'a, Highlighter, Message, Theme = crate::Theme, Renderer = crate::Renderer>
where
    Highlighter: text::Highlighter,
    Theme: Catalog,
    Renderer: text::Renderer,
{
    id: Option<widget::Id>,
    content: &'a Content<Renderer>,
    placeholder: Option<text::Fragment<'a>>,
    font: Option<Renderer::Font>,
    text_size: Option<Pixels>,
    letter_spacing: Option<Pixels>,
    line_height: LineHeight,
    width: Length,
    height: Length,
    min_height: f32,
    max_height: f32,
    padding: Padding,
    wrapping: Wrapping,
    class: Theme::Class<'a>,
    key_binding: Option<Box<dyn Fn(KeyPress) -> Option<Binding<Message>> + 'a>>,
    on_edit: Option<Box<dyn Fn(Action) -> Message + 'a>>,
    takes_files: bool,
    drag_formats: Option<Box<DragFormats<'a>>>,
    highlighter_settings: Highlighter::Settings,
    highlighter_format: fn(&Highlighter::Highlight, &Theme) -> highlighter::Format<Renderer::Font>,
    last_status: Option<Status>,
    motion: transition::Motion,
    key: Option<Key>,
}

/// What dragged-out text offers besides itself; see [`TextEditor::drag_formats`].
type DragFormats<'a> = dyn Fn(&str) -> Vec<(String, Vec<u8>)> + 'a;

impl<'a, Message, Theme, Renderer> TextEditor<'a, highlighter::PlainText, Message, Theme, Renderer>
where
    Theme: Catalog,
    Renderer: text::Renderer,
{
    /// Creates new [`TextEditor`] with the given [`Content`].
    pub fn new(content: &'a Content<Renderer>) -> Self {
        Self {
            id: None,
            content,
            placeholder: None,
            font: None,
            text_size: None,
            letter_spacing: None,
            line_height: LineHeight::default(),
            width: Length::Fill,
            height: Length::Shrink,
            min_height: 0.0,
            max_height: f32::INFINITY,
            padding: Padding::new(5.0),
            wrapping: Wrapping::default(),
            class: <Theme as Catalog>::default(),
            key_binding: None,
            on_edit: None,
            takes_files: false,
            drag_formats: None,
            highlighter_settings: (),
            highlighter_format: |_highlight, _theme| highlighter::Format::default(),
            last_status: None,
            motion: transition::Motion::default(),
            key: None,
        }
    }

    /// Sets the [`Id`](widget::Id) of the [`TextEditor`].
    pub fn id(mut self, id: impl Into<widget::Id>) -> Self {
        self.id = Some(id.into());
        self
    }
}

impl<'a, Highlighter, Message, Theme, Renderer>
    TextEditor<'a, Highlighter, Message, Theme, Renderer>
where
    Highlighter: text::Highlighter,
    Theme: Catalog,
    Renderer: text::Renderer,
{
    /// Sets the placeholder of the [`TextEditor`].
    pub fn placeholder(mut self, placeholder: impl text::IntoFragment<'a>) -> Self {
        self.placeholder = Some(placeholder.into_fragment());
        self
    }

    /// Sets the width of the [`TextEditor`].
    pub fn width(mut self, width: impl Into<Pixels>) -> Self {
        self.width = Length::from(width.into());
        self
    }

    /// Sets the height of the [`TextEditor`].
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    /// Sets the minimum height of the [`TextEditor`].
    pub fn min_height(mut self, min_height: impl Into<Pixels>) -> Self {
        self.min_height = min_height.into().0;
        self
    }

    /// Sets the maximum height of the [`TextEditor`].
    pub fn max_height(mut self, max_height: impl Into<Pixels>) -> Self {
        self.max_height = max_height.into().0;
        self
    }

    /// Sets the message that should be produced when some action is performed in
    /// the [`TextEditor`].
    ///
    /// If this method is not called, the [`TextEditor`] will be disabled.
    pub fn on_action(mut self, on_edit: impl Fn(Action) -> Message + 'a) -> Self {
        self.on_edit = Some(Box::new(on_edit));
        self
    }

    /// Sets whether pictures and files can be pasted in the [`TextEditor`]. Where the platform's
    /// own menu pastes (iOS), it then offers Paste for them, and each arrives as a
    /// [`window::Event::FileDropped`].
    pub fn takes_files(mut self, takes_files: bool) -> Self {
        self.takes_files = takes_files;
        self
    }

    /// Sets the [`Font`] of the [`TextEditor`].
    ///
    /// [`Font`]: text::Renderer::Font
    pub fn font(mut self, font: impl Into<Renderer::Font>) -> Self {
        self.font = Some(font.into());
        self
    }

    /// Sets the text size of the [`TextEditor`].
    pub fn size(mut self, size: impl Into<Pixels>) -> Self {
        self.text_size = Some(size.into());
        self
    }

    /// Sets the letter spacing of the [`TextEditor`].
    pub fn letter_spacing(mut self, letter_spacing: impl Into<Pixels>) -> Self {
        self.letter_spacing = Some(letter_spacing.into());
        self
    }

    /// Sets the [`text::LineHeight`] of the [`TextEditor`].
    pub fn line_height(mut self, line_height: impl Into<text::LineHeight>) -> Self {
        self.line_height = line_height.into();
        self
    }

    /// Sets the [`Padding`] of the [`TextEditor`].
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Sets the [`Wrapping`] strategy of the [`TextEditor`].
    pub fn wrapping(mut self, wrapping: Wrapping) -> Self {
        self.wrapping = wrapping;
        self
    }

    /// Highlights the [`TextEditor`] using the given syntax and theme.
    #[cfg(feature = "highlighter")]
    pub fn highlight(
        self,
        syntax: &str,
        theme: iced_highlighter::Theme,
    ) -> TextEditor<'a, iced_highlighter::Highlighter, Message, Theme, Renderer>
    where
        Renderer: text::Renderer<Font = crate::core::Font>,
    {
        self.highlight_with::<iced_highlighter::Highlighter>(
            iced_highlighter::Settings {
                theme,
                token: syntax.to_owned(),
            },
            |highlight, _theme| highlight.to_format(),
        )
    }

    /// Highlights the [`TextEditor`] with the given [`Highlighter`] and
    /// a strategy to turn its highlights into some text format.
    pub fn highlight_with<H: text::Highlighter>(
        self,
        settings: H::Settings,
        to_format: fn(&H::Highlight, &Theme) -> highlighter::Format<Renderer::Font>,
    ) -> TextEditor<'a, H, Message, Theme, Renderer> {
        TextEditor {
            id: self.id,
            content: self.content,
            placeholder: self.placeholder,
            font: self.font,
            text_size: self.text_size,
            letter_spacing: self.letter_spacing,
            line_height: self.line_height,
            width: self.width,
            height: self.height,
            min_height: self.min_height,
            max_height: self.max_height,
            padding: self.padding,
            wrapping: self.wrapping,
            class: self.class,
            key_binding: self.key_binding,
            on_edit: self.on_edit,
            takes_files: self.takes_files,
            drag_formats: self.drag_formats,
            highlighter_settings: settings,
            highlighter_format: to_format,
            last_status: self.last_status,
            motion: self.motion,
            key: self.key,
        }
    }

    /// Sets what selected text offers, besides the text itself, when it is
    /// dragged out of the editor: MIME types and their data, the preferred
    /// first. The closure is given the selected text.
    pub fn drag_formats(mut self, formats: impl Fn(&str) -> Vec<(String, Vec<u8>)> + 'a) -> Self {
        self.drag_formats = Some(Box::new(formats));
        self
    }

    /// Sets the closure to produce key bindings on key presses.
    ///
    /// See [`Binding`] for the list of available bindings.
    pub fn key_binding(
        mut self,
        key_binding: impl Fn(KeyPress) -> Option<Binding<Message>> + 'a,
    ) -> Self {
        self.key_binding = Some(Box::new(key_binding));
        self
    }

    /// Sets how the [`TextEditor`] goes from one look to the next when its own status changes:
    /// hovered, focused or disabled.
    ///
    /// By default it eases over the [process-wide transition](transition::set_default);
    /// [`transition::Motion::Snap`] steps, for a look that must never lag behind what it shows.
    #[must_use]
    pub fn motion(mut self, motion: transition::Motion) -> Self {
        self.motion = motion;
        self
    }

    /// Eases the changes the app makes to the look too, such as a selection.
    ///
    /// `key` says what the [`TextEditor`] stands for, like the id of a row: with another key it
    /// shows its look at once. An index will not do, see [`Key`](transition::Key).
    #[must_use]
    pub fn eased(mut self, key: impl std::hash::Hash) -> Self {
        self.key = Some(Key::new(key));
        self
    }

    /// Sets the style of the [`TextEditor`].
    #[must_use]
    pub fn style(mut self, style: impl Fn(&Theme, Status) -> Style + 'a) -> Self
    where
        Theme::Class<'a>: From<StyleFn<'a, Theme>>,
    {
        self.class = (Box::new(style) as StyleFn<'a, Theme>).into();
        self
    }

    /// Sets the style class of the [`TextEditor`].
    #[cfg(feature = "advanced")]
    #[must_use]
    pub fn class(mut self, class: impl Into<Theme::Class<'a>>) -> Self {
        self.class = class.into();
        self
    }

    /// Drives the touch gestures of `touch_selection` with a finger's `event`.
    fn update_touch(
        &self,
        state: &mut State<Highlighter>,
        event: &touch::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
    ) {
        let origin = Vector::new(bounds.x + self.padding.left, bounds.y + self.padding.top);

        let outcome = match *event {
            touch::Event::FingerPressed { id, position } => {
                match touch_selection::Touch::aim(position, cursor, bounds) {
                    // Another widget took it, such as an open list.
                    touch_selection::Aim::Field(_) if shell.is_event_captured() => {}
                    touch_selection::Aim::Field(at) => {
                        let now = Instant::now();
                        state.touch.anchor(position, at);
                        shell.request_redraw_at(state.touch.press(id, at - origin, now));
                    }
                    touch_selection::Aim::Near(at, distance) => {
                        let now = Instant::now();
                        let reach = shell.reach(distance);
                        let is_focused = state.focus.is_some();
                        state.touch.anchor(position, at);
                        shell.request_redraw_at(state.touch.press_near(
                            id,
                            at - origin,
                            now,
                            reach,
                            is_focused,
                        ));
                    }
                    touch_selection::Aim::Outside(at) if state.focus.is_some() => {
                        state.touch.anchor(position, at);
                        state.touch.press_outside(id, at - origin);
                    }
                    touch_selection::Aim::Outside(_) | touch_selection::Aim::Cover => {}
                }
                touch_selection::Outcome::None
            }
            touch::Event::FingerMoved { id, position } => {
                // A finger held past the long press selects even if no redraw came.
                let held = state.touch.held(Instant::now(), state.focus.is_some());
                self.apply_touch(state, held, renderer, shell);
                let at = state.touch.follow(position);
                state.touch.moved(id, at - origin, |by| self.has_room(by))
            }
            touch::Event::FingerLifted { id, position } => {
                let held = state.touch.held(Instant::now(), state.focus.is_some());
                self.apply_touch(state, held, renderer, shell);
                let at = state.touch.follow(position);
                let systems = state.focus.is_some() && touch_selection::takes_tap(bounds, at);
                let now = Instant::now();
                let outcome = state.touch.lifted(id, now);

                // The caret's handle fades out when no finger touches it.
                if let Some(at) = state.touch.wake(now) {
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

        self.apply_touch(state, outcome, renderer, shell);
    }

    /// Whether the text can scroll under a finger dragging it `by` this much.
    fn has_room(&self, by: Vector) -> bool {
        let editor = &self.content.0.borrow().editor;

        by.y.abs() >= by.x.abs()
            && editor.bounds().height < i32::MAX as f32
            && editor.can_scroll(by.y)
    }

    /// Applies what the touch gestures ask for.
    fn apply_touch(
        &self,
        state: &mut State<Highlighter>,
        outcome: touch_selection::Outcome,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
    ) {
        let Some(on_edit) = self.on_edit.as_ref() else {
            return;
        };

        match outcome {
            touch_selection::Outcome::None => return,
            touch_selection::Outcome::Hold => {
                shell.capture_event();
                return;
            }
            touch_selection::Outcome::Unfocus => {
                state.focus = None;
                state.drag_click = None;
                state.touch.hide();
                shell.request_redraw();
                return;
            }
            touch_selection::Outcome::Click(at) => {
                state.focus = Some(Focus::now());
                shell.publish(on_edit(Action::Click(at)));
            }
            touch_selection::Outcome::SelectWord(at) => {
                state.focus = Some(Focus::now());
                shell.publish(on_edit(Action::Click(at)));
                shell.publish(on_edit(Action::SelectWord));
            }
            touch_selection::Outcome::Drag(at) => {
                shell.publish(on_edit(Action::Drag(at)));
            }
            touch_selection::Outcome::Scroll(by) => {
                let text_size = self.text_size.unwrap_or_else(|| renderer.default_size());
                let line_height: f32 = self.line_height.to_absolute(text_size).into();
                let lines = by.y / line_height + state.partial_scroll;
                state.partial_scroll = lines.fract();
                if lines as i32 != 0 {
                    shell.publish(on_edit(Action::Scroll {
                        lines: lines as i32,
                    }));
                }
            }
        }

        shell.capture_event();
        shell.request_redraw();
    }

    /// Drives a drag of the selection. Returns whether `event` was the
    /// drag's, in which case nothing else may handle it.
    fn drag_selection(
        &self,
        state: &mut State<Highlighter>,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        shell: &mut Shell<'_, Message>,
    ) -> bool {
        let Some(on_edit) = self.on_edit.as_ref() else {
            return false;
        };

        let origin = Vector::new(bounds.x + self.padding.left, bounds.y + self.padding.top);
        let carried = state.drag.is_active() && !state.drag.is_out();

        let outcome = match event {
            Event::Mouse(mouse::Event::CursorMoved { position }) if carried => {
                // Out of the area the editor is shown in, it is out of reach.
                state
                    .drag
                    .motion(*position - origin, viewport.contains(*position))
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if state.drag.is_active() =>
            {
                let (at, over) = cursor
                    .position()
                    .map_or((Point::ORIGIN, false), |at| (at, bounds.contains(at)));

                shell.capture_event();
                state.drag.release(at - origin, over)
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(key::Named::Escape),
                ..
            }) if carried => {
                shell.capture_event();
                state.drag.cancel()
            }
            Event::Dnd(dnd::Event::Enter { x, y, .. } | dnd::Event::Motion { x, y })
                if state.drag.is_out() =>
            {
                #[allow(clippy::cast_possible_truncation)]
                let at = Point::new(*x as f32, *y as f32);

                if state.drag.hover(bounds.contains(at).then(|| at - origin)) {
                    shell.accept_dnd_mime_type(Some(drag::TEXT_MIME_TYPES[0].to_owned()));
                    shell.set_dnd_actions(drag::ACTIONS, drag::ACTIONS);
                } else {
                    shell.accept_dnd_mime_type(None);
                }

                drag::Outcome::None
            }
            Event::Dnd(dnd::Event::Leave) if state.drag.is_out() => {
                let _ = state.drag.hover(None);

                drag::Outcome::None
            }
            Event::Dnd(dnd::Event::Drop) if state.drag.is_out() => {
                let outcome = state.drag.dropped();

                if outcome != drag::Outcome::None {
                    // The text is ours already: nothing to read.
                    shell.finish_dnd();
                }

                outcome
            }
            Event::Dnd(dnd::Event::SourceEvent(event)) if state.drag.is_out() => {
                state.drag.source_event(*event)
            }
            _ => return false,
        };

        match outcome {
            drag::Outcome::Click(at) => shell.publish(on_edit(Action::Click(at))),
            drag::Outcome::Drop(at) => {
                shell.publish(on_edit(Action::Edit(Edit::MoveSelection(at))));
            }
            drag::Outcome::DragOut => match self.content.selection() {
                Some(text) => {
                    let formats = self
                        .drag_formats
                        .as_ref()
                        .map(|formats| formats(&text))
                        .unwrap_or_default();
                    let (mime_types, data) = drag::offer(&text, formats);

                    shell.start_dnd(mime_types, drag::ACTIONS, data, false);
                }
                None => state.drag = drag::Gesture::default(),
            },
            drag::Outcome::Cancel | drag::Outcome::None => {}
        }

        shell.request_redraw();

        true
    }

    /// The area of the cursor of the input method, with the text in `text_bounds`.
    fn cursor_area(
        &self,
        selection: &Selection,
        text_bounds: Rectangle,
        renderer: &Renderer,
    ) -> Rectangle {
        let cursor = match selection {
            Selection::Caret(position) => *position,
            Selection::Range(ranges) => ranges.first().cloned().unwrap_or_default().position(),
        };

        let line_height = self
            .line_height
            .to_absolute(self.text_size.unwrap_or_else(|| renderer.default_size()));

        Rectangle::new(
            cursor + (text_bounds.position() - Point::ORIGIN),
            Size::new(1.0, f32::from(line_height)),
        )
    }

    fn input_method<'b>(
        &self,
        state: &'b State<Highlighter>,
        renderer: &Renderer,
        layout: Layout<'_>,
    ) -> InputMethod<&'b str> {
        let Some(Focus {
            is_window_focused: true,
            ..
        }) = &state.focus
        else {
            return InputMethod::Disabled;
        };

        let bounds = layout.bounds();
        let internal = self.content.0.borrow_mut();

        let text_bounds = bounds.shrink(self.padding);

        InputMethod::Enabled {
            cursor: self.cursor_area(&internal.editor.selection(), text_bounds, renderer),
            purpose: input_method::Purpose::Normal,
            preedit: state.preedit.as_ref().map(input_method::Preedit::as_ref),
            surrounding: if touch_selection::SYSTEM {
                whole_surrounding(&internal.editor, text_bounds)
            } else {
                surrounding(&internal.editor)
            }
            .map(|surrounding| input_method::Surrounding {
                takes_files: self.takes_files,
                ..surrounding
            }),
        }
    }
}

/// All the text of `editor`, its lines joined by `\n`, with where it is drawn when its
/// text starts at the top left of `text_bounds`; for platforms that select text themselves.
fn whole_surrounding(
    editor: &impl text::Editor,
    text_bounds: Rectangle,
) -> Option<input_method::Surrounding> {
    let text::editor::Cursor {
        position,
        selection,
    } = editor.cursor();

    let mut text = String::new();
    let (mut cursor, mut anchor) = (0, None);

    for index in 0..editor.line_count() {
        let line = editor.line(index)?;

        if index > 0 {
            text.push('\n');
        }

        let start = text.len();
        let byte = |at: text::editor::Position| start + at.column.min(line.text.len());

        if index == position.line {
            cursor = byte(position);
        }
        if let Some(selection) = selection.filter(|selection| selection.line == index) {
            anchor = Some(byte(selection));
        }

        text.push_str(&line.text);
    }

    let anchor = anchor.unwrap_or(cursor);
    let offset = text_bounds.position() - Point::ORIGIN;
    let mut boxes = editor.char_boxes();

    for char_box in &mut boxes {
        *char_box = *char_box + offset;
    }

    let layout = (boxes.len() == text.chars().count() + 1).then_some(input_method::TextLayout {
        tint: Color::default(),
        area: text_bounds,
        touch: text_bounds,
        covers: Vec::new(),
        boxes,
    });

    Some(input_method::Surrounding {
        text,
        cursor,
        anchor,
        layout,
        history: history(editor),
        takes_files: false,
    })
}

fn history(editor: &impl text::Editor) -> input_method::History {
    input_method::History {
        undo: editor.can_undo(),
        redo: editor.can_redo(),
    }
}

/// The position of byte `offset` of the editor's text, its lines joined by `\n`.
fn position_at_byte(editor: &impl text::Editor, mut offset: usize) -> text::editor::Position {
    let mut line = 0;

    while let Some(text) = editor.line(line).map(|line| line.text.len()) {
        if offset <= text || line + 1 == editor.line_count() {
            return text::editor::Position {
                line,
                column: offset.min(text),
            };
        }

        offset -= text + 1;
        line += 1;
    }

    text::editor::Position { line: 0, column: 0 }
}

/// The line holding the cursor of `editor`, with the selection cut to it.
fn surrounding(editor: &impl text::Editor) -> Option<input_method::Surrounding> {
    let text::editor::Cursor {
        position,
        selection,
    } = editor.cursor();
    let text = editor.line(position.line)?.text.into_owned();
    let cursor = position.column.min(text.len());
    let anchor = match selection {
        Some(anchor) if anchor.line < position.line => 0,
        Some(anchor) if anchor.line > position.line => text.len(),
        Some(anchor) => anchor.column.min(text.len()),
        None => cursor,
    };

    Some(input_method::Surrounding {
        text,
        cursor,
        anchor,
        layout: None,
        history: history(editor),
        takes_files: false,
    })
}

/// The content of a [`TextEditor`].
pub struct Content<R = crate::Renderer>(RefCell<Internal<R>>)
where
    R: text::Renderer;

struct Internal<R>
where
    R: text::Renderer,
{
    editor: R::Editor,
    /// Flag indicating focus was requested via Action::Focus
    pending_focus: bool,
}

impl<R> Content<R>
where
    R: text::Renderer,
{
    /// Creates an empty [`Content`].
    pub fn new() -> Self {
        Self::with_text("")
    }

    /// Creates a [`Content`] with the given text.
    pub fn with_text(text: &str) -> Self {
        Self(RefCell::new(Internal {
            editor: R::Editor::with_text(text),
            pending_focus: false,
        }))
    }

    /// Performs an [`Action`] on the [`Content`].
    pub fn perform(&mut self, action: Action) {
        let internal = self.0.get_mut();

        if matches!(action, Action::Focus) {
            internal.pending_focus = true;
        }

        internal.editor.perform(action);
    }

    /// Moves the current cursor to reflect the given one.
    pub fn move_to(&mut self, cursor: Cursor) {
        let internal = self.0.get_mut();

        internal.editor.move_to(cursor);
    }

    /// Returns the current cursor position of the [`Content`].
    pub fn cursor(&self) -> Cursor {
        self.0.borrow().editor.cursor()
    }

    /// Returns the amount of lines of the [`Content`].
    pub fn line_count(&self) -> usize {
        self.0.borrow().editor.line_count()
    }

    /// Returns how many lines the text of the [`Content`] takes when wrapped at
    /// `width`, as a [`TextEditor`] with that text width, font, size, line height
    /// and wrapping lays it out.
    ///
    /// The lines stay laid out for that [`TextEditor`], so a view can size it
    /// from its text without shaping the text twice.
    ///
    /// Pass the same values the [`TextEditor`] uses: with a different font, size,
    /// line height or wrapping, the count and the layout each reshape the whole text
    /// every frame. Without `font` a [`TextEditor`] uses the renderer's default
    /// font, which a view cannot read, so set it on both.
    pub fn visual_line_count(
        &self,
        width: f32,
        font: R::Font,
        size: impl Into<Pixels>,
        line_height: impl Into<LineHeight>,
        wrapping: Wrapping,
    ) -> usize {
        self.0.borrow_mut().editor.visual_line_count(
            width,
            font,
            size.into(),
            line_height.into(),
            wrapping,
        )
    }

    /// Returns the text of the line at the given index, if it exists.
    pub fn line(&self, index: usize) -> Option<Line<'_>> {
        let internal = self.0.borrow();
        let line = internal.editor.line(index)?;

        Some(Line {
            text: Cow::Owned(line.text.into_owned()),
            ending: line.ending,
        })
    }

    /// Returns an iterator of the text of the lines in the [`Content`].
    pub fn lines(&self) -> impl Iterator<Item = Line<'_>> {
        (0..)
            .map(|i| self.line(i))
            .take_while(Option::is_some)
            .flatten()
    }

    /// Returns the text of the [`Content`].
    pub fn text(&self) -> String {
        join_lines(self.lines(), None)
    }

    /// Returns the text of the [`Content`] with what an input method is
    /// still composing at the cursor: the editor draws it, but it is not
    /// part of the [`Content`] until the input method commits it. A screen
    /// reader reads this.
    pub fn text_with_preedit(&self, preedit: Option<&str>) -> String {
        let preedit = preedit.filter(|preedit| !preedit.is_empty());

        join_lines(self.lines(), preedit.map(|p| (self.cursor().position, p)))
    }

    /// Returns the selected text of the [`Content`].
    pub fn selection(&self) -> Option<String> {
        self.0.borrow().editor.copy()
    }

    /// Returns the box the selection occupies, in the TEXT's own coordinates
    /// — the widget's bounds shrunk by its padding — or `None` when nothing
    /// is selected.
    ///
    /// The editor is the only thing that knows where a selection landed: it
    /// wraps, it scrolls, and a caller counting characters cannot see either.
    /// A surface anchored to the selection — a comment bubble hanging under
    /// the words it is about — needs this and has no other way to it.
    pub fn selection_bounds(&self) -> Option<Rectangle> {
        match self.0.borrow().editor.selection() {
            Selection::Caret(_) => None,
            Selection::Range(regions) => regions
                .into_iter()
                .reduce(|whole, region| whole.union(&region)),
        }
    }

    /// Returns the kind of [`LineEnding`] used for separating lines in the [`Content`].
    pub fn line_ending(&self) -> Option<LineEnding> {
        Some(self.line(0)?.ending)
    }

    /// Returns whether or not the the [`Content`] is empty.
    pub fn is_empty(&self) -> bool {
        self.0.borrow().editor.is_empty()
    }

    /// Takes the pending focus flag, returning true if focus was requested.
    ///
    /// This is used internally by the widget to check if `Action::Focus` was called.
    pub(crate) fn take_pending_focus(&self) -> bool {
        // Use try_borrow_mut to avoid panic if RefCell is already borrowed
        // (can happen during nested widget update cycles)
        if let Ok(mut internal) = self.0.try_borrow_mut() {
            let was_pending = internal.pending_focus;
            internal.pending_focus = false;
            was_pending
        } else {
            false
        }
    }
}

impl<Renderer> Clone for Content<Renderer>
where
    Renderer: text::Renderer,
{
    fn clone(&self) -> Self {
        Self::with_text(&self.text())
    }
}

impl<Renderer> Default for Content<Renderer>
where
    Renderer: text::Renderer,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<Renderer> fmt::Debug for Content<Renderer>
where
    Renderer: text::Renderer,
    Renderer::Editor: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let internal = self.0.borrow();

        f.debug_struct("Content")
            .field("editor", &internal.editor)
            .finish()
    }
}

/// The state of a [`TextEditor`].
#[derive(Debug)]
pub struct State<Highlighter: text::Highlighter> {
    focus: Option<Focus>,
    preedit: Option<input_method::Preedit>,
    last_click: Option<mouse::Click>,
    drag_click: Option<mouse::click::Kind>,
    drag: drag::Gesture,
    touch: touch_selection::Touch,
    partial_scroll: f32,
    latch: mouse::ScrollLatch,
    keyboard_modifiers: keyboard::Modifiers,
    last_theme: RefCell<Option<String>>,
    highlighter: RefCell<Highlighter>,
    highlighter_settings: Highlighter::Settings,
    highlighter_format_address: usize,
    /// Whether text will be selected once the app performs the actions of the keys pressed
    /// since the last view, all of which may come before it performs the first.
    has_selection: Option<bool>,
    eased: Eased<Style>,
    /// The text last published as the primary selection.
    primary: Option<String>,
}

#[derive(Debug, Clone)]
struct Focus {
    updated_at: Instant,
    now: Instant,
    is_window_focused: bool,
}

impl Focus {
    const CURSOR_BLINK_INTERVAL_MILLIS: u128 = 500;

    fn now() -> Self {
        let now = Instant::now();

        Self {
            updated_at: now,
            now,
            is_window_focused: true,
        }
    }

    fn is_cursor_visible(&self) -> bool {
        self.is_window_focused
            && ((self.now - self.updated_at).as_millis() / Self::CURSOR_BLINK_INTERVAL_MILLIS)
                .is_multiple_of(2)
    }
}

impl<Highlighter: text::Highlighter> State<Highlighter> {
    /// Returns whether the [`TextEditor`] is currently focused or not.
    pub fn is_focused(&self) -> bool {
        self.focus.is_some()
    }
}

impl<Highlighter: text::Highlighter> operation::Focusable for State<Highlighter> {
    fn is_focused(&self) -> bool {
        self.focus.is_some()
    }

    fn focus(&mut self) {
        self.focus = Some(Focus::now());
    }

    fn unfocus(&mut self) {
        self.focus = None;
    }
}

impl<Highlighter, Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for TextEditor<'_, Highlighter, Message, Theme, Renderer>
where
    Highlighter: text::Highlighter,
    Theme: Catalog,
    Renderer: text::Renderer,
{
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State<Highlighter>>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State {
            focus: None,
            preedit: None,
            last_click: None,
            drag_click: None,
            drag: drag::Gesture::default(),
            touch: touch_selection::Touch::default(),
            partial_scroll: 0.0,
            latch: mouse::ScrollLatch::default(),
            keyboard_modifiers: keyboard::Modifiers::default(),
            last_theme: RefCell::default(),
            highlighter: RefCell::new(Highlighter::new(&self.highlighter_settings)),
            highlighter_settings: self.highlighter_settings.clone(),
            highlighter_format_address: self.highlighter_format as usize,
            has_selection: None,
            eased: Eased::default(),
            primary: None,
        })
    }

    fn diff(&self, tree: &mut widget::Tree) {
        let state = tree.state.downcast_mut::<State<Highlighter>>();

        state.has_selection = None;
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: self.width,
            height: self.height,
        }
    }

    fn layout(
        &mut self,
        tree: &mut widget::Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> iced_renderer::core::layout::Node {
        let mut internal = self.content.0.borrow_mut();
        let state = tree.state.downcast_mut::<State<Highlighter>>();

        if state.highlighter_format_address != self.highlighter_format as usize {
            state.highlighter.borrow_mut().change_line(0);

            state.highlighter_format_address = self.highlighter_format as usize;
        }

        if state.highlighter_settings != self.highlighter_settings {
            state
                .highlighter
                .borrow_mut()
                .update(&self.highlighter_settings);

            state.highlighter_settings = self.highlighter_settings.clone();
        }

        let limits = limits
            .width(self.width)
            .height(self.height)
            .min_height(self.min_height)
            .max_height(self.max_height);

        internal.editor.set_letter_spacing(self.letter_spacing);
        internal.editor.update(
            limits.shrink(self.padding).max(),
            self.font.unwrap_or_else(|| renderer.default_font()),
            self.text_size.unwrap_or_else(|| renderer.default_size()),
            self.line_height,
            self.wrapping,
            renderer.scale_factor(),
            state.highlighter.borrow_mut().deref_mut(),
        );

        match self.height {
            Length::Fill | Length::FillPortion(_) | Length::Fixed(_) | Length::Spacer => {
                layout::Node::new(limits.max())
            }
            Length::Shrink => {
                let min_bounds = internal.editor.min_bounds();

                layout::Node::new(
                    limits
                        .height(min_bounds.height)
                        .max()
                        .expand(Size::new(0.0, self.padding.y())),
                )
            }
        }
    }

    fn update(
        &mut self,
        tree: &mut widget::Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let Some(on_edit) = self.on_edit.as_ref() else {
            return;
        };

        let state = tree.state.downcast_mut::<State<Highlighter>>();

        // Check if focus was requested via Action::Focus
        if self.content.take_pending_focus() && state.focus.is_none() {
            state.focus = Some(Focus::now());
            shell.request_redraw();
        }

        if crate::text_input::ends_selection(event) {
            let selected = state.focus.as_ref().and_then(|_| self.content.selection());

            if let Some(text) = crate::text_input::publish_primary(&mut state.primary, selected) {
                shell.write_primary(text);
            }
        }

        state.latch.hear(event);

        let is_redraw = matches!(event, Event::Window(window::Event::RedrawRequested(_now)),);

        match event {
            Event::Window(window::Event::Unfocused) => {
                if let Some(focus) = &mut state.focus {
                    focus.is_window_focused = false;
                }
            }
            Event::Window(window::Event::Focused) => {
                if let Some(focus) = &mut state.focus {
                    focus.is_window_focused = true;
                    focus.updated_at = Instant::now();

                    shell.request_redraw();
                }
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                if let Some(focus) = &mut state.focus
                    && focus.is_window_focused
                    && !touch_selection::platform_draws()
                {
                    focus.now = *now;

                    let millis_until_redraw = Focus::CURSOR_BLINK_INTERVAL_MILLIS
                        - (focus.now - focus.updated_at).as_millis()
                            % Focus::CURSOR_BLINK_INTERVAL_MILLIS;

                    shell.request_redraw_at(
                        focus.now + Duration::from_millis(millis_until_redraw as u64),
                    );
                }

                let outcome = state.touch.held(*now, state.focus.is_some());
                self.apply_touch(state, outcome, renderer, shell);

                if let Some(at) = state.touch.wake(*now) {
                    shell.request_redraw_at(at);
                }
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.keyboard_modifiers = *modifiers;
            }
            // Typing hides the handles and the menu.
            Event::Keyboard(keyboard::Event::KeyPressed { .. })
            | Event::InputMethod(
                input_method::Event::Commit(_) | input_method::Event::DeleteSurrounding { .. },
            ) => {
                state.touch.hide();
            }
            Event::Clipboard(clipboard::Event::Read(Ok(content))) => {
                if let clipboard::Content::Text(text) = content.as_ref()
                    && let Some(focus) = &mut state.focus
                    && focus.is_window_focused
                {
                    shell.publish(on_edit(Action::Edit(Edit::Paste(Arc::new(text.clone())))));
                }
            }
            _ => {}
        }

        // Fingers select as on phones; see `touch_selection`.
        let is_touch = if let Event::Touch(event) = event {
            self.update_touch(state, event, layout.bounds(), cursor, renderer, shell);
            true
        } else {
            false
        };

        if !is_touch && self.drag_selection(state, event, layout.bounds(), cursor, viewport, shell)
        {
            return;
        }

        // A press that another widget took, such as an open list, is not for the editor.
        let is_taken = shell.is_event_captured()
            && matches!(
                event,
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            )
            && cursor.is_over(layout.bounds());

        if let Some(update) = (!is_touch && !is_taken)
            .then(|| {
                Update::from_event(
                    event,
                    state,
                    layout.bounds(),
                    self.padding,
                    cursor,
                    self.key_binding.as_deref(),
                )
            })
            .flatten()
        {
            match update {
                Update::Click(click)
                    if matches!(event, Event::Mouse(_))
                        && click.kind() == mouse::click::Kind::Single
                        && state.drag.press(
                            click.position(),
                            drag::is_on(
                                &self.content.0.borrow().editor.selection(),
                                click.position(),
                            ),
                        ) =>
                {
                    // Held on the selection: a drag of it, or the click it
                    // was, once let go.
                    state.focus = Some(Focus::now());
                    state.last_click = Some(click);
                    state.drag_click = None;
                    shell.capture_event();
                }
                Update::Click(click) => {
                    let action = match click.kind() {
                        mouse::click::Kind::Single => Action::Click(click.position()),
                        mouse::click::Kind::Double => Action::SelectWord,
                        mouse::click::Kind::Triple => Action::SelectLine,
                    };

                    state.focus = Some(Focus::now());
                    state.last_click = Some(click);
                    state.drag_click = Some(click.kind());

                    shell.publish(on_edit(action));
                    shell.capture_event();
                }
                Update::Drag(position) => {
                    shell.publish(on_edit(Action::Drag(position)));
                }
                Update::Release => {
                    state.drag_click = None;
                }
                Update::Scroll(turned) => {
                    let bounds = layout.bounds();
                    let lines = turned.y;
                    let can_scroll = {
                        let editor = &self.content.0.borrow().editor;

                        editor.bounds().height < i32::MAX as f32 && editor.can_scroll(lines)
                    };

                    if !state.latch.holds(cursor, bounds, Instant::now()) {
                        if !cursor.is_over(bounds)
                            || shell.is_event_captured()
                            || !state.latch.begins(turned, [false, can_scroll])
                        {
                            return;
                        }

                        state.latch.take();
                    }

                    // The rest of a scroll that ran out of text does not move the page.
                    shell.capture_event();

                    if !can_scroll {
                        return;
                    }

                    let lines = lines + state.partial_scroll;
                    state.partial_scroll = lines.fract();

                    shell.publish(on_edit(Action::Scroll {
                        lines: lines as i32,
                    }));
                }
                Update::InputMethod(update) => match update {
                    Ime::Toggle(is_open) => {
                        state.preedit = is_open.then(input_method::Preedit::new);

                        shell.request_redraw();
                    }
                    Ime::Preedit { content, selection } => {
                        state.preedit = Some(input_method::Preedit {
                            content,
                            selection,
                            text_size: self.text_size,
                        });

                        shell.request_redraw();
                    }
                    Ime::Commit(text) => {
                        shell.publish(on_edit(Action::Edit(Edit::Paste(Arc::new(text)))));
                    }
                    Ime::DeleteSurrounding { before, after } => {
                        shell.publish(on_edit(Action::Edit(Edit::DeleteSurrounding {
                            before,
                            after,
                        })));
                    }
                    Ime::Select { cursor, anchor } => {
                        let editor = &self.content.0.borrow().editor;

                        // The surrounding text is all of it, or the cursor's line.
                        let (cursor, anchor) = if touch_selection::SYSTEM {
                            (
                                position_at_byte(editor, cursor),
                                position_at_byte(editor, anchor),
                            )
                        } else {
                            let line = editor.cursor().position.line;
                            let at = |column| text::editor::Position { line, column };

                            (at(cursor), at(anchor))
                        };

                        shell.publish(on_edit(Action::SelectRange { cursor, anchor }));
                    }
                },
                Update::Binding(binding) => {
                    fn apply_binding<H: text::Highlighter, R: text::Renderer, Message>(
                        binding: Binding<Message>,
                        content: &Content<R>,
                        state: &mut State<H>,
                        on_edit: &dyn Fn(Action) -> Message,
                        by_word: bool,
                        shell: &mut Shell<'_, Message>,
                    ) {
                        let has_selection = state
                            .has_selection
                            .unwrap_or_else(|| content.cursor().selection.is_some());

                        let mut publish = |action| {
                            state.has_selection = match action {
                                Action::Move(_) | Action::Edit(_) => Some(false),
                                Action::Select(_)
                                | Action::SelectWord
                                | Action::SelectLine
                                | Action::SelectAll => Some(true),
                                _ => state.has_selection,
                            };

                            shell.publish(on_edit(action));
                        };

                        match binding {
                            Binding::Unfocus => {
                                state.focus = None;
                                state.drag_click = None;
                            }
                            Binding::Copy => {
                                if let Some(selection) = content.selection() {
                                    shell.write_clipboard(clipboard::Content::Text(selection));
                                }
                            }
                            Binding::Cut => {
                                if let Some(selection) = content.selection() {
                                    shell.write_clipboard(clipboard::Content::Text(selection));
                                    shell.publish(on_edit(Action::Edit(Edit::Delete)));
                                }
                            }
                            Binding::Paste => {
                                // TODO: Debounce (?)
                                shell.read_clipboard(clipboard::Kind::Text);
                            }
                            Binding::Undo => {
                                publish(Action::Edit(Edit::Undo));
                            }
                            Binding::Redo => {
                                publish(Action::Edit(Edit::Redo));
                            }
                            Binding::Move(motion) => {
                                publish(Action::Move(motion));
                            }
                            Binding::Select(motion) => {
                                publish(Action::Select(motion));
                            }
                            Binding::SelectWord => {
                                publish(Action::SelectWord);
                            }
                            Binding::SelectLine => {
                                publish(Action::SelectLine);
                            }
                            Binding::SelectAll => {
                                publish(Action::SelectAll);
                            }
                            Binding::Insert(c) => {
                                publish(Action::Edit(Edit::Insert(c)));
                            }
                            Binding::Enter => {
                                publish(Action::Edit(Edit::Enter));
                            }
                            Binding::Backspace => {
                                if by_word && !has_selection {
                                    publish(Action::Select(Motion::PreviousWord));
                                }

                                publish(Action::Edit(Edit::Backspace));
                            }
                            Binding::Delete => {
                                if by_word && !has_selection {
                                    publish(Action::Select(Motion::NextWord));
                                }

                                publish(Action::Edit(Edit::Delete));
                            }
                            Binding::Sequence(sequence) => {
                                for binding in sequence {
                                    apply_binding(binding, content, state, on_edit, by_word, shell);
                                }
                            }
                            Binding::Custom(message) => {
                                shell.publish(message);
                            }
                        }
                    }

                    let by_word = matches!(
                        event,
                        Event::Keyboard(keyboard::Event::KeyPressed { modifiers, .. })
                            if modifiers.jump()
                    );

                    if !matches!(binding, Binding::Unfocus) {
                        shell.capture_event();
                    }

                    apply_binding(binding, self.content, state, on_edit, by_word, shell);

                    if let Some(focus) = &mut state.focus {
                        focus.updated_at = Instant::now();
                    }
                }
            }
        }

        let status = {
            let is_disabled = self.on_edit.is_none();
            let is_hovered = cursor.is_over(layout.bounds());

            if is_disabled {
                Status::Disabled
            } else if state.focus.is_some() {
                Status::Focused { is_hovered }
            } else if is_hovered {
                Status::Hovered
            } else {
                Status::Active
            }
        };

        let is_easing = state.eased.observe(status, self.motion);

        if is_redraw {
            if is_easing {
                shell.request_redraw();
            }

            self.last_status = Some(status);

            shell.request_input_method(&self.input_method(state, renderer, layout));
        } else if self
            .last_status
            .is_some_and(|last_status| status != last_status)
        {
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        tree: &widget::Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _defaults: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();

        let mut internal = self.content.0.borrow_mut();
        let state = tree.state.downcast_ref::<State<Highlighter>>();

        let font = self.font.unwrap_or_else(|| renderer.default_font());

        let theme_name = theme.name();

        if state
            .last_theme
            .borrow()
            .as_ref()
            .is_none_or(|last_theme| last_theme != theme_name)
        {
            state.highlighter.borrow_mut().change_line(0);
            let _ = state.last_theme.borrow_mut().replace(theme_name.to_owned());
        }

        internal.editor.highlight(
            font,
            state.highlighter.borrow_mut().deref_mut(),
            |highlight| (self.highlighter_format)(highlight, theme),
        );

        let status = self.last_status.unwrap_or(Status::Active);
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

        let text_bounds = bounds.shrink(self.padding);

        // Extend clip bounds slightly to account for glyph overhang - some characters
        // can extend past their advance width and below the baseline (descenders)
        let text_size = self.text_size.unwrap_or_else(|| renderer.default_size());
        let glyph_overhang = f32::from(text_size) * 0.15;
        let descender_overhang = f32::from(text_size) * 0.25;
        let clip_bounds = Rectangle {
            width: text_bounds.width + glyph_overhang,
            height: text_bounds.height + descender_overhang,
            ..text_bounds
        };

        // Text being composed with an input method stands in for the placeholder.
        let composing = state
            .preedit
            .as_ref()
            .is_some_and(|preedit| !preedit.content.is_empty());

        if internal.editor.is_empty() && !composing {
            if let Some(placeholder) = self.placeholder.clone() {
                renderer.fill_text(
                    Text {
                        content: placeholder.into_owned(),
                        bounds: text_bounds.size(),
                        size: text_size,
                        line_height: self.line_height,
                        font,
                        align_x: text::Alignment::Default,
                        align_y: alignment::Vertical::Top,
                        shaping: text::Shaping::Advanced,
                        wrapping: self.wrapping,
                        ellipsis: text::Ellipsis::None,
                        hint_factor: renderer.scale_factor(),
                        letter_spacing: self.letter_spacing.map(|p| p.0),
                    },
                    text_bounds.position(),
                    style.placeholder,
                    clip_bounds,
                );
            }
        } else {
            renderer.fill_editor(
                &internal.editor,
                text_bounds.position(),
                style.value,
                clip_bounds,
            );
        }

        let translation = text_bounds.position() - Point::ORIGIN;

        if let Some(focus) = state.focus.as_ref() {
            let selection = internal.editor.selection();

            renderer.place_input(
                input_method::Place {
                    cursor: self.cursor_area(&selection, text_bounds, renderer),
                    text: text_bounds,
                    visible: text_bounds,
                    field: layout.bounds(),
                    touch: touch_selection::touch_area(layout.bounds()),
                    tint: touch_selection::tint(style.caret, style.selection),
                }
                .clip(*viewport),
            );

            match selection {
                _ if touch_selection::platform_draws() => {}
                Selection::Caret(position) if focus.is_cursor_visible() => {
                    let cursor = Rectangle::new(
                        position + translation,
                        Size::new(
                            if renderer::CRISP {
                                (1.0 / renderer.scale_factor().unwrap_or(1.0)).max(1.0)
                            } else {
                                1.0
                            },
                            self.line_height
                                .to_absolute(
                                    self.text_size.unwrap_or_else(|| renderer.default_size()),
                                )
                                .into(),
                        ),
                    );

                    if let Some(clipped_cursor) = text_bounds.intersection(&cursor) {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: clipped_cursor,
                                ..renderer::Quad::default()
                            },
                            style.caret.unwrap_or(style.value),
                        );
                    }
                }
                Selection::Range(ranges) => {
                    for range in ranges
                        .into_iter()
                        .filter_map(|range| text_bounds.intersection(&(range + translation)))
                    {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: range.round(),
                                ..renderer::Quad::default()
                            },
                            style.selection,
                        );
                    }
                }
                Selection::Caret(_) => {
                    // Drawing an empty quad helps some renderers to track the damage of the blinking cursor
                    renderer.fill_quad(renderer::Quad::default(), Color::TRANSPARENT);
                }
            }
        }

        // Where carried text would land.
        if let Some(at) = state.drag.drop_point()
            && let Some(caret) = internal.editor.caret_at(at)
        {
            let caret = Rectangle::new(
                caret + translation,
                Size::new(
                    if renderer::CRISP {
                        (1.0 / renderer.scale_factor().unwrap_or(1.0)).max(1.0)
                    } else {
                        1.0
                    },
                    self.line_height.to_absolute(text_size).into(),
                ),
            );

            if let Some(caret) = text_bounds.intersection(&caret) {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: caret,
                        ..renderer::Quad::default()
                    },
                    style.caret.unwrap_or(style.value),
                );
            }
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut widget::Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let on_edit = self.on_edit.as_deref()?;
        let state = tree.state.downcast_mut::<State<Highlighter>>();
        if state.focus.is_none() || !state.touch.has_handles() {
            return None;
        }

        let text_bounds = (layout.bounds() + translation).shrink(self.padding);
        let clip = text_bounds.intersection(&(*viewport + translation))?;
        let text_size = self.text_size.unwrap_or_else(|| renderer.default_size());

        let class = &self.class;

        Some(overlay::Element::new(Box::new(touch_selection::Overlay {
            target: Box::new(TouchTarget {
                state,
                content: self.content,
                on_edit,
            }),
            colors: Box::new(move |theme: &Theme| {
                let style = theme.style(class, Status::Focused { is_hovered: false });
                (style.selection, style.value)
            }),
            origin: text_bounds.position() - Point::ORIGIN,
            clip,
            line_height: self.line_height.to_absolute(text_size).into(),
            font: self.font.unwrap_or_else(|| renderer.default_font()),
        })))
    }

    fn mouse_interaction(
        &self,
        tree: &widget::Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let is_disabled = self.on_edit.is_none();
        let state = tree.state.downcast_ref::<State<Highlighter>>();

        if state.focus.is_some() {
            touch_selection::probe(layout.bounds(), cursor);
        }

        if state.drag.drop_point().is_some() {
            mouse::Interaction::Grabbing
        } else if let Some(at) = cursor.position_in(layout.bounds()) {
            let at = at - Vector::new(self.padding.left, self.padding.top);

            if is_disabled {
                mouse::Interaction::NotAllowed
            } else if drag::is_on(&self.content.0.borrow().editor.selection(), at) {
                // Selected text is taken hold of, not typed into.
                mouse::Interaction::Idle
            } else {
                mouse::Interaction::Text
            }
        } else {
            mouse::Interaction::default()
        }
    }

    fn operate(
        &mut self,
        tree: &mut widget::Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        let state = tree.state.downcast_mut::<State<Highlighter>>();

        let label = self.placeholder.as_deref();
        let text = self.content.text_with_preedit(
            state
                .preedit
                .as_ref()
                .map(|preedit| preedit.content.as_str()),
        );

        operation.accessible(
            self.id.as_ref(),
            layout.bounds(),
            &Accessible {
                role: Role::MultilineTextInput,
                label,
                value: Some(Value::Text(&text)),
                disabled: self.on_edit.is_none(),
                ..Accessible::default()
            },
        );

        operation.focusable(self.id.as_ref(), layout.bounds(), state);

        // What it holds — or, empty, the placeholder it shows — so a test can
        // find the editor and read back what was typed into it.
        if self.content.is_empty() {
            if let Some(placeholder) = &self.placeholder {
                operation.text(self.id.as_ref(), layout.bounds(), placeholder);
            }
        } else {
            operation.text(self.id.as_ref(), layout.bounds(), &self.content.text());
        }
    }
}

/// The handles and the floating menu of a selection made by touch, drawn above
/// everything else so they can reach past the editor.
/// A text editor, as the touch selection overlay serves it.
struct TouchTarget<'a, Highlighter, Message, Renderer>
where
    Highlighter: text::Highlighter,
    Renderer: text::Renderer,
{
    state: &'a mut State<Highlighter>,
    content: &'a Content<Renderer>,
    on_edit: &'a dyn Fn(Action) -> Message,
}

impl<Highlighter, Message, Renderer> touch_selection::Target<Message>
    for TouchTarget<'_, Highlighter, Message, Renderer>
where
    Highlighter: text::Highlighter,
    Renderer: text::Renderer,
{
    fn touch(&self) -> &touch_selection::Touch {
        &self.state.touch
    }

    fn touch_mut(&mut self) -> &mut touch_selection::Touch {
        &mut self.state.touch
    }

    fn selection(&self) -> Selection {
        self.content.0.borrow().editor.selection()
    }

    fn request(&mut self, request: touch_selection::Request, shell: &mut Shell<'_, Message>) {
        use touch_selection::Request;

        match request {
            Request::Click(at) => shell.publish((self.on_edit)(Action::Click(at))),
            Request::Drag(at) => shell.publish((self.on_edit)(Action::Drag(at))),
            Request::SelectAll => shell.publish((self.on_edit)(Action::SelectAll)),
            Request::Cut | Request::Copy => {
                if let Some(selection) = self.content.selection() {
                    shell.write_clipboard(clipboard::Content::Text(selection));
                    if request == Request::Cut {
                        shell.publish((self.on_edit)(Action::Edit(Edit::Delete)));
                    }
                }
            }
            Request::Paste => shell.read_clipboard(clipboard::Kind::Text),
        }
    }
}

impl<'a, Highlighter, Message, Theme, Renderer>
    From<TextEditor<'a, Highlighter, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Highlighter: text::Highlighter,
    Message: 'a,
    Theme: Catalog + 'a,
    Renderer: text::Renderer,
{
    fn from(text_editor: TextEditor<'a, Highlighter, Message, Theme, Renderer>) -> Self {
        Self::new(text_editor)
    }
}

/// A binding to an action in the [`TextEditor`].
#[derive(Debug, Clone, PartialEq)]
pub enum Binding<Message> {
    /// Unfocus the [`TextEditor`].
    Unfocus,
    /// Copy the selection of the [`TextEditor`].
    Copy,
    /// Cut the selection of the [`TextEditor`].
    Cut,
    /// Paste the clipboard contents in the [`TextEditor`].
    Paste,
    /// Undo the last change.
    Undo,
    /// Redo the last undone change.
    Redo,
    /// Apply a [`Motion`].
    Move(Motion),
    /// Select text with a given [`Motion`].
    Select(Motion),
    /// Select the word at the current cursor.
    SelectWord,
    /// Select the line at the current cursor.
    SelectLine,
    /// Select the entire buffer.
    SelectAll,
    /// Insert the given character.
    Insert(char),
    /// Break the current line.
    Enter,
    /// Delete the previous character.
    Backspace,
    /// Delete the next character.
    Delete,
    /// A sequence of bindings to execute.
    Sequence(Vec<Self>),
    /// Produce the given message.
    Custom(Message),
}

/// A key press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyPress {
    /// The original key pressed without modifiers applied to it.
    ///
    /// You should use this key for combinations (e.g. Ctrl+C).
    pub key: keyboard::Key,
    /// The key pressed with modifiers applied to it.
    ///
    /// You should use this key for any single key bindings (e.g. motions).
    pub modified_key: keyboard::Key,
    /// The physical key pressed.
    ///
    /// You should use this key for layout-independent bindings.
    pub physical_key: keyboard::key::Physical,
    /// The state of the keyboard modifiers.
    pub modifiers: keyboard::Modifiers,
    /// The text produced by the key press.
    pub text: Option<SmolStr>,
    /// Whether the press is a repeat of a held key. A binding that acts, such
    /// as sending, should act once; typing and newlines repeat.
    pub repeat: bool,
    /// The current [`Status`] of the [`TextEditor`].
    pub status: Status,
}

impl<Message> Binding<Message> {
    /// Returns the default [`Binding`] for the given key press.
    pub fn from_key_press(event: KeyPress) -> Option<Self> {
        let KeyPress {
            key,
            modified_key,
            physical_key,
            modifiers,
            text,
            status,
            ..
        } = event;

        if !matches!(status, Status::Focused { .. }) {
            return None;
        }

        let combination = match key.to_latin(physical_key) {
            Some('c') if is_editing_shortcut(modifiers) => Some(Self::Copy),
            Some('x') if is_editing_shortcut(modifiers) => Some(Self::Cut),
            // `Shift` deliberately allowed: `Ctrl+Shift+V` means "paste as
            // plain text", which in an editor of plain text is a paste.
            Some('v') if modifiers.command() && !modifiers.alt() => Some(Self::Paste),
            Some('a') if is_editing_shortcut(modifiers) => Some(Self::SelectAll),
            Some('z') if is_editing_shortcut(modifiers) => Some(Self::Undo),
            Some('z') if modifiers.command() && modifiers.shift() => Some(Self::Redo),
            Some('y') if is_editing_shortcut(modifiers) => Some(Self::Redo),
            _ => match key {
                keyboard::Key::Named(key::Named::Undo) => Some(Self::Undo),
                keyboard::Key::Named(key::Named::Redo) => Some(Self::Redo),
                _ => None,
            },
        };

        if let Some(binding) = combination {
            return Some(binding);
        }

        #[cfg(target_os = "macos")]
        let modified_key = convert_macos_shortcut(&key, modifiers).unwrap_or(modified_key);

        match modified_key.as_ref() {
            keyboard::Key::Named(key::Named::Enter) => Some(Self::Enter),
            keyboard::Key::Named(key::Named::Backspace) => Some(Self::Backspace),
            keyboard::Key::Named(key::Named::Delete)
                if text.is_none() || text.as_deref() == Some("\u{7f}") =>
            {
                Some(Self::Delete)
            }
            keyboard::Key::Named(key::Named::Escape) => Some(Self::Unfocus),
            _ => {
                if let Some(text) = text {
                    let c = text.chars().find(|c| !c.is_control())?;

                    Some(Self::Insert(c))
                } else if let keyboard::Key::Named(named_key) = key.as_ref() {
                    let motion = motion(named_key)?;

                    let motion = if modifiers.macos_command() {
                        match motion {
                            Motion::Left => Motion::Home,
                            Motion::Right => Motion::End,
                            _ => motion,
                        }
                    } else {
                        motion
                    };

                    let motion = if modifiers.jump() {
                        motion.widen()
                    } else {
                        motion
                    };

                    Some(if modifiers.shift() {
                        Self::Select(motion)
                    } else {
                        Self::Move(motion)
                    })
                } else {
                    None
                }
            }
        }
    }
}

enum Update<Message> {
    Click(mouse::Click),
    Drag(Point),
    Release,
    /// The lines the wheel turned by, sideways and down.
    Scroll(Vector),
    InputMethod(Ime),
    Binding(Binding<Message>),
}

enum Ime {
    Toggle(bool),
    Preedit {
        content: String,
        selection: Option<ops::Range<usize>>,
    },
    Commit(String),
    DeleteSurrounding {
        before: usize,
        after: usize,
    },
    Select {
        cursor: usize,
        anchor: usize,
    },
}

impl<Message> Update<Message> {
    fn from_event<H: Highlighter>(
        event: &Event,
        state: &State<H>,
        bounds: Rectangle,
        padding: Padding,
        cursor: mouse::Cursor,
        key_binding: Option<&dyn Fn(KeyPress) -> Option<Binding<Message>>>,
    ) -> Option<Self> {
        let binding = |binding| Some(Update::Binding(binding));

        match event {
            Event::Mouse(event) => match event {
                mouse::Event::ButtonPressed(mouse::Button::Left) => {
                    if let Some(cursor_position) = cursor.position_in(bounds) {
                        let cursor_position =
                            cursor_position - Vector::new(padding.left, padding.top);

                        let click = mouse::Click::new(
                            cursor_position,
                            mouse::Button::Left,
                            state.last_click,
                        );

                        Some(Update::Click(click))
                    } else if state.focus.is_some() {
                        binding(Binding::Unfocus)
                    } else {
                        None
                    }
                }
                mouse::Event::ButtonReleased(mouse::Button::Left) => Some(Update::Release),
                mouse::Event::CursorMoved { .. } => match state.drag_click {
                    Some(mouse::click::Kind::Single) => {
                        let cursor_position = cursor.position()?;
                        let relative_position = Point::new(
                            (cursor_position.x - bounds.x).max(0.0).min(bounds.width),
                            (cursor_position.y - bounds.y).max(0.0).min(bounds.height),
                        ) - Vector::new(padding.left, padding.top);

                        Some(Update::Drag(relative_position))
                    }
                    _ => None,
                },
                mouse::Event::WheelScrolled { delta } => Some(Update::Scroll(match *delta {
                    // A high-resolution wheel sends fractions of a notch;
                    // `partial_scroll` carries what they add up to.
                    mouse::ScrollDelta::Lines { x, y } => {
                        // Shift turns a wheel sideways, which macOS does itself.
                        let is_sideways =
                            state.keyboard_modifiers.shift() && !cfg!(target_os = "macos");
                        let (x, y) = if is_sideways { (y, x) } else { (x, y) };

                        -Vector::new(x, y) * 4.0
                    }
                    mouse::ScrollDelta::Pixels { x, y } => -Vector::new(x, y) * 0.25,
                })),
                _ => None,
            },
            // A finger acts like the left mouse button, at its own position.
            Event::Touch(event) => match event {
                touch::Event::FingerPressed { position, .. } => {
                    if bounds.contains(*position) {
                        let click = mouse::Click::new(
                            *position
                                - Vector::new(bounds.x + padding.left, bounds.y + padding.top),
                            mouse::Button::Left,
                            state.last_click,
                        );

                        Some(Update::Click(click))
                    } else if state.focus.is_some() {
                        binding(Binding::Unfocus)
                    } else {
                        None
                    }
                }
                touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. } => {
                    Some(Update::Release)
                }
                touch::Event::FingerMoved { position, .. } => match state.drag_click {
                    Some(mouse::click::Kind::Single) => {
                        let relative_position = Point::new(
                            (position.x - bounds.x).max(0.0).min(bounds.width),
                            (position.y - bounds.y).max(0.0).min(bounds.height),
                        ) - Vector::new(padding.left, padding.top);

                        Some(Update::Drag(relative_position))
                    }
                    _ => None,
                },
            },
            Event::InputMethod(event) => match event {
                input_method::Event::Opened | input_method::Event::Closed => Some(
                    Update::InputMethod(Ime::Toggle(matches!(event, input_method::Event::Opened))),
                ),
                input_method::Event::Preedit(content, selection) if state.focus.is_some() => {
                    Some(Update::InputMethod(Ime::Preedit {
                        content: content.clone(),
                        selection: selection.clone(),
                    }))
                }
                input_method::Event::Commit(content) if state.focus.is_some() => {
                    Some(Update::InputMethod(Ime::Commit(content.clone())))
                }
                input_method::Event::DeleteSurrounding { before, after }
                    if state.focus.is_some() =>
                {
                    Some(Update::InputMethod(Ime::DeleteSurrounding {
                        before: *before,
                        after: *after,
                    }))
                }
                input_method::Event::Select { cursor, anchor } if state.focus.is_some() => {
                    Some(Update::InputMethod(Ime::Select {
                        cursor: *cursor,
                        anchor: *anchor,
                    }))
                }
                _ => None,
            },
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                physical_key,
                modifiers,
                text,
                repeat,
                ..
            }) => {
                let status = if state.focus.is_some() {
                    Status::Focused {
                        is_hovered: cursor.is_over(bounds),
                    }
                } else {
                    Status::Active
                };

                let key_press = KeyPress {
                    key: key.clone(),
                    modified_key: modified_key.clone(),
                    physical_key: *physical_key,
                    modifiers: *modifiers,
                    text: text.clone(),
                    repeat: *repeat,
                    status,
                };

                if let Some(key_binding) = key_binding {
                    key_binding(key_press)
                } else {
                    Binding::from_key_press(key_press)
                }
                .map(Self::Binding)
            }
            _ => None,
        }
    }
}

/// Whether these modifiers name an editing shortcut a focused editor owns.
///
/// The command key, and neither `Shift` nor `Alt`. See the note on the same
/// predicate in `text_input`: a chord that merely contains the command key
/// belongs to the window, not to the widget with the caret.
fn is_editing_shortcut(modifiers: keyboard::Modifiers) -> bool {
    modifiers.command() && !modifiers.shift() && !modifiers.alt()
}

fn motion(key: key::Named) -> Option<Motion> {
    match key {
        key::Named::ArrowLeft => Some(Motion::Left),
        key::Named::ArrowRight => Some(Motion::Right),
        key::Named::ArrowUp => Some(Motion::Up),
        key::Named::ArrowDown => Some(Motion::Down),
        key::Named::Home => Some(Motion::Home),
        key::Named::End => Some(Motion::End),
        key::Named::PageUp => Some(Motion::PageUp),
        key::Named::PageDown => Some(Motion::PageDown),
        _ => None,
    }
}

impl transition::Look for Style {
    type Status = Status;

    fn between(from: &Self, to: &Self, amount: f32, fill: f32) -> Self {
        Self {
            background: from.background.lerp(to.background, fill),
            border: from.border.lerp(to.border, amount),
            outline: Outline::lerp_maybe(from.outline, to.outline, amount),
            placeholder: from.placeholder.lerp_premultiplied(to.placeholder, fill),
            value: from.value.lerp_premultiplied(to.value, fill),
            selection: from.selection.lerp_premultiplied(to.selection, fill),
            caret: Color::lerp_maybe(from.caret, to.caret, fill),
        }
    }
}

/// The possible status of a [`TextEditor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The [`TextEditor`] can be interacted with.
    Active,
    /// The [`TextEditor`] is being hovered.
    Hovered,
    /// The [`TextEditor`] is focused.
    Focused {
        /// Whether the [`TextEditor`] is hovered, while focused.
        is_hovered: bool,
    },
    /// The [`TextEditor`] cannot be interacted with.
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
    /// The [`Color`] of the placeholder of the text input.
    pub placeholder: Color,
    /// The [`Color`] of the value of the text input.
    pub value: Color,
    /// The [`Color`] of the selection of the text input.
    pub selection: Color,
    /// The [`Color`] of the caret. Falls back to `value` when `None`.
    pub caret: Option<Color>,
}

/// The theme catalog of a [`TextEditor`].
pub trait Catalog: theme::Base {
    /// The item class of the [`Catalog`].
    type Class<'a>;

    /// The default class produced by the [`Catalog`].
    fn default<'a>() -> Self::Class<'a>;

    /// The [`Style`] of a class with the given status.
    fn style(&self, class: &Self::Class<'_>, status: Status) -> Style;
}

/// A styling function for a [`TextEditor`].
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

/// The default style of a [`TextEditor`].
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
        placeholder: palette.secondary.base.color,
        value: palette.background.base.text,
        selection: palette.primary.weak.color,
        caret: None,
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

#[cfg(target_os = "macos")]
pub(crate) fn convert_macos_shortcut(
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
) -> Option<keyboard::Key> {
    if modifiers != keyboard::Modifiers::CTRL {
        return None;
    }

    let key = match key.as_ref() {
        keyboard::Key::Character("b") => key::Named::ArrowLeft,
        keyboard::Key::Character("f") => key::Named::ArrowRight,
        keyboard::Key::Character("a") => key::Named::Home,
        keyboard::Key::Character("e") => key::Named::End,
        keyboard::Key::Character("h") => key::Named::Backspace,
        keyboard::Key::Character("d") => key::Named::Delete,
        _ => return None,
    };

    Some(keyboard::Key::Named(key))
}

/// Joins lines into one text, with `composing` (where the cursor is, and
/// what an input method is composing there) inserted.
fn join_lines<'a>(
    lines: impl Iterator<Item = Line<'a>>,
    composing: Option<(Position, &str)>,
) -> String {
    let mut contents = String::new();
    let mut lines = lines.enumerate().peekable();

    while let Some((i, line)) = lines.next() {
        match composing {
            Some((at, preedit)) if at.line == i => {
                let mut column = at.column.min(line.text.len());
                while !line.text.is_char_boundary(column) {
                    column -= 1;
                }
                contents.push_str(&line.text[..column]);
                contents.push_str(preedit);
                contents.push_str(&line.text[column..]);
            }
            _ => contents.push_str(&line.text),
        }

        if lines.peek().is_some() {
            contents.push_str(if line.ending == LineEnding::None {
                LineEnding::default().as_str()
            } else {
                line.ending.as_str()
            });
        }
    }

    contents
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::text::editor::{Cursor, Position};
    use crate::graphics::text::Editor;

    fn at(line: usize, column: usize) -> Position {
        Position { line, column }
    }

    fn around(text: &str, cursor: usize, anchor: usize) -> Option<input_method::Surrounding> {
        Some(input_method::Surrounding {
            text: text.to_owned(),
            cursor,
            anchor,
            ..input_method::Surrounding::default()
        })
    }

    #[test]
    fn a_platform_that_selects_is_told_all_the_text_and_where_each_char_is() {
        let mut editor = Editor::with_text("Dear Sam,\nFind\ncafé");
        editor.move_to(Cursor {
            position: at(2, 5),
            selection: Some(at(0, 5)),
        });

        let surrounding = whole_surrounding(
            &editor,
            Rectangle::new(Point::new(10.0, 20.0), Size::new(100.0, 50.0)),
        )
        .expect("surrounding text");

        assert_eq!(surrounding.text, "Dear Sam,\nFind\ncafé");
        assert_eq!(surrounding.cursor, 20);
        assert_eq!(surrounding.anchor, 5);
        assert_eq!(position_at_byte(&editor, 20), at(2, 5));
        assert_eq!(position_at_byte(&editor, 5), at(0, 5));
        assert_eq!(position_at_byte(&editor, 14), at(1, 4));
        assert_eq!(position_at_byte(&editor, 15), at(2, 0));
        assert_eq!(position_at_byte(&editor, 99), at(2, 5));

        // Laid out or not, there is a box for each char and one for the end, from the text's
        // top left.
        if let Some(layout) = surrounding.layout {
            assert_eq!(layout.boxes.len(), surrounding.text.chars().count() + 1);
            assert!(layout.boxes.iter().all(|b| b.x >= 10.0 && b.y >= 20.0));
        }
    }

    #[test]
    fn what_is_being_composed_is_part_of_the_value_read() {
        let lines = |text: &'static str| {
            text.split('\n').map(|text| Line {
                text: text.into(),
                ending: LineEnding::Lf,
            })
        };

        assert_eq!(join_lines(lines("h"), Some((at(0, 1), "el"))), "hel");
        assert_eq!(
            join_lines(lines("Dear\ncafé"), Some((at(1, 3), "x"))),
            "Dear\ncafxé"
        );
        // Inside a character, the insertion backs up to its start.
        assert_eq!(join_lines(lines("é"), Some((at(0, 1), "x"))), "xé");
        assert_eq!(join_lines(lines("a\nb"), None), "a\nb");
    }

    #[test]
    fn the_input_method_is_told_the_line_around_the_cursor() {
        let mut editor = Editor::with_text("Dear Sam,\nFind\ncafé au lait");
        editor.move_to(Cursor {
            position: at(1, 4),
            selection: None,
        });
        assert_eq!(surrounding(&editor), around("Find", 4, 4));

        // Byte offsets, with the selection kept to the cursor's line.
        editor.move_to(Cursor {
            position: at(2, 5),
            selection: Some(at(2, 3)),
        });
        assert_eq!(surrounding(&editor), around("café au lait", 5, 3));
        editor.move_to(Cursor {
            position: at(1, 2),
            selection: Some(at(0, 4)),
        });
        assert_eq!(surrounding(&editor), around("Find", 2, 0));
        editor.move_to(Cursor {
            position: at(1, 2),
            selection: Some(at(2, 1)),
        });
        assert_eq!(surrounding(&editor), around("Find", 2, 4));
    }
}
