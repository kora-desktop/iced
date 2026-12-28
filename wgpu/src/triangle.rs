//! Draw meshes of triangles.
mod msaa;

use crate::Buffer;
use crate::core::{Point, Rectangle, Size, Transformation, Vector};
use crate::graphics::Antialiasing;
use crate::graphics::mesh::{self, Mesh};
use crate::places::Places;

use rustc_hash::FxHashMap;
use std::collections::hash_map;
use std::sync::Weak;

const INITIAL_INDEX_COUNT: usize = 1_000;
const INITIAL_VERTEX_COUNT: usize = 1_000;

pub type Batch = Vec<Item>;

#[derive(Debug)]
pub enum Item {
    Group {
        transformation: Transformation,
        meshes: Vec<Mesh>,
    },
    Cached {
        transformation: Transformation,
        cache: mesh::Cache,
    },
}

#[derive(Debug)]
struct Upload {
    layer: Layer,
    transformation: Transformation,
    version: usize,
    batch: Weak<[Mesh]>,
}

#[derive(Debug, Default)]
pub struct Storage {
    /// By the drawing and which of its places it is for: each needs vertices of its own.
    uploads: FxHashMap<(mesh::Id, usize), Upload>,
    places: Places<mesh::Id>,
}

impl Storage {
    pub fn new() -> Self {
        Self::default()
    }

    fn get(&self, cache: &mesh::Cache, at: Transformation) -> Option<&Upload> {
        if cache.is_empty() {
            return None;
        }

        let place = self.places.find(cache.id(), at)?;
        self.uploads.get(&(cache.id(), place))
    }

    fn prepare(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        solid: &solid::Pipeline,
        gradient: &gradient::Pipeline,
        cache: &mesh::Cache,
        at: Transformation,
        new_transformation: Transformation,
    ) {
        let place = self.places.add(cache.id(), at);

        match self.uploads.entry((cache.id(), place)) {
            hash_map::Entry::Occupied(entry) => {
                let upload = entry.into_mut();

                if !cache.is_empty()
                    && (upload.version != cache.version()
                        || upload.transformation != new_transformation)
                {
                    upload.layer.prepare(
                        device,
                        encoder,
                        belt,
                        solid,
                        gradient,
                        cache.batch(),
                        new_transformation,
                    );

                    upload.batch = cache.downgrade();
                    upload.version = cache.version();
                    upload.transformation = new_transformation;
                }
            }
            hash_map::Entry::Vacant(entry) => {
                let mut layer = Layer::new(device, solid, gradient);

                layer.prepare(
                    device,
                    encoder,
                    belt,
                    solid,
                    gradient,
                    cache.batch(),
                    new_transformation,
                );

                let _ = entry.insert(Upload {
                    layer,
                    transformation: new_transformation,
                    version: cache.version(),
                    batch: cache.downgrade(),
                });

                log::debug!(
                    "New mesh upload: {:?} (total: {})",
                    cache.id(),
                    self.uploads.len()
                );
            }
        }
    }

    pub fn trim(&mut self) {
        self.uploads.retain(|(id, place), upload| {
            upload.batch.strong_count() > 0 && self.places.keeps(*id, *place)
        });
        self.places.clear();
    }
}

#[derive(Debug, Clone)]
pub struct Pipeline {
    msaa: Option<msaa::Pipeline>,
    solid: solid::Pipeline,
    gradient: gradient::Pipeline,
}

pub struct State {
    msaa: Option<msaa::State>,
    layers: Vec<Layer>,
    prepare_layer: usize,
    storage: Storage,
    /// The first prepared layer of each batch this frame, by the address of its items.
    starts: FxHashMap<usize, usize>,
    /// The pixels each batch drawn ahead covers on the main MSAA targets this frame.
    drawn: FxHashMap<usize, Option<Rectangle<u32>>>,
    /// Whether the main MSAA targets hold this frame's batches drawn ahead.
    ahead: bool,
    /// Turns drawing ahead off, to compare against the pass per batch.
    #[cfg(test)]
    pub(crate) behind: bool,
    /// The MSAA passes drawn this frame.
    #[cfg(test)]
    pub(crate) passes: u32,
}

impl State {
    pub fn new(device: &wgpu::Device, pipeline: &Pipeline) -> Self {
        Self {
            msaa: pipeline
                .msaa
                .as_ref()
                .map(|pipeline| msaa::State::new(device, pipeline)),
            layers: Vec::new(),
            prepare_layer: 0,
            storage: Storage::new(),
            starts: FxHashMap::default(),
            drawn: FxHashMap::default(),
            ahead: false,
            #[cfg(test)]
            behind: false,
            #[cfg(test)]
            passes: 0,
        }
    }

    pub fn prepare(
        &mut self,
        pipeline: &Pipeline,
        device: &wgpu::Device,
        belt: &mut wgpu::util::StagingBelt,
        encoder: &mut wgpu::CommandEncoder,
        items: &[Item],
        scale: Transformation,
        target_size: Size<u32>,
    ) {
        let projection =
            if let Some((state, pipeline)) = self.msaa.as_mut().zip(pipeline.msaa.as_ref()) {
                state.prepare(device, encoder, belt, pipeline, target_size) * scale
            } else {
                Transformation::orthographic(target_size.width, target_size.height) * scale
            };

        let _ = self
            .starts
            .insert(items.as_ptr() as usize, self.prepare_layer);

        for item in items {
            match item {
                Item::Group {
                    transformation,
                    meshes,
                } => {
                    if self.layers.len() <= self.prepare_layer {
                        self.layers
                            .push(Layer::new(device, &pipeline.solid, &pipeline.gradient));
                    }

                    let layer = &mut self.layers[self.prepare_layer];
                    layer.prepare(
                        device,
                        encoder,
                        belt,
                        &pipeline.solid,
                        &pipeline.gradient,
                        meshes,
                        projection * *transformation,
                    );

                    self.prepare_layer += 1;
                }
                Item::Cached {
                    transformation,
                    cache,
                } => {
                    self.storage.prepare(
                        device,
                        encoder,
                        belt,
                        &pipeline.solid,
                        &pipeline.gradient,
                        cache,
                        *transformation,
                        projection * *transformation,
                    );
                }
            }
        }
    }

    pub fn render(
        &mut self,
        pipeline: &Pipeline,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        start: usize,
        batch: &Batch,
        bounds: Rectangle,
        screen_transformation: Transformation,
    ) -> usize {
        // The main targets keep the meshes drawn ahead until the frame ends.
        let page = if self.ahead {
            msaa::Page::Spare
        } else {
            msaa::Page::Main
        };

        let msaa = self.msaa.as_ref().zip(pipeline.msaa.as_ref());

        #[cfg(test)]
        if msaa.is_some() {
            self.passes += 1;
        }

        if let Some((state, pipeline)) = msaa
            && page == msaa::Page::Spare
        {
            state.spare(pipeline);
        }

        render(
            encoder,
            target,
            msaa.map(|(state, pipeline)| (state, pipeline, page)),
            &pipeline.solid,
            &pipeline.gradient,
            bounds,
            self.items(start, batch, screen_transformation),
        );

        groups(batch)
    }

    /// How many prepared meshes `batch` takes, for a layer drawn elsewhere.
    pub fn len_of(&self, batch: &Batch) -> usize {
        groups(batch)
    }

    /// Where the prepared meshes of `batch` start, for [`render`](Self::render).
    pub fn start_of(&self, batch: &Batch) -> usize {
        self.starts
            .get(&(batch.as_ptr() as usize))
            .copied()
            .unwrap_or_default()
    }

    /// Draws, in one MSAA pass ahead of the frame, every batch that overlaps no
    /// batch before it. `render_in_pass` then composites each one inside the
    /// frame's pass, where `render` would end that pass for a full-target MSAA
    /// pass and blit per batch.
    pub fn prerender<'b>(
        &mut self,
        pipeline: &Pipeline,
        encoder: &mut wgpu::CommandEncoder,
        batches: impl IntoIterator<Item = (&'b Batch, Rectangle)>,
        screen_transformation: Transformation,
    ) {
        self.drawn.clear();
        self.ahead = false;

        #[cfg(test)]
        if self.behind {
            return;
        }

        let Some(msaa) = pipeline.msaa.as_ref().filter(|_| self.msaa.is_some()) else {
            return;
        };

        let mut plan = Vec::new();
        let mut taken: Vec<Rectangle<u32>> = Vec::new();

        for (batch, bounds) in batches {
            let key = batch.as_ptr() as usize;

            let Some(&start) = self.starts.get(&key) else {
                continue;
            };

            if self.drawn.contains_key(&key) {
                continue;
            }

            match self.extent(start, batch, bounds, screen_transformation) {
                None => {
                    let _ = self.drawn.insert(key, None);
                }
                Some(extent) if !taken.iter().any(|other| overlaps(other, &extent)) => {
                    taken.push(extent);
                    let _ = self.drawn.insert(key, Some(extent));
                    plan.push((start, batch, bounds));
                }
                Some(_) => {}
            }
        }

        if plan.is_empty() {
            return;
        }

        #[cfg(test)]
        {
            self.passes += 1;
        }

        let mut render_pass = msaa.render_pass(encoder, msaa::Page::Main, wgpu::StoreOp::Discard);

        for (start, batch, bounds) in plan {
            for (layer, meshes, transformation) in self.items(start, batch, screen_transformation) {
                layer.render(
                    &pipeline.solid,
                    &pipeline.gradient,
                    meshes,
                    bounds,
                    transformation,
                    &mut render_pass,
                );
            }
        }

        self.ahead = true;
    }

    /// Draws a batch inside `render_pass`, which draws on `target`, when it was
    /// drawn ahead or needs no MSAA. Returns how many prepared layers it used, or
    /// `None` when it needs `render`.
    pub fn render_in_pass(
        &self,
        pipeline: &Pipeline,
        render_pass: &mut wgpu::RenderPass<'_>,
        target: &wgpu::TextureView,
        start: usize,
        batch: &Batch,
        bounds: Rectangle,
        screen_transformation: Transformation,
    ) -> Option<usize> {
        let size = target.texture().size();
        let whole = Rectangle {
            x: 0,
            y: 0,
            width: size.width,
            height: size.height,
        };

        match self.msaa.as_ref().zip(pipeline.msaa.as_ref()) {
            Some((state, msaa)) => {
                let extent = *self.drawn.get(&(batch.as_ptr() as usize))?;

                if let Some(extent) = extent.and_then(|extent| intersection(&extent, &whole)) {
                    render_pass.set_scissor_rect(extent.x, extent.y, extent.width, extent.height);
                    state.blit(msaa, render_pass, msaa::Page::Main);
                }
            }
            None => {
                let bounds = bounds.intersection(&Rectangle::with_size(Size::new(
                    size.width as f32,
                    size.height as f32,
                )));

                for (layer, meshes, transformation) in bounds
                    .into_iter()
                    .flat_map(|_| self.items(start, batch, screen_transformation))
                {
                    layer.render(
                        &pipeline.solid,
                        &pipeline.gradient,
                        meshes,
                        bounds.unwrap_or(Rectangle::INFINITE),
                        transformation,
                        render_pass,
                    );
                }
            }
        }

        render_pass.set_scissor_rect(whole.x, whole.y, whole.width, whole.height);

        Some(groups(batch))
    }

    /// The prepared layers and meshes of a batch.
    fn items<'a>(
        &'a self,
        start: usize,
        batch: &'a Batch,
        screen_transformation: Transformation,
    ) -> impl Iterator<Item = (&'a Layer, &'a [Mesh], Transformation)> + 'a {
        let mut layer = start;

        batch.iter().filter_map(move |item| match item {
            Item::Group {
                transformation,
                meshes,
            } => {
                let prepared = &self.layers[layer];
                layer += 1;

                Some((
                    prepared,
                    meshes.as_slice(),
                    screen_transformation * *transformation,
                ))
            }
            Item::Cached {
                transformation,
                cache,
            } => {
                let upload = self.storage.get(cache, *transformation)?;

                Some((
                    &upload.layer,
                    cache.batch(),
                    screen_transformation * *transformation,
                ))
            }
        })
    }

    /// The pixels a batch draws on, as `Layer::render` clips its meshes.
    fn extent(
        &self,
        start: usize,
        batch: &Batch,
        bounds: Rectangle,
        screen_transformation: Transformation,
    ) -> Option<Rectangle<u32>> {
        self.items(start, batch, screen_transformation)
            .flat_map(|(_, meshes, transformation)| {
                meshes.iter().filter_map(move |mesh| {
                    bounds
                        .intersection(&(mesh.clip_bounds() * transformation))
                        .and_then(Rectangle::snap)
                })
            })
            .reduce(|a, b| union(&a, &b))
    }

    pub fn trim(&mut self) {
        self.storage.trim();

        self.prepare_layer = 0;
        self.starts.clear();
        self.drawn.clear();
        self.ahead = false;
    }
}

impl Pipeline {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        antialiasing: Option<Antialiasing>,
    ) -> Pipeline {
        Pipeline {
            msaa: antialiasing.map(|a| msaa::Pipeline::new(device, format, a)),
            solid: solid::Pipeline::new(device, format, antialiasing),
            gradient: gradient::Pipeline::new(device, format, antialiasing),
        }
    }

    /// Builds the gradient pipeline ahead of its first use.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn build_gradient(&self) {
        let _ = self.gradient.pipeline();
    }
}

/// How many prepared layers a batch uses.
fn groups(batch: &Batch) -> usize {
    batch
        .iter()
        .filter(|item| matches!(item, Item::Group { .. }))
        .count()
}

fn overlaps(a: &Rectangle<u32>, b: &Rectangle<u32>) -> bool {
    intersection(a, b).is_some()
}

fn intersection(a: &Rectangle<u32>, b: &Rectangle<u32>) -> Option<Rectangle<u32>> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);

    (right > x && bottom > y).then(|| Rectangle {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}

fn union(a: &Rectangle<u32>, b: &Rectangle<u32>) -> Rectangle<u32> {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);

    Rectangle {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

fn render<'a>(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    msaa: Option<(&msaa::State, &msaa::Pipeline, msaa::Page)>,
    solid: &solid::Pipeline,
    gradient: &gradient::Pipeline,
    bounds: Rectangle,
    group: impl Iterator<Item = (&'a Layer, &'a [Mesh], Transformation)>,
) {
    {
        let mut render_pass = if let Some((_state, pipeline, page)) = msaa {
            pipeline.render_pass(encoder, page, wgpu::StoreOp::Store)
        } else {
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("iced_wgpu.triangle.render_pass"),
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
                timestamp_writes: crate::profile::pass("iced_wgpu.triangle.render_pass", target)
                    .as_ref()
                    .map(crate::profile::Writes::get),
                occlusion_query_set: None,
                multiview_mask: None,
            })
        };

        for (layer, meshes, transformation) in group {
            layer.render(
                solid,
                gradient,
                meshes,
                bounds,
                transformation,
                &mut render_pass,
            );
        }
    }

    if let Some((state, pipeline, page)) = msaa {
        state.render(pipeline, encoder, target, page);
    }
}

#[derive(Debug)]
pub struct Layer {
    index_buffer: Buffer<u32>,
    solid: solid::Layer,
    gradient: gradient::Layer,
}

impl Layer {
    fn new(device: &wgpu::Device, solid: &solid::Pipeline, gradient: &gradient::Pipeline) -> Self {
        Self {
            index_buffer: Buffer::new(
                device,
                "iced_wgpu.triangle.index_buffer",
                INITIAL_INDEX_COUNT,
                wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            ),
            solid: solid::Layer::new(device, &solid.constants_layout),
            gradient: gradient::Layer::new(device, &gradient.constants_layout),
        }
    }

    fn prepare(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        solid: &solid::Pipeline,
        gradient: &gradient::Pipeline,
        meshes: &[Mesh],
        transformation: Transformation,
    ) {
        // Count the total amount of vertices & indices we need to handle
        let count = mesh::attribute_count_of(meshes);

        // Then we ensure the current attribute buffers are big enough, resizing if necessary.
        // We are not currently using the return value of these functions as we have no system in
        // place to calculate mesh diff, or to know whether or not that would be more performant for
        // the majority of use cases. Therefore we will write GPU data every frame (for now).
        let _ = self.index_buffer.resize(device, count.indices);
        let _ = self.solid.vertices.resize(device, count.solid_vertices);
        let _ = self
            .gradient
            .vertices
            .resize(device, count.gradient_vertices);

        if self.solid.uniforms.resize(device, count.solids) {
            self.solid.constants =
                solid::Layer::bind_group(device, &self.solid.uniforms.raw, &solid.constants_layout);
        }

        if self.gradient.uniforms.resize(device, count.gradients) {
            self.gradient.constants = gradient::Layer::bind_group(
                device,
                &self.gradient.uniforms.raw,
                &gradient.constants_layout,
            );
        }

        let mut solid_vertex_offset = 0;
        let mut solid_uniform_offset = 0;
        let mut gradient_vertex_offset = 0;
        let mut gradient_uniform_offset = 0;
        let mut index_offset = 0;

        for mesh in meshes {
            let clip_bounds = mesh.clip_bounds() * transformation;
            let snap_distance = clip_bounds
                .snap()
                .map(|snapped_bounds| {
                    Point::new(snapped_bounds.x as f32, snapped_bounds.y as f32)
                        - clip_bounds.position()
                })
                .unwrap_or(Vector::ZERO);

            let uniforms = Uniforms::new(
                transformation
                    * mesh.transformation()
                    * Transformation::translate(snap_distance.x, snap_distance.y),
            );

            let indices = mesh.indices();

            index_offset += self
                .index_buffer
                .write(encoder, belt, index_offset, indices);

            match mesh {
                Mesh::Solid { buffers, .. } => {
                    solid_vertex_offset += self.solid.vertices.write(
                        encoder,
                        belt,
                        solid_vertex_offset,
                        &buffers.vertices,
                    );

                    solid_uniform_offset +=
                        self.solid
                            .uniforms
                            .write(encoder, belt, solid_uniform_offset, &[uniforms]);
                }
                Mesh::Gradient { buffers, .. } => {
                    gradient_vertex_offset += self.gradient.vertices.write(
                        encoder,
                        belt,
                        gradient_vertex_offset,
                        &buffers.vertices,
                    );

                    gradient_uniform_offset += self.gradient.uniforms.write(
                        encoder,
                        belt,
                        gradient_uniform_offset,
                        &[uniforms],
                    );
                }
            }
        }
    }

    fn render(
        &self,
        solid: &solid::Pipeline,
        gradient: &gradient::Pipeline,
        meshes: &[Mesh],
        bounds: Rectangle,
        transformation: Transformation,
        render_pass: &mut wgpu::RenderPass<'_>,
    ) {
        let mut num_solids = 0;
        let mut num_gradients = 0;
        let mut solid_offset = 0;
        let mut gradient_offset = 0;
        let mut index_offset = 0;
        let mut last_is_solid = None;

        for mesh in meshes {
            // Without its pipeline a gradient mesh is left out.
            let refused = matches!(mesh, Mesh::Gradient { .. }) && gradient.pipeline().is_none();
            let Some(clip_bounds) = bounds
                .intersection(&(mesh.clip_bounds() * transformation))
                .and_then(Rectangle::snap)
                .filter(|_| !refused)
            else {
                match mesh {
                    Mesh::Solid { buffers, .. } => {
                        solid_offset += buffers.vertices.len();
                        num_solids += 1;
                    }
                    Mesh::Gradient { buffers, .. } => {
                        gradient_offset += buffers.vertices.len();
                        num_gradients += 1;
                    }
                }
                index_offset += mesh.indices().len();
                continue;
            };

            render_pass.set_scissor_rect(
                clip_bounds.x,
                clip_bounds.y,
                clip_bounds.width,
                clip_bounds.height,
            );

            match mesh {
                Mesh::Solid { buffers, .. } => {
                    if !last_is_solid.unwrap_or(false) {
                        render_pass.set_pipeline(&solid.pipeline);

                        last_is_solid = Some(true);
                    }

                    render_pass.set_bind_group(
                        0,
                        &self.solid.constants,
                        &[(num_solids * std::mem::size_of::<Uniforms>()) as u32],
                    );

                    render_pass.set_vertex_buffer(
                        0,
                        self.solid
                            .vertices
                            .range(solid_offset, solid_offset + buffers.vertices.len()),
                    );

                    num_solids += 1;
                    solid_offset += buffers.vertices.len();
                }
                Mesh::Gradient { buffers, .. } => {
                    if last_is_solid.unwrap_or(true)
                        && let Some(pipeline) = gradient.pipeline()
                    {
                        render_pass.set_pipeline(pipeline);

                        last_is_solid = Some(false);
                    }

                    render_pass.set_bind_group(
                        0,
                        &self.gradient.constants,
                        &[(num_gradients * std::mem::size_of::<Uniforms>()) as u32],
                    );

                    render_pass.set_vertex_buffer(
                        0,
                        self.gradient
                            .vertices
                            .range(gradient_offset, gradient_offset + buffers.vertices.len()),
                    );

                    num_gradients += 1;
                    gradient_offset += buffers.vertices.len();
                }
            };

            render_pass.set_index_buffer(
                self.index_buffer
                    .range(index_offset, index_offset + mesh.indices().len()),
                wgpu::IndexFormat::Uint32,
            );

            crate::profile::draw_call();

            render_pass.draw_indexed(0..mesh.indices().len() as u32, 0, 0..1);

            index_offset += mesh.indices().len();
        }
    }
}

fn fragment_target(texture_format: wgpu::TextureFormat) -> wgpu::ColorTargetState {
    wgpu::ColorTargetState {
        format: texture_format,
        blend: Some(crate::blend::OVER),
        write_mask: wgpu::ColorWrites::ALL,
    }
}

fn primitive_state() -> wgpu::PrimitiveState {
    wgpu::PrimitiveState {
        topology: wgpu::PrimitiveTopology::TriangleList,
        front_face: wgpu::FrontFace::Cw,
        ..Default::default()
    }
}

fn multisample_state(antialiasing: Option<Antialiasing>) -> wgpu::MultisampleState {
    wgpu::MultisampleState {
        count: antialiasing.map(Antialiasing::sample_count).unwrap_or(1),
        mask: !0,
        alpha_to_coverage_enabled: false,
    }
}

#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct Uniforms {
    transform: [f32; 16],
    /// Uniform values must be 256-aligned;
    /// see: [`wgpu::Limits`] `min_uniform_buffer_offset_alignment`.
    _padding: [f32; 48],
}

impl Uniforms {
    pub fn new(transform: Transformation) -> Self {
        Self {
            transform: transform.into(),
            _padding: [0.0; 48],
        }
    }

    pub fn entry() -> wgpu::BindGroupLayoutEntry {
        wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<Self>() as u64),
            },
            count: None,
        }
    }

    pub fn min_size() -> Option<wgpu::BufferSize> {
        wgpu::BufferSize::new(std::mem::size_of::<Self>() as u64)
    }
}

mod solid {
    use crate::Buffer;
    use crate::graphics::Antialiasing;
    use crate::graphics::mesh;
    use crate::triangle;

    #[derive(Debug, Clone)]
    pub struct Pipeline {
        pub pipeline: wgpu::RenderPipeline,
        pub constants_layout: wgpu::BindGroupLayout,
    }

    #[derive(Debug)]
    pub struct Layer {
        pub vertices: Buffer<mesh::SolidVertex2D>,
        pub uniforms: Buffer<triangle::Uniforms>,
        pub constants: wgpu::BindGroup,
    }

    impl Layer {
        pub fn new(device: &wgpu::Device, constants_layout: &wgpu::BindGroupLayout) -> Self {
            let vertices = Buffer::new(
                device,
                "iced_wgpu.triangle.solid.vertex_buffer",
                triangle::INITIAL_VERTEX_COUNT,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            );

            let uniforms = Buffer::new(
                device,
                "iced_wgpu.triangle.solid.uniforms",
                1,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            );

            let constants = Self::bind_group(device, &uniforms.raw, constants_layout);

            Self {
                vertices,
                uniforms,
                constants,
            }
        }

        pub fn bind_group(
            device: &wgpu::Device,
            buffer: &wgpu::Buffer,
            layout: &wgpu::BindGroupLayout,
        ) -> wgpu::BindGroup {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("iced_wgpu.triangle.solid.bind_group"),
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer,
                        offset: 0,
                        size: triangle::Uniforms::min_size(),
                    }),
                }],
            })
        }
    }

    impl Pipeline {
        pub fn new(
            device: &wgpu::Device,
            format: wgpu::TextureFormat,
            antialiasing: Option<Antialiasing>,
        ) -> Self {
            let constants_layout =
                device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("iced_wgpu.triangle.solid.bind_group_layout"),
                    entries: &[triangle::Uniforms::entry()],
                });

            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("iced_wgpu.triangle.solid.pipeline_layout"),
                bind_group_layouts: &[Some(&constants_layout)],
                immediate_size: 0,
            });

            let shader =
                crate::shader::TRIANGLE_SOLID.create(device, "iced_wgpu.triangle.solid.shader");

            let pipeline = crate::profile::render_pipeline(
                device,
                &wgpu::RenderPipelineDescriptor {
                    label: Some("iced_wgpu::triangle::solid pipeline"),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("solid_vs_main"),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: std::mem::size_of::<mesh::SolidVertex2D>() as u64,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &wgpu::vertex_attr_array!(
                                // Position
                                0 => Float32x2,
                                // Color
                                1 => Float32x4,
                            ),
                        })],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some("solid_fs_main"),
                        targets: &[Some(triangle::fragment_target(format))],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    }),
                    primitive: triangle::primitive_state(),
                    depth_stencil: None,
                    multisample: triangle::multisample_state(antialiasing),
                    multiview_mask: None,
                    cache: crate::pipeline_cache::get(device).as_ref(),
                },
            );

            Self {
                pipeline,
                constants_layout,
            }
        }
    }
}

mod gradient {
    use crate::Buffer;
    use crate::graphics::Antialiasing;
    use crate::graphics::mesh;
    use crate::triangle;

    use std::sync::{Arc, OnceLock};

    #[derive(Debug, Clone)]
    pub struct Pipeline {
        /// Built when a gradient mesh is first drawn, since its shader is slow to compile.
        pipeline: Arc<OnceLock<Option<wgpu::RenderPipeline>>>,
        pub constants_layout: wgpu::BindGroupLayout,
        layout: wgpu::PipelineLayout,
        device: wgpu::Device,
        format: wgpu::TextureFormat,
        antialiasing: Option<Antialiasing>,
    }

    #[derive(Debug)]
    pub struct Layer {
        pub vertices: Buffer<mesh::GradientVertex2D>,
        pub uniforms: Buffer<triangle::Uniforms>,
        pub constants: wgpu::BindGroup,
    }

    impl Layer {
        pub fn new(device: &wgpu::Device, constants_layout: &wgpu::BindGroupLayout) -> Self {
            let vertices = Buffer::new(
                device,
                "iced_wgpu.triangle.gradient.vertex_buffer",
                triangle::INITIAL_VERTEX_COUNT,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            );

            let uniforms = Buffer::new(
                device,
                "iced_wgpu.triangle.gradient.uniforms",
                1,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            );

            let constants = Self::bind_group(device, &uniforms.raw, constants_layout);

            Self {
                vertices,
                uniforms,
                constants,
            }
        }

        pub fn bind_group(
            device: &wgpu::Device,
            uniform_buffer: &wgpu::Buffer,
            layout: &wgpu::BindGroupLayout,
        ) -> wgpu::BindGroup {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("iced_wgpu.triangle.gradient.bind_group"),
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: uniform_buffer,
                        offset: 0,
                        size: triangle::Uniforms::min_size(),
                    }),
                }],
            })
        }
    }

    impl Pipeline {
        pub fn new(
            device: &wgpu::Device,
            format: wgpu::TextureFormat,
            antialiasing: Option<Antialiasing>,
        ) -> Self {
            let constants_layout =
                device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("iced_wgpu.triangle.gradient.bind_group_layout"),
                    entries: &[triangle::Uniforms::entry()],
                });

            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("iced_wgpu.triangle.gradient.pipeline_layout"),
                bind_group_layouts: &[Some(&constants_layout)],
                immediate_size: 0,
            });

            Self {
                pipeline: Arc::default(),
                constants_layout,
                layout,
                device: device.clone(),
                format,
                antialiasing,
            }
        }

        pub fn pipeline(&self) -> Option<&wgpu::RenderPipeline> {
            crate::pipeline_cache::used(crate::pipeline_cache::TRIANGLE_GRADIENT);
            self.pipeline
                .get_or_init(|| {
                    let name = "triangle gradient pipeline";
                    let pipeline = crate::debug::trace::with(name, || {
                        crate::engine::refusable(&self.device, name, || self.build())
                    });
                    crate::pipeline_cache::built(&self.device);
                    pipeline
                })
                .as_ref()
        }

        fn build(&self) -> wgpu::RenderPipeline {
            let (device, format, antialiasing) = (&self.device, self.format, self.antialiasing);

            let shader = crate::shader::TRIANGLE_GRADIENT
                .create(device, "iced_wgpu.triangle.gradient.shader");

            crate::profile::render_pipeline(
                device,
                &wgpu::RenderPipelineDescriptor {
                    label: Some("iced_wgpu.triangle.gradient.pipeline"),
                    layout: Some(&self.layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("gradient_vs_main"),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: std::mem::size_of::<mesh::GradientVertex2D>() as u64,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &wgpu::vertex_attr_array!(
                                // Position
                                0 => Float32x2,
                                // Colors 1-2
                                1 => Uint32x4,
                                // Colors 3-4
                                2 => Uint32x4,
                                // Colors 5-6
                                3 => Uint32x4,
                                // Colors 7-8
                                4 => Uint32x4,
                                // Offsets
                                5 => Uint32x4,
                                // Direction
                                6 => Float32x4,
                                // Gradient type
                                7 => Uint32
                            ),
                        })],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some("gradient_fs_main"),
                        targets: &[Some(triangle::fragment_target(format))],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    }),
                    primitive: triangle::primitive_state(),
                    depth_stencil: None,
                    multisample: triangle::multisample_state(antialiasing),
                    multiview_mask: None,
                    cache: crate::pipeline_cache::get(device).as_ref(),
                },
            )
        }
    }
}
