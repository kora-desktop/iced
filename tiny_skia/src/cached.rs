//! Content drawn once into a pixmap, then drawn again wherever it has moved
//! (see [`Renderer::draw_cached`](crate::core::Renderer::draw_cached)).
//!
//! A capture only records what was drawn: nothing is rasterized until a frame draws the
//! capture, so content that is captured and never moves costs a copy of its layers.
use crate::core::border::Radius;
use crate::core::{Color, Rectangle, Size, Transformation};
use crate::engine::Engine;
use crate::graphics::cached::{self, Take};
use crate::graphics::opacity::Groups;
use crate::graphics::text::cosmic_text::Buffer;
use crate::graphics::text::{Editor, Paragraph, Text};
use crate::group::Canvases;
use crate::layer::{Item, Layer, Stack};

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// Captured content, placed on a frame.
#[derive(Debug, Clone)]
pub struct Cached {
    /// Held by the [`Store`] while a frame draws it. The layers of past frames, kept to
    /// compare the next with, do not keep its pixels.
    pub content: Weak<Content>,
    /// Where the captured bounds land, in logical pixels of the frame.
    pub target: Rectangle,
    pub opacity: f32,
}

impl Cached {
    /// Everywhere it can draw: its edges are smoothed over the pixels they touch.
    pub fn area(&self) -> Rectangle {
        cached::reach(self.target)
    }
}

impl PartialEq for Cached {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.content, &other.content)
            && self.target == other.target
            && self.opacity == other.opacity
    }
}

/// What was drawn in some bounds, as layers until it is first needed and as pixels after.
pub struct Content {
    /// The captured bounds, in the logical pixels the layers are in.
    bounds: Rectangle,
    state: Mutex<State>,
}

enum State {
    Recorded(Box<Recorded>),
    Drawn(Picture),
    /// Too large for a pixmap, or empty.
    Nothing,
}

struct Recorded {
    layers: Vec<Layer>,
    groups: Groups,
    /// Text and captures are recorded by weak references; this keeps what they point at.
    _pinned: Vec<Pinned>,
}

/// What is kept alive for a capture, which may be drawn after its widget is gone.
#[allow(dead_code)]
enum Pinned {
    Paragraph(Paragraph),
    Editor(Editor),
    Buffer(Arc<Buffer>),
    Cached(Arc<Content>),
}

impl Pinned {
    fn new(text: &mut Text) -> Option<Self> {
        match text {
            Text::Paragraph { paragraph, .. } => paragraph.upgrade().map(Self::Paragraph),
            Text::Editor { editor, .. } => {
                let visible = editor.visible()?;
                *editor = visible.downgrade();
                Some(Self::Editor(visible))
            }
            Text::Raw { raw, .. } => raw.buffer.upgrade().map(Self::Buffer),
            Text::Cached { .. } => None,
        }
    }
}

struct Picture {
    pixmap: tiny_skia::Pixmap,
    /// What the pixmap covers, in physical pixels at `scale_factor`.
    area: Rectangle,
    scale_factor: f32,
    /// Whether every pixel is opaque.
    opaque: bool,
}

impl fmt::Debug for Content {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Content")
            .field("bounds", &self.bounds)
            .finish_non_exhaustive()
    }
}

impl Content {
    /// Captures what `layers` draw in `bounds`.
    fn new(bounds: Rectangle, mut layers: Vec<Layer>, groups: Groups) -> Self {
        let pinned = layers
            .iter_mut()
            .flat_map(|layer| {
                let text = layer.text.iter_mut().flat_map(Item::make_mut);
                let cached = layer.cached.iter();
                text.filter_map(Pinned::new)
                    .chain(cached.filter_map(|cached| cached.content.upgrade().map(Pinned::Cached)))
            })
            .collect();

        Self {
            bounds,
            state: Mutex::new(State::Recorded(Box::new(Recorded {
                layers,
                groups,
                _pinned: pinned,
            }))),
        }
    }

    /// Rasterizes the content for `scale_factor`, unless it is already.
    fn rasterize(&self, engine: &mut Engine, scale_factor: f32) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let State::Recorded(recorded) = &mut *state else {
            return;
        };
        for layer in &mut recorded.layers {
            layer.measure(&mut engine.text_cache(), scale_factor);
        }
        rasterize(engine, &recorded.layers, scale_factor);

        *state = picture(engine, recorded, self.bounds, scale_factor)
            .map_or(State::Nothing, State::Drawn);
    }
}

/// Rasterizes every capture that `layers` draw, so drawing them only copies pixels.
pub fn rasterize(engine: &mut Engine, layers: &[Layer], scale_factor: f32) {
    for layer in layers {
        if let Some(cached) = &layer.cached
            && layer.bounds.intersects(&cached.area())
            && let Some(content) = cached.content.upgrade()
        {
            content.rasterize(engine, scale_factor);
        }
    }
}

fn picture(
    engine: &mut Engine,
    recorded: &Recorded,
    bounds: Rectangle,
    scale_factor: f32,
) -> Option<Picture> {
    let area = cached::pixels(bounds, scale_factor);
    let (right, bottom) = (area.x + area.width, area.y + area.height);
    if area.width < 1.0 || area.height < 1.0 {
        return None;
    }

    let mut pixmap = tiny_skia::Pixmap::new(right as u32, bottom as u32)?;
    let mut mask = tiny_skia::Mask::new(right as u32, bottom as u32)?;
    crate::draw_layers(
        engine,
        &mut Canvases::default(),
        &recorded.layers,
        &recorded.groups,
        &mut pixmap.as_mut(),
        &mut mask,
        scale_factor,
        &[Rectangle::with_size(Size::new(
            right / scale_factor,
            bottom / scale_factor,
        ))],
        Color::TRANSPARENT,
    );

    if area.x > 0.0 || area.y > 0.0 {
        pixmap = pixmap.clone_rect(tiny_skia::IntRect::from_xywh(
            area.x as i32,
            area.y as i32,
            area.width as u32,
            area.height as u32,
        )?)?;
    }

    Some(Picture {
        opaque: pixmap.pixels().iter().all(|pixel| pixel.alpha() == 255),
        pixmap,
        area,
        scale_factor,
    })
}

/// Draws `cached` onto `pixels`, within `clip` and through `mask` if there is one.
pub fn draw(
    pixels: &mut tiny_skia::PixmapMut<'_>,
    cached: &Cached,
    scale_factor: f32,
    clip: Rectangle,
    mask: Option<&tiny_skia::Mask>,
) {
    let Some(content) = cached.content.upgrade() else {
        return;
    };
    let state = content.state.lock().unwrap_or_else(PoisonError::into_inner);
    let State::Drawn(picture) = &*state else {
        return;
    };
    let (source_width, source_height) = (picture.pixmap.width(), picture.pixmap.height());
    let land = cached::land(
        picture.area,
        picture.scale_factor,
        content.bounds,
        cached.target,
        scale_factor,
    );

    // Half a pixel decides, as it does for a layer's clip.
    let within = |start: f32, length: f32, size: u32| {
        let edge = |at: f32| at.round().clamp(0.0, size as f32) as usize;
        edge(start)..edge(start + length)
    };
    let columns = taps(
        (land.x, land.width),
        source_width,
        within(clip.x, clip.width, pixels.width()),
    );
    let rows = taps(
        (land.y, land.height),
        source_height,
        within(clip.y, clip.height, pixels.height()),
    );
    let (Some(first), Some(last)) = (columns.first(), columns.last()) else {
        return;
    };

    let stride = pixels.width() as usize;
    let source_stride = source_width as usize * 4;
    let opacity = (cached.opacity.clamp(0.0, 1.0) * 256.0).round() as u32;
    let copied = columns.iter().all(|tap| tap.part == 0 && tap.cover == 256)
        && last.source - first.source == last.pixel - first.pixel
        && opacity == 256
        && mask.is_none();
    let source = picture.pixmap.data();
    let target = pixels.data_mut();

    if copied && rows.iter().all(|tap| tap.part == 0 && tap.cover == 256) {
        for row in &rows {
            let from = &source[row.source * source_stride..][..source_stride]
                [first.source * 4..(last.source + 1) * 4];
            let to = &mut target[(row.pixel * stride + first.pixel) * 4..][..from.len()];
            if picture.opaque {
                to.copy_from_slice(from);
            } else {
                for (to, from) in to.chunks_exact_mut(4).zip(from.chunks_exact(4)) {
                    if from[3] > 0 {
                        over(to, [from[0], from[1], from[2], from[3]].map(u32::from));
                    }
                }
            }
        }
        return;
    }

    // Two source rows, each with its columns sampled; a row below mostly reuses one.
    let mut sampled: [(Option<usize>, Vec<[u16; 4]>); 2] = Default::default();
    for row in &rows {
        let next = (row.source + 1).min(source_height as usize - 1);
        if sampled[1].0 == Some(row.source) {
            sampled.swap(0, 1);
        }
        for (at, (held, line)) in [row.source, next].into_iter().zip(&mut sampled) {
            if *held != Some(at) {
                *held = Some(at);
                sample(
                    &source[at * source_stride..][..source_stride],
                    &columns,
                    line,
                );
            }
        }

        let part = u32::from(row.part);
        let opacity = opacity * u32::from(row.cover);
        for ((column, above), below) in columns.iter().zip(&sampled[0].1).zip(&sampled[1].1) {
            let at = row.pixel * stride + column.pixel;
            let mut cover = (opacity * u32::from(column.cover)) >> 16;
            if let Some(mask) = mask {
                cover = (cover * u32::from(mask.data()[at]) + 127) / 255;
            }
            if cover == 0 {
                continue;
            }
            let mut color = [0; 4];
            for ((out, above), below) in color.iter_mut().zip(above).zip(below) {
                let mixed = u32::from(*above) * (256 - part) + u32::from(*below) * part;
                *out = (((mixed + (1 << 15)) >> 16) * cover + 128) >> 8;
            }
            if color[3] > 0 {
                over(&mut target[at * 4..at * 4 + 4], color);
            }
        }
    }
}

/// How one column or row of the frame samples the source.
#[derive(Debug, Clone, Copy)]
struct Tap {
    pixel: usize,
    /// The first of the two source pixels it lies between.
    source: usize,
    /// How far it is towards the second, of 256.
    part: u16,
    /// How much of the pixel is covered, of 256.
    cover: u16,
}

/// The taps of the pixels in `within` that a source of `size` pixels covers when it lands
/// at `start`, `length` long.
fn taps((start, length): (f32, f32), size: u32, within: std::ops::Range<usize>) -> Vec<Tap> {
    if length.is_nan() || length <= 0.0 || size == 0 {
        return Vec::new();
    }
    let end = start + length;
    let from = within.start.max(start.floor().max(0.0) as usize);
    let to = within.end.min(end.ceil().max(0.0) as usize);

    (from..to)
        .map(|pixel| {
            let at = pixel as f32;
            let place = ((at + 0.5 - start) * size as f32 / length - 0.5)
                .clamp(0.0, size.saturating_sub(1) as f32);
            let cover = (at + 1.0).min(end) - at.max(start);
            // Rounded to a 256th first, so a whole place is not read as just short of it.
            let place = (place * 256.0).round() as usize;
            Tap {
                pixel,
                source: place / 256,
                part: (place % 256) as u16,
                cover: (cover.clamp(0.0, 1.0) * 256.0).round() as u16,
            }
        })
        .collect()
}

/// Samples one source row at each column, as 256ths.
fn sample(source: &[u8], columns: &[Tap], line: &mut Vec<[u16; 4]>) {
    line.clear();
    line.extend(columns.iter().map(|tap| {
        let first = &source[tap.source * 4..tap.source * 4 + 4];
        let second = match source.get(tap.source * 4 + 4..tap.source * 4 + 8) {
            Some(second) => second,
            None => first,
        };
        let mut color = [0; 4];
        for ((out, first), second) in color.iter_mut().zip(first).zip(second) {
            *out = u16::from(*first) * (256 - tap.part) + u16::from(*second) * tap.part;
        }
        color
    }));
}

/// Premultiplied source over.
#[inline]
fn over(target: &mut [u8], color: [u32; 4]) {
    let keep = 255 - color[3].min(255);
    for (out, value) in target.iter_mut().zip(color) {
        let below = u32::from(*out) * keep + 128;
        *out = (value + ((below + (below >> 8)) >> 8)).min(255) as u8;
    }
}

/// The captures of a renderer, by key.
#[derive(Debug, Default)]
pub struct Store {
    kept: HashMap<u64, Kept>,
    /// What this frame drew before it captured something else under the same key.
    replaced: Vec<Arc<Content>>,
    open: Vec<Open>,
    live: cached::Live,
}

#[derive(Debug)]
struct Kept {
    content: Arc<Content>,
    /// Whether this frame captured, drew or kept it.
    used: bool,
}

/// A capture being recorded.
#[derive(Debug)]
pub struct Open {
    pub key: u64,
    /// Where the bounds land on the frame.
    pub target: Rectangle,
    pub take: Take,
    pub record: Record,
    /// Whether the content blurs what is under it.
    pub blurs: bool,
}

/// Where a capture is recorded.
#[derive(Debug)]
pub enum Record {
    /// Drawn on the frame as usual, from this layer on; the capture copies the layers.
    /// The clip is the one it started in, which does not cut the capture.
    Placed {
        start: usize,
        area: Rectangle,
        clip: (Rectangle, Option<(Rectangle, Radius)>),
    },
    /// Drawn apart from the frame, whole and unscaled.
    Apart { area: Rectangle, frame: Frame },
    /// Only drawn on the frame.
    Live,
}

/// What a renderer had recorded when it set the frame aside to record a capture.
#[derive(Debug, Default)]
pub struct Frame {
    pub layers: Stack,
    pub groups: Groups,
    pub pending_backdrop: bool,
    pub backdrop_layers: Vec<bool>,
}

impl Store {
    pub fn start(&mut self, open: Open) {
        self.open.push(open);
    }

    /// Ends the capture started last, and says whether its content is on the frame.
    pub fn end(&mut self) -> Option<(Open, bool)> {
        let open = self.open.pop()?;
        let drawn = self.live.end(open.key, open.target, open.take, open.blurs);
        if matches!(open.record, Record::Live) {
            let _ = self.get(open.key);
        }
        Some((open, drawn))
    }

    /// How to take the content of `key`; see [`cached::Live::take`].
    pub fn take(&mut self, key: u64, target: Rectangle, apart: Option<Transformation>) -> Take {
        self.live.take(key, target, apart)
    }

    /// Notes that what is drawn now blurs what is under it.
    pub fn blurs(&mut self) {
        for open in &mut self.open {
            open.blurs = true;
        }
    }

    pub fn keep(&mut self, key: u64, bounds: Rectangle, layers: Vec<Layer>, groups: Groups) {
        let content = Arc::new(Content::new(bounds, layers, groups));
        let kept = Kept {
            content,
            used: true,
        };
        if let Some(replaced) = self.kept.insert(key, kept)
            && replaced.used
        {
            self.replaced.push(replaced.content);
        }
    }

    /// Keeps the capture of `key`, if there is one, for another frame.
    pub fn keep_alive(&mut self, key: u64) -> bool {
        self.live.keep(key);
        self.kept.get_mut(&key).is_some_and(|kept| {
            kept.used = true;
            true
        })
    }

    pub fn contains(&self, key: u64) -> bool {
        self.kept.contains_key(&key) && !self.live.contains(key)
    }

    pub fn get(&mut self, key: u64) -> Option<Weak<Content>> {
        let kept = self.kept.get_mut(&key)?;
        kept.used = true;
        Some(Arc::downgrade(&kept.content))
    }

    /// Frees what the frame, now complete, did not use. No other may follow it for long.
    pub fn trim(&mut self) {
        self.kept.retain(|_, kept| kept.used);
    }

    /// Starts a new frame, and frees what the last one did not use.
    pub fn next_frame(&mut self) {
        self.open.clear();
        self.replaced.clear();
        self.live.next_frame();
        self.kept
            .retain(|_, kept| std::mem::replace(&mut kept.used, false));
    }
}

#[cfg(test)]
#[path = "cached_tests.rs"]
mod tests;
