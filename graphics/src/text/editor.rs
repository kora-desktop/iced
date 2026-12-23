//! Draw and edit text.
use crate::core::text::editor::{
    self, Action, Cursor, Direction, Edit, Motion, Position, Selection,
};
use crate::core::text::highlighter::{self, Highlighter};
use crate::core::text::{LineHeight, Wrapping, bidi};
use crate::core::{Font, Pixels, Point, Rectangle, Size};
use crate::text;

use cosmic_text::Edit as _;

use std::borrow::Cow;
use std::fmt;
use std::sync::{self, Arc, OnceLock, RwLock};

/// A multi-line text editor.
#[derive(Debug, PartialEq)]
pub struct Editor(Option<Arc<Internal>>);

struct Internal {
    editor: cosmic_text::Editor<'static>,
    selection: RwLock<Option<Selection>>,
    font: Font,
    /// Letter spacing as the widget set it, in pixels, and as the buffer
    /// carries it, in EM — the text size between them is only known when
    /// the editor is updated.
    letter_spacing_px: Option<f32>,
    letter_spacing: Option<f32>,
    bounds: Size,
    topmost_line_changed: Option<usize>,
    hint: bool,
    hint_factor: f32,
    version: text::Version,
    /// Whether nothing changed since `update` laid it out.
    settled: bool,
    /// Whether the cursor stands where its line ends, not at the last letter: in
    /// right-to-left text they may be drawn apart.
    is_at_edge: bool,
    /// Around everything it draws, once asked for.
    ink: OnceLock<Option<super::ink::Ink>>,
}

impl Editor {
    /// Creates a new empty [`Editor`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the buffer of the [`Editor`].
    pub fn buffer(&self) -> &cosmic_text::Buffer {
        buffer_from_editor(&self.internal().editor)
    }

    /// Around everything the [`Editor`] draws, in its buffer's units from its top left
    /// corner.
    pub(super) fn ink(&self) -> Option<super::ink::Ink> {
        *self.internal().ink.get_or_init(|| {
            text::font_system()
                .write()
                .expect("Write font system")
                .ink(self.buffer())
        })
    }

    /// Creates a [`Weak`] reference to the [`Editor`].
    ///
    /// This is useful to avoid cloning the [`Editor`] when
    /// referential guarantees are unnecessary. For instance,
    /// when creating a rendering tree.
    pub fn downgrade(&self) -> Weak {
        let editor = self.internal();

        Weak {
            raw: Arc::downgrade(editor),
            bounds: editor.bounds,
        }
    }

    fn internal(&self) -> &Arc<Internal> {
        self.0
            .as_ref()
            .expect("Editor should always be initialized")
    }

    /// Takes the contents to change them. A renderer that holds on to them for a cached
    /// layer keeps what it captured.
    fn take_internal(&mut self) -> Internal {
        let editor = self.0.take().expect("Editor should always be initialized");

        Arc::try_unwrap(editor).unwrap_or_else(|shared| shared.with_editor(shared.editor.clone()))
    }

    fn with_internal_mut<T>(&mut self, f: impl FnOnce(&mut Internal) -> T) -> T {
        let mut internal = self.take_internal();

        // Clear cursor cache
        let _ = internal
            .selection
            .write()
            .expect("Write to cursor cache")
            .take();

        internal.settled = false;
        internal.ink = OnceLock::new();

        let result = f(&mut internal);

        self.0 = Some(Arc::new(internal));

        result
    }
}

/// The largest valid vertical scroll offset for `buffer`, in buffer pixels.
///
/// `None` when some line has no cached layout: the content height would then be
/// a guess, and clamping against a guess can hide text that is really there.
fn max_scroll(buffer: &cosmic_text::Buffer) -> Option<f32> {
    let mut content = 0.0;

    for line in &buffer.lines {
        let _ = line.layout_opt()?;
        content += line_layout_height(buffer, line);
    }

    Some((content - buffer.size().1.unwrap_or(0.0)).max(0.0))
}

/// How far down `buffer` is scrolled, and the furthest it can be, in buffer pixels.
///
/// A line not laid out yet counts as one line of the buffer's height, so the
/// furthest can be short of the real one, never of the text laid out so far.
fn scroll_extent(buffer: &cosmic_text::Buffer) -> (f32, f32) {
    let heights = buffer.lines.iter().map(|line| {
        if line.layout_opt().is_some() {
            line_layout_height(buffer, line)
        } else {
            buffer.metrics().line_height
        }
    });

    let scroll = buffer.scroll();
    let above: f32 = heights.clone().take(scroll.line).sum();
    let content: f32 = heights.sum();

    (
        above + scroll.vertical,
        (content - buffer.size().1.unwrap_or(0.0)).max(0.0),
    )
}

impl editor::Editor for Editor {
    type Font = Font;

    fn with_text(text: &str) -> Self {
        let mut buffer = cosmic_text::Buffer::new_empty(cosmic_text::Metrics {
            font_size: 1.0,
            line_height: 1.0,
        });

        // The lines are shaped by the first `update`, which knows the font, size and
        // bounds; `Buffer::set_text` would shape them here first, with the default font.
        let attrs = cosmic_text::AttrsList::new(&text::unhinted(cosmic_text::Attrs::new()));

        buffer.lines = cosmic_text::LineIter::new(text)
            .map(|(range, ending)| {
                cosmic_text::BufferLine::new(
                    &text[range],
                    ending,
                    attrs.clone(),
                    cosmic_text::Shaping::Advanced,
                )
            })
            .collect();

        // `Buffer::set_text` ends the buffer with a line without an ending, too.
        if buffer
            .lines
            .last()
            .is_none_or(|line| line.ending() != cosmic_text::LineEnding::None)
        {
            buffer.lines.push(cosmic_text::BufferLine::new(
                "",
                cosmic_text::LineEnding::None,
                attrs,
                cosmic_text::Shaping::Advanced,
            ));
        }

        let font_system = text::font_system().read().expect("Read font system");

        Editor(Some(Arc::new(Internal {
            editor: cosmic_text::Editor::new(buffer),
            version: font_system.version(),
            ink: OnceLock::new(),
            ..Default::default()
        })))
    }

    fn is_empty(&self) -> bool {
        let buffer = self.buffer();

        buffer.lines.is_empty() || (buffer.lines.len() == 1 && buffer.lines[0].text().is_empty())
    }

    fn line(&self, index: usize) -> Option<editor::Line<'_>> {
        self.buffer().lines.get(index).map(|line| editor::Line {
            text: Cow::Borrowed(line.text()),
            ending: match line.ending() {
                cosmic_text::LineEnding::Lf => editor::LineEnding::Lf,
                cosmic_text::LineEnding::CrLf => editor::LineEnding::CrLf,
                cosmic_text::LineEnding::Cr => editor::LineEnding::Cr,
                cosmic_text::LineEnding::LfCr => editor::LineEnding::LfCr,
                cosmic_text::LineEnding::None => editor::LineEnding::None,
            },
        })
    }

    fn line_count(&self) -> usize {
        self.buffer().lines.len()
    }

    fn caret_at(&self, point: Point) -> Option<Point> {
        let internal = self.internal();
        let buffer = buffer_from_editor(&internal.editor);
        let cursor = hit(
            buffer,
            point.x * internal.hint_factor,
            point.y * internal.hint_factor,
        )?;

        Some(caret_point(buffer, cursor, internal.hint_factor))
    }

    fn char_boxes(&self) -> Vec<Rectangle> {
        let internal = self.internal();
        let buffer = buffer_from_editor(&internal.editor);
        let line_height = buffer.metrics().line_height;

        if buffer.lines.is_empty() {
            return Vec::new();
        }

        let mut boxes = Vec::new();
        let (mut top, _) = visual_line_bounds(buffer, 0, 0);

        for line in &buffer.lines {
            let starts: Vec<usize> = line.text().char_indices().map(|(i, _)| i).collect();
            let mut found = vec![None; starts.len()];
            let layout = line.layout_opt().map(Vec::as_slice).unwrap_or_default();

            let mut end = Rectangle::new(Point::new(0.0, top), Size::new(0.0, line_height));
            let mut previous = end;

            for (visual_line, run) in layout.iter().enumerate() {
                let height = layout_line_height(buffer, run);

                if visual_line == 0 {
                    previous = Rectangle::new(Point::new(0.0, top), Size::new(0.0, height));
                }

                for glyph in run.glyphs.iter() {
                    // A ligature's chars share its glyph.
                    let from = starts.partition_point(|&start| start < glyph.start);
                    let to = starts.partition_point(|&start| start < glyph.end);
                    let count = to - from;
                    let width = glyph.w / count.max(1) as f32;

                    for (k, slot) in found[from..to].iter_mut().enumerate() {
                        let is_rtl = glyph.level.is_rtl();
                        let k = if is_rtl { count - 1 - k } else { k };
                        let char_box = Rectangle {
                            x: glyph.x + width * k as f32,
                            y: top,
                            width,
                            height,
                        };
                        *slot = Some((char_box, is_rtl));
                    }
                }

                let end_x = bidi_line(line, run).map_or(run.w, |line| line.caret(line.end()));
                end = Rectangle::new(Point::new(end_x, top), Size::new(0.0, height));
                top += height;
            }

            for slot in found {
                let (char_box, is_rtl) = slot.unwrap_or((previous, false));
                boxes.push(char_box);
                previous = Rectangle {
                    x: char_box.x + if is_rtl { 0.0 } else { char_box.width },
                    width: 0.0,
                    ..char_box
                };
            }

            boxes.push(end);
        }

        boxes
            .into_iter()
            .map(|char_box| char_box * (1.0 / internal.hint_factor))
            .collect()
    }

    fn copy(&self) -> Option<String> {
        self.internal().editor.copy_selection()
    }

    fn selection(&self) -> editor::Selection {
        let internal = self.internal();

        if let Ok(Some(cursor)) = internal.selection.read().as_deref() {
            return cursor.clone();
        }

        let cursor = internal.editor.cursor();
        let buffer = buffer_from_editor(&internal.editor);

        let cursor = match internal.editor.selection_bounds() {
            Some((start, end)) => {
                let selected_lines = end.line - start.line + 1;

                let regions = buffer
                    .lines
                    .iter()
                    .enumerate()
                    .skip(start.line)
                    .take(selected_lines)
                    .flat_map(|(line_index, line)| {
                        let i = line_index - start.line;

                        highlight_line(
                            line,
                            if i == 0 { start.index } else { 0 },
                            if i == selected_lines - 1 {
                                end.index
                            } else {
                                line.text().len()
                            },
                        )
                        .enumerate()
                        .flat_map(move |(visual_line, regions)| {
                            regions
                                .into_iter()
                                .map(move |region| (line_index, visual_line, region))
                        })
                    })
                    .filter_map(|(line_index, visual_line, (x, width))| {
                        if width > 0.0 {
                            let (y, height) = visual_line_bounds(buffer, line_index, visual_line);

                            Some(
                                Rectangle {
                                    x,
                                    width,
                                    y,
                                    height,
                                } * (1.0 / internal.hint_factor),
                            )
                        } else {
                            None
                        }
                    })
                    .collect();

                Selection::Range(regions)
            }
            _ => {
                let cursor = placed(cursor, internal.is_at_edge);

                Selection::Caret(caret_point(buffer, cursor, internal.hint_factor))
            }
        };

        *internal.selection.write().expect("Write to cursor cache") = Some(cursor.clone());

        cursor
    }

    fn cursor(&self) -> Cursor {
        let editor = &self.internal().editor;

        let position = {
            let cursor = editor.cursor();

            Position {
                line: cursor.line,
                column: cursor.index,
            }
        };

        let to_position = |cursor: cosmic_text::Cursor| Position {
            line: cursor.line,
            column: cursor.index,
        };

        match editor.selection() {
            cosmic_text::Selection::None => Cursor {
                position,
                selection: None,
            },
            cosmic_text::Selection::Normal(anchor) => Cursor {
                position,
                selection: Some(to_position(anchor)),
            },
            // A word or line selection covers whole words or lines around its two
            // cursors; report those bounds, with the cursor at the end it moves.
            cosmic_text::Selection::Line(anchor) | cosmic_text::Selection::Word(anchor) => {
                let Some((start, end)) = editor.selection_bounds() else {
                    return Cursor {
                        position,
                        selection: None,
                    };
                };
                let (start, end) = (to_position(start), to_position(end));
                let backward = (position.line, position.column) < (anchor.line, anchor.index);

                Cursor {
                    position: if backward { start } else { end },
                    selection: Some(if backward { end } else { start }),
                }
            }
        }
    }

    fn can_undo(&self) -> bool {
        self.internal().editor.can_undo()
    }

    fn can_redo(&self) -> bool {
        self.internal().editor.can_redo()
    }

    fn can_scroll(&self, lines: f32) -> bool {
        // Less than a pixel is rounding, not text out of view.
        const VISIBLE: f32 = 1.0;

        let (offset, max) = scroll_extent(self.buffer());

        if lines < 0.0 {
            offset >= VISIBLE
        } else {
            lines > 0.0 && max - offset >= VISIBLE
        }
    }

    fn perform(&mut self, action: Action) {
        let mut font_system = text::font_system().write().expect("Write font system");

        self.with_internal_mut(|internal| {
            let editor = &mut internal.editor;
            let was_at_edge = internal.is_at_edge;

            if !matches!(action, Action::Scroll { .. } | Action::Focus) {
                internal.is_at_edge = false;
            }

            match action {
                // Motion events
                Action::Move(motion) => {
                    if let Some((start, end)) = editor.selection_bounds() {
                        editor.set_selection(cosmic_text::Selection::None);

                        match motion {
                            // These motions are performed as-is even when a selection
                            // is present
                            Motion::Home
                            | Motion::End
                            | Motion::DocumentStart
                            | Motion::DocumentEnd => {
                                internal.is_at_edge =
                                    move_cursor(editor, font_system.raw(), motion, false);
                            }
                            // Other motions simply move the cursor to one end of the selection
                            _ => {
                                let is_flipped =
                                    matches!(
                                        motion,
                                        Motion::Left
                                            | Motion::Right
                                            | Motion::WordLeft
                                            | Motion::WordRight
                                    ) && ends_on_the_left(buffer_from_editor(editor), start, end);

                                editor.set_cursor(match (motion.direction(), is_flipped) {
                                    (Direction::Left, false) | (Direction::Right, true) => start,
                                    (Direction::Right, false) | (Direction::Left, true) => end,
                                });
                            }
                        }
                    } else {
                        internal.is_at_edge =
                            move_cursor(editor, font_system.raw(), motion, was_at_edge);
                    }
                }

                // Selection events
                Action::Select(motion) => {
                    let cursor = editor.cursor();

                    if editor.selection_bounds().is_none() {
                        editor.set_selection(cosmic_text::Selection::Normal(cursor));
                    }

                    internal.is_at_edge =
                        move_cursor(editor, font_system.raw(), motion, was_at_edge);

                    // Deselect if selection matches cursor position
                    if let Some((start, end)) = editor.selection_bounds()
                        && start.line == end.line
                        && start.index == end.index
                    {
                        editor.set_selection(cosmic_text::Selection::None);
                    }
                }
                Action::SelectWord => {
                    let cursor = editor.cursor();

                    editor.set_selection(cosmic_text::Selection::Word(cursor));
                }
                Action::SelectLine => {
                    let cursor = editor.cursor();

                    editor.set_selection(cosmic_text::Selection::Line(cursor));
                }
                Action::SelectAll => {
                    let buffer = buffer_from_editor(editor);

                    if buffer.lines.len() > 1
                        || buffer
                            .lines
                            .first()
                            .is_some_and(|line| !line.text().is_empty())
                    {
                        let cursor = editor.cursor();

                        editor.set_selection(cosmic_text::Selection::Normal(cosmic_text::Cursor {
                            line: 0,
                            index: 0,
                            ..cursor
                        }));

                        editor.action(
                            font_system.raw(),
                            cosmic_text::Action::Motion(cosmic_text::Motion::BufferEnd),
                        );
                    }
                }

                // Editing events
                Action::Edit(edit) => {
                    let topmost_line_before_edit = editor
                        .selection_bounds()
                        .map(|(start, _)| start)
                        .unwrap_or_else(|| editor.cursor())
                        .line;

                    match edit {
                        Edit::Insert(c) => {
                            editor.action(font_system.raw(), cosmic_text::Action::Insert(c));
                            stay_at_typed(editor);
                        }
                        Edit::Paste(text) => {
                            editor.action(
                                font_system.raw(),
                                cosmic_text::Action::Paste((*text).clone()),
                            );
                            stay_at_typed(editor);
                        }
                        Edit::Indent => {
                            editor.action(font_system.raw(), cosmic_text::Action::Indent);
                        }
                        Edit::Unindent => {
                            editor.action(font_system.raw(), cosmic_text::Action::Unindent);
                        }
                        Edit::Enter => {
                            editor.action(font_system.raw(), cosmic_text::Action::Enter);
                        }
                        Edit::Backspace => {
                            editor.action(font_system.raw(), cosmic_text::Action::Backspace);
                        }
                        Edit::Delete => {
                            editor.action(font_system.raw(), cosmic_text::Action::Delete);
                        }
                        Edit::DeleteSurrounding { before, after } => {
                            if editor.selection_bounds().is_none() {
                                let cursor = editor.cursor();
                                let text = buffer_from_editor(editor)
                                    .lines
                                    .get(cursor.line)
                                    .map(|line| line.text().to_owned())
                                    .unwrap_or_default();
                                let (start, end) =
                                    surrounding_range(&text, cursor.index, before, after);

                                if start < end {
                                    editor.set_selection(cosmic_text::Selection::Normal(
                                        cosmic_text::Cursor {
                                            index: start,
                                            ..cursor
                                        },
                                    ));
                                    editor.set_cursor(cosmic_text::Cursor {
                                        index: end,
                                        ..cursor
                                    });
                                    editor.action(font_system.raw(), cosmic_text::Action::Delete);
                                }
                            }
                        }
                        Edit::Undo => {
                            editor.action(font_system.raw(), cosmic_text::Action::Undo);
                        }
                        Edit::Redo => {
                            editor.action(font_system.raw(), cosmic_text::Action::Redo);
                        }
                        Edit::MoveSelection(point) => {
                            move_selection(
                                editor,
                                font_system.raw(),
                                point.x * internal.hint_factor,
                                point.y * internal.hint_factor,
                            );
                        }
                    }

                    let cursor = editor.cursor();
                    let selection_start = editor
                        .selection_bounds()
                        .map(|(start, _)| start)
                        .unwrap_or(cursor);

                    internal.topmost_line_changed =
                        Some(selection_start.line.min(topmost_line_before_edit));
                }

                // Mouse events
                Action::SelectRange { cursor, anchor } => {
                    let to_cursor = |position: Position| {
                        let buffer = buffer_from_editor(editor);
                        let line = position.line.min(buffer.lines.len().saturating_sub(1));
                        let text = buffer
                            .lines
                            .get(line)
                            .map(cosmic_text::BufferLine::text)
                            .unwrap_or("");
                        let mut index = position.column.min(text.len());
                        while !text.is_char_boundary(index) {
                            index -= 1;
                        }
                        cosmic_text::Cursor::new(line, index)
                    };
                    let (cursor, anchor) = (to_cursor(cursor), to_cursor(anchor));

                    editor.set_cursor(cursor);
                    editor.set_selection(if anchor == cursor {
                        cosmic_text::Selection::None
                    } else {
                        cosmic_text::Selection::Normal(anchor)
                    });
                }
                Action::Click(position) => {
                    editor.action(
                        font_system.raw(),
                        cosmic_text::Action::Click {
                            x: (position.x * internal.hint_factor) as i32,
                            y: (position.y * internal.hint_factor) as i32,
                        },
                    );
                    internal.is_at_edge = aim_cursor(editor, position, internal.hint_factor);
                }
                Action::Drag(position) => {
                    editor.action(
                        font_system.raw(),
                        cosmic_text::Action::Drag {
                            x: (position.x * internal.hint_factor) as i32,
                            y: (position.y * internal.hint_factor) as i32,
                        },
                    );
                    internal.is_at_edge = aim_cursor(editor, position, internal.hint_factor);

                    // Deselect if selection matches cursor position
                    if let Some((start, end)) = editor.selection_bounds()
                        && start.line == end.line
                        && start.index == end.index
                    {
                        editor.set_selection(cosmic_text::Selection::None);
                    }
                }
                Action::Scroll { lines } => {
                    let buffer = buffer_from_editor(editor);
                    let line_height = buffer.metrics().line_height;
                    let (offset, max_scroll) = scroll_extent(buffer);
                    // `vertical` counts from the top of `scroll.line`, so the lines
                    // above that one are below zero.
                    let above = offset - buffer.scroll().vertical;

                    editor.action(
                        font_system.raw(),
                        cosmic_text::Action::Scroll {
                            pixels: lines as f32 * line_height,
                        },
                    );

                    // Clamp scroll to valid bounds (cosmic_text doesn't do this)
                    let buffer_mut = buffer_mut_from_editor(editor);
                    let mut scroll_after = buffer_mut.scroll();
                    let clamped_vertical = scroll_after.vertical.clamp(-above, max_scroll);

                    if (scroll_after.vertical - clamped_vertical).abs() > 0.001 {
                        scroll_after.vertical = clamped_vertical;
                        buffer_mut.set_scroll(scroll_after);
                    }
                }
                Action::Focus => {
                    // Focus is handled by the widget layer, not the editor
                }
            }
        });
    }

    fn move_to(&mut self, cursor: Cursor) {
        self.with_internal_mut(|internal| {
            internal.is_at_edge = false;

            // TODO: Expose `Affinity`
            internal.editor.set_cursor(cosmic_text::Cursor {
                line: cursor.position.line,
                index: cursor.position.column,
                affinity: cosmic_text::Affinity::Before,
            });

            if let Some(selection) = cursor.selection {
                internal
                    .editor
                    .set_selection(cosmic_text::Selection::Normal(cosmic_text::Cursor {
                        line: selection.line,
                        index: selection.column,
                        affinity: cosmic_text::Affinity::Before,
                    }));
            }
        });
    }

    fn bounds(&self) -> Size {
        self.internal().bounds
    }

    fn min_bounds(&self) -> Size {
        let internal = self.internal();

        let (bounds, _has_rtl) = text::measure(buffer_from_editor(&internal.editor));

        bounds * (1.0 / internal.hint_factor)
    }

    fn visual_line_count(
        &mut self,
        width: f32,
        font: Font,
        size: Pixels,
        line_height: LineHeight,
        wrapping: Wrapping,
    ) -> usize {
        self.with_internal_mut(|internal| {
            let mut font_system = text::font_system().write().expect("Write font system");

            // The hinting stays as the last layout left it: it follows the
            // window's scale, which only a layout knows.
            let hint_factor = internal.hint.then_some(internal.hint_factor);
            let hinting_changed = restyle(
                internal,
                &mut font_system,
                font,
                size,
                line_height,
                wrapping,
                hint_factor,
            );
            debug_assert!(!hinting_changed);

            // Lay out at this width as the next layout will, so that layout
            // finds every line ready. The buffer's own width is the one to
            // compare with: `internal.bounds` starts at zero, which would
            // read as already set on an editor never laid out. The next
            // layout sets the bounds, and costs nothing for a width it finds set.
            let buffer = buffer_mut_from_editor(&mut internal.editor);
            let width = Some(width * internal.hint_factor);

            if buffer.size().0 != width {
                let height = buffer.size().1;

                buffer.set_size(font_system.raw(), width, height);
            }

            let buffer = buffer_mut_from_editor(&mut internal.editor);

            (0..buffer.lines.len())
                .map(|line| {
                    buffer
                        .line_layout(font_system.raw(), line)
                        .map_or(1, |layout| layout.len().max(1))
                })
                .sum::<usize>()
                .max(1)
        })
    }

    fn hint_factor(&self) -> Option<f32> {
        let internal = self.internal();

        internal.hint.then_some(internal.hint_factor)
    }

    fn set_letter_spacing(&mut self, new_letter_spacing: Option<Pixels>) {
        let new_letter_spacing = new_letter_spacing.map(|spacing| spacing.0);

        if new_letter_spacing != self.internal().letter_spacing_px {
            self.with_internal_mut(|internal| {
                internal.letter_spacing_px = new_letter_spacing;
            });
        }
    }

    fn update(
        &mut self,
        new_bounds: Size,
        new_font: Font,
        new_size: Pixels,
        new_line_height: LineHeight,
        new_wrapping: Wrapping,
        new_hint_factor: Option<f32>,
        new_highlighter: &mut impl Highlighter,
    ) {
        // Changing the contents gives them a new identity, which draws them again, and
        // copies them while a capture holds them.
        let is_laid_out = self.internal().is_laid_out(
            new_bounds,
            new_font,
            new_size,
            new_line_height,
            new_wrapping,
            text::hint_factor(new_size, new_hint_factor),
        );
        if is_laid_out {
            return;
        }

        self.with_internal_mut(|internal| {
            let mut font_system = text::font_system().write().expect("Write font system");

            let hinting_changed = restyle(
                internal,
                &mut font_system,
                new_font,
                new_size,
                new_line_height,
                new_wrapping,
                text::hint_factor(new_size, new_hint_factor),
            );

            let buffer = buffer_mut_from_editor(&mut internal.editor);

            if new_bounds != internal.bounds || hinting_changed {
                log::trace!("Updating size of `Editor`...");

                buffer.set_size(
                    font_system.raw(),
                    Some(new_bounds.width * internal.hint_factor),
                    Some(new_bounds.height * internal.hint_factor),
                );

                internal.bounds = new_bounds;
            }

            if let Some(topmost_line_changed) = internal.topmost_line_changed.take() {
                log::trace!(
                    "Notifying highlighter of line \
                    change: {topmost_line_changed}"
                );

                new_highlighter.change_line(topmost_line_changed);
            }

            internal.editor.shape_as_needed(font_system.raw(), false);
            internal.settled = true;

            // Clamp the scroll offset to the content, the way `Action::Scroll`
            // above already does.
            //
            // `shape_as_needed` scrolls the cursor into view against the bounds
            // THIS layout happens to have — and `perform` does no shaping, so an
            // edit's scroll is decided by the next layout, whatever size that is.
            // cosmic-text then only pulls an over-scroll back when `scroll.line`
            // is past the first line (`Buffer::shape_until_scroll`), so a single
            // wrapped line — a dictated sentence, a long paste — keeps an offset
            // measured for a narrower or shorter viewport, and the text sits
            // above the editor with nothing but a user scroll to recover it.
            {
                let buffer = buffer_mut_from_editor(&mut internal.editor);
                let mut scroll = buffer.scroll();

                if let Some(max) = max_scroll(buffer)
                    && scroll.line == 0
                    && scroll.vertical > max
                {
                    scroll.vertical = max;
                    buffer.set_scroll(scroll);
                    internal.settled = false;
                }
            }
        });
    }

    fn highlight<H: Highlighter>(
        &mut self,
        font: Self::Font,
        highlighter: &mut H,
        format_highlight: impl Fn(&H::Highlight) -> highlighter::Format<Self::Font>,
    ) {
        let internal = self.internal();
        let buffer = buffer_from_editor(&internal.editor);

        let scroll = buffer.scroll();
        let mut window = (internal.bounds.height * internal.hint_factor
            / buffer.metrics().line_height)
            .ceil() as i32;

        let last_visible_line = buffer
            .lines
            .get(scroll.line..)
            .unwrap_or_default()
            .iter()
            .enumerate()
            .find_map(|(i, line)| {
                let visible_lines = line.layout_opt()?.len() as i32;

                if window > visible_lines {
                    window -= visible_lines;
                    None
                } else {
                    Some(scroll.line + i)
                }
            })
            .unwrap_or(buffer.lines.len().saturating_sub(1));

        let current_line = highlighter.current_line();

        if current_line > last_visible_line {
            return;
        }

        let mut internal = self.take_internal();
        internal.settled = false;
        internal.ink = OnceLock::new();

        let mut font_system = text::font_system().write().expect("Write font system");

        let letter_spacing = internal.letter_spacing;
        let attributes = to_attributes(font, letter_spacing);
        let hint_factor = internal.hint_factor;

        for line in &mut buffer_mut_from_editor(&mut internal.editor).lines
            [current_line..=last_visible_line]
        {
            let mut list = cosmic_text::AttrsList::new(&attributes);
            let spans: Vec<_> = highlighter.highlight_line(line.text()).collect();

            for (range, highlight) in spans {
                let format = format_highlight(&highlight);
                let metrics = highlighter.metrics(&highlight);

                if format.color.is_some()
                    || format.font.is_some()
                    || format.underline
                    || format.strikethrough
                    || format.background.is_some()
                    || metrics.is_some()
                {
                    let mut attrs = if let Some(font) = format.font {
                        to_attributes(font, letter_spacing)
                    } else {
                        attributes.clone()
                    };
                    attrs.color_opt = format.color.map(text::to_color);
                    if format.underline {
                        attrs.underline_opt = Some(cosmic_text::Decoration::new());
                    }
                    if format.strikethrough {
                        attrs.strikethrough_opt = Some(cosmic_text::Decoration::new());
                    }
                    attrs.background_opt = format.background.map(text::to_color);
                    if let Some(metrics) = metrics {
                        attrs = attrs.metrics(cosmic_text::Metrics::new(
                            metrics.size * hint_factor,
                            metrics.line_height * hint_factor,
                        ));
                    }
                    list.add_span(range, &attrs);
                }
            }

            let _ = line.set_attrs_list(list);
        }

        internal.editor.shape_as_needed(font_system.raw(), false);

        // Shaping lays out only the visible lines again. `selection` also
        // measures the lines between a caret above the viewport and the
        // viewport, so lay out the ones reset above too.
        let cursor_line = internal.editor.cursor().line;
        let buffer = buffer_mut_from_editor(&mut internal.editor);

        for line in current_line.max(cursor_line)..buffer.scroll().line {
            let _ = buffer.line_layout(font_system.raw(), line);
        }

        // The lines were laid out again, maybe at new sizes: a cached caret or
        // selection is measured off the old layout.
        let _ = internal
            .selection
            .write()
            .expect("Write to cursor cache")
            .take();

        self.0 = Some(Arc::new(internal));
    }
}

/// Gives the editor's text the font, size, line height and wrapping it is
/// shown with, and whether that changed its hinting.
fn restyle(
    internal: &mut Internal,
    font_system: &mut text::FontSystem,
    new_font: Font,
    new_size: Pixels,
    new_line_height: LineHeight,
    new_wrapping: Wrapping,
    new_hint_factor: Option<f32>,
) -> bool {
    let buffer = buffer_mut_from_editor(&mut internal.editor);

    if font_system.version() != internal.version {
        log::trace!("Updating `FontSystem` of `Editor`...");

        for line in buffer.lines.iter_mut() {
            line.reset();
        }

        internal.version = font_system.version();
        internal.topmost_line_changed = Some(0);
    }

    // Letter spacing is held in EM, which is what cosmic-text takes
    // and what stays true when hinting scales the size.
    let new_letter_spacing = internal
        .letter_spacing_px
        .filter(|_| new_size.0 > 0.0)
        .map(|spacing| spacing / new_size.0);

    if new_font != internal.font || new_letter_spacing != internal.letter_spacing {
        log::trace!("Updating font of `Editor`...");

        let attributes = to_attributes(new_font, new_letter_spacing);

        for line in buffer.lines.iter_mut() {
            let _ = line.set_attrs_list(cosmic_text::AttrsList::new(&attributes));
        }

        internal.font = new_font;
        internal.letter_spacing = new_letter_spacing;
        internal.topmost_line_changed = Some(0);
    }

    let metrics = buffer.metrics();
    let new_line_height = new_line_height.to_absolute(new_size);
    let mut hinting_changed = false;

    if new_hint_factor != internal.hint.then_some(internal.hint_factor) {
        internal.hint = new_hint_factor.is_some();
        internal.hint_factor = new_hint_factor.unwrap_or(1.0);

        buffer.set_hinting(
            font_system.raw(),
            if internal.hint {
                cosmic_text::Hinting::Enabled
            } else {
                cosmic_text::Hinting::Disabled
            },
        );

        hinting_changed = true;
    }

    if new_size.0 != metrics.font_size
        || new_line_height.0 != metrics.line_height
        || hinting_changed
    {
        log::trace!("Updating `Metrics` of `Editor`...");

        buffer.set_metrics(
            font_system.raw(),
            cosmic_text::Metrics::new(
                new_size.0 * internal.hint_factor,
                new_line_height.0 * internal.hint_factor,
            ),
        );
    }

    let new_wrap = text::to_wrap(new_wrapping);

    if new_wrap != buffer.wrap() {
        log::trace!("Updating `Wrap` strategy of `Editor`...");

        buffer.set_wrap(font_system.raw(), new_wrap);
    }

    hinting_changed
}

/// The attributes of a font with letter spacing in EM, which is how the
/// editor holds it — `text::to_attributes_with_spacing` takes pixels.
fn to_attributes(font: Font, letter_spacing: Option<f32>) -> cosmic_text::Attrs<'static> {
    let attributes = text::to_attributes(font);
    match letter_spacing {
        Some(em) => text::with_letter_spacing(attributes, em),
        None => attributes,
    }
}

impl Default for Editor {
    fn default() -> Self {
        Self(Some(Arc::new(Internal::default())))
    }
}

impl PartialEq for Internal {
    fn eq(&self, other: &Self) -> bool {
        self.font == other.font
            && self.bounds == other.bounds
            && buffer_from_editor(&self.editor).metrics()
                == buffer_from_editor(&other.editor).metrics()
    }
}

impl Default for Internal {
    fn default() -> Self {
        Self {
            editor: cosmic_text::Editor::new(cosmic_text::Buffer::new_empty(
                cosmic_text::Metrics {
                    font_size: 1.0,
                    line_height: 1.0,
                },
            )),
            selection: RwLock::new(None),
            font: Font::default(),
            letter_spacing_px: None,
            letter_spacing: None,
            bounds: Size::ZERO,
            topmost_line_changed: None,
            hint: false,
            hint_factor: 1.0,
            version: text::Version::default(),
            settled: false,
            is_at_edge: false,
            ink: OnceLock::new(),
        }
    }
}

impl Internal {
    /// The same settings around another text.
    fn with_editor(&self, editor: cosmic_text::Editor<'static>) -> Self {
        Self {
            editor,
            selection: RwLock::default(),
            font: self.font,
            letter_spacing_px: self.letter_spacing_px,
            letter_spacing: self.letter_spacing,
            bounds: self.bounds,
            topmost_line_changed: self.topmost_line_changed,
            hint: self.hint,
            hint_factor: self.hint_factor,
            version: self.version,
            settled: self.settled,
            is_at_edge: self.is_at_edge,
            ink: OnceLock::new(),
        }
    }

    /// Whether `update` has nothing to do for these values.
    fn is_laid_out(
        &self,
        bounds: Size,
        font: Font,
        size: Pixels,
        line_height: LineHeight,
        wrapping: Wrapping,
        hint_factor: Option<f32>,
    ) -> bool {
        let buffer = buffer_from_editor(&self.editor);
        let metrics = buffer.metrics();
        let letter_spacing = self
            .letter_spacing_px
            .filter(|_| size.0 > 0.0)
            .map(|spacing| spacing / size.0);

        self.settled
            && self.topmost_line_changed.is_none()
            && self.bounds == bounds
            && self.font == font
            && self.letter_spacing == letter_spacing
            && self.hint.then_some(self.hint_factor) == hint_factor
            && metrics.font_size == size.0 * self.hint_factor
            && metrics.line_height == line_height.to_absolute(size).0 * self.hint_factor
            && buffer.wrap() == text::to_wrap(wrapping)
            && text::font_system()
                .read()
                .expect("Read font system")
                .version()
                == self.version
    }
}

impl fmt::Debug for Internal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Internal")
            .field("font", &self.font)
            .field("bounds", &self.bounds)
            .finish()
    }
}

/// A weak reference to an [`Editor`].
#[derive(Debug, Clone)]
pub struct Weak {
    raw: sync::Weak<Internal>,
    /// The bounds of the [`Editor`].
    pub bounds: Size,
}

impl Weak {
    /// Tries to update the reference into an [`Editor`].
    pub fn upgrade(&self) -> Option<Editor> {
        self.raw.upgrade().map(Some).map(Editor)
    }

    /// Copies the lines the [`Editor`] shows now, to draw them later.
    ///
    /// While something holds the [`Editor`] itself, its next change copies the whole text.
    pub fn visible(&self) -> Option<Editor> {
        let shared = self.raw.upgrade()?;
        let buffer = buffer_from_editor(&shared.editor);
        let scroll = buffer.scroll();
        let end = buffer
            .layout_runs()
            .last()
            .map_or(scroll.line, |run| run.line_i + 1);
        let (width, height) = buffer.size();

        let mut visible = cosmic_text::Buffer::new_empty(buffer.metrics());
        visible.set_size(
            text::font_system()
                .write()
                .expect("Write font system")
                .raw(),
            width,
            height,
        );
        visible.lines = buffer
            .lines
            .get(scroll.line..end)
            .unwrap_or_default()
            .to_vec();
        visible.set_scroll(cosmic_text::Scroll { line: 0, ..scroll });

        Some(Editor(Some(Arc::new(
            shared.with_editor(cosmic_text::Editor::new(visible)),
        ))))
    }
}

impl PartialEq for Weak {
    /// The same editor, still alive and unchanged: two editors can look alike to
    /// [`Internal`]'s equality and hold different text. One that changes moves, and the weak
    /// reference keeps its old address from being reused.
    fn eq(&self, other: &Self) -> bool {
        self.raw.strong_count() > 0 && sync::Weak::ptr_eq(&self.raw, &other.raw)
    }
}

fn highlight_line(
    line: &cosmic_text::BufferLine,
    from: usize,
    to: usize,
) -> impl Iterator<Item = Vec<(f32, f32)>> + '_ {
    let layout = line.layout_opt().map(Vec::as_slice).unwrap_or_default();

    layout.iter().map(move |visual_line| {
        if let Some(bidi) = bidi_line(line, visual_line) {
            return bidi.pieces(from..to);
        }

        let start = visual_line
            .glyphs
            .first()
            .map(|glyph| glyph.start)
            .unwrap_or(0);
        let end = visual_line
            .glyphs
            .last()
            .map(|glyph| glyph.end)
            .unwrap_or(0);

        let range = start.max(from)..end.min(to);

        if range.is_empty() {
            Vec::new()
        } else {
            let first_glyph = visual_line
                .glyphs
                .iter()
                .position(|glyph| range.start <= glyph.start)
                .unwrap_or(0);

            let mut glyphs = visual_line.glyphs.iter();

            let x = glyphs.by_ref().take(first_glyph).map(|glyph| glyph.w).sum();

            let width: f32 = glyphs
                .take_while(|glyph| range.end > glyph.start)
                .map(|glyph| glyph.w)
                .sum();

            vec![(x, width)]
        }
    })
}

/// Where the letters of `visual_line` of `line` are drawn, if some of its text
/// is read from right to left.
fn bidi_line(
    line: &cosmic_text::BufferLine,
    visual_line: &cosmic_text::LayoutLine,
) -> Option<bidi::Line> {
    let is_rtl = line.shape_opt().is_some_and(|shape| shape.rtl);

    text::bidi_line(line.text(), is_rtl, &visual_line.glyphs, 1.0)
}

fn to_place(cursor: cosmic_text::Cursor) -> bidi::Place {
    bidi::Place {
        byte: cursor.index,
        affinity: match cursor.affinity {
            cosmic_text::Affinity::Before => bidi::Affinity::Before,
            cosmic_text::Affinity::After => bidi::Affinity::After,
        },
    }
}

fn to_cursor(line: usize, place: bidi::Place) -> cosmic_text::Cursor {
    cosmic_text::Cursor::new_with_affinity(
        line,
        place.byte,
        match place.affinity {
            bidi::Affinity::Before => cosmic_text::Affinity::Before,
            bidi::Affinity::After => cosmic_text::Affinity::After,
        },
    )
}

/// The cursor nearest to `(x, y)`, in physical pixels.
fn hit(buffer: &cosmic_text::Buffer, x: f32, y: f32) -> Option<cosmic_text::Cursor> {
    bidi_hit(buffer, x, y).or_else(|| buffer.hit(x, y))
}

/// As [`hit`], on a line with right-to-left text only.
fn bidi_hit(buffer: &cosmic_text::Buffer, x: f32, y: f32) -> Option<cosmic_text::Cursor> {
    let run = buffer
        .layout_runs()
        .find(|run| (run.line_top..run.line_top + run.line_height).contains(&y))?;
    let line = text::bidi_line(run.text, run.rtl, run.glyphs, 1.0)?;
    let mut place = line.place_at(x);

    // At an edge where the text goes on in another line, the cursor stays in this one.
    if place.byte == line.start().byte && place.byte > 0 {
        place.affinity = bidi::Affinity::After;
    } else if place.byte == line.end().byte && place.byte < run.text.len() {
        place.affinity = bidi::Affinity::Before;
    }

    Some(to_cursor(run.line_i, place))
}

/// The `cursor` as it is drawn: at the edge where its line ends, or at a letter.
fn placed(cursor: cosmic_text::Cursor, is_at_edge: bool) -> cosmic_text::Cursor {
    if is_at_edge {
        cosmic_text::Cursor {
            affinity: cosmic_text::Affinity::After,
            ..cursor
        }
    } else {
        cursor
    }
}

/// Moves the cursor of `editor` to a `cursor` as it is drawn. Returns whether that
/// is the edge where its line ends, which `cosmic_text` has no cursor for.
fn place_cursor(
    editor: &mut cosmic_text::Editor<'static>,
    mut cursor: cosmic_text::Cursor,
) -> bool {
    let is_at_edge = cursor.affinity == cosmic_text::Affinity::After
        && buffer_from_editor(editor)
            .lines
            .get(cursor.line)
            .is_some_and(|line| cursor.index >= line.text().len());

    if is_at_edge {
        cursor.affinity = cosmic_text::Affinity::Before;
    }
    editor.set_cursor(cursor);

    is_at_edge && is_in_rtl(editor)
}

/// Whether the line of the cursor has right-to-left text.
fn is_in_rtl(editor: &cosmic_text::Editor<'static>) -> bool {
    buffer_from_editor(editor)
        .lines
        .get(editor.cursor().line)
        .is_some_and(|line| bidi::has_rtl(line.text()))
}

/// Puts the cursor where `position` points, if that is on a line with
/// right-to-left text: `cosmic_text` puts it at another letter where the
/// direction changes. Returns whether that is where the line ends.
fn aim_cursor(
    editor: &mut cosmic_text::Editor<'static>,
    position: Point,
    hint_factor: f32,
) -> bool {
    let (x, y) = (position.x * hint_factor, position.y * hint_factor);

    bidi_hit(buffer_from_editor(editor), x, y).is_some_and(|cursor| place_cursor(editor, cursor))
}

/// Keeps the cursor at the text just put in, not at the letter after it, on a
/// line with right-to-left text: they may be drawn apart.
fn stay_at_typed(editor: &mut cosmic_text::Editor<'static>) {
    if is_in_rtl(editor) {
        let cursor = editor.cursor();

        editor.set_cursor(cosmic_text::Cursor {
            affinity: cosmic_text::Affinity::Before,
            ..cursor
        });
    }
}

/// Moves the cursor by `motion`, from where its line ends if it `is_at_edge`.
/// Returns whether it is where a line ends then.
fn move_cursor(
    editor: &mut cosmic_text::Editor<'static>,
    font_system: &mut cosmic_text::FontSystem,
    motion: Motion,
    is_at_edge: bool,
) -> bool {
    if matches!(motion, Motion::Left | Motion::Right)
        && let Some(next) = step(
            buffer_from_editor(editor),
            placed(editor.cursor(), is_at_edge),
            motion.direction(),
        )
    {
        return place_cursor(editor, next);
    }

    editor.action(font_system, cosmic_text::Action::Motion(to_motion(motion)));

    if !is_in_rtl(editor) {
        return false;
    }

    // `cosmic_text` keeps the letter the cursor stood at.
    let affinity = match motion {
        Motion::Home | Motion::DocumentStart => cosmic_text::Affinity::Before,
        Motion::End | Motion::DocumentEnd => cosmic_text::Affinity::After,
        _ => return false,
    };

    let cursor = editor.cursor();

    place_cursor(editor, cosmic_text::Cursor { affinity, ..cursor })
}

/// The next cursor to the given side as the eye sees it, on a line with
/// right-to-left text.
fn step(
    buffer: &cosmic_text::Buffer,
    cursor: cosmic_text::Cursor,
    side: Direction,
) -> Option<cosmic_text::Cursor> {
    let line = buffer.lines.get(cursor.line)?;
    let layout = line.layout_opt()?;
    let (visual_line, _) = visual_position(layout, cursor);
    let bidi = bidi_line(line, layout.get(visual_line)?)?;

    if let Some(place) = bidi.step(to_place(cursor), side) {
        return Some(to_cursor(cursor.line, place));
    }

    // Past the line's edge, reading goes on in the line below or above.
    let is_forward = (side == Direction::Left) == bidi.is_rtl();
    let start_of =
        |glyphs: &[cosmic_text::LayoutGlyph]| glyphs.iter().map(|glyph| glyph.start).min();
    let end_of = |glyphs: &[cosmic_text::LayoutGlyph]| glyphs.iter().map(|glyph| glyph.end).max();

    Some(if is_forward {
        if let Some(below) = layout.get(visual_line + 1) {
            let start = start_of(&below.glyphs).unwrap_or(cursor.index);
            cosmic_text::Cursor::new_with_affinity(cursor.line, start, cosmic_text::Affinity::After)
        } else if cursor.line + 1 < buffer.lines.len() {
            cosmic_text::Cursor::new_with_affinity(cursor.line + 1, 0, cosmic_text::Affinity::After)
        } else {
            cursor
        }
    } else if let Some(above) = visual_line.checked_sub(1).and_then(|i| layout.get(i)) {
        let end = end_of(&above.glyphs).unwrap_or(cursor.index);
        cosmic_text::Cursor::new_with_affinity(cursor.line, end, cosmic_text::Affinity::Before)
    } else if let Some(above) = cursor.line.checked_sub(1) {
        cosmic_text::Cursor::new_with_affinity(
            above,
            buffer.lines[above].text().len(),
            cosmic_text::Affinity::Before,
        )
    } else {
        cursor
    })
}

/// Whether the text from `start` to `end` is drawn with its end on the left.
fn ends_on_the_left(
    buffer: &cosmic_text::Buffer,
    start: cosmic_text::Cursor,
    end: cosmic_text::Cursor,
) -> bool {
    let Some(line) = buffer.lines.get(start.line) else {
        return false;
    };
    let layout = line.layout_opt().map(Vec::as_slice).unwrap_or_default();
    let (visual_line, _) = visual_position(layout, start);
    let Some(bidi) = layout
        .get(visual_line)
        .and_then(|visual_line| bidi_line(line, visual_line))
    else {
        return false;
    };
    if start.line == end.line && visual_position(layout, end).0 == visual_line {
        bidi.caret(to_place(end)) < bidi.caret(to_place(start))
    } else {
        bidi.is_rtl()
    }
}

/// The height of a visual line: the buffer's, or taller where a highlight's
/// [`highlighter::Metrics`] made it so.
fn layout_line_height(buffer: &cosmic_text::Buffer, layout_line: &cosmic_text::LayoutLine) -> f32 {
    layout_line
        .line_height_opt
        .unwrap_or(buffer.metrics().line_height)
}

/// The height of every visual line of a buffer line together; none when it
/// has not been laid out.
fn line_layout_height(buffer: &cosmic_text::Buffer, line: &cosmic_text::BufferLine) -> f32 {
    line.layout_opt()
        .map(|layout| {
            layout
                .iter()
                .map(|layout_line| layout_line_height(buffer, layout_line))
                .sum()
        })
        .unwrap_or_default()
}

/// The top and the height of a buffer line's `visual_line`, measured from the
/// top of the viewport, in buffer pixels.
fn visual_line_bounds(buffer: &cosmic_text::Buffer, line: usize, visual_line: usize) -> (f32, f32) {
    let mut scroll = buffer.scroll();
    // Until the next layout, an edit can leave the scroll past the text.
    scroll.line = scroll.line.min(buffer.lines.len());

    let mut top = -scroll.vertical;

    if scroll.line <= line {
        top += buffer.lines[scroll.line..line]
            .iter()
            .map(|line| line_layout_height(buffer, line))
            .sum::<f32>();
    } else {
        top -= buffer.lines[line..scroll.line]
            .iter()
            .map(|line| line_layout_height(buffer, line))
            .sum::<f32>();
    }

    let layout = buffer.lines[line]
        .layout_opt()
        .map(Vec::as_slice)
        .unwrap_or_default();

    top += layout
        .iter()
        .take(visual_line)
        .map(|layout_line| layout_line_height(buffer, layout_line))
        .sum::<f32>();

    let height = layout
        .get(visual_line)
        .map_or(buffer.metrics().line_height, |layout_line| {
            layout_line_height(buffer, layout_line)
        });

    (top, height)
}

fn to_motion(motion: Motion) -> cosmic_text::Motion {
    match motion {
        Motion::Left => cosmic_text::Motion::Left,
        Motion::Right => cosmic_text::Motion::Right,
        Motion::Up => cosmic_text::Motion::Up,
        Motion::Down => cosmic_text::Motion::Down,
        Motion::WordLeft => cosmic_text::Motion::LeftWord,
        Motion::WordRight => cosmic_text::Motion::RightWord,
        Motion::PreviousWord => cosmic_text::Motion::PreviousWord,
        Motion::NextWord => cosmic_text::Motion::NextWord,
        Motion::Home => cosmic_text::Motion::Home,
        Motion::End => cosmic_text::Motion::End,
        Motion::PageUp => cosmic_text::Motion::PageUp,
        Motion::PageDown => cosmic_text::Motion::PageDown,
        Motion::DocumentStart => cosmic_text::Motion::BufferStart,
        Motion::DocumentEnd => cosmic_text::Motion::BufferEnd,
    }
}

/// Where the caret is drawn for `cursor`, in logical pixels.
fn caret_point(
    buffer: &cosmic_text::Buffer,
    cursor: cosmic_text::Cursor,
    hint_factor: f32,
) -> Point {
    // A line laid out again off screen has no layout until it is
    // shaped: measure it as an empty line rather than panic.
    let line = buffer.lines.get(cursor.line);
    let layout = line
        .and_then(cosmic_text::BufferLine::layout_opt)
        .map(Vec::as_slice)
        .unwrap_or_default();

    let (visual_line, mut offset) = visual_position(layout, cursor);

    if let Some(bidi) = line
        .zip(layout.get(visual_line))
        .and_then(|(line, visual_line)| bidi_line(line, visual_line))
    {
        offset = bidi.caret(to_place(cursor));

        // Such a line starts at the right edge, where a caret would be cut off.
        if let (Some(width), _) = buffer.size()
            && offset <= width
        {
            offset = offset.min(width - hint_factor).max(0.0);
        }
    }

    let (y, _) = visual_line_bounds(buffer, cursor.line, visual_line);

    Point::new(offset / hint_factor, y / hint_factor)
}

/// Which line of `layout` has `cursor`, and how far in it is if the text is read
/// from left to right.
fn visual_position(
    layout: &[cosmic_text::LayoutLine],
    cursor: cosmic_text::Cursor,
) -> (usize, f32) {
    let mut lines = layout.iter().enumerate();

    lines
        .find_map(|(i, line)| {
            // In mixed-direction text the first glyph may not start the line.
            let glyphs = line.glyphs.iter();
            let start = glyphs.clone().map(|glyph| glyph.start).min().unwrap_or(0);
            let end = glyphs.map(|glyph| glyph.end).max().unwrap_or(0);

            let is_cursor_before_start = i > 0 && start > cursor.index;

            let is_cursor_before_end = match cursor.affinity {
                cosmic_text::Affinity::Before => cursor.index <= end,
                cosmic_text::Affinity::After => cursor.index < end,
            };

            if is_cursor_before_start {
                // Sometimes, the glyph we are looking for is right
                // between lines. This can happen when a line wraps
                // on a space.
                // In that case, we can assume the cursor is at the
                // end of the previous line.
                Some((i - 1, layout[i - 1].w))
            } else if is_cursor_before_end {
                let offset = line
                    .glyphs
                    .iter()
                    .take_while(|glyph| cursor.index > glyph.start)
                    .map(|glyph| glyph.w)
                    .sum();

                Some((i, offset))
            } else {
                None
            }
        })
        .unwrap_or((
            layout.len().saturating_sub(1),
            layout.last().map(|line| line.w).unwrap_or(0.0),
        ))
}

/// Moves the selection to the text at `(x, y)`, in physical pixels, as one
/// change: the span from the selection to the target is pasted over in its
/// new order, so a single undo puts it back. The moved text stays selected.
fn move_selection(
    editor: &mut cosmic_text::Editor<'static>,
    font_system: &mut cosmic_text::FontSystem,
    x: f32,
    y: f32,
) {
    let Some((start, end)) = editor.selection_bounds() else {
        return;
    };
    let Some(target) = hit(buffer_from_editor(editor), x, y) else {
        return;
    };
    let key = |c: cosmic_text::Cursor| (c.line, c.index);
    if key(target) >= key(start) && key(target) <= key(end) {
        return;
    }
    let Some(moved) = editor.copy_selection() else {
        return;
    };
    let mut text_between = |from: cosmic_text::Cursor, to: cosmic_text::Cursor| {
        editor.set_cursor(to);
        editor.set_selection(cosmic_text::Selection::Normal(from));
        editor.copy_selection().unwrap_or_default()
    };
    let before = key(target) < key(start);
    let (low, high, between) = if before {
        (target, end, text_between(target, start))
    } else {
        (start, target, text_between(end, target))
    };
    let replacement = if before {
        format!("{moved}{between}")
    } else {
        format!("{between}{moved}")
    };
    editor.set_cursor(high);
    editor.set_selection(cosmic_text::Selection::Normal(low));
    editor.action(font_system, cosmic_text::Action::Paste(replacement));
    let (from, to) = if before {
        (low, advance(low, &moved))
    } else {
        (advance(low, &between), editor.cursor())
    };
    editor.set_cursor(to);
    editor.set_selection(cosmic_text::Selection::Normal(from));
}

/// The cursor after `text` is inserted at `cursor`, its lines split on `\n`
/// as [`cosmic_text::Editor::copy_selection`] joins them.
fn advance(cursor: cosmic_text::Cursor, text: &str) -> cosmic_text::Cursor {
    match text.rsplit_once('\n') {
        Some((head, last)) => cosmic_text::Cursor {
            line: cursor.line + head.matches('\n').count() + 1,
            index: last.len(),
            ..cursor
        },
        None => cosmic_text::Cursor {
            index: cursor.index + text.len(),
            ..cursor
        },
    }
}

/// The byte range `before` bytes before `index` to `after` bytes after it, widened to char
/// boundaries and kept inside `text`.
fn surrounding_range(text: &str, index: usize, before: usize, after: usize) -> (usize, usize) {
    let index = index.min(text.len());
    let mut start = index.saturating_sub(before);
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = index.saturating_add(after).min(text.len());
    while !text.is_char_boundary(end) {
        end += 1;
    }
    (start, end)
}

fn buffer_from_editor<'a, 'b>(editor: &'a impl cosmic_text::Edit<'b>) -> &'a cosmic_text::Buffer
where
    'b: 'a,
{
    match editor.buffer_ref() {
        cosmic_text::BufferRef::Owned(buffer) => buffer,
        cosmic_text::BufferRef::Borrowed(buffer) => buffer,
        cosmic_text::BufferRef::Arc(buffer) => buffer,
    }
}

fn buffer_mut_from_editor<'a, 'b>(
    editor: &'a mut impl cosmic_text::Edit<'b>,
) -> &'a mut cosmic_text::Buffer
where
    'b: 'a,
{
    match editor.buffer_ref_mut() {
        cosmic_text::BufferRef::Owned(buffer) => buffer,
        cosmic_text::BufferRef::Borrowed(buffer) => buffer,
        cosmic_text::BufferRef::Arc(_buffer) => unreachable!(),
    }
}

/// Held by a test that loads a font, or that needs none loaded while it runs: a new font lays
/// out every text again.
#[cfg(test)]
static FONTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    use crate::core::text::editor::{Editor as _, Motion};
    use crate::core::text::highlighter::PlainText;

    /// One logical line, long enough to wrap at a narrow width and to fit on a
    /// single line at a wide one, in any font.
    const SENTENCE: &str = "remind me to send the quarterly numbers to the finance team";

    const LINE_HEIGHT: f32 = 20.0;
    const NARROW: f32 = 120.0;
    const WIDE: f32 = 4000.0;

    fn update(editor: &mut Editor, bounds: Size, highlighter: &mut PlainText) {
        editor.update(
            bounds,
            Font::DEFAULT,
            Pixels(14.0),
            LineHeight::Absolute(Pixels(LINE_HEIGHT)),
            Wrapping::WordOrGlyph,
            None,
            highlighter,
        );
    }

    fn scroll(editor: &Editor) -> f32 {
        editor.buffer().scroll().vertical
    }

    #[test]
    fn the_visible_copy_shows_the_same_without_the_rest_of_the_text() {
        let shown = |editor: &Editor| {
            editor
                .buffer()
                .layout_runs()
                .map(|run| {
                    format!(
                        "{} {} {:?} {:?}",
                        run.line_top, run.line_y, run.text, run.glyphs
                    )
                })
                .collect::<Vec<_>>()
        };
        let text: String = (0..500)
            .map(|line| format!("{line} {SENTENCE}\n"))
            .collect();

        for text in ["", text.as_str()] {
            let mut editor = Editor::with_text(text);
            for lines in [0, 3, 100, 2000, -50] {
                editor.perform(Action::Scroll { lines });
                update(
                    &mut editor,
                    Size::new(NARROW, 4.5 * LINE_HEIGHT),
                    &mut PlainText,
                );
                let visible = editor.downgrade().visible().expect("alive");

                assert_eq!(shown(&visible), shown(&editor), "scrolled by {lines}");
                assert_eq!(visible.bounds(), editor.bounds());
                assert!(visible.buffer().lines.len() <= 6);
                assert_eq!(Arc::strong_count(editor.internal()), 1, "shared");
            }
        }
    }

    #[test]
    fn weak_references_to_contents_that_changed_differ() {
        let _fonts = FONTS.lock().unwrap_or_else(sync::PoisonError::into_inner);
        let bounds = Size::new(NARROW, 4.0 * LINE_HEIGHT);
        let mut editor = Editor::with_text(SENTENCE);
        update(&mut editor, bounds, &mut PlainText);

        let captured = editor.downgrade();
        let _held = captured.upgrade().expect("alive");
        assert_eq!(captured, editor.downgrade());

        // Nothing is copied while nothing changes.
        editor.set_letter_spacing(None);
        update(&mut editor, bounds, &mut PlainText);
        assert_eq!(captured, editor.downgrade());

        editor.perform(Action::Edit(Edit::Insert('x')));
        update(&mut editor, bounds, &mut PlainText);
        assert_ne!(captured, editor.downgrade());
    }

    #[test]
    fn a_settled_editor_is_laid_out_again_for_other_values() {
        let mut editor = Editor::with_text(SENTENCE);
        update(
            &mut editor,
            Size::new(WIDE, 10.0 * LINE_HEIGHT),
            &mut PlainText,
        );
        update(
            &mut editor,
            Size::new(WIDE, 10.0 * LINE_HEIGHT),
            &mut PlainText,
        );
        let one_line = editor.min_bounds();

        update(
            &mut editor,
            Size::new(NARROW, 10.0 * LINE_HEIGHT),
            &mut PlainText,
        );
        assert!(editor.min_bounds().height > one_line.height);

        update(
            &mut editor,
            Size::new(WIDE, 10.0 * LINE_HEIGHT),
            &mut PlainText,
        );
        editor.set_letter_spacing(Some(Pixels(4.0)));
        update(
            &mut editor,
            Size::new(WIDE, 10.0 * LINE_HEIGHT),
            &mut PlainText,
        );
        assert!(editor.min_bounds().width > one_line.width);
    }

    fn visual_lines(editor: &mut Editor, width: f32) -> usize {
        editor.visual_line_count(
            width,
            Font::DEFAULT,
            Pixels(14.0),
            LineHeight::Absolute(Pixels(LINE_HEIGHT)),
            Wrapping::WordOrGlyph,
        )
    }

    #[test]
    fn visual_lines_match_the_layout_at_that_width() {
        let mut editor = Editor::with_text(&format!("{SENTENCE}\n\n{SENTENCE}"));
        let mut highlighter = PlainText::new(&());

        let narrow = visual_lines(&mut editor, NARROW);
        assert_eq!(visual_lines(&mut editor, WIDE), 3);
        assert_eq!(visual_lines(&mut editor, NARROW), narrow);

        update(&mut editor, Size::new(NARROW, 10_000.0), &mut highlighter);
        assert_eq!(editor.buffer().layout_runs().count(), narrow);
        assert!(narrow > 3, "{narrow} lines at {NARROW} px");
    }

    #[test]
    fn empty_text_takes_one_visual_line() {
        assert_eq!(visual_lines(&mut Editor::with_text(""), NARROW), 1);
    }

    /// The lines of a fresh editor laid out at `width`, with the arguments of
    /// `visual_lines`.
    fn laid_out_lines(text: &str, width: f32) -> usize {
        let mut editor = Editor::with_text(text);

        update(
            &mut editor,
            Size::new(width, 10_000.0),
            &mut PlainText::new(&()),
        );

        editor.buffer().layout_runs().count()
    }

    #[test]
    fn a_never_laid_out_editor_counts_width_zero_as_layout_does() {
        // `internal.bounds` starts at zero, so a width of zero must not be read
        // as already set.
        let text = "hello world";
        let laid_out = laid_out_lines(text, 0.0);

        assert!(laid_out > 1, "{laid_out} lines at 0 px");
        assert_eq!(visual_lines(&mut Editor::with_text(text), 0.0), laid_out);
    }

    #[test]
    fn visual_lines_match_the_layout_for_other_widths_and_texts() {
        let long_word = "a".repeat(200);
        let texts = [
            format!("x {long_word} y"),
            "a\tb\tc\td\te\tf".to_owned(),
            "abc\n".to_owned(),
            "\n\n".to_owned(),
            "one two three four five six\r\nseven".to_owned(),
            "one two three\nfour".to_owned(),
        ];

        for text in &texts {
            for width in [0.5, 40.0, 50.0, NARROW, f32::INFINITY] {
                assert_eq!(
                    visual_lines(&mut Editor::with_text(text), width),
                    laid_out_lines(text, width).max(1),
                    "{text:?} at {width} px",
                );
            }
        }
    }

    #[test]
    fn counting_before_layout_leaves_the_layout_unchanged() {
        let text = format!("{SENTENCE} {SENTENCE} {SENTENCE}");
        let mut plain = Editor::with_text(&text);
        let mut counted = Editor::with_text(&text);

        for editor in [&mut plain, &mut counted] {
            update(editor, Size::new(WIDE, 60.0), &mut PlainText::new(&()));
            editor.perform(Action::Move(Motion::DocumentEnd));
        }

        // A view counts at the new width, then layout follows at that width.
        let _ = visual_lines(&mut counted, NARROW);

        for editor in [&mut plain, &mut counted] {
            update(editor, Size::new(NARROW, 60.0), &mut PlainText::new(&()));
        }

        assert_eq!(plain.cursor().position.line, counted.cursor().position.line);
        assert_eq!(
            plain.cursor().position.column,
            counted.cursor().position.column
        );
        assert_eq!(plain.buffer().scroll(), counted.buffer().scroll());
        assert_eq!(plain.bounds(), counted.bounds());
    }

    #[test]
    fn a_word_selection_reports_the_word_it_covers() {
        let mut editor = Editor::with_text("wonderful afternoon tea");

        editor.perform(Action::Move(Motion::DocumentStart));
        editor.perform(Action::Move(Motion::Right));
        editor.perform(Action::Move(Motion::Right));
        editor.perform(Action::SelectWord);

        let cursor = editor.cursor();
        assert_eq!((cursor.position.line, cursor.position.column), (0, 9));
        assert_eq!(cursor.selection.map(|anchor| anchor.column), Some(0));
        assert_eq!(editor.copy().as_deref(), Some("wonderful"));
    }

    #[test]
    fn a_scroll_measured_for_a_narrow_viewport_does_not_outlive_it() {
        // `perform` does no shaping, so an edit's "scroll the caret into view"
        // lands on whatever bounds the NEXT layout has — which, under an animating
        // parent, can be narrower than the width the text is finally shown at.
        //
        // cosmic-text pulls an over-scroll back only once `scroll.line` is past the
        // first line, and that only happens when the offset covers a whole logical
        // line. An offset shorter than one line, on a single wrapped line, is the
        // gap: it would otherwise hold the text above the viewport for good.
        let mut highlighter = PlainText::new(&());
        let mut editor = Editor::with_text(SENTENCE);

        // How tall the text is when narrow, measured without provoking a scroll.
        update(&mut editor, Size::new(NARROW, 1000.0), &mut highlighter);
        let content = editor.min_bounds().height;
        assert!(
            content > LINE_HEIGHT,
            "the fixture has to wrap at {NARROW}px for this test to mean anything"
        );

        // Short of the content by less than one line, so the caret-into-view scroll
        // is the sub-line offset cosmic-text cannot recover from.
        let viewport = content - (LINE_HEIGHT - 1.0);

        editor.perform(Action::Move(Motion::DocumentEnd));
        update(&mut editor, Size::new(NARROW, viewport), &mut highlighter);
        assert!(
            (scroll(&editor) - (LINE_HEIGHT - 1.0)).abs() < 0.5,
            "the caret should be scrolled into view while the text overflows, got {}",
            scroll(&editor)
        );

        // Wide enough for one line: the text now fits the same viewport, so none of
        // it may be left above it.
        update(&mut editor, Size::new(WIDE, viewport), &mut highlighter);
        assert!(
            scroll(&editor).abs() < 0.5,
            "text that fits the viewport must not be scrolled above it, got {}",
            scroll(&editor)
        );
    }

    #[test]
    fn a_caret_below_the_viewport_is_still_scrolled_to() {
        // The clamp must not cost an editor its ability to follow the caret when
        // the content genuinely does not fit.
        let mut highlighter = PlainText::new(&());
        let mut editor = Editor::with_text(SENTENCE);

        editor.perform(Action::Move(Motion::DocumentEnd));

        let viewport = Size::new(NARROW, LINE_HEIGHT + 1.0);
        update(&mut editor, viewport, &mut highlighter);

        let scrolled = scroll(&editor);
        assert!(scrolled > 0.0, "the caret is below a one-line viewport");

        // Laid out again at the same size: the offset is legitimate and stays.
        update(&mut editor, viewport, &mut highlighter);
        assert!((scroll(&editor) - scrolled).abs() < 0.5);
    }

    /// Lays the first line out at 40px on a 70px line: a heading.
    struct Heading {
        line: usize,
    }

    impl highlighter::Highlighter for Heading {
        type Settings = ();
        type Highlight = bool;
        type Iterator<'a> = std::vec::IntoIter<(std::ops::Range<usize>, bool)>;

        fn new(_settings: &Self::Settings) -> Self {
            Self { line: 0 }
        }

        fn update(&mut self, _new_settings: &Self::Settings) {}

        fn change_line(&mut self, line: usize) {
            self.line = line;
        }

        fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
            let heading = self.line == 0;
            self.line += 1;
            vec![(0..line.len(), heading)].into_iter()
        }

        fn current_line(&self) -> usize {
            self.line
        }

        fn metrics(&self, heading: &bool) -> Option<highlighter::Metrics> {
            heading.then_some(highlighter::Metrics {
                size: 40.0,
                line_height: 70.0,
            })
        }
    }

    #[test]
    fn a_taller_highlighted_line_moves_the_caret_and_selection_below_it() {
        let mut highlighter = Heading::new(&());
        let mut editor = Editor::with_text("Title\nbody");
        let size = Size::new(WIDE, 1000.0);

        editor.perform(Action::Move(Motion::DocumentEnd));
        editor.update(
            size,
            Font::DEFAULT,
            Pixels(14.0),
            LineHeight::Absolute(Pixels(LINE_HEIGHT)),
            Wrapping::WordOrGlyph,
            None,
            &mut highlighter,
        );
        // Asked before the heading is highlighted, as a widget may: the answer
        // must not outlive the layout it was measured on.
        let _ = editor.selection();
        editor.highlight(Font::DEFAULT, &mut highlighter, |_| {
            highlighter::Format::default()
        });

        match editor.selection() {
            Selection::Caret(at) => {
                assert!(
                    (at.y - 70.0).abs() < 0.5,
                    "the caret is under the heading: {at:?}"
                );
            }
            Selection::Range(_) => panic!("nothing is selected"),
        }

        editor.perform(Action::SelectAll);
        match editor.selection() {
            Selection::Range(regions) => {
                assert_eq!(regions.len(), 2);
                assert!((regions[0].height - 70.0).abs() < 0.5, "{regions:?}");
                assert!((regions[1].y - 70.0).abs() < 0.5, "{regions:?}");
                assert!((regions[1].height - LINE_HEIGHT).abs() < 0.5, "{regions:?}");
            }
            Selection::Caret(_) => panic!("everything is selected"),
        }
        assert!((editor.min_bounds().height - (70.0 + LINE_HEIGHT)).abs() < 0.5);
    }

    /// Twenty short lines, one visual line each at any width used here.
    fn twenty_lines() -> String {
        (0..20)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn caret(editor: &Editor) -> Point {
        match editor.selection() {
            Selection::Caret(at) => at,
            Selection::Range(_) => panic!("nothing is selected"),
        }
    }

    /// "one two three" over "four", laid out, with the first `select`
    /// characters selected from `from`.
    fn selected(from: Motion, motion: Motion, select: usize) -> Editor {
        let mut editor = Editor::with_text("one two three\nfour");
        editor.update(
            Size::new(WIDE, 10.0 * LINE_HEIGHT),
            Font::DEFAULT,
            Pixels(14.0),
            LineHeight::Absolute(Pixels(LINE_HEIGHT)),
            Wrapping::WordOrGlyph,
            None,
            &mut PlainText::new(&()),
        );
        editor.perform(Action::Move(from));
        for _ in 0..select {
            editor.perform(Action::Select(motion));
        }
        editor
    }

    fn text(editor: &Editor) -> String {
        (0..editor.line_count())
            .filter_map(|i| editor.line(i).map(|l| l.text.into_owned()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_dropped_selection_moves_as_one_change_and_stays_selected() {
        let mut editor = selected(Motion::DocumentStart, Motion::Right, 4);
        assert_eq!(editor.copy().as_deref(), Some("one "));
        // Past the end of the second line: after "four".
        let end = Point::new(WIDE - 1.0, LINE_HEIGHT * 1.5);
        assert!(
            editor
                .caret_at(end)
                .is_some_and(|at| at.y >= LINE_HEIGHT - 0.5)
        );
        editor.perform(Action::Edit(Edit::MoveSelection(end)));
        assert_eq!(text(&editor), "two three\nfourone ");
        assert_eq!(editor.copy().as_deref(), Some("one "));
        editor.perform(Action::Edit(Edit::Undo));
        assert_eq!(text(&editor), "one two three\nfour");
    }

    #[test]
    fn a_selection_dropped_before_itself_or_on_itself() {
        let mut editor = selected(Motion::DocumentEnd, Motion::Left, 4);
        assert_eq!(editor.copy().as_deref(), Some("four"));
        editor.perform(Action::Edit(Edit::MoveSelection(Point::new(0.0, 5.0))));
        assert_eq!(text(&editor), "fourone two three\n");
        assert_eq!(editor.copy().as_deref(), Some("four"));
        editor.perform(Action::Edit(Edit::MoveSelection(Point::new(2.0, 5.0))));
        assert_eq!(text(&editor), "fourone two three\n", "dropped on itself");
        editor.perform(Action::Edit(Edit::Undo));
        assert_eq!(text(&editor), "one two three\nfour");
    }

    #[test]
    fn a_caret_above_the_viewport_after_a_highlight() {
        let mut highlighter = Heading::new(&());
        let mut editor = Editor::with_text(&twenty_lines());
        let viewport = Size::new(WIDE, 3.0 * LINE_HEIGHT);

        editor.update(
            viewport,
            Font::DEFAULT,
            Pixels(14.0),
            LineHeight::Absolute(Pixels(LINE_HEIGHT)),
            Wrapping::WordOrGlyph,
            None,
            &mut highlighter,
        );
        editor.perform(Action::Scroll { lines: 10 });
        editor.update(
            viewport,
            Font::DEFAULT,
            Pixels(14.0),
            LineHeight::Absolute(Pixels(LINE_HEIGHT)),
            Wrapping::WordOrGlyph,
            None,
            &mut highlighter,
        );

        // Highlighting from the first line turns the caret's line, above the
        // viewport, into a heading: it is laid out again, but not shaped.
        highlighter.change_line(0);
        editor.highlight(Font::DEFAULT, &mut highlighter, |_| {
            highlighter::Format::default()
        });

        let scroll = editor.buffer().scroll();
        assert_eq!(scroll.line, 10);

        // The heading and nine lines sit between the caret and the viewport.
        let at = caret(&editor);
        let expected = -(70.0 + 9.0 * LINE_HEIGHT) - scroll.vertical;
        assert!((at.y - expected).abs() < 0.5, "{at:?}, expected {expected}");
    }

    #[test]
    fn deleting_everything_while_scrolled_leaves_a_caret() {
        let viewport = Size::new(WIDE, 3.0 * LINE_HEIGHT);
        let mut highlighter = PlainText::new(&());
        let mut editor = Editor::with_text(&format!("{0}\n{0}", twenty_lines()));

        update(&mut editor, viewport, &mut highlighter);
        editor.perform(Action::Scroll { lines: 30 });
        update(&mut editor, viewport, &mut highlighter);
        assert_eq!(editor.buffer().scroll().line, 30);

        editor.perform(Action::SelectAll);
        editor.perform(Action::Edit(Edit::Delete));

        // Read before the next layout, the scroll is past the text.
        assert_eq!(caret(&editor).x, 0.0);
        assert_eq!(editor.char_boxes().len(), 1);
        editor.highlight(Font::DEFAULT, &mut highlighter, |_| {
            highlighter::Format::default()
        });

        update(&mut editor, viewport, &mut highlighter);
        assert_eq!(caret(&editor), Point::ORIGIN);
    }

    #[test]
    fn a_caret_anywhere_in_mixed_direction_text() {
        for text in [
            "12 \u{5e9}\u{5dc}\u{5d5}\u{5dd}",
            "\u{5e9}\u{5dc}\u{5d5}\u{5dd} 12 abc",
            "(12) abc \u{5e9}\u{5dc}\u{5d5}\u{5dd} 34",
            "\u{202e}abc",
        ] {
            for width in [40.0, WIDE] {
                let mut editor = Editor::with_text(text);
                update(
                    &mut editor,
                    Size::new(width, 10.0 * LINE_HEIGHT),
                    &mut PlainText::new(&()),
                );

                let position = |column| Position { line: 0, column };
                let end = position(text.len());
                let columns = || text.char_indices().map(|(column, _)| position(column));

                for selection in [None, Some(end)] {
                    for position in columns().chain([end]) {
                        editor.move_to(Cursor {
                            position,
                            selection,
                        });
                        let _ = editor.selection();
                    }
                }
            }
        }
    }

    #[test]
    fn the_end_of_right_to_left_text_is_scrolled_to() {
        let text = "\u{5e9}\u{5dc}\u{5d5}\u{5dd} ".repeat(8) + "12";
        let mut editor = Editor::with_text(&text);

        editor.perform(Action::Move(Motion::End));
        update(
            &mut editor,
            Size::new(NARROW, LINE_HEIGHT + 1.0),
            &mut PlainText::new(&()),
        );

        assert!(scroll(&editor) > 0.0, "the caret is below the viewport");
    }

    #[test]
    fn a_line_ends_at_its_edge_and_can_be_left_from_there() {
        // A number at the end of right-to-left text is drawn at the left, but read
        // from the left: the last digit is not where the line ends.
        let mut editor = Editor::with_text("\u{5e9}\u{5dc}\u{5d5}\u{5dd} 12\nab");
        let bounds = Size::new(WIDE, 10.0 * LINE_HEIGHT);
        let mut at = |action| {
            editor.perform(action);
            update(&mut editor, bounds, &mut PlainText::new(&()));
            (caret(&editor).x, editor.cursor().position)
        };

        let _ = at(Action::Move(Motion::DocumentStart));
        let (edge, end) = at(Action::Move(Motion::End));
        let (after_one, _) = at(Action::Move(Motion::Right));
        let (after_two, same) = at(Action::Move(Motion::Right));
        assert_eq!(end, same);
        assert!(edge < after_one && after_one < after_two);

        let _ = at(Action::Move(Motion::End));
        let (_, below) = at(Action::Move(Motion::Left));
        assert_eq!((below.line, below.column), (1, 0));
    }

    #[test]
    fn a_scroll_up_brings_back_the_lines_above() {
        let mut editor = Editor::with_text(&"line\n".repeat(100));
        let mut highlighter = PlainText::new(&());
        let viewport = Size::new(NARROW, LINE_HEIGHT * 5.0);
        let mut scroll = |lines| {
            editor.perform(Action::Scroll { lines });
            update(&mut editor, viewport, &mut highlighter);
            editor.buffer().scroll().line
        };

        let _ = scroll(0);
        assert_eq!([scroll(8), scroll(-4), scroll(-40)], [8, 4, 0]);
        // The last of the 101 lines is at the bottom.
        assert_eq!([scroll(200), scroll(-1)], [96, 95]);
    }

    #[test]
    fn text_can_scroll_only_toward_what_is_out_of_view() {
        let mut highlighter = PlainText::new(&());
        let viewport = Size::new(NARROW, LINE_HEIGHT * 2.0);
        let ways = |editor: &Editor| [editor.can_scroll(-0.1), editor.can_scroll(0.1)];

        for fits in ["", "line", "line\nline"] {
            let mut editor = Editor::with_text(fits);
            update(&mut editor, viewport, &mut highlighter);
            assert_eq!(ways(&editor), [false, false], "{fits:?}");
        }

        // Lines, and one line that wraps.
        for text in ["line\n".repeat(50), SENTENCE.to_owned()] {
            let mut editor = Editor::with_text(&text);
            update(&mut editor, viewport, &mut highlighter);
            assert_eq!(ways(&editor), [false, true]);
            assert!(!editor.can_scroll(0.0));

            editor.perform(Action::Scroll { lines: 1 });
            update(&mut editor, viewport, &mut highlighter);
            assert_eq!(ways(&editor), [true, true]);

            editor.perform(Action::Scroll { lines: 100 });
            assert_eq!(ways(&editor), [true, false], "before the next layout");
            update(&mut editor, viewport, &mut highlighter);
            assert_eq!(ways(&editor), [true, false]);
        }
    }
}

/// Compares an editor that skips the layouts it can with one that never does.
#[cfg(test)]
mod skipped_layout_tests {
    use super::*;
    use crate::core::text::editor::{Editor as _, Motion};
    use crate::core::text::highlighter;
    use crate::core::{Color, font};
    use std::ops::Range;

    /// Colours every word that starts with "w" and makes lines that start with '#' taller.
    struct Marks {
        line: usize,
        changes: Vec<usize>,
    }

    impl Highlighter for Marks {
        type Settings = ();
        type Highlight = bool;
        type Iterator<'a> = std::vec::IntoIter<(Range<usize>, bool)>;

        fn new(_: &()) -> Self {
            Self {
                line: 0,
                changes: Vec::new(),
            }
        }
        fn update(&mut self, _: &()) {}
        fn change_line(&mut self, line: usize) {
            self.changes.push(line);
            self.line = self.line.min(line);
        }
        fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
            self.line += 1;
            let mut found = Vec::new();
            if line.starts_with('#') {
                found.push((0..line.len(), true));
            } else if let Some(at) = line.find('w') {
                found.push((at..at + 1, false));
            }
            found.into_iter()
        }
        fn current_line(&self) -> usize {
            self.line
        }
        fn metrics(&self, tall: &bool) -> Option<highlighter::Metrics> {
            tall.then_some(highlighter::Metrics {
                size: 30.0,
                line_height: 40.0,
            })
        }
    }

    fn seen(editor: &Editor) -> String {
        use std::fmt::Write as _;
        let buffer = editor.buffer();
        let mut out = format!(
            "{:?} {:?} {:?} {:?} {:?} {:?} {:?}\n",
            buffer.metrics(),
            buffer.scroll(),
            buffer.size(),
            buffer.wrap(),
            editor.bounds(),
            editor.min_bounds(),
            editor.cursor(),
        );
        let _ = writeln!(out, "{:?}", editor.selection());
        for run in buffer.layout_runs() {
            let _ = write!(
                out,
                "{} {} {} {:?}:",
                run.line_i, run.line_top, run.line_height, run.text
            );
            for glyph in run.glyphs {
                let _ = write!(
                    out,
                    " {},{},{},{:?},{:?}",
                    glyph.start, glyph.x, glyph.w, glyph.font_id, glyph.color_opt
                );
            }
            out.push('\n');
        }
        out
    }

    struct Random(u64);

    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as usize % n
        }
    }

    fn action(random: &mut Random) -> Action {
        match random.below(24) {
            0 => Action::Edit(Edit::Insert('w')),
            1 => Action::Edit(Edit::Insert('é')),
            2 => Action::Edit(Edit::Enter),
            3 => Action::Edit(Edit::Backspace),
            4 => Action::Edit(Edit::Delete),
            5 | 6 => Action::Edit(Edit::Undo),
            7 | 8 => Action::Edit(Edit::Redo),
            9 => Action::Edit(Edit::Paste(Arc::new(
                "# tall\nwide words here\n".to_owned(),
            ))),
            10 => Action::Edit(Edit::Indent),
            11 => Action::Edit(Edit::Unindent),
            12 => Action::Edit(Edit::DeleteSurrounding {
                before: 2,
                after: 1,
            }),
            13 => Action::Scroll { lines: 3 },
            14 => Action::Scroll { lines: -2 },
            15 => Action::SelectAll,
            16 => Action::SelectWord,
            17 => Action::Select(Motion::Down),
            18 => Action::Move(Motion::DocumentEnd),
            19 => Action::Move(Motion::DocumentStart),
            20 => Action::Click(Point::new(40.0, 30.0)),
            21 => Action::Drag(Point::new(90.0, 50.0)),
            22 => Action::Move(Motion::Up),
            _ => Action::Select(Motion::WordRight),
        }
    }

    /// One editor skips what it can, the other is laid out every time.
    #[test]
    fn skipping_a_layout_changes_nothing() {
        let _fonts = FONTS.lock().unwrap_or_else(sync::PoisonError::into_inner);
        let texts = [
            "one w two three four five six seven eight nine ten\n# title\nw end",
            "two w one three four five six seven eight nine ten\n# tiles\nw end",
            "",
            "line\nline\nline\nline\nline\nline\nline\nline\nline\nline\nline",
        ];
        let (mut skipped, mut updates) = (0, 0);
        for seed in 1..=150_u64 {
            let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let first = random.below(4);
            let mut pair = [
                Editor::with_text(texts[first]),
                Editor::with_text(texts[first]),
            ];
            let mut marks = [Marks::new(&()), Marks::new(&())];
            let (mut width, mut height) = (200.0, 80.0);
            let (mut size, mut line, mut wrap, mut spacing, mut bold) =
                (14.0, 20.0, Wrapping::Word, None, false);
            let mut held = Vec::new();

            for step in 0..60 {
                match random.below(14) {
                    0 => width = [120.0, 200.0, 4000.0][random.below(3)],
                    1 => height = [40.0, 80.0, 400.0][random.below(3)],
                    2 => size = [14.0, 18.0, 28.0][random.below(3)],
                    3 => line = [20.0, 26.0][random.below(2)],
                    4 => {
                        wrap = [
                            Wrapping::None,
                            Wrapping::Word,
                            Wrapping::Glyph,
                            Wrapping::WordOrGlyph,
                        ][random.below(4)];
                    }
                    5 => spacing = [None, Some(Pixels(2.0)), Some(Pixels(5.0))][random.below(3)],
                    6 => bold = !bold,
                    // Other contents, as an app swaps them under one widget.
                    7 if random.below(4) == 0 => {
                        let next = random.below(4);
                        pair = [
                            Editor::with_text(texts[next]),
                            Editor::with_text(texts[next]),
                        ];
                    }
                    // A theme change highlights from the top again.
                    8 => marks.iter_mut().for_each(|marks| marks.line = 0),
                    // A font loads.
                    9 if random.below(6) == 0 => {
                        let bytes = include_bytes!("../../fonts/Iced-Icons.ttf").as_slice();
                        text::font_system()
                            .write()
                            .expect("Write font system")
                            .load_font(Cow::Borrowed(bytes));
                    }
                    10..=12 => {
                        let action = action(&mut random);
                        pair.iter_mut()
                            .for_each(|editor| editor.perform(action.clone()));
                    }
                    _ => {}
                }
                // A capture holds both, or lets go.
                if random.below(3) == 0 {
                    held = pair
                        .iter()
                        .filter_map(|editor| editor.downgrade().upgrade())
                        .collect();
                } else if random.below(5) == 0 {
                    held.clear();
                }
                let font = Font {
                    weight: if bold {
                        font::Weight::Bold
                    } else {
                        font::Weight::Normal
                    },
                    ..Font::DEFAULT
                };
                for (index, (editor, marks)) in pair.iter_mut().zip(&mut marks).enumerate() {
                    if index == 1 {
                        editor.with_internal_mut(|internal| internal.settled = false);
                    }
                    let before = editor.downgrade();
                    editor.set_letter_spacing(spacing);
                    editor.update(
                        Size::new(width, height),
                        font,
                        Pixels(size),
                        LineHeight::Absolute(Pixels(line)),
                        wrap,
                        Some(2.0),
                        marks,
                    );
                    if index == 0 {
                        updates += 1;
                        skipped += usize::from(before == editor.downgrade());
                    }
                }
                assert_eq!(
                    seen(&pair[0]),
                    seen(&pair[1]),
                    "seed {seed}, step {step}, laid out"
                );
                for (editor, marks) in pair.iter_mut().zip(&mut marks) {
                    editor.highlight(font, marks, |tall| highlighter::Format {
                        color: (!tall).then_some(Color::WHITE),
                        ..highlighter::Format::default()
                    });
                }
                assert_eq!(
                    seen(&pair[0]),
                    seen(&pair[1]),
                    "seed {seed}, step {step}, highlighted"
                );
                assert_eq!(
                    marks[0].changes, marks[1].changes,
                    "seed {seed}, step {step}"
                );
            }
        }
        assert!(skipped > 1000, "skipped {skipped} of {updates} layouts");
    }
}
