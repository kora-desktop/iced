//! Content drawn once into a texture, then drawn again wherever it has moved
//! (see [`Renderer::draw_cached`](crate::core::Renderer::draw_cached)).
//!
//! A capture is a range of the frame's layers, drawn into the texture before the frame's own
//! pass. One that is drawn where it is shown is also part of the frame; one taken apart is
//! only drawn into its texture, and placed on the frame like any later use of it.
//! A placed capture is in a [`Layer`](crate::Layer), so it is cut, ordered and compared with
//! the last frame like everything else there.

use crate::core::{Rectangle, Size, Transformation};
use crate::graphics::Viewport;
use crate::graphics::cached::{self, Live, Take};
use crate::graphics::stretch::Stretch;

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
}

#[derive(Debug, Clone)]
struct Picture {
    view: wgpu::TextureView,
    size: Size<u32>,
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

    /// The texture to draw the content into now, as large as the frame: what is prepared to
    /// be drawn is projected onto one of that size.
    pub fn target(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        viewport: &Viewport,
    ) -> wgpu::TextureView {
        let mut picture = self.picture();
        let size = viewport.physical_size();
        let view = match picture.take() {
            Some(picture) if picture.size == size => picture.view,
            _ => create_texture(device, format, size)
                .create_view(&wgpu::TextureViewDescriptor::default()),
        };
        *picture = Some(Picture {
            view: view.clone(),
            size,
            scale_factor: viewport.scale_factor(),
            drawn: true,
        });
        view
    }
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

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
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
        });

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
        encoder: &mut wgpu::CommandEncoder,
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
            timestamp_writes: None,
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
        let pixels = cached::pixels(content.area, picture.scale_factor)
            .intersection(&Rectangle::<f32>::from(Rectangle::with_size(picture.size)))?;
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
            params: [
                cached.opacity,
                1.0 / picture.size.width.max(1) as f32,
                1.0 / picture.size.height.max(1) as f32,
                1.0,
            ],
            source: rectangle(pixels),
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
}

#[derive(Debug)]
struct Kept {
    content: Arc<Content>,
    /// Whether this frame captured, drew or kept it.
    used: bool,
}

impl State {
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
            },
        );
    }

    pub fn contains(&self, key: u64) -> bool {
        self.kept.contains_key(&key) && !self.live.contains(key)
    }

    /// The capture of `key`, to place on this frame.
    pub fn get(&mut self, key: u64) -> Option<Weak<Content>> {
        let kept = self.kept.get_mut(&key)?;
        kept.used = true;
        Some(Arc::downgrade(&kept.content))
    }

    /// Keeps the capture of `key`, if there is one, for another frame.
    pub fn keep_alive(&mut self, key: u64) {
        if let Some(kept) = self.kept.get_mut(&key) {
            kept.used = true;
        }
        self.live.keep(key);
    }

    /// Frees the captures that the frame, now complete, does not use.
    pub fn trim(&mut self) {
        self.kept.retain(|_, kept| kept.used);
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

    /// Forgets every capture: its texture may hold nothing after the device ran out of memory.
    pub fn release(&mut self) {
        self.kept.clear();
    }

    /// Starts a frame, and frees the captures that the last one neither took nor drew.
    pub fn next_frame(&mut self) {
        self.open.clear();
        self.replaced.clear();
        self.live.next_frame();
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
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capture(state: &mut State, key: u64) {
        state.start(Open {
            key,
            bounds: Rectangle::with_size(Size::new(10.0, 10.0)),
            area: Rectangle::with_size(Size::new(10.0, 10.0)),
            start_layer: 1,
            target: Rectangle::with_size(Size::new(10.0, 10.0)),
            take: Take::Placed,
            blurs: false,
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
