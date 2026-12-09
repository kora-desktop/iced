use crate::Buffer;
use crate::graphics::gradient;
use crate::quad::{self, Quad};

use bytemuck::{Pod, Zeroable};
use std::ops::Range;

/// A quad filled with interpolated colors.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Gradient {
    /// The background gradient data of the quad.
    pub gradient: gradient::Packed,

    /// The [`Quad`] data of the [`Gradient`].
    pub quad: Quad,
}

#[allow(unsafe_code)]
unsafe impl Pod for Gradient {}

#[allow(unsafe_code)]
unsafe impl Zeroable for Gradient {}

/// A [`Gradient`] padded to whole `vec4<u32>`s, which the fragment shader reads from storage.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
struct Instance {
    gradient: Gradient,
    padding: [u32; 3],
}

#[allow(unsafe_code)]
unsafe impl Pod for Instance {}

#[allow(unsafe_code)]
unsafe impl Zeroable for Instance {}

const _: () = assert!(std::mem::size_of::<Instance>() == 15 * 16);

/// The layout of the instances the fragment shader reads (see `quad/gradient.wgsl`).
#[cfg(not(target_arch = "wasm32"))]
fn instance_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("iced_wgpu.quad.gradient.instances layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<Instance>() as u64),
            },
            count: None,
        }],
    })
}

#[derive(Debug)]
pub struct Layer {
    instances: Buffer<Instance>,
    staged: Vec<Instance>,
    #[cfg(not(target_arch = "wasm32"))]
    layout: wgpu::BindGroupLayout,
    #[cfg(not(target_arch = "wasm32"))]
    bind_group: wgpu::BindGroup,
    instance_count: usize,
}

impl Layer {
    pub fn new(device: &wgpu::Device) -> Self {
        // The web draws the WebGL variant, which reads its instances as vertex attributes only.
        #[cfg(not(target_arch = "wasm32"))]
        let usage =
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        #[cfg(target_arch = "wasm32")]
        let usage = wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST;

        let instances = Buffer::new(
            device,
            "iced_wgpu.quad.gradient.buffer",
            quad::INITIAL_INSTANCES,
            usage,
        );

        #[cfg(not(target_arch = "wasm32"))]
        let layout = instance_layout(device);

        Self {
            #[cfg(not(target_arch = "wasm32"))]
            bind_group: Self::bind_group(device, &layout, &instances),
            #[cfg(not(target_arch = "wasm32"))]
            layout,
            instances,
            staged: Vec::new(),
            instance_count: 0,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        instances: &Buffer<Instance>,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("iced_wgpu.quad.gradient.instances"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: instances.raw.as_entire_binding(),
            }],
        })
    }

    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        instances: &[Gradient],
    ) {
        self.staged.clear();
        self.staged
            .extend(instances.iter().map(|&gradient| Instance {
                gradient,
                padding: [0; 3],
            }));

        if self.instances.resize(device, instances.len()) {
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.bind_group = Self::bind_group(device, &self.layout, &self.instances);
            }
        }
        let _ = self.instances.write(encoder, belt, 0, &self.staged);

        self.instance_count = instances.len();
    }
}

#[derive(Debug, Clone)]
pub struct Pipeline {
    pipeline: wgpu::RenderPipeline,
}

impl Pipeline {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        constants_layout: &wgpu::BindGroupLayout,
        shader: crate::shader::Prepared,
    ) -> Self {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("iced_wgpu.quad.gradient.pipeline"),
            #[cfg(not(target_arch = "wasm32"))]
            bind_group_layouts: &[Some(constants_layout), Some(&instance_layout(device))],
            #[cfg(target_arch = "wasm32")]
            bind_group_layouts: &[Some(constants_layout)],
            immediate_size: 0,
        });

        // On the web this is the WebGL variant, with fewer inter-stage varyings (see build.rs).
        let shader = shader.create(device, "iced_wgpu.quad.gradient.shader");

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("iced_wgpu.quad.gradient.pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("gradient_vs_main"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Instance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    // WebGL2 has stricter attribute limits, so we use a reduced layout
                    // that skips colors_3, colors_4, and _padding (WebGL only uses 4 stops anyway).
                    // We use explicit offsets to read from correct buffer positions.
                    #[cfg(target_arch = "wasm32")]
                    attributes: &[
                        // Colors 1-2 (offset 0)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Uint32x4,
                            offset: 0,
                            shader_location: 0,
                        },
                        // Colors 3-4 (offset 16)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Uint32x4,
                            offset: 16,
                            shader_location: 1,
                        },
                        // Skip colors_3 @ 32, colors_4 @ 48
                        // Offsets 1-8 (offset 64)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Uint32x4,
                            offset: 64,
                            shader_location: 2,
                        },
                        // Direction (offset 80)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 80,
                            shader_location: 3,
                        },
                        // Gradient type (offset 96)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Uint32,
                            offset: 96,
                            shader_location: 4,
                        },
                        // Skip _padding @ 100
                        // Position & Scale (offset 112) - start of Quad
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 112,
                            shader_location: 5,
                        },
                        // Border color (offset 128)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 128,
                            shader_location: 6,
                        },
                        // Border radius (offset 144)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 144,
                            shader_location: 7,
                        },
                        // Border width (offset 160)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 160,
                            shader_location: 8,
                        },
                        // Shadow color (offset 176)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 176,
                            shader_location: 9,
                        },
                        // Shadow offset (offset 192)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 192,
                            shader_location: 10,
                        },
                        // Shadow blur radius (offset 200)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32,
                            offset: 200,
                            shader_location: 11,
                        },
                        // Shadow inset + spread_radius(f32 bits) + snap + border_only (offset 204)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Uint32x4,
                            offset: 204,
                            shader_location: 12,
                        },
                        // Border dash [on, off] (offset 220)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 220,
                            shader_location: 13,
                        },
                    ],
                    // Native has full 8 gradient stops with all fields
                    // Use explicit offsets to match the Gradient struct layout
                    #[cfg(not(target_arch = "wasm32"))]
                    attributes: &[
                        // Colors 1-2 (offset 0)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Uint32x4,
                            offset: 0,
                            shader_location: 0,
                        },
                        // Colors 3-4 (offset 16)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Uint32x4,
                            offset: 16,
                            shader_location: 1,
                        },
                        // Colors 5-6 (offset 32)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Uint32x4,
                            offset: 32,
                            shader_location: 2,
                        },
                        // Colors 7-8 (offset 48)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Uint32x4,
                            offset: 48,
                            shader_location: 3,
                        },
                        // Offsets 1-8 (offset 64)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Uint32x4,
                            offset: 64,
                            shader_location: 4,
                        },
                        // Direction (offset 80)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 80,
                            shader_location: 5,
                        },
                        // Gradient type (offset 96)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Uint32,
                            offset: 96,
                            shader_location: 6,
                        },
                        // Padding (offset 100) - 3 u32s
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Uint32x3,
                            offset: 100,
                            shader_location: 7,
                        },
                        // Position & Scale (offset 112) - start of Quad
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 112,
                            shader_location: 8,
                        },
                        // Border color (offset 128)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 128,
                            shader_location: 9,
                        },
                        // Border radius (offset 144)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 144,
                            shader_location: 10,
                        },
                        // Border width (offset 160)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 160,
                            shader_location: 11,
                        },
                        // Shadow color (offset 176)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 176,
                            shader_location: 12,
                        },
                        // Shadow offset + blur radius (offset 192): one attribute, since
                        // a vertex shader gets 16 and the dash needs the last one.
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x3,
                            offset: 192,
                            shader_location: 13,
                        },
                        // Shadow inset + spread_radius(f32 bits) + snap + border_only (offset 204)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Uint32x4,
                            offset: 204,
                            shader_location: 14,
                        },
                        // Border dash [on, off] (offset 220)
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 220,
                            shader_location: 15,
                        },
                    ],
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("gradient_fs_main"),
                targets: &quad::color_target_state(format),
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
        });

        Self { pipeline }
    }

    pub fn render<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        constants: &'a wgpu::BindGroup,
        layer: &'a Layer,
        range: Range<usize>,
    ) {
        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_bind_group(0, constants, &[]);
        #[cfg(not(target_arch = "wasm32"))]
        render_pass.set_bind_group(1, &layer.bind_group, &[]);
        render_pass.set_vertex_buffer(0, layer.instances.slice(..));

        render_pass.draw(0..6, range.start as u32..range.end as u32);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use futures::executor::block_on;

    /// Only the position and the instance cross to the fragment shader, so the pipelines build
    /// on GPUs with few inter-stage variables, such as PowerVR's GLES with 15.
    #[test]
    #[ignore = "needs a GPU adapter"]
    fn needs_two_inter_stage_variables() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY),
            flags: wgpu::InstanceFlags::empty(),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("a GPU adapter");
        let (device, _queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits {
                max_bind_groups: 2,
                max_inter_stage_shader_variables: 2,
                ..wgpu::Limits::downlevel_defaults()
            },
            ..wgpu::DeviceDescriptor::default()
        }))
        .expect("a device");

        let constants = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        for shader in [
            crate::shader::QUAD_GRADIENT,
            crate::shader::QUAD_GRADIENT_CSS,
        ] {
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let _pipeline = Pipeline::new(
                &device,
                wgpu::TextureFormat::Rgba8UnormSrgb,
                &constants,
                shader,
            );
            let error = block_on(scope.pop());
            assert!(error.is_none(), "{error:?}");
        }
    }
}
