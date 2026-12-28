//! Groups drawn into a pixmap of their own (see [`crate::graphics::group`]).
use crate::blend::{blend, compose};
use crate::clip::{Clip, Held};
use crate::core::renderer::Blend;
use crate::core::{Point, Rectangle, Size, Transformation};
use crate::graphics::group::{Homography, Picture, inside};

use std::ops::Range;

/// A pixmap a group draws into, and the mask that clips its layers.
#[derive(Debug)]
pub struct Canvas {
    pub pixmap: tiny_skia::Pixmap,
    pub mask: tiny_skia::Mask,
    /// What `mask` holds.
    pub held: Held,
}

impl Canvas {
    fn new(size: Size<u32>) -> Self {
        let (width, height) = (size.width.max(1), size.height.max(1));
        Self {
            pixmap: tiny_skia::Pixmap::new(width, height).expect("Create group pixmap"),
            mask: tiny_skia::Mask::new(width, height).expect("Create group mask"),
            held: Held::default(),
        }
    }

    fn holds(&self, size: Size<u32>) -> bool {
        self.pixmap.width() >= size.width && self.pixmap.height() >= size.height
    }

    fn is(&self, size: Size<u32>) -> bool {
        self.pixmap.width() == size.width.max(1) && self.pixmap.height() == size.height.max(1)
    }
}

/// The canvases of the groups open at once, reused from frame to frame.
#[derive(Debug, Default)]
pub struct Canvases(Vec<Canvas>);

impl Canvases {
    /// Readies the canvas at `depth` to be exactly `size`.
    pub fn exactly(&mut self, depth: usize, size: Size<u32>) {
        self.ready(depth, size, |canvas| canvas.is(size));
    }

    /// Readies the canvas at `depth` to be at least `size`.
    pub fn at_least(&mut self, depth: usize, size: Size<u32>) {
        self.ready(depth, size, |canvas| canvas.holds(size));
    }

    fn ready(&mut self, depth: usize, size: Size<u32>, fits: impl Fn(&Canvas) -> bool) {
        match self.0.get_mut(depth) {
            Some(canvas) if fits(canvas) => {}
            Some(canvas) => *canvas = Canvas::new(size),
            None => self.0.push(Canvas::new(size)),
        }
    }

    pub fn get_mut(&mut self, depth: usize) -> &mut Canvas {
        &mut self.0[depth]
    }

    /// The canvas at `depth`, and the one below it.
    pub fn pair(&mut self, depth: usize) -> (&Canvas, Option<&mut Canvas>) {
        let (below, above) = self.0.split_at_mut(depth);
        (&above[0], below.last_mut())
    }

    /// Frees every canvas.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// The size of a picture in whole pixels.
pub fn physical_size(picture: &Picture, scale_factor: f32, frame: Size<u32>) -> Size<u32> {
    if picture.full {
        return frame;
    }
    // The size is a whole number of pixels already, but for rounding.
    let pixels = |length: f32| (length * scale_factor - 1.0e-2).ceil().max(1.0) as u32;

    Size::new(pixels(picture.size.width), pixels(picture.size.height))
}

/// Draws a finished picture onto what is below it, within `damage`.
///
/// Under perspective, a browser smooths only the `outline` of what the
/// picture holds, in its lengths, on the pixels below, and takes the colour
/// of a pixel the outline only partly covers from just inside it.
#[allow(clippy::too_many_arguments)]
pub fn composite(
    target: &mut tiny_skia::PixmapMut<'_>,
    mask: &mut Clip<'_>,
    source: tiny_skia::PixmapRef<'_>,
    size: Size<u32>,
    picture: &Picture,
    outline: Option<Rectangle>,
    scale_factor: f32,
    damage: Rectangle,
) {
    let clip = picture.clip * scale_factor;
    let frame = Rectangle::with_size(Size::new(target.width() as f32, target.height() as f32));
    let Some(area) = (picture.area() * scale_factor)
        .expand(1.0)
        .intersection(&clip)
        .and_then(|area| area.intersection(&damage))
        .and_then(|area| area.intersection(&frame))
    else {
        return;
    };

    // Half a pixel decides, as it does for a layer's clip.
    let columns = area.x.round() as usize..(area.x + area.width).round() as usize;
    let rows = area.y.round() as usize..(area.y + area.height).round() as usize;
    let width = target.width() as usize;

    let mask = picture
        .clip_radius
        .map(|radius| mask.rounded(clip, radius * scale_factor, damage).data());

    let aligned = picture
        .aligned(scale_factor)
        .filter(|_| picture.tile.is_none());
    let map = Homography::new(picture.matrix, scale_factor);
    let outline = outline
        .filter(|_| picture.tile.is_none() && picture.blend != Blend::Mask && !map.is_flat())
        .and_then(|outline| {
            let outline = outline * scale_factor;
            Some((outline, Outline::new(outline, &map)?))
        });
    let sampler = match aligned {
        Some((x, y)) => Sampler::Aligned(x, y),
        None => {
            let Some(inverse) = picture
                .matrix
                .within(Transformation::scale(scale_factor))
                .inverse()
            else {
                return;
            };
            Sampler::Projected(
                inverse.to_columns(),
                picture.tile.map(|tile| Tiles {
                    area: tile.area * scale_factor,
                    step: tile.step * scale_factor,
                    size: picture.size * scale_factor,
                }),
                outline.as_ref().map(|(outline, _)| *outline),
            )
        }
    };

    let source = Source {
        data: source.data(),
        stride: source.width() as usize,
        width: size.width.min(source.width()) as i32,
        height: size.height.min(source.height()) as i32,
    };
    let target = target.data_mut();

    if let Some(at) = aligned
        && picture.blend == Blend::Normal
        && outline.is_none()
    {
        put(
            target,
            width,
            columns,
            rows,
            &source,
            at,
            picture.opacity,
            mask,
        );
        return;
    }

    for y in rows {
        for x in columns.clone() {
            let at = y * width + x;
            let mut opacity = picture.opacity;
            if let Some(mask) = mask {
                opacity *= f32::from(mask[at]) / 255.0;
            }
            if let Some((_, sides)) = &outline {
                opacity *= sides.coverage(x as f32 + 0.5, y as f32 + 0.5);
            }
            if picture.blend == Blend::Mask {
                // Outside a rounded clip, nothing is masked.
                let color = sampler.sample(&source, x, y);
                if color[3] >= 255.0 && picture.opacity >= 1.0 {
                    continue;
                }
                let covered = mask.map_or(1.0, |mask| f32::from(mask[at]) / 255.0);
                let keep = 1.0 - covered * (1.0 - color[3] / 255.0 * picture.opacity);
                for value in &mut target[at * 4..at * 4 + 4] {
                    *value = crate::filter::round(f32::from(*value) * keep) as u8;
                }
                continue;
            }
            if opacity <= 0.0 {
                continue;
            }
            let color = sampler.sample(&source, x, y);
            if color[3] > 0.0 {
                let target = &mut target[at * 4..at * 4 + 4];
                let color = color.map(|c| c * opacity);
                match picture.blend {
                    Blend::Normal => over(target, color),
                    mode if mode.composes() => compose(target, color, mode),
                    mode => blend(target, color, mode),
                }
            }
        }
    }
}

/// Puts a picture whose corner lands at `left` and `top` over the pixels in `columns` and
/// `rows`, where `mask` lets it through.
fn put(
    target: &mut [u8],
    width: usize,
    columns: Range<usize>,
    rows: Range<usize>,
    source: &Source<'_>,
    (left, top): (i32, i32),
    opacity: f32,
    mask: Option<&[u8]>,
) {
    let within = |range: Range<usize>, from: i32, length: i32| {
        let start = range.start.max(from.max(0) as usize);
        let end = range.end.min((from + length).max(0) as usize);
        start..end.max(start)
    };
    let columns = within(columns, left, source.width);
    if columns.is_empty() {
        return;
    }

    for y in within(rows, top, source.height) {
        let from =
            (y as i32 - top) as usize * source.stride + (columns.start as i32 - left) as usize;
        let at = y * width + columns.start;
        let pixels = source.data[from * 4..][..columns.len() * 4].chunks_exact(4);
        let target = target[at * 4..][..columns.len() * 4].chunks_exact_mut(4);

        for (x, (pixel, out)) in pixels.zip(target).enumerate() {
            let opacity = match mask {
                Some(mask) => opacity * (f32::from(mask[at + x]) / 255.0),
                None => opacity,
            };
            if pixel[3] == 0 || opacity <= 0.0 {
                continue;
            }
            if pixel[3] == 255 && opacity == 1.0 {
                out.copy_from_slice(pixel);
                continue;
            }
            over(
                out,
                [pixel[0], pixel[1], pixel[2], pixel[3]].map(|c| f32::from(c) * opacity),
            );
        }
    }
}

/// A repeated picture, in its own pixels.
pub struct Tiles {
    area: Rectangle,
    step: Size,
    size: Size,
}

pub enum Sampler {
    Aligned(i32, i32),
    Projected([f32; 16], Option<Tiles>, Option<Rectangle>),
}

impl Sampler {
    pub fn sample(&self, source: &Source<'_>, x: usize, y: usize) -> [f32; 4] {
        match self {
            Self::Aligned(left, top) => source.pixel(x as i32 - left, y as i32 - top),
            Self::Projected(m, tiles, outline) => source.projected(
                m,
                x as f32 + 0.5,
                y as f32 + 0.5,
                tiles.as_ref(),
                outline.as_ref(),
            ),
        }
    }
}

pub struct Source<'a> {
    data: &'a [u8],
    stride: usize,
    width: i32,
    height: i32,
}

impl<'a> Source<'a> {
    pub fn new(pixmap: tiny_skia::PixmapRef<'a>) -> Self {
        Self {
            data: pixmap.data(),
            stride: pixmap.width() as usize,
            width: pixmap.width() as i32,
            height: pixmap.height() as i32,
        }
    }

    /// Copies `width` pixels from `(left, y)` to `skip` pixels into `row`, if it has them all.
    pub fn copy(&self, row: &mut [u8], skip: usize, width: usize, left: i32, y: i32) -> bool {
        if left < 0 || y < 0 || y >= self.height || left as usize + width > self.width as usize {
            return false;
        }
        let from = (y as usize * self.stride + left as usize) * 4;
        row[skip * 4..(skip + width) * 4].copy_from_slice(&self.data[from..from + width * 4]);
        true
    }

    /// The pixel at a place, clear outside the picture.
    fn pixel(&self, x: i32, y: i32) -> [f32; 4] {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return [0.0; 4];
        }
        let at = (y as usize * self.stride + x as usize) * 4;
        let [r, g, b, a] = self.data[at..at + 4] else {
            return [0.0; 4];
        };
        [r, g, b, a].map(f32::from)
    }

    /// The colour the inverse of a picture's matrix finds for a point below.
    fn projected(
        &self,
        m: &[f32; 16],
        x: f32,
        y: f32,
        tiles: Option<&Tiles>,
        outline: Option<&Rectangle>,
    ) -> [f32; 4] {
        let w = m[3] * x + m[7] * y + m[15];
        if w <= 1.0e-6 {
            return [0.0; 4];
        }
        let mut u = (m[0] * x + m[4] * y + m[12]) / w;
        let mut v = (m[1] * x + m[5] * y + m[13]) / w;
        if let Some(tiles) = tiles {
            if !tiles.area.contains(Point::new(u, v)) {
                return [0.0; 4];
            }
            u = u.rem_euclid(tiles.step.width);
            v = v.rem_euclid(tiles.step.height);
            if u >= tiles.size.width || v >= tiles.size.height {
                return [0.0; 4];
            }
            // A tile's edge does not fade into the next one.
            u = u.clamp(0.5, (self.width as f32 - 0.5).max(0.5));
            v = v.clamp(0.5, (self.height as f32 - 0.5).max(0.5));
        }
        if let Some(outline) = outline {
            u = inside(u, outline.x, outline.width, 0.0);
            v = inside(v, outline.y, outline.height, 0.0);
        }
        let (u, v) = (u - 0.5, v - 0.5);
        if !(u > -1.0 && v > -1.0 && u < self.width as f32 && v < self.height as f32) {
            return [0.0; 4];
        }
        let (left, top) = (u.floor(), v.floor());
        let (right, bottom) = (u - left, v - top);
        let (left, top) = (left as i32, top as i32);

        let mut color = [0.0; 4];
        for (dx, dy, weight) in [
            (0, 0, (1.0 - right) * (1.0 - bottom)),
            (1, 0, right * (1.0 - bottom)),
            (0, 1, (1.0 - right) * bottom),
            (1, 1, right * bottom),
        ] {
            if weight > 0.0 {
                let pixel = self.pixel(left + dx, top + dy);
                for (sum, value) in color.iter_mut().zip(pixel) {
                    *sum += value * weight;
                }
            }
        }
        color
    }
}

/// Premultiplied source over.
pub fn over(target: &mut [u8], color: [f32; 4]) {
    let keep = 1.0 - color[3] / 255.0;
    for (out, value) in target.iter_mut().zip(color) {
        *out = crate::filter::round(value + f32::from(*out) * keep).min(255.0) as u8;
    }
}

/// Where a rectangle lands through a map with perspective, as the four
/// lines it lands between.
pub struct Outline([[f32; 3]; 4]);

impl Outline {
    pub fn new(rectangle: Rectangle, map: &Homography) -> Option<Self> {
        map.sides(rectangle).map(Self)
    }

    /// How much of a pixel centred at `(x, y)` is inside, smoothed over a
    /// pixel across each line.
    pub fn coverage(&self, x: f32, y: f32) -> f32 {
        self.0
            .iter()
            .map(|[a, b, c]| (0.5 - (a * x + b * y + c)).clamp(0.0, 1.0))
            .product()
    }
}
