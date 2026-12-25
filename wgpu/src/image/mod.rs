pub(crate) mod cache;
pub(crate) use cache::Cache;

mod atlas;
mod grace;

#[cfg(feature = "image")]
pub(crate) mod large;
#[cfg(feature = "image")]
mod raster;

#[cfg(feature = "svg")]
mod vector;

use crate::Buffer;
use crate::core::border;
use crate::core::image::FilterMethod;
use crate::core::{Rectangle, Size, Transformation};
use crate::graphics::Shell;

use bytemuck::{Pod, Zeroable};

use std::mem;
use std::sync::Arc;

pub use crate::graphics::Image;

pub type Batch = Vec<Image>;

#[derive(Debug, Clone)]
pub struct Pipeline {
    raw: wgpu::RenderPipeline,
    backend: wgpu::Backend,
    nearest_sampler: wgpu::Sampler,
    linear_sampler: wgpu::Sampler,
    texture_layout: wgpu::BindGroupLayout,
    constant_layout: wgpu::BindGroupLayout,
}

impl Pipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, backend: wgpu::Backend) -> Self {
        let nearest_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            min_filter: wgpu::FilterMode::Nearest,
            mag_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            min_filter: wgpu::FilterMode::Linear,
            mag_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let constant_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("iced_wgpu::image constants layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(mem::size_of::<Uniforms>() as u64),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("iced_wgpu::image texture atlas layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            }],
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("iced_wgpu::image pipeline layout"),
            bind_group_layouts: &[Some(&constant_layout), Some(&texture_layout)],
            immediate_size: 0,
        });

        let shader = crate::shader::IMAGE.create(device, "iced_wgpu image shader");

        let pipeline = crate::profile::render_pipeline(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some("iced_wgpu::image pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: mem::size_of::<Instance>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array!(
                            // Center
                            0 => Float32x2,
                            // Clip bounds
                            1 => Float32x4,
                            // Border radius
                            2 => Float32x4,
                            // Tile
                            3 => Float32x4,
                            // Rotation
                            4 => Float32,
                            // Opacity
                            5 => Float32,
                            // Atlas position
                            6 => Float32x2,
                            // Atlas scale
                            7 => Float32x2,
                            // Layer
                            8 => Sint32,
                        ),
                    })],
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

        Pipeline {
            raw: pipeline,
            backend,
            nearest_sampler,
            linear_sampler,
            texture_layout,
            constant_layout,
        }
    }

    pub fn create_cache(&self, device: &wgpu::Device, queue: &wgpu::Queue, shell: &Shell) -> Cache {
        Cache::new(
            device,
            queue,
            self.backend,
            self.texture_layout.clone(),
            shell,
        )
    }
}

#[derive(Default)]
pub struct State {
    layers: Vec<Layer>,
    prepare_layer: usize,
    /// The instances of every layer, one after the other.
    instances: Vec<Instance>,
    shared: Option<Shared>,
}

impl State {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn prepare(
        &mut self,
        pipeline: &Pipeline,
        device: &wgpu::Device,
        belt: &mut wgpu::util::StagingBelt,
        encoder: &mut wgpu::CommandEncoder,
        cache: &mut Cache,
        images: &Batch,
        transformation: Transformation,
        scale: f32,
    ) {
        let shared = self.shared.get_or_insert_with(|| {
            Shared::new(
                device,
                &pipeline.constant_layout,
                &pipeline.nearest_sampler,
                &pipeline.linear_sampler,
            )
        });
        // Every layer of a frame draws with the viewport's projection.
        debug_assert!(self.prepare_layer == 0 || shared.transformation == transformation);
        shared.transformation = transformation;

        if self.layers.len() <= self.prepare_layer {
            self.layers.push(Layer::default());
        }

        let layer = &mut self.layers[self.prepare_layer];
        layer.start = self.instances.len();
        layer.total = layer.start;

        let mut batch: Option<(Arc<wgpu::BindGroup>, FilterMethod)> = None;

        for image in images {
            match &image {
                #[cfg(feature = "image")]
                Image::Raster {
                    image,
                    bounds,
                    clip_bounds,
                } => {
                    let bounds = crate::on_pixels(*bounds * scale);
                    let clip_bounds = crate::on_pixels(*clip_bounds * scale);

                    // Too small to cover a pixel: skip this image, not the
                    // rest of the layer behind it.
                    if bounds.width < 1.0 || bounds.height < 1.0 {
                        continue;
                    }

                    if let Some((atlas_entry, bind_group)) =
                        cache.upload_raster(device, encoder, belt, &image.handle, bounds.size())
                    {
                        batch_for(
                            layer,
                            &mut batch,
                            bind_group,
                            image.filter_method,
                            &self.instances,
                        );

                        add_instances(
                            bounds,
                            clip_bounds,
                            image.border_radius * scale,
                            f32::from(image.rotation),
                            image.opacity,
                            atlas_entry,
                            &mut self.instances,
                        );
                    }
                }
                #[cfg(not(feature = "image"))]
                Image::Raster { .. } => continue,

                #[cfg(feature = "svg")]
                Image::Vector {
                    svg,
                    bounds,
                    clip_bounds,
                } => {
                    let bounds = crate::on_pixels(*bounds * scale);
                    let clip_bounds = crate::on_pixels(*clip_bounds * scale);

                    // Too small to cover a pixel: skip this image, not the
                    // rest of the layer behind it.
                    if bounds.width < 1.0 || bounds.height < 1.0 {
                        continue;
                    }

                    let rasterize_size = rasterize_size(svg, bounds, scale);

                    if let Some((atlas_entry, bind_group)) = cache.upload_vector(
                        device,
                        encoder,
                        belt,
                        &svg.handle,
                        svg.color,
                        rasterize_size,
                    ) {
                        batch_for(
                            layer,
                            &mut batch,
                            bind_group,
                            FilterMethod::Nearest,
                            &self.instances,
                        );

                        add_instances(
                            bounds,
                            clip_bounds,
                            border::radius(0),
                            f32::from(svg.rotation),
                            svg.opacity,
                            atlas_entry,
                            &mut self.instances,
                        );
                    }
                }
                #[cfg(not(feature = "svg"))]
                Image::Vector { .. } => continue,
            }
        }

        if let Some((atlas, filter)) = &batch {
            layer.push(atlas, *filter, &self.instances);
        }

        self.prepare_layer += 1;
    }

    /// Sends what the layers prepared to the GPU, once for all of them.
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
    ) {
        if let Some(shared) = &mut self.shared {
            shared.upload(device, encoder, belt, &self.instances);
        }
    }

    /// The bytes its instances take on the GPU.
    #[cfg(test)]
    pub fn bytes(&self) -> u64 {
        self.shared
            .as_ref()
            .map_or(0, |shared| shared.instances.size())
    }

    pub fn render<'a>(
        &'a self,
        pipeline: &'a Pipeline,
        layer: usize,
        bounds: Rectangle<u32>,
        render_pass: &mut wgpu::RenderPass<'a>,
    ) {
        if let (Some(layer), Some(shared)) = (self.layers.get(layer), &self.shared) {
            render_pass.set_pipeline(&pipeline.raw);

            render_pass.set_scissor_rect(bounds.x, bounds.y, bounds.width, bounds.height);

            layer.render(shared, render_pass);
        }
    }

    pub fn trim(&mut self) {
        for layer in &mut self.layers[..self.prepare_layer] {
            layer.clear();
        }

        self.prepare_layer = 0;
        self.instances.clear();
    }
}

/// Closes the current group of `layer` when the next image needs another
/// atlas or sampler. Groups are drawn in the order they close, so images keep
/// their submission order whatever their kind or filter.
fn batch_for(
    layer: &mut Layer,
    batch: &mut Option<(Arc<wgpu::BindGroup>, FilterMethod)>,
    atlas: &Arc<wgpu::BindGroup>,
    filter: FilterMethod,
    instances: &[Instance],
) {
    match batch {
        Some((current, current_filter)) if current == atlas && *current_filter == filter => {}
        _ => {
            if let Some((current, current_filter)) = batch.as_ref() {
                layer.push(current, *current_filter, instances);
            }

            *batch = Some((Arc::clone(atlas), filter));
        }
    }
}

/// Where the images of a layer are in the instances all layers share.
#[derive(Debug, Default)]
struct Layer {
    /// Its first instance.
    start: usize,
    groups: Vec<Group>,
    /// The instances up to the end of its last group.
    total: usize,
}

#[derive(Debug)]
struct Group {
    atlas: Arc<wgpu::BindGroup>,
    filter: FilterMethod,
    instance_count: usize,
}

impl Layer {
    fn push(&mut self, atlas: &Arc<wgpu::BindGroup>, filter: FilterMethod, instances: &[Instance]) {
        let new = instances.len() - self.total;

        if new > 0 {
            self.groups.push(Group {
                atlas: atlas.clone(),
                filter,
                instance_count: new,
            });

            self.total = instances.len();
        }
    }

    fn render<'a>(&'a self, shared: &'a Shared, render_pass: &mut wgpu::RenderPass<'a>) {
        render_pass.set_vertex_buffer(0, shared.instances.slice(..));

        let mut offset = self.start as u32;
        let mut sampler = None;

        for group in &self.groups {
            if sampler != Some(group.filter) {
                render_pass.set_bind_group(
                    0,
                    match group.filter {
                        FilterMethod::Nearest => &shared.nearest_layout,
                        FilterMethod::Linear => &shared.linear_layout,
                    },
                    &[],
                );

                sampler = Some(group.filter);
            }

            render_pass.set_bind_group(1, group.atlas.as_ref(), &[]);
            crate::profile::draw_call();
            render_pass.draw(0..6, offset..offset + group.instance_count as u32);

            offset += group.instance_count as u32;
        }
    }

    fn clear(&mut self) {
        self.groups.clear();
    }
}

/// What every layer draws from.
#[derive(Debug)]
struct Shared {
    transformation: Transformation,
    uniforms: wgpu::Buffer,
    instances: Buffer<Instance>,
    nearest_layout: wgpu::BindGroup,
    linear_layout: wgpu::BindGroup,
}

impl Shared {
    fn new(
        device: &wgpu::Device,
        constant_layout: &wgpu::BindGroupLayout,
        nearest_sampler: &wgpu::Sampler,
        linear_sampler: &wgpu::Sampler,
    ) -> Self {
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("iced_wgpu::image uniforms buffer"),
            size: mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let instances = Buffer::new(
            device,
            "iced_wgpu::image instance buffer",
            Instance::INITIAL,
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        );

        let bind = |sampler| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("iced_wgpu::image constants bind group"),
                layout: constant_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &uniforms,
                            offset: 0,
                            size: None,
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                ],
            })
        };

        Self {
            transformation: Transformation::IDENTITY,
            nearest_layout: bind(nearest_sampler),
            linear_layout: bind(linear_sampler),
            uniforms,
            instances,
        }
    }

    fn upload(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        instances: &[Instance],
    ) {
        let _ = self.instances.hold(device, instances.len());

        if instances.is_empty() {
            return;
        }

        let uniforms = Uniforms {
            transform: self.transformation.into(),
        };
        let bytes = bytemuck::bytes_of(&uniforms);

        belt.write_buffer(
            encoder,
            &self.uniforms,
            0,
            (bytes.len() as u64).try_into().expect("Sized uniforms"),
        )
        .copy_from_slice(bytes);

        let _ = self.instances.write(encoder, belt, 0, instances);
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Zeroable, Pod)]
struct Instance {
    _center: [f32; 2],
    _clip_bounds: [f32; 4],
    _border_radius: [f32; 4],
    _tile: [f32; 4],
    _rotation: f32,
    _opacity: f32,
    _position_in_atlas: [f32; 2],
    _size_in_atlas: [f32; 2],
    _layer: u32,
}

impl Instance {
    pub const INITIAL: usize = 20;
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Zeroable, Pod)]
struct Uniforms {
    transform: [f32; 16],
}

fn add_instances(
    bounds: Rectangle,
    clip_bounds: Rectangle,
    border_radius: border::Radius,
    rotation: f32,
    opacity: f32,
    entry: &atlas::Entry,
    instances: &mut Vec<Instance>,
) {
    let center = [
        bounds.x + bounds.width / 2.0,
        bounds.y + bounds.height / 2.0,
    ];

    let clip_bounds = [
        clip_bounds.x,
        clip_bounds.y,
        clip_bounds.width,
        clip_bounds.height,
    ];

    let border_radius = border_radius.into();

    match entry {
        atlas::Entry::Contiguous(allocation) => {
            add_instance(
                center,
                clip_bounds,
                border_radius,
                [bounds.x, bounds.y, bounds.width, bounds.height],
                rotation,
                opacity,
                allocation,
                instances,
            );
        }
        atlas::Entry::Fragmented { fragments, size } => {
            let scaling_x = bounds.width / size.width as f32;
            let scaling_y = bounds.height / size.height as f32;

            for fragment in fragments {
                let allocation = &fragment.allocation;
                let (fragment_x, fragment_y) = fragment.position;

                let Size {
                    width: fragment_width,
                    height: fragment_height,
                } = allocation.size();

                let tile = [
                    bounds.x + fragment_x as f32 * scaling_x,
                    bounds.y + fragment_y as f32 * scaling_y,
                    fragment_width as f32 * scaling_x,
                    fragment_height as f32 * scaling_y,
                ];
                let (center, tile) = turned_fragment(center, tile, rotation);

                add_instance(
                    center,
                    clip_bounds,
                    border_radius,
                    tile,
                    rotation,
                    opacity,
                    allocation,
                    instances,
                );
            }
        }
    }
}

/// A fragment `tile` of an image turned `rotation` about `center`, as the
/// shader draws it. The shader samples a tile about the tile's own centre, so
/// the fragment turns there and its centre moves to where the turn takes it.
fn turned_fragment(center: [f32; 2], tile: [f32; 4], rotation: f32) -> ([f32; 2], [f32; 4]) {
    let (sin, cos) = rotation.sin_cos();
    let dx = tile[0] + tile[2] / 2.0 - center[0];
    let dy = tile[1] + tile[3] / 2.0 - center[1];
    let moved = [
        center[0] + dx * cos - dy * sin,
        center[1] + dx * sin + dy * cos,
    ];

    (
        moved,
        [
            moved[0] - tile[2] / 2.0,
            moved[1] - tile[3] / 2.0,
            tile[2],
            tile[3],
        ],
    )
}

#[inline]
fn add_instance(
    center: [f32; 2],
    clip_bounds: [f32; 4],
    border_radius: [f32; 4],
    tile: [f32; 4],
    rotation: f32,
    opacity: f32,
    allocation: &atlas::Allocation,
    instances: &mut Vec<Instance>,
) {
    let (x, y) = allocation.position();
    let Size { width, height } = allocation.size();
    let layer = allocation.layer();
    let atlas_size = allocation.atlas_size();

    let instance = Instance {
        _center: center,
        _clip_bounds: clip_bounds,
        _border_radius: border_radius,
        _tile: tile,
        _rotation: rotation,
        _opacity: opacity,
        _position_in_atlas: [
            x as f32 / atlas_size.width as f32,
            y as f32 / atlas_size.height as f32,
        ],
        _size_in_atlas: [
            width as f32 / atlas_size.width as f32,
            height as f32 / atlas_size.height as f32,
        ],
        _layer: layer as u32,
    };

    instances.push(instance);
}

/// The size an SVG is rasterized at to draw into `bounds`, in physical pixels: the one it asks
/// for, so that it can be scaled by the GPU while it moves, or its box.
#[cfg(feature = "svg")]
fn rasterize_size(svg: &crate::core::svg::Svg, bounds: Rectangle, scale: f32) -> Size<u32> {
    svg.rasterize_size
        .map(|size| {
            Size::new(
                (size.width * scale).ceil() as u32,
                (size.height * scale).ceil() as u32,
            )
        })
        .unwrap_or_else(|| Size::new(bounds.width as u32, bounds.height as u32))
}

#[cfg(test)]
mod tests {
    use super::turned_fragment;
    use std::f32::consts::{FRAC_PI_2, PI};

    /// The box a fragment covers once turned about its own centre.
    fn covered(center: [f32; 2], tile: [f32; 4], rotation: f32) -> [f32; 4] {
        let (center, tile) = turned_fragment(center, tile, rotation);
        let quarter = (rotation / FRAC_PI_2).round() as i32 % 2 != 0;
        let (w, h) = if quarter {
            (tile[3], tile[2])
        } else {
            (tile[2], tile[3])
        };

        [center[0] - w / 2.0, center[1] - h / 2.0, w, h]
    }

    fn assert_near(a: [f32; 4], b: [f32; 4]) {
        assert!(
            a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-2),
            "{a:?} != {b:?}"
        );
    }

    /// The fragments of a 3840 by 2160 image, as a 2048 atlas cuts them.
    const FRAGMENTS: [[f32; 4]; 4] = [
        [0.0, 0.0, 2048.0, 2048.0],
        [2048.0, 0.0, 1792.0, 2048.0],
        [0.0, 2048.0, 2048.0, 112.0],
        [2048.0, 2048.0, 1792.0, 112.0],
    ];
    const W: f32 = 3840.0;
    const H: f32 = 2160.0;
    /// The top left of the image turned a quarter about its centre.
    const LEFT: f32 = (W - H) / 2.0;
    const TOP: f32 = (H - W) / 2.0;

    #[test]
    fn unturned_fragments_stay_put() {
        for tile in FRAGMENTS {
            assert_eq!(turned_fragment([W / 2.0, H / 2.0], tile, 0.0).1, tile);
        }
    }

    #[test]
    fn a_quarter_turn_moves_each_fragment_with_the_image() {
        // Clockwise, the image's point (x, y) goes to (H - y, x).
        for tile in FRAGMENTS {
            let [x, y, w, h] = tile;
            assert_near(
                covered([W / 2.0, H / 2.0], tile, FRAC_PI_2),
                [LEFT + H - y - h, TOP + x, h, w],
            );
        }
    }

    #[test]
    fn half_and_three_quarter_turns_move_each_fragment_with_the_image() {
        for tile in FRAGMENTS {
            let [x, y, w, h] = tile;
            assert_near(
                covered([W / 2.0, H / 2.0], tile, PI),
                [W - x - w, H - y - h, w, h],
            );
            // (x, y) goes to (y, W - x).
            assert_near(
                covered([W / 2.0, H / 2.0], tile, 3.0 * FRAC_PI_2),
                [LEFT + y, TOP + W - x - w, h, w],
            );
        }
    }

    #[test]
    fn fragments_of_a_scaled_offset_image_turn_about_its_centre() {
        // Drawn at a third of its size with its top left at (100, 50).
        let s = 1.0 / 3.0;
        let center = [100.0 + W * s / 2.0, 50.0 + H * s / 2.0];
        for [x, y, w, h] in FRAGMENTS {
            let tile = [100.0 + x * s, 50.0 + y * s, w * s, h * s];
            // The turned image's top left is its centre less half its turned size.
            let (left, top) = (center[0] - H * s / 2.0, center[1] - W * s / 2.0);
            assert_near(
                covered(center, tile, FRAC_PI_2),
                [left + (H - y - h) * s, top + x * s, h * s, w * s],
            );
        }
    }
}
