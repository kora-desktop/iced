//! Listen to input method events.
use crate::{Pixels, Rectangle, Vector};

use std::ops::Range;

/// The input method strategy of a widget.
#[derive(Debug, Clone, PartialEq)]
pub enum InputMethod<T = String> {
    /// Input method is disabled.
    Disabled,
    /// Input method is enabled.
    Enabled {
        /// The area of the cursor of the input method.
        ///
        /// This area should not be covered.
        cursor: Rectangle,
        /// The [`Purpose`] of the input method.
        purpose: Purpose,
        /// The preedit to overlay on top of the input method dialog, if needed.
        ///
        /// Ideally, your widget will show pre-edits on-the-spot; but, since that can
        /// be tricky, you can instead provide the current pre-edit here and the
        /// runtime will display it as an overlay (i.e. "Over-the-spot IME").
        preedit: Option<Preedit<T>>,
        /// The text around the cursor, so the input method can fit what it
        /// inserts to it: a space after a word, a capital letter only where a
        /// sentence starts.
        ///
        /// Always `None` for a [`Purpose::Secure`] input, which never shares its text.
        surrounding: Option<Surrounding>,
    },
}

/// The text around the cursor of an [`InputMethod`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Surrounding {
    /// The text of the input, or of the lines around the cursor; never a pre-edit.
    pub text: String,
    /// The byte offset of the cursor in `text`.
    pub cursor: usize,
    /// The byte offset in `text` of the other end of the selection, or `cursor`
    /// when nothing is selected.
    pub anchor: usize,
    /// Where `text` is drawn, for platforms that select text themselves (iOS): their
    /// handles, magnifier and edit menu then work on it. `None` leaves selecting to the
    /// widget.
    pub layout: Option<TextLayout>,
}

/// Where an input draws the text of its [`Surrounding`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextLayout {
    /// The part of the window that shows the text.
    pub area: Rectangle,
    /// The box of each `char` of the text, in order, followed by the caret after the last
    /// one. A line break's box is the caret at the end of its line; a char out of sight may
    /// have an empty box at the edge of `area`.
    pub boxes: Vec<Rectangle>,
}

impl TextLayout {
    /// Moves the layout by `offset`.
    pub fn translate(&mut self, offset: Vector) {
        self.area = self.area + offset;

        for b in &mut self.boxes {
            *b = *b + offset;
        }
    }
}

/// The pre-edit of an [`InputMethod`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Preedit<T = String> {
    /// The current content.
    pub content: T,
    /// The selected range of the content.
    pub selection: Option<Range<usize>>,
    /// The text size of the content.
    pub text_size: Option<Pixels>,
}

impl<T> Preedit<T> {
    /// Creates a new empty [`Preedit`].
    pub fn new() -> Self
    where
        T: Default,
    {
        Self::default()
    }

    /// Turns a [`Preedit`] into its owned version.
    pub fn to_owned(&self) -> Preedit
    where
        T: AsRef<str>,
    {
        Preedit {
            content: self.content.as_ref().to_owned(),
            selection: self.selection.clone(),
            text_size: self.text_size,
        }
    }
}

impl Preedit {
    /// Borrows the contents of a [`Preedit`].
    pub fn as_ref(&self) -> Preedit<&str> {
        Preedit {
            content: &self.content,
            selection: self.selection.clone(),
            text_size: self.text_size,
        }
    }
}

/// The purpose of an [`InputMethod`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Purpose {
    /// No special hints for the IME (default).
    #[default]
    Normal,
    /// The IME is used for secure input (e.g. passwords).
    Secure,
    /// The IME is used to input into a terminal.
    ///
    /// For example, that could alter OSK on Wayland to show extra buttons.
    Terminal,
    /// The IME is used to input an email address: an OSK can show `@` and `.`.
    Email,
    /// The IME is used to input a web address.
    Url,
    /// The IME is used to input a number, which may have a sign and a decimal point.
    Number,
    /// The IME is used to input digits only, such as a code.
    Digits,
    /// The IME is used to input a phone number.
    Phone,
}

impl InputMethod {
    /// Merges two [`InputMethod`] strategies, prioritizing the first one when both open:
    /// ```
    /// # use iced_core::input_method::{InputMethod, Purpose, Preedit, Surrounding};
    /// # use iced_core::{Point, Rectangle, Size};
    ///
    /// let open = InputMethod::Enabled {
    ///     cursor: Rectangle::new(Point::ORIGIN, Size::UNIT),
    ///     purpose: Purpose::Normal,
    ///     preedit: Some(Preedit { content: "1".to_owned(), selection: None, text_size: None }),
    ///     surrounding: Some(Surrounding { text: "Find".to_owned(), cursor: 4, anchor: 4, layout: None }),
    /// };
    ///
    /// let open_2 = InputMethod::Enabled {
    ///     cursor: Rectangle::new(Point::ORIGIN, Size::UNIT),
    ///     purpose: Purpose::Secure,
    ///     preedit: Some(Preedit { content: "2".to_owned(), selection: None, text_size: None }),
    ///     surrounding: None,
    /// };
    ///
    /// let mut ime = InputMethod::Disabled;
    ///
    /// ime.merge(&open);
    /// assert_eq!(ime, open);
    ///
    /// ime.merge(&open_2);
    /// assert_eq!(ime, open);
    /// ```
    pub fn merge<T: AsRef<str>>(&mut self, other: &InputMethod<T>) {
        if let InputMethod::Enabled { .. } = self {
            return;
        }

        *self = other.to_owned();
    }

    /// Returns true if the [`InputMethod`] is open.
    pub fn is_enabled(&self) -> bool {
        matches!(self, Self::Enabled { .. })
    }
}

impl<T> InputMethod<T> {
    /// Turns an [`InputMethod`] into its owned version.
    pub fn to_owned(&self) -> InputMethod
    where
        T: AsRef<str>,
    {
        match self {
            Self::Disabled => InputMethod::Disabled,
            Self::Enabled {
                cursor,
                purpose,
                preedit,
                surrounding,
            } => InputMethod::Enabled {
                cursor: *cursor,
                purpose: *purpose,
                preedit: preedit.as_ref().map(Preedit::to_owned),
                surrounding: surrounding.clone(),
            },
        }
    }
}

/// Describes [input method](https://en.wikipedia.org/wiki/Input_method) events.
///
/// This is also called a "composition event".
///
/// Most keypresses using a latin-like keyboard layout simply generate a
/// [`keyboard::Event::KeyPressed`](crate::keyboard::Event::KeyPressed).
/// However, one couldn't possibly have a key for every single
/// unicode character that the user might want to type. The solution operating systems employ is
/// to allow the user to type these using _a sequence of keypresses_ instead.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Event {
    /// Notifies when the IME was opened.
    ///
    /// After getting this event you could receive [`Preedit`][Self::Preedit] and
    /// [`Commit`][Self::Commit] events. You should also start performing IME related requests
    /// like [`Shell::request_input_method`].
    ///
    /// [`Shell::request_input_method`]: crate::Shell::request_input_method
    Opened,

    /// Notifies when a new composing text should be set at the cursor position.
    ///
    /// The value represents a pair of the preedit string and the cursor begin position and end
    /// position. When it's `None`, the cursor should be hidden. When `String` is an empty string
    /// this indicates that preedit was cleared.
    ///
    /// The cursor range is byte-wise indexed.
    Preedit(String, Option<Range<usize>>),

    /// Notifies when text should be inserted into the editor widget.
    ///
    /// Right before this event, an empty [`Self::Preedit`] event will be issued.
    Commit(String),

    /// Notifies when the text around the cursor should be deleted: `before` bytes before it
    /// and `after` bytes after it, in the [`Surrounding`] text of the input. Input methods
    /// send it to correct a word, followed by a [`Self::Commit`] of the replacement.
    DeleteSurrounding {
        /// Bytes to delete before the cursor.
        before: usize,
        /// Bytes to delete after the cursor.
        after: usize,
    },

    /// Notifies when the input method moved the cursor or changed the selection, as byte
    /// offsets in the [`Surrounding`] text of the input.
    Select {
        /// Where the cursor goes.
        cursor: usize,
        /// The other end of the selection; `cursor` when nothing is selected.
        anchor: usize,
    },

    /// Notifies when the IME was disabled.
    ///
    /// After receiving this event you won't get any more [`Preedit`][Self::Preedit] or
    /// [`Commit`][Self::Commit] events until the next [`Opened`][Self::Opened] event. You should
    /// also stop issuing IME related requests like [`Shell::request_input_method`] and clear
    /// pending preedit text.
    ///
    /// [`Shell::request_input_method`]: crate::Shell::request_input_method
    Closed,
}
