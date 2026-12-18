//! Cache text.
use crate::core::{Font, Size};
use crate::text;

use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use std::collections::hash_map;
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;

/// A store of recently used sections of text.
#[derive(Debug, Default)]
pub struct Cache {
    entries: FxHashMap<KeyHash, Entry>,
    aliases: FxHashMap<KeyHash, KeyHash>,
    recently_used: FxHashSet<KeyHash>,
}

impl Cache {
    /// Creates a new empty [`Cache`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Gets the text [`Entry`] with the given [`KeyHash`].
    pub fn get(&self, key: &KeyHash) -> Option<&Entry> {
        self.entries.get(key)
    }

    /// Allocates a text [`Entry`] if it is not already present in the [`Cache`].
    pub fn allocate(
        &mut self,
        font_system: &mut cosmic_text::FontSystem,
        key: Key<'_>,
    ) -> (KeyHash, &mut Entry) {
        let hash = key.hash(FxHasher::default());

        if let Some(hash) = self.aliases.get(&hash) {
            let _ = self.recently_used.insert(*hash);

            return (*hash, self.entries.get_mut(hash).unwrap());
        }

        if let hash_map::Entry::Vacant(entry) = self.entries.entry(hash) {
            let metrics =
                cosmic_text::Metrics::new(key.size, key.line_height.max(f32::MIN_POSITIVE));
            let mut buffer = cosmic_text::Buffer::new(font_system, metrics);

            let max_height = key.bounds.height.max(key.line_height);

            buffer.set_size(font_system, Some(key.bounds.width), Some(max_height));

            buffer.set_wrap(font_system, text::to_wrap(key.wrapping));
            buffer.set_ellipsize(font_system, text::to_ellipsize(key.ellipsis, max_height));

            buffer.set_text(
                font_system,
                key.content,
                &text::to_attributes_with_spacing(key.font, key.letter_spacing, key.size),
                text::to_shaping(key.shaping, key.content),
                None,
            );

            let bounds = text::align(&mut buffer, font_system, key.align_x);

            let _ = entry.insert(Entry {
                buffer,
                min_bounds: bounds,
                ink: OnceLock::new(),
            });

            for bounds in [
                bounds,
                Size {
                    width: key.bounds.width,
                    ..bounds
                },
            ] {
                if key.bounds != bounds {
                    let _ = self
                        .aliases
                        .insert(Key { bounds, ..key }.hash(FxHasher::default()), hash);
                }
            }
        }

        let _ = self.recently_used.insert(hash);

        (hash, self.entries.get_mut(&hash).unwrap())
    }

    /// Trims the [`Cache`].
    ///
    /// This will clear the sections of text that have not been used since the last `trim`.
    pub fn trim(&mut self) {
        self.entries
            .retain(|key, _| self.recently_used.contains(key));

        self.aliases
            .retain(|_, value| self.recently_used.contains(value));

        self.recently_used.clear();
    }
}

/// A cache key representing a section of text.
#[derive(Debug, Clone, Copy)]
pub struct Key<'a> {
    /// The content of the text.
    pub content: &'a str,
    /// The size of the text.
    pub size: f32,
    /// The line height of the text.
    pub line_height: f32,
    /// The [`Font`] of the text.
    pub font: Font,
    /// The bounds of the text.
    pub bounds: Size,
    /// The shaping strategy of the text.
    pub shaping: text::Shaping,
    /// The alignment of the text.
    pub align_x: text::Alignment,
    /// The wrapping strategy of the text.
    pub wrapping: text::Wrapping,
    /// The ellipsis strategy of the text.
    pub ellipsis: text::Ellipsis,
    /// The letter spacing of the text in pixels.
    pub letter_spacing: Option<f32>,
}

impl Key<'_> {
    fn hash<H: Hasher>(self, mut hasher: H) -> KeyHash {
        // Without `..`, so that a new field does not compile until it is hashed.
        let Self {
            content,
            size,
            line_height,
            font,
            bounds: Size { width, height },
            shaping,
            align_x,
            wrapping,
            ellipsis,
            letter_spacing,
        } = self;

        content.hash(&mut hasher);
        size.to_bits().hash(&mut hasher);
        line_height.to_bits().hash(&mut hasher);
        font.hash(&mut hasher);
        width.to_bits().hash(&mut hasher);
        height.to_bits().hash(&mut hasher);
        shaping.hash(&mut hasher);
        align_x.hash(&mut hasher);
        wrapping.hash(&mut hasher);
        ellipsis.hash(&mut hasher);
        letter_spacing.map(f32::to_bits).hash(&mut hasher);

        hasher.finish()
    }
}

/// The hash of a [`Key`].
pub type KeyHash = u64;

/// A cache entry.
#[derive(Debug)]
pub struct Entry {
    /// The buffer of text, ready for drawing.
    pub buffer: cosmic_text::Buffer,
    /// The minimum bounds of the text.
    pub min_bounds: Size,
    ink: OnceLock<Option<super::ink::Ink>>,
}

impl Entry {
    /// Around everything the text draws, in its own units from its top left corner.
    pub(super) fn ink(&self, font_system: &mut text::FontSystem) -> Option<super::ink::Ink> {
        *self.ink.get_or_init(|| font_system.ink(&self.buffer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{Alignment, Ellipsis, Shaping, Wrapping};

    #[test]
    fn every_field_of_a_key_tells_two_texts_apart() {
        let key = Key {
            content: "Some words",
            size: 16.0,
            line_height: 20.0,
            font: Font::DEFAULT,
            bounds: Size::new(60.0, 40.0),
            shaping: Shaping::Basic,
            align_x: Alignment::Left,
            wrapping: Wrapping::None,
            ellipsis: Ellipsis::None,
            letter_spacing: None,
        };
        let keys = [
            key,
            Key {
                content: "Other words",
                ..key
            },
            Key { size: 17.0, ..key },
            Key {
                line_height: 21.0,
                ..key
            },
            Key {
                font: Font::MONOSPACE,
                ..key
            },
            Key {
                bounds: Size::new(61.0, 40.0),
                ..key
            },
            Key {
                bounds: Size::new(60.0, 41.0),
                ..key
            },
            Key {
                shaping: Shaping::Advanced,
                ..key
            },
            Key {
                align_x: Alignment::Right,
                ..key
            },
            Key {
                wrapping: Wrapping::Word,
                ..key
            },
            Key {
                wrapping: Wrapping::Glyph,
                ..key
            },
            Key {
                ellipsis: Ellipsis::End,
                ..key
            },
            Key {
                letter_spacing: Some(1.0),
                ..key
            },
        ];
        let hashes: FxHashSet<_> = keys
            .iter()
            .map(|key| key.hash(FxHasher::default()))
            .collect();

        assert_eq!(hashes.len(), keys.len());
    }
}
