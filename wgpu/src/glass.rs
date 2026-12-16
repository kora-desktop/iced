//! Glass: what is below it, filtered, in its own shape (see [`crate::graphics::group::glass`]).
//!
//! Before the layers are drawn, [`State::plan`] finds when each piece of glass has to look at
//! what is below it. Pieces that nothing drawn between them reaches look together, so that the
//! frame's pass stops once for all of them, and one whose backdrop is as the last frame drew it
//! uses what it filtered then, and needs no stop.
use crate::core::renderer::Blend;
use crate::core::{Color, Rectangle, Size, Transformation};
use crate::damage::{self, Shot};
use crate::graphics::filter;
use crate::graphics::group::{Homography, Picture, Seen};
use crate::graphics::opacity::Region;
use crate::graphics::{Image, Viewport};
use crate::group::{Compositor, Pool, Target, physical_size};
use crate::layer::Layer;
use crate::quad::{WARP_CLIPS, WarpClip};

use wgpu::util::DeviceExt;

/// More places than this that a layer draws at are taken as one around them.
const MAX_AREAS: usize = 64;

/// Where a piece of glass is drawn, when a group around it is drawn straight onto the target
/// below.
#[derive(Debug, Clone)]
pub struct Place {
    /// From the pixels of the group's picture to the target's.
    pub map: Homography,
    /// What cuts it on the target.
    pub clips: Vec<WarpClip>,
    /// Where it can draw on the target, in pixels.
    pub scissor: Rectangle,
}

/// A piece of glass, and when it looks at what is below it.
#[derive(Debug)]
pub struct Plan {
    region: Region,
    picture: usize,
    looks: Vec<(Option<Region>, Seen)>,
    /// The layer before which it looks.
    turn: usize,
    place: Option<Place>,
    kept: Option<Target>,
}

impl Plan {
    /// The layer that holds its place among the others.
    pub fn layer(&self) -> usize {
        self.region.start
    }

    pub fn picture(&self) -> usize {
        self.picture
    }

    pub fn turn(&self) -> usize {
        self.turn
    }

    /// What it sees, from the bottom up: the groups it is in, none for the frame.
    pub fn looks(&self) -> &[(Option<Region>, Seen)] {
        &self.looks
    }

    pub fn is_kept(&self) -> bool {
        self.kept.is_some()
    }

    pub fn kept(&self) -> Option<&Target> {
        self.kept.as_ref()
    }

    /// Where it can draw on its target, in pixels.
    pub fn scissor(&self, picture: &Picture, viewport: &Viewport) -> Option<Rectangle<u32>> {
        let frame = Rectangle::<f32>::from(Rectangle::with_size(viewport.physical_size()));
        match &self.place {
            Some(place) => place.scissor.intersection(&frame)?.snap(),
            None => (picture.area() * viewport.scale_factor())
                .expand(1.0)
                .intersection(&(picture.clip * viewport.scale_factor()))?
                .intersection(&frame)?
                .snap(),
        }
    }
}

/// What an earlier frame filtered.
#[derive(Debug)]
struct Kept {
    seen: Vec<Seen>,
    size: Size<f32>,
    filters: Vec<filter::Step>,
    target: Target,
}

/// What the last frame with glass drew, up to its last piece.
#[derive(Debug)]
struct History {
    size: Size<u32>,
    scale_factor: f32,
    background: Option<Color>,
    regions: Vec<(Region, Option<Picture>)>,
    layers: Vec<Drawn>,
}

/// A layer as a frame drew it.
#[derive(Debug)]
struct Drawn {
    shot: Shot,
    images: Vec<Image>,
    /// Whether some image can look different in the next frame.
    unsettled: bool,
    /// Where its custom primitives draw, which are never the same.
    primitives: Vec<Rectangle>,
}

/// The glass of a frame, and what the next ones reuse of it.
#[derive(Debug, Default)]
pub struct State {
    plans: Vec<Plan>,
    kept: Vec<Kept>,
    history: Option<History>,
    /// Where a group around a piece is drawn straight onto the target below, by picture.
    pub places: Vec<(usize, Place)>,
    #[cfg(test)]
    reused: usize,
}

impl State {
    /// The pieces, in the order they are drawn.
    pub fn plans(&self) -> &[Plan] {
        &self.plans
    }

    pub fn is_glass(&self, region: &Region) -> bool {
        self.plans
            .binary_search_by_key(&region.start, Plan::layer)
            .is_ok_and(|at| self.plans[at].region == *region)
    }

    /// How many pixels it holds between frames.
    pub fn held(&self) -> u64 {
        self.kept.iter().map(|kept| kept.target.area()).sum()
    }

    /// How many pieces of the last frame used what an earlier one filtered.
    #[cfg(all(test, feature = "css"))]
    pub fn reused(&self) -> usize {
        self.reused
    }

    /// Finds when each piece of glass in `layers` looks at what is below it. A frame without
    /// glass only lets go of what an earlier one held. A `late` layer is drawn after the frame's
    /// own pass, on what that and the widgets' blurs left.
    pub fn plan(
        &mut self,
        layers: &[Layer],
        regions: &[Region],
        pictures: &[Picture],
        text: &mut crate::text::State,
        pending: impl Fn(&Image) -> bool,
        late: impl Fn(usize) -> bool,
        background: Option<Color>,
        viewport: &Viewport,
        pool: &mut Pool,
    ) {
        let kept = std::mem::take(&mut self.kept);
        let mut kept: Vec<Option<Kept>> = kept.into_iter().map(Some).collect();
        self.plans.clear();
        let mut glass: Vec<(Region, usize)> = regions
            .iter()
            .filter_map(|region| Some((*region, region.picture()?)))
            .filter(|(_, picture)| pictures[*picture].glass.is_some())
            .collect();
        glass.sort_by_key(|(region, _)| region.start);
        let Some((last, _)) = glass.last() else {
            self.history = None;
            for kept in kept.into_iter().flatten() {
                pool.release(kept.target);
            }
            return;
        };

        let scale_factor = viewport.scale_factor();
        let frame = Rectangle::with_size(viewport.logical_size());
        let before = self.history.take().filter(|history| {
            history.size == viewport.physical_size()
                && history.scale_factor == scale_factor
                && history.background == background
        });
        let drawn: Vec<Drawn> = layers
            .iter()
            .take(last.end)
            .enumerate()
            .map(|(index, layer)| {
                let before = before.as_ref().and_then(|before| before.layers.get(index));
                Drawn {
                    shot: Shot::of(layer, before.map(|before| &before.shot), text, scale_factor),
                    unsettled: layer.images.iter().any(&pending),
                    images: layer.images.iter().cloned().collect(),
                    primitives: layer
                        .primitives
                        .iter()
                        .map(|primitive| primitive.bounds)
                        .collect(),
                }
            })
            .collect();
        let all: Vec<(Region, Option<Picture>)> = regions
            .iter()
            .filter(|region| region.start < last.end)
            .map(|region| {
                let picture = region.picture().map(|picture| pictures[picture].clone());
                (*region, picture)
            })
            .collect();

        // Where each layer draws on the frame, and where it differs from the last one.
        let areas: Vec<Vec<Rectangle>> = (0..drawn.len())
            .map(|index| reaches(index, &drawn[index], &all, frame))
            .collect();
        let changes = match &before {
            Some(before) => changes(before, &drawn, &all, frame, last.end),
            None => vec![(0, frame)],
        };

        let mut filtered: Vec<(usize, Rectangle)> = Vec::new();
        let mut turn = None;
        for (region, index) in glass {
            let late = late(region.start);
            let picture = &pictures[index];
            let mut around: Vec<&(Region, Option<Picture>)> = all
                .iter()
                .filter(|(outer, _)| holds(outer, &region))
                .collect();
            around.reverse();
            let seen = picture.sees(
                &around
                    .iter()
                    .map(|(_, picture)| picture.as_ref())
                    .collect::<Vec<_>>(),
            );
            let foot = to_frame(picture.area(), around.iter().rev().copied())
                .and_then(|foot| foot.intersection(&frame))
                .unwrap_or_default()
                .expand(1.0);

            let still = !late
                && !changes
                    .iter()
                    .chain(&filtered)
                    .any(|(layer, area)| *layer < region.start && area.intersects(&foot));
            let same = |kept: &Kept| {
                still
                    && kept.seen == seen
                    && kept.size == picture.size
                    && kept.filters == picture.filters
            };
            let reused = kept
                .iter_mut()
                .find(|kept| kept.as_ref().is_some_and(same))
                .and_then(Option::take)
                .map(|kept| kept.target);

            if reused.is_none() {
                filtered.push((region.start, foot));
                // What reached it since the last look, or lands then: a group open at the look
                // that has ended since.
                let seen_then = !late
                    && turn.is_some_and(|turn: usize| {
                        let from = all
                            .iter()
                            .filter(|(group, _)| {
                                group.start <= turn && turn < group.end && group.end <= region.start
                            })
                            .map(|(group, _)| group.start)
                            .min()
                            .unwrap_or(turn);
                        !areas[from..region.start]
                            .iter()
                            .flatten()
                            .any(|area| area.intersects(&foot))
                    });
                if late {
                    turn = None;
                } else if !seen_then {
                    turn = Some(region.start);
                }
            }

            let place = self
                .places
                .iter()
                .find(|(place, _)| *place == index)
                .map(|(_, place)| place.clone());
            let mut looks: Vec<(Option<Region>, Seen)> = seen
                .into_iter()
                .map(|seen| (seen.group.map(|group| around[group].0), seen))
                .collect();
            looks.shrink_to_fit();
            self.plans.push(Plan {
                region,
                picture: index,
                looks,
                turn: turn.unwrap_or(region.start),
                place,
                kept: reused,
            });
        }

        for kept in kept.into_iter().flatten() {
            pool.release(kept.target);
        }
        #[cfg(test)]
        {
            self.reused = self.plans.iter().filter(|plan| plan.is_kept()).count();
        }
        self.history = Some(History {
            size: viewport.physical_size(),
            scale_factor,
            background,
            regions: all,
            layers: drawn,
        });
    }

    /// Keeps what the frame filtered for the next one.
    pub fn keep(&mut self, pictures: &[Picture], pool: &mut Pool) {
        let filtered = std::mem::take(&mut pool.glass);
        for (plan, target) in filtered {
            if let Some(plan) = self.plans.get_mut(plan) {
                plan.kept = Some(target);
            }
        }
        for plan in self.plans.drain(..) {
            let picture = &pictures[plan.picture];
            let Some(target) = plan.kept else { continue };
            self.kept.push(Kept {
                seen: plan.looks.into_iter().map(|(_, seen)| seen).collect(),
                size: picture.size,
                filters: picture.filters.clone(),
                target,
            });
        }
    }
}

/// Whether `outer` is around `inner`, which is a single layer.
fn holds(outer: &Region, inner: &Region) -> bool {
    outer != inner && outer.start <= inner.start && outer.end >= inner.end
}

/// Where `area` lands on the frame, through the groups `around` it, innermost first.
fn to_frame<'a>(
    area: Rectangle,
    around: impl Iterator<Item = &'a (Region, Option<Picture>)>,
) -> Option<Rectangle> {
    let mut area = area;
    for (region, picture) in around {
        if region.stretch.is_some() {
            return Some(Rectangle::INFINITE);
        }
        let Some(picture) = picture else { continue };
        let reach = filter::reach(&picture.filters);
        // Behind the viewer part of it can land anywhere.
        let landed = picture
            .matrix
            .bounds(area.expand(reach))
            .unwrap_or(Rectangle::INFINITE);
        area = match picture.tile {
            Some(_) => picture.clip,
            None => landed.intersection(&picture.clip)?,
        };
    }
    Some(area)
}

/// The groups around layer `index`, innermost first. Groups are recorded as they end.
fn around(
    index: usize,
    regions: &[(Region, Option<Picture>)],
) -> impl Iterator<Item = &(Region, Option<Picture>)> {
    regions
        .iter()
        .filter(move |(region, _)| region.start <= index && index < region.end)
}

/// Where layer `index` draws on the frame, and what the groups that end with it clear.
fn reaches(
    index: usize,
    drawn: &Drawn,
    regions: &[(Region, Option<Picture>)],
    frame: Rectangle,
) -> Vec<Rectangle> {
    let mut areas: Vec<Rectangle> = drawn
        .shot
        .areas()
        .filter_map(|area| area.intersection(&drawn.shot.bounds()))
        .chain(drawn.primitives.iter().copied())
        .collect();
    if areas.len() > MAX_AREAS {
        areas = vec![damage::union(&areas)];
    }
    let mut areas: Vec<Rectangle> = areas
        .into_iter()
        .filter_map(|area| to_frame(area, around(index, regions)))
        .collect();
    for (at, (region, picture)) in regions.iter().enumerate() {
        let Some(picture) = picture.as_ref().filter(|_| region.end == index + 1) else {
            continue;
        };
        // Glass draws without a layer of its own drawing anything, and a mask clears what it
        // does not cover.
        if picture.glass.is_some() || picture.blend == Blend::Mask {
            let outer = regions[at + 1..]
                .iter()
                .filter(|(outer, _)| outer.start <= region.start && region.end <= outer.end);
            areas.extend(to_frame(picture.area(), outer));
        }
    }
    areas.retain(|area| area.intersects(&frame));
    areas
}

/// Where the frame differs from the one `before`, each with the layer it differs from.
fn changes(
    before: &History,
    drawn: &[Drawn],
    regions: &[(Region, Option<Picture>)],
    frame: Rectangle,
    end: usize,
) -> Vec<(usize, Rectangle)> {
    let mut changes = Vec::new();
    // Glass itself changes only with what is below it.
    let groups = |regions: &[(Region, Option<Picture>)]| -> Vec<usize> {
        let mut order: Vec<usize> = (0..regions.len()).collect();
        order.sort_by_key(|at| (regions[*at].0.start, std::cmp::Reverse(*at)));
        order
    };
    let (then, now) = (groups(&before.regions), groups(regions));
    let mut whole = end;
    for at in 0..then.len().max(now.len()) {
        let old = then.get(at).map(|at| (*at, &before.regions[*at]));
        let new = now.get(at).map(|at| (*at, &regions[*at]));
        let (Some((old_at, old)), Some((new_at, new))) = (old, new) else {
            let start = old.or(new).map_or(end, |(_, (region, _))| region.start);
            whole = whole.min(start);
            break;
        };
        let last = |region: &Region| region.end.min(end);
        if old.0.start != new.0.start || last(&old.0) != last(&new.0) {
            whole = whole.min(old.0.start.min(new.0.start));
            break;
        }
        if old.0.opacity != new.0.opacity
            || old.0.stretch != new.0.stretch
            || !alike(old.1.as_ref(), new.1.as_ref())
        {
            for (at, (region, picture), all) in
                [(old_at, old, &before.regions[..]), (new_at, new, regions)]
            {
                let outer = all[at + 1..]
                    .iter()
                    .filter(|(outer, _)| outer.start <= region.start && region.end <= outer.end);
                let area = match picture {
                    Some(picture) => to_frame(picture.area(), outer),
                    None => Some(frame),
                };
                changes.extend(area.map(|area| (region.start, area)));
            }
        }
    }

    let mut damage = Vec::new();
    for (index, now) in drawn.iter().enumerate() {
        let Some(then) = before.layers.get(index) else {
            whole = whole.min(index);
            break;
        };
        if index >= whole {
            break;
        }
        let settled = !now.unsettled && !then.unsettled && now.images == then.images;
        damage::layer(&then.shot, &now.shot, !settled, &mut damage);
        damage.extend(now.primitives.iter().chain(&then.primitives));
        changes.extend(
            damage
                .drain(..)
                .filter_map(|area| to_frame(area, around(index, regions)))
                .map(|area| (index, area)),
        );
    }
    if whole < end {
        changes.push((whole, frame));
    }
    changes
}

/// Whether two groups draw what is in them the same.
fn alike(then: Option<&Picture>, now: Option<&Picture>) -> bool {
    match (then, now) {
        (None, None) => true,
        (Some(then), Some(now)) => then == now,
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, Default, bytemuck::Zeroable, bytemuck::Pod)]
#[repr(C)]
struct Uniforms {
    source: [[f32; 4]; 3],
    shape: [f32; 4],
    shape_radii: [f32; 4],
    backs: [[[f32; 4]; 3]; WARP_CLIPS],
    clips: [[f32; 4]; WARP_CLIPS],
    clip_radii: [[f32; 4]; WARP_CLIPS],
    params: [f32; 4],
}

impl Uniforms {
    fn cut(&mut self, clip: WarpClip) {
        let index = self.params[2] as usize;
        if index < WARP_CLIPS {
            self.backs[index] = rows(&clip.back);
            self.clips[index] = clip.bounds;
            self.clip_radii[index] = clip.radius;
            self.params[2] += 1.0;
        }
    }
}

/// The pipelines of glass.
#[derive(Debug, Clone)]
pub struct Pipeline {
    look: wgpu::RenderPipeline,
    cut: wgpu::RenderPipeline,
    fill: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

impl Pipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("iced_wgpu.glass.sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("iced_wgpu.glass.layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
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
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("iced_wgpu.glass.pipeline_layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = crate::shader::GLASS.create(device, "iced_wgpu.glass.shader");
        let pipeline = |fragment, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("iced_wgpu.glass.pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: crate::pipeline_cache::get(device).as_ref(),
            })
        };
        let both = |src_factor, dst_factor| {
            let component = wgpu::BlendComponent {
                src_factor,
                dst_factor,
                operation: wgpu::BlendOperation::Add,
            };
            wgpu::BlendState {
                color: component,
                alpha: component,
            }
        };
        use wgpu::BlendFactor::{One, OneMinusSrcAlpha, Zero};

        Self {
            look: pipeline("fs_look", both(One, OneMinusSrcAlpha)),
            cut: pipeline("fs_cut", both(Zero, OneMinusSrcAlpha)),
            fill: pipeline("fs_fill", both(One, One)),
            layout,
            sampler,
        }
    }

    fn bind(
        &self,
        device: &wgpu::Device,
        source: &wgpu::TextureView,
        uniforms: &Uniforms,
    ) -> wgpu::BindGroup {
        let uniforms = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("iced_wgpu.glass.uniforms"),
            contents: bytemuck::bytes_of(uniforms),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("iced_wgpu.glass.bindings"),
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
                    resource: wgpu::BindingResource::TextureView(source),
                },
            ],
        })
    }

    /// Draws one target the glass sees onto `pass`, whose viewport is the glass's picture.
    pub fn look(
        &self,
        compositor: Compositor<'_>,
        pass: &mut wgpu::RenderPass<'_>,
        source: &wgpu::TextureView,
        held: Size<u32>,
        seen: &Seen,
    ) {
        let scale_factor = compositor.viewport.scale_factor();
        let mut uniforms = Uniforms {
            source: rows(&Homography::new(seen.matrix, scale_factor)),
            params: [held.width as f32, held.height as f32, 0.0, 0.0],
            ..Uniforms::default()
        };
        if let Some((matrix, clip, radii)) = seen.clip {
            let back = Homography::new(matrix, scale_factor);
            uniforms.cut(rounded(
                clip * scale_factor,
                radii.map(|r| r * scale_factor),
                back,
            ));
        }
        let bindings = self.bind(compositor.device, source, &uniforms);
        pass.set_pipeline(&self.look);
        pass.set_bind_group(0, &bindings, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Puts the filtered `source` where the glass is, in place of what `pass` drew there,
    /// within `scissor`.
    pub fn put(
        &self,
        compositor: Compositor<'_>,
        pass: &mut wgpu::RenderPass<'_>,
        source: &wgpu::TextureView,
        picture: &Picture,
        plan: &Plan,
        scissor: Rectangle<u32>,
    ) {
        let Some(glass) = &picture.glass else { return };
        let scale_factor = compositor.viewport.scale_factor();
        let size = physical_size(picture, scale_factor);
        let map = Homography::new(picture.matrix, scale_factor);
        let map = match &plan.place {
            Some(place) => place.map.after(&map),
            None => map,
        };
        let Some(source_at) = map.inverse() else {
            return;
        };
        let shape = rounded(
            glass.bounds * scale_factor,
            glass.radii.map(|radius| radius * scale_factor),
            source_at,
        );
        let mut uniforms = Uniforms {
            source: rows(&shape.back),
            shape: shape.bounds,
            shape_radii: shape.radius,
            params: [size.width as f32, size.height as f32, 0.0, 0.0],
            ..Uniforms::default()
        };
        match &plan.place {
            Some(place) => place.clips.iter().for_each(|clip| uniforms.cut(*clip)),
            None => {
                if let Some(radius) = picture.clip_radius {
                    uniforms.cut(rounded(
                        picture.clip * scale_factor,
                        <[f32; 4]>::from(radius * scale_factor),
                        Homography::new(Transformation::IDENTITY.into(), 1.0),
                    ));
                }
            }
        }
        let bindings = self.bind(compositor.device, source, &uniforms);
        pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
        pass.set_bind_group(0, &bindings, &[]);
        for pipeline in [&self.cut, &self.fill] {
            pass.set_pipeline(pipeline);
            pass.draw(0..3, 0..1);
        }
    }
}

/// The rows of a map, with the size of a pixel where it leads.
fn rows(map: &Homography) -> [[f32; 4]; 3] {
    let [a, b, c, d, e, f, g, h, i] = map.0;
    let size = ((a * e - b * d) / (i * i)).abs().sqrt();
    let size = if size.is_finite() {
        size.max(1.0e-4)
    } else {
        1.0
    };
    [[a, b, c, size], [d, e, f, 0.0], [g, h, i, 0.0]]
}

/// A rounded rectangle in pixels, its radii no more than fit.
pub fn rounded(bounds: Rectangle, radii: [f32; 4], back: Homography) -> WarpClip {
    let most = (bounds.width.min(bounds.height) / 2.0).max(0.0);
    WarpClip {
        back,
        bounds: [bounds.x, bounds.y, bounds.width, bounds.height],
        radius: radii.map(|radius| radius.clamp(0.0, most)),
    }
}
