//! Glass: what is below it, filtered, in its own shape (see [`crate::graphics::group::glass`]).
use crate::backdrop::{Pixel, channels};
use crate::clip::Clip;
use crate::core::{Rectangle, Size, Transformation};
use crate::graphics::filter;
use crate::graphics::group::{Homography, Picture, Seen};
use crate::group::{Canvases, Sampler, Source, physical_size};

/// Draws glass onto the innermost of the groups `around` it, outermost first, or onto `frame`,
/// within `damage`.
pub fn draw(
    canvases: &mut Canvases,
    frame: &mut tiny_skia::PixmapMut<'_>,
    frame_clip: &mut Clip<'_>,
    picture: &Picture,
    around: &[Option<&Picture>],
    scale_factor: f32,
    damage: Rectangle,
) {
    let whole = Size::new(frame.width(), frame.height());
    let size = physical_size(picture, scale_factor, whole);
    let Some(filtered) = behind(canvases, frame, picture, around, scale_factor, size) else {
        return;
    };

    match around.len().checked_sub(1) {
        Some(depth) => {
            let canvas = canvases.get_mut(depth);
            let mut clip = Clip::new(&mut canvas.mask, &mut canvas.held);
            let target = &mut canvas.pixmap.as_mut();
            put(
                target,
                &mut clip,
                picture,
                &filtered,
                size,
                scale_factor,
                damage,
            );
        }
        None => put(
            frame,
            frame_clip,
            picture,
            &filtered,
            size,
            scale_factor,
            damage,
        ),
    }
}

/// What the glass sees, filtered. Past its edges, a filter finds the edge pixels repeated, as
/// in a browser.
fn behind(
    canvases: &mut Canvases,
    frame: &tiny_skia::PixmapMut<'_>,
    picture: &Picture,
    around: &[Option<&Picture>],
    scale_factor: f32,
    size: Size<u32>,
) -> Option<Vec<Pixel>> {
    let (width, height) = (size.width as usize, size.height as usize);
    let reach = (filter::reach(&picture.filters) * scale_factor).ceil();
    let pad = reach.clamp(0.0, 4096.0) as usize + 1;
    let stride = width + 2 * pad;
    let mut pixmap = tiny_skia::Pixmap::new(
        u32::try_from(stride).ok()?,
        u32::try_from(height + 2 * pad).ok()?,
    )?;

    for (above, seen) in picture.sees(around).iter().enumerate() {
        let source = match seen.group {
            Some(group) => canvases.get_mut(group).pixmap.as_ref(),
            None => frame.as_ref(),
        };
        let rows = pixmap.data_mut().chunks_exact_mut(stride * 4);
        let rows = rows.skip(pad).take(height);
        look(rows, width, pad, source, seen, above > 0, scale_factor);
    }

    let data = pixmap.data_mut();
    for row in data.chunks_exact_mut(stride * 4).skip(pad).take(height) {
        let (first, last) = (pad * 4, (pad + width - 1) * 4);
        for x in 0..pad {
            row.copy_within(first..first + 4, x * 4);
            row.copy_within(last..last + 4, (pad + width + x) * 4);
        }
    }
    let line = stride * 4;
    for y in 0..pad {
        data.copy_within(pad * line..(pad + 1) * line, y * line);
        let last = (pad + height - 1) * line;
        data.copy_within(last..last + line, (pad + height + y) * line);
    }

    let padded = Size::new(pixmap.width(), pixmap.height());
    crate::filter::apply(&mut pixmap, padded, &picture.filters, scale_factor, None);

    let mut out = Vec::new();
    out.try_reserve_exact(width * height).ok()?;
    for row in pixmap.pixels().chunks_exact(stride).skip(pad).take(height) {
        out.extend(row[pad..pad + width].iter().copied().map(channels));
    }
    Some(out)
}

/// Puts one target the glass sees on those below it.
fn look<'a>(
    rows: impl Iterator<Item = &'a mut [u8]>,
    width: usize,
    pad: usize,
    source: tiny_skia::PixmapRef<'_>,
    seen: &Seen,
    over: bool,
    scale_factor: f32,
) {
    let source = Source::new(source);
    let clip = seen.clip.map(|(matrix, clip, radii)| {
        (
            Homography::new(matrix, scale_factor),
            Shape::new(clip * scale_factor, radii.map(|r| r * scale_factor)),
        )
    });
    let moved = crate::graphics::group::whole_pixels(seen.matrix, scale_factor);
    let sampler = match moved {
        Some((x, y)) => Sampler::Aligned(-x, -y),
        None => {
            let pixels = Transformation::scale(scale_factor);
            Sampler::Projected(seen.matrix.within(pixels).to_columns(), None, None)
        }
    };

    for (y, row) in rows.enumerate() {
        if let (Some((left, top)), false) = (moved, over)
            && source.copy(row, pad, width, left, top + y as i32)
        {
            continue;
        }
        for (x, out) in row[pad * 4..].chunks_exact_mut(4).take(width).enumerate() {
            let covered = clip.as_ref().map_or(1.0, |(map, shape)| {
                map.map([x as f32 + 0.5, y as f32 + 0.5])
                    .map_or(0.0, |[x, y]| shape.coverage(x, y))
            });
            if covered <= 0.0 {
                continue;
            }
            let color = sampler.sample(&source, x, y).map(|value| value * covered);
            crate::group::over(out, color);
        }
    }
}

/// Puts the filtered pixels where the glass is, over what is there.
fn put(
    target: &mut tiny_skia::PixmapMut<'_>,
    clip: &mut Clip<'_>,
    picture: &Picture,
    filtered: &[Pixel],
    size: Size<u32>,
    scale_factor: f32,
    damage: Rectangle,
) {
    let Some(glass) = &picture.glass else { return };
    let whole = Rectangle::with_size(Size::new(target.width() as f32, target.height() as f32));
    let corner = crate::graphics::group::whole_pixels(picture.matrix, scale_factor);
    let Some((left, top)) = corner.map(|(x, y)| (x as f32, y as f32)) else {
        return;
    };
    let covers = Rectangle {
        x: left,
        y: top,
        width: size.width as f32,
        height: size.height as f32,
    };
    let bounds = picture.clip * scale_factor;
    let Some(area) = covers
        .intersection(&bounds)
        .and_then(|area| area.intersection(&damage))
        .and_then(|area| area.intersection(&whole))
    else {
        return;
    };
    let Some(mut shape) = tiny_skia::Mask::new(size.width, size.height) else {
        return;
    };
    let within = glass.bounds * scale_factor;
    let most = (within.width.min(within.height) / 2.0).max(0.0);
    let radii = glass.radii.map(|r| (r * scale_factor).clamp(0.0, most));
    shape.fill_path(
        &crate::curve::fine(
            &crate::engine::rounded_rectangle(within, radii),
            tiny_skia::Transform::identity(),
        ),
        tiny_skia::FillRule::Winding,
        true,
        tiny_skia::Transform::identity(),
    );

    let stride = target.width() as usize;
    let mask = match picture.clip_radius {
        Some(radius) => clip.rounded(bounds, radius * scale_factor, damage),
        None => clip.rectangle(area),
    };
    let mask = mask.data();
    let target = target.data_mut();
    let width = size.width as usize;
    let columns = area.x.floor() as usize..(area.x + area.width).ceil() as usize;
    for y in area.y.floor() as usize..(area.y + area.height).ceil() as usize {
        for x in columns.clone() {
            let at = y * stride + x;
            let from = (y - top as usize) * width + x - left as usize;
            let weight = f32::from(shape.data()[from]) * f32::from(mask[at]) / (255.0 * 255.0);
            if weight > 0.0 {
                let color = filtered[from].map(|value| value * weight);
                crate::group::over(&mut target[at * 4..][..4], color);
            }
        }
    }
}

/// A rounded rectangle, in pixels.
struct Shape {
    bounds: Rectangle,
    /// Clockwise from the top left.
    radii: [f32; 4],
}

impl Shape {
    fn new(bounds: Rectangle, radii: [f32; 4]) -> Self {
        let most = (bounds.width.min(bounds.height) / 2.0).max(0.0);
        Self {
            bounds,
            radii: radii.map(|radius| radius.clamp(0.0, most)),
        }
    }

    /// How much of a pixel centred at `(x, y)` is inside, as the GPU cuts a picture.
    fn coverage(&self, x: f32, y: f32) -> f32 {
        let (half_width, half_height) = (self.bounds.width / 2.0, self.bounds.height / 2.0);
        let (x, y) = (
            x - self.bounds.x - half_width,
            y - self.bounds.y - half_height,
        );
        let [top_left, top_right, bottom_right, bottom_left] = self.radii;
        let radius = match (x < 0.0, y < 0.0) {
            (true, true) => top_left,
            (false, true) => top_right,
            (false, false) => bottom_right,
            (true, false) => bottom_left,
        };
        let (x, y) = (
            x.abs() - half_width + radius,
            y.abs() - half_height + radius,
        );
        let distance = x.max(y).min(0.0) + x.max(0.0).hypot(y.max(0.0)) - radius;
        (0.5 - distance).clamp(0.0, 1.0)
    }
}
