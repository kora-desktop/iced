//! What changed on the frame since the last one, so that only it is drawn again.
use crate::cached_draw::Cached;
use crate::core::{Point, Rectangle, Size, Transformation, border};
use crate::graphics::mesh;
use crate::graphics::opacity::Region;
use crate::layer::Layer;
use crate::{image, quad, text, triangle};

use std::sync::Arc;

/// How far past what a group draws its composited edge can reach, in physical pixels.
const GROUP_EDGE: f32 = 2.0;

/// A layer as the last frame drew it, kept to compare the next frame's with.
#[derive(Debug)]
pub struct Shot {
    bounds: Rectangle,
    rounded: Option<(Rectangle, border::Radius)>,
    quads: quad::Batch,
    overlay_quads: quad::Batch,
    text: Vec<TextShot>,
    images: Vec<ImageShot>,
    meshes: Vec<MeshShot>,
    cached: Option<Cached>,
    /// Around everything it draws, inside its bounds.
    pub reach: Option<Rectangle>,
}

/// An image and what it was drawn with. The same one can look different, once its upload lands
/// or it is uploaded at another size.
#[derive(Debug)]
struct ImageShot {
    image: image::Image,
    area: Rectangle,
    /// What the cache held for it; `None` while its pixels are still to come.
    drawn: Option<usize>,
}

impl ImageShot {
    fn same(&self, other: &Self) -> bool {
        self.drawn.is_some() && self.drawn == other.drawn && self.image == other.image
    }
}

/// A text item and, for each of its texts, where its glyphs are drawn.
#[derive(Debug)]
struct TextShot {
    item: text::Item,
    areas: Vec<Option<Rectangle>>,
}

/// The most vertices of meshes recorded anew each frame that are kept to compare; past it,
/// copying them costs more than drawing them again saves.
const MAX_VERTICES: usize = 1 << 14;

/// Meshes as the last frame drew them.
#[derive(Debug)]
enum MeshShot {
    /// Meshes recorded anew each frame, as a canvas without a cache does.
    Fresh {
        transformation: Transformation,
        /// `None` when there are too many to compare.
        meshes: Option<Arc<[mesh::Mesh]>>,
        area: Option<Rectangle>,
    },
    Cached {
        id: mesh::Id,
        version: usize,
        transformation: Transformation,
        area: Option<Rectangle>,
    },
}

impl MeshShot {
    /// What `item` draws, sharing the meshes of `previous` where they are the same.
    fn of(item: &triangle::Item, previous: Option<&Self>) -> Self {
        match item {
            triangle::Item::Group {
                transformation,
                meshes,
            } => Self::Fresh {
                transformation: *transformation,
                meshes: match previous {
                    Some(Self::Fresh {
                        meshes: Some(before),
                        ..
                    }) if before[..] == meshes[..] => Some(before.clone()),
                    _ => {
                        let count = mesh::attribute_count_of(meshes);
                        let vertices = count.solid_vertices + count.gradient_vertices;
                        (vertices <= MAX_VERTICES).then(|| meshes.as_slice().into())
                    }
                },
                area: mesh_area(item),
            },
            triangle::Item::Cached {
                transformation,
                cache,
            } => Self::Cached {
                id: cache.id(),
                version: cache.version(),
                transformation: *transformation,
                area: mesh_area(item),
            },
        }
    }

    fn area(&self) -> Option<Rectangle> {
        match self {
            Self::Fresh { area, .. } | Self::Cached { area, .. } => *area,
        }
    }

    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Fresh {
                    transformation,
                    meshes: Some(meshes),
                    ..
                },
                Self::Fresh {
                    transformation: other_transformation,
                    meshes: Some(other_meshes),
                    ..
                },
            ) => transformation == other_transformation && Arc::ptr_eq(meshes, other_meshes),
            (
                Self::Cached {
                    id,
                    version,
                    transformation,
                    ..
                },
                Self::Cached {
                    id: other_id,
                    version: other_version,
                    transformation: other_transformation,
                    ..
                },
            ) => {
                id == other_id && version == other_version && transformation == other_transformation
            }
            _ => false,
        }
    }
}

impl Shot {
    /// What `layer` draws at `scale_factor`, its texts measured by `state` where they are not
    /// those of `previous`. `drawn` tells what the cache holds for an image.
    pub fn of(
        layer: &Layer,
        previous: Option<&Self>,
        state: &mut text::State,
        scale_factor: f32,
        drawn: impl Fn(&image::Image) -> Option<usize>,
    ) -> Self {
        let text = layer
            .text
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let before = previous.and_then(|previous| previous.text.get(index));
                TextShot::of(item, before, state, scale_factor)
            })
            .collect();

        let mut shot = Self {
            reach: None,
            bounds: layer.bounds,
            rounded: layer.rounded,
            quads: layer.quads.clone(),
            overlay_quads: layer.overlay_quads.clone(),
            text,
            images: layer
                .images
                .iter()
                .filter_map(|image| {
                    Some(ImageShot {
                        area: image_area(image)?,
                        drawn: drawn(image),
                        image: image.clone(),
                    })
                })
                .collect(),
            meshes: layer
                .triangles
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    MeshShot::of(item, previous.and_then(|last| last.meshes.get(index)))
                })
                .collect(),
            cached: layer.cached.clone(),
        };
        shot.reach = shot
            .areas()
            .reduce(|a, b| a.union(&b))
            .and_then(|reach| reach.intersection(&layer.bounds));
        shot
    }

    pub fn bounds(&self) -> Rectangle {
        self.bounds
    }

    /// Where each thing it holds draws.
    pub fn areas(&self) -> impl Iterator<Item = Rectangle> + '_ {
        self.quads
            .areas()
            .chain(self.overlay_quads.areas())
            .chain(self.text.iter().flat_map(TextShot::drawn))
            .chain(self.images.iter().map(|image| image.area))
            .chain(self.meshes.iter().filter_map(MeshShot::area))
            .chain(self.cached.as_ref().map(Cached::area))
    }

    /// Forgets what its images were drawn with where the cache holds something else by now, so
    /// that the next frame draws them again.
    #[cfg(any(feature = "svg", feature = "image"))]
    pub fn settle(&mut self, drawn: impl Fn(&image::Image) -> Option<usize>) {
        for image in &mut self.images {
            if image.drawn != drawn(&image.image) {
                image.drawn = None;
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.quads.is_empty()
            && self.overlay_quads.is_empty()
            && self.text.is_empty()
            && self.images.is_empty()
            && self.meshes.is_empty()
            && self.cached.is_none()
    }
}

impl TextShot {
    fn of(
        item: &text::Item,
        before: Option<&Self>,
        state: &mut text::State,
        scale_factor: f32,
    ) -> Self {
        let before = before.filter(|before| before.item.texts().0 == item.texts().0);
        let areas = match before {
            Some(before) if before.same(item) => before.areas.clone(),
            _ => state.inks(item, scale_factor, |index, text| {
                let before = before?;
                (before.item.texts().1.get(index)? == text).then(|| before.areas[index])
            }),
        };

        Self {
            item: item.clone(),
            areas,
        }
    }

    /// Whether `item` is this one, cached and drawn in the same place.
    fn same(&self, item: &text::Item) -> bool {
        match (&self.item, item) {
            (
                text::Item::Cached {
                    transformation: before,
                    cache: cache_before,
                },
                text::Item::Cached {
                    transformation,
                    cache,
                },
            ) => before == transformation && cache_before.same(cache),
            _ => false,
        }
    }

    fn drawn(&self) -> impl Iterator<Item = Rectangle> + '_ {
        self.areas.iter().flatten().copied()
    }

    /// Adds where this and the `current` one draw different text to `damage`.
    fn damage(&self, current: &Self, damage: &mut Vec<Rectangle>) {
        if self.same(&current.item) {
            return;
        }

        let (before, texts_before) = self.item.texts();
        let (transformation, texts) = current.item.texts();

        for index in 0..texts.len().max(texts_before.len()) {
            let same = before == transformation
                && texts_before
                    .get(index)
                    .zip(texts.get(index))
                    .is_some_and(|(before, text)| before == text);
            if !same {
                damage.extend(self.areas.get(index).copied().flatten());
                damage.extend(current.areas.get(index).copied().flatten());
            }
        }
    }
}

/// Where the frame `current` holds differs from the one `previous` did, in logical pixels.
pub fn diff(previous: &[Shot], current: &[Shot]) -> Vec<Rectangle> {
    let mut damage = Vec::new();

    for (previous, current) in previous.iter().zip(current) {
        layer(previous, current, &mut damage);
    }

    let (fewer, more) = if previous.len() < current.len() {
        (previous, current)
    } else {
        (current, previous)
    };
    damage.extend(
        more.iter()
            .skip(fewer.len())
            .filter(|shot| !shot.is_empty())
            .map(|shot| shot.bounds),
    );

    damage
}

/// Where one layer differs.
pub fn layer(previous: &Shot, current: &Shot, damage: &mut Vec<Rectangle>) {
    if previous.bounds != current.bounds || previous.rounded != current.rounded {
        damage.extend(
            [previous, current]
                .into_iter()
                .filter(|shot| !shot.is_empty())
                .map(|shot| shot.bounds),
        );
        return;
    }

    let mut changed = Vec::new();

    quad::Batch::damage(&previous.quads, &current.quads, &mut changed);
    quad::Batch::damage(
        &previous.overlay_quads,
        &current.overlay_quads,
        &mut changed,
    );

    for index in 0..previous.text.len().max(current.text.len()) {
        match (previous.text.get(index), current.text.get(index)) {
            (Some(before), Some(text)) => before.damage(text, &mut changed),
            (before, text) => changed.extend(before.or(text).into_iter().flat_map(TextShot::drawn)),
        }
    }

    for index in 0..previous.images.len().max(current.images.len()) {
        let (before, image) = (previous.images.get(index), current.images.get(index));
        if !before
            .zip(image)
            .is_some_and(|(before, image)| before.same(image))
        {
            changed.extend(before.into_iter().chain(image).map(|image| image.area));
        }
    }

    for index in 0..previous.meshes.len().max(current.meshes.len()) {
        let (before, mesh) = (previous.meshes.get(index), current.meshes.get(index));
        if !before
            .zip(mesh)
            .is_some_and(|(before, mesh)| before.same(mesh))
        {
            changed.extend(before.into_iter().chain(mesh).filter_map(MeshShot::area));
        }
    }

    if previous.cached != current.cached {
        // Where it was and where it is now.
        changed.extend(
            previous
                .cached
                .iter()
                .chain(&current.cached)
                .map(Cached::area),
        );
    }

    // Nothing in a layer draws outside of it.
    damage.extend(
        changed
            .into_iter()
            .filter_map(|area| area.intersection(&current.bounds)),
    );
}

/// Where `layer` can draw, without measuring its texts; `None` when it draws nothing.
pub fn reach(layer: &Layer) -> Option<Rectangle> {
    if !layer.text.is_empty() || !layer.primitives.is_empty() || layer.cached.is_some() {
        return Some(layer.bounds);
    }
    layer
        .quads
        .areas()
        .chain(layer.overlay_quads.areas())
        .chain(layer.images.iter().filter_map(image_area))
        .chain(layer.triangles.iter().filter_map(mesh_area))
        .reduce(|a, b| a.union(&b))?
        .intersection(&layer.bounds)
}

/// Where `item` draws.
fn mesh_area(item: &triangle::Item) -> Option<Rectangle> {
    let (transformation, meshes): (_, &[mesh::Mesh]) = match item {
        triangle::Item::Group {
            transformation,
            meshes,
        } => (*transformation, meshes),
        triangle::Item::Cached {
            transformation,
            cache,
        } => (*transformation, cache.batch()),
    };
    meshes
        .iter()
        .map(|mesh| mesh.clip_bounds() * transformation)
        .reduce(|a, b| a.union(&b))
}

fn image_area(image: &image::Image) -> Option<Rectangle> {
    image.visible_bounds().map(|bounds| bounds.expand(1.0))
}

/// The most parts a frame is drawn again in; past it, their union is.
const MAX_PARTS: usize = 64;

/// The layers that differ from the last frame's; `None` when there are more or fewer of them.
pub fn changed(previous: &[Shot], current: &[Shot]) -> Option<Vec<usize>> {
    (previous.len() == current.len()).then(|| {
        (0..current.len())
            .filter(|&index| {
                let mut damage = Vec::new();
                layer(&previous[index], &current[index], &mut damage);
                !damage.is_empty()
            })
            .collect()
    })
}

/// Where to draw a frame again, in physical pixels: rectangles out to even pixels that do
/// not overlap, so nothing is drawn twice; none when nothing changed. `None` when they
/// cover most of the frame, and drawing all of it costs as much.
pub fn parts(damage: &[Rectangle], scale_factor: f32, size: Size<u32>) -> Option<Vec<Rectangle>> {
    let frame = Rectangle::with_size(Size::new(size.width as f32, size.height as f32));
    let out = |area: Rectangle| {
        let area = area * scale_factor;
        let left = area.x.floor();
        let top = area.y.floor();
        Rectangle {
            x: left,
            y: top,
            width: (area.x + area.width).ceil() - left,
            height: (area.y + area.height).ceil() - top,
        }
        .intersection(&frame)
    };

    let mut parts: Vec<Rectangle> = crate::graphics::damage::group(
        damage.iter().filter_map(|area| out(*area)).collect(),
        frame,
    )
    .into_iter()
    .filter_map(|area| out_even(area, &frame))
    .collect();

    if parts.len() > MAX_PARTS {
        parts = parts
            .into_iter()
            .reduce(|a, b| a.union(&b))
            .into_iter()
            .collect();
    }

    // Overlapping parts become one.
    while let Some((a, b)) = overlapping(&parts) {
        let b = parts.swap_remove(b);
        parts[a] = parts[a].union(&b);
    }

    let area: f32 = parts.iter().map(Rectangle::area).sum();

    (area <= frame.area() / 2.0).then_some(parts)
}

/// `area` out to even pixels, inside `frame`. A GPU shades pixels two by two, and one whose
/// neighbours are cut off can round differently from the same pixel in a whole frame.
fn out_even(area: Rectangle, frame: &Rectangle) -> Option<Rectangle> {
    let left = (area.x / 2.0).floor() * 2.0;
    let top = (area.y / 2.0).floor() * 2.0;

    Rectangle {
        x: left,
        y: top,
        width: ((area.x + area.width) / 2.0).ceil() * 2.0 - left,
        height: ((area.y + area.height) / 2.0).ceil() * 2.0 - top,
    }
    .intersection(frame)
    .filter(|area| area.width >= 1.0 && area.height >= 1.0)
}

fn overlapping(parts: &[Rectangle]) -> Option<(usize, usize)> {
    (0..parts.len()).find_map(|a| {
        (a + 1..parts.len())
            .find(|b| parts[a].intersects(&parts[*b]))
            .map(|b| (a, b))
    })
}

/// Around all of `parts`.
pub fn union(parts: &[Rectangle]) -> Rectangle {
    parts
        .iter()
        .copied()
        .reduce(|a, b| a.union(&b))
        .unwrap_or(Rectangle::new(Point::ORIGIN, Size::ZERO))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_are_whole_pixels_that_do_not_overlap() {
        let size = Size::new(400, 300);
        let parts = parts(
            &[
                Rectangle::new(Point::new(10.2, 10.6), Size::new(20.0, 20.0)),
                Rectangle::new(Point::new(25.0, 25.0), Size::new(20.0, 20.0)),
                Rectangle::new(Point::new(200.0, 150.0), Size::new(10.0, 10.0)),
            ],
            1.5,
            size,
        )
        .expect("small damage is drawn in parts");

        assert!(parts.len() >= 2, "{parts:?}");
        for (index, part) in parts.iter().enumerate() {
            assert_eq!(*part, part.round(), "{part:?}");
            assert!(
                parts[index + 1..]
                    .iter()
                    .all(|other| !part.intersects(other))
            );
        }
        let union = union(&parts);
        assert!(union.x <= 15.0 && union.y <= 15.0, "{union:?}");
        assert!(union.x + union.width >= 315.0, "{union:?}");
    }

    /// A part that cut a block of two by two pixels drew its edge a level off on AMD.
    #[test]
    fn parts_start_and_end_on_even_pixels_or_the_edge_of_the_frame() {
        let size = Size::new(401, 301);

        for odd in [
            Rectangle::new(Point::new(41.0, 19.0), Size::new(98.0, 14.0)),
            Rectangle::new(Point::new(380.5, 280.5), Size::new(20.5, 20.5)),
        ] {
            let parts = parts(&[odd], 1.0, size).expect("small damage is drawn in parts");
            let [part] = parts[..] else {
                panic!("one part: {parts:?}");
            };

            assert!(odd.is_within(&part), "{odd:?} in {part:?}");
            for (start, end, edge) in [
                (part.x, part.x + part.width, 401.0),
                (part.y, part.y + part.height, 301.0),
            ] {
                assert_eq!(start % 2.0, 0.0, "{part:?}");
                assert!(end % 2.0 == 0.0 || end == edge, "{part:?}");
            }
        }
    }

    #[test]
    fn most_of_the_frame_is_drawn_whole() {
        let size = Size::new(100, 100);
        let damage = [Rectangle::new(Point::ORIGIN, Size::new(80.0, 80.0))];

        assert_eq!(parts(&damage, 1.0, size), None);
        assert_eq!(parts(&[], 1.0, size), Some(Vec::new()));
    }
}

/// Which texture kept between frames a frame is drawn into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// What a headless renderer draws into.
    Offscreen,
    /// What a window's frame is copied from.
    Window,
}

/// What a frame drawn into a kept texture is compared by.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Key {
    pub target: Target,
    pub size: Size<u32>,
    pub scale_factor: f32,
    pub background: Option<crate::core::Color>,
}

/// The frame a kept texture holds.
#[derive(Debug)]
pub struct History {
    pub key: Key,
    pub layers: Vec<Shot>,
    pub groups: Vec<Region>,
    pub glass: crate::blur::Glass,
    /// Whether the kept texture holds the frame. One with glass that still moves is drawn
    /// straight to the window, which saves copying it there.
    pub held: bool,
}

/// Whether the opacity groups look as they did in the last frame, and none of them reaches into
/// `union`, in physical pixels: their pixels can stay. A changed one is composited again, and
/// only a frame drawn whole does that. `reach` is where each layer draws, in physical pixels.
pub fn groups_stay(
    previous: &[Region],
    current: &[Region],
    reach: impl Fn(usize) -> Option<Rectangle>,
    union: Rectangle,
) -> bool {
    let stays = |group: &Region| {
        group.start > 0
            && (group.start..group.end)
                .filter_map(&reach)
                .all(|reach| !reach.expand(GROUP_EDGE).intersects(&union))
    };
    previous == current && (union.area() <= 0.0 || current.iter().all(stays))
}
