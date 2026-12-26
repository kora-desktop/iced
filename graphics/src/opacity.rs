//! Opacity groups, kept the same way by every renderer.
//!
//! A group fades its contents as one layer, the way CSS `opacity` does: the
//! contents are drawn offscreen at full strength and composited once. So a
//! faded label over a faded fill shows the label, not the fill through it.
//! A group can also be composited through a [`Stretch`] instead.
//!
//! A group that holds a backdrop blur, or a layer drawn over one, cannot be
//! drawn offscreen, because the blur reads the finished frame. Its contents
//! are scaled one by one instead, and a stretch is dropped. Both renderers
//! decide this here, so they draw the same picture.
use crate::core::border::Radius;
use crate::core::css;
use crate::core::renderer::{Filter, Group};
use crate::core::{Matrix, Rectangle, Transformation};
use crate::group::{self, Picture, Place, Placement};
use crate::layer;
use crate::stretch::Stretch;
/// its stretch.
/// How many pictures drawn directly may hold one another. Each one clips
/// what it holds in its own lengths, and a renderer keeps only so many clips.
pub const MAX_DIRECT_DEPTH: usize = 3;

/// Above this opacity a group changes no 8-bit channel by more than rounding.
const SHOWN_OPAQUE: f32 = 1.0 - 0.5 / 255.0;

/// Whether a matrix turns, slants or tilts what it draws.
fn turned(matrix: Matrix) -> bool {
    let m = matrix.to_columns();
    [m[1], m[3], m[4], m[7]].iter().any(|v| v.abs() > 1.0e-6)
}

/// A picture drawn straight onto what is below it, found by
/// [`Groups::direct`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Direct {
    /// Where each point of the picture lands on the canvas it is drawn on,
    /// through every picture around it that is drawn directly too.
    pub matrix: Matrix,
    /// Where each point of the picture is in the lengths its group was laid
    /// out in, so that it is drawn on the grid a browser lays boxes out on.
    pub layout: Transformation,
    /// How many pictures drawn directly hold it, itself included.
    pub depth: usize,
    /// The opacity folded into what it draws, through every picture around
    /// it that is drawn directly too.
    pub opacity: f32,
}

/// Whether a matrix keeps lines that are apart parallel: no perspective.
pub fn is_flat(matrix: Matrix) -> bool {
    let columns = matrix.to_columns();
    columns[3].abs() < 1.0e-6 && columns[7].abs() < 1.0e-6
}

/// A group composited offscreen: its layers, end exclusive, its opacity and
/// its stretch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Region {
    /// The first layer of the group.
    pub start: usize,
    /// One past the last layer of the group.
    pub end: usize,
    /// The opacity the group is composited with.
    pub opacity: f32,
    /// The stretch the group is composited through, if any.
    pub stretch: Option<Stretch>,
    picture: css::Only<Option<usize>>,
}

impl Region {
    /// The picture the group is drawn in, if it is a group of
    /// [`Groups::start_group`]: an index into [`Groups::pictures`].
    pub fn picture(&self) -> Option<usize> {
        self.picture.get().copied().flatten()
    }
}

/// What a renderer does when a group starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Start {
    /// Fully opaque: nothing to do.
    Pass,
    /// Too opaque to change a pixel, but apart from what is drawn around it:
    /// start a fresh layer and draw in place.
    Split,
    /// Start a fresh layer and report its index with [`Groups::open`].
    Composite,
}

/// What a renderer does when a group ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum End {
    /// Nothing to undo.
    Pass,
    /// Start a fresh layer for what comes after the group.
    Split,
    /// The group's layers end here; report the end with [`Groups::close`].
    Close,
}

#[derive(Debug, Clone)]
enum Open {
    Pass,
    Split,
    Composite {
        start: usize,
        opacity: f32,
        backdrop: bool,
        stretch: Option<Stretch>,
    },
    /// A group recorded in place, under a transformation.
    Moved,
    /// A group recorded in place, under a transformation, with every clip in it cut to the
    /// one it started in.
    Held,
    /// A group recorded in a picture of its own.
    Picture {
        start: usize,
        picture: usize,
        /// Where the focused input drawn before it is.
        input: layer::Input,
    },
}

/// The opacity groups of one frame.
#[derive(Debug, Default)]
pub struct Groups {
    open: Vec<Open>,
    regions: Vec<Region>,
    pictures: css::Only<Pictures>,
}

#[derive(Debug, Default)]
struct Pictures {
    all: Vec<Picture>,
    budget: group::Budget,
}

/// A group that holds a backdrop, so its recorded layers are scaled by its
/// opacity instead of composited.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scaled {
    /// The first layer of the group.
    pub start: usize,
    /// One past the last layer of the group.
    pub end: usize,
    /// The opacity to scale the layers by.
    pub opacity: f32,
}

impl Groups {
    /// Creates an empty set of groups.
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a group with the given opacity.
    pub fn start(&mut self, opacity: f32) -> Start {
        let opacity = opacity.clamp(0.0, 1.0);

        if opacity >= 1.0 {
            self.open.push(Open::Pass);
            return Start::Pass;
        }

        // Composited, it would show the same 8-bit pixels at a cost, and a
        // page asks for it to keep a layer apart.
        if opacity > SHOWN_OPAQUE {
            self.open.push(Open::Split);
            return Start::Split;
        }

        self.open.push(Open::Composite {
            start: usize::MAX,
            opacity,
            backdrop: false,
            stretch: None,
        });

        Start::Composite
    }

    /// Starts a group composited through `stretch`.
    pub fn start_stretch(&mut self, stretch: Stretch) -> Start {
        if stretch.is_empty() {
            self.open.push(Open::Pass);
            return Start::Pass;
        }

        self.open.push(Open::Composite {
            start: usize::MAX,
            opacity: 1.0,
            backdrop: false,
            stretch: Some(stretch),
        });

        Start::Composite
    }

    /// Records the first layer of the group just started with [`Start::Composite`].
    pub fn open(&mut self, start: usize) {
        if let Some(Open::Composite { start: first, .. }) = self.open.last_mut() {
            *first = start;
        }
    }

    /// Ends the innermost group.
    pub fn end(&mut self) -> End {
        match self.open.last() {
            None | Some(Open::Pass | Open::Moved | Open::Held | Open::Picture { .. }) => {
                let _ = self.open.pop();
                End::Pass
            }
            Some(Open::Split) => {
                let _ = self.open.pop();
                End::Split
            }
            Some(Open::Composite { .. }) => End::Close,
        }
    }

    /// Closes the group [`End::Close`] asked for, at the given end layer.
    ///
    /// Returns the layers to scale when the group held a backdrop.
    pub fn close(&mut self, end: usize) -> Option<Scaled> {
        let Some(Open::Composite {
            start,
            opacity,
            backdrop,
            stretch,
        }) = self.open.pop()
        else {
            return None;
        };

        if backdrop {
            return (opacity < 1.0).then_some(Scaled {
                start,
                end,
                opacity,
            });
        }

        if end > start {
            self.regions.push(Region {
                start,
                end,
                opacity,
                stretch,
                picture: css::Only::default(),
            });
        }

        None
    }

    /// The first layer of the group [`End::Close`] asked to close, when its
    /// opacity alone composites it: no stretch, and no backdrop inside.
    pub fn fading(&self) -> Option<usize> {
        match self.open.last() {
            Some(Open::Composite {
                start,
                stretch: None,
                backdrop: false,
                ..
            }) => Some(*start),
            _ => None,
        }
    }

    /// Closes the group [`End::Close`] asked for as one whose recorded layers
    /// are scaled by its opacity instead of composited. Only a group that
    /// draws nothing over itself looks the same that way.
    pub fn close_scaled(&mut self, end: usize) -> Option<Scaled> {
        let Some(Open::Composite { start, opacity, .. }) = self.open.pop() else {
            return None;
        };

        (opacity < 1.0 && end > start).then_some(Scaled {
            start,
            end,
            opacity,
        })
    }

    /// Records a backdrop blur, or a layer drawn over one: every open group
    /// holds it and is scaled instead of composited.
    pub fn mark_backdrop(&mut self) {
        for open in &mut self.open {
            if let Open::Composite { backdrop, .. } = open {
                *backdrop = true;
            }
        }
    }

    /// Starts a group in `layers`, moving what it draws to where it is recorded.
    pub fn start_group<T: layer::Layer>(
        &mut self,
        layers: &mut layer::Stack<T>,
        group: &Group,
        bounds: Rectangle,
        scale_factor: f32,
    ) {
        self.start_group_with(layers, group, bounds, scale_factor, || true);
    }

    /// Starts a group as [`start_group`](Self::start_group) does. `composites` is asked only
    /// when the group needs a picture; without one it draws in place, without its effects.
    pub fn start_group_with<T: layer::Layer>(
        &mut self,
        layers: &mut layer::Stack<T>,
        group: &Group,
        bounds: Rectangle,
        scale_factor: f32,
        composites: impl FnOnce() -> bool,
    ) {
        let at = Place {
            in_picture: self.in_picture(),
            enlarged: self.enlarged(),
            ..layers.place(scale_factor)
        };
        let Some(pictures) = self.pictures.get_mut() else {
            self.open.push(Open::Pass);
            return;
        };

        let placement = match group::place(group, bounds, at, &mut pictures.budget) {
            Placement::Picture(picture, _) if !composites() => {
                pictures.budget.close(&picture);
                group::without_picture(group, bounds)
            }
            placement => placement,
        };
        match placement {
            Placement::Direct(transformation) => {
                layers.push_transformation(transformation);
                self.open.push(Open::Moved);
            }
            Placement::Held(transformation) => {
                layers.push_transformation(transformation);
                layers.hold_clip();
                self.open.push(Open::Held);
            }
            Placement::Picture(picture, transformation) => {
                self.open.push(Open::Picture {
                    input: layers.replace_input(layer::Input::default()),
                    start: layers.push_picture(picture.size, transformation),
                    picture: pictures.all.len(),
                });
                pictures.all.push(picture);
            }
        }
    }

    /// Records glass in `layers`: what was drawn before it behind `bounds`,
    /// through `filters`, cut to corners of `radii`. Returns its region and
    /// its picture, unless nothing of it shows.
    pub fn draw_glass<T: layer::Layer>(
        &mut self,
        layers: &mut layer::Stack<T>,
        bounds: Rectangle,
        radii: [f32; 4],
        filters: &[Filter],
        scale_factor: f32,
    ) -> Option<(Region, &Picture)> {
        let at = Place {
            enlarged: self.enlarged(),
            ..layers.place(scale_factor)
        };
        let Pictures { all, budget } = self.pictures.get_mut()?;
        let picture = group::glass(bounds, radii, filters, &at, budget)?;
        budget.close(&picture);

        // Nothing is drawn in its layer, which holds its place among the others.
        let start = layers.push_picture(picture.size, Transformation::IDENTITY);
        let region = Region {
            start,
            end: layers.pop_picture(),
            opacity: 1.0,
            stretch: None,
            picture: css::Only::new(Some(all.len())),
        };
        self.regions.push(region);
        all.push(picture);

        Some((region, &all[all.len() - 1]))
    }

    /// Ends the innermost group in `layers`. Returns its layers and the
    /// picture they are drawn in, if it has one.
    pub fn end_group<T: layer::Layer>(
        &mut self,
        layers: &mut layer::Stack<T>,
    ) -> Option<(Region, &Picture)> {
        match self.open.pop()? {
            Open::Picture {
                start,
                picture,
                input,
            } => {
                let region = Region {
                    start,
                    end: layers.pop_picture(),
                    opacity: 1.0,
                    stretch: None,
                    picture: css::Only::new(Some(picture)),
                };
                self.regions.push(region);

                let Pictures { all, budget } = self.pictures.get_mut()?;
                let picture = &all[picture];
                budget.close(picture);

                // What was recorded in the picture is where the picture lands.
                let inside = layers.replace_input(input);
                if let Some(place) = inside.place.and_then(|place| place.through(picture.matrix)) {
                    let painted = inside.painted.into_iter();
                    let _ = layers.replace_input(layer::Input {
                        place: Some(place.clip(picture.clip)),
                        painted: painted
                            .filter_map(|bounds| picture.matrix.bounds(bounds))
                            .filter_map(|bounds| bounds.intersection(&picture.clip))
                            .collect(),
                    });
                } else if let Some(bounds) = picture
                    .matrix
                    .bounds(Rectangle::with_size(picture.size))
                    .and_then(|bounds| bounds.intersection(&picture.clip))
                {
                    layers.paint_over_input(bounds);
                }

                Some((region, picture))
            }
            Open::Moved => {
                layers.pop_transformation();
                None
            }
            Open::Held => {
                layers.release_clip();
                layers.pop_transformation();
                None
            }
            Open::Pass | Open::Split | Open::Composite { .. } => None,
        }
    }

    /// Whether `region`, the last group to end, holds other composited groups.
    pub fn holds_others(&self, region: &Region) -> bool {
        self.regions
            .iter()
            .rev()
            .skip(1)
            .take_while(|other| other.end > region.start)
            .any(|other| other.start >= region.start)
    }

    /// Gives the frame back what `region`, the last group to end, took of it, when it goes
    /// straight through its matrix whatever is around it. `drawable` tells whether its layers
    /// can.
    pub fn refund(&mut self, region: &Region, drawable: impl FnOnce() -> bool) {
        let direct = |picture: &Picture| {
            picture.plain()
                && (picture.clip_radius).is_none_or(|radius| radius == Radius::default())
        };
        if let Some(at) = region.picture()
            && direct(&self.pictures()[at])
            && !self.holds_others(region)
            && drawable()
            && let Some(Pictures { all, budget }) = self.pictures.get_mut()
        {
            budget.refund(&all[at]);
        }
    }

    /// Forgets the last group to end: its layers are drawn in place instead.
    pub fn forget_last(&mut self) {
        let picture = self.regions.pop().and_then(|region| region.picture());
        if let (Some(picture), Some(pictures)) = (picture, self.pictures.get_mut())
            && picture + 1 == pictures.all.len()
        {
            let _ = pictures.all.pop();
        }
    }

    /// The pictures of the groups of the frame.
    pub fn pictures(&self) -> &[Picture] {
        self.pictures.get().map_or(&[], |pictures| &pictures.all)
    }

    /// Whether a group blends with the frame itself, or glass sees it.
    pub fn reads_frame(&self) -> bool {
        let pictures = self.pictures();
        if pictures.is_empty() {
            return false;
        }
        let picture = |region: &Region| region.picture().map(|picture| &pictures[picture]);

        self.regions.iter().enumerate().any(|(index, region)| {
            let Some(this) = picture(region) else {
                return false;
            };
            let glass = this.glass.is_some();
            if !glass && !group::blends(this.blend) {
                return false;
            }
            // The regions around one come after it.
            !self.regions[index + 1..].iter().any(|outer| {
                outer.start <= region.start
                    && outer.end >= region.end
                    && (!glass || picture(outer).is_some_and(|outer| outer.root))
            })
        })
    }

    /// Whether a group started with [`start_group`](Self::start_group) is open.
    pub fn in_group(&self) -> bool {
        css::ENABLED
            && self
                .open
                .iter()
                .any(|open| matches!(open, Open::Moved | Open::Held | Open::Picture { .. }))
    }

    /// Whether what is drawn now goes into a group's picture.
    pub fn in_picture(&self) -> bool {
        css::ENABLED
            && self
                .open
                .iter()
                .any(|open| matches!(open, Open::Picture { .. }))
    }

    /// How many times larger than on the frame what is drawn now is drawn.
    fn enlarged(&self) -> f32 {
        let picture = self.open.iter().rev().find_map(|open| match open {
            Open::Picture { picture, .. } => Some(*picture),
            _ => None,
        });
        picture
            .and_then(|picture| self.pictures().get(picture))
            .map_or(1.0, |picture| picture.enlarged)
    }

    /// Whether what is drawn now lands turned or slanted, so that a browser
    /// puts none of it on the pixel grid.
    pub fn in_turned_picture(&self) -> bool {
        let pictures = self.pictures();
        css::ENABLED
            && self.open.iter().any(|open| match open {
                Open::Picture { picture, .. } => pictures
                    .get(*picture)
                    .is_some_and(|picture| turned(picture.matrix)),
                _ => false,
            })
    }

    /// Whether what is drawn now goes into a picture that is composited, as
    /// one that fades, filters, blends or tiles is, rather than one that may
    /// be drawn straight through its matrix.
    pub fn in_composited_picture(&self) -> bool {
        let picture = self.open.iter().rev().find_map(|open| match open {
            Open::Picture { picture, .. } => Some(*picture),
            _ => None,
        });
        css::ENABLED
            && picture
                .and_then(|picture| self.pictures().get(picture))
                .is_some_and(|picture| !picture.plain())
    }

    /// Makes the picture being drawn as large as the frame, for what can only
    /// draw on a target of that size.
    pub fn fill_picture(&mut self) {
        let Some(pictures) = self.pictures.get_mut() else {
            return;
        };
        let picture = self.open.iter().rev().find_map(|open| match open {
            Open::Picture { picture, .. } => Some(*picture),
            _ => None,
        });
        if let Some(picture) = picture {
            pictures.all[picture].full = true;
        }
    }

    /// Returns the composited groups of the frame, innermost first within
    /// each nest.
    pub fn regions(&self) -> &[Region] {
        &self.regions
    }

    /// Which regions are pictures drawn straight onto what is below them
    /// through their matrix, as a browser draws a transformed box, instead of
    /// composited. `drawable` says whether a renderer can draw the layers in a
    /// range through a matrix, flat or with perspective.
    ///
    /// Only a picture that composites plainly qualifies (no opacity, filter,
    /// blend, mask or tile), or one that only fades when `folds` says its
    /// layers draw one thing, whose opacity then multiplies that draw as a
    /// browser folds it; and only with every group inside it drawn directly
    /// too. A plain picture in rounded corners that draws more than one thing
    /// composites, unless `composites` says the renderer cannot composite that
    /// picture now.
    pub fn direct(
        &self,
        drawable: impl Fn(std::ops::Range<usize>, bool) -> bool,
        folds: impl Fn(std::ops::Range<usize>) -> bool,
        mut composites: impl FnMut(usize) -> bool,
        cuts_glass: bool,
    ) -> Vec<Option<Direct>> {
        let pictures = self.pictures();
        let regions = &self.regions;
        let (order, containers) = nesting(regions);
        let mut place = vec![0; regions.len()];
        for (at, index) in order.iter().enumerate() {
            place[*index] = at;
        }
        let eligible: Vec<bool> = regions
            .iter()
            .map(|region| {
                region.picture().is_some_and(|at| {
                    let picture = &pictures[at];
                    let one = || folds(region.start..region.end);
                    // Drawn directly, each thing in it is cut at the rounded corners on its
                    // own, so what is under one shows at the edge of the next.
                    let rounded = picture
                        .clip_radius
                        .is_some_and(|radius| radius != Radius::default());
                    (picture.plain() && (!rounded || one() || !composites(at)))
                        || (picture.fades_only() && one())
                })
            })
            .collect();
        // A renderer that cuts glass draws it onto the target below with the group it is in,
        // unless the glass sees only the group.
        let glass: Vec<bool> = regions
            .iter()
            .map(|region| {
                cuts_glass
                    && region
                        .picture()
                        .is_some_and(|at| pictures[at].glass.is_some())
            })
            .collect();
        let mut banned = vec![false; regions.len()];
        for inner in (0..regions.len()).filter(|inner| glass[*inner]) {
            for outer in &containers[inner] {
                let plain = regions[*outer]
                    .picture()
                    .is_some_and(|at| pictures[at].plain() && !pictures[at].root);
                banned[*outer] |= !plain;
            }
        }

        loop {
            // A region qualifies only with everything inside it qualifying.
            let mut spoilt = vec![false; regions.len()];
            for inner in (0..regions.len())
                .filter(|inner| !glass[*inner] && (banned[*inner] || !eligible[*inner]))
            {
                for outer in &containers[inner] {
                    spoilt[*outer] = true;
                }
            }
            let candidate: Vec<bool> = (0..regions.len())
                .map(|index| !banned[index] && eligible[index] && !spoilt[index])
                .collect();

            let mut direct: Vec<Option<Direct>> = vec![None; regions.len()];
            let mut changed = false;
            for &index in &order {
                if !candidate[index] {
                    continue;
                }
                let picture = &pictures[regions[index].picture().unwrap_or_default()];
                // The innermost group around it that is drawn directly.
                let parent = containers[index]
                    .iter()
                    .filter(|outer| direct[**outer].is_some())
                    .max_by_key(|outer| place[**outer])
                    .and_then(|outer| direct[*outer]);
                // Drawn in the lengths it was laid out in rather than in the
                // pixels of its picture.
                let placed =
                    Matrix::translate(picture.to_grid.x, picture.to_grid.y) * picture.matrix;
                let own = picture.opacity.clamp(0.0, 1.0);
                let (outer, layout, depth, opacity) = match parent {
                    Some(parent) => (
                        parent.matrix * Matrix::from(parent.layout) * placed,
                        parent.layout * picture.unscale,
                        parent.depth + 1,
                        parent.opacity * own,
                    ),
                    None => (placed, picture.unscale, 1, own),
                };
                let matrix = outer * Matrix::from(layout.inverse());
                let region = &regions[index];
                if depth > MAX_DIRECT_DEPTH || !drawable(region.start..region.end, is_flat(matrix))
                {
                    banned[index] = true;
                    changed = true;
                    continue;
                }
                direct[index] = Some(Direct {
                    matrix,
                    layout,
                    depth,
                    opacity,
                });
            }

            if !changed {
                return direct;
            }
        }
    }

    /// Whether any composited group is stretched.
    pub fn stretches(&self) -> bool {
        self.regions.iter().any(|region| region.stretch.is_some())
    }

    /// Whether any group refers to layer indices.
    pub fn tracks_layers(&self) -> bool {
        !self.regions.is_empty()
            || self
                .open
                .iter()
                .any(|open| matches!(open, Open::Composite { .. } | Open::Picture { .. }))
    }

    /// The closed groups whose layers are all in `layers`, with their indices
    /// counted from its start, to draw those layers again on their own.
    pub fn within(&self, layers: std::ops::Range<usize>) -> Self {
        let mut within = Self::new();
        within.regions = self
            .regions
            .iter()
            .filter(|region| region.start >= layers.start && region.end <= layers.end)
            .map(|region| Region {
                start: region.start - layers.start,
                end: region.end - layers.start,
                ..*region
            })
            .collect();
        if within
            .regions
            .iter()
            .any(|region| region.picture().is_some())
            && let Some(pictures) = within.pictures.get_mut()
        {
            pictures.all = self.pictures().to_vec();
        }
        within
    }

    /// Forgets every group, for a new frame.
    pub fn clear(&mut self) {
        self.open.clear();
        self.regions.clear();
        if let Some(pictures) = self.pictures.get_mut() {
            pictures.all.clear();
            pictures.budget = group::Budget::default();
        }
    }
}

/// The regions in drawing order, outer before inner where they start together, and for each
/// region the others that hold all of its layers. Groups nest, so each region is held by the
/// few still open where it starts rather than by every region before it.
fn nesting(regions: &[Region]) -> (Vec<usize>, Vec<Vec<usize>>) {
    let mut order: Vec<usize> = (0..regions.len()).collect();
    order.sort_by(|a, b| {
        let (a, b) = (&regions[*a], &regions[*b]);
        a.start.cmp(&b.start).then(b.end.cmp(&a.end))
    });
    let holds = |outer: usize, inner: usize| {
        let (o, i) = (&regions[outer], &regions[inner]);
        outer != inner && i.start >= o.start && i.end <= o.end
    };
    let mut containers = vec![Vec::new(); regions.len()];
    let mut open: Vec<usize> = Vec::new();
    let mut at = 0;
    while at < order.len() {
        let start = regions[order[at]].start;
        let same = order[at..]
            .iter()
            .take_while(|index| regions[**index].start == start)
            .count();
        open.retain(|outer| regions[*outer].end >= start);
        open.extend_from_slice(&order[at..at + same]);
        for &inner in &order[at..at + same] {
            containers[inner] = open
                .iter()
                .copied()
                .filter(|outer| holds(*outer, inner))
                .collect();
        }
        at += same;
    }
    (order, containers)
}

/// Pairs each composited region with the groups opening and closing at each
/// layer, for a renderer walking its layers in order.
#[derive(Debug, Default)]
pub struct Walk {
    regions: Vec<Region>,
}

impl Walk {
    /// Orders the regions so that, at a shared layer, outer groups open first
    /// and inner groups close first.
    pub fn new(regions: &[Region]) -> Self {
        let mut regions = regions.to_vec();
        regions.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
        Self { regions }
    }

    /// The groups opening at `layer`, outermost first.
    pub fn opening(&self, layer: usize) -> impl Iterator<Item = &Region> {
        let first = self.regions.partition_point(|region| region.start < layer);
        self.regions[first..]
            .iter()
            .take_while(move |region| region.start == layer)
    }

    /// Whether any group is composited this frame.
    pub fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_opaque_group_does_nothing() {
        let mut groups = Groups::new();
        assert_eq!(groups.start(1.0), Start::Pass);
        assert_eq!(groups.end(), End::Pass);
        assert!(groups.regions().is_empty());
        assert!(!groups.tracks_layers());
    }

    #[test]
    fn a_group_too_opaque_to_show_draws_in_place() {
        let mut groups = Groups::new();
        assert_eq!(groups.start(1.0 - f32::EPSILON / 2.0), Start::Split);
        assert_eq!(groups.start(0.5), Start::Composite);
        groups.open(1);
        assert_eq!(groups.end(), End::Close);
        assert_eq!(groups.close(2), None);
        assert_eq!(groups.end(), End::Split);
        assert_eq!(groups.regions().len(), 1);
        assert!(groups.end() == End::Pass && groups.regions()[0].opacity == 0.5);
        assert_eq!(groups.start(254.0 / 255.0), Start::Composite);
    }

    #[test]
    fn a_group_that_draws_once_is_scaled_instead() {
        let mut groups = Groups::new();
        assert_eq!(groups.start(0.5), Start::Composite);
        groups.open(2);
        assert_eq!(groups.end(), End::Close);
        assert_eq!(groups.fading(), Some(2));
        assert_eq!(
            groups.close_scaled(3),
            Some(Scaled {
                start: 2,
                end: 3,
                opacity: 0.5,
            })
        );
        assert!(groups.regions().is_empty());
    }

    #[test]
    fn a_faded_group_is_composited() {
        let mut groups = Groups::new();
        assert_eq!(groups.start(0.4), Start::Composite);
        groups.open(3);
        assert_eq!(groups.end(), End::Close);
        assert_eq!(groups.close(6), None);
        assert_eq!(
            groups.regions(),
            &[Region {
                start: 3,
                end: 6,
                opacity: 0.4,
                stretch: None,
                picture: css::Only::default()
            }]
        );
    }

    #[test]
    fn a_group_holding_a_backdrop_is_scaled_instead() {
        let mut groups = Groups::new();
        assert_eq!(groups.start(0.5), Start::Composite);
        groups.open(2);
        groups.mark_backdrop();
        assert_eq!(groups.end(), End::Close);
        assert_eq!(
            groups.close(4),
            Some(Scaled {
                start: 2,
                end: 4,
                opacity: 0.5
            })
        );
        assert!(groups.regions().is_empty());
    }

    #[test]
    fn a_backdrop_scales_every_open_group_but_not_later_ones() {
        let mut groups = Groups::new();
        assert_eq!(groups.start(0.5), Start::Composite);
        groups.open(1);
        assert_eq!(groups.start(0.5), Start::Composite);
        groups.open(2);
        groups.mark_backdrop();
        assert_eq!(groups.end(), End::Close);
        assert!(groups.close(3).is_some());
        assert_eq!(groups.start(0.5), Start::Composite);
        groups.open(4);
        assert_eq!(groups.end(), End::Close);
        assert_eq!(groups.close(5), None);
        assert_eq!(groups.end(), End::Close);
        assert!(groups.close(6).is_some());
    }

    #[test]
    fn a_stretch_is_composited_unless_it_holds_a_backdrop() {
        use crate::core::{Point, Rectangle, Size, Vector};

        let stretch = Stretch {
            bounds: Rectangle::new(Point::ORIGIN, Size::new(100.0, 200.0)),
            intensity: Vector::new(0.0, 0.02),
        };
        let mut groups = Groups::new();
        assert_eq!(
            groups.start_stretch(Stretch {
                intensity: Vector::ZERO,
                ..stretch
            }),
            Start::Pass
        );
        assert_eq!(groups.end(), End::Pass);
        assert_eq!(groups.start_stretch(stretch), Start::Composite);
        groups.open(1);
        assert_eq!(groups.end(), End::Close);
        assert_eq!(groups.close(3), None);
        assert!(groups.stretches());
        assert_eq!(groups.regions()[0].stretch, Some(stretch));

        let mut groups = Groups::new();
        assert_eq!(groups.start_stretch(stretch), Start::Composite);
        groups.open(1);
        groups.mark_backdrop();
        assert_eq!(groups.end(), End::Close);
        assert_eq!(groups.close(3), None);
        assert!(!groups.stretches());
    }

    #[test]
    fn outer_groups_open_first_at_a_shared_layer() {
        let walk = Walk::new(&[
            Region {
                start: 2,
                end: 3,
                opacity: 0.5,
                stretch: None,
                picture: css::Only::default(),
            },
            Region {
                start: 2,
                end: 5,
                opacity: 0.5,
                stretch: None,
                picture: css::Only::default(),
            },
        ]);
        let ends: Vec<usize> = walk.opening(2).map(|region| region.end).collect();
        assert_eq!(ends, [5, 3]);
    }

    /// The least a stack of layers needs to place groups.
    #[cfg(feature = "css")]
    #[derive(Debug)]
    struct Plain(Rectangle, Option<Radius>);

    #[cfg(feature = "css")]
    impl Default for Plain {
        fn default() -> Self {
            Self(Rectangle::INFINITE, None)
        }
    }

    #[cfg(feature = "css")]
    impl layer::Layer for Plain {
        fn with_bounds(bounds: Rectangle) -> Self {
            Self(bounds, None)
        }

        fn set_clip_radius(&mut self, radius: Radius) {
            self.1 = Some(radius);
        }

        fn clip_radius(&self) -> Option<Radius> {
            self.1
        }

        fn bounds(&self) -> Rectangle {
            self.0
        }

        fn flush(&mut self) {}

        fn resize(&mut self, bounds: Rectangle) {
            self.0 = bounds;
        }

        fn reset(&mut self) {}

        fn start(&self) -> usize {
            0
        }

        fn end(&self) -> usize {
            0
        }

        fn merge(&mut self, _layer: &mut Self) {}
    }

    /// The groups of a box turned in a box, the inner one faded.
    #[cfg(feature = "css")]
    fn turned_and_faded(outer: f32, inner: f32) -> Groups {
        use crate::core::{Radians, Size};

        let frame = Rectangle::with_size(Size::new(200.0, 200.0));
        let bounds = Rectangle::new([40.0, 40.0].into(), Size::new(40.0, 40.0));
        let mut layers = layer::Stack::<Plain>::new();
        layers.reset(frame);
        let mut groups = Groups::new();
        let group = |opacity| Group {
            transform: Matrix::rotate(Radians(0.3)),
            opacity,
            ..Group::default()
        };
        groups.start_group(&mut layers, &group(outer), bounds, 1.0);
        groups.start_group(&mut layers, &group(inner), bounds, 1.0);
        let _ = groups.end_group(&mut layers);
        let _ = groups.end_group(&mut layers);
        groups
    }

    #[cfg(feature = "css")]
    #[test]
    fn a_faded_group_of_one_draw_is_drawn_through_its_matrix_faded() {
        let groups = turned_and_faded(1.0, 0.5);
        let direct = groups.direct(|_, _| true, |_| true, |_| true, true);
        let opacities: Vec<f32> = direct.iter().flatten().map(|d| d.opacity).collect();
        assert_eq!(opacities, [0.5, 1.0]);

        let groups = turned_and_faded(0.5, 0.4);
        let direct = groups.direct(|_, _| true, |_| true, |_| true, true);
        let mut opacities: Vec<f32> = direct.iter().flatten().map(|d| d.opacity).collect();
        opacities.sort_by(f32::total_cmp);
        assert_eq!(opacities, [0.2, 0.5]);
    }

    /// An isolated group in a box with rounded corners.
    #[cfg(feature = "css")]
    fn isolated_in_rounded_corners() -> Groups {
        use crate::core::Size;

        let frame = Rectangle::with_size(Size::new(200.0, 200.0));
        let bounds = Rectangle::new([40.0, 40.0].into(), Size::new(80.0, 40.0));
        let mut layers = layer::Stack::<Plain>::new();
        layers.reset(frame);
        layers.push_clip_rounded(bounds, Radius::from(16.0));
        let mut groups = Groups::new();
        let group = Group {
            isolated: true,
            ..Group::default()
        };
        groups.start_group(&mut layers, &group, bounds, 1.0);
        let _ = groups.end_group(&mut layers);
        layers.pop_clip();
        groups
    }

    #[cfg(feature = "css")]
    #[test]
    fn a_group_of_more_draws_in_rounded_corners_is_cut_once_as_a_picture() {
        let groups = isolated_in_rounded_corners();
        assert_eq!(groups.pictures().len(), 1);
        let direct = groups.direct(|_, _| true, |_| false, |_| true, true);
        assert!(direct.iter().all(Option::is_none));

        let direct = groups.direct(|_, _| true, |_| true, |_| true, true);
        assert!(direct.iter().all(Option::is_some));
    }

    #[cfg(feature = "css")]
    #[test]
    fn a_group_in_rounded_corners_is_drawn_directly_when_it_cannot_be_composited() {
        let groups = isolated_in_rounded_corners();
        let mut asked = Vec::new();
        let direct = groups.direct(
            |_, _| true,
            |_| false,
            |at| {
                asked.push(at);
                false
            },
            true,
        );
        assert_eq!(asked, [0]);
        assert!(direct.iter().all(Option::is_some));
    }

    #[cfg(feature = "css")]
    #[test]
    fn a_faded_group_of_more_draws_is_composited() {
        let groups = turned_and_faded(1.0, 0.5);
        let direct = groups.direct(|_, _| true, |_| false, |_| true, true);
        assert!(direct.iter().all(Option::is_none));
    }

    #[test]
    fn nesting_finds_every_region_that_holds_another() {
        // Nested, side by side, the same layers twice, and empty ones on an edge.
        let spans = [
            (0, 10),
            (0, 10),
            (0, 3),
            (3, 5),
            (3, 3),
            (5, 5),
            (5, 9),
            (6, 7),
            (6, 7),
            (9, 10),
            (10, 10),
            (2, 2),
        ];
        let regions: Vec<Region> = spans
            .iter()
            .map(|(start, end)| Region {
                start: *start,
                end: *end,
                opacity: 1.0,
                stretch: None,
                picture: css::Only::default(),
            })
            .collect();
        let (order, containers) = nesting(&regions);
        assert_eq!(order.len(), regions.len());
        for (inner, found) in containers.iter().enumerate() {
            let i = &regions[inner];
            let mut want: Vec<usize> = (0..regions.len())
                .filter(|outer| {
                    let o = &regions[*outer];
                    *outer != inner && i.start >= o.start && i.end <= o.end
                })
                .collect();
            let mut found = found.clone();
            want.sort_unstable();
            found.sort_unstable();
            assert_eq!(found, want, "the regions holding {:?}", spans[inner]);
        }
    }
}
