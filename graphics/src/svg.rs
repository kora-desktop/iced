//! Parse vector pictures with the fonts the text system uses.
use crate::text;

use cosmic_text::fontdb;
use resvg::usvg;
use rustc_hash::FxHashMap;

use std::sync::{Arc, Mutex};

/// Parses an SVG document with [`options`] and the text system's fonts.
pub fn parse(data: &[u8]) -> Result<usvg::Tree, usvg::Error> {
    let fonts = fonts();
    let resolvers = usvg::Resolvers {
        font: &*fonts,
        ..usvg::Resolvers::default()
    };

    usvg::Tree::from_data(data, &options(&fonts), &resolvers)
}

/// The parse options of a vector picture: `<text>` without a family is set in
/// the text system's sans-serif face.
pub fn options(fonts: &Fonts) -> usvg::Options {
    usvg::Options {
        font_family: fonts
            .database
            .family_name(&fontdb::Family::SansSerif)
            .to_owned(),
        ..usvg::Options::default()
    }
}

/// Selects the faces of `<text>` in a picture from [`text::font_database`]:
/// the fonts the program bundled, the ones it loaded and the system's, so
/// text in a picture is set in the same faces as the text beside it.
///
/// usvg brings its own fontdb release, so it gets the faces through this
/// [`usvg::FontResolver`] instead of the database itself.
pub struct Fonts {
    database: Arc<fontdb::Database>,
    ids: Vec<fontdb::ID>,
    keys: FxHashMap<fontdb::ID, usvg::FontKey>,
}

/// The [`Fonts`] over the current [`text::font_database`], made again only
/// when a font has been loaded since.
pub fn fonts() -> Arc<Fonts> {
    static FONTS: Mutex<Option<Arc<Fonts>>> = Mutex::new(None);

    let database = text::font_database();
    let mut cached = FONTS.lock().expect("Lock picture fonts");

    if let Some(fonts) = cached.as_ref()
        && Arc::ptr_eq(&fonts.database, &database)
    {
        return Arc::clone(fonts);
    }

    let fonts = Arc::new(Fonts::new(database));
    *cached = Some(Arc::clone(&fonts));

    fonts
}

impl Fonts {
    fn new(database: Arc<fontdb::Database>) -> Self {
        let ids: Vec<_> = database.faces().map(|face| face.id).collect();
        let keys = ids
            .iter()
            .enumerate()
            .map(|(index, id)| (*id, usvg::FontKey(index as u64)))
            .collect();

        Self {
            database,
            ids,
            keys,
        }
    }

    fn id(&self, key: usvg::FontKey) -> Option<fontdb::ID> {
        self.ids.get(usize::try_from(key.0).ok()?).copied()
    }

    fn has_char(&self, id: fontdb::ID, c: char) -> bool {
        self.database
            .with_face_data(id, |data, index| {
                let font = skrifa::FontRef::from_index(data, index).ok()?;
                skrifa::MetadataProvider::charmap(&font).map(c)
            })
            .flatten()
            .is_some()
    }
}

impl std::fmt::Debug for Fonts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fonts")
            .field("faces", &self.ids.len())
            .finish()
    }
}

// The selection follows usvg's own fontdb resolver, so pictures pick the same
// faces as before usvg moved fonts behind a trait.
impl usvg::FontResolver for Fonts {
    fn select_font(&self, font: &usvg::Font) -> Option<usvg::FontKey> {
        let mut families: Vec<_> = font
            .families()
            .iter()
            .map(|family| match family {
                usvg::FontFamily::Serif => fontdb::Family::Serif,
                usvg::FontFamily::SansSerif => fontdb::Family::SansSerif,
                usvg::FontFamily::Cursive => fontdb::Family::Cursive,
                usvg::FontFamily::Fantasy => fontdb::Family::Fantasy,
                usvg::FontFamily::Monospace => fontdb::Family::Monospace,
                usvg::FontFamily::Named(name) => fontdb::Family::Name(name),
            })
            .collect();

        families.push(fontdb::Family::Serif);

        let query = fontdb::Query {
            families: &families,
            weight: fontdb::Weight(font.weight()),
            stretch: stretch(font.stretch()),
            style: style(font.style()),
        };

        self.database
            .query(&query)
            .and_then(|id| self.keys.get(&id).copied())
    }

    fn select_fallback(
        &self,
        c: char,
        _font: &usvg::Font,
        used: &[usvg::FontKey],
    ) -> Option<usvg::FontKey> {
        let base = self.database.face(self.id(*used.first()?)?)?;

        self.database
            .faces()
            .enumerate()
            .find(|(index, face)| {
                !used.contains(&usvg::FontKey(*index as u64))
                    && (base.style == face.style
                        || base.weight == face.weight
                        || base.stretch == face.stretch)
                    && self.has_char(face.id, c)
            })
            .map(|(index, _)| usvg::FontKey(index as u64))
    }

    fn load(&self, key: usvg::FontKey) -> Option<usvg::FontData> {
        let id = self.id(key)?;

        match self.database.face_source(id)? {
            (fontdb::Source::Binary(data), index) => Some(usvg::FontData { data, index }),
            (fontdb::Source::SharedFile(_, data), index) => Some(usvg::FontData { data, index }),
            #[allow(unreachable_patterns)]
            _ => self
                .database
                .with_face_data(id, |data, index| usvg::FontData::new(data.to_vec(), index)),
        }
    }
}

fn stretch(stretch: usvg::FontStretch) -> fontdb::Stretch {
    match stretch {
        usvg::FontStretch::UltraCondensed => fontdb::Stretch::UltraCondensed,
        usvg::FontStretch::ExtraCondensed => fontdb::Stretch::ExtraCondensed,
        usvg::FontStretch::Condensed => fontdb::Stretch::Condensed,
        usvg::FontStretch::SemiCondensed => fontdb::Stretch::SemiCondensed,
        usvg::FontStretch::Normal => fontdb::Stretch::Normal,
        usvg::FontStretch::SemiExpanded => fontdb::Stretch::SemiExpanded,
        usvg::FontStretch::Expanded => fontdb::Stretch::Expanded,
        usvg::FontStretch::ExtraExpanded => fontdb::Stretch::ExtraExpanded,
        usvg::FontStretch::UltraExpanded => fontdb::Stretch::UltraExpanded,
    }
}

fn style(style: usvg::FontStyle) -> fontdb::Style {
    match style {
        usvg::FontStyle::Normal => fontdb::Style::Normal,
        usvg::FontStyle::Italic => fontdb::Style::Italic,
        usvg::FontStyle::Oblique => fontdb::Style::Oblique,
    }
}
