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

    /// Pads the instance to whole `vec4<u32>`s, which the fragment shader reads from storage.
    padding: [u32; 3],
}

impl Gradient {
    /// A quad filled with the packed gradient.
    pub fn new(gradient: gradient::Packed, quad: Quad) -> Self {
        Self {
            gradient,
            quad,
            padding: [0; 3],
        }
    }

    /// Whether it is no more than a gradient along one side of a plain box.
    pub fn is_fade(&self) -> bool {
        let quad = &self.quad;

        self.gradient.is_straight()
            && quad.border_only == 0
            && quad.border_radius.iter().all(|radius| *radius <= 0.0)
            && quad.border_widths.iter().all(|width| *width <= 0.0)
            && quad.shadow_color.components()[3] <= 0.0
    }

    /// Whether it covers each pixel it draws on whole, and hides what is below.
    #[cfg(feature = "css")]
    pub fn fills_whole_pixels(&self, scale_factor: f32) -> bool {
        let quad = &self.quad;
        let [x, y] = quad.position;
        let [width, height] = quad.size;
        let whole = |edge: f32| {
            let edge = edge * scale_factor;
            // As `whole` in the shader.
            (edge - edge.round()).abs() < 0.001
        };

        self.gradient.is_opaque()
            && quad.border_only == 0
            && quad.border_radius.iter().all(|radius| *radius <= 0.0)
            && (quad.shadow_inset == 1 || quad.shadow_color.components()[3] <= 0.0)
            && (quad.snap & 1 == 1 || [x, y, x + width, y + height].into_iter().all(whole))
    }

    /// It with its lengths where it draws, which a group drawn in place leaves on its picture.
    pub fn settled(&self) -> Self {
        let mut settled = *self;
        let [x, y] = self.gradient.shifted();
        let quad = &mut settled.quad;
        quad.position[0] += x;
        quad.position[1] += y;
        // A tile is where a shadow would be.
        if quad.shadow_inset == 1 && quad.shadow_color.components()[3] <= 0.0 {
            quad.shadow_offset[0] += x;
            quad.shadow_offset[1] += y;
        }
        settled.gradient.settle();
        settled
    }
}

#[allow(unsafe_code)]
unsafe impl Pod for Gradient {}

#[allow(unsafe_code)]
unsafe impl Zeroable for Gradient {}

const _: () = assert!(std::mem::size_of::<Gradient>() == 15 * 16);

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
                min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<Gradient>() as u64),
            },
            count: None,
        }],
    })
}

/// The gradient quads of every layer.
#[derive(Debug)]
pub struct Instances {
    buffer: Buffer<Gradient>,
    pending: Vec<Gradient>,
    #[cfg(not(target_arch = "wasm32"))]
    layout: wgpu::BindGroupLayout,
    #[cfg(not(target_arch = "wasm32"))]
    bind_group: wgpu::BindGroup,
}

impl Instances {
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
            buffer: instances,
            pending: Vec::new(),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        instances: &Buffer<Gradient>,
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

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn extend(&mut self, more: impl Iterator<Item = Gradient>) {
        self.pending.extend(more);
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }

    #[cfg(test)]
    pub fn bytes(&self) -> u64 {
        self.buffer.size()
    }

    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
    ) {
        if self.buffer.hold(device, self.pending.len()) {
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.bind_group = Self::bind_group(device, &self.layout, &self.buffer);
            }
        }
        if !self.pending.is_empty() {
            let _ = self.buffer.write(encoder, belt, 0, &self.pending);
        }
    }
}

#[derive(Debug, Clone)]
pub struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    /// Draws the ones that are no more than a fade.
    #[cfg(not(target_arch = "wasm32"))]
    fade: Option<wgpu::RenderPipeline>,
}

impl Pipeline {
    /// The pipeline of plain gradients, with the one for fades beside it. The web has none: its
    /// gradients keep four stops.
    pub fn plain(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        constants_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let plain = || {
            Self::new(
                device,
                format,
                constants_layout,
                crate::shader::QUAD_GRADIENT,
            )
        };

        #[cfg(target_arch = "wasm32")]
        return plain();

        #[cfg(not(target_arch = "wasm32"))]
        {
            let (plain, fade) = crate::engine::both(plain, || {
                quad::fade::build(device, format, constants_layout)
            });

            Self {
                fade: Some(fade),
                ..plain
            }
        }
    }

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

        let pipeline = crate::profile::render_pipeline(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some("iced_wgpu.quad.gradient.pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("gradient_vs_main"),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Gradient>() as u64,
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
                            // Origin (offset 100)
                            wgpu::VertexAttribute {
                                format: wgpu::VertexFormat::Float32x3,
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
            },
        );

        Self {
            pipeline,
            #[cfg(not(target_arch = "wasm32"))]
            fade: None,
        }
    }

    pub fn render<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        (constants, offset): (&'a wgpu::BindGroup, u32),
        instances: &'a Instances,
        range: Range<usize>,
    ) {
        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_bind_group(0, constants, &[offset]);
        #[cfg(not(target_arch = "wasm32"))]
        render_pass.set_bind_group(1, &instances.bind_group, &[]);
        render_pass.set_vertex_buffer(0, instances.buffer.slice(..));

        crate::profile::draw_call();

        render_pass.draw(0..6, range.start as u32..range.end as u32);
    }

    /// Draws gradients that are each a [fade](Gradient::is_fade), in a layer nothing clips.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn render_fades<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        (constants, offset): (&'a wgpu::BindGroup, u32),
        instances: &'a Instances,
        range: Range<usize>,
    ) {
        let Some(fade) = &self.fade else {
            return self.render(render_pass, (constants, offset), instances, range);
        };
        render_pass.set_pipeline(fade);
        render_pass.set_bind_group(0, constants, &[offset]);
        render_pass.set_vertex_buffer(0, instances.buffer.slice(..));

        crate::profile::draw_call();

        render_pass.draw(
            0..quad::fade::VERTICES,
            range.start as u32..range.end as u32,
        );
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use futures::executor::block_on;

    /// The fewest inter-stage variables of a GPU we ship to: PowerVR GE8320's GLES reports 15
    /// (`MAX_VARYING_VECTORS`), the GLES 3.0 minimum and wgpu's downlevel default. The pipelines
    /// use seven.
    const FEWEST_INTER_STAGE_VARIABLES: u32 = 15;

    #[test]
    #[ignore = "needs a GPU adapter"]
    fn fits_the_fewest_inter_stage_variables() {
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
                max_inter_stage_shader_variables: FEWEST_INTER_STAGE_VARIABLES,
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

    /// A gradient drawn after other instances reads its own colors and border from the
    /// instance buffer, not the first instance's.
    #[test]
    #[ignore = "needs a GPU adapter"]
    fn a_later_instance_reads_its_own_data() {
        use crate::Renderer;
        use crate::core::renderer::{Headless, Quad};
        use crate::core::{
            Background, Border, Color, Font, Pixels, Point, Rectangle, Renderer as _, Size,
        };
        use crate::graphics::Viewport;

        const SIZE: u32 = 80;
        let mut renderer = block_on(<Renderer as Headless>::new(
            Font::DEFAULT,
            Pixels(16.0),
            None,
        ))
        .expect("a GPU adapter");
        renderer.reset(Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32)));

        let gradient = |from: Color, to: Color| {
            Background::Gradient(crate::core::Gradient::Linear(
                crate::core::gradient::Linear::new(0.0)
                    .add_stop(0.0, from)
                    .add_stop(1.0, to),
            ))
        };
        let quad = |x: f32, y: f32, border: Border| Quad {
            bounds: Rectangle::new(Point::new(x, y), Size::new(40.0, 40.0)),
            border,
            ..Quad::default()
        };
        // Solid, gradient, solid, gradient: the second gradient is instance 1 of its batch.
        renderer.fill_quad(quad(0.0, 0.0, Border::default()), Color::WHITE);
        renderer.fill_quad(
            quad(40.0, 0.0, Border::default()),
            gradient(
                Color::from_rgb(1.0, 0.0, 0.0),
                Color::from_rgb(1.0, 0.0, 0.0),
            ),
        );
        renderer.fill_quad(quad(0.0, 40.0, Border::default()), Color::WHITE);
        renderer.fill_quad(
            quad(
                40.0,
                40.0,
                Border {
                    color: Color::from_rgb(1.0, 1.0, 0.0),
                    width: 6.0,
                    ..Border::default()
                },
            ),
            gradient(
                Color::from_rgb(0.0, 0.0, 1.0),
                Color::from_rgb(0.0, 1.0, 0.0),
            ),
        );

        let pixels = renderer.screenshot(
            &Viewport::with_physical_size(Size::new(SIZE, SIZE), 1.0),
            Color::BLACK,
        );
        let at = |x: u32, y: u32| {
            let i = ((y * SIZE + x) * 4) as usize;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        };

        // It is dithered, by up to four levels of a dark color on an sRGB target.
        let [r, g, b] = at(60, 20);
        assert!(
            r >= 251 && g <= 4 && b <= 4,
            "the first gradient: {:?}",
            at(60, 20)
        );
        assert_eq!(at(42, 60), [255, 255, 0], "the second gradient's border");
        // Opposite corners inside the border, at either end of the second gradient: one bluer
        // and one greener, whichever way it runs.
        let ([_, g1, b1], [_, g2, b2]) = (at(48, 48), at(72, 72));
        assert!(
            (b1 > g1 && g2 > b2) || (g1 > b1 && b2 > g2),
            "the second gradient's stops: {:?} {:?}",
            at(48, 48),
            at(72, 72)
        );
    }
}
