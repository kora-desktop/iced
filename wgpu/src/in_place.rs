//! Groups that only clip, drawn in place instead of on a picture of their own.
//!
//! A rounded box is drawn as a group so that its corners cut what is in it once. Cutting each
//! thing on its own looks the same wherever at most one of them reaches a corner, which is so
//! in most lists of cards.
use crate::Renderer;
use crate::core::border::Radius;
use crate::core::{Point, Rectangle, Size, Vector};
use crate::graphics::Image;
use crate::graphics::group::Picture;
use crate::layer::Layer;
use crate::{text, triangle};

/// A clip with rounded corners, in physical pixels.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Clip {
    bounds: Rectangle,
    /// Clockwise from the top left.
    radii: [f32; 4],
}

impl Clip {
    /// The clip of a layer or a picture.
    pub fn new(bounds: Rectangle, radii: Option<[f32; 4]>) -> Self {
        let most = (bounds.width.min(bounds.height) / 2.0).max(0.0);
        Self {
            bounds,
            radii: radii.unwrap_or_default().map(|radius| radius.min(most)),
        }
    }

    /// The corners that cut something of what `area` can draw.
    fn cuts(&self, area: Rectangle) -> [bool; 4] {
        let Some(area) = area.intersection(&self.bounds) else {
            return [false; 4];
        };
        let left = area.x - self.bounds.x;
        let top = area.y - self.bounds.y;
        let right = self.bounds.width - left - area.width;
        let bottom = self.bounds.height - top - area.height;
        let [a, b, c, d] = self.radii;

        [
            (left, top, a),
            (right, top, b),
            (right, bottom, c),
            (left, bottom, d),
        ]
        .map(|(x, y, radius)| {
            let (x, y) = (radius - x, radius - y);
            // A pixel is cut from half a pixel inside the curve on.
            radius > 0.0 && x > 0.0 && y > 0.0 && x.hypot(y) > radius - 1.0
        })
    }

    /// `image` cut to this clip by its own clip, or none where that cannot say it.
    fn cut(&self, image: &Image, scale_factor: f32) -> Option<Image> {
        let Image::Raster {
            image,
            bounds,
            clip_bounds,
        } = image
        else {
            return None;
        };
        // As the pipeline places them.
        let own = crate::on_pixels(*clip_bounds * scale_factor);
        let shown = crate::on_pixels(bounds.rotate(image.rotation) * scale_factor);
        let radii = <[f32; 4]>::from(image.border_radius * scale_factor);
        let cuts = self.cuts(shown.intersection(&own)?);

        let plain = radii.iter().all(|radius| *radius <= 0.0);
        let (clip, radii) = if plain && shown.intersection(&self.bounds)?.is_within(&own) {
            (self.bounds, self.radii)
        } else {
            let clip = own.intersection(&self.bounds)?;
            let half = clip.width.min(clip.height) / 2.0;
            let mut both = [0.0; 4];
            for corner in 0..4 {
                let at = corners(clip)[corner];
                let of = |other: Rectangle| at.distance(corners(other)[corner]) < 0.01;
                let cut = if cuts[corner] {
                    self.radii[corner]
                } else {
                    0.0
                };
                if cut > half
                    || (cuts[corner] && !of(self.bounds))
                    || (radii[corner] > 0.0 && !of(own))
                {
                    return None;
                }
                both[corner] = radii[corner].max(cut);
            }
            (clip, both)
        };

        let back = 1.0 / scale_factor;
        Some(Image::Raster {
            image: crate::core::Image {
                border_radius: radius(radii, back),
                ..image.clone()
            },
            bounds: *bounds,
            clip_bounds: clip * back,
        })
    }
}

fn corners(of: Rectangle) -> [Point; 4] {
    let (right, bottom) = (of.x + of.width, of.y + of.height);
    [
        Point::new(of.x, of.y),
        Point::new(right, of.y),
        Point::new(right, bottom),
        Point::new(of.x, bottom),
    ]
}

/// What becomes of a layer drawn in place.
struct Placed {
    bounds: Rectangle,
    /// Its rounded clip: its own, or the group's.
    rounded: Option<Clip>,
    /// Its images that a corner cuts.
    images: Vec<(usize, Image)>,
}

impl Renderer {
    /// Draws the group that just ended, on `layers` and in `picture`, in place when that looks
    /// the same. Returns whether it does.
    pub(crate) fn draw_in_place(
        &mut self,
        layers: std::ops::Range<usize>,
        picture: &Picture,
        scale_factor: f32,
    ) -> bool {
        #[cfg(test)]
        if self.keep_groups {
            return false;
        }
        let Some((x, y)) = picture.aligned(scale_factor).filter(|_| picture.plain()) else {
            return false;
        };
        let clip = picture.clip * scale_factor;
        let radii = picture
            .clip_radius
            .map(|radius| <[f32; 4]>::from(radius * scale_factor));
        // Between whole pixels the edges cut pixels too, not only the corners.
        let whole = clip.round();
        if corners(clip)
            .iter()
            .zip(corners(whole))
            .any(|(a, b)| a.distance(b) > 0.01)
        {
            return false;
        }
        let in_picture = Rectangle {
            x: whole.x - x as f32,
            y: whole.y - y as f32,
            ..whole
        };
        let clip = Clip::new(in_picture, radii);

        // The edges of its picture would cut the shapes that leave the group.
        let shapes = self.layers.as_slice()[layers.clone()]
            .iter()
            .any(|layer| !layer.triangles.is_empty());
        let edges = shapes.then(|| {
            let size = crate::group::physical_size(picture, scale_factor);
            Rectangle::with_size(Size::new(size.width as f32, size.height as f32))
        });

        let mut drawn = [0; 4];
        let mut placed = Vec::with_capacity(layers.len());
        for layer in &self.layers.as_slice()[layers.clone()] {
            match place(
                layer,
                &clip,
                edges,
                &mut self.text,
                scale_factor,
                &mut drawn,
            ) {
                Some(layer) => placed.push(layer),
                None => return false,
            }
        }

        let back = 1.0 / scale_factor;
        let pixels = Vector::new(x as f32, y as f32);
        for (layer, placed) in self.layers.as_mut_slice()[layers].iter_mut().zip(placed) {
            for (index, image) in placed.images {
                layer.images[index] = image;
            }
            layer.bounds = placed.bounds * back;
            layer.rounded = placed
                .rounded
                .map(|clip| (clip.bounds * back, radius(clip.radii, back)));
            layer.shift(pixels, back);
        }
        true
    }
}

/// The radii of a clip's corners, times `by`.
fn radius([top_left, top_right, bottom_right, bottom_left]: [f32; 4], by: f32) -> Radius {
    Radius {
        top_left: top_left * by,
        top_right: top_right * by,
        bottom_right: bottom_right * by,
        bottom_left: bottom_left * by,
    }
}

/// Where `layer` draws in place in the group's `clip` and inside `edges`, or none if it would
/// look different.
/// Counts in `drawn` the things that each corner of the clip cuts.
fn place(
    layer: &Layer,
    clip: &Clip,
    edges: Option<Rectangle>,
    state: &mut text::State,
    scale_factor: f32,
    drawn: &mut [usize; 4],
) -> Option<Placed> {
    if layer.cached.is_some() || !layer.primitives.is_empty() {
        return None;
    }
    let own = layer.rounded_clip(scale_factor);
    let Some(bounds) = (layer.bounds * scale_factor)
        .intersection(&clip.bounds)
        .and_then(|bounds| edges.map_or(Some(bounds), |edges| bounds.intersection(&edges)))
    else {
        return Some(Placed {
            bounds: Rectangle::new(clip.bounds.position(), crate::core::Size::ZERO),
            rounded: None,
            images: Vec::new(),
        });
    };

    let mut count = |area: Rectangle| {
        let cuts = area
            .intersection(&bounds)
            .map_or([false; 4], |area| clip.cuts(area));
        for (drawn, cut) in drawn.iter_mut().zip(cuts) {
            *drawn += usize::from(cut);
        }
        cuts.contains(&true)
    };

    let mut rounds = false;
    let mut kept = false;
    for area in layer.quads.areas().chain(layer.overlay_quads.areas()) {
        let area = area * scale_factor;
        rounds |= count(area);
        kept |= own.is_some_and(|own| own.cuts(area).contains(&true));
    }
    // A layer rounds one clip.
    if rounds && kept {
        return None;
    }

    // A picture rounds a pixel that a gradient covers in part before it meets what is below, and
    // the noise makes that show all along an edge.
    let gradients = layer.quads.gradients().iter();
    for gradient in gradients.chain(layer.overlay_quads.gradients()) {
        let gradient = gradient.settled();
        let area = Rectangle::new(
            Point::from(gradient.quad.position),
            crate::core::Size::from(gradient.quad.size),
        ) * scale_factor;
        let cut = |clip: &Clip| clip.cuts(area).contains(&true);
        // WebGL's shader has no room for where the picture starts.
        if cfg!(target_arch = "wasm32")
            || !gradient.fills_whole_pixels(scale_factor)
            || cut(clip)
            || own.as_ref().is_some_and(cut)
        {
            return None;
        }
    }

    let mut images = Vec::new();
    for (index, image) in layer.images.iter().enumerate() {
        let Some(shown) = image.visible_bounds() else {
            continue;
        };
        if count((shown * scale_factor).expand(1.0)) {
            images.push((index, clip.cut(image, scale_factor)?));
        }
    }

    for item in &layer.triangles {
        let (transformation, meshes) = match item {
            triangle::Item::Group {
                transformation,
                meshes,
            } => (*transformation, &**meshes),
            triangle::Item::Cached {
                transformation,
                cache,
            } => (*transformation, cache.batch()),
        };
        if meshes
            .iter()
            .any(|mesh| count(mesh.clip_bounds() * transformation * scale_factor))
        {
            return None;
        }
    }

    // Glyphs are cut by the whole pixels of their own clip, and by the layer's rounded clip
    // in the shader: what reaches the group's edges takes the group's clip.
    let inside = clip.bounds.shrink(1.0);
    for item in &layer.text {
        let reaches = |state: &mut text::State, cut: &dyn Fn(Rectangle) -> bool| {
            state.reaches(item, scale_factor, |ink| {
                ink.intersection(&bounds).is_some_and(cut)
            })
        };
        if !reaches(state, &|ink| !ink.is_within(&inside)) {
            continue;
        }
        // A cached text is not cut by a rounded clip.
        if matches!(item, text::Item::Cached { .. }) {
            return None;
        }
        for (corner, drawn) in drawn.iter_mut().enumerate() {
            *drawn += usize::from(reaches(state, &|ink| clip.cuts(ink)[corner]));
        }
        rounds = true;
        kept |= own.is_some_and(|own| reaches(state, &|ink| own.cuts(ink).contains(&true)));
    }
    if rounds && kept {
        return None;
    }

    // Each corner cuts one thing at most.
    drawn.iter().all(|drawn| *drawn <= 1).then_some(Placed {
        bounds,
        rounded: if rounds { Some(*clip) } else { own },
        images,
    })
}
