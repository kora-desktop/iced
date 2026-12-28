//! Linear gradients along one side of a plain box, for about the cost of a solid quad.
use crate::quad::gradient::Gradient;
use crate::quad::{self, Quad};

/// The strips of a fade: one before the first of its eight stops, one after the last, and those
/// between them.
pub const VERTICES: u32 = 9 * 6;

/// The pipeline that draws each [`Gradient`] that [is a fade](Gradient::is_fade).
pub fn build(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    constants_layout: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let shader = crate::shader::QUAD_FADE.create(device, "iced_wgpu.quad.fade.shader");
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("iced_wgpu.quad.fade.pipeline"),
        bind_group_layouts: &[Some(constants_layout)],
        immediate_size: 0,
    });
    let quad = std::mem::offset_of!(Gradient, quad);
    let attribute = |shader_location, offset: usize, format| wgpu::VertexAttribute {
        format,
        offset: offset as u64,
        shader_location,
    };

    crate::profile::render_pipeline(
        device,
        &wgpu::RenderPipelineDescriptor {
            label: Some("iced_wgpu.quad.fade.pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("fade_vs_main"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Gradient>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &[
                        // Colors 1-8, two each
                        attribute(0, 0, wgpu::VertexFormat::Uint32x4),
                        attribute(1, 16, wgpu::VertexFormat::Uint32x4),
                        attribute(2, 32, wgpu::VertexFormat::Uint32x4),
                        attribute(3, 48, wgpu::VertexFormat::Uint32x4),
                        // Offsets 1-8
                        attribute(4, 64, wgpu::VertexFormat::Uint32x4),
                        // Direction
                        attribute(5, 80, wgpu::VertexFormat::Float32x4),
                        // Position & scale
                        attribute(
                            6,
                            quad + std::mem::offset_of!(Quad, position),
                            wgpu::VertexFormat::Float32x4,
                        ),
                        attribute(
                            7,
                            quad + std::mem::offset_of!(Quad, snap),
                            wgpu::VertexFormat::Uint32,
                        ),
                    ],
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fade_fs_main"),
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
        },
    )
}
