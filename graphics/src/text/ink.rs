//! Where text draws. Glyphs reach past their line and their box: descenders on a tight line,
//! accents, italics, a line longer than its box. Whoever asks what a text covers, such as
//! damage tracking, asks here.
use crate::core::{Point, Rectangle, Size};

use rustc_hash::FxHashMap;

/// The size glyphs are measured at, in pixels, which is how fine their measure is.
const EM: f32 = 32.0;

/// How far from its measure a glyph may be drawn, in device pixels: it is placed on whole
/// rows and quarters of a column, hinted, and covers whole pixels.
const SLACK: f32 = 3.0;

type Glyph = (
    cosmic_text::fontdb::ID,
    u16,
    cosmic_text::fontdb::Weight,
    cosmic_text::CacheKeyFlags,
);

/// The measures of the glyphs seen so far.
#[derive(Debug, Default)]
pub(super) struct Inks(FxHashMap<Glyph, Option<Rectangle>>);

impl Inks {
    /// Around everything `buffer` draws, in its own units from its top left corner.
    pub fn around(
        &mut self,
        font_system: &mut cosmic_text::FontSystem,
        buffer: &cosmic_text::Buffer,
    ) -> Option<Rectangle> {
        let mut swash = None;
        let mut all: Option<Rectangle> = None;

        for run in buffer.layout_runs() {
            self.line(font_system, &mut swash, &run, |area| {
                all = Some(all.map_or(area, |all| all.union(&area)));
            });
        }

        all
    }

    /// Whether `cut` says yes to something `buffer` draws, where `place` puts it: asked of
    /// each line first, and of the glyphs of a line it says yes to.
    pub fn reaches(
        &mut self,
        font_system: &mut cosmic_text::FontSystem,
        buffer: &cosmic_text::Buffer,
        place: impl Fn(Rectangle) -> Option<Rectangle>,
        mut cut: impl FnMut(Rectangle) -> bool,
    ) -> bool {
        let mut swash = None;
        let mut glyphs = Vec::new();

        for run in buffer.layout_runs() {
            glyphs.clear();
            self.line(font_system, &mut swash, &run, |area| glyphs.push(area));

            let line = glyphs.iter().copied().reduce(|a, b| a.union(&b));
            if line.and_then(&place).is_some_and(&mut cut)
                && glyphs
                    .iter()
                    .filter_map(|glyph| place(*glyph))
                    .any(&mut cut)
            {
                return true;
            }
        }

        false
    }

    /// Gives `add` the area of each thing `run` draws, in its buffer's units.
    fn line(
        &mut self,
        font_system: &mut cosmic_text::FontSystem,
        swash: &mut Option<cosmic_text::SwashCache>,
        run: &cosmic_text::LayoutRun<'_>,
        mut add: impl FnMut(Rectangle),
    ) {
        for glyph in run.glyphs {
            let size = glyph.font_size;

            if let Some(ink) = self.glyph(font_system, swash, glyph) {
                let origin = Point::new(
                    glyph.x + glyph.x_offset * size,
                    run.line_y + glyph.y - glyph.y_offset * size,
                );
                add(Rectangle::new(
                    Point::new(origin.x + ink.x * size, origin.y + ink.y * size),
                    Size::new(ink.width * size, ink.height * size),
                ));
            }

            // A highlight fills the line; the lines through and under a word stay
            // within an em of its baseline.
            if glyph.background_opt.is_some() {
                add(Rectangle::new(
                    Point::new(glyph.x, run.line_top),
                    Size::new(glyph.w, run.line_height),
                ));
            }
            if glyph.underline_opt.is_some() || glyph.strikethrough_opt.is_some() {
                add(Rectangle::new(
                    Point::new(glyph.x, run.line_y - size),
                    Size::new(glyph.w, 2.0 * size),
                ));
            }
        }
    }

    /// Around the pixels of `glyph`, in ems from its origin on the baseline; `None` when it
    /// draws none, as a space. Rendered as it is drawn, so colour glyphs and bitmaps are
    /// measured like outlines.
    fn glyph(
        &mut self,
        font_system: &mut cosmic_text::FontSystem,
        swash: &mut Option<cosmic_text::SwashCache>,
        glyph: &cosmic_text::LayoutGlyph,
    ) -> Option<Rectangle> {
        let flags = glyph.cache_key_flags & cosmic_text::CacheKeyFlags::FAKE_ITALIC;
        let key = (glyph.font_id, glyph.glyph_id, glyph.font_weight, flags);

        *self.0.entry(key).or_insert_with(|| {
            let (key, _, _) = cosmic_text::CacheKey::new(
                glyph.font_id,
                glyph.glyph_id,
                EM,
                (0.0, 0.0),
                glyph.font_weight,
                flags | cosmic_text::CacheKeyFlags::DISABLE_HINTING,
            );
            let placement = swash
                .get_or_insert_with(cosmic_text::SwashCache::new)
                .get_image_uncached(font_system, key)?
                .placement;

            (placement.width > 0 && placement.height > 0).then(|| {
                Rectangle::new(
                    Point::new(placement.left as f32, -placement.top as f32),
                    Size::new(placement.width as f32, placement.height as f32),
                )
                .expand(1.0)
                    * (1.0 / EM)
            })
        })
    }
}

/// Around what a buffer of this `ink` covers, drawn from `position` at `scale`, in device
/// pixels inside `clip`.
pub(super) fn drawn(
    ink: Rectangle,
    position: Point,
    scale: f32,
    clip: Rectangle,
) -> Option<Rectangle> {
    (ink * scale + (position - Point::ORIGIN))
        .expand(SLACK)
        // A clip is rounded to whole pixels.
        .intersection(&clip.expand(1.0))
}

#[cfg(test)]
mod tests {
    use crate::core::text::{
        Alignment, Editor as _, Ellipsis, LineHeight, Paragraph as _, Shaping, Wrapping,
    };
    use crate::core::{
        Color, Font, Pixels, Point, Rectangle, Size, Transformation, Vector, alignment,
    };
    use crate::text::{self, Cache, Editor, Paragraph, Text, font_system};

    /// Around the pixels the renderers draw for `buffer`, as they place its glyphs.
    fn pixels(buffer: &cosmic_text::Buffer, position: Point, scale: f32) -> Option<Rectangle> {
        let mut fonts = font_system().write().expect("Write font system");
        let mut swash = cosmic_text::SwashCache::new();
        let mut all: Option<Rectangle> = None;

        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                let glyph = glyph.physical((position.x, position.y), scale);
                let Some(image) = swash.get_image_uncached(fonts.raw(), glyph.cache_key) else {
                    continue;
                };
                let placement = image.placement;
                if placement.width == 0 || placement.height == 0 {
                    continue;
                }
                let drawn = Rectangle::new(
                    Point::new(
                        (glyph.x + placement.left) as f32,
                        (glyph.y - placement.top) as f32 + (run.line_y * scale).round(),
                    ),
                    Size::new(placement.width as f32, placement.height as f32),
                );
                all = Some(all.map_or(drawn, |all| all.union(&drawn)));
            }
        }

        all
    }

    fn check(text: &Text, buffer: &cosmic_text::Buffer, position: Point, own: Transformation) {
        for scale in [0.83, 1.0, 1.25, 2.0, 2.625] {
            let outer = Transformation::scale(scale);
            let (from, unit) = text::placed(buffer, position, None, false, own, outer);
            let drawn = pixels(buffer, from, unit).expect("it draws something");
            let ink = text.ink(&mut Cache::new(), outer).expect("it has ink");

            assert!(
                drawn.is_within(&ink),
                "{drawn:?} in {ink:?} at {scale}: {text:?}"
            );
            // Not so far around it that everything near it is drawn again.
            let spare = 8.0 + 4.0 * buffer.metrics().font_size * unit / super::EM;
            assert!(
                ink.is_within(&drawn.expand(spare)),
                "{ink:?} is far around {drawn:?} at {scale}: {text:?}"
            );
        }
    }

    const WORDS: [&str; 6] = [
        "gypqj",
        "\u{1eaa}\u{c9}\u{c5}",
        "A label longer than its box",
        "two\nlines",
        "\u{5e9}\u{5dc}\u{5d5}\u{5dd}",
        "y\u{323}\u{302}\u{301}",
    ];

    #[test]
    fn text_draws_inside_its_ink() {
        let own = Transformation::translate(13.3, 7.7) * Transformation::scale(1.3);
        let clip_bounds = Rectangle::new(Point::new(-4e3, -4e3), Size::new(9e3, 9e3));

        for words in WORDS {
            for (size, line) in [(14.0, 1.3), (16.0, 0.2), (40.0, 1.0), (100.0, 0.8)] {
                for align_x in [Alignment::Left, Alignment::Center, Alignment::Right] {
                    for align_y in [
                        alignment::Vertical::Top,
                        alignment::Vertical::Center,
                        alignment::Vertical::Bottom,
                    ] {
                        let content = crate::core::Text {
                            content: words,
                            bounds: Size::new(60.0, 400.0),
                            size: Pixels(size),
                            line_height: LineHeight::Relative(line),
                            font: Font::DEFAULT,
                            align_x,
                            align_y,
                            shaping: Shaping::Advanced,
                            wrapping: Wrapping::None,
                            ellipsis: Ellipsis::default(),
                            hint_factor: None,
                            letter_spacing: None,
                        };
                        let position = Point::new(300.0, 200.0);

                        let paragraph = Paragraph::with_text(content);
                        check(
                            &Text::Paragraph {
                                paragraph: paragraph.downgrade(),
                                position,
                                color: Color::BLACK,
                                clip_bounds,
                                transformation: own,
                            },
                            paragraph.buffer(),
                            position,
                            own,
                        );

                        let cached = Text::Cached {
                            content: words.to_owned(),
                            bounds: Rectangle::new(position, content.bounds),
                            color: Color::BLACK,
                            size: Pixels(size),
                            line_height: Pixels(size * line),
                            font: Font::DEFAULT,
                            align_x,
                            align_y,
                            shaping: Shaping::Advanced,
                            wrapping: Wrapping::None,
                            ellipsis: Ellipsis::default(),
                            letter_spacing: None,
                            clip_bounds,
                        };
                        check(
                            &cached,
                            paragraph.buffer(),
                            text::anchored(position, paragraph.min_bounds(), align_x, align_y),
                            Transformation::IDENTITY,
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_cut_beside_a_short_last_line_reaches_no_glyph() {
        let paragraph = Paragraph::with_text(crate::core::Text {
            content: "A much longer first line\nab",
            bounds: Size::new(400.0, 400.0),
            size: Pixels(20.0),
            line_height: LineHeight::default(),
            font: Font::DEFAULT,
            align_x: Alignment::Left,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
            wrapping: Wrapping::None,
            ellipsis: Ellipsis::default(),
            hint_factor: None,
            letter_spacing: None,
        });
        let text = Text::Paragraph {
            paragraph: paragraph.downgrade(),
            position: Point::ORIGIN,
            color: Color::BLACK,
            clip_bounds: Rectangle::with_size(Size::new(1e3, 1e3)),
            transformation: Transformation::IDENTITY,
        };
        let mut cache = Cache::new();
        let ink = text
            .ink(&mut cache, Transformation::IDENTITY)
            .expect("it draws");
        let corner =
            |x| Rectangle::new(Point::new(x, ink.y + ink.height - 8.0), Size::new(8.0, 8.0));

        // The box around all of it reaches the corner past the short line; no glyph does.
        let past = corner(ink.x + ink.width - 8.0);
        assert!(ink.intersects(&past));
        assert!(!text.reaches(&mut cache, Transformation::IDENTITY, |area| {
            area.intersects(&past)
        }));

        // The short line reaches the other one.
        let under = corner(ink.x);
        assert!(text.reaches(&mut cache, Transformation::IDENTITY, |area| {
            area.intersects(&under)
        }));
    }

    #[test]
    fn ink_stays_in_its_clip_and_follows_a_change() {
        let mut paragraph = Paragraph::with_text(crate::core::Text {
            content: "some words that wrap",
            bounds: Size::new(400.0, 400.0),
            size: Pixels(20.0),
            line_height: LineHeight::default(),
            font: Font::DEFAULT,
            align_x: Alignment::Left,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
            wrapping: Wrapping::Word,
            ellipsis: Ellipsis::default(),
            hint_factor: None,
            letter_spacing: None,
        });
        let ink = |paragraph: &Paragraph, clip_bounds| {
            Text::Paragraph {
                paragraph: paragraph.downgrade(),
                position: Point::ORIGIN,
                color: Color::BLACK,
                clip_bounds,
                transformation: Transformation::IDENTITY,
            }
            .ink(&mut Cache::new(), Transformation::IDENTITY)
        };
        let all = Rectangle::with_size(Size::new(1e3, 1e3));
        let clip = Rectangle::with_size(Size::new(30.0, 10.0));

        assert_eq!(
            ink(&paragraph, clip).map(|ink| ink.is_within(&clip.expand(1.0))),
            Some(true)
        );
        assert_eq!(ink(&paragraph, clip + Vector::new(0.0, 500.0)), None);

        let wide = ink(&paragraph, all).expect("it draws");
        paragraph.resize(Size::new(90.0, 400.0));
        let narrow = ink(&paragraph, all).expect("it draws");
        assert!(narrow.height > wide.height * 1.5, "{narrow:?} {wide:?}");
    }

    #[test]
    fn editors_are_equal_only_to_themselves() {
        let editor = Editor::with_text("First document");
        let other = Editor::with_text("Second, quite different");

        assert!(editor.downgrade() == editor.downgrade());
        assert!(editor.downgrade() != other.downgrade());
    }
}
