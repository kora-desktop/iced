//! What only CSS-like drawing needs, left out of a build without the `css`
//! feature.

/// Whether the `css` feature is on.
pub const ENABLED: bool = cfg!(feature = "css");

#[cfg(feature = "css")]
type Slot<T> = T;
#[cfg(not(feature = "css"))]
type Slot<T> = std::marker::PhantomData<T>;

/// A value only a build with the `css` feature has.
///
/// Without it, it takes no space and [`get`](Self::get) is always `None`, so
/// the compiler drops the code that needs the value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Only<T>(Slot<T>);

impl<T> Only<T> {
    /// Keeps `value`, if the feature is on.
    #[inline(always)]
    #[cfg_attr(not(feature = "css"), allow(unused_variables))]
    pub fn new(value: T) -> Self {
        #[cfg(feature = "css")]
        return Self(value);
        #[cfg(not(feature = "css"))]
        Self(std::marker::PhantomData)
    }

    /// The value, if the feature is on.
    #[inline(always)]
    pub fn get(&self) -> Option<&T> {
        #[cfg(feature = "css")]
        return Some(&self.0);
        #[cfg(not(feature = "css"))]
        None
    }

    /// The value, if the feature is on.
    #[inline(always)]
    pub fn get_mut(&mut self) -> Option<&mut T> {
        #[cfg(feature = "css")]
        return Some(&mut self.0);
        #[cfg(not(feature = "css"))]
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_costs_nothing_without_the_feature() {
        let size = if ENABLED { size_of::<[u64; 4]>() } else { 0 };
        assert_eq!(size_of::<Only<[u64; 4]>>(), size);
        assert_eq!(Only::new(1).get().is_some(), ENABLED);
    }
}
