//! Draw meshes of triangles.
mod msaa;

use crate::Buffer;
use crate::core::{Point, Rectangle, Size, Transformation, Vector};
use crate::graphics::Antialiasing;
use crate::graphics::mesh::{self, Mesh};

use rustc_hash::FxHashMap;
use std::collections::hash_map;
use std::ops::Range;
use std::sync::{Arc, Weak};

const INITIAL_INDEX_COUNT: usize = 1_000;
const INITIAL_VERTEX_COUNT: usize = 1_000;

/// The most MSAA pages of the size of the frame drawn ahead after the main one.
const MAX_EXTRA: usize = 4;

/// How many frames an MSAA page outlives its last use.
const KEPT: usize = 4;

/// Where a batch drawn ahead is.
#[derive(Debug, Clone, Copy)]
struct Drawn {
    page: msaa::Page,
    /// The pixels it covers on the target.
    extent: Rectangle<u32>,
    /// How far they are moved on the page.
    by: (i32, i32),
}

/// Finds room on pages of `size` for pixels that overlap on the target: row after row, each as
/// tall as the first thing in it.
#[derive(Debug)]
pub(crate) struct Shelves {
    size: Size<u32>,
    /// How far apart things are.
    gap: u32,
    most: usize,
    pages: Vec<Size<u32>>,
    at: Point<u32>,
    row: u32,
}

impl Shelves {
    pub fn new(size: Size<u32>, gap: u32, most: usize) -> Self {
        Self {
            size,
            gap,
            most,
            pages: Vec::new(),
            at: Point::new(0, 0),
            row: 0,
        }
    }

    /// How much of each page is taken.
    pub fn pages(&self) -> &[Size<u32>] {
        &self.pages
    }

    /// The page and the corner something of `size` goes to. Things take the least room when the
    /// tallest come first.
    pub fn place(&mut self, size: Size<u32>) -> Option<(usize, Point<u32>)> {
        if size.width > self.size.width || size.height > self.size.height {
            return None;
        }
        if !self.pages.is_empty() && self.at.x + size.width > self.size.width {
            self.at = Point::new(0, self.at.y + self.row + self.gap);
            self.row = 0;
        }
        if self.pages.is_empty() || self.at.y + size.height > self.size.height {
            if self.pages.len() == self.most {
                return None;
            }
            self.pages.push(Size::new(0, 0));
            self.at = Point::new(0, 0);
            self.row = 0;
        }

        let page = self.pages.len() - 1;
        let at = self.at;
        let taken = &mut self.pages[page];
        taken.width = taken.width.max(at.x + size.width);
        taken.height = taken.height.max(at.y + size.height);
        self.at.x += size.width + self.gap;
        self.row = self.row.max(size.height);

        Some((page, at))
    }
}

pub type Batch = Vec<Item>;

#[derive(Debug)]
pub enum Item {
    Group {
        transformation: Transformation,
        meshes: Arc<[Mesh]>,
    },
    Cached {
        transformation: Transformation,
        cache: mesh::Cache,
    },
}

#[derive(Debug)]
struct Upload {
    layer: Layer,
    transformation: Transformation,
    version: usize,
    batch: Weak<[Mesh]>,
}

#[derive(Debug, Default)]
pub struct Storage {
    uploads: FxHashMap<mesh::Id, Upload>,
}

impl Storage {
    pub fn new() -> Self {
        Self::default()
    }

    fn get(&self, cache: &mesh::Cache) -> Option<&Upload> {
        if cache.is_empty() {
            return None;
        }

        self.uploads.get(&cache.id())
    }

    fn prepare(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        solid: &solid::Pipeline,
        gradient: &gradient::Pipeline,
        staged: &mut Staged,
        cache: &mesh::Cache,
        new_transformation: Transformation,
    ) {
        match self.uploads.entry(cache.id()) {
            hash_map::Entry::Occupied(entry) => {
                let upload = entry.into_mut();

                if !cache.is_empty()
                    && (upload.version != cache.version()
                        || upload.transformation != new_transformation)
                {
                    upload.layer.draws.clear();
                    staged.stage(&mut upload.layer.draws, cache.batch(), new_transformation);
                    upload
                        .layer
                        .upload(device, encoder, belt, solid, gradient, staged);

                    upload.batch = cache.downgrade();
                    upload.version = cache.version();
                    upload.transformation = new_transformation;
                }
            }
            hash_map::Entry::Vacant(entry) => {
                let mut layer = Layer::new(device, solid, gradient);

                staged.stage(&mut layer.draws, cache.batch(), new_transformation);
                layer.upload(device, encoder, belt, solid, gradient, staged);

                let _ = entry.insert(Upload {
                    layer,
                    transformation: new_transformation,
                    version: 0,
                    batch: cache.downgrade(),
                });

                log::debug!(
                    "New mesh upload: {:?} (total: {})",
                    cache.id(),
                    self.uploads.len()
                );
            }
        }
    }

    pub fn trim(&mut self) {
        self.uploads
            .retain(|_id, upload| upload.batch.strong_count() > 0);
    }
}

#[derive(Debug, Clone)]
pub struct Pipeline {
    msaa: Option<msaa::Pipeline>,
    solid: solid::Pipeline,
    gradient: gradient::Pipeline,
}

pub struct State {
    msaa: Option<msaa::State>,
    /// The meshes recorded for this frame, all in the same buffers.
    fresh: Option<Layer>,
    /// The meshes of this frame not sent to the device yet.
    staged: Staged,
    /// The first mesh of each group in `fresh`.
    groups: Vec<usize>,
    cached: Staged,
    storage: Storage,
    /// The first prepared group of each batch this frame, by the address of its items.
    starts: FxHashMap<usize, usize>,
    /// Where each batch drawn ahead is this frame, if it draws at all.
    drawn: FxHashMap<usize, Option<Drawn>>,
    /// Whether the main MSAA targets hold this frame's batches drawn ahead.
    ahead: bool,
    /// The size of the frame.
    frame: Size<u32>,
    /// What of the frame is drawn, when not all of it is.
    region: Option<Rectangle<u32>>,
    /// How many MSAA pages each of the last frames needed after the main one.
    extra: [usize; KEPT],
    /// Turns drawing ahead off, to compare against the pass per batch.
    #[cfg(test)]
    pub(crate) behind: bool,
    /// The MSAA passes drawn this frame.
    #[cfg(test)]
    pub(crate) passes: u32,
    /// How many batches were drawn elsewhere than where they land.
    #[cfg(test)]
    pub(crate) moved: usize,
}

impl State {
    pub fn new(device: &wgpu::Device, pipeline: &Pipeline) -> Self {
        Self {
            msaa: pipeline
                .msaa
                .as_ref()
                .map(|pipeline| msaa::State::new(device, pipeline)),
            fresh: None,
            staged: Staged::default(),
            groups: Vec::new(),
            cached: Staged::default(),
            storage: Storage::new(),
            starts: FxHashMap::default(),
            drawn: FxHashMap::default(),
            ahead: false,
            frame: Size::new(0, 0),
            region: None,
            extra: [0; KEPT],
            #[cfg(test)]
            behind: false,
            #[cfg(test)]
            passes: 0,
            #[cfg(test)]
            moved: 0,
        }
    }

    pub fn prepare(
        &mut self,
        pipeline: &Pipeline,
        device: &wgpu::Device,
        belt: &mut wgpu::util::StagingBelt,
        encoder: &mut wgpu::CommandEncoder,
        items: &[Item],
        scale: Transformation,
        target_size: Size<u32>,
    ) {
        self.frame = target_size;
        let projection =
            if let Some((state, pipeline)) = self.msaa.as_mut().zip(pipeline.msaa.as_ref()) {
                state.prepare(device, encoder, belt, pipeline, target_size) * scale
            } else {
                Transformation::orthographic(target_size.width, target_size.height) * scale
            };

        let _ = self
            .starts
            .insert(items.as_ptr() as usize, self.groups.len());

        for item in items {
            match item {
                Item::Group {
                    transformation,
                    meshes,
                } => {
                    let fresh = self.fresh.get_or_insert_with(|| {
                        Layer::new(device, &pipeline.solid, &pipeline.gradient)
                    });

                    self.groups.push(fresh.draws.len());
                    self.staged
                        .stage(&mut fresh.draws, meshes, projection * *transformation);
                }
                Item::Cached {
                    transformation,
                    cache,
                } => {
                    self.storage.prepare(
                        device,
                        encoder,
                        belt,
                        &pipeline.solid,
                        &pipeline.gradient,
                        &mut self.cached,
                        cache,
                        projection * *transformation,
                    );
                }
            }
        }
    }

    /// Sends the meshes recorded for this frame to the device, once every batch is prepared.
    pub fn upload(
        &mut self,
        pipeline: &Pipeline,
        device: &wgpu::Device,
        belt: &mut wgpu::util::StagingBelt,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        if let Some(fresh) = &mut self.fresh {
            fresh.upload(
                device,
                encoder,
                belt,
                &pipeline.solid,
                &pipeline.gradient,
                &mut self.staged,
            );
        }
    }

    pub fn render(
        &mut self,
        pipeline: &Pipeline,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        start: usize,
        batch: &Batch,
        bounds: Rectangle,
        screen_transformation: Transformation,
    ) -> usize {
        // The main targets keep the meshes drawn ahead until the frame ends.
        let page = if self.ahead {
            msaa::Page::Spare
        } else {
            msaa::Page::Main
        };

        let msaa = self.msaa.as_ref().zip(pipeline.msaa.as_ref());

        #[cfg(test)]
        if msaa.is_some() {
            self.passes += 1;
        }

        if let Some((state, pipeline)) = msaa
            && page == msaa::Page::Spare
        {
            state.spare(pipeline);
        }

        let size = target.texture().size();
        let whole = Rectangle {
            x: 0,
            y: 0,
            width: size.width,
            height: size.height,
        };
        // As in `prerender`, the region clips what is composited alone.
        let bounds = match msaa {
            Some(_) => {
                Rectangle::with_size(Size::new(self.frame.width as f32, self.frame.height as f32))
            }
            None => bounds,
        };
        let extent = match msaa {
            Some((_, pipeline)) => {
                let Some(extent) = self
                    .extent(start, batch, bounds, screen_transformation, pipeline.size())
                    .and_then(|extent| intersection(&extent, &whole))
                    .and_then(|extent| self.within(extent))
                else {
                    return groups(batch);
                };
                extent
            }
            None => whole,
        };

        render(
            encoder,
            target,
            self.frame,
            msaa.map(|(state, pipeline)| (state, pipeline, page)),
            extent,
            &pipeline.solid,
            &pipeline.gradient,
            bounds,
            self.items(start, batch, screen_transformation),
        );

        groups(batch)
    }

    /// How many prepared meshes `batch` takes, for a layer drawn elsewhere.
    pub fn len_of(&self, batch: &Batch) -> usize {
        groups(batch)
    }

    /// Where the prepared meshes of `batch` start, for [`render`](Self::render).
    pub fn start_of(&self, batch: &Batch) -> usize {
        self.starts
            .get(&(batch.as_ptr() as usize))
            .copied()
            .unwrap_or_default()
    }

    /// Draws, in one MSAA pass ahead of the frame, every batch that overlaps no
    /// batch before it, and the others on a few more pages of that size: side by
    /// side if the frame `moves` them, else each in its place. A batch moves only
    /// within its band (see [`band`]), where its edges round as in place; a frame
    /// that may be drawn in part moves nothing.
    /// `render_in_pass` then composites each one inside the frame's pass, where
    /// `render` would end that pass for a full-target MSAA pass and blit per batch.
    ///
    /// In a frame drawn in part, only what reaches `region` is drawn, but whole:
    /// some drivers round the edges of a triangle the scissor cuts differently.
    pub fn prerender<'b>(
        &mut self,
        pipeline: &Pipeline,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        batches: impl IntoIterator<Item = (&'b Batch, Rectangle)>,
        screen_transformation: Transformation,
        region: Option<Rectangle<u32>>,
        moves: bool,
    ) {
        self.region = region;
        self.drawn.clear();
        self.ahead = false;

        #[cfg(test)]
        if self.behind {
            return;
        }

        let Some((frame, msaa)) = self
            .msaa
            .as_ref()
            .map(msaa::State::frame)
            .zip(pipeline.msaa.as_ref())
        else {
            return;
        };

        let size = msaa.size();
        let mut plan = Vec::new();
        let mut covered = Vec::new();
        let mut taken: Vec<Rectangle<u32>> = Vec::new();

        for (batch, bounds) in batches {
            let key = batch.as_ptr() as usize;

            let Some(&start) = self.starts.get(&key) else {
                continue;
            };

            if self.drawn.contains_key(&key) {
                continue;
            }

            let extent = self
                .extent(start, batch, bounds, screen_transformation, size)
                .filter(|extent| region.is_none_or(|region| overlaps(&region, extent)));
            match extent {
                None => {
                    let _ = self.drawn.insert(key, None);
                }
                Some(extent) if !taken.iter().any(|other| overlaps(other, &extent)) => {
                    taken.push(extent);
                    let drawn = Drawn {
                        page: msaa::Page::Main,
                        extent,
                        by: (0, 0),
                    };
                    let _ = self.drawn.insert(key, Some(drawn));
                    plan.push((start, batch, bounds, drawn));
                }
                Some(extent) => covered.push((start, batch, bounds, extent)),
            }
        }

        // Nothing on the main page: nothing overlaps it either.
        if plan.is_empty() {
            return;
        }

        if moves {
            covered.sort_by_key(|(.., extent)| std::cmp::Reverse(extent.height));
        }
        // Each band keeps its own shelves, on every page.
        let mut bands: FxHashMap<(u32, u32), Shelves> = FxHashMap::default();
        let mut pages: [Vec<Rectangle<u32>>; MAX_EXTRA] = Default::default();
        let mut plans = vec![plan];
        for (start, batch, bounds, extent) in covered {
            let moved = moves
                .then(|| self.hull(start, batch, screen_transformation, size))
                .flatten()
                .and_then(|hull| Some((hull, band(&hull, frame)?)))
                .and_then(|(hull, band)| {
                    let shelves = bands.entry((band.x, band.y)).or_insert_with(|| {
                        Shelves::new(Size::new(band.width, band.height), 0, MAX_EXTRA)
                    });

                    std::iter::from_fn(|| shelves.place(Size::new(hull.width, hull.height)))
                        .find_map(|(page, at)| {
                            let to = Rectangle {
                                x: extent.x + band.x + at.x - hull.x,
                                y: extent.y + band.y + at.y - hull.y,
                                ..extent
                            };

                            (!pages[page].iter().any(|other| overlaps(other, &to)))
                                .then_some((page, to))
                        })
                });
            let place = moved.or_else(|| {
                pages
                    .iter()
                    .position(|taken| !taken.iter().any(|other| overlaps(other, &extent)))
                    .map(|page| (page, extent))
            });
            // What finds no room is drawn where it comes.
            let Some((page, to)) = place else {
                continue;
            };
            pages[page].push(to);
            let drawn = Drawn {
                page: msaa::Page::Extra(page),
                extent,
                by: (to.x as i32 - extent.x as i32, to.y as i32 - extent.y as i32),
            };
            let _ = self.drawn.insert(batch.as_ptr() as usize, Some(drawn));
            #[cfg(test)]
            {
                self.moved += usize::from(drawn.by != (0, 0));
            }
            if plans.len() < page + 2 {
                plans.resize_with(page + 2, Vec::new);
            }
            plans[page + 1].push((start, batch, bounds, drawn));
        }

        self.extra.rotate_right(1);
        self.extra[0] = plans.len() - 1;
        msaa.extra(device, self.extra.iter().copied().max().unwrap_or(0));

        for plan in plans {
            let Some((.., Drawn { page, .. })) = plan.first() else {
                continue;
            };

            #[cfg(test)]
            {
                self.passes += 1;
            }

            let mut render_pass = msaa.render_pass(encoder, *page, wgpu::StoreOp::Discard);

            for (start, batch, bounds, drawn) in plan {
                if drawn.by != (0, 0) {
                    render_pass.set_viewport(
                        drawn.by.0 as f32,
                        drawn.by.1 as f32,
                        size.width as f32,
                        size.height as f32,
                        0.0,
                        1.0,
                    );
                }
                for (prepared, meshes, transformation) in
                    self.items(start, batch, screen_transformation)
                {
                    prepared.render(
                        &pipeline.solid,
                        &pipeline.gradient,
                        meshes,
                        bounds,
                        transformation,
                        Some((drawn.extent, drawn.by)),
                        &mut render_pass,
                    );
                }
            }
        }

        self.ahead = true;
    }

    /// The part of `extent` that is drawn this frame.
    fn within(&self, extent: Rectangle<u32>) -> Option<Rectangle<u32>> {
        self.region
            .map_or(Some(extent), |region| intersection(&extent, &region))
    }

    /// Whether a batch was drawn ahead.
    pub fn is_ahead(&self, batch: &Batch) -> bool {
        self.drawn.contains_key(&(batch.as_ptr() as usize))
    }

    /// Draws what a batch drawn ahead has in `within`, moved `by` pixels.
    pub fn render_moved(
        &self,
        pipeline: &Pipeline,
        render_pass: &mut wgpu::RenderPass<'_>,
        batch: &Batch,
        within: Size<u32>,
        by: Point<u32>,
    ) {
        let Some((state, msaa)) = self.msaa.as_ref().zip(pipeline.msaa.as_ref()) else {
            return;
        };
        let Some(Some(drawn)) = self.drawn.get(&(batch.as_ptr() as usize)) else {
            return;
        };
        let within = Rectangle {
            x: 0,
            y: 0,
            width: within.width,
            height: within.height,
        };
        if let Some(extent) = intersection(&drawn.extent, &within) {
            render_pass.set_scissor_rect(
                extent.x + by.x,
                extent.y + by.y,
                extent.width,
                extent.height,
            );
            let by = (by.x as i32 - drawn.by.0, by.y as i32 - drawn.by.1);
            state.blit(msaa, render_pass, drawn.page, by);
        }
    }

    /// Draws a batch inside `render_pass`, which draws on `target`, when it was
    /// drawn ahead or needs no MSAA. Returns how many prepared groups it used, or
    /// `None` when it needs `render`.
    pub fn render_in_pass(
        &self,
        pipeline: &Pipeline,
        render_pass: &mut wgpu::RenderPass<'_>,
        target: &wgpu::TextureView,
        start: usize,
        batch: &Batch,
        bounds: Rectangle,
        screen_transformation: Transformation,
    ) -> Option<usize> {
        let size = target.texture().size();
        let whole = Rectangle {
            x: 0,
            y: 0,
            width: size.width,
            height: size.height,
        };

        match self.msaa.as_ref().zip(pipeline.msaa.as_ref()) {
            Some((state, msaa)) => {
                let drawn = *self.drawn.get(&(batch.as_ptr() as usize))?;

                if let Some(drawn) = drawn
                    && let Some(extent) =
                        intersection(&drawn.extent, &whole).and_then(|extent| self.within(extent))
                {
                    render_pass.set_scissor_rect(extent.x, extent.y, extent.width, extent.height);
                    state.blit(msaa, render_pass, drawn.page, (-drawn.by.0, -drawn.by.1));
                }
            }
            None => {
                let bounds = bounds.intersection(&Rectangle::with_size(Size::new(
                    size.width as f32,
                    size.height as f32,
                )));

                for (prepared, meshes, transformation) in bounds
                    .into_iter()
                    .flat_map(|_| self.items(start, batch, screen_transformation))
                {
                    prepared.render(
                        &pipeline.solid,
                        &pipeline.gradient,
                        meshes,
                        bounds.unwrap_or(Rectangle::INFINITE),
                        transformation,
                        None,
                        render_pass,
                    );
                }
            }
        }

        render_pass.set_scissor_rect(whole.x, whole.y, whole.width, whole.height);

        Some(groups(batch))
    }

    /// The meshes of a batch, and where each item's are.
    fn items<'a>(
        &'a self,
        start: usize,
        batch: &'a Batch,
        screen_transformation: Transformation,
    ) -> impl Iterator<Item = (Prepared<'a>, &'a [Mesh], Transformation)> + 'a {
        let mut group = start;

        batch.iter().filter_map(move |item| match item {
            Item::Group {
                transformation,
                meshes,
            } => {
                let layer = self.fresh.as_ref()?;
                let start = self.groups[group];
                let prepared = Prepared {
                    layer,
                    draws: &layer.draws[start..start + meshes.len()],
                };
                group += 1;

                Some((
                    prepared,
                    &meshes[..],
                    screen_transformation * *transformation,
                ))
            }
            Item::Cached {
                transformation,
                cache,
            } => {
                let upload = self.storage.get(cache)?;

                Some((
                    Prepared {
                        layer: &upload.layer,
                        draws: &upload.layer.draws,
                    },
                    cache.batch(),
                    screen_transformation * *transformation,
                ))
            }
        })
    }

    /// The pixels a batch draws on, as `Layer::render` clips its meshes to
    /// their layer and their triangles reach, on targets of `size`.
    fn extent(
        &self,
        start: usize,
        batch: &Batch,
        bounds: Rectangle,
        screen_transformation: Transformation,
        size: Size<u32>,
    ) -> Option<Rectangle<u32>> {
        self.items(start, batch, screen_transformation)
            .flat_map(|(prepared, meshes, transformation)| {
                meshes
                    .iter()
                    .zip(prepared.draws)
                    .filter_map(move |(mesh, draw)| {
                        let clip = bounds
                            .intersection(&(mesh.clip_bounds() * transformation))
                            .and_then(Rectangle::snap)?;
                        intersection(&clip, &on_pixels(draw.reach?, size)?)
                    })
            })
            .reduce(|a, b| union(&a, &b))
    }

    /// The pixels around every corner of a batch, wherever they land, or `None` when some
    /// land left of or above the page.
    fn hull(
        &self,
        start: usize,
        batch: &Batch,
        screen_transformation: Transformation,
        size: Size<u32>,
    ) -> Option<Rectangle<u32>> {
        let [left, top, right, bottom] = self
            .items(start, batch, screen_transformation)
            .flat_map(|(prepared, ..)| prepared.draws.iter().filter_map(|draw| draw.reach))
            .reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })?;
        // As `on_pixels` counts them, unclamped.
        let along = |from: f32, to: f32, length: u32| {
            let pixels = |at: f32| (at + 1.0) / 2.0 * length as f32;
            let first = pixels(from).floor() - 1.0;
            let last = pixels(to).ceil() + 1.0;

            (first >= 0.0 && last <= u32::MAX as f32 && last > first)
                .then(|| (first as u32, (last - first) as u32))
        };
        let (x, width) = along(left, right, size.width)?;
        let (y, height) = along(-bottom, -top, size.height)?;

        Some(Rectangle {
            x,
            y,
            width,
            height,
        })
    }

    pub fn trim(&mut self) {
        self.storage.trim();

        self.groups.clear();
        self.staged.clear();
        if let Some(fresh) = &mut self.fresh {
            fresh.draws.clear();
        }
        self.starts.clear();
        self.drawn.clear();
        self.ahead = false;
    }
}

impl Pipeline {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        antialiasing: Option<Antialiasing>,
    ) -> Pipeline {
        Pipeline {
            msaa: antialiasing.map(|a| msaa::Pipeline::new(device, format, a)),
            solid: solid::Pipeline::new(device, format, antialiasing),
            gradient: gradient::Pipeline::new(device, format, antialiasing),
        }
    }

    /// Builds the gradient pipeline ahead of its first use.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn build_gradient(&self) {
        let _ = self.gradient.pipeline();
    }
}

/// How many prepared groups a batch uses.
pub(crate) fn groups(batch: &Batch) -> usize {
    batch
        .iter()
        .filter(|item| matches!(item, Item::Group { .. }))
        .count()
}

fn overlaps(a: &Rectangle<u32>, b: &Rectangle<u32>) -> bool {
    intersection(a, b).is_some()
}

fn intersection(a: &Rectangle<u32>, b: &Rectangle<u32>) -> Option<Rectangle<u32>> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);

    (right > x && bottom > y).then(|| Rectangle {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}

/// Every pixel a box in clip space touches, on targets of `size`.
fn on_pixels([left, top, right, bottom]: [f32; 4], size: Size<u32>) -> Option<Rectangle<u32>> {
    // A pixel more on each side covers how the device rounds.
    let along = |from: f32, to: f32, length: u32| {
        let pixels = |at: f32| (at + 1.0) / 2.0 * length as f32;
        let first = (pixels(from).floor() - 1.0).clamp(0.0, length as f32) as u32;
        let last = (pixels(to).ceil() + 1.0).clamp(0.0, length as f32) as u32;

        (last > first).then(|| (first, last - first))
    };
    let (x, width) = along(left, right, size.width)?;
    let (y, height) = along(-bottom, -top, size.height)?;

    Some(Rectangle {
        x,
        y,
        width,
        height,
    })
}

/// The band of `frame` that `hull` can move in, if any: the pixels from a power of two to the
/// next one on each axis. The device places a corner at `scale * x + offset` in floating point,
/// and a move only changes the offset by whole pixels; inside a band the sum keeps its exponent,
/// so it moves exactly and every edge rounds to the same samples as in place.
fn band(hull: &Rectangle<u32>, frame: Size<u32>) -> Option<Rectangle<u32>> {
    let along = |from: u32, length: u32, end: u32| {
        let first = 1_u32 << from.checked_ilog2()?;
        let last = first.saturating_mul(2).min(end);

        (from + length <= last).then_some((first, last - first))
    };
    let (x, width) = along(hull.x, hull.width, frame.width)?;
    let (y, height) = along(hull.y, hull.height, frame.height)?;

    Some(Rectangle {
        x,
        y,
        width,
        height,
    })
}

fn union(a: &Rectangle<u32>, b: &Rectangle<u32>) -> Rectangle<u32> {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);

    Rectangle {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

fn render<'a>(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    frame: Size<u32>,
    msaa: Option<(&msaa::State, &msaa::Pipeline, msaa::Page)>,
    extent: Rectangle<u32>,
    solid: &solid::Pipeline,
    gradient: &gradient::Pipeline,
    bounds: Rectangle,
    group: impl Iterator<Item = (Prepared<'a>, &'a [Mesh], Transformation)>,
) {
    {
        let mut render_pass = if let Some((_state, pipeline, page)) = msaa {
            pipeline.render_pass(encoder, page, wgpu::StoreOp::Store)
        } else {
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("iced_wgpu.triangle.render_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: crate::profile::pass("iced_wgpu.triangle.render_pass", target)
                    .as_ref()
                    .map(crate::profile::Writes::get),
                occlusion_query_set: None,
                multiview_mask: None,
            })
        };
        // The target may be smaller than the frame, whose top left corner it is.
        if msaa.is_none() {
            render_pass.set_viewport(0.0, 0.0, frame.width as f32, frame.height as f32, 0.0, 1.0);
        }

        for (prepared, meshes, transformation) in group {
            prepared.render(
                solid,
                gradient,
                meshes,
                bounds,
                transformation,
                None,
                &mut render_pass,
            );
        }
    }

    if let Some((state, pipeline, page)) = msaa {
        state.render(pipeline, encoder, target, page, extent);
    }
}

/// Meshes on the device, in buffers of their own.
#[derive(Debug)]
pub struct Layer {
    index_buffer: Buffer<u32>,
    solid: solid::Layer,
    gradient: gradient::Layer,
    draws: Vec<Draw>,
}

/// Where a mesh is in the buffers of its [`Layer`].
#[derive(Debug)]
struct Draw {
    indices: Range<u32>,
    /// Where its uniforms start, in bytes.
    uniforms: u32,
    /// Around its triangles, in clip space.
    reach: Option<[f32; 4]>,
}

/// Some of the meshes of a [`Layer`].
#[derive(Debug, Clone, Copy)]
struct Prepared<'a> {
    layer: &'a Layer,
    draws: &'a [Draw],
}

/// What goes into the buffers of a [`Layer`], gathered so that each is written once: a canvas may
/// hold hundreds of small batches.
#[derive(Debug, Default)]
struct Staged {
    indices: Vec<u32>,
    solids: Vec<mesh::SolidVertex2D>,
    solid_uniforms: Vec<Uniforms>,
    gradients: Vec<mesh::GradientVertex2D>,
    gradient_uniforms: Vec<Uniforms>,
}

impl Staged {
    fn clear(&mut self) {
        self.indices.clear();
        self.solids.clear();
        self.solid_uniforms.clear();
        self.gradients.clear();
        self.gradient_uniforms.clear();
    }

    /// Adds `meshes`, and where each one goes to `draws`.
    fn stage(&mut self, draws: &mut Vec<Draw>, meshes: &[Mesh], transformation: Transformation) {
        for mesh in meshes {
            let clip_bounds = mesh.clip_bounds() * transformation;
            let snap_distance = clip_bounds
                .snap()
                .map(|snapped_bounds| {
                    Point::new(snapped_bounds.x as f32, snapped_bounds.y as f32)
                        - clip_bounds.position()
                })
                // An endless clip has no corner to put on the grid.
                .filter(|distance| distance.x.is_finite() && distance.y.is_finite())
                .unwrap_or(Vector::ZERO);

            let transform = transformation
                * mesh.transformation()
                * Transformation::translate(snap_distance.x, snap_distance.y);

            let (first_vertex, uniforms, reach) = match mesh {
                Mesh::Solid { buffers, .. } => {
                    let first = self.solids.len();
                    self.solids.extend_from_slice(&buffers.vertices);

                    (
                        first,
                        &mut self.solid_uniforms,
                        reach(buffers.vertices.iter().map(|v| v.position), transform),
                    )
                }
                Mesh::Gradient { buffers, .. } => {
                    let first = self.gradients.len();
                    self.gradients.extend_from_slice(&buffers.vertices);

                    (
                        first,
                        &mut self.gradient_uniforms,
                        reach(buffers.vertices.iter().map(|v| v.position), transform),
                    )
                }
            };

            // Most meshes of a canvas are placed alike.
            let transform = Uniforms::new(transform);
            if uniforms
                .last()
                .is_none_or(|last| last.transform != transform.transform)
            {
                uniforms.push(transform);
            }
            let uniforms = (uniforms.len() - 1) * std::mem::size_of::<Uniforms>();

            let first_index = self.indices.len() as u32;
            self.indices.extend(
                mesh.indices()
                    .iter()
                    .map(|index| index + first_vertex as u32),
            );

            draws.push(Draw {
                indices: first_index..self.indices.len() as u32,
                uniforms: uniforms as u32,
                reach,
            });
        }
    }
}

/// Around `points` once `transformation` maps them to clip space, where y goes up.
fn reach(
    points: impl Iterator<Item = [f32; 2]>,
    transformation: Transformation,
) -> Option<[f32; 4]> {
    let around = points.fold(None, |around: Option<[f32; 4]>, [x, y]| {
        let [left, top, right, bottom] = around.unwrap_or([x, y, x, y]);

        Some([left.min(x), top.min(y), right.max(x), bottom.max(y)])
    });
    let [left, top, right, bottom] = around?;
    let a = Point::new(left, top) * transformation;
    let b = Point::new(right, bottom) * transformation;

    Some([a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y)])
}

impl Layer {
    fn new(device: &wgpu::Device, solid: &solid::Pipeline, gradient: &gradient::Pipeline) -> Self {
        Self {
            index_buffer: Buffer::new(
                device,
                "iced_wgpu.triangle.index_buffer",
                INITIAL_INDEX_COUNT,
                wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            ),
            solid: solid::Layer::new(device, &solid.constants_layout),
            gradient: gradient::Layer::new(device, &gradient.constants_layout),
            draws: Vec::new(),
        }
    }

    /// Writes what is `staged`, and empties it.
    fn upload(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        solid: &solid::Pipeline,
        gradient: &gradient::Pipeline,
        staged: &mut Staged,
    ) {
        let _ = self.index_buffer.resize(device, staged.indices.len());
        let _ = self.solid.vertices.resize(device, staged.solids.len());
        let _ = self
            .gradient
            .vertices
            .resize(device, staged.gradients.len());

        if self
            .solid
            .uniforms
            .resize(device, staged.solid_uniforms.len())
        {
            self.solid.constants =
                solid::Layer::bind_group(device, &self.solid.uniforms.raw, &solid.constants_layout);
        }

        if self
            .gradient
            .uniforms
            .resize(device, staged.gradient_uniforms.len())
        {
            self.gradient.constants = gradient::Layer::bind_group(
                device,
                &self.gradient.uniforms.raw,
                &gradient.constants_layout,
            );
        }

        write(&mut self.index_buffer, encoder, belt, &staged.indices);
        write(&mut self.solid.vertices, encoder, belt, &staged.solids);
        write(
            &mut self.solid.uniforms,
            encoder,
            belt,
            &staged.solid_uniforms,
        );
        write(
            &mut self.gradient.vertices,
            encoder,
            belt,
            &staged.gradients,
        );
        write(
            &mut self.gradient.uniforms,
            encoder,
            belt,
            &staged.gradient_uniforms,
        );

        staged.clear();
    }
}

/// Writes `contents` at the start of `buffer`, if there is any.
fn write<T: bytemuck::Pod>(
    buffer: &mut Buffer<T>,
    encoder: &mut wgpu::CommandEncoder,
    belt: &mut wgpu::util::StagingBelt,
    contents: &[T],
) {
    if !contents.is_empty() {
        let _ = buffer.write(encoder, belt, 0, contents);
    }
}

impl Prepared<'_> {
    fn render(
        &self,
        solid: &solid::Pipeline,
        gradient: &gradient::Pipeline,
        meshes: &[Mesh],
        bounds: Rectangle,
        transformation: Transformation,
        moved: Option<(Rectangle<u32>, (i32, i32))>,
        render_pass: &mut wgpu::RenderPass<'_>,
    ) {
        let layer = self.layer;
        // Whether the pipeline in use is the one of solid meshes, and its uniforms.
        let mut bound: Option<(bool, u32)> = None;

        for (mesh, draw) in meshes.iter().zip(self.draws) {
            // Without its pipeline a gradient mesh is left out.
            let refused = matches!(mesh, Mesh::Gradient { .. }) && gradient.pipeline().is_none();
            let Some(clip_bounds) = bounds
                .intersection(&(mesh.clip_bounds() * transformation))
                .and_then(Rectangle::snap)
                .filter(|_| !refused)
                .and_then(|clip| match moved {
                    Some((extent, by)) => {
                        let clip = intersection(&clip, &extent)?;
                        Some(Rectangle {
                            x: (clip.x as i32 + by.0) as u32,
                            y: (clip.y as i32 + by.1) as u32,
                            ..clip
                        })
                    }
                    None => Some(clip),
                })
            else {
                continue;
            };

            render_pass.set_scissor_rect(
                clip_bounds.x,
                clip_bounds.y,
                clip_bounds.width,
                clip_bounds.height,
            );

            let is_solid = matches!(mesh, Mesh::Solid { .. });
            if bound.is_none() {
                render_pass
                    .set_index_buffer(layer.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            }
            if bound.is_none_or(|(solids, _)| solids != is_solid) {
                if is_solid {
                    render_pass.set_pipeline(&solid.pipeline);
                    render_pass.set_vertex_buffer(0, layer.solid.vertices.slice(..));
                } else if let Some(pipeline) = gradient.pipeline() {
                    render_pass.set_pipeline(pipeline);
                    render_pass.set_vertex_buffer(0, layer.gradient.vertices.slice(..));
                }
            }
            if bound != Some((is_solid, draw.uniforms)) {
                let constants = if is_solid {
                    &layer.solid.constants
                } else {
                    &layer.gradient.constants
                };
                render_pass.set_bind_group(0, constants, &[draw.uniforms]);
            }
            bound = Some((is_solid, draw.uniforms));

            crate::profile::draw_call();
            render_pass.draw_indexed(draw.indices.clone(), 0, 0..1);
        }
    }
}

fn fragment_target(texture_format: wgpu::TextureFormat) -> wgpu::ColorTargetState {
    wgpu::ColorTargetState {
        format: texture_format,
        blend: Some(crate::blend::OVER),
        write_mask: wgpu::ColorWrites::ALL,
    }
}

fn primitive_state() -> wgpu::PrimitiveState {
    wgpu::PrimitiveState {
        topology: wgpu::PrimitiveTopology::TriangleList,
        front_face: wgpu::FrontFace::Cw,
        ..Default::default()
    }
}

fn multisample_state(antialiasing: Option<Antialiasing>) -> wgpu::MultisampleState {
    wgpu::MultisampleState {
        count: antialiasing.map(Antialiasing::sample_count).unwrap_or(1),
        mask: !0,
        alpha_to_coverage_enabled: false,
    }
}

#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct Uniforms {
    transform: [f32; 16],
    /// Uniform values must be 256-aligned;
    /// see: [`wgpu::Limits`] `min_uniform_buffer_offset_alignment`.
    _padding: [f32; 48],
}

impl Uniforms {
    pub fn new(transform: Transformation) -> Self {
        Self {
            transform: transform.into(),
            _padding: [0.0; 48],
        }
    }

    pub fn entry() -> wgpu::BindGroupLayoutEntry {
        wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<Self>() as u64),
            },
            count: None,
        }
    }

    pub fn min_size() -> Option<wgpu::BufferSize> {
        wgpu::BufferSize::new(std::mem::size_of::<Self>() as u64)
    }
}

mod solid {
    use crate::Buffer;
    use crate::graphics::Antialiasing;
    use crate::graphics::mesh;
    use crate::triangle;

    #[derive(Debug, Clone)]
    pub struct Pipeline {
        pub pipeline: wgpu::RenderPipeline,
        pub constants_layout: wgpu::BindGroupLayout,
    }

    #[derive(Debug)]
    pub struct Layer {
        pub vertices: Buffer<mesh::SolidVertex2D>,
        pub uniforms: Buffer<triangle::Uniforms>,
        pub constants: wgpu::BindGroup,
    }

    impl Layer {
        pub fn new(device: &wgpu::Device, constants_layout: &wgpu::BindGroupLayout) -> Self {
            let vertices = Buffer::new(
                device,
                "iced_wgpu.triangle.solid.vertex_buffer",
                triangle::INITIAL_VERTEX_COUNT,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            );

            let uniforms = Buffer::new(
                device,
                "iced_wgpu.triangle.solid.uniforms",
                1,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            );

            let constants = Self::bind_group(device, &uniforms.raw, constants_layout);

            Self {
                vertices,
                uniforms,
                constants,
            }
        }

        pub fn bind_group(
            device: &wgpu::Device,
            buffer: &wgpu::Buffer,
            layout: &wgpu::BindGroupLayout,
        ) -> wgpu::BindGroup {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("iced_wgpu.triangle.solid.bind_group"),
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer,
                        offset: 0,
                        size: triangle::Uniforms::min_size(),
                    }),
                }],
            })
        }
    }

    impl Pipeline {
        pub fn new(
            device: &wgpu::Device,
            format: wgpu::TextureFormat,
            antialiasing: Option<Antialiasing>,
        ) -> Self {
            let constants_layout =
                device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("iced_wgpu.triangle.solid.bind_group_layout"),
                    entries: &[triangle::Uniforms::entry()],
                });

            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("iced_wgpu.triangle.solid.pipeline_layout"),
                bind_group_layouts: &[Some(&constants_layout)],
                immediate_size: 0,
            });

            let shader =
                crate::shader::TRIANGLE_SOLID.create(device, "iced_wgpu.triangle.solid.shader");

            let pipeline = crate::profile::render_pipeline(
                device,
                &wgpu::RenderPipelineDescriptor {
                    label: Some("iced_wgpu::triangle::solid pipeline"),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("solid_vs_main"),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: std::mem::size_of::<mesh::SolidVertex2D>() as u64,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &wgpu::vertex_attr_array!(
                                // Position
                                0 => Float32x2,
                                // Color
                                1 => Float32x4,
                            ),
                        })],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some("solid_fs_main"),
                        targets: &[Some(triangle::fragment_target(format))],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    }),
                    primitive: triangle::primitive_state(),
                    depth_stencil: None,
                    multisample: triangle::multisample_state(antialiasing),
                    multiview_mask: None,
                    cache: crate::pipeline_cache::get(device).as_ref(),
                },
            );

            Self {
                pipeline,
                constants_layout,
            }
        }
    }
}

mod gradient {
    use crate::Buffer;
    use crate::graphics::Antialiasing;
    use crate::graphics::mesh;
    use crate::triangle;

    use std::sync::{Arc, OnceLock};

    #[derive(Debug, Clone)]
    pub struct Pipeline {
        /// Built when a gradient mesh is first drawn, since its shader is slow to compile.
        pipeline: Arc<OnceLock<Option<wgpu::RenderPipeline>>>,
        pub constants_layout: wgpu::BindGroupLayout,
        layout: wgpu::PipelineLayout,
        device: wgpu::Device,
        format: wgpu::TextureFormat,
        antialiasing: Option<Antialiasing>,
    }

    #[derive(Debug)]
    pub struct Layer {
        pub vertices: Buffer<mesh::GradientVertex2D>,
        pub uniforms: Buffer<triangle::Uniforms>,
        pub constants: wgpu::BindGroup,
    }

    impl Layer {
        pub fn new(device: &wgpu::Device, constants_layout: &wgpu::BindGroupLayout) -> Self {
            let vertices = Buffer::new(
                device,
                "iced_wgpu.triangle.gradient.vertex_buffer",
                triangle::INITIAL_VERTEX_COUNT,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            );

            let uniforms = Buffer::new(
                device,
                "iced_wgpu.triangle.gradient.uniforms",
                1,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            );

            let constants = Self::bind_group(device, &uniforms.raw, constants_layout);

            Self {
                vertices,
                uniforms,
                constants,
            }
        }

        pub fn bind_group(
            device: &wgpu::Device,
            uniform_buffer: &wgpu::Buffer,
            layout: &wgpu::BindGroupLayout,
        ) -> wgpu::BindGroup {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("iced_wgpu.triangle.gradient.bind_group"),
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: uniform_buffer,
                        offset: 0,
                        size: triangle::Uniforms::min_size(),
                    }),
                }],
            })
        }
    }

    impl Pipeline {
        pub fn new(
            device: &wgpu::Device,
            format: wgpu::TextureFormat,
            antialiasing: Option<Antialiasing>,
        ) -> Self {
            let constants_layout =
                device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("iced_wgpu.triangle.gradient.bind_group_layout"),
                    entries: &[triangle::Uniforms::entry()],
                });

            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("iced_wgpu.triangle.gradient.pipeline_layout"),
                bind_group_layouts: &[Some(&constants_layout)],
                immediate_size: 0,
            });

            Self {
                pipeline: Arc::default(),
                constants_layout,
                layout,
                device: device.clone(),
                format,
                antialiasing,
            }
        }

        pub fn pipeline(&self) -> Option<&wgpu::RenderPipeline> {
            crate::pipeline_cache::used(crate::pipeline_cache::TRIANGLE_GRADIENT);
            self.pipeline
                .get_or_init(|| {
                    let name = "triangle gradient pipeline";
                    let pipeline = crate::debug::trace::with(name, || {
                        crate::engine::refusable(&self.device, name, || self.build())
                    });
                    crate::pipeline_cache::built(&self.device);
                    pipeline
                })
                .as_ref()
        }

        fn build(&self) -> wgpu::RenderPipeline {
            let (device, format, antialiasing) = (&self.device, self.format, self.antialiasing);

            let shader = crate::shader::TRIANGLE_GRADIENT
                .create(device, "iced_wgpu.triangle.gradient.shader");

            crate::profile::render_pipeline(
                device,
                &wgpu::RenderPipelineDescriptor {
                    label: Some("iced_wgpu.triangle.gradient.pipeline"),
                    layout: Some(&self.layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("gradient_vs_main"),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: std::mem::size_of::<mesh::GradientVertex2D>() as u64,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &wgpu::vertex_attr_array!(
                                // Position
                                0 => Float32x2,
                                // Colors 1-2
                                1 => Uint32x4,
                                // Colors 3-4
                                2 => Uint32x4,
                                // Colors 5-6
                                3 => Uint32x4,
                                // Colors 7-8
                                4 => Uint32x4,
                                // Offsets
                                5 => Uint32x4,
                                // Direction
                                6 => Float32x4,
                                // Gradient type
                                7 => Uint32
                            ),
                        })],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some("gradient_fs_main"),
                        targets: &[Some(triangle::fragment_target(format))],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    }),
                    primitive: triangle::primitive_state(),
                    depth_stencil: None,
                    multisample: triangle::multisample_state(antialiasing),
                    multiview_mask: None,
                    cache: crate::pipeline_cache::get(device).as_ref(),
                },
            )
        }
    }
}

#[cfg(test)]
mod shelf_tests {
    use super::*;

    #[test]
    fn a_band_runs_from_a_power_of_two_to_the_next() {
        let frame = Size::new(2560, 1600);
        let hull = |x, y, width, height| Rectangle {
            x,
            y,
            width,
            height,
        };

        assert_eq!(
            band(&hull(1100, 300, 200, 100), frame),
            Some(hull(1024, 256, 1024, 256))
        );
        // The last band ends with the frame.
        assert_eq!(
            band(&hull(2100, 1100, 100, 100), frame),
            Some(hull(2048, 1024, 512, 576))
        );
        // Across a power of two, or from the edge, nothing may move.
        assert_eq!(band(&hull(1000, 300, 100, 100), frame), None);
        assert_eq!(band(&hull(1100, 200, 100, 100), frame), None);
        assert_eq!(band(&hull(0, 300, 100, 100), frame), None);
        assert_eq!(band(&hull(2500, 1100, 100, 100), frame), None);
    }

    #[test]
    fn nothing_on_a_page_overlaps() {
        let size = Size::new(100, 60);
        let mut shelves = Shelves::new(size, 2, 2);
        let mut placed: Vec<(usize, Rectangle<u32>)> = Vec::new();

        for (width, height) in [(40, 30), (40, 28), (40, 20), (100, 20), (10, 10), (90, 9)] {
            let Some((page, at)) = shelves.place(Size::new(width, height)) else {
                continue;
            };
            let taken = Rectangle {
                x: at.x,
                y: at.y,
                width,
                height,
            };
            assert!(at.x + width <= size.width && at.y + height <= size.height);
            assert!(
                placed
                    .iter()
                    .all(|(other, there)| *other != page || !overlaps(there, &taken))
            );
            placed.push((page, taken));
        }

        assert_eq!(placed.len(), 6);
        assert_eq!(shelves.pages().len(), 2);
    }

    #[test]
    fn what_is_too_large_finds_no_room() {
        let mut shelves = Shelves::new(Size::new(100, 60), 0, 1);

        assert_eq!(shelves.place(Size::new(101, 10)), None);
        assert!(shelves.place(Size::new(100, 60)).is_some());
        assert_eq!(shelves.place(Size::new(1, 1)), None);
    }

    #[test]
    fn a_mesh_reaches_the_pixels_around_its_triangles() {
        let size = Size::new(200, 100);
        let projection = Transformation::orthographic(200, 100);
        let reach = reach([[10.0, 20.0], [30.0, 25.5]].into_iter(), projection);

        assert_eq!(
            on_pixels(reach.expect("two points"), size),
            Some(Rectangle {
                x: 9,
                y: 18,
                width: 22,
                height: 9,
            })
        );
        assert_eq!(super::reach(std::iter::empty(), projection), None);
    }
}
