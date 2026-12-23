//! Draw paragraphs.
use crate::core;
use crate::core::alignment;
use crate::core::text::{
    Alignment, Ellipsis, Hit, LineHeight, Shaping, Span, Target, Text, Wrapping, bidi,
};
use crate::core::{Font, Pixels, Point, Rectangle, Size};
use crate::text;

use std::fmt;
use std::sync::{self, Arc, OnceLock};

/// A bunch of text.
#[derive(Clone, PartialEq)]
pub struct Paragraph(Arc<Internal>);

#[derive(Clone)]
struct Internal {
    buffer: cosmic_text::Buffer,
    font: Font,
    shaping: Shaping,
    wrapping: Wrapping,
    ellipsis: Ellipsis,
    align_x: Alignment,
    align_y: alignment::Vertical,
    bounds: Size,
    min_bounds: Size,
    truncated: bool,
    version: text::Version,
    hint: bool,
    hint_factor: f32,
    /// The device scale the paragraph was laid out at, when the renderer knew it.
    scale: Option<f32>,
    letter_spacing: Option<f32>,
    selection: Option<Selection>,
    /// Where each buffer line starts in the text, in bytes. A buffer line
    /// counts its glyphs from its own start; a hit or a selection range
    /// counts across the whole text.
    line_starts: Vec<usize>,
    /// What the paragraph was made from, when it was made from plain text and
    /// may be found again in [`shared`].
    shape: Option<Arc<shared::Shape>>,
    /// Around everything it draws, once asked for.
    ink: OnceLock<Option<super::ink::Ink>>,
}

#[derive(Clone)]
struct Selection {
    start: cosmic_text::Cursor,
    end: cosmic_text::Cursor,
    regions: Vec<Rectangle>,
}

impl Paragraph {
    /// Creates a new empty [`Paragraph`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the buffer of the [`Paragraph`].
    pub fn buffer(&self) -> &cosmic_text::Buffer {
        &self.internal().buffer
    }

    /// The device scale the [`Paragraph`] was laid out at, when the renderer knew it.
    pub fn layout_scale(&self) -> Option<f32> {
        self.internal().scale
    }

    /// Around everything the [`Paragraph`] draws, in its buffer's units from its top left
    /// corner.
    pub(super) fn ink(&self) -> Option<super::ink::Ink> {
        *self.internal().ink.get_or_init(|| {
            text::font_system()
                .write()
                .expect("Write font system")
                .ink(self.buffer())
        })
    }

    /// Creates a [`Weak`] reference to the [`Paragraph`].
    ///
    /// This is useful to avoid cloning the [`Paragraph`] when
    /// referential guarantees are unnecessary. For instance,
    /// when creating a rendering tree.
    pub fn downgrade(&self) -> Weak {
        let paragraph = self.internal();

        Weak {
            raw: Arc::downgrade(paragraph),
            min_bounds: paragraph.min_bounds,
            align_x: paragraph.align_x,
            align_y: paragraph.align_y,
        }
    }

    fn internal(&self) -> &Arc<Internal> {
        &self.0
    }

    fn internal_mut(&mut self) -> &mut Internal {
        let internal = Arc::make_mut(&mut self.0);
        internal.ink = OnceLock::new();
        internal
    }
}

impl Paragraph {
    /// Shapes and lays out `text` in a new paragraph.
    fn shape(text: Text<&str>) -> Self {
        log::trace!("Allocating plain paragraph: {}", text.content);

        let mut font_system = text::font_system().write().expect("Write font system");

        let (hint, hint_factor) = match text::hint_factor(text.size, text.hint_factor) {
            Some(hint_factor) => (true, hint_factor),
            _ => (false, 1.0),
        };

        let mut buffer = cosmic_text::Buffer::new_empty(cosmic_text::Metrics::new(
            f32::from(text.size) * hint_factor,
            f32::from(text.line_height.to_absolute(text.size)) * hint_factor,
        ));

        if hint {
            buffer.set_hinting(font_system.raw(), cosmic_text::Hinting::Enabled);
        }

        buffer.set_wrap(font_system.raw(), text::to_wrap(text.wrapping));

        // Lay out WITHOUT ellipsis and WITHOUT height limit first when the natural bounds
        // are needed (for truncation detection): the height must be unconstrained so we
        // can detect when text would need more vertical space than the bounds allow.
        buffer.set_size(
            font_system.raw(),
            Some(text.bounds.width * hint_factor),
            first_height(&text, hint_factor),
        );

        buffer.set_text(
            font_system.raw(),
            text.content,
            &text::to_attributes_with_spacing(text.font, text.letter_spacing, f32::from(text.size)),
            text::to_shaping(text.shaping, text.content),
            None,
        );

        let width = text::fit_width(
            &mut buffer,
            font_system.raw(),
            text.wrapping,
            text.bounds.width * hint_factor,
        );

        let natural_min_bounds = natural_bounds(&buffer, text.ellipsis, hint_factor);

        // Now restore height limit and set actual ellipsis, then re-measure
        buffer.set_size(
            font_system.raw(),
            Some(width),
            Some(text.bounds.height * hint_factor),
        );
        buffer.set_ellipsize(
            font_system.raw(),
            text::to_ellipsize(text.ellipsis, text.bounds.height * hint_factor),
        );

        let min_bounds = text::align(&mut buffer, font_system.raw(), text.align_x) / hint_factor;

        let truncated = is_truncated(natural_min_bounds, min_bounds, text.bounds);

        let line_starts = plain_line_starts(&buffer);

        Self(Arc::new(Internal {
            buffer,
            hint,
            hint_factor,
            scale: text.hint_factor,
            font: text.font,
            align_x: text.align_x,
            align_y: text.align_y,
            shaping: text.shaping,
            wrapping: text.wrapping,
            ellipsis: text.ellipsis,
            bounds: text.bounds,
            min_bounds,
            truncated,
            version: font_system.version(),
            letter_spacing: text.letter_spacing,
            selection: None,
            line_starts,
            shape: None,
            ink: OnceLock::new(),
        }))
    }
}

impl core::text::Paragraph for Paragraph {
    type Font = Font;

    fn with_text(text: Text<&str>) -> Self {
        let version = text::font_system()
            .read()
            .expect("Read font system")
            .version();

        if let Some(paragraph) = shared::find(&text, version) {
            return paragraph;
        }

        let mut paragraph = Self::shape(text);
        shared::insert(&text, &mut paragraph);

        paragraph
    }

    fn with_spans<Link>(text: Text<&[Span<'_, Link>]>) -> Self {
        log::trace!("Allocating rich paragraph: {} spans", text.content.len());

        let mut font_system = text::font_system().write().expect("Write font system");

        let (hint, hint_factor) = match text::hint_factor(text.size, text.hint_factor) {
            Some(hint_factor) => (true, hint_factor),
            _ => (false, 1.0),
        };

        let mut buffer = cosmic_text::Buffer::new_empty(cosmic_text::Metrics::new(
            f32::from(text.size) * hint_factor,
            f32::from(text.line_height.to_absolute(text.size)) * hint_factor,
        ));

        if hint {
            buffer.set_hinting(font_system.raw(), cosmic_text::Hinting::Enabled);
        }

        buffer.set_wrap(font_system.raw(), text::to_wrap(text.wrapping));

        buffer.set_size(
            font_system.raw(),
            Some(text.bounds.width * hint_factor),
            first_height(&text, hint_factor),
        );

        buffer.set_rich_text(
            font_system.raw(),
            text.content.iter().enumerate().map(|(i, span)| {
                let span_font = span.font.unwrap_or(text.font);
                let span_size = span.size.unwrap_or(text.size);
                let span_letter_spacing = span.letter_spacing.or(text.letter_spacing);
                let attrs = text::to_attributes_with_spacing(
                    span_font,
                    span_letter_spacing,
                    f32::from(span_size),
                );

                let attrs = match (span.size, span.line_height) {
                    (None, None) => attrs,
                    _ => {
                        let size = span.size.unwrap_or(text.size);

                        attrs.metrics(cosmic_text::Metrics::new(
                            f32::from(size) * hint_factor,
                            f32::from(
                                span.line_height
                                    .unwrap_or(text.line_height)
                                    .to_absolute(size),
                            ) * hint_factor,
                        ))
                    }
                };

                let attrs = if let Some(color) = span.color {
                    attrs.color(text::to_color(color))
                } else {
                    attrs
                };

                (span.text.as_ref(), attrs.metadata(i))
            }),
            &text::to_attributes_with_spacing(text.font, text.letter_spacing, f32::from(text.size)),
            text::to_shaping_for_spans(text.shaping, text.content),
            None,
        );

        let width = text::fit_width(
            &mut buffer,
            font_system.raw(),
            text.wrapping,
            text.bounds.width * hint_factor,
        );

        let natural_min_bounds = natural_bounds(&buffer, text.ellipsis, hint_factor);

        // Restore height limit and apply ellipsis truncation
        buffer.set_size(
            font_system.raw(),
            Some(width),
            Some(text.bounds.height * hint_factor),
        );
        buffer.set_ellipsize(
            font_system.raw(),
            text::to_ellipsize(text.ellipsis, text.bounds.height * hint_factor),
        );

        let min_bounds = text::align(&mut buffer, font_system.raw(), text.align_x) / hint_factor;

        let truncated = is_truncated(natural_min_bounds, min_bounds, text.bounds);

        Self(Arc::new(Internal {
            buffer,
            hint,
            hint_factor,
            scale: text.hint_factor,
            font: text.font,
            align_x: text.align_x,
            align_y: text.align_y,
            shaping: text.shaping,
            wrapping: text.wrapping,
            ellipsis: text.ellipsis,
            bounds: text.bounds,
            min_bounds,
            truncated,
            version: font_system.version(),
            letter_spacing: text.letter_spacing,
            selection: None,
            line_starts: rich_line_starts(text.content),
            shape: None,
            ink: OnceLock::new(),
        }))
    }

    fn resize(&mut self, new_bounds: Size) {
        let paragraph = self.internal_mut();

        let mut font_system = text::font_system().write().expect("Write font system");

        let width = new_bounds.width * paragraph.hint_factor;
        let height = new_bounds.height * paragraph.hint_factor;

        // Lines lay out the same at any height, so only the natural bounds (for
        // truncation detection) and balanced lines need a first pass without one.
        if unbounded_first(paragraph.ellipsis, paragraph.wrapping) {
            paragraph
                .buffer
                .set_ellipsize(font_system.raw(), cosmic_text::Ellipsize::None);
            paragraph
                .buffer
                .set_size(font_system.raw(), Some(width), None);
        } else {
            paragraph
                .buffer
                .set_size(font_system.raw(), Some(width), Some(height));
        }

        let width = text::fit_width(
            &mut paragraph.buffer,
            font_system.raw(),
            paragraph.wrapping,
            width,
        );
        let natural_min_bounds =
            natural_bounds(&paragraph.buffer, paragraph.ellipsis, paragraph.hint_factor);

        // Restore height limit and re-apply ellipsis
        paragraph
            .buffer
            .set_size(font_system.raw(), Some(width), Some(height));
        paragraph.buffer.set_ellipsize(
            font_system.raw(),
            text::to_ellipsize(paragraph.ellipsis, height),
        );

        let min_bounds = text::align(&mut paragraph.buffer, font_system.raw(), paragraph.align_x)
            / paragraph.hint_factor;

        paragraph.bounds = new_bounds;
        paragraph.min_bounds = min_bounds;
        paragraph.truncated = is_truncated(natural_min_bounds, min_bounds, new_bounds);

        // The cursors survive a re-wrap; where their lines fall does not.
        if let Some(selection) = paragraph.selection.as_mut() {
            selection.regions = regions(
                &paragraph.buffer,
                selection.start,
                selection.end,
                paragraph.hint_factor,
            );
        }
    }

    fn compare(&self, text: Text<()>) -> core::text::Difference {
        let font_system = text::font_system().read().expect("Read font system");
        let paragraph = self.internal();
        let metrics = paragraph.buffer.metrics();

        if paragraph.version != font_system.version
            || metrics.font_size != text.size.0 * paragraph.hint_factor
            || metrics.line_height
                != text.line_height.to_absolute(text.size).0 * paragraph.hint_factor
            || paragraph.font != text.font
            || paragraph.shaping != text.shaping
            || paragraph.wrapping != text.wrapping
            || paragraph.ellipsis != text.ellipsis
            || paragraph.align_x != text.align_x
            || paragraph.align_y != text.align_y
            || paragraph.letter_spacing != text.letter_spacing
            || paragraph.hint.then_some(paragraph.hint_factor)
                != text::hint_factor(text.size, text.hint_factor)
            || paragraph.scale != text.hint_factor
        {
            core::text::Difference::Shape
        } else if paragraph.bounds != text.bounds {
            core::text::Difference::Bounds
        } else {
            core::text::Difference::None
        }
    }

    fn hint_factor(&self) -> Option<f32> {
        self.0.hint.then_some(self.0.hint_factor)
    }

    fn letter_spacing(&self) -> Option<f32> {
        self.0.letter_spacing
    }

    fn size(&self) -> Pixels {
        Pixels(self.0.buffer.metrics().font_size / self.0.hint_factor)
    }

    fn font(&self) -> Font {
        self.0.font
    }

    fn line_height(&self) -> LineHeight {
        LineHeight::Absolute(Pixels(
            self.0.buffer.metrics().line_height / self.0.hint_factor,
        ))
    }

    fn align_x(&self) -> Alignment {
        self.internal().align_x
    }

    fn align_y(&self) -> alignment::Vertical {
        self.internal().align_y
    }

    fn wrapping(&self) -> Wrapping {
        self.0.wrapping
    }

    fn ellipsis(&self) -> Ellipsis {
        self.0.ellipsis
    }

    fn shaping(&self) -> Shaping {
        self.0.shaping
    }

    fn bounds(&self) -> Size {
        self.0.bounds
    }

    fn min_bounds(&self) -> Size {
        self.internal().min_bounds
    }

    fn first_baseline(&self) -> Option<f32> {
        let internal = self.internal();
        let run = internal.buffer.layout_runs().next()?;
        let top = run.line_top / internal.hint_factor;

        // Where the renderer draws it at this scale, so baselines line up to the pixel.
        match internal.scale.filter(|scale| *scale > 0.0) {
            Some(scale) => text::browser_baseline(&internal.buffer, scale / internal.hint_factor)
                .map(|below| top + below / scale),
            None => Some(run.line_y / internal.hint_factor),
        }
    }

    fn is_truncated(&self) -> bool {
        self.internal().truncated
    }

    fn select(&mut self, start: Point, end: Point, target: Target) {
        use cosmic_text::Edit;

        let height = self.min_bounds().height;
        let above = |point: Point| point.y < 0.0;
        let below = |point: Point| point.y > height;

        // A drag that passes wholly above or below this text selects none of it.
        if (above(start) && above(end)) || (below(start) && below(end)) {
            self.deselect();
            return;
        }

        // Words and lines grow only around a start inside this text; one that
        // began elsewhere takes everything up to its edge.
        let target = if above(start) || below(start) {
            Target::Character
        } else {
            target
        };

        let paragraph = self.internal_mut();
        let hint_factor = paragraph.hint_factor;
        let mut font_system = text::font_system().write().expect("Write font system");

        let mut editor =
            cosmic_text::Editor::new(cosmic_text::BufferRef::Borrowed(&mut paragraph.buffer));

        let x = (start.x * hint_factor) as i32;
        let y = (start.y * hint_factor) as i32;

        editor.action(
            font_system.raw(),
            match target {
                Target::Character => cosmic_text::Action::Click { x, y },
                Target::Word => cosmic_text::Action::DoubleClick { x, y },
                Target::Line => cosmic_text::Action::TripleClick { x, y },
            },
        );

        editor.action(
            font_system.raw(),
            cosmic_text::Action::Drag {
                x: (end.x * hint_factor) as i32,
                y: (end.y * hint_factor) as i32,
            },
        );

        let bounds = editor.selection_bounds();
        drop(editor);

        paragraph.selection = bounds.map(|(start, end)| Selection {
            start,
            end,
            regions: regions(&paragraph.buffer, start, end, hint_factor),
        });
    }

    fn select_all(&mut self) {
        let paragraph = self.internal_mut();

        let start = cosmic_text::Cursor::new(0, 0);
        let end = cosmic_text::Cursor::new(
            paragraph.buffer.lines.len().saturating_sub(1),
            paragraph
                .buffer
                .lines
                .last()
                .map(|line| line.text().len())
                .unwrap_or_default(),
        );

        paragraph.selection = Some(Selection {
            start,
            end,
            regions: regions(&paragraph.buffer, start, end, paragraph.hint_factor),
        });
    }

    fn deselect(&mut self) {
        if self.internal().selection.is_some() {
            self.internal_mut().selection = None;
        }
    }

    fn selection(&self) -> &[Rectangle] {
        self.internal()
            .selection
            .as_ref()
            .map(|selection| selection.regions.as_slice())
            .unwrap_or_default()
    }

    fn copy(&mut self) -> Option<String> {
        use cosmic_text::Edit;

        let paragraph = self.internal_mut();
        let selection = paragraph.selection.clone()?;

        let mut editor =
            cosmic_text::Editor::new(cosmic_text::BufferRef::Borrowed(&mut paragraph.buffer));

        editor.set_selection(cosmic_text::Selection::Normal(selection.start));
        editor.set_cursor(selection.end);
        editor.copy_selection()
    }

    fn hit_test(&self, point: Point) -> Option<Hit> {
        let internal = self.internal();
        let cursor = internal
            .buffer
            .hit(point.x * self.0.hint_factor, point.y * self.0.hint_factor)?;

        Some(Hit::CharOffset(
            internal.line_start(cursor.line) + cursor.index,
        ))
    }

    fn hit_span(&self, point: Point) -> Option<usize> {
        let internal = self.internal();

        let cursor = internal
            .buffer
            .hit(point.x * self.0.hint_factor, point.y * self.0.hint_factor)?;
        let line = internal.buffer.lines.get(cursor.line)?;

        if cursor.index >= line.text().len() {
            return None;
        }

        let index = match cursor.affinity {
            cosmic_text::Affinity::Before => cursor.index.saturating_sub(1),
            cosmic_text::Affinity::After => cursor.index,
        };

        let mut hit = None;
        let glyphs = line
            .layout_opt()
            .as_ref()?
            .iter()
            .flat_map(|line| line.glyphs.iter());

        for glyph in glyphs {
            if glyph.start <= index && index < glyph.end {
                hit = Some(glyph);
                break;
            }
        }

        Some(hit?.metadata)
    }

    fn span_bounds(&self, index: usize) -> Vec<Rectangle> {
        let internal = self.internal();

        let mut bounds = Vec::new();
        let mut current_bounds = None;

        let glyphs = internal
            .buffer
            .layout_runs()
            .flat_map(|run| {
                let line_top = run.line_top;
                let line_height = run.line_height;

                run.glyphs
                    .iter()
                    .map(move |glyph| (line_top, line_height, glyph))
            })
            .skip_while(|(_, _, glyph)| glyph.metadata != index)
            .take_while(|(_, _, glyph)| glyph.metadata == index)
            // Skip ellipsis glyphs (they have start == end set to the elision boundary)
            .filter(|(_, _, glyph)| !internal.truncated || glyph.start != glyph.end);

        for (line_top, line_height, glyph) in glyphs {
            let y = line_top + glyph.y;

            let new_bounds = || {
                Rectangle::new(
                    Point::new(glyph.x, y),
                    Size::new(glyph.w, glyph.line_height_opt.unwrap_or(line_height)),
                ) * (1.0 / self.0.hint_factor)
            };

            match current_bounds.as_mut() {
                None => {
                    current_bounds = Some(new_bounds());
                }
                Some(current_bounds) if y != current_bounds.y => {
                    bounds.push(*current_bounds);
                    *current_bounds = new_bounds();
                }
                Some(current_bounds) => {
                    current_bounds.width += glyph.w / self.0.hint_factor;
                }
            }
        }

        bounds.extend(current_bounds);
        bounds
    }

    fn selection_bounds(&self, start: usize, end: usize) -> Vec<Rectangle> {
        if start >= end {
            return Vec::new();
        }

        let internal = self.internal();
        let mut bounds = Vec::new();
        let mut current_bounds: Option<Rectangle> = None;

        for run in internal.buffer.layout_runs() {
            let line_top = run.line_top;
            let line_height = run.line_height;
            let line_start = internal.line_start(run.line_i);

            if let Some(line) = text::bidi_line(run.text, run.rtl, run.glyphs, 1.0) {
                let selected = start.saturating_sub(line_start)..end.saturating_sub(line_start);

                bounds.extend(current_bounds.take());
                bounds.extend(line.pieces(selected).into_iter().map(|(x, width)| {
                    Rectangle::new(Point::new(x, line_top), Size::new(width, line_height))
                        * (1.0 / self.0.hint_factor)
                }));
                continue;
            }

            // Track character position within this run
            let run_start = run.glyphs.first().map(|g| g.start).unwrap_or(0) + line_start;
            let run_end = run.glyphs.last().map(|g| g.end).unwrap_or(0) + line_start;

            // Skip runs that don't overlap with selection
            if run_end <= start || run_start >= end {
                continue;
            }

            for glyph in run.glyphs.iter() {
                // Check if this glyph overlaps with selection
                if line_start + glyph.end <= start || line_start + glyph.start >= end {
                    continue;
                }

                let y = line_top + glyph.y;
                let glyph_height = glyph.line_height_opt.unwrap_or(line_height);

                let new_rect =
                    Rectangle::new(Point::new(glyph.x, y), Size::new(glyph.w, glyph_height))
                        * (1.0 / self.0.hint_factor);

                match current_bounds.as_mut() {
                    None => {
                        current_bounds = Some(new_rect);
                    }
                    Some(curr) if (y - curr.y).abs() > 0.5 => {
                        // Different line, push current and start new
                        bounds.push(*curr);
                        current_bounds = Some(new_rect);
                    }
                    Some(curr) => {
                        // Same line, extend width
                        curr.width += glyph.w / self.0.hint_factor;
                    }
                }
            }
        }

        bounds.extend(current_bounds);
        bounds
    }

    fn grapheme_position(&self, line: usize, index: usize) -> Option<Point> {
        use unicode_segmentation::UnicodeSegmentation;

        let run = self.internal().buffer.layout_runs().nth(line)?;

        if let Some(line) = text::bidi_line(run.text, run.rtl, run.glyphs, 1.0) {
            let start = line.start().byte;
            let byte = run.text[start..]
                .grapheme_indices(true)
                .nth(index)
                .map_or(line.end().byte, |(at, _)| start + at);
            let place = bidi::Place {
                byte,
                affinity: bidi::Affinity::Before,
            };

            return Some(Point::new(line.caret(place) / self.0.hint_factor, 0.0));
        }

        // index represents a grapheme, not a glyph
        // Let's find the first glyph for the given grapheme cluster
        let mut last_start = None;
        let mut last_grapheme_count = 0;
        let mut graphemes_seen = 0;

        let glyph = run
            .glyphs
            .iter()
            .find(|glyph| {
                if Some(glyph.start) != last_start {
                    last_grapheme_count = run.text[glyph.start..glyph.end].graphemes(false).count();
                    last_start = Some(glyph.start);
                    graphemes_seen += last_grapheme_count;
                }

                graphemes_seen >= index
            })
            .or_else(|| run.glyphs.last())?;

        let advance = if index == 0 {
            0.0
        } else {
            glyph.w
                * (1.0
                    - graphemes_seen.saturating_sub(index) as f32
                        / last_grapheme_count.max(1) as f32)
        };

        Some(Point::new(
            (glyph.x + glyph.x_offset * glyph.font_size + advance) / self.0.hint_factor,
            (glyph.y - glyph.y_offset * glyph.font_size) / self.0.hint_factor,
        ))
    }

    fn bidi_line(&self, line: usize) -> Option<bidi::Line> {
        let run = self.internal().buffer.layout_runs().nth(line)?;

        text::bidi_line(run.text, run.rtl, run.glyphs, 1.0 / self.0.hint_factor)
    }
}

impl Default for Paragraph {
    fn default() -> Self {
        Self(Arc::new(Internal::default()))
    }
}

impl fmt::Debug for Paragraph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let paragraph = self.internal();

        f.debug_struct("Paragraph")
            .field("font", &paragraph.font)
            .field("shaping", &paragraph.shaping)
            .field("horizontal_alignment", &paragraph.align_x)
            .field("vertical_alignment", &paragraph.align_y)
            .field("bounds", &paragraph.bounds)
            .field("min_bounds", &paragraph.min_bounds)
            .finish()
    }
}

impl Internal {
    fn line_start(&self, line: usize) -> usize {
        self.line_starts.get(line).copied().unwrap_or_default()
    }
}

/// Whether a paragraph first lays out without a height limit: to measure the
/// natural bounds an ellipsis cuts from, or to balance its lines.
fn unbounded_first(ellipsis: Ellipsis, wrapping: Wrapping) -> bool {
    ellipsis != Ellipsis::None || matches!(wrapping, Wrapping::Balanced | Wrapping::Pretty)
}

/// The height a new paragraph shapes its text at before taking its bounds.
///
/// Its text must be shaped to the end. A line lays out the same at any height,
/// so an unbounded paragraph that needs no first pass takes its height at once.
fn first_height<T>(text: &Text<T>, hint_factor: f32) -> Option<f32> {
    let height = text.bounds.height * hint_factor;

    (height.is_infinite() && !unbounded_first(text.ellipsis, text.wrapping)).then_some(height)
}

/// The bounds of the text before any ellipsis, when it has one.
fn natural_bounds(
    buffer: &cosmic_text::Buffer,
    ellipsis: Ellipsis,
    hint_factor: f32,
) -> Option<Size> {
    (ellipsis != Ellipsis::None).then(|| text::measure(buffer).0 / hint_factor)
}

fn is_truncated(natural: Option<Size>, min_bounds: Size, bounds: Size) -> bool {
    natural.is_some_and(|natural| {
        natural.width > bounds.width || natural.height >= bounds.height || natural != min_bounds
    })
}

/// Where each line of a buffer set from plain text starts: `set_text` keeps
/// every line's own ending.
fn plain_line_starts(buffer: &cosmic_text::Buffer) -> Vec<usize> {
    let mut start = 0;

    buffer
        .lines
        .iter()
        .map(|line| {
            let at = start;
            start += line.text().len() + line.ending().as_str().len();
            at
        })
        .collect()
}

/// Where each line of a buffer set from spans starts: `set_rich_text` splits
/// the joined spans into paragraphs and keeps no line endings.
fn rich_line_starts<Link>(spans: &[Span<'_, Link>]) -> Vec<usize> {
    let text: String = spans.iter().map(|span| span.text.as_ref()).collect();
    let base = text.as_ptr() as usize;

    cosmic_text::BidiParagraphs::new(&text)
        .map(|line| line.as_ptr() as usize - base)
        .collect()
}

impl PartialEq for Internal {
    fn eq(&self, other: &Self) -> bool {
        self.font == other.font
            && self.shaping == other.shaping
            && self.align_x == other.align_x
            && self.align_y == other.align_y
            && self.bounds == other.bounds
            && self.min_bounds == other.min_bounds
            && self.letter_spacing == other.letter_spacing
            && self.buffer.metrics() == other.buffer.metrics()
    }
}

impl Default for Internal {
    fn default() -> Self {
        Self {
            buffer: cosmic_text::Buffer::new_empty(cosmic_text::Metrics {
                font_size: 1.0,
                line_height: 1.0,
            }),
            font: Font::default(),
            shaping: Shaping::default(),
            wrapping: Wrapping::default(),
            ellipsis: Ellipsis::default(),
            align_x: Alignment::Default,
            align_y: alignment::Vertical::Top,
            bounds: Size::ZERO,
            min_bounds: Size::ZERO,
            truncated: false,
            version: text::Version::default(),
            hint: false,
            hint_factor: 1.0,
            scale: None,
            letter_spacing: None,
            selection: None,
            line_starts: Vec::new(),
            shape: None,
            ink: OnceLock::new(),
        }
    }
}

impl Drop for Internal {
    fn drop(&mut self) {
        let Some(shape) = self.shape.take() else {
            return;
        };

        if !shared::keeps(&shape) {
            return;
        }

        // Fixed metrics: new_empty panics on a zero line height.
        let empty = cosmic_text::Buffer::new_empty(cosmic_text::Metrics::new(1.0, 1.0));
        let buffer = std::mem::replace(&mut self.buffer, empty);

        shared::retire(Internal {
            buffer,
            font: self.font,
            shaping: self.shaping,
            wrapping: self.wrapping,
            ellipsis: self.ellipsis,
            align_x: self.align_x,
            align_y: self.align_y,
            bounds: self.bounds,
            min_bounds: self.min_bounds,
            truncated: self.truncated,
            version: self.version,
            hint: self.hint,
            hint_factor: self.hint_factor,
            scale: self.scale,
            letter_spacing: self.letter_spacing,
            // A selection belongs to the widget that made it.
            selection: None,
            line_starts: std::mem::take(&mut self.line_starts),
            shape: Some(shape),
            ink: std::mem::take(&mut self.ink),
        });
    }
}

/// A weak reference to a [`Paragraph`].
#[derive(Debug, Clone)]
pub struct Weak {
    raw: sync::Weak<Internal>,
    /// The minimum bounds of the [`Paragraph`].
    pub min_bounds: Size,
    /// The horizontal alignment of the [`Paragraph`].
    pub align_x: Alignment,
    /// The vertical alignment of the [`Paragraph`].
    pub align_y: alignment::Vertical,
}

impl Weak {
    /// Tries to update the reference into a [`Paragraph`].
    pub fn upgrade(&self) -> Option<Paragraph> {
        self.raw.upgrade().map(Paragraph)
    }
}

impl PartialEq for Weak {
    /// The same paragraph, still alive. Paragraphs are shared by what they
    /// show, so two alive ones can look alike to [`Internal`]'s equality and
    /// still hold different text. A paragraph changed in place moves first,
    /// as a weak reference to it exists, and the weak reference keeps the
    /// old address from being reused.
    fn eq(&self, other: &Self) -> bool {
        self.raw.strong_count() > 0 && sync::Weak::ptr_eq(&self.raw, &other.raw)
    }
}

/// The rectangles a selection between two cursors covers, one per visual line,
/// in the paragraph's own (unhinted) coordinates. A line the selection runs
/// past reaches to its end, so a multi-line selection reads as one block.
fn regions(
    buffer: &cosmic_text::Buffer,
    start: cosmic_text::Cursor,
    end: cosmic_text::Cursor,
    hint_factor: f32,
) -> Vec<Rectangle> {
    let scroll = buffer.scroll();
    let mut regions = Vec::new();

    for run in buffer.layout_runs() {
        if run.line_i < start.line || run.line_i > end.line {
            continue;
        }

        let runs_on = end.line > run.line_i;
        let line_break = run.line_height / 2.0;

        // A mixed-direction line can select several disjoint stretches.
        let mut spans: Vec<(f32, f32)> = run
            .highlight(start, end)
            .map(|(x, width)| (x, x + width))
            .collect();

        if spans.is_empty() {
            // An empty line inside the selection still shows a sliver.
            if run.glyphs.is_empty() && runs_on {
                spans.push((0.0, line_break));
            } else {
                continue;
            }
        } else if runs_on {
            if run.rtl {
                if let Some(span) = spans.iter_mut().min_by(|a, b| a.0.total_cmp(&b.0)) {
                    span.0 = 0.0;
                }
            } else if let Some(span) = spans.iter_mut().max_by(|a, b| a.1.total_cmp(&b.1)) {
                span.1 = run.line_w + line_break;
            }
        }

        for (min, max) in spans {
            regions.push(Rectangle {
                x: (min - scroll.horizontal) / hint_factor,
                y: run.line_top / hint_factor,
                width: (max - min).max(0.0) / hint_factor,
                height: run.line_height / hint_factor,
            });
        }
    }

    regions
}

/// Paragraphs made from plain text, by what they show, so the same text is
/// shaped once.
///
/// Two places keep them, after Rune's two-tier text cache
/// (<https://github.com/anomalyco/rune>, MIT): paragraphs alive in a widget,
/// by a weak reference, and paragraphs no widget holds any longer, kept within
/// a memory budget. A view rebuilt with its widgets shifted, as a list with a
/// new first row is, gives each text widget the text its neighbor had a moment
/// ago; a view shown again after another gives its widgets new state. Either
/// way the paragraph is found here, as it is or broken again at new bounds,
/// instead of being shaped again.
mod shared {
    use super::{Arc, Internal, Paragraph};
    use crate::core::text::Paragraph as _;
    use crate::core::text::{Alignment, Ellipsis, Shaping, Text, Wrapping};
    use crate::core::{Font, alignment};
    use crate::text;

    use rustc_hash::{FxHashMap, FxHasher};
    use std::collections::VecDeque;
    use std::hash::{Hash, Hasher};
    use std::sync::{Mutex, Weak};

    /// Bytes of paragraphs no widget holds that stay shaped: about 190
    /// chat messages of 100 characters (20,000 characters), a screen or two
    /// of text. A view shown again finds its paragraphs here only while they
    /// fit, so the saving grows with this size (4 MB, 8 MB and 16 MB kept
    /// 15%, 30% and 61% of it for 200 messages of 330 characters), and every
    /// process holds the pool for good, so it stays small.
    const RETIRED_BYTES: usize = 8 * 1024 * 1024;

    /// Bytes a shaped paragraph holds per character of its text: its shaped
    /// and laid-out glyphs, the text and the paragraph around them, as the
    /// allocator counts them (400 to 410 for Latin text; 265 of it is the
    /// buffer).
    const BYTES_PER_CHAR: usize = 410;

    /// Everything but the bounds that decides how a paragraph looks.
    #[derive(Debug, PartialEq)]
    pub(super) struct Shape {
        hash: u64,
        bytes: usize,
        content: Box<str>,
        size: f32,
        line_height: f32,
        font: Font,
        align_x: Alignment,
        align_y: alignment::Vertical,
        shaping: Shaping,
        wrapping: Wrapping,
        ellipsis: Ellipsis,
        hint_factor: Option<f32>,
        letter_spacing: Option<f32>,
    }

    impl Shape {
        fn new(text: &Text<&str>) -> Self {
            Self {
                hash: hash(text),
                bytes: text.content.chars().count() * BYTES_PER_CHAR + 2560,
                content: text.content.into(),
                size: text.size.0,
                line_height: text.line_height.to_absolute(text.size).0,
                font: text.font,
                align_x: text.align_x,
                align_y: text.align_y,
                shaping: text.shaping,
                wrapping: text.wrapping,
                ellipsis: text.ellipsis,
                hint_factor: text.hint_factor,
                letter_spacing: text.letter_spacing,
            }
        }

        fn matches(&self, text: &Text<&str>) -> bool {
            *self.content == *text.content
                && self.size == text.size.0
                && self.line_height == text.line_height.to_absolute(text.size).0
                && self.font == text.font
                && self.align_x == text.align_x
                && self.align_y == text.align_y
                && self.shaping == text.shaping
                && self.wrapping == text.wrapping
                && self.ellipsis == text.ellipsis
                && self.hint_factor == text.hint_factor
                && self.letter_spacing == text.letter_spacing
        }
    }

    #[derive(Default)]
    struct Cache {
        /// Paragraphs that may be alive, by the hash of their shape.
        alive: FxHashMap<u64, Vec<Weak<Internal>>>,
        alive_len: usize,
        /// How many to hold before dropping the dead ones.
        prune_at: usize,
        /// Paragraphs no widget holds, by the hash of their shape, oldest
        /// first in `order`.
        retired: FxHashMap<u64, Vec<Arc<Internal>>>,
        order: VecDeque<(u64, usize)>,
        retired_bytes: usize,
    }

    static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

    fn hash(text: &Text<&str>) -> u64 {
        let mut hasher = FxHasher::default();
        text.content.hash(&mut hasher);
        text.size.0.to_bits().hash(&mut hasher);
        text.font.hash(&mut hasher);
        text.shaping.hash(&mut hasher);
        text.wrapping.hash(&mut hasher);
        hasher.finish()
    }

    fn usable(internal: &Internal, text: &Text<&str>, version: text::Version) -> bool {
        internal.version == version
            && internal.selection.is_none()
            && internal
                .shape
                .as_ref()
                .is_some_and(|shape| shape.matches(text))
    }

    /// A paragraph showing `text`: one made for it, at these bounds or broken
    /// again at them.
    pub(super) fn find(text: &Text<&str>, version: text::Version) -> Option<Paragraph> {
        let key = hash(text);

        // No paragraph may drop while the cache is locked: its drop retires it here.
        let (retired, alive) = {
            let mut cache = CACHE.lock().ok()?;
            let cache = cache.as_mut()?;

            let retired = cache.retired.get_mut(&key).and_then(|retired| {
                let index = retired
                    .iter()
                    .position(|internal| usable(internal, text, version))?;
                Some(retired.swap_remove(index))
            });

            if let Some(internal) = &retired {
                cache.retired_bytes -= internal.shape.as_ref().map_or(0, |shape| shape.bytes);
            }

            let alive: Vec<_> = if retired.is_some() {
                Vec::new()
            } else {
                cache
                    .alive
                    .get(&key)
                    .into_iter()
                    .flatten()
                    .filter_map(Weak::upgrade)
                    .collect()
            };

            (retired, alive)
        };

        let found = match retired {
            Some(internal) => internal,
            None => {
                let mut alive = alive
                    .into_iter()
                    .filter(|internal| usable(internal, text, version));
                let first = alive.next()?;

                // One at these bounds is shared as it is.
                if first.bounds == text.bounds {
                    return Some(Paragraph(first));
                }

                alive
                    .find(|internal| internal.bounds == text.bounds)
                    .map_or(first, |same| same)
            }
        };

        let mut paragraph = Paragraph(found);

        if paragraph.0.bounds != text.bounds {
            // Lay it out from where a new paragraph starts.
            for line in &mut paragraph.internal_mut().buffer.lines {
                let _ = line.set_align(None);
            }

            paragraph.resize(text.bounds);
        }

        remember(key, &paragraph);

        Some(paragraph)
    }

    /// Remembers `paragraph`, just made for `text`, while it is alive.
    pub(super) fn insert(text: &Text<&str>, paragraph: &mut Paragraph) {
        let shape = Shape::new(text);
        let key = shape.hash;

        if let Some(internal) = Arc::get_mut(&mut paragraph.0) {
            internal.shape = Some(Arc::new(shape));
        }

        remember(key, paragraph);
    }

    fn remember(key: u64, paragraph: &Paragraph) {
        let Ok(mut cache) = CACHE.lock() else {
            return;
        };
        let cache = cache.get_or_insert_with(Cache::default);

        cache
            .alive
            .entry(key)
            .or_default()
            .push(Arc::downgrade(&paragraph.0));
        cache.alive_len += 1;

        if cache.alive_len > cache.prune_at {
            cache.alive.retain(|_, alive| {
                alive.retain(|internal| internal.strong_count() > 0);
                !alive.is_empty()
            });

            cache.alive_len = cache.alive.values().map(Vec::len).sum();
            cache.prune_at = (cache.alive_len * 2).max(256);
        }
    }

    /// Whether a paragraph of this shape may be kept once no widget holds it.
    pub(super) fn keeps(shape: &Shape) -> bool {
        shape.bytes <= RETIRED_BYTES / 4
    }

    /// Keeps `internal`, which no widget holds any longer, within the budget.
    pub(super) fn retire(mut internal: Internal) {
        // Taken out so that `internal` drops for good on every way out but
        // the pool: dropping it with its shape would retire it again.
        let Some(shape) = internal.shape.take() else {
            return;
        };
        let (key, bytes) = (shape.hash, shape.bytes);

        if !keeps(&shape) {
            return;
        }

        // Each line's layout at the width before a resize, which `shape.bytes` leaves out.
        internal.buffer.forget_previous_layouts();

        let mut evicted = Vec::new();

        {
            let Ok(mut cache) = CACHE.lock() else {
                return;
            };
            let cache = cache.get_or_insert_with(Cache::default);

            internal.shape = Some(shape);
            let internal = Arc::new(internal);
            let address = Arc::as_ptr(&internal) as usize;

            cache.retired.entry(key).or_default().push(internal);
            cache.order.push_back((key, address));
            cache.retired_bytes += bytes;

            while cache.retired_bytes > RETIRED_BYTES {
                let Some((key, address)) = cache.order.pop_front() else {
                    break;
                };
                let Some(retired) = cache.retired.get_mut(&key) else {
                    continue;
                };
                // Found again since, and alive in a widget.
                let Some(index) = retired
                    .iter()
                    .position(|internal| Arc::as_ptr(internal) as usize == address)
                else {
                    continue;
                };

                let internal = retired.swap_remove(index);
                if retired.is_empty() {
                    let _ = cache.retired.remove(&key);
                }

                cache.retired_bytes -= internal.shape.as_ref().map_or(0, |shape| shape.bytes);
                evicted.push(internal);
            }

            // Entries of paragraphs found again pile up behind live ones.
            if cache.order.len() > 4 * cache.retired.values().map(Vec::len).sum::<usize>() + 64 {
                let retired = &cache.retired;
                cache.order.retain(|(key, address)| {
                    retired.get(key).is_some_and(|retired| {
                        retired
                            .iter()
                            .any(|internal| Arc::as_ptr(internal) as usize == *address)
                    })
                });
            }
        }

        // Dropped for good, not retired again.
        for internal in evicted {
            if let Some(mut internal) = Arc::into_inner(internal) {
                internal.shape = None;
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::super::tests::text;
        use super::*;

        use std::sync::PoisonError;

        /// Held by tests that look into the cache or poison it.
        static SERIAL: Mutex<()> = Mutex::new(());

        fn retired(content: &str) -> bool {
            CACHE
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .is_some_and(|cache| {
                    cache.retired.values().flatten().any(|internal| {
                        internal
                            .shape
                            .as_ref()
                            .is_some_and(|shape| &*shape.content == content)
                    })
                })
        }

        #[test]
        fn a_dropped_paragraph_is_found_again() {
            let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
            let content = "a dropped paragraph is found again";

            drop(Paragraph::with_text(text(content)));
            assert!(retired(content));

            let paragraph = Paragraph::with_text(text(content));
            assert!(!retired(content));
            assert_eq!(
                paragraph
                    .internal()
                    .shape
                    .as_ref()
                    .unwrap()
                    .content
                    .as_ref(),
                content
            );
        }

        #[test]
        fn a_large_paragraph_drops_for_good() {
            let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
            let content = "a large paragraph drops for good ".repeat(18 * 1024 / 33);

            drop(Paragraph::with_text(text(&content)));
            assert!(!retired(&content));
        }

        #[test]
        fn a_paragraph_drops_while_the_cache_is_poisoned() {
            let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);

            let _ = std::thread::spawn(|| {
                let _cache = CACHE.lock();
                panic!("poisoning the paragraph cache");
            })
            .join();
            assert!(CACHE.is_poisoned());

            drop(Paragraph::with_text(text("dropped while poisoned")));

            CACHE.clear_poison();
            assert!(!retired("dropped while poisoned"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::text::LineHeight;
    use crate::core::{Color, Transformation};
    use crate::damage;
    use crate::text::Text as Primitive;

    pub(super) fn text(content: &str) -> Text<&str> {
        Text {
            content,
            bounds: Size::new(400.0, f32::INFINITY),
            size: Pixels(16.0),
            line_height: LineHeight::default(),
            font: Font::default(),
            align_x: Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
            wrapping: Wrapping::Word,
            ellipsis: Ellipsis::default(),
            hint_factor: None,
            letter_spacing: None,
        }
    }

    fn rows(paragraphs: &[Paragraph]) -> Vec<Primitive> {
        paragraphs
            .iter()
            .enumerate()
            .map(|(i, paragraph)| Primitive::Paragraph {
                paragraph: paragraph.downgrade(),
                position: Point::new(0.0, i as f32 * 20.0),
                color: Color::BLACK,
                clip_bounds: Rectangle::with_size(Size::INFINITE),
                transformation: Transformation::IDENTITY,
            })
            .collect()
    }

    /// Every run's text, place and glyphs, to compare two layouts exactly.
    fn layout(buffer: &cosmic_text::Buffer) -> Vec<String> {
        buffer
            .layout_runs()
            .map(|run| {
                format!(
                    "{} {:?} {} {} {} {} {:?}",
                    run.line_i,
                    run.text,
                    run.line_y,
                    run.line_top,
                    run.line_height,
                    run.line_w,
                    run.glyphs
                )
            })
            .collect()
    }

    /// How `Paragraph::shape` laid text out when it always measured without a height first.
    fn shaped_in_two_passes(text: Text<&str>) -> (Vec<String>, Size, bool) {
        let mut font_system = text::font_system().write().expect("Write font system");
        let font_system = font_system.raw();
        let mut buffer = cosmic_text::Buffer::new(
            font_system,
            cosmic_text::Metrics::new(
                f32::from(text.size),
                f32::from(text.line_height.to_absolute(text.size)),
            ),
        );
        buffer.set_size(
            font_system,
            Some(text.bounds.width),
            Some(text.bounds.height),
        );
        buffer.set_wrap(font_system, text::to_wrap(text.wrapping));
        buffer.set_ellipsize(font_system, cosmic_text::Ellipsize::None);
        buffer.set_size(font_system, Some(text.bounds.width), None);
        buffer.set_text(
            font_system,
            text.content,
            &text::to_attributes_with_spacing(text.font, text.letter_spacing, f32::from(text.size)),
            text::to_shaping(text.shaping, text.content),
            None,
        );
        let width = text::fit_width(&mut buffer, font_system, text.wrapping, text.bounds.width);
        let (natural, _) = text::measure(&buffer);
        buffer.set_size(font_system, Some(width), Some(text.bounds.height));
        buffer.set_ellipsize(
            font_system,
            text::to_ellipsize(text.ellipsis, text.bounds.height),
        );
        let min_bounds = text::align(&mut buffer, font_system, text.align_x);
        let truncated = text.ellipsis != Ellipsis::None
            && (natural.width > text.bounds.width
                || natural.height >= text.bounds.height
                || natural != min_bounds);

        (layout(&buffer), min_bounds, truncated)
    }

    /// How `Paragraph::resize` laid text out when it always measured without a height first.
    fn resized_in_two_passes(paragraph: &mut Paragraph, bounds: Size) -> (Vec<String>, Size, bool) {
        let internal = Arc::make_mut(&mut paragraph.0);
        let mut font_system = text::font_system().write().expect("Write font system");
        let font_system = font_system.raw();
        let buffer = &mut internal.buffer;
        buffer.set_ellipsize(font_system, cosmic_text::Ellipsize::None);
        buffer.set_size(font_system, Some(bounds.width), None);
        let width = text::fit_width(buffer, font_system, internal.wrapping, bounds.width);
        let (natural, _) = text::measure(buffer);
        buffer.set_size(font_system, Some(width), Some(bounds.height));
        buffer.set_ellipsize(
            font_system,
            text::to_ellipsize(internal.ellipsis, bounds.height),
        );
        let min_bounds = text::align(buffer, font_system, internal.align_x);
        let truncated = internal.ellipsis != Ellipsis::None
            && (natural.width > bounds.width
                || natural.height >= bounds.height
                || natural != min_bounds);

        (layout(buffer), min_bounds, truncated)
    }

    #[test]
    fn one_pass_lays_out_as_two_did() {
        use crate::core::text::Paragraph as _;

        let contents = [
            "Hello",
            "The quick brown fox jumps over the lazy dog, then runs far away",
            "First line\nsecond line that is long enough to wrap\n\nlast",
            "שלום עולם and some English after it",
        ];
        let heights = [f32::INFINITY, 1000.0, 40.0, 20.0, 0.0];
        let widths = [400.0, 150.0, 90.0, 30.0];

        for content in contents {
            for ellipsis in [Ellipsis::None, Ellipsis::End] {
                for align_x in [Alignment::Default, Alignment::Center, Alignment::Right] {
                    for wrapping in [Wrapping::Word, Wrapping::None, Wrapping::Balanced] {
                        for height in heights {
                            let text = Text {
                                bounds: Size::new(widths[1], height),
                                ellipsis,
                                align_x,
                                wrapping,
                                ..text(content)
                            };
                            let case = format!(
                                "{content:?} {ellipsis:?} {align_x:?} {wrapping:?} {height}"
                            );

                            let made = Paragraph::shape(text);
                            assert_eq!(
                                (
                                    layout(made.buffer()),
                                    made.min_bounds(),
                                    made.is_truncated()
                                ),
                                shaped_in_two_passes(text),
                                "shape: {case}"
                            );

                            for width in widths {
                                for height in heights {
                                    let bounds = Size::new(width, height);
                                    let mut before = made.clone();
                                    let expected = resized_in_two_passes(&mut before, bounds);
                                    let mut after = made.clone();
                                    after.resize(bounds);

                                    assert_eq!(
                                        (
                                            layout(after.buffer()),
                                            after.min_bounds(),
                                            after.is_truncated()
                                        ),
                                        expected,
                                        "resize to {bounds:?}: {case}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn rows_that_shift_up_are_repainted() {
        use crate::core::text::Paragraph as _;

        // Each row widget holds its paragraph; the list then loses its first row.
        let items: Vec<_> = ["Item 0", "Item 1", "Item 2"]
            .into_iter()
            .map(|content| Paragraph::with_text(text(content)))
            .collect();

        let before = rows(&items);
        let after = rows(&items[1..]);

        let damage = damage::list(
            &before,
            &after,
            |text| text.visible_bounds().into_iter().collect(),
            |a, b| a == b,
        );

        for row in &before {
            let row = row.visible_bounds().expect("Visible row");

            assert!(
                damage.iter().any(|damage| damage.intersects(&row)),
                "row at {row:?} is not repainted: {damage:?}"
            );
        }

        assert!(before[1] == rows(&items)[1], "an unchanged row is equal");
    }
}
