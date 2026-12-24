//! Composited groups: drawn into a texture of their own, then composited once.
//!
//! An opacity group (see [`crate::graphics::opacity`]) is drawn where it lands
//! and composited at its opacity, or through its stretch. A group with a
//! [`Picture`] (see [`crate::graphics::group`]) is drawn in the corner of a
//! texture no larger than the picture, and composited through its matrix.
use crate::core::renderer::{Blend, Tile};
use crate::core::{Matrix, Rectangle, Size, Transformation};
use crate::filter::Filters;
use crate::glass;
use crate::graphics::Viewport;
use crate::graphics::group::{self, Picture};
use crate::graphics::opacity::{Region, Walk};

use wgpu::util::DeviceExt;

/// How many frames' worth of pixels the textures may hold together before groups take larger ones
/// than they need, to share them. Past [`MOST_HELD_FRAMES`], a group is left out.
const MAX_HELD_FRAMES: u64 = 8;

/// How many the textures ever hold together. The groups open at once take no more than a few
/// frames (see [`crate::graphics::group`]), so with what a frame holds until its end there is
/// always one left for the next.
const MOST_HELD_FRAMES: u64 = 24;

/// How many frames a texture outlives its last use.
const GRACE: u32 = 2;

/// The textures of the groups, reused within a frame and from frame to frame.
#[derive(Debug, Default)]
pub struct Pool {
    free: Vec<Target>,
    in_use: u64,
    /// The glass the frame's own pass filtered, by its place among the plans.
    pub glass: Vec<(usize, Target)>,
}

/// A texture a group is drawn on.
#[derive(Debug)]
pub struct Target {
    view: wgpu::TextureView,
    size: Size<u32>,
    unused: u32,
}

impl Target {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, size: Size<u32>) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("iced_wgpu.group.texture"),
            size: wgpu::Extent3d {
                width: size.width,
                height: size.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });

        Self {
            view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            size,
            unused: 0,
        }
    }

    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// The part of `size` that is on the target.
    pub fn clip(&self, size: Size<u32>) -> Size<u32> {
        Size::new(
            size.width.min(self.size.width),
            size.height.min(self.size.height),
        )
    }

    pub fn area(&self) -> u64 {
        area(self.size)
    }
}

fn area(size: Size<u32>) -> u64 {
    u64::from(size.width) * u64::from(size.height)
}

impl Pool {
    /// Starts a frame: drops the textures the last frames did not use. What
    /// keeps some for longer says how many pixels those `hold`.
    pub fn trim(&mut self, hold: u64) {
        self.in_use = hold;
        self.free.retain_mut(|target| {
            target.unused += 1;
            target.unused <= GRACE
        });
    }

    /// How many pixels the free textures hold.
    #[cfg(all(test, feature = "css"))]
    pub fn pixels(&self) -> u64 {
        self.free.iter().map(Target::area).sum()
    }

    /// A texture that holds at least `size`, and not much more while there is
    /// room. One pixel of it, if it is a `picture` there is no room for at all.
    pub fn acquire(
        &mut self,
        compositor: Compositor<'_>,
        size: Size<u32>,
        exact: bool,
        picture: bool,
    ) -> Target {
        let mut target = match self.find(compositor, size, exact, picture) {
            Ok(index) => self.free.swap_remove(index),
            Err(wanted) => Target::new(compositor.device, compositor.format, wanted),
        };

        target.unused = 0;
        self.in_use += target.area();
        target
    }

    /// Whether `picture` can have a texture this frame. The driver may refuse a new one, as it
    /// may a pipeline, and drawing on it would void the frame; one it makes waits in the pool.
    #[cfg(feature = "css")]
    pub fn reserve(&mut self, compositor: Compositor<'_>, picture: &Picture) -> bool {
        let (size, exact) = wants(Some(picture), compositor);
        match self.find(compositor, size, exact, true) {
            Ok(_) => true,
            Err(wanted) => crate::engine::refusable(compositor.device, "group texture", || {
                Target::new(compositor.device, compositor.format, wanted)
            })
            .map(|target| self.free.push(target))
            .is_some(),
        }
    }

    /// The free texture that fits `size`, or the size of a new one, after making room for it.
    fn find(
        &mut self,
        compositor: Compositor<'_>,
        size: Size<u32>,
        exact: bool,
        picture: bool,
    ) -> Result<usize, Size<u32>> {
        let frame = compositor.viewport.physical_size();
        let size = Size::new(size.width.max(1), size.height.max(1));
        let wanted = if exact {
            size
        } else {
            // Steps, so that a group that grows reuses its texture.
            let step = |length: u32, most: u32| length.next_multiple_of(64).min(most.max(length));
            Size::new(
                step(size.width, frame.width),
                step(size.height, frame.height),
            )
        };

        let fits = |target: &Target| {
            if exact {
                target.size == size
            } else {
                target.size.width >= size.width
                    && target.size.height >= size.height
                    && target.area() <= 4 * area(wanted)
            }
        };
        let best = self
            .free
            .iter()
            .enumerate()
            .filter(|(_, target)| fits(target))
            .min_by_key(|(_, target)| target.area())
            .map(|(index, _)| index);
        if let Some(index) = best {
            return Ok(index);
        }

        let whole = area(frame).max(area(wanted));
        let limit = MAX_HELD_FRAMES * whole;
        let most = MOST_HELD_FRAMES * whole;
        let held = |pool: &Self, wanted: Size<u32>| {
            pool.in_use + pool.free.iter().map(Target::area).sum::<u64>() + area(wanted)
        };
        // The textures of earlier frames make room for this one's.
        if held(self, wanted) > limit {
            self.free.retain(|target| target.unused == 0);
        }
        if !picture || held(self, wanted) <= limit {
            return Err(wanted);
        }
        if exact {
            return Err(if held(self, wanted) > most {
                Size::new(1, 1)
            } else {
                wanted
            });
        }

        // One this frame is done with, however large, or one that every later group fits on: only
        // the groups inside one another take more than one of those.
        let holds =
            |target: &Target| target.size.width >= size.width && target.size.height >= size.height;
        if let Some((index, _)) = self
            .free
            .iter()
            .enumerate()
            .filter(|(_, target)| holds(target))
            .min_by_key(|(_, target)| target.area())
        {
            return Ok(index);
        }
        let shared = Size::new(
            wanted.width.max(frame.width),
            wanted.height.max(frame.height),
        );
        Err([shared, wanted]
            .into_iter()
            .find(|size| held(self, *size) <= most)
            .unwrap_or(Size::new(1, 1)))
    }

    /// Gives back a texture nothing draws on anymore.
    pub fn release(&mut self, target: Target) {
        self.in_use = self.in_use.saturating_sub(target.area());
        self.free.push(target);
    }
}

/// What composites a group: the device, its pipelines and the frame's size.
#[derive(Clone, Copy)]
pub struct Compositor<'a> {
    pub device: &'a wgpu::Device,
    pub format: wgpu::TextureFormat,
    pub engine: &'a crate::Engine,
    pub pictures: &'a [Picture],
    /// For each picture drawn straight onto the target below instead, where
    /// it can draw there.
    pub direct: &'a [Option<Rectangle<u32>>],
    /// For each picture, around what its layers draw, in its lengths: under
    /// perspective, a browser smooths only that outline, on the target's
    /// pixels.
    pub outlines: &'a [Option<Rectangle>],
    pub glass: &'a glass::State,
    pub viewport: &'a Viewport,
}

#[derive(Debug)]
struct Open {
    region: Region,
    /// None for a group drawn straight onto the target below.
    target: Option<Target>,
    /// Where a group drawn straight onto the target below can draw there.
    scissor: Rectangle<u32>,
    /// Nothing was drawn on it yet, not even the clear colour.
    fresh: bool,
}

/// The groups open in one walk over the layers, drawn onto one target. The
/// main pass and every offscreen effect pass keep one each, so a group is
/// composited by whichever pass draws its layers.
#[derive(Debug)]
pub struct Pass {
    walk: Walk,
    base: wgpu::TextureView,
    /// Whether the base can be sampled.
    sampled: bool,
    frame: Size<u32>,
    open: Vec<Open>,
    /// The layer whose groups are open already.
    opened: Option<usize>,
    /// The glass still to draw, the last first.
    glass: Vec<Due>,
    /// Whether what it filters is kept for the next frames.
    keeps: bool,
}

/// Glass a pass has yet to draw.
#[derive(Debug)]
struct Due {
    layer: usize,
    plan: usize,
    filtered: Filtered,
}

#[derive(Debug)]
enum Filtered {
    /// Not yet.
    No,
    /// By an earlier frame.
    Kept,
    Now(Target),
}

impl Pass {
    /// A walk over `regions`, drawing onto `base` outside any group. Groups
    /// blend with it if it can be sampled.
    pub fn new(
        regions: &[Region],
        base: &wgpu::TextureView,
        sampled: bool,
        viewport: &Viewport,
        glass: &glass::State,
    ) -> Self {
        let walk = if glass.plans().is_empty() {
            Walk::new(regions)
        } else {
            let groups: Vec<_> = regions
                .iter()
                .filter(|region| !glass.is_glass(region))
                .copied()
                .collect();
            Walk::new(&groups)
        };
        let due = glass.plans().iter().enumerate().rev();
        Self {
            walk,
            glass: due
                .map(|(index, plan)| Due {
                    layer: plan.layer(),
                    plan: index,
                    filtered: if plan.is_kept() {
                        Filtered::Kept
                    } else {
                        Filtered::No
                    },
                })
                .collect(),
            keeps: false,
            base: base.clone(),
            sampled,
            frame: viewport.physical_size(),
            open: Vec::new(),
            opened: None,
        }
    }

    /// Keeps the glass it filters for the next frames.
    pub fn keeping(mut self) -> Self {
        self.keeps = true;
        self
    }

    /// Whether the glass at `layer` has to see what is below it first.
    fn looks_at(&mut self, layer: usize) -> bool {
        // What was skipped is drawn by another pass.
        while self.glass.last().is_some_and(|due| due.layer < layer) {
            let _ = self.glass.pop();
        }
        self.glass
            .last()
            .is_some_and(|due| due.layer == layer && matches!(due.filtered, Filtered::No))
    }

    /// Filters what the glass at `layer` sees, and with it every later one
    /// that will see no more than it does now.
    fn look(
        &mut self,
        layer: usize,
        pool: &mut Pool,
        compositor: Compositor<'_>,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        if !self.looks_at(layer) {
            return;
        }
        let plans = compositor.glass.plans();
        let mut glass = std::mem::take(&mut self.glass);
        let turn = glass.last().map(|due| plans[due.plan].turn());
        let scale_factor = compositor.viewport.scale_factor();

        for due in glass.iter_mut().rev() {
            let plan = &plans[due.plan];
            if !matches!(due.filtered, Filtered::No) || Some(plan.turn()) != turn {
                continue;
            }
            let picture = &compositor.pictures[plan.picture()];
            let size = physical_size(picture, scale_factor);
            let target = pool.acquire(compositor, size, false, true);
            let area = target.clip(size);
            let mut pass = begin_pass(
                encoder,
                &target.view,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            );
            pass.set_scissor_rect(0, 0, area.width, area.height);
            for (region, seen) in plan.looks() {
                let (view, held) = match region {
                    // A group not open yet has nothing in it, and one drawn
                    // ahead of this pass is on its base already.
                    Some(region) => match self.open.iter().find(|open| open.region == *region) {
                        Some(Open {
                            target: Some(target),
                            fresh: false,
                            ..
                        }) => (&target.view, target.size),
                        _ => continue,
                    },
                    None if self.sampled => (&self.base, self.frame),
                    None => continue,
                };
                if let Some(pipeline) = compositor.engine.glass_pipeline() {
                    pipeline.look(compositor, &mut pass, view, held, seen);
                }
            }
            drop(pass);

            let target = Filters {
                pool,
                compositor,
                encoder,
                parts: None,
                repeats: true,
            }
            .run(target, size, &picture.filters, None);
            due.filtered = Filtered::Now(target);
        }
        self.glass = glass;
    }

    /// Whether glass is drawn at `layer`.
    pub fn puts_at(&self, layer: usize) -> bool {
        self.glass.last().is_some_and(|due| due.layer <= layer)
    }

    /// Draws the glass at `layer` on the target, in `pass`.
    pub fn put(
        &mut self,
        layer: usize,
        pool: &mut Pool,
        compositor: Compositor<'_>,
        pass: &mut wgpu::RenderPass<'_>,
    ) {
        while let Some(due) = self.glass.pop_if(|due| due.layer <= layer) {
            let plan = &compositor.glass.plans()[due.plan];
            let picture = &compositor.pictures[plan.picture()];
            let source = match &due.filtered {
                Filtered::Now(target) => Some(target),
                Filtered::Kept => plan.kept(),
                Filtered::No => None,
            };
            let size = physical_size(picture, compositor.viewport.scale_factor());
            // One the pool had no room for is left out.
            let source = source.filter(|source| source.clip(size) == size);
            let scissor = plan
                .scissor(picture, compositor.viewport)
                .map(|scissor| self.within(scissor))
                .filter(|scissor| scissor.width > 0 && scissor.height > 0);
            if due.layer == layer
                && let (Some(source), Some(scissor)) = (source, scissor)
                && let Some(pipeline) = compositor.engine.glass_pipeline()
            {
                pipeline.put(compositor, pass, &source.view, picture, plan, scissor);
            }
            if let Filtered::Now(target) = due.filtered {
                if self.keeps {
                    pool.glass.push((due.plan, target));
                } else {
                    pool.release(target);
                }
            }
        }
    }

    /// Where a layer draws: the innermost open group, or the base.
    pub fn target(&self) -> &wgpu::TextureView {
        self.texture().map_or(&self.base, |target| &target.view)
    }

    /// The texture of the innermost group that has one.
    fn texture(&self) -> Option<&Target> {
        self.open.iter().rev().find_map(|open| open.target.as_ref())
    }

    /// The part of a layer's clip that is on the target.
    pub fn clip(&self, scissor: Rectangle<u32>) -> Rectangle<u32> {
        // A layer drawn through a matrix is clipped where it lands.
        let scissor = match self.open.last() {
            Some(open) if open.target.is_none() => open.scissor,
            _ => scissor,
        };
        self.within(scissor)
    }

    /// The part of `scissor` that is on the target.
    fn within(&self, scissor: Rectangle<u32>) -> Rectangle<u32> {
        let Some(target) = self.texture() else {
            return scissor;
        };
        let x = scissor.x.min(target.size.width);
        let y = scissor.y.min(target.size.height);

        Rectangle {
            x,
            y,
            width: scissor.width.min(target.size.width - x),
            height: scissor.height.min(target.size.height - y),
        }
    }

    /// Whether a group ends by `layer`, or one starts at it.
    pub fn changes_at(&mut self, layer: usize) -> bool {
        self.closes_at(layer) || self.opens_at(layer)
    }

    /// Whether a group starts at `layer`, or glass that has yet to see what
    /// is below it.
    pub fn opens_at(&mut self, layer: usize) -> bool {
        self.looks_at(layer)
            || (self.opened != Some(layer) && self.walk.opening(layer).next().is_some())
    }

    /// Closes the innermost groups that end by `layer` and are drawn straight
    /// onto the target below: they need no pass of their own.
    pub fn close_direct(&mut self, layer: usize) {
        while self
            .open
            .last()
            .is_some_and(|open| open.region.end <= layer && open.target.is_none())
        {
            let _ = self.open.pop();
        }
    }

    /// Opens the groups that start at `layer` when every one is drawn
    /// straight onto the target below, so that the pass goes on. Returns
    /// whether it did.
    pub fn open_direct(&mut self, layer: usize, compositor: Compositor<'_>) -> bool {
        let scissor = |region: &Region| {
            region
                .picture()
                .and_then(|picture| compositor.direct.get(picture).copied().flatten())
        };
        if self.closes_at(layer)
            || !self.opens_at(layer)
            || self.looks_at(layer)
            || !self
                .walk
                .opening(layer)
                .all(|region| scissor(region).is_some())
        {
            return false;
        }
        self.opened = Some(layer);
        for region in self.walk.opening(layer) {
            self.open.push(Open {
                region: *region,
                target: None,
                scissor: scissor(region).unwrap_or_default(),
                fresh: false,
            });
        }
        true
    }

    /// Closes and opens the groups at `layer` drawn straight onto the target
    /// below, as far as no group with a texture of its own comes first.
    pub fn step_direct(&mut self, layer: usize, compositor: Compositor<'_>) {
        self.close_direct(layer);
        let _ = self.open_direct(layer, compositor);
    }

    /// Whether a group ends by `layer`.
    pub fn closes_at(&self, layer: usize) -> bool {
        self.open
            .last()
            .is_some_and(|open| open.region.end <= layer)
    }

    /// Begins a render pass on the target that keeps what is already there.
    pub fn begin<'a>(&mut self, encoder: &'a mut wgpu::CommandEncoder) -> wgpu::RenderPass<'a> {
        #[cfg(test)]
        crate::pass_tests::resumed();
        let fresh = self
            .open
            .iter_mut()
            .rev()
            .find(|open| open.target.is_some())
            .is_some_and(|open| std::mem::take(&mut open.fresh));

        let load = if fresh {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };
        self.pass(encoder, load)
    }

    /// Goes on with the target after a pass on another one.
    pub fn resume<'a>(&self, encoder: &'a mut wgpu::CommandEncoder) -> wgpu::RenderPass<'a> {
        self.pass(encoder, wgpu::LoadOp::Load)
    }

    fn pass<'a>(
        &self,
        encoder: &'a mut wgpu::CommandEncoder,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> wgpu::RenderPass<'a> {
        let mut pass = begin_pass(encoder, self.target(), load);

        // Every pipeline draws as if on the whole frame. A smaller texture is
        // its top left corner.
        if self
            .texture()
            .is_some_and(|target| target.size != self.frame)
        {
            pass.set_viewport(
                0.0,
                0.0,
                self.frame.width as f32,
                self.frame.height as f32,
                0.0,
                1.0,
            );
        }

        pass
    }

    /// Composites every group that ends by `layer` onto the target below it.
    pub fn close(
        &mut self,
        layer: usize,
        pool: &mut Pool,
        compositor: Compositor<'_>,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        while self.closes_at(layer) {
            let Some(Open {
                region,
                target,
                fresh,
                ..
            }) = self.open.pop()
            else {
                break;
            };
            // Its layers are on the target below already.
            let Some(target) = target else {
                continue;
            };

            // A group the pool had no room for is left out.
            let lost = region.picture().is_some() && target.size == Size::new(1, 1);
            // A mask with nothing in it clears everything.
            let empty = fresh
                && region
                    .picture()
                    .is_none_or(|picture| compositor.pictures[picture].blend != Blend::Mask);
            if empty || lost {
                pool.release(target);
                continue;
            }

            let mut target = target;
            if let Some(index) = region.picture() {
                let picture = &compositor.pictures[index];
                if fresh {
                    drop(begin_pass(
                        encoder,
                        &target.view,
                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    ));
                }
                let outline = compositor.outlines.get(index).copied().flatten();
                if !picture.filters.is_empty() {
                    let scale_factor = compositor.viewport.scale_factor();
                    let size = physical_size(picture, scale_factor);
                    target = Filters {
                        pool,
                        compositor,
                        encoder,
                        parts: None,
                        repeats: false,
                    }
                    .run(
                        target,
                        size,
                        &picture.filters,
                        outline.map(|outline| outline * scale_factor),
                    );
                }
                self.composite(picture, outline, &target, pool, compositor, encoder);
            } else {
                if self
                    .open
                    .iter()
                    .rev()
                    .find(|open| open.target.is_some())
                    .is_some_and(|open| open.fresh)
                {
                    drop(self.begin(encoder));
                }
                if let Some(pipeline) = compositor.engine.cached_draw_pipeline() {
                    pipeline.render_stretched(
                        compositor.device,
                        encoder,
                        &target.view,
                        self.target(),
                        Rectangle::with_size(compositor.viewport.logical_size()),
                        region.opacity,
                        region.stretch,
                        compositor.viewport,
                    );
                }
            }
            pool.release(target);
        }
    }

    /// Draws a finished picture onto the target.
    fn composite(
        &mut self,
        picture: &Picture,
        outline: Option<Rectangle>,
        source: &Target,
        pool: &mut Pool,
        compositor: Compositor<'_>,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        let scale_factor = compositor.viewport.scale_factor();
        let frame = Rectangle::<f32>::from(Rectangle::with_size(self.frame));
        // A tiled picture covers its whole area, and a mask its whole clip.
        let Some(scissor) = (picture.area() * scale_factor)
            .expand(1.0)
            .intersection(&(picture.clip * scale_factor))
            .and_then(|area| area.intersection(&frame))
            .and_then(Rectangle::snap)
            .map(|scissor| self.clip(scissor))
            .filter(|scissor| scissor.width > 0 && scissor.height > 0)
        else {
            return;
        };

        // Without its pipeline the picture is left out.
        let Some(pipeline) = compositor.engine.group_pipeline() else {
            return;
        };

        let sampled = self.sampled || self.texture().is_some();
        let below = (group::blends(picture.blend) && sampled).then(|| {
            let size = self.texture().map_or(self.frame, |target| target.size);
            let view = self.target().clone();
            Filters {
                pool,
                compositor,
                encoder,
                parts: None,
                repeats: false,
            }
            .copy(&view, size)
        });

        let bindings = pipeline.bind(compositor, picture, outline, source, below.as_ref());
        let mut pass = self.begin(encoder);

        pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
        pass.set_pipeline(match picture.blend {
            _ if picture.tile.is_some() => &pipeline.tiles,
            Blend::Mask => &pipeline.mask,
            Blend::PlusLighter => &pipeline.lighter,
            Blend::DestinationOut => &pipeline.destination_out,
            Blend::Xor => &pipeline.xor,
            Blend::SourceAtop => &pipeline.source_atop,
            Blend::DestinationOver => &pipeline.destination_over,
            _ if below.is_some() => &pipeline.blend,
            _ => &pipeline.over,
        });
        pass.set_bind_group(0, &bindings, &[]);
        crate::profile::draw_call();
        pass.draw(0..6, 0..1);
        drop(pass);

        if let Some(below) = below {
            pool.release(below);
        }
    }

    /// Opens the groups that start at `layer`, outermost first, and has the
    /// glass there see what is below it.
    pub fn open(
        &mut self,
        layer: usize,
        pool: &mut Pool,
        compositor: Compositor<'_>,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        self.open_groups(layer, pool, compositor);
        self.look(layer, pool, compositor, encoder);
    }

    fn open_groups(&mut self, layer: usize, pool: &mut Pool, compositor: Compositor<'_>) {
        if self.opened == Some(layer) {
            return;
        }
        self.opened = Some(layer);
        for region in self.walk.opening(layer) {
            if let Some(scissor) = region
                .picture()
                .and_then(|picture| compositor.direct.get(picture).copied().flatten())
            {
                self.open.push(Open {
                    region: *region,
                    target: None,
                    scissor,
                    fresh: false,
                });
                continue;
            }
            let picture = region
                .picture()
                .map(|picture| &compositor.pictures[picture]);
            let (size, exact) = wants(picture, compositor);
            let target = pool.acquire(compositor, size, exact, picture.is_some());
            self.open.push(Open {
                region: *region,
                target: Some(target),
                scissor: Rectangle::default(),
                fresh: true,
            });
        }
    }

    /// Closes the groups at `layer`, then opens those starting there.
    pub fn step(
        &mut self,
        layer: usize,
        pool: &mut Pool,
        compositor: Compositor<'_>,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        self.close(layer, pool, compositor, encoder);
        self.open(layer, pool, compositor, encoder);
    }

    /// Composites every group still open.
    pub fn finish(
        &mut self,
        pool: &mut Pool,
        compositor: Compositor<'_>,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        self.close(usize::MAX, pool, compositor, encoder);
    }
}

pub(crate) fn begin_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'a> {
    #[cfg(test)]
    crate::pass_tests::began();

    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("iced_wgpu render pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: crate::profile::pass("iced_wgpu group pass", view)
            .as_ref()
            .map(crate::profile::Writes::get),
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// The size of a picture in whole pixels.
/// The size of the texture a group draws on, and whether it must be exactly that: a picture
/// draws in its corner, anything else on a texture the size of the frame.
fn wants(picture: Option<&Picture>, compositor: Compositor<'_>) -> (Size<u32>, bool) {
    match picture.filter(|picture| !picture.full) {
        Some(picture) => (
            physical_size(picture, compositor.viewport.scale_factor()),
            false,
        ),
        None => (compositor.viewport.physical_size(), true),
    }
}

pub fn physical_size(picture: &Picture, scale_factor: f32) -> Size<u32> {
    // The size is a whole number of pixels already, but for rounding.
    let pixels = |length: f32| (length * scale_factor - 1.0e-2).ceil().max(1.0) as u32;

    Size::new(pixels(picture.size.width), pixels(picture.size.height))
}

#[derive(Debug, Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
#[repr(C)]
struct Uniforms {
    /// From the unit square to where the picture lands, in clip space.
    matrix: [f32; 16],
    /// From the target to the unit square, in pixels.
    inverse: [f32; 16],
    /// The clip on the target, in pixels: x, y, width, height.
    clip: [f32; 4],
    /// The radii of the clip's corners, clockwise from the top left.
    radii: [f32; 4],
    /// xy: the part of the texture the picture fills. z: the opacity. w: how
    /// it is blended.
    params: [f32; 4],
    /// Where the tiles show: left, top, right and bottom, in tiles.
    area: [f32; 4],
    /// xy: how far a tile is from the next, in tiles. zw: half a pixel.
    step: [f32; 4],
    /// The lines the outline lands between on the target, in pixels: `a x +
    /// b y + c` is how far outside each one a point is.
    sides: [[f32; 4]; 4],
    /// Where the texture is sampled within the outline: left, top, right and
    /// bottom.
    inside: [f32; 4],
    /// x: 1 when the outline is smoothed.
    outlined: [f32; 4],
}

/// The pipeline that composites a picture.
#[derive(Debug, Clone)]
pub struct Pipeline {
    over: wgpu::RenderPipeline,
    lighter: wgpu::RenderPipeline,
    mask: wgpu::RenderPipeline,
    destination_out: wgpu::RenderPipeline,
    xor: wgpu::RenderPipeline,
    source_atop: wgpu::RenderPipeline,
    destination_over: wgpu::RenderPipeline,
    tiles: wgpu::RenderPipeline,
    blend: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

impl Pipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("iced_wgpu.group.sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("iced_wgpu.group.layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("iced_wgpu.group.pipeline_layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });

        let shader = crate::shader::GROUP.create(device, "iced_wgpu.group.shader");

        let pipeline = |vertex, fragment, blend| {
            crate::profile::render_pipeline(
                device,
                &wgpu::RenderPipelineDescriptor {
                    label: Some("iced_wgpu.group.pipeline"),
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some(vertex),
                        buffers: &[],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some(fragment),
                        targets: &[Some(wgpu::ColorTargetState {
                            format,
                            blend,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    }),
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: crate::pipeline_cache::get(device).as_ref(),
                },
            )
        };
        let component = |src_factor, dst_factor| wgpu::BlendComponent {
            src_factor,
            dst_factor,
            operation: wgpu::BlendOperation::Add,
        };
        let both = |component| wgpu::BlendState {
            color: component,
            alpha: component,
        };
        use wgpu::BlendFactor::{DstAlpha, One, OneMinusDstAlpha, OneMinusSrcAlpha};
        let compose = |src, dst| pipeline("vs_main", "fs_main", Some(both(component(src, dst))));

        Self {
            over: pipeline("vs_main", "fs_main", Some(crate::blend::OVER)),
            lighter: pipeline("vs_main", "fs_main", Some(both(component(One, One)))),
            tiles: pipeline("vs_mask", "fs_tiles", Some(crate::blend::OVER)),
            mask: pipeline("vs_mask", "fs_mask", Some(crate::blend::ERASE)),
            destination_out: pipeline("vs_main", "fs_main", Some(crate::blend::ERASE)),
            xor: compose(OneMinusDstAlpha, OneMinusSrcAlpha),
            source_atop: compose(DstAlpha, OneMinusSrcAlpha),
            destination_over: compose(OneMinusDstAlpha, One),
            blend: pipeline("vs_main", "fs_blend", None),
            layout,
            sampler,
        }
    }

    fn bind(
        &self,
        compositor: Compositor<'_>,
        picture: &Picture,
        outline: Option<Rectangle>,
        source: &Target,
        below: Option<&Target>,
    ) -> wgpu::BindGroup {
        let scale_factor = compositor.viewport.scale_factor();
        let frame = compositor.viewport.physical_size();
        let size = physical_size(picture, scale_factor);

        let m = picture.matrix.to_columns();
        let x = 2.0 * scale_factor / frame.width.max(1) as f32;
        let y = 2.0 * scale_factor / frame.height.max(1) as f32;
        let column = |i: usize, length: f32| {
            let w = m[i + 3];
            [
                (m[i] * x - w) * length,
                (w - m[i + 1] * y) * length,
                0.0,
                w * length,
            ]
        };
        let mut matrix = [0.0; 16];
        matrix[0..4].copy_from_slice(&column(0, size.width as f32 / scale_factor));
        matrix[4..8].copy_from_slice(&column(4, size.height as f32 / scale_factor));
        matrix[12..16].copy_from_slice(&column(12, 1.0));

        // A tile repeats at its own size, and any other picture on whole pixels.
        let across = if picture.tile.is_some() {
            picture.size * scale_factor
        } else {
            Size::new(size.width as f32, size.height as f32)
        };
        let tile = picture.tile.unwrap_or(Tile {
            area: Rectangle::with_size(picture.size),
            step: picture.size,
        });
        let inverse = (picture.matrix.within(Transformation::scale(scale_factor))
            * Matrix::scale(across.width, across.height))
        .inverse()
        .unwrap_or(Matrix::translate(-1.0, -1.0) * Matrix::scale(0.0, 0.0));

        let clip = picture.clip * scale_factor;
        let most = (clip.width.min(clip.height) / 2.0).max(0.0);
        let radii = picture.clip_radius.map_or([0.0; 4], |radius| {
            <[f32; 4]>::from(radius * scale_factor).map(|radius| radius.min(most))
        });

        // Under perspective, a browser smooths only the outline of what the
        // picture holds, on the target's pixels, and takes the colour of a
        // pixel it only partly covers from just inside it.
        let map = group::Homography::new(picture.matrix, scale_factor);
        let outline = outline
            .filter(|_| picture.tile.is_none() && picture.blend != Blend::Mask && !map.is_flat())
            .map(|outline| outline * scale_factor)
            .and_then(|outline| Some((outline, map.sides(outline)?)));
        let (sides, inside, smooth) = match outline {
            Some((outline, sides)) => {
                let (width, height) = (source.size.width as f32, source.size.height as f32);
                let first = |start: f32| group::inside(f32::MIN, start, 0.0, 0.0);
                let last = |start: f32, length: f32| group::inside(f32::MAX, start, length, 0.0);
                (
                    sides.map(|[a, b, c]| [a, b, c, 0.0]),
                    [
                        first(outline.x) / width,
                        first(outline.y) / height,
                        last(outline.x, outline.width).max(first(outline.x)) / width,
                        last(outline.y, outline.height).max(first(outline.y)) / height,
                    ],
                    1.0,
                )
            }
            None => ([[0.0; 4]; 4], [0.0; 4], 0.0),
        };

        let uniforms = compositor
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("iced_wgpu.group.uniforms"),
                contents: bytemuck::bytes_of(&Uniforms {
                    matrix,
                    inverse: inverse.to_columns(),
                    clip: [clip.x, clip.y, clip.width, clip.height],
                    radii,
                    params: [
                        across.width / source.size.width as f32,
                        across.height / source.size.height as f32,
                        picture.opacity,
                        picture.blend as u32 as f32,
                    ],
                    area: [
                        tile.area.x / picture.size.width,
                        tile.area.y / picture.size.height,
                        (tile.area.x + tile.area.width) / picture.size.width,
                        (tile.area.y + tile.area.height) / picture.size.height,
                    ],
                    step: [
                        tile.step.width / picture.size.width,
                        tile.step.height / picture.size.height,
                        0.5 / across.width,
                        0.5 / across.height,
                    ],
                    sides,
                    inside,
                    outlined: [smooth, 0.0, 0.0, 0.0],
                }),
                usage: wgpu::BufferUsages::UNIFORM,
            });

        compositor
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("iced_wgpu.group.bindings"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniforms.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&source.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&below.unwrap_or(source).view),
                    },
                ],
            })
    }
}
