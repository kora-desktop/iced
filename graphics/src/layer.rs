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

    /// Sets the corner radius of this layer's clip region.
    ///
    /// Layers clip rectangularly by default; backends that support rounded
    /// clipping override this to round the clip to the given `radius` (in the
    /// layer's own physical-pixel space). The default is a no-op.
    fn set_clip_radius(&mut self, _radius: crate::core::border::Radius) {}

    /// Returns this layer's rounded clip, when the backend supports one.
    fn clip_radius(&self) -> Option<crate::core::border::Radius> {
        None
    }

    /// The rectangle whose corners this layer's clip rounds, where that is not its bounds.
    fn rounded_bounds(&self) -> Option<Rectangle> {
        None
    }
}

/// A stack of layers used for drawing.
#[derive(Debug)]
pub struct Stack<T: Layer> {
    layers: Vec<T>,
    transformations: Vec<Transformation>,
    previous: Vec<usize>,
    current: usize,
    active_count: usize,
    split_on_pop: bool,
    input: Input,
    /// The clips every clip started in the current picture is cut to, with their corners;
    /// `None` starts a picture, which none of them cut.
    held: Vec<Option<(Rectangle, Radius)>>,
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
    pub fn push_clip(&mut self, bounds: Rectangle) {
        self.previous.push(self.current);

        self.current = self.active_count;
        self.active_count += 1;

        let (bounds, radius) = self.cut_to_held(bounds * self.transformation());

        if self.current == self.layers.len() {
            self.layers.push(T::with_bounds(bounds));
        } else {
            self.layers[self.current].resize(bounds);
        }
        if let Some(radius) = radius {
            self.layers[self.current].set_clip_radius(radius);
        }
    }

    /// Cuts every clip started from now on, until [`release_clip`](Self::release_clip), to
    /// the current one and its rounded corners, as a picture drawn through it would be.
    pub fn hold_clip(&mut self) {
        let layer = &self.layers[self.current];
        let radius = layer.clip_radius().unwrap_or_default();
        self.held.push(Some((layer.bounds(), radius)));
    }

    /// Ends what [`hold_clip`](Self::hold_clip) started.
    pub fn release_clip(&mut self) {
        let _ = self.held.pop();
    }

    /// The corners of what is drawn beside the layers in `bounds`, such as a blur: each at
    /// least as round as that of a held clip it stands on.
    pub fn held_corners(&self, bounds: Rectangle, radii: [f32; 4]) -> [f32; 4] {
        let [top_left, top_right, bottom_right, bottom_left] = radii;
        let own = Radius {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        };
        let held = self.held.iter().rev().map_while(Option::as_ref);
        held.fold(own, |corners, (clip, radius)| {
            largest(corners, shared_corners(bounds, *clip, *radius))
        })
        .into()
    }

    /// What the clips held in the current picture leave visible; `None` when none is held.
    pub fn held_bounds(&self) -> Option<Rectangle> {
        let held = self.held.iter().rev().map_while(Option::as_ref);
        held.map(|(clip, _)| *clip).reduce(|bounds, clip| {
            bounds
                .intersection(&clip)
                .unwrap_or(Rectangle::new(bounds.position(), Size::ZERO))
        })
    }

    /// `bounds` cut to the clips held in the current picture, and the corners it shares
    /// with them, rounded as theirs are.
    fn cut_to_held(&self, mut bounds: Rectangle) -> (Rectangle, Option<Radius>) {
        let mut corners: Option<Radius> = None;
        for (clip, radius) in self.held.iter().rev().map_while(Option::as_ref) {
            bounds = bounds
                .intersection(clip)
                .unwrap_or(Rectangle::new(bounds.position(), Size::ZERO));
            let shared = shared_corners(bounds, *clip, *radius);
            corners = Some(corners.map_or(shared, |corners| largest(corners, shared)));
        }
        (
            bounds,
            corners.filter(|corners| *corners != Radius::default()),
        )
    }

    /// Pushes a new *rounded* clipping region; like [`Self::push_clip`] but with the
    /// clip corners rounded by `radius`. Backends that don't support rounded clipping
    /// fall back to the rectangular clip.
    pub fn push_clip_rounded(&mut self, bounds: Rectangle, radius: Radius) {
        let scale = self.transformation().scale_factor();
        let own = bounds * self.transformation();
        self.push_clip(bounds);
        let layer = &mut self.layers[self.current];
        // Cut to a held clip, it keeps only the corners the cut leaves where they were.
        let radius = if matches!(self.held.last(), Some(Some(_))) {
            let kept = shared_corners(layer.bounds(), own, radius * scale);
            layer.clip_radius().map_or(kept, |held| largest(held, kept))
        } else {
            radius * scale
        };
        layer.set_clip_radius(radius);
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

        self.current = self.previous.pop().unwrap();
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
        let radius = self.layers[self.current].clip_radius();
        self.current = self.active_count;
        self.active_count += 1;
        if self.current == self.layers.len() {
            self.layers.push(T::with_bounds(bounds));
        } else {
            self.layers[self.current].resize(bounds);
        }
        if let Some(radius) = radius {
            self.layers[self.current].set_clip_radius(radius);
        }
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
        let radius = self.layers[self.current].clip_radius();
        self.transformations.push(Transformation::IDENTITY);
        self.push_clip(bounds);
        let _ = self.transformations.pop();
        if let Some(radius) = radius {
            self.layers[self.current].set_clip_radius(radius);
        }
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
            clip_radius: layer.clip_radius(),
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
                    || candidate.clip_radius() != target.clip_radius()
                    || candidate.rounded_bounds() != target.rounded_bounds()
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

/// The corners of `clip` that `bounds`, inside it, ends on, rounded as `radius` rounds them.
fn shared_corners(bounds: Rectangle, clip: Rectangle, radius: Radius) -> Radius {
    // Within half a pixel two edges are one: content laid out in fractions of a pixel would
    // else stand square in a corner it fills.
    const EDGE: f32 = 0.5;
    let on = |a: f32, b: f32| (a - b).abs() <= EDGE;
    let left = on(bounds.x, clip.x);
    let top = on(bounds.y, clip.y);
    let right = on(bounds.x + bounds.width, clip.x + clip.width);
    let bottom = on(bounds.y + bounds.height, clip.y + clip.height);
    let keep = |shared: bool, radius: f32| if shared { radius } else { 0.0 };
    Radius {
        top_left: keep(left && top, radius.top_left),
        top_right: keep(right && top, radius.top_right),
        bottom_right: keep(right && bottom, radius.bottom_right),
        bottom_left: keep(left && bottom, radius.bottom_left),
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

/// Each corner as round as the rounder of the two.
fn largest(a: Radius, b: Radius) -> Radius {
    Radius {
        top_left: a.top_left.max(b.top_left),
        top_right: a.top_right.max(b.top_right),
        bottom_right: a.bottom_right.max(b.bottom_right),
        bottom_left: a.bottom_left.max(b.bottom_left),
    }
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
        radius: Option<Radius>,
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
                radius: None,
                drawn: Vec::new(),
            }
        }

        fn bounds(&self) -> Rectangle {
            self.bounds
        }

        fn flush(&mut self) {}

        fn resize(&mut self, bounds: Rectangle) {
            self.bounds = bounds;
            self.radius = None;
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

        fn set_clip_radius(&mut self, radius: Radius) {
            self.radius = Some(radius);
        }

        fn clip_radius(&self) -> Option<Radius> {
            self.radius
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
        assert_eq!(
            layer.radius,
            Some(Radius {
                top_left: 8.0,
                top_right: 0.0,
                bottom_right: 0.0,
                bottom_left: 0.0,
            })
        );
        stack.pop_clip();

        // A column that starts a fraction of a pixel in fills the corner too; one that starts
        // beside it does not.
        for (left, corner) in [(10.2, 8.0), (11.0, 0.0)] {
            stack.push_clip(Rectangle::new(
                Point::new(left, 10.0),
                Size::new(30.0, 60.0),
            ));
            let radius = stack.current_mut().0.radius;
            assert_eq!(radius.unwrap_or_default().bottom_left, corner, "{left}");
            stack.pop_clip();
        }

        // A picture is cut where it is put down, not inside.
        let _ = stack.push_picture(Size::new(200.0, 200.0), Transformation::IDENTITY);
        stack.push_clip(Rectangle::new(Point::ORIGIN, Size::new(150.0, 150.0)));
        assert_eq!(stack.current_mut().0.bounds.width, 150.0);
        assert_eq!(stack.current_mut().0.radius, None);
        stack.pop_clip();
        let _ = stack.pop_picture();

        // What is drawn beside the layers, along its foot.
        let foot = Rectangle::new(Point::new(10.0, 50.0), Size::new(100.0, 20.0));
        assert_eq!(
            stack.held_corners(foot, [0.0, 2.0, 2.0, 0.0]),
            [0.0, 2.0, 8.0, 8.0]
        );

        stack.release_clip();
        assert_eq!(stack.held_corners(foot, [0.0; 4]), [0.0; 4]);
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
            layer.radius,
            Some(Radius {
                top_left: 8.0,
                top_right: 0.0,
                bottom_right: 0.0,
                bottom_left: 0.0,
            })
        );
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
                    layer.radius.map_or(0.0, |radius| radius.top_left),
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
