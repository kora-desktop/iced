//! Listen to input method events.
use crate::{Matrix, Pixels, Point, Rectangle, Size, Transformation, Vector};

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

    /// Fits the layout to where the text is drawn.
    fn fit(mut self, place: Place) -> Self {
        let ratio = |to: f32, from: f32| if from > 0.0 { to / from } else { 1.0 };
        let (from, to) = (self.area, place.text);
        let scale = (ratio(to.width, from.width), ratio(to.height, from.height));

        if from != to {
            for b in &mut self.boxes {
                *b = Rectangle::new(
                    Point::new(
                        to.x + (b.x - from.x) * scale.0,
                        to.y + (b.y - from.y) * scale.1,
                    ),
                    Size::new(b.width * scale.0, b.height * scale.1),
                );
            }
        }

        self.area = place.visible;
        self
    }
}

/// Where the focused input is drawn.
///
/// An input reports its [`InputMethod`] while it handles events, before anything that only moves
/// what it draws: a scroll, a slide, a layout that changes in the same frame. Its place is
/// recorded while drawing instead, with
/// [`Renderer::place_input`](crate::Renderer::place_input), and corrects the report.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// The area of the cursor.
    pub cursor: Rectangle,
    /// The bounds of the text, the [`TextLayout::area`] of the report.
    pub text: Rectangle,
    /// The part of `text` in sight.
    pub visible: Rectangle,
}

impl Place {
    /// The [`Place`] after a transformation.
    pub fn transform(self, transformation: Transformation) -> Self {
        Self {
            cursor: self.cursor * transformation,
            text: self.text * transformation,
            visible: self.visible * transformation,
        }
    }

    /// The [`Place`] seen through a [`Matrix`], if it can be seen.
    pub fn through(self, matrix: Matrix) -> Option<Self> {
        Some(Self {
            cursor: matrix.bounds(self.cursor)?,
            text: matrix.bounds(self.text)?,
            visible: matrix.bounds(self.visible)?,
        })
    }

    /// The [`Place`] with no more than `clip` of it in sight.
    pub fn clip(self, clip: Rectangle) -> Self {
        Self {
            visible: self
                .visible
                .intersection(&clip)
                .unwrap_or(Rectangle::new(self.visible.position(), Size::ZERO)),
            ..self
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
    /// Moves what was reported to where it is drawn.
    ///
    /// With no text in sight, the [`Surrounding`] has no layout: the platform must not select,
    /// or take touches, where nothing shows.
    pub fn place(&mut self, place: Option<Place>) {
        let Self::Enabled {
            cursor,
            surrounding,
            ..
        } = self
        else {
            return;
        };

        if let Some(place) = place {
            *cursor = place.cursor;
        }

        let Some(surrounding) = surrounding else {
            return;
        };

        surrounding.layout = surrounding
            .layout
            .take()
            .zip(place.filter(|place| place.visible.width > 0.0 && place.visible.height > 0.0))
            .map(|(layout, place)| layout.fit(place));
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    fn rectangle(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        Rectangle::new(Point::new(x, y), Size::new(width, height))
    }

    fn reported() -> InputMethod {
        InputMethod::Enabled {
            cursor: rectangle(30.0, 300.0, 1.0, 20.0),
            purpose: Purpose::Normal,
            preedit: None,
            surrounding: Some(Surrounding {
                text: "a".to_owned(),
                cursor: 1,
                anchor: 1,
                layout: Some(TextLayout {
                    area: rectangle(20.0, 300.0, 200.0, 80.0),
                    boxes: vec![
                        rectangle(20.0, 300.0, 10.0, 20.0),
                        rectangle(30.0, 300.0, 0.0, 20.0),
                    ],
                }),
            }),
        }
    }

    fn layout(input_method: &InputMethod) -> Option<&TextLayout> {
        match input_method {
            InputMethod::Enabled { surrounding, .. } => surrounding.as_ref()?.layout.as_ref(),
            InputMethod::Disabled => None,
        }
    }

    #[test]
    fn a_report_moves_to_where_the_text_is_drawn() {
        let drawn = Place {
            cursor: rectangle(30.0, 300.0, 1.0, 20.0),
            text: rectangle(20.0, 300.0, 200.0, 80.0),
            visible: rectangle(20.0, 300.0, 200.0, 80.0),
        }
        .transform(Transformation::translate(0.0, -213.0))
        .clip(rectangle(0.0, 100.0, 400.0, 300.0));

        // The same place whatever the widgets in between made of the report.
        for moved in [0.0, -213.0, 40.0] {
            let mut input_method = reported();
            if let InputMethod::Enabled {
                cursor,
                surrounding: Some(surrounding),
                ..
            } = &mut input_method
            {
                *cursor = *cursor + Vector::new(0.0, moved);
                surrounding
                    .layout
                    .as_mut()
                    .unwrap()
                    .translate(Vector::new(0.0, moved));
            }

            input_method.place(Some(drawn));

            let InputMethod::Enabled { cursor, .. } = &input_method else {
                unreachable!("an enabled input method");
            };
            assert_eq!(*cursor, rectangle(30.0, 87.0, 1.0, 20.0));
            let layout = layout(&input_method).expect("a layout");
            assert_eq!(layout.area, rectangle(20.0, 100.0, 200.0, 67.0));
            assert_eq!(layout.boxes[1], rectangle(30.0, 87.0, 0.0, 20.0));
        }
    }

    #[test]
    fn text_out_of_sight_has_no_layout() {
        let mut input_method = reported();
        input_method.place(None);
        assert_eq!(layout(&input_method), None);

        let mut input_method = reported();
        let hidden = Place {
            cursor: rectangle(30.0, 300.0, 1.0, 20.0),
            text: rectangle(20.0, 300.0, 200.0, 80.0),
            visible: rectangle(20.0, 300.0, 200.0, 80.0),
        }
        .clip(rectangle(0.0, 0.0, 400.0, 200.0));
        input_method.place(Some(hidden));
        assert_eq!(layout(&input_method), None);
        assert!(input_method.is_enabled(), "it still takes the keyboard");
    }
}
