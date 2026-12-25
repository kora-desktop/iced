//! Groups drawn straight through their matrix onto the target below, as a
//! browser draws a transformed box, instead of into a picture that is then
//! resampled. [`Groups::direct`](graphics::opacity::Groups::direct) decides
//! which, for both renderers.
use crate::Renderer;
use crate::core::{Point, Rectangle, Size, Transformation, css};
use crate::graphics::group::{Homography, Picture};
use crate::graphics::opacity::Region;
use crate::graphics::{self, Viewport};
use crate::group;
use crate::layer::Layer;
use crate::quad::{Lone, Warp, WarpClip};

/// Whether a layer holds only what can be drawn through a map, `flat` or
/// with perspective: quads and panels, and under perspective no shadow.
pub(crate) fn drawable(layer: &Layer, flat: bool) -> bool {
    layer.cached.is_none()
        && layer.triangles.is_empty()
        && layer.primitives.is_empty()
        && layer.images.is_empty()
        && layer.text.is_empty()
        && layer.overlay_quads.is_empty()
        && (flat || layer.quads.projectable())
}

/// Whether the layers draw one quad and nothing else, so that fading them as
/// one picture is fading that quad: a browser folds such an opacity into the
/// draw instead of compositing a layer. A border recorded in a faded picture
/// is laid out for the picture's pixels, so a bordered quad is composited.
fn folds(layers: &[Layer]) -> bool {
    let mut quads = 0;
    for layer in layers {
        match layer.quads.lone() {
            Lone::None => {}
            Lone::Borderless if quads == 0 => quads = 1,
            _ => return false,
        }
    }
    quads == 1
}

const IDENTITY: Homography = Homography([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);

/// A region drawn directly, for the regions inside it.
#[derive(Debug, Clone)]
struct Placed {
    /// From the pixels of the lengths it was laid out in to the target's.
    map: Homography,
    /// From its lengths to the lengths it was laid out in.
    layout: Transformation,
    /// What clips it, each in its own pixels.
    clips: Vec<WarpClip>,
    /// Where it can draw on the target.
    scissor: Rectangle,
}

/// A rounded rectangle in pixels.
fn rounded(bounds: Rectangle, radius: Option<[f32; 4]>, back: Homography) -> WarpClip {
    let most = (bounds.width.min(bounds.height) / 2.0).max(0.0);
    WarpClip {
        back,
        bounds: [bounds.x, bounds.y, bounds.width, bounds.height],
        radius: radius.unwrap_or_default().map(|radius| radius.min(most)),
    }
}

/// For each picture, around what the layers of its group draw, in its
/// lengths; a picture inside draws where it lands.
fn outlines(
    layers: &[Layer],
    regions: &[Region],
    pictures: &[Picture],
    cache: &mut graphics::text::Cache,
) -> Vec<Option<Rectangle>> {
    let mut outlines = vec![None; pictures.len()];
    for (n, region) in regions.iter().enumerate() {
        let Some(picture) = region.picture() else {
            continue;
        };
        let end = region.end.min(layers.len());
        let mut outline: Option<Rectangle> = None;
        let mut index = region.start;
        while index < end {
            // Groups end inner first, so of two over the same layers the
            // earlier one is inside.
            let inner = regions
                .iter()
                .enumerate()
                .filter(|(m, inner)| {
                    *m != n
                        && inner.start == index
                        && inner.end <= region.end
                        && (inner.start > region.start || inner.end < region.end || *m < n)
                })
                .filter_map(|(_, inner)| Some((inner.end, inner.picture()?)))
                .max_by_key(|(end, _)| *end);
            let (next, bounds) = match inner {
                Some((end, inner)) => (end.max(index + 1), Some(pictures[inner].area())),
                None => (index + 1, layers[index].outline(cache)),
            };
            outline = match (outline, bounds) {
                (Some(a), Some(b)) => Some(a.union(&b)),
                (a, b) => a.or(b),
            };
            index = next;
        }
        outlines[picture] = outline;
    }
    outlines
}

impl Renderer {
    /// Decides which pictures are drawn directly, keeping where each can draw
    /// for the group passes, and returns the warp of every layer in them.
    pub(crate) fn warps(&mut self, tracks_layers: bool, viewport: &Viewport) -> Vec<Option<Warp>> {
        let scale_factor = viewport.scale_factor();
        let layers = self.layers.as_slice();
        let pictures = self.groups.pictures();
        let regions = self.groups.regions();
        let mut warps = vec![None; layers.len()];
        self.direct.clear();
        self.direct.resize(pictures.len(), None);
        self.outlines = outlines(layers, regions, pictures, &mut self.outline_text);
        self.outline_text.trim();
        self.glass.places.clear();

        // Effects that walk layers by index draw in passes of their own.
        let other_effects = self.blur_state.has_post_blur_content()
            || self.blur_state.has_regions()
            || self.cached_scale_state.tracks_layers()
            || self.cached_draw_state.tracks_layers()
            || self.gradient_fade.tracks_layers();
        if !css::ENABLED || !tracks_layers || other_effects {
            return warps;
        }

        // Tests that compare composite every group.
        let keeps = self.keeps_groups();
        let engine = &self.engine;
        let pool = &mut self.group_pool;
        let compositor = group::Compositor {
            device: &engine.device,
            format: engine.format,
            engine,
            pictures,
            direct: &self.direct,
            outlines: &self.outlines,
            glass: &self.glass,
            viewport,
        };
        let found = self.groups.direct(
            |range, flat| {
                layers
                    .get(range)
                    .is_some_and(|layers| layers.iter().all(|layer| drawable(layer, flat)))
            },
            |range| !keeps && layers.get(range).is_some_and(folds),
            // Without its pipeline or a texture, a picture is drawn directly: its corners may
            // show what is under each thing in it, but all of it draws.
            |at| engine.group_pipeline().is_some() && pool.reserve(compositor, &pictures[at]),
            !keeps,
        );

        let mut order: Vec<usize> = (0..regions.len())
            .filter(|index| found[*index].is_some())
            .collect();
        order.sort_by(|a, b| {
            let (a, b) = (&regions[*a], &regions[*b]);
            a.start.cmp(&b.start).then(b.end.cmp(&a.end))
        });

        let frame = viewport.physical_size();
        let whole = Rectangle::new(
            Point::ORIGIN,
            Size::new(frame.width as f32, frame.height as f32),
        );
        let mut placed: Vec<Option<Placed>> = vec![None; regions.len()];

        for &index in &order {
            let (Some(found), Some(picture)) = (found[index], regions[index].picture()) else {
                continue;
            };
            let region = regions[index];
            let picture = &pictures[picture];
            // The innermost region around it, if that is drawn directly too.
            let parent = (0..regions.len())
                .filter(|outer| {
                    *outer != index
                        && regions[*outer].start <= region.start
                        && regions[*outer].end >= region.end
                })
                .min_by_key(|outer| regions[*outer].end - regions[*outer].start)
                .and_then(|outer| placed[outer].clone());

            // Its clip is in the pixels of the lengths the group around it was
            // laid out in, or in the target's.
            let (laid, back, mut clips, below) = match parent {
                Some(parent) => (
                    parent.layout,
                    parent.map.inverse().unwrap_or(IDENTITY),
                    parent.clips,
                    parent.scissor,
                ),
                None => (Transformation::IDENTITY, IDENTITY, Vec::new(), whole),
            };
            let clip = picture.clip * laid * scale_factor;
            let radius = picture
                .clip_radius
                .map(|radius| <[f32; 4]>::from(radius * laid.scale_factor() * scale_factor));
            clips.push(rounded(clip, radius, back));
            let landed = back
                .inverse()
                .and_then(|forward| forward.bounds(clip))
                .unwrap_or(whole);
            let map = Homography::new(found.matrix, scale_factor);
            let Some(scissor) = landed.intersection(&below) else {
                // Nothing of it shows, nor of what is inside it; draw it nowhere.
                self.direct[regions[index].picture().unwrap_or_default()] =
                    Some(Rectangle::default());
                placed[index] = Some(Placed {
                    map,
                    layout: found.layout,
                    clips,
                    scissor: Rectangle::default(),
                });
                continue;
            };

            for (layer, warp) in layers
                .iter()
                .zip(warps.iter_mut())
                .take(region.end)
                .skip(region.start)
            {
                let mut warp_ = Warp {
                    map,
                    clips: Vec::new(),
                    layout: found.layout,
                    scale_factor,
                    enlarged: picture.enlarged,
                    opacity: found.opacity,
                };
                // The layer's own bounds first, in its pixels, or under
                // perspective the outline of what it draws.
                let back = warp_.forward().inverse().unwrap_or(IDENTITY);
                let outline = layer
                    .rounded
                    .is_none()
                    .then(|| warp_.outline(&layer.quads))
                    .flatten()
                    .and_then(|outline| outline.intersection(&layer.bounds));
                let (bounds, radius) = match layer.rounded {
                    Some((bounds, radius)) => (bounds, Some(radius)),
                    None => (outline.unwrap_or(layer.bounds), None),
                };
                warp_.clips.push(rounded(
                    bounds * scale_factor,
                    radius.map(|radius| <[f32; 4]>::from(radius * scale_factor)),
                    back,
                ));
                warp_.clips.extend(clips.iter().copied());
                *warp = Some(warp_);
            }

            let pixels = Rectangle::new(
                Point::new(scissor.x.floor().max(0.0), scissor.y.floor().max(0.0)),
                Size::ZERO,
            );
            let right = (scissor.x + scissor.width).ceil().min(whole.width);
            let bottom = (scissor.y + scissor.height).ceil().min(whole.height);
            self.direct[regions[index].picture().unwrap_or_default()] = Some(Rectangle {
                x: pixels.x as u32,
                y: pixels.y as u32,
                width: (right - pixels.x).max(0.0) as u32,
                height: (bottom - pixels.y).max(0.0) as u32,
            });
            placed[index] = Some(Placed {
                map,
                layout: found.layout,
                clips,
                scissor,
            });
        }

        // Glass in a group drawn directly is drawn onto the target below too, cut as the
        // group's layers are.
        for (index, region) in regions.iter().enumerate() {
            let Some(at) = region
                .picture()
                .filter(|picture| pictures[*picture].glass.is_some())
            else {
                continue;
            };
            let parent = (0..regions.len())
                .filter(|outer| {
                    *outer != index
                        && regions[*outer].start <= region.start
                        && regions[*outer].end >= region.end
                })
                .min_by_key(|outer| regions[*outer].end - regions[*outer].start)
                .and_then(|outer| placed[outer].clone());
            let Some(parent) = parent else { continue };
            let back = parent.map.inverse().unwrap_or(IDENTITY);
            let picture = &pictures[at];
            let radius = picture.clip_radius.map(|radius| {
                <[f32; 4]>::from(radius * parent.layout.scale_factor() * scale_factor)
            });
            let mut clips = parent.clips;
            clips.push(rounded(
                picture.clip * parent.layout * scale_factor,
                radius,
                back,
            ));
            let place = crate::glass::Place {
                map: parent
                    .map
                    .after(&Homography::new(parent.layout.into(), scale_factor)),
                clips,
                scissor: parent.scissor,
            };
            self.glass.places.push((at, place));
        }

        warps
    }
}
