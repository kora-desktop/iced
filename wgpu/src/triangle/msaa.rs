use crate::commands::Commands;
use crate::core::{Rectangle, Size, Transformation};
use crate::graphics;

use std::num::NonZeroU64;
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};

#[derive(Debug, Clone)]
pub struct Pipeline {
    format: wgpu::TextureFormat,
    sampler: wgpu::Sampler,
    raw: wgpu::RenderPipeline,
    constant_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
    sample_count: u32,
    targets: Arc<RwLock<Option<Targets>>>,
    /// Targets for meshes drawn on their own while `targets` holds a frame's
    /// meshes drawn ahead (see `State::prerender` in the parent module).
    spare: Arc<RwLock<Option<Targets>>>,
    /// Where the pages after the main one resolve to.
    extra: Arc<RwLock<Vec<Resolved>>>,
    /// What each window that draws on the targets needs of them.
    needs: Arc<Mutex<Vec<Weak<Mutex<Need>>>>>,
}

/// What a window needs of the targets it shares with the others.
#[derive(Debug, Clone, Copy, Default)]
struct Need {
    size: Size<u32>,
    /// How many pages after the main one.
    extra: usize,
}

impl Need {
    fn or(self, other: Self) -> Self {
        Self {
            size: Size::new(
                self.size.width.max(other.size.width),
                self.size.height.max(other.size.height),
            ),
            extra: self.extra.max(other.extra),
        }
    }
}

#[cfg(test)]
thread_local! {
    static MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many pages this thread made.
#[cfg(all(test, feature = "css", feature = "geometry"))]
pub(crate) fn made() -> usize {
    MADE.with(std::cell::Cell::get)
}

/// Which pair of targets a pass draws into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Main,
    Spare,
    /// More room for a frame's meshes drawn ahead, drawn on the main targets'
    /// samples one after another.
    Extra(usize),
}

impl Pipeline {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        antialiasing: graphics::Antialiasing,
    ) -> Pipeline {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());

        let constant_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("iced_wgpu::triangle:msaa uniforms layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX,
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
            label: Some("iced_wgpu::triangle::msaa texture layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("iced_wgpu::triangle::msaa pipeline layout"),
            bind_group_layouts: &[Some(&constant_layout), Some(&texture_layout)],
            immediate_size: 0,
        });

        let shader = crate::shader::BLIT.create(device, "iced_wgpu triangle blit_shader");

        let pipeline = crate::profile::render_pipeline(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some("iced_wgpu::triangle::msaa pipeline"),
                layout: Some(&layout),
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
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState {
                    count: 1,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache: crate::pipeline_cache::get(device).as_ref(),
            },
        );

        Self {
            format,
            sampler,
            raw: pipeline,
            constant_layout,
            texture_layout,
            sample_count: antialiasing.sample_count(),
            targets: Arc::new(RwLock::new(None)),
            spare: Arc::new(RwLock::new(None)),
            extra: Arc::new(RwLock::new(Vec::new())),
            needs: Arc::default(),
        }
    }

    /// What the windows still there need together.
    fn needed(&self) -> Need {
        let mut needs = self.needs.lock().unwrap_or_else(PoisonError::into_inner);

        needs.retain(|need| need.strong_count() > 0);
        needs
            .iter()
            .filter_map(Weak::upgrade)
            .map(|need| *need.lock().unwrap_or_else(PoisonError::into_inner))
            .fold(Need::default(), Need::or)
    }

    /// What a page draws its samples on, and resolves them to.
    fn page(&self, page: Page) -> (wgpu::TextureView, Resolved) {
        let targets = match page {
            Page::Spare => &self.spare,
            Page::Main | Page::Extra(_) => &self.targets,
        }
        .read()
        .expect("Read MSAA targets");
        let targets = targets.as_ref().expect("MSAA targets");
        let resolved = match page {
            Page::Extra(index) => self.extra.read().expect("Read MSAA pages")[index].clone(),
            Page::Main | Page::Spare => targets.resolved.clone(),
        };

        (targets.attachment.clone(), resolved)
    }

    /// The size of the main targets, and of every page after them.
    pub fn size(&self) -> Size<u32> {
        self.targets
            .read()
            .expect("Read MSAA targets")
            .as_ref()
            .map_or(Size::new(0, 0), |targets| targets.size)
    }

    /// Keeps the pages after the main one that the windows need, of its size.
    fn extra(&self, device: &wgpu::Device) {
        let size = self.size();
        let count = self.needed().extra;
        let mut extra = self.extra.write().expect("Write MSAA pages");

        extra.retain(|page| page.size == size);
        extra.truncate(count);
        while extra.len() < count {
            extra.push(Resolved::new(
                device,
                self.format,
                &self.texture_layout,
                size,
            ));
        }
    }

    #[cfg(all(test, feature = "css", feature = "geometry"))]
    pub(crate) fn extra_pages(&self) -> usize {
        self.extra.read().expect("Read MSAA pages").len()
    }

    /// Makes the spare targets the size of the main ones.
    fn spare(&self, device: &wgpu::Device) {
        let Some(size) = self
            .targets
            .read()
            .expect("Read MSAA targets")
            .as_ref()
            .map(|targets| targets.size)
        else {
            return;
        };

        let mut spare = self.spare.write().expect("Write MSAA targets");

        if spare.as_ref().is_none_or(|spare| spare.size != size) {
            *spare = Some(Targets::new(
                device,
                self.format,
                &self.texture_layout,
                self.sample_count,
                size,
            ));
        }
    }

    /// Targets that hold `region_size`. New ones hold every window, or two windows, each larger
    /// than the other one way, would make them anew every frame.
    fn targets(&self, device: &wgpu::Device, region_size: Size<u32>) -> Targets {
        let mut targets = self.targets.write().expect("Write MSAA targets");

        match targets.as_mut() {
            Some(targets)
                if region_size.width <= targets.size.width
                    && region_size.height <= targets.size.height => {}
            _ => {
                *targets = Some(Targets::new(
                    device,
                    self.format,
                    &self.texture_layout,
                    self.sample_count,
                    self.needed().size,
                ));
            }
        }

        targets.as_ref().unwrap().clone()
    }

    pub fn render_pass<'a>(
        &self,
        encoder: &'a mut Commands,
        page: Page,
        store: wgpu::StoreOp,
    ) -> wgpu::RenderPass<'a> {
        let (attachment, resolved) = self.page(page);

        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("iced_wgpu.triangle.render_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &attachment,
                depth_slice: None,
                resolve_target: Some(&resolved.view),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: crate::profile::pass("iced_wgpu.triangle.render_pass", &attachment)
                .as_ref()
                .map(crate::profile::Writes::get),
            occlusion_query_set: None,
            multiview_mask: None,
        })
    }
}

#[derive(Debug, Clone)]
struct Targets {
    attachment: wgpu::TextureView,
    resolved: Resolved,
    size: Size<u32>,
}

/// What the samples of a page resolve to.
#[derive(Debug, Clone)]
struct Resolved {
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    size: Size<u32>,
}

impl Targets {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        texture_layout: &wgpu::BindGroupLayout,
        sample_count: u32,
        size: Size<u32>,
    ) -> Targets {
        let extent = wgpu::Extent3d {
            width: size.width,
            height: size.height,
            depth_or_array_layers: 1,
        };

        let attachment = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("iced_wgpu::triangle::msaa attachment"),
            size: extent,
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });

        let attachment = attachment.create_view(&wgpu::TextureViewDescriptor::default());

        Targets {
            attachment,
            resolved: Resolved::new(device, format, texture_layout, size),
            size,
        }
    }
}

impl Resolved {
    fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        texture_layout: &wgpu::BindGroupLayout,
        size: Size<u32>,
    ) -> Self {
        #[cfg(test)]
        MADE.with(|made| made.set(made.get() + 1));
        let resolve = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("iced_wgpu::triangle::msaa resolve target"),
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

        let resolve = resolve.create_view(&wgpu::TextureViewDescriptor::default());

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("iced_wgpu::triangle::msaa texture bind group"),
            layout: texture_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&resolve),
            }],
        });

        Self {
            view: resolve,
            bind_group,
            size,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Ratio {
    u: f32,
    v: f32,
    // Padding field for 16-byte alignment.
    // See https://docs.rs/wgpu/latest/wgpu/struct.DownlevelFlags.html#associatedconstant.BUFFER_BINDINGS_NOT_16_BYTE_ALIGNED
    _padding: [f32; 2],
}

pub struct State {
    device: wgpu::Device,
    ratio: wgpu::Buffer,
    constants: wgpu::BindGroup,
    last_ratio: Option<Ratio>,
    /// The size of the frame.
    frame: Size<u32>,
    need: Arc<Mutex<Need>>,
}

impl State {
    pub fn new(device: &wgpu::Device, pipeline: &Pipeline) -> Self {
        let need = Arc::default();
        pipeline
            .needs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Arc::downgrade(&need));

        let ratio = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("iced_wgpu::triangle::msaa ratio"),
            size: std::mem::size_of::<Ratio>() as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: false,
        });

        let constants = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("iced_wgpu::triangle::msaa uniforms bind group"),
            layout: &pipeline.constant_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Sampler(&pipeline.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: ratio.as_entire_binding(),
                },
            ],
        });

        Self {
            device: device.clone(),
            ratio,
            constants,
            last_ratio: None,
            frame: Size::new(0, 0),
            need,
        }
    }

    fn need(&self, change: impl FnOnce(&mut Need)) {
        change(&mut self.need.lock().unwrap_or_else(PoisonError::into_inner));
    }

    /// Has `extra` pages after the main one kept for this window.
    pub fn keep(&self, pipeline: &Pipeline, device: &wgpu::Device, extra: usize) {
        self.need(|need| need.extra = extra);
        pipeline.extra(device);
    }

    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        pipeline: &Pipeline,
        region_size: Size<u32>,
    ) -> Transformation {
        self.need(|need| need.size = region_size);
        let targets = pipeline.targets(device, region_size);
        self.frame = region_size;

        let ratio = Ratio {
            u: region_size.width as f32 / targets.size.width as f32,
            v: region_size.height as f32 / targets.size.height as f32,
            _padding: [0.0; 2],
        };

        if Some(ratio) != self.last_ratio {
            belt.write_buffer(
                encoder,
                &self.ratio,
                0,
                NonZeroU64::new(std::mem::size_of::<Ratio>() as u64).expect("non-empty ratio"),
            )
            .copy_from_slice(bytemuck::bytes_of(&ratio));

            self.last_ratio = Some(ratio);
        }

        Transformation::orthographic(targets.size.width, targets.size.height)
    }

    /// The size of the frame the targets were last prepared for.
    pub fn frame(&self) -> Size<u32> {
        self.frame
    }

    /// Makes the spare targets ready for a pass.
    pub fn spare(&self, pipeline: &Pipeline) {
        pipeline.spare(&self.device);
    }

    pub fn render(
        &self,
        pipeline: &Pipeline,
        encoder: &mut Commands,
        target: &wgpu::TextureView,
        page: Page,
        extent: Rectangle<u32>,
    ) {
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("iced_wgpu::triangle::msaa render pass"),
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
            timestamp_writes: crate::profile::pass("iced_wgpu::triangle::msaa render pass", target)
                .as_ref()
                .map(crate::profile::Writes::get),
            occlusion_query_set: None,
            multiview_mask: None,
        });

        // The target may be smaller than the frame, whose top left corner it is.
        self.lay_out(&mut render_pass, (0, 0));
        render_pass.set_scissor_rect(extent.x, extent.y, extent.width, extent.height);
        self.blit(pipeline, &mut render_pass, page, (0, 0));
    }

    /// Makes `render_pass` draw as on the whole frame, moved `by` pixels.
    fn lay_out(&self, render_pass: &mut wgpu::RenderPass<'_>, (x, y): (i32, i32)) {
        render_pass.set_viewport(
            x as f32,
            y as f32,
            self.frame.width as f32,
            self.frame.height as f32,
            0.0,
            1.0,
        );
    }

    /// Draws the resolved meshes of `page` over the whole viewport of
    /// `render_pass`, moved `by` pixels.
    pub fn blit(
        &self,
        pipeline: &Pipeline,
        render_pass: &mut wgpu::RenderPass<'_>,
        page: Page,
        by: (i32, i32),
    ) {
        let (_, resolved) = pipeline.page(page);

        if by != (0, 0) {
            self.lay_out(render_pass, by);
        }

        render_pass.set_pipeline(&pipeline.raw);
        render_pass.set_bind_group(0, &self.constants, &[]);
        render_pass.set_bind_group(1, &resolved.bind_group, &[]);
        crate::profile::draw_call();
        render_pass.draw(0..6, 0..1);

        if by != (0, 0) {
            self.lay_out(render_pass, (0, 0));
        }
    }
}
