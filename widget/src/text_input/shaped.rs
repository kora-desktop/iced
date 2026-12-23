//! Lay out the text of a text input in a direction of its own.
use crate::core::text::bidi::{self, Direction};
use crate::core::text::{self, Paragraph, Text, paragraph};
use crate::core::{Point, Size};

/// A text as it is laid out, in the given [`Direction`] or in that of its first
/// letter.
#[derive(Debug, Clone)]
pub(super) struct Shaped<P: Paragraph> {
    paragraph: paragraph::Plain<P>,
    direction: Option<Direction>,
    /// The bytes before the text of the mark that gives it its direction.
    mark: usize,
}

impl<P: Paragraph> Default for Shaped<P> {
    fn default() -> Self {
        Self {
            paragraph: paragraph::Plain::default(),
            direction: None,
            mark: 0,
        }
    }
}

impl<P: Paragraph> Shaped<P> {
    pub fn update(&mut self, text: Text<&str, P::Font>, direction: Option<Direction>) {
        let mark = direction.map_or("", |direction| direction.mark(text.content));

        self.direction = direction;
        self.mark = mark.len();

        let _ = if mark.is_empty() {
            self.paragraph.update(text)
        } else {
            let content = format!("{mark}{}", text.content);

            self.paragraph.update(Text {
                content: content.as_str(),
                ..text
            })
        };
    }

    /// Lays out another text in the same direction.
    pub fn replace(&mut self, text: Text<&str, P::Font>) {
        self.update(text, self.direction);
    }

    /// The paragraph to draw. What it says about bytes counts the mark.
    pub fn raw(&self) -> &P {
        self.paragraph.raw()
    }

    /// The text, without the mark.
    pub fn content(&self) -> &str {
        &self.paragraph.content()[self.mark..]
    }

    pub fn min_width(&self) -> f32 {
        self.paragraph.min_width()
    }

    pub fn min_bounds(&self) -> Size {
        self.paragraph.min_bounds()
    }

    /// The letters, if some are read from right to left or the text is.
    pub fn line(&self) -> Option<bidi::Line> {
        self.raw()
            .bidi_line(0)
            .map(|line| line.without_start(self.mark))
    }

    pub fn is_right_to_left(&self) -> bool {
        self.direction.map_or_else(
            || self.raw().bidi_line(0).is_some_and(|line| line.is_rtl()),
            |direction| direction == Direction::RightToLeft,
        )
    }

    /// The left edge of a grapheme, where none is read from right to left.
    pub fn grapheme_x(&self, index: usize) -> f32 {
        self.raw()
            .grapheme_position(0, index + usize::from(self.mark > 0))
            .map_or(0.0, |position| position.x)
    }

    /// The byte at `x`, where none is read from right to left.
    pub fn byte_at(&self, x: f32) -> Option<usize> {
        self.raw()
            .hit_test(Point::new(x, self.raw().min_height() / 2.0))
            .map(|hit| text::Hit::cursor(hit).saturating_sub(self.mark))
    }
}
