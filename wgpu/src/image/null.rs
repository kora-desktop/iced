pub use crate::graphics::Image;

#[derive(Debug, Default)]
pub struct Batch;

impl Batch {
    pub fn push(&mut self, _image: Image) {}

    pub fn clear(&mut self) {}

    pub fn is_empty(&self) -> bool {
        true
    }

    pub fn len(&self) -> usize {
        0
    }

    pub fn append(&mut self, _batch: &mut Self) {}

    pub fn iter(&self) -> std::iter::Empty<&Image> {
        std::iter::empty()
    }
}
