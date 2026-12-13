//! What changed on the frame since the last one, so that only it is drawn again.
use crate::cached_draw::Cached;
use crate::core::text::Paragraph as _;
use crate::core::{Point, Rectangle, Size, Transformation, alignment, border, text::Alignment};
use crate::graphics::mesh;
use crate::graphics::text::Text;
use crate::layer::Layer;
use crate::{image, quad, text, triangle};

/// A layer as the last frame drew it, kept to compare the next frame's with.
#[derive(Debug)]
pub struct Shot {
    bounds: Rectangle,
    radius: Option<border::Radius>,
    quads: quad::Batch,
    overlay_quads: quad::Batch,
    text: Vec<TextShot>,
    /// Where its images drew. An image can look different with the same primitive, once
    /// its upload lands or it is uploaded at another size, so they are not compared.
    images: Vec<Rectangle>,
    meshes: Vec<MeshShot>,
    cached: Option<Cached>,
    /// Around everything it draws, inside its bounds.
    pub reach: Option<Rectangle>,
}

/// A text item and, for each of its texts, where it drew.
#[derive(Debug)]
struct TextShot {
    item: text::Item,
    areas: Vec<Option<Rectangle>>,
}

/// Meshes as the last frame drew them.
#[derive(Debug, Clone, Copy)]
enum MeshShot {
    /// Meshes recorded anew each frame, which are not compared: where they drew.
    Fresh(Option<Rectangle>),
    Cached {
        id: mesh::Id,
        version: usize,
        transformation: Transformation,
        area: Option<Rectangle>,
    },
}

impl MeshShot {
    fn of(item: &triangle::Item) -> Self {
        let area = |transformation: Transformation, meshes: &[crate::graphics::Mesh]| {
            meshes
                .iter()
                .map(|mesh| mesh.clip_bounds() * transformation)
                .reduce(|a, b| a.union(&b))
        };
        match item {
            triangle::Item::Group {
                transformation,
                meshes,
            } => Self::Fresh(area(*transformation, meshes)),
            triangle::Item::Cached {
                transformation,
                cache,
            } => Self::Cached {
                id: cache.id(),
                version: cache.version(),
                transformation: *transformation,
                area: area(*transformation, cache.batch()),
            },
        }
    }

    fn area(&self) -> Option<Rectangle> {
        match self {
            Self::Fresh(area) | Self::Cached { area, .. } => *area,
        }
    }

    fn same(&self, other: &Self) -> bool {
        match (self, other) {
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
    pub fn of(layer: &Layer) -> Self {
        let mut shot = Self::content(layer);
        shot.reach = shot
            .quads
            .areas()
            .chain(shot.overlay_quads.areas())
            .chain(
                shot.text
                    .iter()
                    .flat_map(|text| text.areas.iter().flatten().copied()),
            )
            .chain(shot.images.iter().copied())
            .chain(shot.meshes.iter().filter_map(MeshShot::area))
            .chain(shot.cached.as_ref().map(Cached::area))
            .reduce(|a, b| a.union(&b))
            .and_then(|reach| reach.intersection(&layer.bounds));
        shot
    }

    fn content(layer: &Layer) -> Self {
        Self {
            reach: None,
            bounds: layer.bounds,
            radius: layer.bounds_radius,
            quads: layer.quads.clone(),
            overlay_quads: layer.overlay_quads.clone(),
            text: layer
                .text
                .iter()
                .map(|item| {
                    let (transformation, texts) = texts(item);
                    TextShot {
                        item: item.clone(),
                        areas: texts
                            .iter()
                            .map(|text| area(text, transformation))
                            .collect(),
                    }
                })
                .collect(),
            images: layer.images.iter().filter_map(image_area).collect(),
            meshes: layer.triangles.iter().map(MeshShot::of).collect(),
            cached: layer.cached.clone(),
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

/// Where the frame `current` draws differs from the one `previous` drew, in logical pixels.
pub fn diff(previous: &[Shot], current: &[Layer]) -> Vec<Rectangle> {
    let mut damage = Vec::new();

    for (previous, current) in previous.iter().zip(current) {
        layer(previous, current, &mut damage);
    }

    damage.extend(
        previous
            .iter()
            .skip(current.len())
            .filter(|shot| !shot.is_empty())
            .map(|shot| shot.bounds),
    );
    damage.extend(
        current
            .iter()
            .skip(previous.len())
            .filter(|layer| !layer.is_empty())
            .map(|layer| layer.bounds),
    );

    damage
}

fn layer(previous: &Shot, current: &Layer, damage: &mut Vec<Rectangle>) {
    if previous.bounds != current.bounds || previous.radius != current.bounds_radius {
        if !previous.is_empty() {
            damage.push(previous.bounds);
        }
        if !current.is_empty() {
            damage.push(current.bounds);
        }
        return;
    }

    let mut changed = Vec::new();

    quad::Batch::damage(&previous.quads, &current.quads, &mut changed);
    quad::Batch::damage(
        &previous.overlay_quads,
        &current.overlay_quads,
        &mut changed,
    );

    for (index, item) in current.text.iter().enumerate() {
        match previous.text.get(index) {
            Some(shot) => text_damage(shot, item, &mut changed),
            None => {
                let (transformation, texts) = texts(item);
                changed.extend(texts.iter().filter_map(|text| area(text, transformation)));
            }
        }
    }
    for shot in previous.text.iter().skip(current.text.len()) {
        changed.extend(shot.areas.iter().flatten());
    }

    changed.extend(&previous.images);
    changed.extend(current.images.iter().filter_map(image_area));

    let meshes: Vec<_> = current.triangles.iter().map(MeshShot::of).collect();
    for (index, mesh) in meshes.iter().enumerate() {
        match previous.meshes.get(index) {
            Some(before) if before.same(mesh) => {}
            Some(before) => changed.extend(before.area().into_iter().chain(mesh.area())),
            None => changed.extend(mesh.area()),
        }
    }
    changed.extend(
        previous
            .meshes
            .iter()
            .skip(meshes.len())
            .filter_map(MeshShot::area),
    );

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

fn text_damage(previous: &TextShot, current: &text::Item, damage: &mut Vec<Rectangle>) {
    match (&previous.item, current) {
        (
            text::Item::Cached {
                transformation: before,
                cache: cache_before,
            },
            text::Item::Cached {
                transformation,
                cache,
            },
        ) if before == transformation && cache_before.same(cache) => {}
        (
            text::Item::Group {
                transformation: before,
                text: texts_before,
            },
            text::Item::Group {
                transformation,
                text: texts,
            },
        ) if before == transformation => {
            for (index, text) in texts.iter().enumerate() {
                match texts_before.get(index) {
                    Some(text_before) if text_before == text => {}
                    Some(_) => damage.extend(
                        previous.areas[index]
                            .into_iter()
                            .chain(area(text, *transformation)),
                    ),
                    None => damage.extend(area(text, *transformation)),
                }
            }
            damage.extend(previous.areas.iter().skip(texts.len()).flatten());
        }
        _ => {
            let (transformation, texts) = texts(current);
            damage.extend(previous.areas.iter().flatten());
            damage.extend(texts.iter().filter_map(|text| area(text, transformation)));
        }
    }
}

fn texts(item: &text::Item) -> (Transformation, &[Text]) {
    match item {
        text::Item::Group {
            transformation,
            text,
        } => (*transformation, text),
        text::Item::Cached {
            transformation,
            cache,
        } => (*transformation, cache.text()),
    }
}

/// Where a text can draw glyphs: its box, wherever its alignment puts it, and around it
/// what glyphs reach past their advance (italics, accents), inside its clip.
fn area(text: &Text, item: Transformation) -> Option<Rectangle> {
    let (at, clip, transformation) = match text {
        Text::Paragraph {
            paragraph,
            position,
            clip_bounds,
            transformation,
            ..
        } => {
            // Its position is its top left corner, however it is aligned. A line of a wider
            // box can be anywhere in it, right-to-left text too.
            let size = paragraph.upgrade().map_or(paragraph.min_bounds, |strong| {
                let bounds = strong.bounds();
                Size::new(
                    finite_max(bounds.width, paragraph.min_bounds.width),
                    finite_max(bounds.height, paragraph.min_bounds.height),
                )
            });
            (
                Rectangle::new(*position, size),
                *clip_bounds,
                *transformation,
            )
        }
        Text::Editor {
            editor,
            position,
            clip_bounds,
            transformation,
            ..
        } => (
            Rectangle::new(*position, editor.bounds),
            *clip_bounds,
            *transformation,
        ),
        Text::Cached {
            bounds,
            align_x,
            align_y,
            clip_bounds,
            ..
        } => (
            aligned(bounds.position(), bounds.size(), *align_x, *align_y),
            *clip_bounds,
            Transformation::IDENTITY,
        ),
        Text::Raw { raw, .. } => (raw.clip_bounds, raw.clip_bounds, Transformation::IDENTITY),
    };

    let reach = (at.height.min(200.0) * 0.25).max(2.0);

    at.expand(reach)
        .intersection(&clip)
        .map(|area| area * transformation * item)
}

fn finite_max(a: f32, b: f32) -> f32 {
    if a.is_finite() { a.max(b) } else { b }
}

fn aligned(
    position: Point,
    size: Size,
    align_x: Alignment,
    align_y: alignment::Vertical,
) -> Rectangle {
    let x = match align_x {
        Alignment::Default | Alignment::Left | Alignment::Justified => position.x,
        Alignment::Center => position.x - size.width / 2.0,
        Alignment::Right => position.x - size.width,
    };
    let y = match align_y {
        alignment::Vertical::Top => position.y,
        alignment::Vertical::Center => position.y - size.height / 2.0,
        alignment::Vertical::Bottom => position.y - size.height,
    };
    Rectangle::new(Point::new(x, y), size)
}

fn image_area(image: &image::Image) -> Option<Rectangle> {
    image.visible_bounds().map(|bounds| bounds.expand(1.0))
}

/// The most parts a frame is drawn again in; past it, their union is.
const MAX_PARTS: usize = 64;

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

    /// A paragraph is drawn from its top left corner, however it is aligned.
    #[test]
    fn an_aligned_paragraph_changes_where_it_is_drawn() {
        use crate::core::text::{Ellipsis, LineHeight, Shaping, Wrapping};
        use crate::core::{Color, Font, Pixels, Text as Content};
        use crate::graphics::text::Paragraph;

        for align_x in [Alignment::Left, Alignment::Center, Alignment::Right] {
            for align_y in [
                alignment::Vertical::Top,
                alignment::Vertical::Center,
                alignment::Vertical::Bottom,
            ] {
                let paragraph = Paragraph::with_text(Content {
                    content: "$262.83",
                    bounds: Size::new(200.0, 60.0),
                    size: Pixels(40.0),
                    line_height: LineHeight::default(),
                    font: Font::DEFAULT,
                    align_x,
                    align_y,
                    shaping: Shaping::default(),
                    wrapping: Wrapping::None,
                    ellipsis: Ellipsis::default(),
                    hint_factor: None,
                    letter_spacing: None,
                });
                let position = Point::new(300.0, 300.0);
                let text = Text::Paragraph {
                    paragraph: paragraph.downgrade(),
                    position,
                    color: Color::BLACK,
                    clip_bounds: Rectangle::with_size(Size::new(1000.0, 1000.0)),
                    transformation: Transformation::IDENTITY,
                };

                let area = area(&text, Transformation::IDENTITY).expect("inside its clip");
                let drawn = Rectangle::new(position, paragraph.min_bounds());

                assert!(
                    drawn.is_within(&area),
                    "{align_x:?} {align_y:?}: {area:?} around {drawn:?}"
                );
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
}
