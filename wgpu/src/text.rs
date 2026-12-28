use crate::core::{Rectangle, Size, Transformation};
use crate::graphics::cache;
use crate::graphics::color;
use crate::graphics::text::cache::{self as text_cache, Cache as BufferCache};
use crate::graphics::text::{
    Editor, Paragraph, Version, anchored, font_system, opened, placed, to_color,
};
use crate::places::Places;

use rustc_hash::FxHashMap;
use std::collections::hash_map;
use std::sync::atomic::{self, AtomicU64};
use std::sync::{self, Arc, RwLock};

pub use crate::graphics::Text;

const COLOR_MODE: cryoglyph::ColorMode = if color::GAMMA_CORRECTION {
    cryoglyph::ColorMode::Accurate
} else {
    cryoglyph::ColorMode::Web
};

pub type Batch = Vec<Item>;

#[derive(Debug, Clone)]
pub enum Item {
    Group {
        transformation: Transformation,
        text: Vec<Text>,
    },
    Cached {
        transformation: Transformation,
        cache: Cache,
    },
}

impl Item {
    /// Its texts, and the transformation they are all drawn under.
    pub fn texts(&self) -> (Transformation, &[Text]) {
        match self {
            Self::Group {
                transformation,
                text,
            } => (*transformation, text),
            Self::Cached {
                transformation,
                cache,
            } => (*transformation, cache.text()),
        }
    }

    /// Around the text this item lays out, measured with `cache`.
    #[cfg(feature = "css")]
    pub fn bounds(&self, cache: &mut BufferCache) -> Option<Rectangle> {
        let (transformation, text) = self.texts();
        text.iter()
            .filter_map(|text| text.laid_out(cache))
            .map(|bounds| bounds * transformation)
            .reduce(|a, b| a.union(&b))
    }
}

#[derive(Debug, Clone)]
pub struct Cache {
    id: Id,
    group: cache::Group,
    text: Arc<[Text]>,
    version: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id(u64);

impl Cache {
    pub fn new(group: cache::Group, text: Vec<Text>) -> Option<Self> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);

        if text.is_empty() {
            return None;
        }

        Some(Self {
            id: Id(NEXT_ID.fetch_add(1, atomic::Ordering::Relaxed)),
            group,
            text: Arc::from(text),
            version: 0,
        })
    }

    /// Whether `other` is this cache with the same text.
    pub fn same(&self, other: &Self) -> bool {
        self.id == other.id && self.version == other.version
    }

    pub fn text(&self) -> &[Text] {
        &self.text
    }

    pub fn update(&mut self, text: Vec<Text>) {
        if self.text.is_empty() && text.is_empty() {
            return;
        }

        self.text = Arc::from(text);
        self.version += 1;
    }
}

struct Upload {
    renderer: cryoglyph::TextRenderer,
    buffer_cache: BufferCache,
    transformation: Transformation,
    /// What of the frame it was prepared for, in physical pixels: glyphs past it are left out.
    seen: Rectangle,
    version: usize,
    group_version: usize,
    text: sync::Weak<[Text]>,
    _atlas: sync::Weak<()>,
}

#[derive(Default)]
pub struct Storage {
    groups: FxHashMap<cache::Group, Group>,
    /// By the texts and which of their places it is for: each needs vertices of its own.
    uploads: FxHashMap<(Id, usize), Upload>,
    /// By the transformation of the texts and the bounds of their layer.
    places: Places<Id, (Transformation, Rectangle)>,
}

struct Group {
    atlas: cryoglyph::TextAtlas,
    version: usize,
    should_trim: bool,
    handle: Arc<()>, // Keeps track of active uploads
}

impl Storage {
    fn get(
        &self,
        cache: &Cache,
        at: (Transformation, Rectangle),
    ) -> Option<(&cryoglyph::TextAtlas, &Upload)> {
        if cache.text.is_empty() {
            return None;
        }

        let place = self.places.find(cache.id, at)?;
        self.groups
            .get(&cache.group)
            .map(|group| &group.atlas)
            .zip(self.uploads.get(&(cache.id, place)))
    }

    fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        viewport: &cryoglyph::Viewport,
        encoder: &mut wgpu::CommandEncoder,
        format: wgpu::TextureFormat,
        state: &cryoglyph::Cache,
        cache: &Cache,
        at: (Transformation, Rectangle),
        new_transformation: Transformation,
        bounds: Rectangle,
    ) -> Result<(), cryoglyph::PrepareError> {
        let place = self.places.add(cache.id, at);
        let frame = viewport.resolution();
        let frame = Rectangle::with_size(Size::new(frame.width as f32, frame.height as f32));
        let seen = bounds.intersection(&frame).unwrap_or_default();
        let group_count = self.groups.len();
        let mut result = Ok(());

        let group = self.groups.entry(cache.group).or_insert_with(|| {
            log::debug!(
                "New text atlas: {:?} (total: {})",
                cache.group,
                group_count + 1
            );

            Group {
                atlas: cryoglyph::TextAtlas::with_color_mode(
                    device, queue, state, format, COLOR_MODE,
                ),
                version: 0,
                should_trim: false,
                handle: Arc::new(()),
            }
        });

        match self.uploads.entry((cache.id, place)) {
            hash_map::Entry::Occupied(entry) => {
                let upload = entry.into_mut();

                if upload.version != cache.version
                    || upload.group_version != group.version
                    || upload.transformation != new_transformation
                    || !seen.is_within(&upload.seen)
                {
                    if !cache.text.is_empty() {
                        result = prepare(
                            device,
                            queue,
                            viewport,
                            encoder,
                            &mut upload.renderer,
                            &mut group.atlas,
                            &mut upload.buffer_cache,
                            &cache.text,
                            bounds,
                            new_transformation,
                            None,
                            None,
                        );
                    }

                    // Only trim if glyphs have changed
                    group.should_trim = group.should_trim || upload.version != cache.version;

                    upload.text = Arc::downgrade(&cache.text);
                    upload.version = cache.version;
                    upload.group_version = group.version;
                    upload.transformation = new_transformation;
                    upload.seen = seen;

                    upload.buffer_cache.trim();
                }
            }
            hash_map::Entry::Vacant(entry) => {
                let mut renderer = cryoglyph::TextRenderer::new(
                    &mut group.atlas,
                    device,
                    wgpu::MultisampleState::default(),
                    None,
                );

                let mut buffer_cache = BufferCache::new();

                if !cache.text.is_empty() {
                    result = prepare(
                        device,
                        queue,
                        viewport,
                        encoder,
                        &mut renderer,
                        &mut group.atlas,
                        &mut buffer_cache,
                        &cache.text,
                        bounds,
                        new_transformation,
                        None,
                        None,
                    );
                }

                let _ = entry.insert(Upload {
                    renderer,
                    buffer_cache,
                    transformation: new_transformation,
                    seen,
                    version: cache.version,
                    group_version: group.version,
                    text: Arc::downgrade(&cache.text),
                    _atlas: Arc::downgrade(&group.handle),
                });

                group.should_trim = cache.group.is_singleton();

                log::debug!(
                    "New text upload: {} (total: {})",
                    cache.id.0,
                    self.uploads.len()
                );
            }
        }

        result
    }

    pub fn trim(&mut self) {
        self.uploads.retain(|(id, place), upload| {
            upload.text.strong_count() > 0 && self.places.keeps(*id, *place)
        });
        self.places.clear();

        self.groups.retain(|id, group| {
            let active_uploads = Arc::weak_count(&group.handle);

            if active_uploads == 0 {
                log::debug!("Dropping text atlas: {id:?}");

                return false;
            }

            if group.should_trim {
                log::trace!("Trimming text atlas: {id:?}");

                group.atlas.trim();
                group.should_trim = false;

                // We only need to worry about glyph fighting
                // when the atlas may be shared by multiple
                // uploads.
                if !id.is_singleton() || active_uploads > 1 {
                    log::debug!(
                        "Invalidating text atlas: {id:?} \
                        (uploads: {active_uploads})"
                    );

                    group.version += 1;
                }
            }

            true
        });
    }
}

pub struct Viewport(cryoglyph::Viewport);

impl Viewport {
    pub fn update(&mut self, queue: &wgpu::Queue, resolution: Size<u32>) {
        self.0.update(
            queue,
            cryoglyph::Resolution {
                width: resolution.width,
                height: resolution.height,
            },
        );
    }
}

#[derive(Clone)]
pub struct Pipeline {
    format: wgpu::TextureFormat,
    cache: cryoglyph::Cache,
    atlas: Arc<RwLock<cryoglyph::TextAtlas>>,
}

impl Pipeline {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let cache =
            cryoglyph::Cache::with_pipeline_cache(device, crate::pipeline_cache::get(device));
        let mut atlas =
            cryoglyph::TextAtlas::with_color_mode(device, queue, &cache, format, COLOR_MODE);

        // Build the render pipeline now, so a driver that rejects it fails with the
        // compositor instead of at the first frame. The atlas keeps it for later renderers.
        let _ = cryoglyph::TextRenderer::new(
            &mut atlas,
            device,
            wgpu::MultisampleState::default(),
            None,
        );

        Pipeline {
            format,
            cache,
            atlas: Arc::new(RwLock::new(atlas)),
        }
    }

    pub fn create_viewport(&self, device: &wgpu::Device) -> Viewport {
        Viewport(cryoglyph::Viewport::new(device, &self.cache))
    }

    pub fn trim(&self) {
        self.atlas.write().expect("Write text atlas").trim();
    }
}

#[derive(Default)]
pub struct State {
    renderers: Vec<cryoglyph::TextRenderer>,
    prepare_layer: usize,
    cache: BufferCache,
    storage: Storage,
    /// The fonts its texts are laid out with.
    fonts: Option<Version>,
    /// Whether the atlas had no room for some text of this frame.
    overflowed: bool,
}

impl State {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets the texts laid out with other fonts than the ones loaded now, and tells
    /// whether the fonts changed since it was last asked.
    pub fn follow_fonts(&mut self) -> bool {
        let fonts = font_system().read().expect("Read font system").version();
        if self.fonts.replace(fonts) == Some(fonts) {
            return false;
        }

        self.cache = BufferCache::new();
        self.storage.uploads.clear();
        true
    }

    /// Whether some text was left out since this was last asked, for want of room in the atlas.
    pub fn take_overflowed(&mut self) -> bool {
        std::mem::take(&mut self.overflowed)
    }

    pub fn prepare(
        &mut self,
        pipeline: &Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        viewport: &Viewport,
        encoder: &mut wgpu::CommandEncoder,
        batch: &Batch,
        layer_bounds: Rectangle,
        layer_transformation: Transformation,
        region: Option<Rectangle>,
        rounded: Option<cryoglyph::RoundedBounds>,
    ) {
        let mut atlas = pipeline.atlas.write().expect("Write to text atlas");

        for item in batch {
            match item {
                Item::Group {
                    transformation,
                    text,
                } => {
                    if self.renderers.len() <= self.prepare_layer {
                        self.renderers.push(cryoglyph::TextRenderer::new(
                            &mut atlas,
                            device,
                            wgpu::MultisampleState::default(),
                            None,
                        ));
                    }

                    let renderer = &mut self.renderers[self.prepare_layer];
                    let result = prepare(
                        device,
                        queue,
                        &viewport.0,
                        encoder,
                        renderer,
                        &mut atlas,
                        &mut self.cache,
                        text,
                        layer_bounds * layer_transformation,
                        layer_transformation * *transformation,
                        region,
                        rounded,
                    );

                    if let Err(cryoglyph::PrepareError::AtlasFull) = result {
                        // If the atlas cannot grow, then all bets are off.
                        // Instead of panicking, we will just pray that the result
                        // will be somewhat readable...
                        self.overflowed = true;
                    }

                    // Always increment even on AtlasFull — the renderer at this
                    // slot exists and render() indexes into it unconditionally.
                    self.prepare_layer += 1;
                }
                Item::Cached {
                    transformation,
                    cache,
                } => {
                    let result = self.storage.prepare(
                        device,
                        queue,
                        &viewport.0,
                        encoder,
                        pipeline.format,
                        &pipeline.cache,
                        cache,
                        (*transformation, layer_bounds),
                        layer_transformation * *transformation,
                        layer_bounds * layer_transformation,
                    );
                    self.overflowed |= result.is_err();
                }
            }
        }
    }

    /// Where each text of `item` draws its glyphs at `scale_factor`, in logical pixels, or
    /// what `known` knows of the one at an index.
    pub fn inks(
        &mut self,
        item: &Item,
        scale_factor: f32,
        known: impl Fn(usize, &Text) -> Option<Option<Rectangle>>,
    ) -> Vec<Option<Rectangle>> {
        let (transformation, texts) = item.texts();
        let transformation = Transformation::scale(scale_factor) * transformation;
        let uploaded = match item {
            Item::Cached { cache, .. } => self.storage.uploads.get_mut(&(cache.id, 0)),
            Item::Group { .. } => None,
        }
        .map(|upload| &mut upload.buffer_cache);
        let trims = uploaded.is_some();
        let buffers = uploaded.unwrap_or(&mut self.cache);

        let inks = texts
            .iter()
            .enumerate()
            .map(|(index, text)| {
                known(index, text).unwrap_or_else(|| {
                    text.ink(buffers, transformation)
                        .map(|ink| ink * (1.0 / scale_factor))
                })
            })
            .collect();

        // An upload trims its layouts only once it is drawn, which it may not be.
        if trims {
            buffers.trim();
        }

        inks
    }

    /// Whether `cut` says yes to something a text of `item` draws at `scale_factor`, in
    /// physical pixels: asked of each text, then of its lines, and of the glyphs of a line it
    /// says yes to.
    #[cfg(feature = "css")]
    pub fn reaches(
        &mut self,
        item: &Item,
        scale_factor: f32,
        mut cut: impl FnMut(Rectangle) -> bool,
    ) -> bool {
        let (transformation, texts) = item.texts();
        let transformation = Transformation::scale(scale_factor) * transformation;
        let uploaded = match item {
            Item::Cached { cache, .. } => self.storage.uploads.get_mut(&(cache.id, 0)),
            Item::Group { .. } => None,
        }
        .map(|upload| &mut upload.buffer_cache);
        let trims = uploaded.is_some();
        let buffers = uploaded.unwrap_or(&mut self.cache);

        let reaches = texts
            .iter()
            .any(|text| text.reaches(buffers, transformation, &mut cut));

        // As in `inks`.
        if trims {
            buffers.trim();
        }

        reaches
    }

    pub fn render<'a>(
        &'a self,
        pipeline: &'a Pipeline,
        viewport: &'a Viewport,
        start: usize,
        batch: &'a Batch,
        layer_bounds: Rectangle,
        bounds: Rectangle<u32>,
        render_pass: &mut wgpu::RenderPass<'a>,
    ) -> usize {
        let atlas = pipeline.atlas.read().expect("Read text atlas");
        let mut layer_count = 0;

        render_pass.set_scissor_rect(bounds.x, bounds.y, bounds.width, bounds.height);

        for item in batch {
            match item {
                Item::Group { .. } => {
                    let idx = start + layer_count;
                    if idx >= self.renderers.len() {
                        log::warn!(
                            "Text render: index {} out of bounds (len={}), skipping",
                            idx,
                            self.renderers.len()
                        );
                        layer_count += 1;
                        continue;
                    }
                    let renderer = &self.renderers[idx];

                    renderer
                        .render(&atlas, &viewport.0, render_pass)
                        .expect("Render text");

                    layer_count += 1;
                }
                Item::Cached {
                    cache,
                    transformation,
                } => {
                    let at = (*transformation, layer_bounds);
                    if let Some((atlas, upload)) = self.storage.get(cache, at) {
                        upload
                            .renderer
                            .render(atlas, &viewport.0, render_pass)
                            .expect("Render cached text");
                    }
                }
            }
        }

        layer_count
    }

    pub fn trim(&mut self) {
        self.cache.trim();
        self.storage.trim();

        self.prepare_layer = 0;
    }
}

fn prepare(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    viewport: &cryoglyph::Viewport,
    encoder: &mut wgpu::CommandEncoder,
    renderer: &mut cryoglyph::TextRenderer,
    atlas: &mut cryoglyph::TextAtlas,
    buffer_cache: &mut BufferCache,
    sections: &[Text],
    layer_bounds: Rectangle,
    layer_transformation: Transformation,
    region: Option<Rectangle>,
    rounded: Option<cryoglyph::RoundedBounds>,
) -> Result<(), cryoglyph::PrepareError> {
    // A text that draws in `region` is prepared as for the whole frame: the atlas leaves out
    // lines by their box, and a glyph can reach into the region from a line outside of it.
    // Its ink lets a text's clip draw the letters that reach past its lines.
    let inked: Vec<(&Text, Option<Rectangle>)> = sections
        .iter()
        .map(|text| (text, text.ink(buffer_cache, layer_transformation)))
        .filter(|(_, ink)| {
            region.is_none_or(|region| ink.is_some_and(|ink| ink.intersects(&region)))
        })
        .collect();
    let sections: Vec<&Text> = inked.iter().map(|(text, _)| *text).collect();

    let mut font_system = font_system().write().expect("Write font system");
    let font_system = font_system.raw();

    enum Allocation {
        Paragraph(Paragraph),
        Editor(Editor),
        Cache(text_cache::KeyHash),
        Raw(Arc<cryoglyph::Buffer>),
    }

    let allocations: Vec<_> = sections
        .iter()
        .map(|section| match *section {
            Text::Paragraph { paragraph, .. } => paragraph.upgrade().map(Allocation::Paragraph),
            Text::Editor { editor, .. } => editor.upgrade().map(Allocation::Editor),
            Text::Cached {
                content,
                bounds,
                size,
                line_height,
                font,
                shaping,
                wrapping,
                ellipsis,
                align_x,
                letter_spacing,
                ..
            } => {
                let (key, _) = buffer_cache.allocate(
                    font_system,
                    text_cache::Key {
                        content,
                        size: f32::from(*size),
                        line_height: f32::from(*line_height),
                        font: *font,
                        align_x: *align_x,
                        bounds: Size {
                            width: bounds.width,
                            height: bounds.height,
                        },
                        shaping: *shaping,
                        wrapping: *wrapping,
                        ellipsis: *ellipsis,
                        letter_spacing: *letter_spacing,
                    },
                );

                Some(Allocation::Cache(key))
            }
            Text::Raw { raw, .. } => raw.buffer.upgrade().map(Allocation::Raw),
        })
        .collect();

    let text_areas = sections
        .iter()
        .zip(allocations.iter())
        .zip(inked.iter().map(|(_, ink)| *ink))
        .filter_map(|((section, allocation), ink)| {
            let (buffer, hint_factor, position, color, clip_bounds, transformation, browser) =
                match *section {
                    Text::Paragraph {
                        position,
                        color,
                        clip_bounds,
                        transformation,
                        ..
                    } => {
                        use crate::core::text::Paragraph as _;

                        let Some(Allocation::Paragraph(paragraph)) = allocation else {
                            return None;
                        };

                        (
                            paragraph.buffer(),
                            paragraph.hint_factor(),
                            *position,
                            *color,
                            *clip_bounds,
                            *transformation,
                            paragraph.layout_scale().is_some(),
                        )
                    }
                    Text::Editor {
                        position,
                        color,
                        clip_bounds,
                        transformation,
                        ..
                    } => {
                        use crate::core::text::Editor as _;

                        let Some(Allocation::Editor(editor)) = allocation else {
                            return None;
                        };

                        (
                            editor.buffer(),
                            editor.hint_factor(),
                            *position,
                            *color,
                            *clip_bounds,
                            *transformation,
                            false,
                        )
                    }
                    Text::Cached {
                        bounds,
                        align_x,
                        align_y,
                        color,
                        clip_bounds,
                        ..
                    } => {
                        let Some(Allocation::Cache(key)) = allocation else {
                            return None;
                        };

                        let entry = buffer_cache.get(key).expect("Get cached buffer");

                        let position =
                            anchored(bounds.position(), entry.min_bounds, *align_x, *align_y);

                        (
                            &entry.buffer,
                            None,
                            position,
                            *color,
                            *clip_bounds,
                            Transformation::IDENTITY,
                            false,
                        )
                    }
                    Text::Raw {
                        raw,
                        transformation,
                    } => {
                        let Some(Allocation::Raw(buffer)) = allocation else {
                            return None;
                        };

                        (
                            buffer.as_ref(),
                            None,
                            raw.position,
                            raw.color,
                            raw.clip_bounds,
                            *transformation,
                            false,
                        )
                    }
                };

            let clip_bounds = clip_bounds * transformation * layer_transformation;
            let clip_bounds = ink.map_or(clip_bounds, |ink| opened(clip_bounds, ink));
            let clip_bounds = layer_bounds.intersection(&clip_bounds)?;

            let (position, scale) = placed(
                buffer,
                position,
                hint_factor,
                browser,
                transformation,
                layer_transformation,
            );
            let clip_bounds = crate::on_pixels(clip_bounds);
            let bounds = cryoglyph::TextBounds {
                left: clip_bounds.x as i32,
                top: clip_bounds.y as i32,
                right: (clip_bounds.x + clip_bounds.width) as i32,
                bottom: (clip_bounds.y + clip_bounds.height) as i32,
            };

            Some(cryoglyph::TextArea {
                text: buffer.layout_runs(),
                left: crate::on_grid(position.x),
                top: crate::on_grid(position.y),
                scale,
                bounds,
                default_color: to_color(color),
                rounded,
            })
        });

    renderer.prepare(
        device,
        queue,
        encoder,
        font_system,
        atlas,
        viewport,
        text_areas,
        &mut cryoglyph::SwashCache::new(),
    )
}
