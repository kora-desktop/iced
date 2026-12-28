use crate::commands::Commands;

use wgpu::util::DeviceExt;

/// Converts `source` to `format`. Returns the texture and whether its red and blue are
/// swapped: when the driver refuses the pipeline that converts, the source is read as it is.
pub fn convert(
    device: &wgpu::Device,
    encoder: &mut Commands,
    source: wgpu::Texture,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, bool) {
    if source.format() == format {
        return (source, false);
    }

    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("iced_wgpu.offscreen.sampler"),
        ..wgpu::SamplerDescriptor::default()
    });

    #[derive(Debug, Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
    #[repr(C)]
    struct Ratio {
        u: f32,
        v: f32,
        // Padding field for 16-byte alignment.
        // See https://docs.rs/wgpu/latest/wgpu/struct.DownlevelFlags.html#associatedconstant.BUFFER_BINDINGS_NOT_16_BYTE_ALIGNED
        _padding: [f32; 2],
    }

    let ratio = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("iced-wgpu::triangle::msaa ratio"),
        contents: bytemuck::bytes_of(&Ratio {
            u: 1.0,
            v: 1.0,
            _padding: [0.0; 2],
        }),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::UNIFORM,
    });

    let constant_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("iced_wgpu.offscreen.blit.sampler_layout"),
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

    let constant_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("iced_wgpu.offscreen.sampler.bind_group"),
        layout: &constant_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: ratio.as_entire_binding(),
            },
        ],
    });

    let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("iced_wgpu.offscreen.blit.texture_layout"),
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

    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("iced_wgpu.offscreen.blit.pipeline_layout"),
        bind_group_layouts: &[Some(&constant_layout), Some(&texture_layout)],
        immediate_size: 0,
    });

    let pipeline = crate::engine::refusable(device, "screenshot color pipeline", || {
        let shader = crate::shader::BLIT.create(device, "iced_wgpu.offscreen.blit.shader");

        crate::profile::render_pipeline(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some("iced_wgpu.offscreen.blit.pipeline"),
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
                        blend: Some(crate::blend::STRAIGHT_OVER),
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
        )
    });
    let Some(pipeline) = pipeline else {
        return as_it_is(device, source, format);
    };

    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("iced_wgpu.offscreen.conversion.source_texture"),
        size: source.size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });

    let view = &texture.create_view(&wgpu::TextureViewDescriptor::default());

    let texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("iced_wgpu.offscreen.blit.texture_bind_group"),
        layout: &texture_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(
                &source.create_view(&wgpu::TextureViewDescriptor::default()),
            ),
        }],
    });

    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("iced_wgpu.offscreen.blit.render_pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: crate::profile::pass("iced_wgpu.offscreen.blit.render_pass", view)
            .as_ref()
            .map(crate::profile::Writes::get),
        occlusion_query_set: None,
        multiview_mask: None,
    });

    pass.set_pipeline(&pipeline);
    pass.set_bind_group(0, &constant_bind_group, &[]);
    pass.set_bind_group(1, &texture_bind_group, &[]);
    crate::profile::draw_call();
    pass.draw(0..6, 0..1);

    (texture, false)
}

/// The source read as it is, when it has four bytes a pixel as `format` does; otherwise
/// nothing can be read from it, and an empty texture of `format` is.
fn as_it_is(
    device: &wgpu::Device,
    source: wgpu::Texture,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, bool) {
    use wgpu::TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb, Rgba8Unorm, Rgba8UnormSrgb};

    let bgra = |format| matches!(format, Bgra8Unorm | Bgra8UnormSrgb);
    let readable = |format| bgra(format) || matches!(format, Rgba8Unorm | Rgba8UnormSrgb);
    if readable(source.format()) && source.usage().contains(wgpu::TextureUsages::COPY_SRC) {
        let swapped = bgra(source.format()) != bgra(format);
        return (source, swapped);
    }

    log::error!(
        "a screenshot of {:?} cannot be read without its pipeline",
        source.format()
    );
    let empty = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("iced_wgpu.offscreen.unreadable"),
        size: source.size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    (empty, false)
}
