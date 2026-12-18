//! The blend state the pipelines draw with.

/// Premultiplied "over", with the alpha written as `src * (1 - dst) + dst`, which equals
/// `src + dst * (1 - src)`, so every pixel reads the one under it.
///
/// RADV on AMD's RDNA 3.5 GPUs sometimes drops the writes of pixels whose result does not
/// depend on the target, such as opaque ones, when pixels near them in the same draw do: an
/// anti-aliased edge then shows a few pixels of what was under it for a frame.
pub const OVER: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::OneMinusDstAlpha,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};

/// [`OVER`] for colours that are not premultiplied.
pub const STRAIGHT_OVER: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: OVER.alpha,
};

/// Destination-out: what is under is kept by `1 - src` alpha. The alpha is written as
/// `dst - src * dst` so that, as in [`OVER`], every pixel reads the one under it.
pub const ERASE: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::DstAlpha,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::ReverseSubtract,
    },
};

/// Every state above, for tests.
#[cfg(test)]
const BLENDS: [(&str, wgpu::BlendState); 3] = [
    ("over", OVER),
    ("straight over", STRAIGHT_OVER),
    ("erase", ERASE),
];

#[cfg(test)]
mod tests {
    use super::BLENDS;
    use crate::Renderer;
    use crate::core::renderer::{Headless, Quad};
    use crate::core::{Color, Font, Pixels, Rectangle, Renderer as _, Size};
    use crate::graphics::Viewport;

    /// Rows half a pixel off the grid, drawn again and again, keep every pixel: their
    /// anti-aliased edges sit next to opaque pixels in the same draws.
    #[test]
    #[ignore = "draws on a GPU"]
    fn rows_drawn_again_keep_every_pixel() {
        let size = Size::new(360, 640);
        let viewport = Viewport::with_physical_size(size, 1.0);
        let mut renderer = futures::executor::block_on(<Renderer as Headless>::new(
            Font::DEFAULT,
            Pixels(16.0),
            None,
        ))
        .expect("a GPU adapter");
        let mut first: Option<Vec<u8>> = None;

        for frame in 0..1000 {
            renderer.reset(Rectangle::with_size(viewport.logical_size()));
            for row in 0..50 {
                let hue = (row * 37 % 100) as f32 / 100.0;
                renderer.fill_quad(
                    Quad {
                        bounds: Rectangle::new(
                            [hue * 90.0, row as f32 * 13.0 - 3.5].into(),
                            Size::new(200.0, 9.0),
                        ),
                        ..Quad::default()
                    },
                    Color::from_rgb(hue, 1.0 - hue, 0.3),
                );
            }
            let pixels = renderer.screenshot(&viewport, Color::WHITE);

            let Some(first) = &first else {
                first = Some(pixels);
                continue;
            };
            let off = pixels
                .chunks(4)
                .zip(first.chunks(4))
                .position(|(a, b)| a != b);
            assert_eq!(
                off.map(|i| (i % size.width as usize, i / size.width as usize)),
                None,
                "frame {frame} differs from the first at this pixel"
            );
        }
    }

    /// Thin strips whose alpha runs from 1 to 0 across their last row, or from 0 to 1, drawn
    /// again and again with each blend state, keep every pixel.
    #[test]
    #[ignore = "draws on a GPU"]
    fn strips_drawn_again_keep_every_pixel() {
        const SHADER: &str = r"
            struct Out {
                @builtin(position) position: vec4<f32>,
                @location(0) color: vec4<f32>,
                @location(1) bottom: f32,
            }

            @vertex
            fn vs_main(@builtin(vertex_index) v: u32, @builtin(instance_index) i: u32) -> Out {
                let hue = f32(i * 37u % 100u) / 100.0;
                let top = f32(i) * 13.0 + 4.5;
                let corner = vec2<f32>((vec2(1u, 2u) + v) % vec2(6u) < vec2(3u));
                let p = mix(vec2(hue * 90.0 + 1.0, top), vec2(hue * 90.0 + 199.0, top + 1.5), corner);
                var out: Out;
                out.position = vec4(p.x / 180.0 - 1.0, 1.0 - p.y / 320.0, 0.0, 1.0);
                out.color = vec4(hue, 1.0 - hue, 0.3, 1.0);
                out.bottom = top + 1.5;
                return out;
            }

            @fragment
            fn fs_main(input: Out) -> @location(0) vec4<f32> {
                return vec4(input.color.rgb, clamp(input.bottom - input.position.y, 0.0, 1.0));
            }

            @fragment
            fn fs_inverse(input: Out) -> @location(0) vec4<f32> {
                return vec4(input.color.rgb, clamp(input.position.y + 1.0 - input.bottom, 0.0, 1.0));
            }
        ";
        let (width, height): (u32, u32) = (360, 640);
        let renderer = futures::executor::block_on(<Renderer as Headless>::new(
            Font::DEFAULT,
            Pixels(16.0),
            None,
        ))
        .expect("a GPU adapter");
        let (device, queue) = (&renderer.engine.device, &renderer.engine.queue);
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let row = (width * 4).div_ceil(256) * 256;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        for ((name, blend), fragment) in BLENDS
            .into_iter()
            .flat_map(|blend| [(blend, "fs_main"), (blend, "fs_inverse")])
        {
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });
            let mut first: Option<Vec<u8>> = None;

            for frame in 0..1000 {
                // A new target each frame, as the repro that lost writes drew.
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let mut encoder =
                    device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: None,
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(&pipeline);
                    pass.draw(0..6, 0..60);
                }
                encoder.copy_texture_to_buffer(
                    texture.as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(row),
                            rows_per_image: None,
                        },
                    },
                    texture.size(),
                );
                let _ = queue.submit([encoder.finish()]);
                let slice = buffer.slice(..);
                slice.map_async(wgpu::MapMode::Read, |_| {});
                let _ = device.poll(wgpu::PollType::wait_indefinitely());
                let pixels: Vec<u8> = slice
                    .get_mapped_range()
                    .unwrap()
                    .chunks(row as usize)
                    .flat_map(|line| line[..width as usize * 4].to_vec())
                    .collect();
                buffer.unmap();

                let Some(first) = &first else {
                    first = Some(pixels);
                    continue;
                };
                let off = pixels
                    .chunks(4)
                    .zip(first.chunks(4))
                    .position(|(a, b)| a != b);
                assert_eq!(
                    off.map(|i| (i % width as usize, i / width as usize)),
                    None,
                    "{name} {fragment}: frame {frame} differs from the first at this pixel"
                );
            }
        }
    }
}
