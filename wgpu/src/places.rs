//! Where a frame draws what is kept from one to the next.
use crate::core::Transformation;

use rustc_hash::FxHashMap;
use std::hash::Hash;

/// The places this frame draws each kept thing at. One that is captured apart from the frame is
/// drawn there too.
#[derive(Debug)]
pub struct Places<Id, At = Transformation>(FxHashMap<Id, Vec<At>>);

impl<Id, At> Default for Places<Id, At> {
    fn default() -> Self {
        Self(FxHashMap::default())
    }
}

impl<Id: Copy + Eq + Hash, At: PartialEq> Places<Id, At> {
    /// Which place of `id` the one `at` is.
    pub fn add(&mut self, id: Id, at: At) -> usize {
        let places = self.0.entry(id).or_default();

        places.iter().position(|it| *it == at).unwrap_or_else(|| {
            places.push(at);
            places.len() - 1
        })
    }

    pub fn find(&self, id: Id, at: At) -> Option<usize> {
        self.0.get(&id)?.iter().position(|it| *it == at)
    }

    /// Whether what `place` has on the device stays for the next frame. The first one does, also
    /// after a frame that did not draw it.
    pub fn keeps(&self, id: Id, place: usize) -> bool {
        place == 0 || self.0.get(&id).is_some_and(|places| place < places.len())
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}
