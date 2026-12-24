//! Draw and stack layers of graphical primitives.
use crate::core::border::Radius;
use crate::core::input_method;
use crate::core::{Point, Rectangle, Size, Transformation};
use crate::group;

/// A layer of graphical primitives.
///
/// Layers normally dictate a set of primitives that are
/// rendered in a specific order.
pub trait Layer: Default {
    /// Creates a new [`Layer`] with the given bounds.
    fn with_bounds(bounds: Rectangle) -> Self;

    /// Returns the current bounds of the [`Layer`].
    fn bounds(&self) -> Rectangle;

    /// Flushes and settles any pending group of primitives in the [`Layer`].
    ///
    /// This will be called when a [`Layer`] is finished. It allows layers to efficiently
    /// record primitives together and defer grouping until the end.
    fn flush(&mut self);

    /// Resizes the [`Layer`] to the given bounds.
    fn resize(&mut self, bounds: Rectangle);

    /// Clears all the layers contents and resets its bounds.
    fn reset(&mut self);

    /// Returns the start level of the [`Layer`].
    ///
    /// A level is a "sublayer" index inside of a [`Layer`].
    ///
    /// A [`Layer`] may draw multiple primitive types in a certain order.
    /// The level represents the lowest index of the primitive types it
    /// contains.
    ///
    /// Two layers A and B can therefore be merged if they have the same bounds
    /// and rounded clip, and the end level of A is lower or equal than the start
    /// level of B.
    fn start(&self) -> usize;

    /// Returns the end level of the [`Layer`].
    fn end(&self) -> usize;

    /// Merges a [`Layer`] with the current one.
    fn merge(&mut self, _layer: &mut Self);

    /// Sets the rectangle with rounded corners that cuts this layer on top of its bounds,
    /// in the same lengths. It may reach past them.
    ///
    /// Layers clip rectangularly by default, and ignore it; backends that support rounded
    /// clipping override this.
    fn set_rounded(&mut self, _rounded: Option<(Rectangle, Radius)>) {}

    /// Returns this layer's rounded clip, when the backend supports one.
    fn rounded(&self) -> Option<(Rectangle, Radius)> {
        None
    }
}

/// A stack of layers used for drawing.
#[derive(Debug)]
pub struct Stack<T: Layer> {
    layers: Vec<T>,
    transformations: Vec<Transformation>,
    /// The layer each open clip was started in, and whether that clip is held.
    previous: Vec<(usize, bool)>,
    current: usize,
    active_count: usize,
    split_on_pop: bool,
    input: Input,
    /// The clips that cut every clip started in them, the innermost last: it is cut to the
    /// others already. `None` starts what none of them cut, such as a picture.
    held: Vec<Option<Held>>,
}

/// A clip that cuts every clip started in it.
#[derive(Debug, Clone, Copy)]
struct Held {
    bounds: Rectangle,
    rounded: Option<(Rectangle, Radius)>,
}

/// The focused input of a frame.
#[derive(Debug, Clone, Default)]
pub struct Input {
    /// Where it is drawn, if there is one.
    pub place: Option<input_method::Place>,
    /// The boxes painted over it since.
    pub painted: Vec<Rectangle>,
}

impl<T: Layer> Stack<T> {
    /// Creates a new empty [`Stack`].
    pub fn new() -> Self {
        Self {
            layers: vec![T::default()],
            transformations: vec![Transformation::IDENTITY],
            previous: vec![],
            current: 0,
            active_count: 1,
            split_on_pop: false,
            input: Input::default(),
            held: Vec::new(),
        }
    }

    /// Records where the focused input is drawn, in the lengths of the current
    /// [`Transformation`].
    pub fn place_input(&mut self, place: input_method::Place) {
        self.input = Input {
            place: Some(
                place
                    .transform(self.transformation())
                    .clip(self.layers[self.current].bounds()),
            ),
            painted: Vec::new(),
        };
    }

    /// Records a box painted at `bounds`, in the lengths of the current [`Transformation`], if
    /// it may lie over the focused input.
    pub fn paint_over_input(&mut self, bounds: Rectangle) {
        let Some(place) = &self.input.place else {
            return;
        };
        let bounds = (bounds * self.transformation())
            .intersection(&self.layers[self.current].bounds())
            .filter(|bounds| bounds.intersects(&place.touch));

        self.input.painted.extend(bounds);
    }

    /// The boxes painted over the focused input.
    pub fn painted_over_input(&self) -> &[Rectangle] {
        &self.input.painted
    }

    /// Where the focused input recorded last is.
    pub fn input_place(&self) -> Option<input_method::Place> {
        self.input.place
    }

    /// Changes the focused input recorded last. Returns what it was.
    pub fn replace_input(&mut self, input: Input) -> Input {
        std::mem::replace(&mut self.input, input)
    }

    /// Returns a mutable reference to the current [`Layer`] of the [`Stack`], together with
    /// the current [`Transformation`].
    #[inline]
    pub fn current_mut(&mut self) -> (&mut T, Transformation) {
        let transformation = self.transformation();

        (&mut self.layers[self.current], transformation)
    }

    /// Returns the current [`Transformation`] of the [`Stack`].
    #[inline]
    pub fn transformation(&self) -> Transformation {
        self.transformations.last().copied().unwrap()
    }

    /// Pushes a new clipping region in the [`Stack`]; creating a new layer in the
    /// process.
    ///
    /// Inside a rounded clip, it is cut to that clip and its corners.
    pub fn push_clip(&mut self, bounds: Rectangle) {
        self.previous.push((self.current, false));

        self.current = self.active_count;
        self.active_count += 1;

        let mut bounds = bounds * self.transformation();
        let mut rounded = None;
        if let Some(held) = self.held() {
            bounds = bounds
                .intersection(&held.bounds)
                .unwrap_or(Rectangle::new(bounds.position(), Size::ZERO));
            rounded = held.rounded.filter(|clip| rounds(bounds, *clip));
        }

        if self.current == self.layers.len() {
            self.layers.push(T::with_bounds(bounds));
        } else {
            self.layers[self.current].resize(bounds);
        }
        if rounded.is_some() {
            self.layers[self.current].set_rounded(rounded);
        }
    }

    /// The clip that cuts what starts now, if there is one.
    fn held(&self) -> Option<Held> {
        self.held.last().copied().flatten()
    }

    /// Cuts every clip started from now on, until [`release_clip`](Self::release_clip), to
    /// the current one and its rounded corners, as a picture drawn through it would be.
    pub fn hold_clip(&mut self) {
        let layer = &self.layers[self.current];
        self.held.push(Some(Held {
            bounds: layer.bounds(),
            rounded: layer.rounded(),
        }));
    }

    /// Cuts no clip started from now on, until [`release_clip`](Self::release_clip), to the
    /// clips around it: for what is drawn at another size than it lands.
    pub fn suspend_clip(&mut self) {
        // One without room still hides all that is in it.
        let hides = |held: &Held| held.bounds.width <= 0.0 || held.bounds.height <= 0.0;
        self.held.push(self.held().filter(hides));
    }

    /// Ends what [`hold_clip`](Self::hold_clip) or [`suspend_clip`](Self::suspend_clip)
    /// started.
    pub fn release_clip(&mut self) {
        let _ = self.held.pop();
    }

    /// Whether a clip around the current one's content cuts what is drawn at `bounds`, in
    /// the lengths of the current [`Transformation`].
    pub fn cuts(&self, bounds: Rectangle) -> bool {
        let bounds = bounds * self.transformation();
        self.held().is_some_and(|held| {
            !bounds.is_within(&held.bounds.expand(0.01))
                || held.rounded.is_some_and(|clip| rounds(bounds, clip))
        })
    }

    /// `radii`, clockwise from the top left, of a box that no clip cuts, at `bounds` on the
    /// screen: each corner on one of the current rounded clip is at least as round as that.
    pub fn rounded_corners(&self, bounds: Rectangle, radii: [f32; 4]) -> [f32; 4] {
        let Some(clip) = self.layers[self.current].rounded() else {
            return radii;
        };
        let shared = shared_corners(bounds, clip);
        std::array::from_fn(|corner| radii[corner].max(shared[corner]))
    }

    /// Pushes a new *rounded* clipping region; like [`Self::push_clip`] but with the
    /// clip corners rounded by `radius`. Backends that don't support rounded clipping
    /// fall back to the rectangular clip.
    ///
    /// Every clip started in it is cut to it and its corners, until it ends.
    pub fn push_clip_rounded(&mut self, bounds: Rectangle, radius: Radius) {
        let transformation = self.transformation();
        let own = (
            bounds * transformation,
            radius * transformation.scale_factor(),
        );
        self.push_clip(bounds);
        let layer = &mut self.layers[self.current];
        let rounded = match layer.rounded() {
            Some(around) => nested(layer.bounds(), own, around),
            None => own,
        };
        layer.set_rounded(Some(rounded));

        self.hold_clip();
        if let Some((_, held)) = self.previous.last_mut() {
            *held = true;
        }
    }

    /// The bounds with each edge moved to the nearest whole pixel at the given
    /// scale factor, as a browser clips a box that is not turned.
    pub fn on_whole_pixels(&self, bounds: Rectangle, scale_factor: f32) -> Rectangle {
        let transformation = self.transformation();
        let scale = transformation.scale_factor() * scale_factor;
        if scale <= 0.0 {
            return bounds;
        }
        let shift = transformation.translation() * scale_factor;
        let land = |value: f32, shift: f32| ((value * scale + shift).round() - shift) / scale;
        let (x, y) = (land(bounds.x, shift.x), land(bounds.y, shift.y));
        Rectangle {
            x,
            y,
            width: land(bounds.x + bounds.width, shift.x) - x,
            height: land(bounds.y + bounds.height, shift.y) - y,
        }
    }

    /// Pops the current clipping region from the [`Stack`] and restores the previous one.
    ///
    /// The current layer will be recorded for drawing.
    pub fn pop_clip(&mut self) {
        self.flush();

        let (previous, held) = self.previous.pop().unwrap();
        self.current = previous;
        if held {
            self.release_clip();
        }
        if self.split_on_pop {
            self.split();
        }
    }

    /// Pushes a new [`Transformation`] in the [`Stack`].
    ///
    /// Future drawing operations will be affected by this new [`Transformation`] until
    /// it is popped using [`pop_transformation`].
    ///
    /// [`pop_transformation`]: Self::pop_transformation
    pub fn push_transformation(&mut self, transformation: Transformation) {
        self.transformations
            .push(self.transformation() * transformation);
    }

    /// Pops the current [`Transformation`] in the [`Stack`].
    pub fn pop_transformation(&mut self) {
        let _ = self.transformations.pop();
    }

    /// Returns an iterator over immutable references to the layers in the [`Stack`].
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.layers[..self.active_count].iter()
    }

    /// Returns the slice of layers in the [`Stack`].
    pub fn as_slice(&self) -> &[T] {
        &self.layers[..self.active_count]
    }

    /// Returns the mutable slice of layers in the [`Stack`].
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        &mut self.layers[..self.active_count]
    }

    /// Returns the number of active layers in the [`Stack`].
    pub fn active_count(&self) -> usize {
        self.active_count
    }

    /// Flushes and settles any primitives in the [`Stack`].
    pub fn flush(&mut self) {
        self.layers[self.current].flush();
    }

    /// Continues in a fresh layer and preserves order when enclosing clips resume.
    pub fn split(&mut self) {
        self.flush();
        let bounds = self.layers[self.current].bounds();
        let rounded = self.layers[self.current].rounded();
        self.current = self.active_count;
        self.active_count += 1;
        if self.current == self.layers.len() {
            self.layers.push(T::with_bounds(bounds));
        } else {
            self.layers[self.current].resize(bounds);
        }
        self.layers[self.current].set_rounded(rounded);
        self.split_on_pop = true;
    }

    /// Continues in a fresh layer, and leaves the order as it is without it: once an enclosing
    /// clip resumes, what comes next still goes under the layers in it.
    pub fn split_in_place(&mut self) {
        let split_on_pop = self.split_on_pop;
        self.split();
        self.split_on_pop = split_on_pop;
    }

    /// Starts layers of their own for what comes next, clipped as the current one is. What is
    /// in them is ordered as it is without: later content goes back under an inner layer.
    pub fn push_own(&mut self) {
        let bounds = self.layers[self.current].bounds();
        let rounded = self.layers[self.current].rounded();
        self.transformations.push(Transformation::IDENTITY);
        self.push_clip(bounds);
        let _ = self.transformations.pop();
        self.layers[self.current].set_rounded(rounded);
    }

    /// Ends what [`push_own`](Self::push_own) started. What comes next is drawn over it.
    pub fn pop_own(&mut self) {
        let split_on_pop = std::mem::replace(&mut self.split_on_pop, true);
        self.pop_clip();
        self.split_on_pop = split_on_pop;
    }

    /// Ends the picture started last, which is drawn elsewhere: what comes next goes on as if
    /// it was never there.
    pub fn pop_apart(&mut self) {
        let split_on_pop = self.split_on_pop;
        let _ = self.pop_picture();
        self.split_on_pop = split_on_pop;
    }

    /// Where a group that starts now is placed.
    pub fn place(&self, scale_factor: f32) -> group::Place {
        let layer = &self.layers[self.current];

        group::Place {
            frame: self.layers[0].bounds(),
            scale_factor,
            transformation: self.transformation(),
            clip: layer.bounds(),
            clip_radius: layer
                .rounded()
                .map(|clip| corners(shared_corners(layer.bounds(), clip))),
            in_picture: false,
        }
    }

    /// Starts recording a picture of the given size, with the given
    /// transformation and nothing of the current one. Returns its first layer.
    pub fn push_picture(&mut self, size: Size, transformation: Transformation) -> usize {
        self.held.push(None);
        self.transformations.push(Transformation::IDENTITY);
        self.push_clip(Rectangle::new(Point::ORIGIN, size));
        *self.transformations.last_mut().unwrap() = transformation;

        self.current
    }

    /// Ends the picture started last. Returns one past its last layer.
    pub fn pop_picture(&mut self) -> usize {
        let end = self.active_count;
        self.split_on_pop = true;
        self.pop_clip();
        self.pop_transformation();
        let _ = self.held.pop();

        end
    }

    /// Performs layer merging wherever possible.
    ///
    /// Flushes and settles any primitives in the [`Stack`].
    pub fn merge(&mut self) {
        self.flush();

        // These are the layers left to process
        let mut left = self.active_count;

        // There must be at least 2 or more layers to merge
        while left > 1 {
            // We set our target as the topmost layer left to process
            let mut current = left - 1;
            let mut target = &self.layers[current];
            let mut target_start = target.start();
            let mut target_index = current;

            // We scan downwards for a contiguous block of mergeable layer candidates
            while current > 0 {
                current -= 1;

                let candidate = &self.layers[current];
                let start = candidate.start();
                let end = candidate.end();

                // We skip empty layers
                if end == 0 {
                    continue;
                }

                // Candidate can be merged if primitive sublayers do not overlap with
                // previous targets and the clips match, rounded corners included
                if end > target_start
                    || candidate.bounds() != target.bounds()
                    || candidate.rounded() != target.rounded()
                {
                    // It is the topmost layer of the next block
                    current += 1;
                    break;
                }

                // Candidate is not empty and can be merged into
                target = candidate;
                target_start = start;
                target_index = current;
            }

            // We merge all the layers scanned into the target
            //
            // Since we use `target_index` instead of `current`, we
            // deliberately avoid merging into empty layers.
            //
            // If no candidates were mergeable, this is a no-op.
            let (head, tail) = self.layers.split_at_mut(target_index + 1);
            let layer = &mut head[target_index];

            for middle in &mut tail[0..left - target_index - 1] {
                layer.merge(middle);
            }

            // Empty layers found after the target can be skipped
            left = current;
        }
    }

    /// Clears the layers of the [`Stack`], allowing reuse.
    ///
    /// It resizes the base layer bounds to the `new_bounds`.
    ///
    /// This will normally keep layer allocations for future drawing operations.
    pub fn reset(&mut self, new_bounds: Rectangle) {
        for layer in self.layers[..self.active_count].iter_mut() {
            layer.reset();
        }

        self.layers[0].resize(new_bounds);
        self.current = 0;
        self.active_count = 1;
        self.previous.clear();
        self.split_on_pop = false;
        self.input = Input::default();
        self.held.clear();
    }
}

/// Radii clockwise from the top left as a [`Radius`].
fn corners([top_left, top_right, bottom_right, bottom_left]: [f32; 4]) -> Radius {
    Radius {
        top_left,
        top_right,
        bottom_right,
        bottom_left,
    }
}

/// How far each corner of `bounds`, clockwise from the top left, is from the same corner of
/// `of`, to the inside.
fn insets(bounds: Rectangle, of: Rectangle) -> [(f32, f32); 4] {
    let left = bounds.x - of.x;
    let top = bounds.y - of.y;
    let right = of.x + of.width - bounds.x - bounds.width;
    let bottom = of.y + of.height - bounds.y - bounds.height;
    [(left, top), (right, top), (right, bottom), (left, bottom)]
}

/// Which corners of a rounded clip cut something of what `bounds` can draw.
fn cut_corners(bounds: Rectangle, (clip, radius): (Rectangle, Radius)) -> [bool; 4] {
    if bounds.width <= 0.0 || bounds.height <= 0.0 {
        return [false; 4];
    }
    let radii = fitted_radii(radius.into(), clip.size());
    let insets = insets(bounds, clip);
    std::array::from_fn(|corner| {
        let (radius, (x, y)) = (radii[corner], insets[corner]);
        let (x, y) = (radius - x.max(0.0), radius - y.max(0.0));
        x > 0.0 && y > 0.0 && x.hypot(y) > radius
    })
}

/// Whether a rounded clip cuts more of `bounds` than its rectangle does.
fn rounds(bounds: Rectangle, clip: (Rectangle, Radius)) -> bool {
    cut_corners(bounds, clip).contains(&true)
}

/// The radii of the corners of a rounded clip that `bounds` ends on, and none for the others.
fn shared_corners(bounds: Rectangle, (clip, radius): (Rectangle, Radius)) -> [f32; 4] {
    // A clip can be moved to whole pixels where what is in it is not.
    const NEAR: f32 = 0.5;
    if bounds == clip {
        return radius.into();
    }
    let radii = fitted_radii(radius.into(), clip.size());
    let insets = insets(bounds, clip);
    std::array::from_fn(|corner| {
        let (x, y) = insets[corner];
        if x.abs() <= NEAR && y.abs() <= NEAR {
            radii[corner]
        } else {
            0.0
        }
    })
}

/// The rounded clip of a layer at `bounds` in the rounded clip `around`, which reaches a corner
/// of it, when the layer has a rounded clip of its `own`.
///
/// A layer has one. Where each cuts something the other does not, it has the corners of both
/// that its bounds end on.
fn nested(
    bounds: Rectangle,
    own: (Rectangle, Radius),
    around: (Rectangle, Radius),
) -> (Rectangle, Radius) {
    let own_radii = fitted_radii(own.1.into(), own.0.size());
    let around_radii = fitted_radii(around.1.into(), around.0.size());
    let insets = insets(own.0, around.0);
    let reached = cut_corners(bounds, around);
    // From the centre of the outer corner, the farthest point of the inner one.
    let passes = |corner: usize| {
        let (radius, outer) = (own_radii[corner], around_radii[corner]);
        let (x, y) = insets[corner];
        let past = x < -0.01 || y < -0.01;
        let (x, y) = (outer - x - radius, outer - y - radius);
        // A rounder corner is inside, unless its box is not.
        let farther = x >= 0.0 && y >= 0.0 && x.hypot(y) + radius > outer + 0.01;
        reached[corner] && (past || farther)
    };

    if !(0..4).any(passes) {
        own
    } else if !rounds(bounds, own) {
        around
    } else {
        let (own, around) = (shared_corners(bounds, own), shared_corners(bounds, around));
        let radii: [f32; 4] = std::array::from_fn(|corner| own[corner].max(around[corner]));
        (bounds, corners(radii))
    }
}

/// The corners of a rounded clip of `size`, from the top left clockwise, made smaller as CSS
/// makes them: all by one factor, and only when two on one side reach past each other.
pub fn fitted_radii(radii: [f32; 4], size: Size) -> [f32; 4] {
    let [top_left, top_right, bottom_right, bottom_left] = radii.map(|radius| radius.max(0.0));
    let fits = |side: f32, a: f32, b: f32| {
        if a + b > side {
            side.max(0.0) / (a + b)
        } else {
            1.0
        }
    };
    let factor = fits(size.width, top_left, top_right)
        .min(fits(size.width, bottom_left, bottom_right))
        .min(fits(size.height, top_left, bottom_left))
        .min(fits(size.height, top_right, bottom_right));
    [top_left, top_right, bottom_right, bottom_left].map(|radius| radius * factor)
}

impl<T: Layer> Default for Stack<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::border::Radius;
    use crate::core::{Point, Size};

    /// A layer that holds the `(level, name)` of what was drawn in it.
    #[derive(Debug)]
    struct Test {
        bounds: Rectangle,
        rounded: Option<(Rectangle, Radius)>,
        drawn: Vec<(usize, &'static str)>,
    }

    impl Default for Test {
        fn default() -> Self {
            Self::with_bounds(Rectangle::INFINITE)
        }
    }

    impl Layer for Test {
        fn with_bounds(bounds: Rectangle) -> Self {
            Self {
                bounds,
                rounded: None,
                drawn: Vec::new(),
            }
        }

        fn bounds(&self) -> Rectangle {
            self.bounds
        }

        fn flush(&mut self) {}

        fn resize(&mut self, bounds: Rectangle) {
            self.bounds = bounds;
            self.rounded = None;
        }

        fn reset(&mut self) {
            *self = Self::default();
        }

        fn start(&self) -> usize {
            let levels = self.drawn.iter().map(|(level, _)| *level);
            levels.min().unwrap_or(usize::MAX)
        }

        fn end(&self) -> usize {
            let levels = self.drawn.iter().map(|(level, _)| *level);
            levels.max().unwrap_or(0)
        }

        fn merge(&mut self, layer: &mut Self) {
            self.drawn.append(&mut layer.drawn);
        }

        fn set_rounded(&mut self, rounded: Option<(Rectangle, Radius)>) {
            self.rounded = rounded;
        }

        fn rounded(&self) -> Option<(Rectangle, Radius)> {
            self.rounded
        }
    }

    #[test]
    fn the_focused_input_is_placed_on_the_screen() {
        let text = Rectangle::new(Point::new(20.0, 300.0), Size::new(200.0, 80.0));
        let place = input_method::Place {
            cursor: text,
            text,
            visible: text,
            field: text,
            touch: text,
            tint: crate::core::Color::BLACK,
        };

        let mut stack = Stack::<Test>::new();
        stack.push_clip(Rectangle::new(
            Point::new(0.0, 100.0),
            Size::new(400.0, 300.0),
        ));
        stack.push_transformation(Transformation::translate(0.0, -213.0));
        stack.place_input(place);
        stack.pop_transformation();
        stack.pop_clip();

        let placed = stack.input_place().expect("a place");
        assert_eq!(placed.text.y, 87.0);
        assert_eq!((placed.visible.y, placed.visible.height), (100.0, 67.0));

        stack.reset(Rectangle::INFINITE);
        assert_eq!(stack.input_place(), None, "a frame starts with none");
    }

    #[test]
    fn a_held_clip_cuts_the_clips_in_it_and_keeps_the_corners_they_share() {
        let own = Rectangle::new(Point::new(10.0, 10.0), Size::new(100.0, 60.0));
        let mut stack = Stack::<Test>::new();
        stack.push_clip_rounded(own, Radius::from(8.0));
        stack.hold_clip();

        // A pixel past the top left, and short of the right and bottom.
        stack.push_clip(Rectangle::new(Point::new(9.0, 9.0), Size::new(50.0, 30.0)));
        let (layer, _) = stack.current_mut();
        assert_eq!(
            layer.bounds,
            Rectangle::new(Point::new(10.0, 10.0), Size::new(49.0, 29.0))
        );
        assert_eq!(layer.rounded, Some((own, Radius::from(8.0))));
        stack.pop_clip();

        // A picture is cut where it is put down, not inside.
        let _ = stack.push_picture(Size::new(200.0, 200.0), Transformation::IDENTITY);
        stack.push_clip(Rectangle::new(Point::ORIGIN, Size::new(150.0, 150.0)));
        assert_eq!(stack.current_mut().0.bounds.width, 150.0);
        assert_eq!(stack.current_mut().0.rounded, None);
        stack.pop_clip();
        let _ = stack.pop_picture();

        stack.release_clip();
        stack.pop_clip();
        stack.push_clip(Rectangle::new(Point::ORIGIN, Size::new(150.0, 150.0)));
        assert_eq!(stack.current_mut().0.bounds.width, 150.0, "released");
    }

    #[test]
    fn a_rounded_clip_cut_by_a_held_one_rounds_only_the_corners_it_keeps() {
        let mut stack = Stack::<Test>::new();
        stack.push_clip(Rectangle::new(
            Point::new(10.0, 10.0),
            Size::new(20.0, 20.0),
        ));
        stack.hold_clip();
        stack.push_clip_rounded(
            Rectangle::new(Point::new(20.0, 20.0), Size::new(20.0, 20.0)),
            Radius::from(8.0),
        );
        let (layer, _) = stack.current_mut();
        assert_eq!(
            layer.bounds,
            Rectangle::new(Point::new(20.0, 20.0), Size::new(10.0, 10.0))
        );
        assert_eq!(
            layer.rounded,
            Some((
                Rectangle::new(Point::new(20.0, 20.0), Size::new(20.0, 20.0)),
                Radius::from(8.0)
            )),
            "the corners it loses are outside its bounds"
        );
    }

    const CARD: Rectangle = Rectangle {
        x: 10.0,
        y: 20.0,
        width: 100.0,
        height: 80.0,
    };

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        Rectangle::new(Point::new(x, y), Size::new(width, height))
    }

    /// The bounds and the rounded clip of the layer that `start` starts in a rounded card.
    fn in_card(start: impl FnOnce(&mut Stack<Test>)) -> (Rectangle, Option<(Rectangle, Radius)>) {
        let mut stack = Stack::<Test>::new();
        stack.push_clip_rounded(CARD, Radius::from(16.0));
        start(&mut stack);
        let (layer, _) = stack.current_mut();
        (layer.bounds, layer.rounded)
    }

    #[test]
    fn a_clip_in_a_rounded_one_is_cut_to_it_and_its_corners() {
        let card = Some((CARD, Radius::from(16.0)));

        let foot = rect(10.0, 90.0, 100.0, 10.0);
        assert_eq!(in_card(|stack| stack.push_clip(foot)), (foot, card));

        let past = in_card(|stack| stack.push_clip(CARD.expand(30.0)));
        assert_eq!(past, (CARD, card));

        let near = rect(12.0, 50.0, 50.0, 48.0);
        assert_eq!(in_card(|stack| stack.push_clip(near)), (near, card));

        let deep = in_card(|stack| {
            stack.push_clip(rect(30.0, 40.0, 10.0, 10.0));
            stack.push_clip(foot);
        });
        assert_eq!(deep, (foot, card), "whatever is between them");

        let split = in_card(|stack| {
            stack.push_clip(foot);
            stack.split();
        });
        assert_eq!(split, (foot, card));
    }

    #[test]
    fn a_clip_clear_of_the_corners_stays_rectangular() {
        let list = rect(10.0, 36.0, 100.0, 48.0);
        assert_eq!(in_card(|stack| stack.push_clip(list)), (list, None));

        // In the square of a corner, and inside its curve.
        let inside = rect(15.0, 25.0, 20.0, 20.0);
        assert_eq!(in_card(|stack| stack.push_clip(inside)), (inside, None));

        let (bounds, rounded) = in_card(|stack| stack.push_clip(rect(500.0, 0.0, 9.0, 9.0)));
        assert_eq!((bounds.size(), rounded), (Size::ZERO, None));
    }

    #[test]
    fn a_rounded_clip_ends_with_its_own_layer() {
        let mut stack = Stack::<Test>::new();
        stack.push_clip_rounded(CARD, Radius::from(16.0));
        stack.push_clip_rounded(rect(10.0, 20.0, 50.0, 50.0), Radius::from(4.0));
        stack.pop_clip();
        stack.push_clip(CARD);
        assert_eq!(
            stack.current_mut().0.rounded,
            Some((CARD, Radius::from(16.0)))
        );
        stack.pop_clip();
        stack.pop_clip();
        stack.push_clip(CARD.expand(5.0));
        let (layer, _) = stack.current_mut();
        assert_eq!((layer.bounds, layer.rounded), (CARD.expand(5.0), None));
    }

    #[test]
    fn a_rounded_clip_in_another_keeps_the_corners_that_cut() {
        let rounded = |bounds: Rectangle, radius: f32| {
            in_card(|stack| stack.push_clip_rounded(bounds, Radius::from(radius)))
        };

        for (bounds, radius) in [
            (rect(40.0, 40.0, 30.0, 30.0), 4.0),
            // Around the same centres, as the inside of a border.
            (CARD.shrink(1.0), 15.0),
            (CARD, 20.0),
        ] {
            assert_eq!(
                rounded(bounds, radius),
                (bounds, Some((bounds, Radius::from(radius))))
            );
        }

        assert_eq!(
            rounded(CARD.expand(8.0), 6.0),
            (CARD, Some((CARD, Radius::from(16.0)))),
            "its own corners are cut off"
        );

        // It ends on the bottom of the card, and has its own corners at the top.
        let half = rect(10.0, 60.0, 100.0, 40.0);
        assert_eq!(
            rounded(half, 6.0),
            (
                half,
                Some((
                    half,
                    Radius {
                        top_left: 6.0,
                        top_right: 6.0,
                        bottom_right: 16.0,
                        bottom_left: 16.0,
                    }
                ))
            )
        );
    }

    #[test]
    fn a_rounded_clip_cuts_through_what_moves_and_scales() {
        let mut stack = Stack::<Test>::new();
        stack.push_transformation(Transformation::scale(2.0));
        stack.push_clip_rounded(CARD, Radius::from(16.0));
        let card = Some((CARD * 2.0, Radius::from(32.0)));
        assert_eq!(stack.current_mut().0.rounded, card);

        stack.push_transformation(Transformation::translate(10.0, -30.0));
        stack.push_transformation(Transformation::scale(0.5));
        // (0, 200, 40, 60) lands at (20, 140, 40, 60) on the screen.
        stack.push_clip(rect(0.0, 200.0, 40.0, 60.0));
        let (layer, _) = stack.current_mut();
        assert_eq!(layer.bounds, rect(20.0, 140.0, 40.0, 60.0));
        assert_eq!(layer.rounded, card);
    }

    #[test]
    fn a_suspended_clip_cuts_nothing_but_one_without_room() {
        let mut stack = Stack::<Test>::new();
        stack.push_clip_rounded(CARD, Radius::from(16.0));
        stack.suspend_clip();
        stack.push_clip(CARD.expand(5.0));
        let (layer, _) = stack.current_mut();
        assert_eq!((layer.bounds, layer.rounded), (CARD.expand(5.0), None));
        stack.pop_clip();
        stack.release_clip();
        assert!(stack.cuts(CARD));

        stack.push_clip(Rectangle::default());
        stack.hold_clip();
        stack.suspend_clip();
        stack.push_clip(CARD);
        assert_eq!(stack.current_mut().0.bounds.size(), Size::ZERO);
    }

    #[test]
    fn a_box_no_clip_cuts_takes_the_corners_it_shares() {
        let mut stack = Stack::<Test>::new();
        let foot = rect(10.0, 60.0, 100.0, 40.0);
        assert_eq!(stack.rounded_corners(foot, [2.0; 4]), [2.0; 4]);
        stack.push_clip_rounded(CARD, Radius::from(16.0));
        assert_eq!(
            stack.rounded_corners(foot, [2.0; 4]),
            [2.0, 2.0, 16.0, 16.0]
        );
    }

    #[test]
    fn a_layer_with_the_corners_of_the_clip_around_it_merges_only_with_its_like() {
        let foot = rect(10.0, 90.0, 100.0, 10.0);
        let mut stack = Stack::<Test>::new();
        let draw = |stack: &mut Stack<Test>, what| {
            stack.push_clip(foot);
            stack.current_mut().0.drawn.push(what);
            stack.pop_clip();
        };
        draw(&mut stack, (QUAD, "outside"));
        stack.push_clip_rounded(CARD, Radius::from(16.0));
        draw(&mut stack, (QUAD, "ground"));
        draw(&mut stack, (TEXT, "label"));
        stack.pop_clip();
        stack.merge();

        let drawn: Vec<Vec<_>> = stack
            .iter()
            .filter(|layer| !layer.drawn.is_empty())
            .map(|layer| layer.drawn.iter().map(|(_, name)| *name).collect())
            .collect();
        assert_eq!(drawn, [vec!["outside"], vec!["ground", "label"]]);
    }

    #[test]
    fn corners_shrink_only_when_two_on_a_side_reach_past_each_other() {
        let square = Size::new(10.0, 10.0);
        assert_eq!(
            fitted_radii([8.0, 0.0, 0.0, 0.0], square),
            [8.0, 0.0, 0.0, 0.0]
        );
        assert_eq!(
            fitted_radii([8.0, 8.0, 0.0, 0.0], square),
            [5.0, 5.0, 0.0, 0.0]
        );
        assert_eq!(
            fitted_radii([999.0; 4], Size::new(100.0, 40.0)),
            [20.0; 4],
            "a pill"
        );
    }

    const QUAD: usize = 1;
    const TEXT: usize = 2;

    fn clip(width: f32) -> Rectangle {
        Rectangle::new(Point::ORIGIN, Size::new(width, 50.0))
    }

    /// Draws each `(clip, radius, what)` in a layer of its own, merges them, and
    /// returns what is left in each, with the clip it draws with.
    fn merged(
        layers: &[(Rectangle, f32, &[(usize, &'static str)])],
    ) -> Vec<(Rectangle, f32, Vec<&'static str>)> {
        let mut stack = Stack::<Test>::new();

        for (bounds, radius, drawn) in layers {
            if *radius > 0.0 {
                stack.push_clip_rounded(*bounds, Radius::from(*radius));
            } else {
                stack.push_clip(*bounds);
            }

            stack.current_mut().0.drawn.extend_from_slice(drawn);
            stack.pop_clip();
        }

        stack.merge();

        stack
            .iter()
            .filter(|layer| !layer.drawn.is_empty())
            .map(|layer| {
                let names = layer.drawn.iter().map(|(_, name)| *name).collect();

                (
                    layer.bounds,
                    layer.rounded.map_or(0.0, |(_, radius)| radius.top_left),
                    names,
                )
            })
            .collect()
    }

    #[test]
    fn a_split_in_place_leaves_the_order_after_it() {
        let order = |split: fn(&mut Stack<Test>)| {
            let mut stack = Stack::<Test>::new();
            split(&mut stack);
            stack.push_clip(clip(100.0));
            stack.current_mut().0.drawn.push((QUAD, "inner"));
            stack.pop_clip();
            stack.current_mut().0.drawn.push((QUAD, "after"));
            stack.flush();
            let drawn = stack.iter().flat_map(|layer| layer.drawn.clone());
            drawn.map(|(_, name)| name).collect::<Vec<_>>()
        };
        assert_eq!(order(|_| {}), ["after", "inner"]);
        assert_eq!(order(Stack::split_in_place), ["after", "inner"]);
        assert_eq!(order(Stack::split), ["inner", "after"]);
    }

    #[test]
    fn two_layers_with_one_clip_merge() {
        let a = clip(100.0);

        assert_eq!(
            merged(&[(a, 0.0, &[(QUAD, "row")]), (a, 0.0, &[(TEXT, "label")])]),
            [(a, 0.0, vec!["row", "label"])]
        );
    }

    #[test]
    fn a_whole_block_merges_into_its_lowest_layer() {
        let a = clip(100.0);

        assert_eq!(
            merged(&[
                (a, 0.0, &[(QUAD, "1")]),
                (a, 0.0, &[(QUAD, "2")]),
                (a, 0.0, &[(QUAD, "3")]),
                (a, 0.0, &[(TEXT, "4")]),
            ]),
            [(a, 0.0, vec!["1", "2", "3", "4"])]
        );
    }

    #[test]
    fn an_empty_layer_never_lends_its_clip() {
        let (a, narrow) = (clip(100.0), clip(10.0));

        assert_eq!(
            merged(&[
                (a, 0.0, &[(QUAD, "row")]),
                (narrow, 0.0, &[]),
                (a, 0.0, &[(TEXT, "label")]),
            ]),
            [(a, 0.0, vec!["row", "label"])]
        );
    }

    #[test]
    fn a_layer_that_ends_a_block_starts_the_next() {
        let (a, b) = (clip(100.0), clip(10.0));

        assert_eq!(
            merged(&[
                (a, 0.0, &[(QUAD, "row")]),
                (a, 0.0, &[(TEXT, "label")]),
                (b, 0.0, &[(QUAD, "menu")]),
            ]),
            [(a, 0.0, vec!["row", "label"]), (b, 0.0, vec!["menu"])]
        );
    }

    #[test]
    fn layers_that_would_change_the_drawing_order_stay_apart() {
        let a = clip(100.0);

        assert_eq!(
            merged(&[(a, 0.0, &[(TEXT, "label")]), (a, 0.0, &[(QUAD, "cover")])]),
            [(a, 0.0, vec!["label"]), (a, 0.0, vec!["cover"])]
        );
    }

    #[test]
    fn layers_merge_only_with_the_same_rounded_clip() {
        let a = clip(100.0);

        for (under, over) in [(0.0, 12.0), (12.0, 0.0), (8.0, 12.0)] {
            assert_eq!(
                merged(&[(a, under, &[(QUAD, "under")]), (a, over, &[(QUAD, "over")])]),
                [(a, under, vec!["under"]), (a, over, vec!["over"])]
            );
        }

        assert_eq!(
            merged(&[(a, 12.0, &[(QUAD, "under")]), (a, 12.0, &[(QUAD, "over")])]),
            [(a, 12.0, vec!["under", "over"])]
        );
    }
}
