//! Content drawn once into a texture, then drawn again wherever it has moved
//! (see [`Renderer::draw_cached`](crate::core::Renderer::draw_cached)).
//!
//! A capture is a range of the frame's layers, drawn into the texture before the frame's own
//! pass. One that is drawn where it is shown is also part of the frame; one taken apart is
//! only drawn into its texture, and placed on the frame like any later use of it.
//! A placed capture is in a [`Layer`](crate::Layer), so it is cut, ordered and compared with
//! the last frame like everything else there.

use crate::commands::Commands;
#[cfg(feature = "image")]
use crate::core::image;
use crate::core::{Rectangle, Size, Transformation, Vector};
use crate::graphics::Viewport;
use crate::graphics::cached::{self, Live, Take};
use crate::graphics::stretch::Stretch;
use crate::graphics::text;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use wgpu::util::DeviceExt;

/// Captured content, placed on a frame.
#[derive(Debug, Clone)]
pub struct Cached {
    /// Held by the [`State`] while a frame draws it. What is kept of past frames, to compare
    /// the next with, does not keep its texture.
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

/// The texture of a capture.
#[derive(Debug)]
pub struct Content {
    /// The captured bounds, in logical pixels of the texture.
    area: Rectangle,
    picture: Mutex<Option<Picture>>,
    /// The images it was drawn without, or with a coarser copy of.
    #[cfg(feature = "image")]
    awaited: Mutex<Vec<image::Id>>,
    /// The images in it.
    #[cfg(feature = "image")]
    images: Mutex<Vec<image::Id>>,
}

#[derive(Debug, Clone)]
struct Picture {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// The pixels of the frame it was drawn on that the texture holds.
    region: Rectangle<u32>,
    scale_factor: f32,
    /// Whether the content is in the texture yet.
    drawn: bool,
}

impl Content {
    fn picture(&self) -> std::sync::MutexGuard<'_, Option<Picture>> {
        self.picture.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_drawn(&self) -> bool {
        self.picture().as_ref().is_some_and(|picture| picture.drawn)
    }

    #[cfg(feature = "image")]
    /// Notes that the content is drawn while `images` are on their way.
    pub fn awaits(&self, images: impl IntoIterator<Item = image::Id>) {
        self.awaited().extend(images);
    }

    #[cfg(feature = "image")]
    pub fn awaited(&self) -> std::sync::MutexGuard<'_, Vec<image::Id>> {
        self.awaited.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(feature = "image")]
    pub fn images(&self) -> std::sync::MutexGuard<'_, Vec<image::Id>> {
        self.images.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Where a capture is drawn. What is prepared to be drawn is projected onto a texture as large
/// as the frame, so a smaller capture is drawn onto one that is shared, then copied.
#[derive(Debug)]
pub struct Target {
    pub view: wgpu::TextureView,
    copy: Option<(wgpu::Texture, wgpu::Texture, Rectangle<u32>)>,
}

impl Target {
    /// Moves what was drawn into the texture of the capture.
    pub fn finish(self, encoder: &mut wgpu::CommandEncoder) {
        let Some((shared, own, region)) = self.copy else {
            return;
        };
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d {
                    x: region.x,
                    y: region.y,
                    z: 0,
                },
                ..shared.as_image_copy()
            },
            own.as_image_copy(),
            wgpu::Extent3d {
                width: region.width,
                height: region.height,
                depth_or_array_layers: 1,
            },
        );
    }
}

/// The pixels of a frame to keep of a capture of `area`: those it touches, or the whole frame
/// when it is most of it, which saves a copy.
fn region(area: Rectangle, scale_factor: f32, frame: Size<u32>) -> Rectangle<u32> {
    let whole = Rectangle::with_size(Size::new(frame.width.max(1), frame.height.max(1)));
    let region = cached::pixels(area, scale_factor)
        .intersection(&Rectangle::<f32>::from(whole))
        .and_then(Rectangle::snap)
        .unwrap_or(Rectangle::with_size(Size::new(1, 1)));

    if count(region) * 4 >= count(whole) * 3 {
        whole
    } else {
        region
    }
}

fn count(region: Rectangle<u32>) -> u64 {
    u64::from(region.width) * u64::from(region.height)
}

/// Uniform data for the cached draw shader.
#[derive(Debug, Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
#[repr(C)]
struct CachedDrawUniforms {
    /// Bounds in normalized device coordinates (x, y, width, height).
    bounds: [f32; 4],
    /// params.x = opacity, params.yz = one texel, normalized; params.w = 1 when placed.
    params: [f32; 4],
    /// The stretched bounds, normalized (x, y, width, height).
    stretch_bounds: [f32; 4],
    /// stretch.xy = the stretch intensity on each axis; stretch.zw = unused.
    stretch: [f32; 4],
    /// Placed: the pixels of the texture to draw (x, y, width, height).
    source: [f32; 4],
    /// Placed: the pixels they land on.
    land: [f32; 4],
    /// Placed: the rounded rectangle that cuts them, in pixels.
    clip_bounds: [f32; 4],
    clip_radius: [f32; 4],
}

/// Content to draw in an open pass, set up once for all the parts of the frame it is drawn in.
#[derive(Debug)]
pub struct Placed {
    constants: wgpu::BindGroup,
    texture: wgpu::BindGroup,
}

/// GPU pipeline for compositing cached textures.
#[derive(Debug, Clone)]
pub struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    constant_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

impl Pipeline {
    /// Creates a new cached draw pipeline.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("iced_wgpu.cached_draw.sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });

        let constant_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("iced_wgpu.cached_draw.constant_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("iced_wgpu.cached_draw.texture_layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("iced_wgpu.cached_draw.pipeline_layout"),
            bind_group_layouts: &[Some(&constant_layout), Some(&texture_layout)],
            immediate_size: 0,
        });

        let shader = crate::shader::CACHED_DRAW.create(device, "iced_wgpu.cached_draw.shader");

        let pipeline = crate::profile::render_pipeline(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some("iced_wgpu.cached_draw.pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(crate::blend::OVER),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Cw,
                    ..wgpu::PrimitiveState::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: crate::pipeline_cache::get(device).as_ref(),
            },
        );

        Self {
            pipeline,
            constant_layout,
            texture_layout,
            sampler,
        }
    }

    /// Composites a cached texture onto the target with the given opacity,
    /// distorted by `stretch` within its bounds.
    #[allow(clippy::too_many_arguments)]
    pub fn render_stretched(
        &self,
        device: &wgpu::Device,
        encoder: &mut Commands,
        source_texture: &wgpu::TextureView,
        target: &wgpu::TextureView,
        bounds: Rectangle,
        opacity: f32,
        stretch: Option<Stretch>,
        viewport: &Viewport,
    ) {
        #[cfg(test)]
        crate::pass_tests::began();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("iced_wgpu.cached_draw.render_pass"),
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
            timestamp_writes: crate::profile::pass("iced_wgpu.cached_draw.render_pass", target)
                .as_ref()
                .map(crate::profile::Writes::get),
            occlusion_query_set: None,
            multiview_mask: None,
        });

        self.draw_stretched(
            device,
            &mut pass,
            source_texture,
            bounds,
            opacity,
            stretch,
            viewport,
        );
    }

    /// Composites a cached texture in a pass that is open on the target, with the given
    /// opacity and distorted by `stretch` within its bounds.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_stretched(
        &self,
        device: &wgpu::Device,
        pass: &mut wgpu::RenderPass<'_>,
        source_texture: &wgpu::TextureView,
        bounds: Rectangle,
        opacity: f32,
        stretch: Option<Stretch>,
        viewport: &Viewport,
    ) {
        let physical_size = viewport.physical_size();
        let scale_factor = viewport.scale_factor();

        let bounds = bounds * scale_factor;
        let normalized_bounds = [
            bounds.x / physical_size.width as f32,
            bounds.y / physical_size.height as f32,
            bounds.width / physical_size.width as f32,
            bounds.height / physical_size.height as f32,
        ];

        let normalize = |bounds: Rectangle| {
            [
                bounds.x / physical_size.width as f32,
                bounds.y / physical_size.height as f32,
                bounds.width / physical_size.width as f32,
                bounds.height / physical_size.height as f32,
            ]
        };
        let (stretch_bounds, intensity) =
            stretch
                .filter(|stretch| !stretch.is_empty())
                .map_or(([0.0; 4], [0.0; 2]), |stretch| {
                    (
                        normalize(stretch.bounds * scale_factor),
                        [stretch.intensity.x, stretch.intensity.y],
                    )
                });

        let uniforms = CachedDrawUniforms {
            bounds: normalized_bounds,
            params: [
                opacity,
                1.0 / physical_size.width.max(1) as f32,
                1.0 / physical_size.height.max(1) as f32,
                0.0,
            ],
            stretch_bounds,
            stretch: [intensity[0], intensity[1], 0.0, 0.0],
            ..bytemuck::Zeroable::zeroed()
        };

        self.draw(pass, &self.bind(device, source_texture, &uniforms));
    }

    /// Sets up `cached` to be drawn with [`draw`](Self::draw), cut by the rounded rectangle
    /// `clip` in pixels. `None` when it has nothing to draw.
    pub fn place(
        &self,
        device: &wgpu::Device,
        cached: &Cached,
        clip: &crate::quad::Clip,
        viewport: &Viewport,
    ) -> Option<Placed> {
        let content = cached.content.upgrade()?;
        let picture = content.picture().clone()?;
        if !picture.drawn {
            return None;
        }
        let region = Rectangle::<f32>::from(picture.region);
        let pixels = cached::pixels(content.area, picture.scale_factor).intersection(&region)?;
        let land = cached::land(
            pixels,
            picture.scale_factor,
            content.area,
            cached.target,
            viewport.scale_factor(),
        );
        let target = viewport.physical_size();
        let rectangle = |bounds: Rectangle| [bounds.x, bounds.y, bounds.width, bounds.height];

        // Out to the pixels its edges are smoothed over.
        let around = land.expand(1.0);
        let uniforms = CachedDrawUniforms {
            bounds: [
                around.x / target.width as f32,
                around.y / target.height as f32,
                around.width / target.width as f32,
                around.height / target.height as f32,
            ],
            params: [cached.opacity, 1.0 / region.width, 1.0 / region.height, 1.0],
            source: rectangle(pixels - Vector::new(region.x, region.y)),
            land: rectangle(land),
            clip_bounds: clip.bounds,
            clip_radius: clip.radius,
            ..bytemuck::Zeroable::zeroed()
        };

        Some(self.bind(device, &picture.view, &uniforms))
    }

    fn bind(
        &self,
        device: &wgpu::Device,
        source_texture: &wgpu::TextureView,
        uniforms: &CachedDrawUniforms,
    ) -> Placed {
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("iced_wgpu.cached_draw.uniform_buffer"),
            contents: bytemuck::bytes_of(uniforms),
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let constants = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("iced_wgpu.cached_draw.constant_bind_group"),
            layout: &self.constant_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: uniform_buffer.as_entire_binding(),
                },
            ],
        });

        let texture = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("iced_wgpu.cached_draw.texture_bind_group"),
            layout: &self.texture_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(source_texture),
            }],
        });

        Placed { constants, texture }
    }

    /// Draws what was set up, inside the scissor of the pass.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, placed: &Placed) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &placed.constants, &[]);
        pass.set_bind_group(1, &placed.texture, &[]);
        crate::profile::draw_call();
        pass.draw(0..6, 0..1);
    }
}

/// Layers of the frame to draw into a texture.
#[derive(Debug, Clone)]
pub struct Capture {
    key: u64,
    pub content: Arc<Content>,
    /// The first layer (inclusive) and the last one (exclusive).
    pub start_layer: usize,
    pub end_layer: usize,
    /// Whether the layers are only drawn into the texture, and not on the frame.
    pub apart: bool,
}

impl Capture {
    pub fn holds(&self, layer: usize) -> bool {
        self.start_layer <= layer && layer < self.end_layer
    }

    /// Whether an effect whose layers start at `start` is in the capture. One that starts at
    /// its first layer is around it: the capture begins with a layer of its own.
    pub fn encloses(&self, start: usize) -> bool {
        self.start_layer < start && start < self.end_layer
    }
}

/// A capture that is being recorded.
#[derive(Debug)]
pub struct Open {
    pub key: u64,
    /// The captured bounds, in logical pixels of the texture.
    pub area: Rectangle,
    pub start_layer: usize,
    /// Where the bounds land on the frame.
    pub target: Rectangle,
    pub take: Take,
    /// Whether the content blurs what is under it.
    pub blurs: bool,
    /// The pixels the capture takes.
    pub pixels: u64,
}

impl Open {
    fn is_apart(&self) -> bool {
        matches!(self.take, Take::Apart(_))
    }
}

/// The captures of a renderer.
#[derive(Debug, Default)]
pub struct State {
    /// The captures of this frame, an inner one before the one around it.
    captures: Vec<Capture>,
    open: Vec<Open>,
    kept: HashMap<u64, Kept>,
    /// What this frame drew before it captured something else under the same key.
    replaced: Vec<Arc<Content>>,
    live: Live,
    /// Counts the frames.
    now: u64,
    /// The content that is drawn live because there was no room for its capture.
    refused: HashMap<u64, Refused>,
    starved: Option<Starved>,
    /// What captures smaller than the frame are drawn onto.
    shared: Option<wgpu::Texture>,
}

#[derive(Debug)]
struct Kept {
    content: Arc<Content>,
    /// Whether this frame captured, drew or kept it.
    used: bool,
    /// The last frame that captured or drew it.
    drawn_at: u64,
    pixels: u64,
    /// Whether an image it was drawn without has arrived.
    stale: bool,
    /// The fonts its text is drawn in.
    fonts: text::Version,
}

impl Kept {
    /// Whether taking it again now would give the same picture.
    fn is_current(&self) -> bool {
        !self.stale && self.fonts == fonts()
    }
}

fn fonts() -> text::Version {
    text::font_system()
        .read()
        .expect("Read font system")
        .version()
}

/// How many times the pixels of the frame all captures can take together.
const FRAMES: u64 = 4;

#[derive(Debug)]
struct Refused {
    /// Where it was drawn last, if it was. It stays live until it rests.
    target: Option<Rectangle>,
    /// Whether this frame asked for it.
    asked: bool,
}

/// The device ran out of memory while it held captures. Taking them again would only run out
/// again, until one of them is no longer asked for or the frame changes its size.
#[derive(Debug)]
struct Starved {
    frame: Option<Size<u32>>,
    /// The captures held then, and whether this frame asked for them.
    keys: HashMap<u64, bool>,
    /// Whether a frame was started since.
    started: bool,
}

impl State {
    /// How many effects it recorded this frame.
    #[cfg(feature = "css")]
    pub(crate) fn recorded(&self) -> usize {
        self.captures.len() + self.open.len()
    }

    /// Whether this state is holding on to any layer indices, which merging layers would
    /// change. What [`Cached`] places needs none.
    pub fn tracks_layers(&self) -> bool {
        !self.captures.is_empty() || !self.open.is_empty()
    }

    /// Whether what is drawn now only goes into a texture.
    pub fn is_apart(&self) -> bool {
        self.open.iter().any(Open::is_apart)
    }

    pub fn start(&mut self, open: Open) {
        self.open.push(open);
    }

    /// Ends the capture started last, and says whether its content is on the frame.
    pub fn end(&mut self) -> Option<(Open, bool)> {
        let open = self.open.pop()?;
        let drawn = self.live.end(open.key, open.target, open.take, open.blurs);
        if open.take == Take::Live {
            let _ = self.get(open.key);
        }
        Some((open, drawn))
    }

    /// How to take the content of `key`; see [`Live::take`].
    pub fn take(&mut self, key: u64, target: Rectangle, apart: Option<Transformation>) -> Take {
        self.live.take(key, target, apart)
    }

    /// The pixels that a capture of `area` takes on a frame of the size `frame`, when there is
    /// room for it. Frees what was not drawn for longest to make room. `None` when the content
    /// is to be drawn live.
    pub fn room(
        &mut self,
        key: u64,
        target: Rectangle,
        area: Rectangle,
        scale_factor: f32,
        frame: Size<u32>,
    ) -> Option<u64> {
        self.ask(key);
        let pixels = count(region(area, scale_factor, frame));
        if let Some(starved) = &mut self.starved
            && *starved.frame.get_or_insert(frame) != frame
        {
            self.starved = None;
        }

        let refused = self.refused.get(&key);
        let rests = refused
            .and_then(|refused| refused.target)
            .is_none_or(|last| last == target);
        let may_free = refused.is_none();
        let fits = self.starved.is_none()
            && rests
            && self.make_room(
                key,
                pixels,
                FRAMES * count(Rectangle::with_size(frame)),
                may_free,
            );

        if fits {
            let _ = self.refused.remove(&key);
            return Some(pixels);
        }
        self.refuse(key, Some(target));
        None
    }

    fn make_room(&mut self, key: u64, pixels: u64, limit: u64, may_free: bool) -> bool {
        let held: u64 = self
            .kept
            .iter()
            .filter(|(other, _)| **other != key)
            .map(|(_, kept)| kept.pixels)
            .sum();
        let mut over = (held + pixels).saturating_sub(limit);
        if over == 0 {
            return true;
        }
        if !may_free {
            return false;
        }

        // What this frame or the last one drew is needed.
        let mut idle: Vec<_> = self
            .kept
            .iter()
            .filter(|(other, kept)| **other != key && kept.drawn_at + 1 < self.now)
            .map(|(other, kept)| (kept.drawn_at, *other, kept.pixels))
            .collect();
        if idle.iter().map(|(_, _, pixels)| pixels).sum::<u64>() < over {
            return false;
        }
        idle.sort_unstable();
        for (_, other, freed) in idle {
            self.refuse(other, None);
            over = over.saturating_sub(freed);
            if over == 0 {
                break;
            }
        }
        true
    }

    fn refuse(&mut self, key: u64, target: Option<Rectangle>) {
        if let Some(kept) = self.kept.remove(&key).filter(|kept| kept.used) {
            self.replaced.push(kept.content);
        }
        let _ = self.refused.insert(
            key,
            Refused {
                target,
                asked: true,
            },
        );
    }

    /// Notes that this frame has a use for the capture of `key`, even if there is none.
    fn ask(&mut self, key: u64) {
        if let Some(refused) = self.refused.get_mut(&key) {
            refused.asked = true;
        }
        if let Some(asked) = self
            .starved
            .as_mut()
            .and_then(|starved| starved.keys.get_mut(&key))
        {
            *asked = true;
        }
    }

    /// Notes that what is drawn now blurs what is under it.
    pub fn blurs(&mut self) {
        for open in &mut self.open {
            open.blurs = true;
        }
    }

    /// Keeps the layers from the start of `open` up to `end_layer` under its key.
    pub fn keep(&mut self, open: &Open, end_layer: usize) {
        let replaced = self.kept.remove(&open.key);
        if let Some(kept) = replaced.as_ref().filter(|kept| kept.used) {
            self.replaced.push(Arc::clone(&kept.content));
        }
        // A texture that nothing draws any more is drawn over.
        let picture = replaced
            .and_then(|kept| Arc::try_unwrap(kept.content).ok())
            .and_then(|content| {
                content
                    .picture
                    .into_inner()
                    .unwrap_or_else(PoisonError::into_inner)
            })
            .map(|picture| Picture {
                drawn: false,
                ..picture
            });
        let content = Arc::new(Content {
            area: open.area,
            picture: Mutex::new(picture),
            #[cfg(feature = "image")]
            awaited: Mutex::default(),
            #[cfg(feature = "image")]
            images: Mutex::default(),
        });
        self.captures.push(Capture {
            key: open.key,
            content: Arc::clone(&content),
            start_layer: open.start_layer,
            end_layer,
            apart: open.is_apart(),
        });
        let _ = self.kept.insert(
            open.key,
            Kept {
                content,
                used: true,
                drawn_at: self.now,
                pixels: open.pixels,
                stale: false,
                fonts: fonts(),
            },
        );
    }

    /// The texture to draw `content` onto now.
    pub fn target(
        &mut self,
        content: &Content,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        viewport: &Viewport,
    ) -> Target {
        let frame = viewport.physical_size();
        let region = region(content.area, viewport.scale_factor(), frame);
        let size = Size::new(region.width, region.height);
        let mut picture = content.picture();
        let (texture, view) = match picture.take() {
            Some(picture) if is_sized(&picture.texture, size) => (picture.texture, picture.view),
            _ => {
                let texture = create_texture(device, format, size);
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                (texture, view)
            }
        };
        *picture = Some(Picture {
            texture: texture.clone(),
            view: view.clone(),
            region,
            scale_factor: viewport.scale_factor(),
            drawn: true,
        });
        if size == frame {
            return Target { view, copy: None };
        }

        let shared = self
            .shared
            .take()
            .filter(|shared| is_sized(shared, frame))
            .unwrap_or_else(|| create_texture(device, format, frame));
        self.shared = Some(shared.clone());
        Target {
            view: shared.create_view(&wgpu::TextureViewDescriptor::default()),
            copy: Some((shared, texture, region)),
        }
    }

    pub fn contains(&self, key: u64) -> bool {
        self.kept.get(&key).is_some_and(Kept::is_current) && !self.live.contains(key)
    }

    /// The capture of `key`, to place on this frame.
    pub fn get(&mut self, key: u64) -> Option<Weak<Content>> {
        self.ask(key);
        let kept = self.kept.get_mut(&key)?;
        kept.used = true;
        kept.drawn_at = self.now;
        Some(Arc::downgrade(&kept.content))
    }

    /// Keeps the capture of `key` for another frame. `false` when there is none, or an image
    /// it lacks or a font has arrived since.
    pub fn keep_alive(&mut self, key: u64) -> bool {
        self.ask(key);
        self.live.keep(key);
        self.kept.get_mut(&key).is_some_and(|kept| {
            kept.used = true;
            kept.is_current()
        })
    }

    /// Whether a capture was drawn while an image was on its way.
    #[cfg(feature = "image")]
    pub fn awaits(&self) -> bool {
        self.kept
            .values()
            .any(|kept| !kept.stale && !kept.content.awaited().is_empty())
    }

    /// The images in the captures this frame used: they are on the screen, and drawn again as
    /// soon as the content is not cached any more.
    #[cfg(feature = "image")]
    pub fn images(&self) -> Vec<image::Id> {
        self.kept
            .values()
            .filter(|kept| kept.used)
            .flat_map(|kept| kept.content.images().clone())
            .collect()
    }

    /// Marks the captures that lack an image which is no longer `pending` to be taken again.
    #[cfg(feature = "image")]
    pub fn arrived(&mut self, pending: impl Fn(image::Id) -> bool) {
        for kept in self.kept.values_mut() {
            kept.stale |= kept.content.awaited().iter().any(|id| !pending(*id));
        }
    }

    /// Frees the captures that the frame, now complete, does not use.
    pub fn trim(&mut self) {
        self.kept.retain(|_, kept| kept.used);
        if self.captures.is_empty() {
            self.shared = None;
        }
    }

    /// Whether a capture starts in the layers `start..=end`.
    pub fn touches(&self, start: usize, end: usize) -> bool {
        self.captures
            .iter()
            .any(|capture| start <= capture.start_layer && capture.start_layer <= end)
    }

    /// Whether `layer` is only drawn into a texture by a capture that starts at `start` or
    /// after it, and is skipped by what draws the layers from `start` on.
    pub fn holds_apart(&self, start: usize, layer: usize) -> bool {
        self.captures
            .iter()
            .any(|capture| capture.apart && capture.start_layer >= start && capture.holds(layer))
    }

    pub fn captures(&self) -> &[Capture] {
        &self.captures
    }

    /// The pixels of every texture held.
    #[cfg(test)]
    pub fn held(&self) -> u64 {
        let pictures = self.kept.values().filter_map(|kept| {
            let picture = kept.content.picture();
            picture.as_ref().map(|picture| picture.texture.clone())
        });
        pictures
            .chain(self.shared.clone())
            .map(|texture| u64::from(texture.width()) * u64::from(texture.height()))
            .sum()
    }

    /// Forgets every capture, as its texture may hold nothing after the device ran out of
    /// memory, and takes none until there can be room for it.
    pub fn release(&mut self) {
        let keys: HashMap<_, _> = self.kept.drain().map(|(key, _)| (key, false)).collect();
        self.shared = None;
        if !keys.is_empty() {
            self.starved = Some(Starved {
                frame: None,
                keys,
                started: false,
            });
        }
    }

    /// Starts a frame, and frees the captures that the last one neither took nor drew.
    pub fn next_frame(&mut self) {
        self.now += 1;
        self.open.clear();
        self.replaced.clear();
        self.live.next_frame();
        self.refused
            .retain(|_, refused| std::mem::take(&mut refused.asked));
        if let Some(starved) = &mut self.starved
            && std::mem::replace(&mut starved.started, true)
        {
            let mut given_up = false;
            for asked in starved.keys.values_mut() {
                given_up |= !std::mem::take(asked);
            }
            if given_up {
                self.starved = None;
            }
        }
        // One whose frame was never drawn holds nothing.
        for capture in self.captures.drain(..) {
            if !capture.content.is_drawn()
                && self
                    .kept
                    .get(&capture.key)
                    .is_some_and(|kept| Arc::ptr_eq(&kept.content, &capture.content))
            {
                let _ = self.kept.remove(&capture.key);
            }
        }
        self.kept.retain(|_, kept| std::mem::take(&mut kept.used));
    }
}

fn is_sized(texture: &wgpu::Texture, size: Size<u32>) -> bool {
    texture.width() == size.width && texture.height() == size.height
}

fn create_texture(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    size: Size<u32>,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("iced_wgpu.cached_draw.texture"),
        size: wgpu::Extent3d {
            width: size.width.max(1),
            height: size.height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Size<u32> = Size::new(10, 10);

    /// Asks to capture the content of `key`, which fills the frame when it is at `x` 0.
    fn ask(state: &mut State, key: u64, x: f32) -> bool {
        let area = Rectangle::with_size(Size::new(10.0, 10.0));
        let target = area + Vector::new(x, 0.0);
        let room = state.room(key, target, area, 1.0, FRAME);
        if room.is_some() {
            capture(state, key);
            // As if its frame was drawn.
            state.captures.clear();
        }
        room.is_some()
    }

    fn capture(state: &mut State, key: u64) {
        state.start(Open {
            key,
            area: Rectangle::with_size(Size::new(10.0, 10.0)),
            start_layer: 1,
            target: Rectangle::with_size(Size::new(10.0, 10.0)),
            take: Take::Placed,
            blurs: false,
            pixels: 100,
        });
        let (open, _) = state.end().expect("a capture is open");
        state.keep(&open, 2);
    }

    #[test]
    fn a_capture_holds_its_layers_and_its_place_holds_none() {
        let mut state = State::default();
        assert!(!state.tracks_layers());

        capture(&mut state, 1);
        assert!(state.tracks_layers());
        assert!(state.touches(0, 1) && !state.touches(2, 3));

        let _ = state.captures.drain(..);
        assert!(state.get(1).is_some());
        assert!(!state.tracks_layers());
    }

    #[test]
    fn a_capture_whose_frame_was_never_drawn_is_dropped() {
        let mut state = State::default();
        capture(&mut state, 1);
        assert!(state.contains(1));

        state.next_frame();
        assert!(!state.contains(1));
    }

    #[test]
    fn a_small_capture_takes_only_the_pixels_it_touches() {
        let frame = Size::new(1000, 1000);
        let card = Rectangle::new(crate::core::Point::new(10.5, 20.0), Size::new(100.0, 30.0));
        assert_eq!(
            region(card, 2.0, frame),
            Rectangle {
                x: 21,
                y: 40,
                width: 200,
                height: 60,
            }
        );
        // Most of the frame is drawn straight into a texture of its size.
        let page = Rectangle::with_size(Size::new(1000.0, 900.0));
        assert_eq!(region(page, 1.0, frame), Rectangle::with_size(frame));
    }

    #[test]
    fn what_was_not_drawn_for_longest_makes_room() {
        let mut state = State::default();
        for key in 0..4 {
            state.next_frame();
            assert!(ask(&mut state, key, 0.0));
            (0..key).for_each(|key| assert!(state.keep_alive(key)));
        }
        for _ in 0..2 {
            state.next_frame();
            (0..4).for_each(|key| assert!(state.keep_alive(key)));
        }
        state.next_frame();
        let _ = state.get(0);
        (1..4).for_each(|key| assert!(state.keep_alive(key)));
        assert!(ask(&mut state, 4, 0.0));
        assert!(state.contains(0) && !state.contains(1));
        (2..5).for_each(|key| assert!(state.contains(key)));

        // The one let go does not push out the next: they would take turns for ever.
        state.next_frame();
        assert!(!state.keep_alive(1));
        for key in [0, 2, 3, 4] {
            assert!(state.keep_alive(key));
        }
        assert!(!ask(&mut state, 1, 0.0));
        (2..5).for_each(|key| assert!(state.contains(key)));
    }

    #[test]
    fn content_without_room_is_live_until_it_rests() {
        let mut state = State::default();
        let mut step = |keys: std::ops::Range<u64>, x: f32| {
            state.next_frame();
            keys.map(|key| ask(&mut state, key, x)).collect::<Vec<_>>()
        };
        assert_eq!(step(0..5, 0.0), [true, true, true, true, false]);
        // There is room now, but it moves.
        assert_eq!(step(4..5, 1.0), [false]);
        assert_eq!(step(4..5, 2.0), [false]);
        assert_eq!(step(4..5, 2.0), [true]);
    }

    #[test]
    fn out_of_memory_takes_no_capture_until_one_is_given_up() {
        let mut state = State::default();
        state.next_frame();
        assert!(ask(&mut state, 1, 0.0) && ask(&mut state, 2, 0.0));
        state.release();
        for _ in 0..3 {
            state.next_frame();
            assert!(!ask(&mut state, 1, 0.0) && !state.keep_alive(2));
        }
        // This frame has no use for the second.
        state.next_frame();
        assert!(!ask(&mut state, 1, 0.0));
        state.next_frame();
        assert!(ask(&mut state, 1, 0.0));
    }

    #[test]
    fn out_of_memory_takes_captures_again_on_a_frame_of_another_size() {
        let mut state = State::default();
        state.next_frame();
        assert!(ask(&mut state, 1, 0.0));
        state.release();
        state.next_frame();
        assert!(!ask(&mut state, 1, 0.0));
        state.next_frame();
        let area = Rectangle::with_size(Size::new(10.0, 10.0));
        let larger = Size::new(20, 10);
        assert!(state.room(1, area, area, 1.0, larger).is_some());
    }

    #[test]
    fn shader_parses_and_validates() {
        use wgpu::naga::{front::wgsl, valid};

        let source = include_str!("shader/cached_draw.wgsl");

        let module = wgsl::parse_str(source).unwrap_or_else(|err| {
            panic!(
                "cached_draw.wgsl does not parse:\n{}",
                err.emit_to_string(source)
            )
        });

        let _ = valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::empty())
            .validate(&module)
            .unwrap_or_else(|err| panic!("cached_draw.wgsl does not validate: {err:?}"));
    }
}
