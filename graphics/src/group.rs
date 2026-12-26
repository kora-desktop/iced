//! Groups drawn offscreen and composited through a transform, kept the same
//! way by every renderer.
//!
//! The contents of a group are recorded moved to the top left corner of a
//! picture of their own, no larger than the frame, that holds only what can
//! show. Every renderer then draws them as it draws a frame, and composites
//! the picture with [`Picture::matrix`].
use crate::core::renderer::{Blend, Filter, Group, Panel, Quad, Tile};
use crate::core::{Matrix, Point, Rectangle, Size, Transformation, Vector, border};
use crate::filter;

/// How many groups one frame may composite.
const MAX_GROUPS: usize = 1024;

/// How many frames' worth of pixels the groups open at once may hold.
const MAX_OPEN_FRAMES: f32 = 4.0;

/// How many frames' worth of pixels all the groups of one frame may draw.
const MAX_DRAWN_FRAMES: f32 = 32.0;

/// How many times larger a [`fine`](Group::fine) group is drawn.
const FINE: f32 = 2.0;

/// How many pixels the picture of a [`fine`](Group::fine) group may have:
/// one that covers 1024 by 1024 pixels of the frame.
const MAX_FINE: f32 = 2048.0 * 2048.0;

/// How many frames' worth of pixels the pictures of the [`fine`](Group::fine)
/// groups of one frame may draw, of which each counts for at least a part.
const MAX_FINE_FRAMES: f32 = 8.0;
const LEAST_FINE_FRAME: f32 = 1.0 / 64.0;

/// How far a group is enlarged before its pixels are stretched instead.
const MAX_SCALE: f32 = 8.0;

/// A group's own picture, and how it is composited onto what is below it.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    /// The logical size of the picture.
    pub size: Size,
    /// Where each point of the picture lands below.
    pub matrix: Matrix,
    /// What the picture is clipped to below.
    pub clip: Rectangle,
    /// How the clip's corners are rounded.
    pub clip_radius: Option<border::Radius>,
    /// What is done to its pixels first, in its own lengths.
    pub filters: Vec<filter::Step>,
    /// The opacity the picture is composited with.
    pub opacity: f32,
    /// How it is put onto what is below.
    pub blend: Blend,
    /// How it is repeated, in its own lengths.
    pub tile: Option<Tile>,
    /// Whether the picture must be as large as the frame, because something
    /// in it can only draw on a target of that size.
    pub full: bool,
    /// Where each point of the picture is in the group's own lengths, before
    /// its transform.
    pub unscale: Transformation,
    /// Whether glass in it sees nothing further out.
    pub root: bool,
    /// The glass it is, if it holds what is below it rather than what its
    /// layers draw.
    pub glass: Option<Glass>,
    /// How far the box moves to put its corner on the pixel grid when it is
    /// drawn straight through its matrix, as a browser places it.
    pub to_grid: Vector,
    /// Whether it is drawn larger than it lands to smooth its edges.
    pub fine: bool,
    /// How many times larger than on the frame it is drawn, for a
    /// [`fine`](Group::fine) group it is or is in.
    pub enlarged: f32,
}

/// The shape of glass: a rounded rectangle, in the lengths of its picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glass {
    /// Its box, which may reach past the picture.
    pub bounds: Rectangle,
    /// The radii of its corners, clockwise from the top left.
    pub radii: [f32; 4],
}

/// One of the targets glass sees, and where each point of the glass's
/// picture is on it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seen {
    /// Which of the groups around the glass draws it, outermost first; none
    /// for the frame.
    pub group: Option<usize>,
    /// Where each point of the glass's picture is on the target.
    pub matrix: Matrix,
    /// What the target is cut to on the one below it, when that is seen
    /// too: where each point of the glass's picture is there, the clip, and
    /// the radii of its corners.
    pub clip: Option<(Matrix, Rectangle, [f32; 4])>,
}

impl Picture {
    /// What this glass sees, from the bottom up, in the pictures `around` it,
    /// outermost first. A group with no picture of its own draws where it
    /// lands.
    pub fn sees(&self, around: &[Option<&Picture>]) -> Vec<Seen> {
        let first = around
            .iter()
            .rposition(|picture| picture.is_some_and(|picture| picture.root));
        let last = around.len();
        let start = first.map_or(0, |root| root + 1);

        // Target `n` is drawn by group `n - 1`, and target 0 is the frame.
        let mut matrices = vec![self.matrix];
        for at in (start..last).rev() {
            let inner = matrices[matrices.len() - 1];
            matrices.push(around[at].map_or(inner, |picture| picture.matrix * inner));
        }
        matrices.reverse();

        (start..=last)
            .zip(&matrices)
            .enumerate()
            .map(|(place, (target, matrix))| Seen {
                group: target.checked_sub(1),
                matrix: *matrix,
                clip: (place > 0)
                    .then(|| around[target - 1])
                    .flatten()
                    .map(|picture| {
                        let radii = picture.clip_radius.map_or([0.0; 4], <[f32; 4]>::from);
                        (matrices[place - 1], picture.clip, radii)
                    }),
            })
            .collect()
    }

    /// Everywhere the picture can draw below.
    pub fn area(&self) -> Rectangle {
        // A mask also clears what is around it.
        if self.blend == Blend::Mask {
            return self.clip;
        }

        let drawn = self
            .tile
            .map_or(Rectangle::with_size(self.size), |tile| tile.area);
        self.matrix
            .bounds(drawn)
            .map_or(Some(self.clip), |bounds| bounds.intersection(&self.clip))
            .unwrap_or(Rectangle::new(self.clip.position(), Size::ZERO))
    }

    /// How many pixels of the frame it takes.
    fn on_frame(&self) -> f32 {
        self.size.width * self.size.height / (self.enlarged * self.enlarged)
    }

    /// Whether the picture is put down as it is, so that its layers can be
    /// drawn straight through its matrix instead: nothing fades, filters,
    /// blends, masks or repeats it.
    pub fn plain(&self) -> bool {
        self.opacity >= 1.0
            && self.filters.is_empty()
            && self.blend == Blend::Normal
            && self.tile.is_none()
            && !self.full
            && !self.fine
            && self.glass.is_none()
    }

    /// Whether the picture is put down as it is but for its opacity, so that
    /// a renderer may fold the opacity into what it draws when that is one
    /// thing, as a browser does.
    pub fn fades_only(&self) -> bool {
        self.opacity < 1.0
            && self.filters.is_empty()
            && self.blend == Blend::Normal
            && self.tile.is_none()
            && !self.full
    }

    /// Whether every pixel of the picture lands on one pixel below, at the
    /// given scale factor. Returns where its corner lands.
    pub fn aligned(&self, scale_factor: f32) -> Option<(i32, i32)> {
        whole_pixels(self.matrix, scale_factor)
    }
}

/// How far `matrix` moves what it draws, in pixels, when it only moves it by whole ones.
pub fn whole_pixels(matrix: Matrix, scale_factor: f32) -> Option<(i32, i32)> {
    let transformation = matrix.as_transformation()?;
    if (transformation.scale_factor() - 1.0).abs() > 1.0e-5 {
        return None;
    }
    let at = transformation.translation() * scale_factor;
    let (x, y) = (at.x.round(), at.y.round());

    ((at.x - x).abs() < 1.0e-2 && (at.y - y).abs() < 1.0e-2).then_some((x as i32, y as i32))
}

/// Where the contents of a group are recorded.
#[derive(Debug, Clone, PartialEq)]
pub enum Placement {
    /// In place, moved and scaled.
    Direct(Transformation),
    /// In a picture of their own, with this as the whole transformation.
    Picture(Picture, Transformation),
    /// In place, moved, because the frame has no room left for their picture: still cut to
    /// the clip the picture would have been cut to.
    Held(Transformation),
}

/// Where a group starts.
#[derive(Debug, Clone, Copy)]
pub struct Place {
    /// The bounds of the frame.
    pub frame: Rectangle,
    /// The scale factor of the frame.
    pub scale_factor: f32,
    /// The transformation the group starts in.
    pub transformation: Transformation,
    /// The bounds of the layer it starts in.
    pub clip: Rectangle,
    /// How the corners of that layer are rounded.
    pub clip_radius: Option<border::Radius>,
    /// Whether it is in the picture of another group.
    pub in_picture: bool,
    /// How many times larger than on the frame that picture is drawn.
    pub enlarged: f32,
}

/// What the groups of one frame may still use, in pixels of the frame: what is in a
/// [`fine`](Group::fine) group takes no more than it would outside.
#[derive(Debug, Default)]
pub struct Budget {
    groups: usize,
    drawn: f32,
    open: f32,
    /// What the pictures of fine groups drew. It is apart, so that no other group goes without
    /// a picture for them.
    fine: f32,
}

impl Budget {
    /// Takes what a picture of the given area needs to be held and drawn, if
    /// there is enough left.
    fn take(&mut self, area: f32, drawn: f32, frame: f32) -> bool {
        let fits = self.groups < MAX_GROUPS
            && self.open + area <= frame * MAX_OPEN_FRAMES
            && self.drawn + drawn <= frame * MAX_DRAWN_FRAMES;

        if fits {
            self.groups += 1;
            self.open += area;
            self.drawn += drawn;
        }

        fits
    }

    /// Takes what the picture of a fine group needs, if there is enough left.
    fn take_fine(&mut self, area: f32, frame: f32) -> bool {
        let drawn = area.max(frame * LEAST_FINE_FRAME);
        let fits = self.fine + drawn <= frame * MAX_FINE_FRAMES;

        if fits {
            self.fine += drawn;
        }

        fits
    }

    /// Gives back what an open picture held.
    pub fn close(&mut self, picture: &Picture) {
        if !picture.fine {
            self.open = (self.open - picture.on_frame()).max(0.0);
        }
    }

    /// Gives back what a picture was to draw, as it is never drawn: its layers go straight
    /// through its matrix.
    pub fn refund(&mut self, picture: &Picture) {
        if !picture.fine {
            let drawn = picture.on_frame() * (1 + picture.filters.len()) as f32;
            self.drawn = (self.drawn - drawn).max(0.0);
        }
    }
}

/// Whether a group has to see what is below it.
pub fn blends(blend: Blend) -> bool {
    !matches!(blend, Blend::Normal | Blend::PlusLighter | Blend::Mask) && !blend.composes()
}

/// Where a group that is not drawn is recorded, off every frame.
fn nowhere() -> Transformation {
    Transformation::translate(-1.0e6, -1.0e6)
}

/// A transform that starts from the corner of the group on the pixel grid, as
/// a browser places a transformed box before transforming it.
fn on_whole_pixel(transform: Matrix, bounds: Rectangle, at: &Place) -> Matrix {
    // Only moving and scaling evenly keeps the box on the grid.
    if transform == Matrix::IDENTITY || transform.as_transformation().is_none() {
        return transform;
    }
    let shift = to_grid(bounds, at);
    Matrix::translate(shift.x, shift.y) * transform
}

/// How far a browser moves a transformed box to put its corner on the pixel
/// grid, in the lengths below it.
fn to_grid(bounds: Rectangle, at: &Place) -> Vector {
    let scale = at.transformation.scale_factor() * at.scale_factor;
    let corner = bounds.position() * at.transformation;
    let snap = |value: f32| {
        let pixels = value * at.scale_factor;
        // A browser measures in sixtieths of a pixel, so a corner half a
        // pixel off rounds up even when floats land just below the half.
        let half = if crate::core::css::ENABLED {
            0.501
        } else {
            0.5
        };
        ((pixels + half).floor() - pixels) / scale
    };
    Vector::new(snap(corner.x), snap(corner.y))
}

/// Decides where the contents of a group are recorded.
pub fn place(group: &Group, bounds: Rectangle, at: Place, budget: &mut Budget) -> Placement {
    let opacity = group.opacity.clamp(0.0, 1.0);
    let transform = if group.snap {
        on_whole_pixel(group.transform, bounds, &at)
    } else {
        group.transform
    };
    let moved = transform.as_transformation();

    if opacity >= 1.0
        && group.filters.is_empty()
        && group.blend == Blend::Normal
        && !group.isolated
        && !group.backdrop_root
        && group.tile.is_none()
        && let Some(transformation) = moved
    {
        return group
            .fine
            .then(|| fine(at.transformation * transformation, bounds, at, budget))
            .flatten()
            .unwrap_or(Placement::Direct(transformation));
    }

    // A mask would clear the whole window.
    if group.blend.erases() && !at.in_picture {
        return Placement::Direct(nowhere());
    }

    // A picture that fades, filters, blends or tiles is never drawn through
    // its matrix, so it is drawn as a browser draws such a picture.
    let composited = crate::core::css::ENABLED
        && (opacity < 1.0
            || !group.filters.is_empty()
            || group.blend != Blend::Normal
            || group.tile.is_some());

    // Moving and scaling evenly is drawn at full quality inside the picture.
    let (transformation, matrix) = match moved {
        Some(transformation) => (at.transformation * transformation, Matrix::IDENTITY),
        None => {
            let matrix = transform.within(at.transformation);
            // A browser puts the box's corner on the pixel grid first, then
            // transforms it.
            if crate::core::css::ENABLED && group.snap {
                let shift = to_grid(bounds, &at) * at.transformation;
                (
                    at.transformation,
                    Matrix::translate(shift.x, shift.y) * matrix,
                )
            } else {
                (at.transformation, matrix)
            }
        }
    };

    let filters = filter::steps(&group.filters, transformation.scale_factor());
    let reach = filter::reach(&filters).min(at.frame.width.max(at.frame.height));
    let drawn = bounds * transformation;
    let region = if group.tile.is_some() {
        whole(drawn, matrix, at)
    } else {
        region(drawn, reach, matrix, at)
    };
    // A browser draws a resampled picture in the box's own lengths, its
    // corner on a whole pixel of the picture, which can add a pixel each side.
    let from_box = crate::core::css::ENABLED && matrix != Matrix::IDENTITY && group.tile.is_none();
    let room = if from_box { 2.0 / at.scale_factor } else { 0.0 };
    let scale = raster_scale(matrix, region, composited)
        .min((at.frame.width - room) / region.width)
        .min((at.frame.height - room) / region.height);
    let region = if from_box {
        let pixels = scale * at.scale_factor;
        from_corner(
            region,
            on_device_grid(matrix, drawn.position(), pixels),
            pixels,
        )
    } else {
        region
    };
    let size = Size::new(region.width * scale, region.height * scale);

    let tile = group.tile.map(|tile| {
        let corner = Transformation::translate(-region.x, -region.y);
        let shrink = Transformation::scale(scale) * corner;
        let pixel = 1.0 / at.scale_factor;
        let whole = |value: f32| (value * at.scale_factor).round() * pixel;
        let apart = |step: f32, length: f32| (step * transformation.scale_factor()).max(length);
        let mut area = tile.area * transformation;
        if matrix == Matrix::IDENTITY {
            let (right, bottom) = (whole(area.x + area.width), whole(area.y + area.height));
            area.x = whole(area.x);
            area.y = whole(area.y);
            area.width = right - area.x;
            area.height = bottom - area.y;
        }
        Tile {
            area: area * shrink,
            step: Size::new(
                apart(tile.step.width, drawn.width) * scale,
                apart(tile.step.height, drawn.height) * scale,
            ),
        }
    });

    let stretched = group
        .tile
        .filter(|_| crate::core::css::ENABLED)
        .map(|tile| stretch_tiles(tile, drawn, matrix, transformation, scale, &at));

    // Every filter draws the picture again.
    let area = size.width * size.height / (at.enlarged * at.enlarged);
    if !budget.take(
        area,
        area * (1 + filters.len()) as f32,
        at.frame.area().max(1.0),
    ) {
        return if group.blend.erases() {
            Placement::Direct(nowhere())
        } else {
            Placement::Held(approximate(group, bounds))
        };
    }

    // A tile fills its picture from the corner, wherever the first one lands.
    let corner = if tile.is_some() {
        drawn.position()
    } else {
        region.position()
    };
    let to_picture = Transformation::scale(scale) * Transformation::translate(-corner.x, -corner.y);
    let from_picture =
        Matrix::translate(region.x, region.y) * Matrix::scale(1.0 / scale, 1.0 / scale);

    Placement::Picture(
        Picture {
            size: stretched.map_or(size, |(size, _, _)| size),
            matrix: stretched.map_or(matrix * from_picture, |(_, from_picture, _)| {
                matrix * from_picture
            }),
            clip: at.clip,
            clip_radius: at.clip_radius,
            filters: filter::steps(&group.filters, transformation.scale_factor() * scale),
            opacity,
            blend: if tile.is_some() {
                Blend::Normal
            } else {
                group.blend
            },
            tile: stretched.map_or(tile, |(_, _, tile)| Some(tile)),
            full: false,
            root: group.backdrop_root,
            glass: None,
            unscale: Transformation::translate(region.x, region.y)
                * Transformation::scale(1.0 / scale),
            // A resampled picture's matrix has it already.
            to_grid: if group.transform == Matrix::IDENTITY
                || (crate::core::css::ENABLED && moved.is_none())
            {
                Vector::ZERO
            } else {
                to_grid(bounds, &at) * transformation
            },
            fine: false,
            enlarged: at.enlarged,
        },
        to_picture * transformation,
    )
}

/// The picture of a [`fine`](Group::fine) group that `transformation` takes to
/// where it lands: larger by a whole number, so that each pixel below is the
/// mean of the pixels that land in it. Nothing where that is too large, or in
/// the picture of another.
///
/// All of its bounds count, also what is off the frame: it does not change
/// from one to the other as it scrolls out.
fn fine(
    transformation: Transformation,
    bounds: Rectangle,
    at: Place,
    budget: &mut Budget,
) -> Option<Placement> {
    let bounds = bounds * transformation;
    let whole = bounds.size() * FINE;
    let fits = whole.width <= at.frame.width
        && whole.height <= at.frame.height
        && whole.width * whole.height * at.scale_factor * at.scale_factor <= MAX_FINE;
    if !fits || at.enlarged > 1.0 {
        return None;
    }
    let region = region(bounds, 0.0, Matrix::IDENTITY, at);
    let size = region.size() * FINE;
    if !budget.take_fine(size.width * size.height, at.frame.area().max(1.0)) {
        return None;
    }

    let corner = Transformation::translate(-region.x, -region.y);
    let unscale = Transformation::translate(region.x, region.y) * Transformation::scale(1.0 / FINE);
    Some(Placement::Picture(
        Picture {
            size,
            matrix: unscale.into(),
            clip: at.clip,
            clip_radius: at.clip_radius,
            filters: Vec::new(),
            opacity: 1.0,
            blend: Blend::Normal,
            tile: None,
            full: false,
            root: false,
            glass: None,
            unscale,
            to_grid: Vector::ZERO,
            fine: true,
            enlarged: FINE,
        },
        Transformation::scale(FINE) * corner * transformation,
    ))
}

/// The picture of what is behind `bounds` through `filters`, for glass with
/// corners of `radii`. Like a browser's, it holds no more than the part of the
/// glass that shows: a filter finds the edge pixels repeated past that.
pub fn glass(
    bounds: Rectangle,
    radii: [f32; 4],
    filters: &[Filter],
    at: &Place,
    budget: &mut Budget,
) -> Option<Picture> {
    let scale = at.transformation.scale_factor();
    let filters = filter::steps(filters, scale);
    if filters.is_empty() {
        return None;
    }
    let bounds = crate::snap_to_pixels(bounds * at.transformation * at.scale_factor);
    let pixels = bounds
        .intersection(&(at.clip * at.scale_factor))?
        .intersection(&(at.frame * at.scale_factor))?;
    let first = |start: f32| (start + 1.0e-2).floor();
    let past = |end: f32| (end - 1.0e-2).ceil();
    let (left, top) = (first(pixels.x), first(pixels.y));
    let size = Size::new(
        past(pixels.x + pixels.width) - left,
        past(pixels.y + pixels.height) - top,
    );
    if size.width < 1.0 || size.height < 1.0 {
        return None;
    }
    let pixel = 1.0 / at.scale_factor;
    let shown = Rectangle::new(Point::new(left, top), size) * pixel;

    // It is read once, and drawn once more for every filter.
    let area = shown.area() / (at.enlarged * at.enlarged);
    if !budget.take(
        area,
        area * (1 + filters.len()) as f32,
        at.frame.area().max(1.0),
    ) {
        return None;
    }

    Some(Picture {
        size: shown.size(),
        matrix: Matrix::translate(shown.x, shown.y),
        clip: at.clip,
        clip_radius: at.clip_radius,
        filters,
        opacity: 1.0,
        blend: Blend::Normal,
        tile: None,
        full: false,
        root: false,
        glass: Some(Glass {
            bounds: bounds * pixel - Vector::new(shown.x, shown.y),
            radii: radii.map(|radius| radius * scale),
        }),
        unscale: Transformation::IDENTITY,
        to_grid: Vector::ZERO,
        fine: false,
        enlarged: at.enlarged,
    })
}

/// Repeats a tile as a browser repeats a background: it draws the tile once
/// into whole pixels and stretches that over every copy, the first copy
/// starting on a whole pixel and the last ending on the area's edge.
///
/// Returns the picture's size, the matrix from it to the group's lengths, and
/// the tiles in the picture's lengths.
fn stretch_tiles(
    tile: Tile,
    drawn: Rectangle,
    matrix: Matrix,
    transformation: Transformation,
    scale: f32,
    at: &Place,
) -> (Size, Matrix, Tile) {
    let pixels = at.scale_factor;
    let snap = matrix == Matrix::IDENTITY;
    let whole = |value: f32| {
        if snap {
            (value * pixels).round() / pixels
        } else {
            value
        }
    };
    // Along one axis: where the first copy starts, how long each shows, how
    // far apart they are, and where the copies show.
    let along = |start: f32, length: f32, step: f32, from: f32, size: f32| {
        let step = step.max(length);
        let first = start + ((from - start) / step + 1.0e-4).floor() * step;
        let (begin, end) = (whole(from), whole(from + size));
        if !snap {
            return (first, length, step, begin, end);
        }
        let snapped = (first * pixels + 0.501).floor() / pixels;
        let grown = (end - snapped) / (from + size - first).max(1.0e-4);
        (
            snapped,
            length * grown,
            length * grown + step - length,
            begin,
            end,
        )
    };
    let placed = tile.area * transformation;
    let step = tile.step * transformation.scale_factor();
    let (x, width, across, left, right) =
        along(drawn.x, drawn.width, step.width, placed.x, placed.width);
    let (y, height, down, top, bottom) =
        along(drawn.y, drawn.height, step.height, placed.y, placed.height);

    let texels = |length: f32| (length * scale * pixels).round().max(1.0) / pixels;
    let size = Size::new(texels(drawn.width), texels(drawn.height));
    let (stretch_x, stretch_y) = (width / size.width, height / size.height);

    (
        size,
        Matrix::translate(x, y) * Matrix::scale(stretch_x, stretch_y),
        Tile {
            area: Rectangle::new(
                Point::new((left - x) / stretch_x, (top - y) / stretch_y),
                Size::new((right - left) / stretch_x, (bottom - top) / stretch_y),
            ),
            step: Size::new(across / stretch_x, down / stretch_y),
        },
    )
}

/// All of a tile, as whole pixels that start on one if they can.
fn whole(drawn: Rectangle, matrix: Matrix, at: Place) -> Rectangle {
    let pixel = 1.0 / at.scale_factor;
    let round = |value: f32| (value * at.scale_factor).round() * pixel;
    let up = |value: f32| (value * at.scale_factor - 0.01).ceil() * pixel;
    let position = if matrix == Matrix::IDENTITY {
        Point::new(round(drawn.x), round(drawn.y))
    } else {
        drawn.position()
    };

    Rectangle::new(
        position,
        Size::new(up(drawn.width).max(pixel), up(drawn.height).max(pixel)),
    )
}

/// The part of `drawn` that can show through `matrix` with filters that reach
/// this far, on whole pixels.
fn region(drawn: Rectangle, reach: f32, matrix: Matrix, at: Place) -> Rectangle {
    let pixel = 1.0 / at.scale_factor;
    let moves = matrix.as_transformation().is_some();
    let visible = at.clip.intersection(&at.frame);

    // A picture that is resampled needs a clear edge to fade into.
    let edge = if moves { 0.0 } else { 2.0 * pixel };
    let drawn = drawn.expand(edge + reach);

    let region = visible.and_then(|visible| {
        match matrix.inverse() {
            // Everything lands on a line, which has no area to show.
            None => None,
            Some(inverse) => inverse.bounds(visible).map_or(Some(drawn), |seen| {
                seen.expand(edge + reach).intersection(&drawn)
            }),
        }
    });

    // What is off the frame is left out of a blur rather than shrinking it all.
    let region = region.map(|region| match visible {
        Some(visible) if moves => fit(region, visible, at.frame.size()),
        _ => region,
    });

    let region = region.unwrap_or(Rectangle::new(drawn.position(), Size::new(pixel, pixel)));
    let snap = |value: f32| value * at.scale_factor;
    let left = snap(region.x).floor();
    let top = snap(region.y).floor();
    let right = snap(region.x + region.width).ceil().max(left + 1.0);
    let bottom = snap(region.y + region.height).ceil().max(top + 1.0);

    Rectangle::new(
        Point::new(left * pixel, top * pixel),
        Size::new((right - left) * pixel, (bottom - top) * pixel),
    )
}

/// The part of `region` that fits `size`, around `visible`.
fn fit(region: Rectangle, visible: Rectangle, size: Size) -> Rectangle {
    let along = |start: f32, length: f32, seen: f32, seen_length: f32, most: f32| {
        if length <= most {
            return (start, length);
        }
        let start = (seen + (seen_length - most) / 2.0).clamp(start, start + length - most);
        (start, most)
    };
    let (x, width) = along(region.x, region.width, visible.x, visible.width, size.width);
    let (y, height) = along(
        region.y,
        region.height,
        visible.y,
        visible.height,
        size.height,
    );

    Rectangle::new(Point::new(x, y), Size::new(width, height))
}

/// `region` grown to whole pixels counted from `corner`, `pixels` to a length.
/// Where to start the pixels of a picture from `corner`, so that a quarter
/// turn puts each of them on one pixel below, as a browser draws what is
/// turned a quarter straight onto the screen. Other maps start at `corner`.
fn on_device_grid(matrix: Matrix, corner: Point, pixels: f32) -> Point {
    let m = matrix.to_columns();
    let zero = |value: f32| value.abs() < 1.0e-5;
    let one = |value: f32| (value.abs() - 1.0).abs() < 1.0e-5;
    let quarter = (one(m[0]) && one(m[5]) && zero(m[1]) && zero(m[4]))
        || (zero(m[0]) && zero(m[5]) && one(m[1]) && one(m[4]));
    if !quarter || !zero(m[3]) || !zero(m[7]) || !one(m[15]) {
        return corner;
    }
    let (Some(at), Some(back)) = (matrix.project(corner), matrix.inverse()) else {
        return corner;
    };
    let whole = Point::new(
        (at.x * pixels).round() / pixels,
        (at.y * pixels).round() / pixels,
    );
    back.project(whole).unwrap_or(corner)
}

fn from_corner(region: Rectangle, corner: Point, pixels: f32) -> Rectangle {
    let left = ((region.x - corner.x) * pixels + 1.0e-3).floor();
    let top = ((region.y - corner.y) * pixels + 1.0e-3).floor();
    let right = ((region.x + region.width - corner.x) * pixels - 1.0e-3).ceil();
    let bottom = ((region.y + region.height - corner.y) * pixels - 1.0e-3).ceil();
    Rectangle::new(
        Point::new(corner.x + left / pixels, corner.y + top / pixels),
        Size::new(
            (right - left).max(1.0) / pixels,
            (bottom - top).max(1.0) / pixels,
        ),
    )
}

/// How far to enlarge the contents of a picture so that `matrix` does not
/// stretch its pixels. It moves in steps, so that a group that grows slowly
/// does not draw its text at a new size on every frame.
fn raster_scale(matrix: Matrix, region: Rectangle, composited: bool) -> f32 {
    // A browser draws a composited picture at the larger of the stretches it
    // measures, and at its own size under perspective.
    if composited {
        let scale = matrix
            .scale_factors()
            .map_or(1.0, |(major, minor)| major.max(minor));
        return if scale.is_finite() {
            scale.clamp(1.0 / 16.0, MAX_SCALE)
        } else {
            1.0
        };
    }
    let scale = matrix.scale_at(region.center());
    if !scale.is_finite() || (scale - 1.0).abs() < 1.0e-3 {
        return 1.0;
    }
    // A browser draws a still transform at its own scale.
    if crate::core::css::ENABLED {
        return scale.clamp(1.0 / 16.0, MAX_SCALE);
    }

    let steps = (scale.max(1.0e-3).log2() * 2.0 - 1.0e-3).ceil();
    (steps / 2.0).exp2().clamp(1.0 / 16.0, MAX_SCALE)
}

/// The closest to a group's transform that needs no picture: its center lands
/// in the right place.
/// Where a group is drawn when it cannot have a picture: in place, without what a picture
/// does, and nowhere when it erases what is below or is too faded to see.
pub fn without_picture(group: &Group, bounds: Rectangle) -> Placement {
    if group.blend.erases() || group.opacity < 0.5 / 255.0 {
        Placement::Direct(nowhere())
    } else {
        Placement::Held(approximate(group, bounds))
    }
}

fn approximate(group: &Group, bounds: Rectangle) -> Transformation {
    let center = bounds.center();

    group
        .transform
        .project(center)
        .map_or(Transformation::IDENTITY, |to| {
            Transformation::translate(to.x - center.x, to.y - center.y)
        })
}

/// A flat map with perspective, from points on one canvas to another, in
/// pixels: a point lands at the first two parts of `h * [x, y, 1]` divided by
/// the third. Rows first.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Homography(pub [f32; 9]);

impl Homography {
    /// Where a [`Matrix`] in lengths takes the points of the plane it draws,
    /// in pixels of the given scale factor.
    pub fn new(matrix: Matrix, scale_factor: f32) -> Self {
        let c = matrix.to_columns();
        let (k, i) = (scale_factor, 1.0 / scale_factor);
        Self([
            c[0],
            c[4],
            c[12] * k,
            c[1],
            c[5],
            c[13] * k,
            c[3] * i,
            c[7] * i,
            c[15],
        ])
    }

    /// The map back.
    pub fn inverse(&self) -> Option<Self> {
        let [a, b, c, d, e, f, g, h, i] = self.0;
        let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
        if det.abs() < 1.0e-12 || !det.is_finite() {
            return None;
        }
        let inv = 1.0 / det;
        Some(Self(
            [
                e * i - f * h,
                c * h - b * i,
                b * f - c * e,
                f * g - d * i,
                a * i - c * g,
                c * d - a * f,
                d * h - e * g,
                b * g - a * h,
                a * e - b * d,
            ]
            .map(|value| value * inv),
        ))
    }

    /// The map that applies `first`, then this one.
    pub fn after(&self, first: &Self) -> Self {
        let (a, b) = (&self.0, &first.0);
        Self(std::array::from_fn(|index| {
            let (row, column) = (index / 3, index % 3);
            (0..3).map(|k| a[row * 3 + k] * b[k * 3 + column]).sum()
        }))
    }

    /// Where a point lands, unless it lands behind the eye.
    pub fn map(&self, [x, y]: [f32; 2]) -> Option<[f32; 2]> {
        let m = &self.0;
        let w = m[6] * x + m[7] * y + m[8];
        (w > 1.0e-4).then(|| {
            [
                (m[0] * x + m[1] * y + m[2]) / w,
                (m[3] * x + m[4] * y + m[5]) / w,
            ]
        })
    }

    /// Where the samples of the pixel centred at `(x, y)` lie, so that where
    /// this map shrinks what it takes from, about one sample is taken per
    /// pixel of that; at most 8 across and down. A browser draws such a box
    /// on the target, so its edges inside are smoothed over the target's
    /// pixels rather than over the picture's.
    pub fn samples(&self, x: f32, y: f32) -> impl Iterator<Item = [f32; 2]> + use<> {
        let count = |dx: f32, dy: f32| {
            let (Some([x0, y0]), Some([x1, y1])) = (
                self.map([x - dx / 2.0, y - dy / 2.0]),
                self.map([x + dx / 2.0, y + dy / 2.0]),
            ) else {
                return 1;
            };
            let length = (x1 - x0).hypot(y1 - y0);
            if length.is_finite() {
                ((length + 0.5).floor() as usize).clamp(1, 8)
            } else {
                1
            }
        };
        let (across, down) = (count(1.0, 0.0), count(0.0, 1.0));
        let at = |index: usize, count: usize| (index as f32 + 0.5) / count as f32 - 0.5;
        (0..down).flat_map(move |j| (0..across).map(move |i| [x + at(i, across), y + at(j, down)]))
    }

    /// Whether lines that are apart stay parallel.
    pub fn is_flat(&self) -> bool {
        self.0[6].abs() < 1.0e-6 && self.0[7].abs() < 1.0e-6 && (self.0[8] - 1.0).abs() < 1.0e-6
    }

    /// How a row lands on the target's pixels when rows stay level, as
    /// those of a box skewed along x or turned about the x axis do.
    pub fn rows(&self) -> Option<Line> {
        let m = &self.0;
        // y' = (m3 x + m4 y + m5) / (m6 x + m7 y + m8)
        let line = Line([m[4], m[5], m[7], m[8]]);
        let [a, b, c, d] = line.0;
        (m[3] == 0.0 && m[6] == 0.0 && a * d - b * c > 0.0).then_some(line)
    }

    /// The four lines a rectangle lands between, each `[a, b, c]` with
    /// `a x + b y + c` how far a point is outside it, unless part of it lands
    /// behind the eye or on a line.
    pub fn sides(&self, rectangle: Rectangle) -> Option<[[f32; 3]; 4]> {
        let (x0, y0) = (rectangle.x, rectangle.y);
        let (x1, y1) = (x0 + rectangle.width, y0 + rectangle.height);
        let corners = [
            self.map([x0, y0])?,
            self.map([x1, y0])?,
            self.map([x1, y1])?,
            self.map([x0, y1])?,
        ];
        let turn: f32 = (0..4)
            .map(|i| {
                let ([px, py], [qx, qy]) = (corners[i], corners[(i + 1) % 4]);
                px * qy - qx * py
            })
            .sum();
        if turn.abs() < 1.0e-6 {
            return None;
        }
        Some(std::array::from_fn(|i| {
            let ([px, py], [qx, qy]) = (corners[i], corners[(i + 1) % 4]);
            let length = (qx - px).hypot(qy - py).max(1.0e-6) * turn.signum();
            let (a, b) = ((qy - py) / length, (px - qx) / length);
            [a, b, -(a * px + b * py)]
        }))
    }

    /// The box around where a rectangle lands, unless part of it lands
    /// behind the eye.
    pub fn bounds(&self, rectangle: Rectangle) -> Option<Rectangle> {
        let (x0, y0) = (rectangle.x, rectangle.y);
        let (x1, y1) = (x0 + rectangle.width, y0 + rectangle.height);
        let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
            .map(|corner| self.map(corner))
            .into_iter()
            .collect::<Option<Vec<_>>>()?;
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for [x, y] in corners {
            lo = [lo[0].min(x), lo[1].min(y)];
            hi = [hi[0].max(x), hi[1].max(y)];
        }
        Some(Rectangle::new(
            Point::new(lo[0], lo[1]),
            Size::new(hi[0] - lo[0], hi[1] - lo[1]),
        ))
    }
}

/// `at` kept between the centres of the first and last pixels of a picture
/// whose pixels start at `origin` that a span from `start` of `length` fully
/// covers, so that its colour never takes in the span's smoothed edge.
pub fn inside(at: f32, start: f32, length: f32, origin: f32) -> f32 {
    const TIE: f32 = 1.0e-3;
    let first = origin + (start - origin - TIE).ceil() + 0.5;
    let last = origin + (start + length - origin + TIE).floor() - 0.5;
    at.min(last).max(first)
}

/// How positions on one axis land on the target's pixels:
/// `(a v + b) / (c v + d)` for `[a, b, c, d]`, rising with `v`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line(pub [f32; 4]);

impl Line {
    /// Where `value` lands.
    pub fn to(&self, value: f32) -> f32 {
        let [a, b, c, d] = self.0;
        (a * value + b) / (c * value + d)
    }

    /// What lands at `pixel`.
    pub fn back(&self, pixel: f32) -> f32 {
        let [a, b, c, d] = self.0;
        (d * pixel - b) / (a - c * pixel)
    }

    /// The line from lengths `scale` and `shift` take to its start.
    pub fn after(&self, scale: f32, shift: f32) -> Self {
        let [a, b, c, d] = self.0;
        Self([a * scale, a * shift + b, c * scale, c * shift + d])
    }
}

/// The edges `lo` and `hi` of a box along an axis whose lines stay level,
/// and the inner edges of the border `widths` from them, on whole pixels of
/// the target, as Firefox fills the rows of a skewed or tilted box: a part
/// starts on the pixel it starts in and ends on the nearest pixel edge.
/// The edges and widths come back in the box's lengths.
pub fn level_edges(lo: f32, hi: f32, widths: [f32; 2], line: Line) -> (f32, f32, [f32; 2]) {
    const TIE: f32 = 1.0e-3;
    let start = |value: f32| line.back((line.to(value) + TIE).floor());
    let end = |value: f32| line.back((line.to(value) + 0.5 + TIE).floor());
    let (first, last) = (start(lo), end(hi));
    let before = if widths[0] > 0.0 {
        (end(lo + widths[0]) - first).max(0.0)
    } else {
        0.0
    };
    let after = if widths[1] > 0.0 {
        (last - start(hi - widths[1])).max(0.0)
    } else {
        0.0
    };
    (first, last, [before, after])
}

/// A quad with its rows on whole pixels of the target where `rows` keeps
/// them level, as [`level_edges`] puts them; `transformation` takes the
/// quad's lengths to the pixels `rows` starts from.
pub fn levelled_quad(mut quad: Quad, rows: Option<Line>, transformation: Transformation) -> Quad {
    let Some(rows) = rows else {
        return quad;
    };
    let [top, right, bottom, left] = quad.border.widths();
    let (y0, y1, [top, bottom]) = level_edges(
        quad.bounds.y,
        quad.bounds.y + quad.bounds.height,
        [top, bottom],
        rows.after(
            transformation.scale_factor(),
            transformation.translation().y,
        ),
    );
    quad.bounds.y = y0;
    quad.bounds.height = y1 - y0;
    quad.border.sides = Some([top, right, bottom, left]);
    quad
}

/// A quad in the lengths `layout` takes it to.
pub fn laid(mut quad: Quad, layout: Transformation) -> Quad {
    let scale = layout.scale_factor();
    quad.bounds = quad.bounds * layout;
    quad.border.width *= scale;
    quad.border.sides = quad
        .border
        .sides
        .map(|sides| sides.map(|side| side * scale));
    quad.border.radius = quad.border.radius * scale;
    quad.shadow.offset *= scale;
    quad.shadow.blur_radius *= scale;
    quad
}

/// How far a flat matrix stretches each axis, as WebRender measures it to
/// lay a border out: the length the first axis lands at, and the area it
/// keeps over that. `x` and `y` are where the two axes land.
pub fn axis_scales(x: [f32; 2], y: [f32; 2]) -> (f32, f32) {
    let major = x[0].hypot(x[1]);
    let area = (x[0] * y[1] - x[1] * y[0]).abs();
    if major > 0.0 {
        (major, area / major)
    } else {
        (0.0, 0.0)
    }
}

/// A corner's radius on one axis, as a browser draws a corner larger than
/// the side it meets: on whole pixels, at `scale` pixels per length.
pub fn whole_radius(radius: f32, width: f32, scale: f32) -> f32 {
    if radius > width && scale > 0.0 {
        (radius * scale + 1.0e-4).floor().max(width * scale) / scale
    } else {
        radius
    }
}

/// A border whose widths, laid out on whole pixels and then stretched by
/// `sx` and `sy`, land on whole pixels again, in the quad's own lengths.
pub fn landed_border(
    mut border: border::Border,
    layout: Transformation,
    scale_factor: f32,
    sx: f32,
    sy: f32,
) -> border::Border {
    let k = scale_factor * layout.scale_factor();
    let (sx, sy) = (sx.abs(), sy.abs());
    let mut index = 0;
    border.sides = Some(border.widths().map(|width| {
        let stretch = if index % 2 == 0 { sy } else { sx };
        index += 1;
        if width <= 0.0 {
            return 0.0;
        }
        let laid = (width * k + 1.0e-3).floor().max(1.0);
        (laid * stretch).round().max(1.0) / stretch / k
    }));
    border
}

/// A quad's border scaled evenly by `scale` inside a group, its widths laid out
/// on whole pixels and then landed on whole pixels again, as a browser draws
/// a scaled box. It keeps one width for every side when it had one.
pub fn scaled_border(border: border::Border, scale: f32, scale_factor: f32) -> border::Border {
    if !crate::core::css::ENABLED || (scale - 1.0).abs() < 1.0e-6 || scale <= 0.0 {
        return border;
    }
    let mut landed = landed_border(border, Transformation::IDENTITY, scale_factor, scale, scale);
    if border.sides.is_none() {
        landed.width = landed.widths()[0];
        landed.sides = None;
    }
    landed
}

/// A panel moved and stretched by `[sx, sy, tx, ty]`, on whole pixels as a browser puts it.
/// Its sides are on whole pixels of the frame, where it is drawn `enlarged` times larger.
pub fn upright_panel(
    mut panel: Panel,
    [sx, sy, tx, ty]: [f32; 4],
    scale_factor: f32,
    enlarged: f32,
) -> Panel {
    let k = scale_factor;
    let b = panel.bounds;
    let (x, y) = (b.x * k * sx + tx, b.y * k * sy + ty);
    panel.bounds = Rectangle {
        x: x / k,
        y: y / k,
        width: b.width * sx,
        height: b.height * sy,
    };
    panel.radii = panel
        .radii
        .map(|radius| Size::new(radius.width * sx, radius.height * sy));
    for (index, side) in panel.sides.iter_mut().enumerate() {
        let stretch = if index % 2 == 0 { sy } else { sx };
        if side.width > 0.0 {
            // Laid out on whole pixels, then stretched onto whole pixels.
            let laid = (side.width * k / enlarged + 1.0e-3).floor().max(1.0);
            side.width = ((laid * stretch).round().max(1.0) * enlarged + 1.0e-3) / k;
        }
    }
    panel
}

/// A panel drawn `enlarged` times larger than it lands on the frame, its sides laid out on
/// whole pixels of the frame.
pub fn enlarged_panel(mut panel: Panel, scale_factor: f32, enlarged: f32) -> Panel {
    if enlarged > 1.0 {
        let k = scale_factor / enlarged;
        for side in panel.sides.iter_mut().filter(|side| side.width > 0.0) {
            side.width = ((side.width * k + 1.0e-3).floor().max(1.0) + 1.0e-3) / k;
        }
    }
    panel
}

/// A quad moved and stretched by `[sx, sy, tx, ty]` onto whole pixels, back in its own
/// lengths. Edges land by the rule snapped quads and images land by, so that a quad and an
/// image of the same bounds share their edges here too.
pub fn upright_quad(mut quad: Quad, [sx, sy, tx, ty]: [f32; 4], scale_factor: f32) -> Quad {
    let k = scale_factor;
    let b = quad.bounds * k;
    let land = |value: f32, scale: f32, shift: f32| {
        ((value * scale + shift + 0.001).round() - shift) / scale / k
    };
    let (x0, y0) = (land(b.x, sx, tx), land(b.y, sy, ty));
    let (x1, y1) = (land(b.x + b.width, sx, tx), land(b.y + b.height, sy, ty));
    quad.bounds = Rectangle {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    };
    quad.snap = false;
    quad
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Degrees;

    fn at() -> Place {
        let frame = Rectangle::with_size(Size::new(400.0, 300.0));
        Place {
            frame,
            scale_factor: 2.0,
            transformation: Transformation::IDENTITY,
            clip: frame,
            clip_radius: None,
            in_picture: false,
            enlarged: 1.0,
        }
    }

    fn turned() -> Group {
        Matrix::rotate(Degrees(30.0))
            .around(Point::new(100.0, 100.0))
            .into()
    }

    const BOUNDS: Rectangle = Rectangle {
        x: 50.0,
        y: 60.0,
        width: 100.0,
        height: 80.0,
    };

    #[test]
    fn a_pixel_takes_one_sample_per_pixel_it_lands_on() {
        // Back from the target, x shrinks 2.3 times and y 1.2 times.
        let back = Homography([2.3, 0.0, 0.0, 0.0, 1.2, 0.0, 0.0, 0.0, 1.0]);
        let samples: Vec<_> = back.samples(10.5, 20.5).collect();
        assert_eq!(samples, [[10.25, 20.5], [10.75, 20.5]]);
        // A turn alone keeps one sample at the centre.
        let turn = Homography::new(Matrix::rotate(Degrees(30.0)), 1.0);
        assert_eq!(turn.samples(3.5, 4.5).collect::<Vec<_>>(), [[3.5, 4.5]]);
    }

    #[test]
    fn level_edges_fill_rows_as_firefox_does() {
        // A box 67.5 pixels tall with 4 pixel borders, landing at row 116.
        let moved = Line([1.0, 116.0, 0.0, 1.0]);
        let (lo, hi, widths) = level_edges(0.0, 67.5, [4.0, 4.0], moved);
        assert_eq!((lo, hi, widths), (0.0, 68.0, [4.0, 5.0]));
        // A part starts on the pixel it starts in.
        let (lo, hi, _) = level_edges(15.8, 28.2, [0.0; 2], moved);
        assert_eq!((lo, hi), (15.0, 28.0));
    }

    #[test]
    fn a_skew_stretches_its_second_axis_by_the_area_it_keeps() {
        // skew(20deg, -10deg): x lands at (1, tan -10), y at (tan 20, 1).
        let (tx, ty) = (20.0f32.to_radians().tan(), (-10.0f32).to_radians().tan());
        let (across, down) = axis_scales([1.0, ty], [tx, 1.0]);
        assert!((across - 1.0154).abs() < 1.0e-4, "{across}");
        assert!((down - (1.0 - tx * ty) / across).abs() < 1.0e-6, "{down}");
        // A 10 pixel corner at 2x: 21 whole pixels down by the column, 20 by the area.
        assert_eq!((10.0 * 2.0 * down).floor(), 20.0);
        // A turn stretches neither.
        let (sin, cos) = 0.5f32.sin_cos();
        let (across, down) = axis_scales([cos, sin], [-sin, cos]);
        assert!((across - 1.0).abs() < 1.0e-6 && (down - 1.0).abs() < 1.0e-6);
    }

    #[test]
    fn skewing_along_y_moves_rows() {
        let turned = Homography::new(Matrix::skew(Degrees(0.0), Degrees(12.0)), 1.5);
        assert!(turned.rows().is_none());
    }

    #[test]
    fn skewing_along_x_keeps_rows_level() {
        let skewed = Homography::new(Matrix::skew(Degrees(12.0), Degrees(0.0)), 1.5);
        let rows = skewed.rows();
        assert!(
            rows.is_some_and(|line| (line.to(1.0) - line.to(0.0) - 1.0).abs() < 1.0e-6),
            "{rows:?}"
        );
    }

    #[test]
    fn tilting_back_keeps_rows_level() {
        let tilted = Homography::new(
            Matrix::perspective(150.0) * Matrix::rotate_3d(1.0, 0.0, 0.0, Degrees(40.0)),
            1.0,
        );
        assert!(tilted.rows().is_some());
        let turned = Homography::new(
            Matrix::perspective(150.0) * Matrix::rotate_3d(0.0, 1.0, 0.0, Degrees(40.0)),
            1.0,
        );
        assert!(turned.rows().is_none());
    }

    #[test]
    fn moving_needs_no_picture() {
        let group = Group::from(Matrix::translate(3.0, 4.0) * Matrix::scale(2.0, 2.0));
        let placement = place(&group, BOUNDS, at(), &mut Budget::default());
        assert!(matches!(placement, Placement::Direct(_)), "{placement:?}");
    }

    #[test]
    fn a_picture_is_as_large_as_what_is_drawn() {
        let Placement::Picture(picture, transformation) =
            place(&turned(), BOUNDS, at(), &mut Budget::default())
        else {
            panic!("a picture");
        };
        assert_eq!(picture.size, Size::new(102.0, 82.0));
        let corner = Point::new(50.0, 60.0);
        let there = picture.matrix.project(corner * transformation).unwrap();
        let expected = turned().transform.project(corner).unwrap();
        assert!(there.distance(expected) < 1.0e-3, "{there:?} {expected:?}");
    }

    #[test]
    fn a_picture_holds_only_what_can_show() {
        let wide = Rectangle::new(Point::new(-5000.0, 0.0), Size::new(10000.0, 100.0));
        for group in [
            turned(),
            Group {
                opacity: 0.5,
                ..Group::default()
            },
        ] {
            let Placement::Picture(picture, _) = place(&group, wide, at(), &mut Budget::default())
            else {
                panic!("a picture");
            };
            assert!(
                picture.size.width <= 400.0 && picture.size.height <= 300.0,
                "{:?}",
                picture.size
            );
        }
    }

    #[test]
    fn a_tile_is_drawn_once_and_whole() {
        let area = Rectangle::new(Point::new(-1000.0, 0.0), Size::new(5000.0, 100.0));
        let group = Group {
            tile: Some(Tile {
                area,
                step: Size::new(10.0, 30.0),
            }),
            ..Group::default()
        };
        let bounds = Rectangle::new(Point::new(-400.0, 0.0), Size::new(20.0, 20.0));
        let Placement::Picture(picture, _) = place(&group, bounds, at(), &mut Budget::default())
        else {
            panic!("a picture");
        };
        assert_eq!(picture.size, Size::new(20.0, 20.0));
        let tile = picture.tile.expect("a tile");
        assert_eq!(tile.step, Size::new(20.0, 30.0));
        assert_eq!(
            picture.matrix.bounds(tile.area).map(|area| area.x),
            Some(-1000.0)
        );
        assert_eq!(
            picture.area(),
            Rectangle::new(Point::ORIGIN, Size::new(400.0, 100.0))
        );
    }

    #[test]
    fn a_faded_group_lands_on_whole_pixels() {
        let group = Group {
            transform: Matrix::translate(0.3, 0.2),
            opacity: 0.5,
            ..Group::default()
        };
        let Placement::Picture(picture, _) = place(&group, BOUNDS, at(), &mut Budget::default())
        else {
            panic!("a picture");
        };
        assert_eq!(picture.aligned(2.0), Some((100, 120)));
    }

    #[test]
    fn nested_pictures_run_out() {
        let whole = at().frame;
        let group = Group {
            opacity: 0.5,
            ..Group::default()
        };
        let mut budget = Budget::default();
        let mut pictures = Vec::new();
        while let Placement::Picture(picture, _) = place(&group, whole, at(), &mut budget) {
            pictures.push(picture);
        }
        assert_eq!(pictures.len(), MAX_OPEN_FRAMES as usize);

        // A closed picture leaves room for the next, until the frame's end.
        budget.close(&pictures[0]);
        assert!(matches!(
            place(&group, whole, at(), &mut budget),
            Placement::Picture(..)
        ));
    }

    #[test]
    fn a_fine_group_is_drawn_at_twice_its_size_where_it_fits() {
        let fine = |bounds, at: Place, budget: &mut Budget| {
            let group = Group {
                fine: true,
                ..Group::default()
            };
            place(&group, bounds, at, budget)
        };
        let small = Rectangle::new(Point::new(100.25, 50.0), Size::new(60.0, 40.0));

        let mut budget = Budget::default();
        let Placement::Picture(picture, transformation) = fine(small, at(), &mut budget) else {
            panic!("no picture");
        };
        // Whole pixels around it, at a scale factor of two.
        assert_eq!(picture.size, Size::new(121.0, 80.0));
        assert!(!picture.plain() && !picture.fades_only());
        let corner = small.position();
        let lands = picture.matrix.project(corner * transformation).unwrap();
        assert!((lands.x - corner.x).abs() < 1.0e-3 && (lands.y - corner.y).abs() < 1.0e-3);
        budget.close(&picture);
        assert_eq!(budget.open, 0.0);

        // Also where only a part of it shows, and never in another.
        let away = small - Vector::new(130.0, 0.0);
        assert!(matches!(
            fine(away, at(), &mut budget),
            Placement::Picture(..)
        ));
        let inside = Place {
            enlarged: FINE,
            ..at()
        };
        let in_place = Placement::Direct(Transformation::IDENTITY);
        assert_eq!(fine(small, inside, &mut budget), in_place);

        // Twice as large as this does not fit the frame, wherever it is.
        let wide = Rectangle::new(Point::ORIGIN, Size::new(201.0, 10.0));
        assert_eq!(fine(wide, at(), &mut budget), in_place);
        let away = wide - Vector::new(150.0, 0.0);
        assert_eq!(fine(away, at(), &mut budget), in_place);

        // Nor does it have too many pixels, however large the frame.
        let frame = Rectangle::with_size(Size::new(8000.0, 8000.0));
        let large = Place {
            frame,
            clip: frame,
            scale_factor: 1.0,
            ..at()
        };
        let most = Rectangle::with_size(Size::new(1024.0, 1024.0));
        let more = Rectangle::with_size(Size::new(1024.0, 1025.0));
        let picture = |placement| matches!(placement, Placement::Picture(..));
        assert!(picture(fine(most, large, &mut budget)));
        assert_eq!(fine(more, large, &mut budget), in_place);

        // A frame that has drawn enough draws it as it is.
        budget.fine = f32::MAX;
        assert_eq!(fine(small, at(), &mut budget), in_place);
    }

    /// What is in a fine group finds the room it finds outside of one.
    #[test]
    fn a_fine_group_takes_no_room_from_what_is_in_it() {
        let frame = Rectangle::with_size(Size::new(400.0, 400.0));
        let at = Place {
            frame,
            clip: frame,
            scale_factor: 1.0,
            ..at()
        };
        let face = Rectangle::new(Point::new(5.0, 5.0), Size::new(190.0, 190.0));
        let turned: Group = Matrix::rotate_3d(0.0, 1.0, 0.0, Degrees(40.0))
            .around(face.center())
            .into();
        let isolated = Group {
            isolated: true,
            ..Group::default()
        };
        let mask = Group {
            blend: Blend::Mask,
            ..Group::default()
        };

        // A coin of forty discs, then eight rings that cross, whose halves are cut out.
        let coin = vec![vec![&turned]; 40];
        let rings = vec![vec![&isolated, &mask, &turned, &turned]; 16];
        for (name, pieces) in [("the coin", coin), ("the rings", rings)] {
            let [plain, fine] = [false, true].map(|fine| {
                let group = Group {
                    fine,
                    ..Group::default()
                };
                let around = Rectangle::with_size(Size::new(200.0, 200.0));
                let mut budget = Budget::default();
                let mut at = at;
                match place(&group, around, at, &mut budget) {
                    Placement::Picture(picture, transformation) => {
                        at.transformation = transformation;
                        at.clip = Rectangle::with_size(picture.size);
                        at.enlarged = picture.enlarged;
                    }
                    _ => assert!(!fine, "no picture"),
                }
                for piece in &pieces {
                    let mut around = Vec::new();
                    let mut at = at;
                    for group in piece {
                        let Placement::Picture(picture, transformation) =
                            place(group, face, at, &mut budget)
                        else {
                            panic!("{name} ran out, fine: {fine}");
                        };
                        at.transformation = transformation;
                        at.clip = Rectangle::with_size(picture.size);
                        at.in_picture = true;
                        around.push(picture);
                    }
                    around.iter().rev().for_each(|it| budget.close(it));
                }
                assert!(budget.open < 1.0, "{name}: {} held", budget.open);
                budget.drawn
            });
            assert!(fine < plain * 1.05, "{name}: {fine} against {plain}");
        }
    }

    #[test]
    fn what_goes_straight_through_its_matrix_costs_nothing() {
        let mut budget = Budget::default();
        for _ in 0..MAX_GROUPS {
            let Placement::Picture(picture, _) = place(&turned(), at().frame, at(), &mut budget)
            else {
                panic!("a picture");
            };
            budget.close(&picture);
            budget.refund(&picture);
        }
        assert_eq!((budget.drawn, budget.open), (0.0, 0.0));
    }
}
