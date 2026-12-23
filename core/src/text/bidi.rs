//! Place carets and selections in lines with right-to-left text.
//!
//! In such a line the order of the text and the order on the screen differ, so
//! neither can be found by adding up widths from the left.
use crate::text::editor;

use std::ops::Range;

/// Whether `text` has a letter of a script that is read from right to left.
pub fn has_rtl(text: &str) -> bool {
    !text.is_ascii()
        && text.chars().any(|c| {
            matches!(
                c,
                '\u{590}'..='\u{8ff}'
                    | '\u{fb1d}'..='\u{fdff}'
                    | '\u{fe70}'..='\u{fefc}'
                    | '\u{10800}'..='\u{10fff}'
                    | '\u{1e800}'..='\u{1efff}'
            )
        })
}

/// The direction a text is read in, whatever its letters are.
///
/// It decides the order of the pieces of a text that runs both ways.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// As English is read.
    LeftToRight,
    /// As Arabic and Hebrew are read.
    RightToLeft,
}

impl Direction {
    /// The invisible letter to put before `text` for it to be laid out in this
    /// [`Direction`], or nothing where it is anyway.
    pub fn mark(self, text: &str) -> &'static str {
        match self {
            Self::LeftToRight if has_rtl(text) => "\u{200e}",
            Self::RightToLeft if !text.is_empty() => "\u{200f}",
            _ => "",
        }
    }
}

/// A letter of a [`Line`], as it is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Letter {
    /// Its bytes in the text.
    pub bytes: Range<usize>,
    /// Its left edge.
    pub x: f32,
    /// Its width.
    pub width: f32,
    /// Whether it is read from right to left.
    pub is_rtl: bool,
}

impl Letter {
    fn right(&self) -> f32 {
        self.x + self.width
    }

    fn left_place(&self) -> Place {
        if self.is_rtl {
            Place::after_letter(self.bytes.end)
        } else {
            Place::before_letter(self.bytes.start)
        }
    }

    fn right_place(&self) -> Place {
        if self.is_rtl {
            Place::before_letter(self.bytes.start)
        } else {
            Place::after_letter(self.bytes.end)
        }
    }
}

/// The letter a caret stands at, of the two around its place in the text.
///
/// They are drawn apart where the direction changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Affinity {
    /// The caret stands after the letter before it: where the line starts, if
    /// there is none.
    #[default]
    Before,
    /// The caret stands before the letter after it: where the line ends, if there
    /// is none.
    After,
}

/// A place for a caret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// Its byte in the text.
    pub byte: usize,
    /// The letter it stands at.
    pub affinity: Affinity,
}

impl Place {
    fn after_letter(byte: usize) -> Self {
        Self {
            byte,
            affinity: Affinity::Before,
        }
    }

    fn before_letter(byte: usize) -> Self {
        Self {
            byte,
            affinity: Affinity::After,
        }
    }
}

/// A line on the screen with some right-to-left text.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// From left to right.
    letters: Vec<Letter>,
    is_rtl: bool,
}

impl Line {
    /// Creates a [`Line`] of `letters`, in a paragraph that is read from right
    /// to left if `is_rtl`.
    ///
    /// Returns `None` without a letter that is read from right to left.
    pub fn new(letters: impl IntoIterator<Item = Letter>, is_rtl: bool) -> Option<Self> {
        let mut letters: Vec<_> = letters.into_iter().collect();

        if !letters.iter().any(|letter| letter.is_rtl) {
            return None;
        }

        letters.sort_by(|a, b| a.x.total_cmp(&b.x));

        Some(Self { letters, is_rtl })
    }

    /// The [`Line`] without the first `bytes` of its text, which are not counted
    /// any more: a [mark](Direction::mark).
    pub fn without_start(mut self, bytes: usize) -> Self {
        self.letters.retain(|letter| letter.bytes.start >= bytes);

        for letter in &mut self.letters {
            letter.bytes = letter.bytes.start - bytes..letter.bytes.end - bytes;
        }

        self
    }

    /// Whether the paragraph of the [`Line`] is read from right to left.
    pub fn is_rtl(&self) -> bool {
        self.is_rtl
    }

    /// Where the text of the [`Line`] starts.
    pub fn start(&self) -> Place {
        let starts = self.letters.iter().map(|letter| letter.bytes.start);

        Place::before_letter(starts.min().unwrap_or(0))
    }

    /// Where the text of the [`Line`] ends.
    pub fn end(&self) -> Place {
        let ends = self.letters.iter().map(|letter| letter.bytes.end);

        Place::after_letter(ends.max().unwrap_or(0))
    }

    /// Where a caret at `place` is drawn.
    pub fn caret(&self, place: Place) -> f32 {
        let byte = place.byte.clamp(self.start().byte, self.end().byte);
        let after = || {
            self.letters
                .iter()
                .find(|letter| letter.bytes.contains(&byte))
                .map(|letter| {
                    if letter.is_rtl {
                        letter.right()
                    } else {
                        letter.x
                    }
                })
        };
        let before = || {
            self.letters
                .iter()
                .find(|letter| letter.bytes.end == byte)
                .map(|letter| {
                    if letter.is_rtl {
                        letter.x
                    } else {
                        letter.right()
                    }
                })
        };

        let (left, right) = self.edges();
        let (start, end) = if self.is_rtl {
            (right, left)
        } else {
            (left, right)
        };

        match place.affinity {
            Affinity::Before if place.byte <= self.start().byte => start,
            Affinity::After if place.byte >= self.end().byte => end,
            Affinity::Before => before().or_else(after).unwrap_or(start),
            Affinity::After => after().or_else(before).unwrap_or(end),
        }
    }

    fn edges(&self) -> (f32, f32) {
        let left = self.letters.first().map_or(0.0, |letter| letter.x);
        let right = self.letters.iter().map(Letter::right).fold(left, f32::max);

        (left, right)
    }

    /// The place for a caret nearest to `x`: past the letters, the edge where the
    /// line starts or ends.
    pub fn place_at(&self, x: f32) -> Place {
        let (left, right) = self.edges();

        if x < left || x > right {
            return if (x < left) == self.is_rtl {
                Place::before_letter(self.end().byte)
            } else {
                Place::after_letter(self.start().byte)
            };
        }

        self.letters
            .iter()
            .filter(|letter| letter.width > 0.0)
            .find(|letter| x <= letter.right())
            .map_or(self.end(), |letter| {
                if x < letter.x + letter.width / 2.0 {
                    letter.left_place()
                } else {
                    letter.right_place()
                }
            })
    }

    /// Where the text of `bytes` is drawn: the left edge and the width of each
    /// piece, from left to right.
    pub fn pieces(&self, bytes: Range<usize>) -> Vec<(f32, f32)> {
        // Letters next to each other may stand a rounding apart.
        const GAP: f32 = 0.01;

        let mut pieces: Vec<(f32, f32)> = Vec::new();

        for letter in &self.letters {
            if letter.width <= 0.0
                || letter.bytes.end <= bytes.start
                || letter.bytes.start >= bytes.end
            {
                continue;
            }

            match pieces.last_mut() {
                Some((x, width)) if letter.x <= *x + *width + GAP => {
                    *width = letter.right() - *x;
                }
                _ => pieces.push((letter.x, letter.width)),
            }
        }

        pieces
    }

    /// The next place for a caret from `place` to the given [`Direction`](editor::Direction), as the
    /// eye sees it.
    ///
    /// Returns `None` past the last letter on that side.
    pub fn step(&self, place: Place, side: editor::Direction) -> Option<Place> {
        let x = self.caret(place);
        let is_past = |letter: &&Letter| {
            // A letter half past the caret is the next one, whatever the rounding.
            let middle = letter.x + letter.width / 2.0;

            letter.width > 0.0
                && match side {
                    editor::Direction::Left => middle < x,
                    editor::Direction::Right => middle > x,
                }
        };

        match side {
            editor::Direction::Left => self
                .letters
                .iter()
                .rev()
                .find(is_past)
                .map(Letter::left_place),
            editor::Direction::Right => self.letters.iter().find(is_past).map(Letter::right_place),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Letters 10 wide and one byte long, each named by its byte, in the order
    /// they are drawn. Those in `rtl` are read from right to left.
    fn line(drawn: &[usize], rtl: Range<usize>, is_rtl: bool) -> Line {
        let letters = drawn.iter().enumerate().map(|(i, &byte)| Letter {
            bytes: byte..byte + 1,
            x: 10.0 * i as f32,
            width: 10.0,
            is_rtl: rtl.contains(&byte),
        });

        Line::new(letters, is_rtl).expect("some right-to-left text")
    }

    /// Where a caret goes from one end of the line to the other.
    fn walk(line: &Line, side: editor::Direction) -> Vec<f32> {
        let mut place = match side {
            editor::Direction::Left => line.letters.last().map(Letter::right_place),
            editor::Direction::Right => line.letters.first().map(Letter::left_place),
        };
        let mut seen = Vec::new();

        while let Some(at) = place {
            seen.push(line.caret(at));
            place = line.step(at, side);
        }

        seen
    }

    #[test]
    fn only_a_line_with_right_to_left_text_is_one() {
        let latin = Letter {
            bytes: 0..1,
            x: 0.0,
            width: 10.0,
            is_rtl: false,
        };

        assert_eq!(Line::new([latin], false), None);
        assert_eq!(Line::new([], true), None);
    }

    #[test]
    fn right_to_left_text_starts_at_the_right() {
        let line = line(&[2, 1, 0], 0..3, true);

        assert_eq!(line.caret(line.start()), 30.0);
        assert_eq!(line.caret(line.end()), 0.0);
        assert_eq!(line.caret(Place::after_letter(1)), 20.0);
        assert_eq!(line.caret(Place::before_letter(1)), 20.0);
        assert_eq!(line.pieces(0..1), [(20.0, 10.0)]);
        assert_eq!(line.pieces(0..3), [(0.0, 30.0)]);
    }

    #[test]
    fn a_caret_stands_at_its_letter_where_the_direction_changes() {
        // "ab" and then two letters from right to left, in a left-to-right line.
        let line = line(&[0, 1, 3, 2], 2..4, false);

        assert_eq!(line.caret(Place::after_letter(2)), 20.0);
        assert_eq!(line.caret(Place::before_letter(2)), 40.0);
        assert_eq!(line.caret(line.end()), 20.0, "at the last letter");
        assert_eq!(line.caret(Place::before_letter(4)), 40.0, "where it ends");
        assert_eq!(line.pieces(1..3), [(10.0, 10.0), (30.0, 10.0)]);
    }

    #[test]
    fn a_caret_goes_where_it_is_put() {
        let line = line(&[0, 1, 3, 2, 4], 2..4, false);

        for x in [1.0, 9.0, 11.0, 19.0, 21.0, 29.0, 31.0, 39.0, 41.0, 49.0] {
            let caret = line.caret(line.place_at(x));

            assert!((caret - x).abs() <= 1.0, "{caret} for {x}");
        }

        assert_eq!(line.place_at(-5.0).byte, 0);
        assert_eq!(line.place_at(70.0).byte, 5);
    }

    #[test]
    fn past_the_letters_the_line_starts_or_ends() {
        // A number at each end of right-to-left text: its letters are read from the
        // left, but the line starts and ends at its edges.
        let line = line(&[4, 5, 3, 2, 0, 1], 2..4, true);
        let (start, end) = (line.place_at(90.0), line.place_at(-1.0));

        assert_eq!((start.byte, line.caret(start)), (0, 60.0));
        assert_eq!((end.byte, line.caret(end)), (6, 0.0));
        assert_eq!(line.caret(line.start()), 40.0, "at the first letter");
        assert_eq!(line.caret(line.end()), 20.0, "at the last letter");
    }

    #[test]
    fn each_step_moves_the_caret_one_letter() {
        for (drawn, rtl, is_rtl) in [
            (&[2, 1, 0][..], 0..3, true),
            (&[0, 1, 3, 2, 4], 2..4, false),
            (&[1, 0, 2, 3], 0..2, false),
            (&[2, 3, 1, 0], 0..2, true),
        ] {
            let line = line(drawn, rtl, is_rtl);
            let mut edges: Vec<_> = (0..=drawn.len()).map(|i| 10.0 * i as f32).collect();

            assert_eq!(walk(&line, editor::Direction::Right), edges, "{drawn:?}");
            edges.reverse();
            assert_eq!(walk(&line, editor::Direction::Left), edges, "{drawn:?}");
        }
    }
}
