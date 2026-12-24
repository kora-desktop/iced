//! Small blurred pictures drawn together ahead of the frame.
//!
//! A canvas may blur hundreds of shapes a frame, each in a group of its own (see
//! [`crate::group`]). Drawn where they come, each takes a pass for its shapes, two for the blur
//! and one to go on with the target below. Groups that blur meshes alike are drawn side by side
//! on one texture instead and blurred at once, then each is composited inside the pass of the
//! target below, where its first layer comes.
use crate::core::renderer::Blend;
use crate::core::{Point, Rectangle, Size};
use crate::graphics::filter::Step;
use crate::graphics::group::Picture;
use crate::graphics::opacity::Region;
use crate::group::Target;
use crate::ink::Part;
use crate::triangle::Shelves;

use wgpu::util::DeviceExt;

/// The most textures of the size of the frame a frame draws such pictures on.
const MAX_SHEETS: usize = 6;

/// The widest blur shared, as a standard deviation in pixels. Wider ones need so much room between
/// them that little is gained.
const MAX_SIGMA: f32 = 16.0;

/// A picture that shares its texture.
#[derive(Debug, Clone, Copy)]
pub struct Entry {
    pub region: Region,
    /// Its size in pixels.
    pub size: Size<u32>,
    /// Where its corner lands on the target below.
    landing: (i32, i32),
    /// Which texture holds it, and where.
    pub sheet: usize,
    pub at: Point<u32>,
}

/// The textures of a frame, and what is on them.
#[derive(Debug, Default)]
pub struct Plan {
    /// In the order of their layers.
    pub entries: Vec<Entry>,
    /// How much of each texture is taken, and the blur it goes through.
    pub sheets: Vec<(Size<u32>, Vec<Step>)>,
}

/// Whether `picture` can share a texture: a small blur at most, put down as it is on whole
/// pixels. Returns where its corner lands.
pub fn shares(picture: &Picture, scale_factor: f32) -> Option<(i32, i32)> {
    let blurs = !picture.filters.is_empty()
        && picture
            .filters
            .iter()
            .all(|step| matches!(step, Step::Blur(sigma) if sigma * scale_factor <= MAX_SIGMA));

    (blurs
        && picture.blend == Blend::Normal
        && clear_of_corners(picture)
        && picture.tile.is_none()
        && !picture.full)
        .then(|| picture.aligned(scale_factor))
        .flatten()
}

/// Whether the rounded corners of its clip leave all of `picture`.
fn clear_of_corners(picture: &Picture) -> bool {
    let Some(radius) = picture.clip_radius else {
        return true;
    };
    let [a, b, c, d] = <[f32; 4]>::from(radius);
    let most = a.max(b).max(c).max(d);
    let (area, clip) = (picture.area(), picture.clip);

    (area.x >= clip.x + most && area.x + area.width <= clip.x + clip.width - most)
        || (area.y >= clip.y + most && area.y + area.height <= clip.y + clip.height - most)
        || most <= 0.0
}

/// Whether a picture of `size` whose layers draw on `drawn` blurs to the same pixels on a shared
/// texture. Its own texture cuts a blur made of several passes at its edges, or one made at a
/// smaller size, which shows only where the shapes leave the group.
pub fn blurs_alike(
    filters: &[Step],
    size: Size<u32>,
    scale_factor: f32,
    mut drawn: impl Iterator<Item = Rectangle<u32>>,
) -> bool {
    let sigmas = || {
        filters.iter().filter_map(|step| match step {
            Step::Blur(sigma) => Some(sigma * scale_factor),
            _ => None,
        })
    };
    if filters.len() == 1 && sigmas().all(|sigma| crate::filter::shrink(sigma).0 == 0) {
        return true;
    }
    // What is drawn is known to a few pixels.
    let room = sigmas()
        .map(|sigma| (3.0 * sigma).ceil() as u32)
        .sum::<u32>()
        .saturating_sub(3);

    drawn.all(|drawn| {
        drawn.x >= room
            && drawn.y >= room
            && drawn.x + drawn.width + room <= size.width
            && drawn.y + drawn.height + room <= size.height
    })
}

/// How far blurs spread what they draw, and the grid that keeps each picture's corner on whole
/// pixels while its sheet is halved, both in pixels.
fn spread(filters: &[Step], scale_factor: f32) -> (u32, u32) {
    filters.iter().fold((0, 1), |(reach, grid), step| {
        let Step::Blur(sigma) = step else {
            return (reach, grid);
        };
        let sigma = sigma * scale_factor;
        let (halvings, _) = crate::filter::shrink(sigma);
        // Halving and doubling back take in a pixel more at each size.
        let resized = if halvings > 0 { 2 << halvings } else { 0 };

        (
            reach + (3.0 * sigma).ceil() as u32 + resized,
            grid.max(1 << halvings),
        )
    })
}

/// How far from what is drawn blurs may leave anything, in pixels, at any of the sizes they go
/// through.
pub fn reach(filters: &[Step], scale_factor: f32) -> u32 {
    let (reach, grid) = spread(filters, scale_factor);
    reach + 2 * grid
}

impl Plan {
    /// Places each of `found`, a group, the size of its picture in pixels and where it lands, on
    /// textures no larger than `frame`. What finds no room is left out.
    pub fn new(
        found: Vec<(Region, Size<u32>, (i32, i32))>,
        pictures: &[Picture],
        frame: Size<u32>,
        scale_factor: f32,
    ) -> Self {
        let mut alike: Vec<(&[Step], Vec<(Region, Size<u32>, (i32, i32))>)> = Vec::new();
        for item in found {
            let Some(filters) = item.0.picture().map(|index| &pictures[index].filters[..]) else {
                continue;
            };
            match alike.iter_mut().find(|(steps, _)| *steps == filters) {
                Some((_, items)) => items.push(item),
                None => alike.push((filters, vec![item])),
            }
        }

        // The textures go to the blurs most pictures share.
        alike.sort_by_key(|(_, items)| std::cmp::Reverse(items.len()));

        let mut plan = Self::default();
        for (filters, mut items) in alike {
            items.sort_by_key(|(_, size, _)| std::cmp::Reverse(size.height));
            let (reach, grid) = spread(filters, scale_factor);

            let first = plan.sheets.len();
            // Between two pictures there is room for what each one's blur takes in.
            let mut shelves = Shelves::new(
                frame,
                (reach + 1).next_multiple_of(grid),
                MAX_SHEETS - first,
            );
            for (region, size, landing) in items {
                let room = Size::new(
                    size.width.next_multiple_of(grid).min(frame.width),
                    size.height.next_multiple_of(grid).min(frame.height),
                );
                if let Some((page, at)) = shelves.place(room) {
                    plan.entries.push(Entry {
                        region,
                        size,
                        landing,
                        sheet: first + page,
                        at,
                    });
                }
            }
            plan.sheets.extend(
                shelves
                    .pages()
                    .iter()
                    .map(|taken| (*taken, filters.to_vec())),
            );
        }
        plan.entries.sort_by_key(|entry| entry.region.start);
        plan
    }

    /// The picture `layer` is part of, with its place in [`Self::entries`].
    pub fn find(&self, layer: usize) -> Option<(usize, &Entry)> {
        let index = self
            .entries
            .partition_point(|entry| entry.region.end <= layer);

        self.entries
            .get(index)
            .filter(|entry| entry.region.start <= layer)
            .map(|entry| (index, entry))
    }
}

/// What composites a frame's pictures from their textures.
#[derive(Debug)]
pub struct Drawn {
    instances: wgpu::Buffer,
    /// The instances of each picture.
    ranges: Vec<std::ops::Range<u32>>,
    bindings: Vec<wgpu::BindGroup>,
}

#[derive(Debug, Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
#[repr(C)]
struct Instance {
    landing: [f32; 4],
    place: [f32; 4],
    opacity: f32,
}

impl Instance {
    /// The part of it that covers `part` of its picture.
    fn within(mut self, entry: &Entry, part: &Part) -> Option<Self> {
        let (x, y) = entry.landing;
        let [left, top, right, bottom] = &mut self.landing;
        *left = left.max((part[0] + x) as f32);
        *top = top.max((part[1] + y) as f32);
        *right = right.min((part[2] + x) as f32);
        *bottom = bottom.min((part[3] + y) as f32);

        (*right > *left && *bottom > *top).then_some(self)
    }
}

impl Drawn {
    pub fn new(
        device: &wgpu::Device,
        pipeline: &Pipeline,
        plan: &Plan,
        parts: &[Vec<Part>],
        sheets: &[Target],
        pictures: &[Picture],
        frame: Size<u32>,
        scale_factor: f32,
    ) -> Self {
        let mut instances = Vec::new();
        let ranges = plan
            .entries
            .iter()
            .zip(parts)
            .map(|(entry, parts)| {
                let first = instances.len() as u32;
                let whole = entry.instance(pictures, frame, scale_factor);
                instances.extend(parts.iter().filter_map(|part| whole.within(entry, part)));
                first..instances.len() as u32
            })
            .collect();
        // A buffer cannot be empty.
        if instances.is_empty() {
            instances.push(bytemuck::Zeroable::zeroed());
        }

        Self {
            ranges,
            instances: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("iced_wgpu.sheet.instances"),
                contents: bytemuck::cast_slice(&instances),
                usage: wgpu::BufferUsages::VERTEX,
            }),
            bindings: sheets
                .iter()
                .map(|sheet| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("iced_wgpu.sheet.bindings"),
                        layout: &pipeline.layout,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(sheet.view()),
                        }],
                    })
                })
                .collect(),
        }
    }

    /// Composites the picture at `index`, which is on the texture `sheet`.
    pub fn draw(
        &self,
        pipeline: &Pipeline,
        pass: &mut wgpu::RenderPass<'_>,
        index: usize,
        sheet: usize,
    ) {
        pass.set_pipeline(&pipeline.raw);
        pass.set_bind_group(0, &self.bindings[sheet], &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        crate::profile::draw_call();
        pass.draw(0..4, self.ranges[index].clone());
    }
}

impl Entry {
    fn instance(&self, pictures: &[Picture], frame: Size<u32>, scale_factor: f32) -> Instance {
        let (x, y) = (self.landing.0 as f32, self.landing.1 as f32);
        let whole = Rectangle::new(
            Point::new(x, y),
            Size::new(self.size.width as f32, self.size.height as f32),
        );
        let target = Rectangle::with_size(Size::new(frame.width as f32, frame.height as f32));
        let picture = self.region.picture().map(|index| &pictures[index]);
        // `snap` moves a corner left of or above the target onto it, and the far edges along.
        let landing = picture
            .and_then(|picture| (picture.clip * scale_factor).intersection(&whole))
            .and_then(|clip| clip.intersection(&target))
            .and_then(Rectangle::snap)
            .map(Rectangle::<f32>::from)
            .and_then(|clip| clip.intersection(&whole))
            .unwrap_or_default();

        Instance {
            landing: [
                landing.x,
                landing.y,
                landing.x + landing.width,
                landing.y + landing.height,
            ],
            place: [
                self.at.x as f32 - x,
                self.at.y as f32 - y,
                frame.width as f32,
                frame.height as f32,
            ],
            opacity: picture.map_or(0.0, |picture| picture.opacity),
        }
    }
}

/// The pipeline that composites a picture of a shared texture.
#[derive(Debug, Clone)]
pub struct Pipeline {
    raw: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

impl Pipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("iced_wgpu.sheet.layout"),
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
            label: Some("iced_wgpu.sheet.pipeline_layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = crate::shader::SHEET.create(device, "iced_wgpu.sheet.shader");

        let raw = crate::profile::render_pipeline(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some("iced_wgpu.sheet.pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Instance>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x4,
                            1 => Float32x4,
                            2 => Float32,
                        ],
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
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..wgpu::PrimitiveState::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: crate::pipeline_cache::get(device).as_ref(),
            },
        );

        Self { raw, layout }
    }
}
