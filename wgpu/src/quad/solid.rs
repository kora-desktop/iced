use crate::Buffer;
use crate::graphics::{Shell, color};
use crate::quad::{self, Quad};

use bytemuck::{Pod, Zeroable};
use std::ops::Range;
#[cfg(target_os = "android")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

/// A quad filled with a solid color.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct Solid {
    /// The background color data of the quad.
    pub color: color::Packed,

    /// The [`Quad`] data of the [`Solid`].
    pub quad: Quad,
}

#[derive(Debug)]
pub struct Layer {
    instances: Buffer<Solid>,
    instance_count: usize,
}

impl Layer {
    pub fn new(device: &wgpu::Device) -> Self {
        let instances = Buffer::new(
            device,
            "iced_wgpu.quad.solid.buffer",
            quad::INITIAL_INSTANCES,
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        );

        Self {
            instances,
            instance_count: 0,
        }
    }

    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        instances: &[Solid],
    ) {
        let _ = self.instances.resize(device, instances.len());
        let _ = self.instances.write(encoder, belt, 0, instances);

        self.instance_count = instances.len();
    }
}

/// The plain pipeline draws quads without shadows or dashes; the full one, built when a quad
/// first needs it, draws every quad. Its shader takes a phone's GL driver most of a second.
#[derive(Debug, Clone)]
pub struct Pipeline {
    plain: wgpu::RenderPipeline,
    /// Lab: the pipeline `debug.iced.skip` picks for quads without effects.
    lab: Option<wgpu::RenderPipeline>,
    full: Arc<OnceLock<wgpu::RenderPipeline>>,
    /// Whether a thread was started to build `full`.
    #[cfg(target_os = "android")]
    building: Arc<AtomicBool>,
    #[cfg(target_os = "android")]
    shell: Shell,
    device: wgpu::Device,
    format: wgpu::TextureFormat,
    layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
}

impl Pipeline {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        constants_layout: &wgpu::BindGroupLayout,
        #[cfg_attr(not(target_os = "android"), allow(unused_variables))] shell: Shell,
    ) -> Self {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("iced_wgpu.quad.solid.pipeline"),
            bind_group_layouts: &[constants_layout],
            immediate_size: 0,
        });

        let shader = crate::shader::QUAD_SOLID.create(device, "iced_wgpu.quad.solid.shader");
        let plain = build(device, format, &layout, &shader, "solid_fs_plain");
        let compact = crate::lab_skip('v');
        let fragment = match (compact, crate::lab_skip('c'), crate::lab_skip('e')) {
            (true, true, _) => Some("solid_fs_compact_color"),
            (true, false, _) => Some("solid_fs_compact"),
            (false, true, _) => Some("solid_fs_color"),
            (false, false, true) => Some("solid_fs_fast"),
            (false, false, false) => None,
        };
        let lab = fragment.map(|fragment| {
            log::warn!("lab: quad pipeline {fragment} opaque {}", crate::lab_skip('h'));
            build_with(
                device,
                format,
                &layout,
                &shader,
                if compact { "solid_vs_compact" } else { "solid_vs_main" },
                fragment,
                !crate::lab_skip('h'),
            )
        });

        Self {
            plain,
            lab,
            full: Arc::default(),
            #[cfg(target_os = "android")]
            building: Arc::default(),
            #[cfg(target_os = "android")]
            shell,
            device: device.clone(),
            format,
            layout,
            shader,
        }
    }

    pub fn full(&self) -> &wgpu::RenderPipeline {
        crate::pipeline_cache::used(crate::pipeline_cache::QUAD_FULL);
        self.full.get_or_init(|| {
            let pipeline = crate::debug::trace::with("quad full pipeline", || {
                build(
                    &self.device,
                    self.format,
                    &self.layout,
                    &self.shader,
                    "solid_fs_main",
                )
            });
            crate::pipeline_cache::built(&self.device);
            pipeline
        })
    }

    /// The pipeline that draws quads with a shadow or a dashed border.
    ///
    /// On a phone, it takes the GL driver up to a second to compile the first time. Until it is
    /// built on another thread, such quads draw without their effect, and a redraw is requested
    /// once it is ready.
    #[cfg(target_os = "android")]
    pub fn effects(&self) -> &wgpu::RenderPipeline {
        crate::pipeline_cache::used(crate::pipeline_cache::QUAD_FULL);
        if let Some(full) = self.full.get() {
            return full;
        }
        if !self.building.swap(true, Ordering::AcqRel) {
            let pipeline = self.clone();
            let _ = std::thread::Builder::new()
                .name(String::from("iced_wgpu quad effects"))
                .spawn(move || {
                    let _ = pipeline.full();
                    pipeline.shell.request_redraw();
                });
        }
        &self.plain
    }

    /// The pipeline for quads with a shadow or a dashed border.
    #[cfg(not(target_os = "android"))]
    pub fn effects(&self) -> &wgpu::RenderPipeline {
        self.full()
    }

    pub fn render<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        constants: &'a wgpu::BindGroup,
        layer: &'a Layer,
        range: Range<usize>,
        effects: bool,
    ) {
        // Lab: one program per frame once the full one exists.
        let pipeline = if effects { self.effects() } else if let Some(lab) = &self.lab { lab } else if crate::lab_skip('p') { &self.plain } else { self.full.get().unwrap_or(&self.plain) };
        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, constants, &[]);
        render_pass.set_vertex_buffer(0, layer.instances.slice(..));

        render_pass.draw(0..6, range.start as u32..range.end as u32);
    }
}

/// The solid quad pipeline with the fragment shader `fragment`.
fn build(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fragment: &str,
) -> wgpu::RenderPipeline {
    build_with(device, format, layout, shader, "solid_vs_main", fragment, true)
}

fn build_with(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    vertex: &str,
    fragment: &str,
    blend: bool,
) -> wgpu::RenderPipeline {
    let mut targets = quad::color_target_state(format);
    if !blend {
        if let Some(target) = &mut targets[0] {
            target.blend = None;
        }
    }
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("iced_wgpu.quad.solid.pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Solid>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array!(
                    // Color
                    0 => Float32x4,
                    // Position
                    1 => Float32x2,
                    // Size
                    2 => Float32x2,
                    // Border color
                    3 => Float32x4,
                    // Border radius
                    4 => Float32x4,
                    // Border widths [top, right, bottom, left]
                    5 => Float32x4,
                    // Shadow color
                    6 => Float32x4,
                    // Shadow offset
                    7 => Float32x2,
                    // Shadow blur radius
                    8 => Float32,
                    // Shadow inset
                    9 => Uint32,
                    // Shadow spread radius
                    10 => Float32,
                    // Snap
                    11 => Uint32,
                    // Border only (unused by the solid pipeline)
                    12 => Uint32,
                    // Border dash [on, off]
                    13 => Float32x2,
                ),
            }],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            targets: &targets,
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
    })
}
