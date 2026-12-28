use crate::Buffer;
use crate::core::Rectangle;
use crate::engine::both;
use crate::graphics::{Shell, color};
use crate::quad::shadow;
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

/// The solid quads of every layer.
#[derive(Debug)]
pub struct Instances {
    buffer: Buffer<Solid>,
    pending: Vec<Solid>,
}

impl Instances {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            buffer: Buffer::new(
                device,
                "iced_wgpu.quad.solid.buffer",
                quad::INITIAL_INSTANCES,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            ),
            pending: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn slice(&self) -> wgpu::BufferSlice<'_> {
        self.buffer.slice(..)
    }

    pub fn extend(&mut self, more: impl Iterator<Item = Solid>) {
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
        let _ = self.buffer.hold(device, self.pending.len());
        if !self.pending.is_empty() {
            let _ = self.buffer.write(encoder, belt, 0, &self.pending);
        }
    }
}

/// The plain pipeline draws quads without shadows or dashes until the full one, built when a
/// quad first needs it, exists; from then on the full one draws every quad.
/// Its shader takes a phone's GL driver most of a second to compile.
#[derive(Debug, Clone)]
pub struct Pipeline {
    plain: wgpu::RenderPipeline,
    /// The middle cells of split quads with an opaque fill, drawn without blending so a
    /// tiling GPU skips the pixels a later opaque cell covers.
    fill: wgpu::RenderPipeline,
    /// The middle cells of split quads with a translucent fill.
    fill_blended: wgpu::RenderPipeline,
    /// The edge cells of split quads.
    edges: wgpu::RenderPipeline,
    full: Arc<OnceLock<Option<wgpu::RenderPipeline>>>,
    /// Draws quads with a shadow that is kept (see [`shadow`]).
    shadow: Arc<OnceLock<Option<shadow::Pipeline>>>,
    constants_layout: wgpu::BindGroupLayout,
    /// Whether a thread was started to build `full`.
    #[cfg(target_os = "android")]
    building: Arc<AtomicBool>,
    /// Whether a thread was started to build `shadow`.
    #[cfg(target_os = "android")]
    building_shadow: Arc<AtomicBool>,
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
        full: bool,
    ) -> Self {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("iced_wgpu.quad.solid.pipeline"),
            bind_group_layouts: &[Some(constants_layout)],
            immediate_size: 0,
        });

        let shader = crate::shader::QUAD_SOLID.create(device, "iced_wgpu.quad.solid.shader");
        // Each compiles on its own thread on Android, where a phone's driver takes up to
        // 150 ms for one without a cache.
        let split = |fragment, blend| {
            build_with(
                device,
                format,
                &layout,
                &shader,
                "solid_vs_split",
                fragment,
                blend,
            )
        };

        let ((plain, full), (fill, (fill_blended, edges))) = both(
            || {
                both(
                    || build(device, format, &layout, &shader, "solid_fs_plain"),
                    || {
                        full.then(|| {
                            crate::debug::trace::with("quad full pipeline", || {
                                build(device, format, &layout, &shader, "solid_fs_main")
                            })
                        })
                    },
                )
            },
            || {
                both(
                    || split("solid_fs_fill", false),
                    || {
                        both(
                            || split("solid_fs_fill", true),
                            || split("solid_fs_plain", true),
                        )
                    },
                )
            },
        );

        Self {
            plain,
            fill,
            fill_blended,
            edges,
            full: Arc::new(
                full.map(|full| OnceLock::from(Some(full)))
                    .unwrap_or_default(),
            ),
            shadow: Arc::default(),
            constants_layout: constants_layout.clone(),
            #[cfg(target_os = "android")]
            building: Arc::default(),
            #[cfg(target_os = "android")]
            building_shadow: Arc::default(),
            #[cfg(target_os = "android")]
            shell,
            device: device.clone(),
            format,
            layout,
            shader,
        }
    }

    pub fn full(&self) -> Option<&wgpu::RenderPipeline> {
        crate::pipeline_cache::used(crate::pipeline_cache::QUAD_FULL);
        self.full
            .get_or_init(|| {
                let name = "quad full pipeline";
                let pipeline = crate::debug::trace::with(name, || {
                    crate::engine::refusable(&self.device, name, || {
                        build(
                            &self.device,
                            self.format,
                            &self.layout,
                            &self.shader,
                            "solid_fs_main",
                        )
                    })
                });
                crate::pipeline_cache::built(&self.device);
                pipeline
            })
            .as_ref()
    }

    /// The pipeline of kept shadows, if the driver takes it.
    pub fn shadow(&self) -> Option<&shadow::Pipeline> {
        crate::pipeline_cache::used(crate::pipeline_cache::QUAD_SHADOW);
        self.shadow
            .get_or_init(|| {
                let name = "quad shadow pipeline";
                let pipeline = crate::debug::trace::with(name, || {
                    crate::engine::refusable(&self.device, name, || {
                        shadow::Pipeline::new(&self.device, self.format, &self.constants_layout)
                    })
                });
                crate::pipeline_cache::built(&self.device);
                pipeline
            })
            .as_ref()
    }

    pub fn built_shadow(&self) -> Option<&shadow::Pipeline> {
        self.shadow.get().and_then(Option::as_ref)
    }

    /// The pipeline of kept shadows, for a shadow to keep. A phone builds it on another thread,
    /// as it does the one of [`effects`](Self::effects), and draws shadows blurred until then.
    pub fn kept(&self) -> Option<&shadow::Pipeline> {
        #[cfg(target_os = "android")]
        if self.shadow.get().is_none() {
            if !self.building_shadow.swap(true, Ordering::AcqRel) {
                let pipeline = self.clone();
                let _ = std::thread::Builder::new()
                    .name(String::from("iced_wgpu quad shadow"))
                    .spawn(move || {
                        let _ = pipeline.shadow();
                        pipeline.shell.request_redraw();
                    });
            }
            return None;
        }

        self.shadow()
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
            return full.as_ref().unwrap_or(&self.plain);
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

    /// The pipeline for quads with a shadow or a dashed border. Where the driver refused it,
    /// they draw with the plain one, without their effect, as a phone does until it is built.
    #[cfg(not(target_os = "android"))]
    pub fn effects(&self) -> &wgpu::RenderPipeline {
        self.full().unwrap_or(&self.plain)
    }

    pub fn render<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        (constants, offset): (&'a wgpu::BindGroup, u32),
        instances: &'a Instances,
        range: Range<usize>,
        effects: bool,
    ) {
        // Once the full pipeline exists it draws every quad: a phone GPU scrolls later with
        // two programs in a frame than with the full one alone.
        let pipeline = if effects {
            self.effects()
        } else {
            self.full
                .get()
                .and_then(Option::as_ref)
                .unwrap_or(&self.plain)
        };
        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, constants, &[offset]);
        render_pass.set_vertex_buffer(0, instances.buffer.slice(..));

        crate::profile::draw_call();

        render_pass.draw(0..6, range.start as u32..range.end as u32);
    }

    /// Draws quads with no shadow or dash in an unclipped layer as a flat middle and the
    /// anti-aliased cells around it, so most pixels skip the rounded-box math.
    ///
    /// The middles of a run draw before its edges, so a run ends where an edge of one quad
    /// would land on the middle of a later one. Runs of small quads draw whole, in one call.
    pub fn render_split<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        (constants, at): (&'a wgpu::BindGroup, u32),
        shared: &'a Instances,
        solids: &[Solid],
        offset: usize,
        scale: f32,
    ) {
        let mut start = 0;
        let mut whole = 0;
        while start < solids.len() {
            let (count, pays) = split_run(&solids[start..], scale);
            let end = start + count;

            if pays {
                self.render_whole(render_pass, (constants, at), shared, offset, whole..start);
                whole = end;

                let instances = (offset + start) as u32..(offset + end) as u32;
                let fill = if solids[start].is_opaque() {
                    &self.fill
                } else {
                    &self.fill_blended
                };
                render_pass.set_bind_group(0, constants, &[at]);
                render_pass.set_vertex_buffer(0, shared.buffer.slice(..));
                render_pass.set_pipeline(fill);
                crate::profile::draw_call();
                render_pass.draw(48..54, instances.clone());
                render_pass.set_pipeline(&self.edges);
                crate::profile::draw_call();
                render_pass.draw(0..48, instances);
            }

            start = end;
        }
        self.render_whole(render_pass, (constants, at), shared, offset, whole..start);
    }

    fn render_whole<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        constants: (&'a wgpu::BindGroup, u32),
        shared: &'a Instances,
        offset: usize,
        range: Range<usize>,
    ) {
        if !range.is_empty() {
            let range = offset + range.start..offset + range.end;
            self.render(render_pass, constants, shared, range, false);
        }
    }
}

/// Most quads one run of [`Pipeline::render_split`] takes, which bounds its overlap checks.
const SPLIT_RUN: usize = 64;

/// How many pixels the middles of a run cover for each of its quads before drawing them flat
/// saves more than the eight cells around each middle cost.
const MIDDLE_PAYS: f32 = 128.0 * 128.0;

/// How many of `solids`, from the first, draw their middles before their edges unchanged:
/// all with the same opacity, and no edge cell on a later middle. And whether their middles
/// are large enough to draw them so.
fn split_run(solids: &[Solid], scale: f32) -> (usize, bool) {
    let opaque = solids[0].is_opaque();
    let cells: Vec<_> = solids
        .iter()
        .take(SPLIT_RUN)
        .map(|solid| solid.cells(scale))
        .collect();

    let hidden = |next: usize| {
        let middle = grow(cells[next].1, 1.0);
        solids[next].is_opaque() != opaque
            || cells[..next].iter().any(|(outer, inner)| {
                overlaps(middle, grow(*outer, 1.0)) && !contains(grow(*inner, -1.0), middle)
            })
    };
    let count = (1..cells.len())
        .find(|next| hidden(*next))
        .unwrap_or(cells.len());
    let middles: f32 = cells[..count]
        .iter()
        .map(|(_, [x0, y0, x1, y1])| (x1 - x0) * (y1 - y0))
        .sum();

    (count, middles >= MIDDLE_PAYS * count as f32)
}

/// `[x0, y0, x1, y1]` grown by `amount` on every side.
fn grow([x0, y0, x1, y1]: [f32; 4], amount: f32) -> [f32; 4] {
    [x0 - amount, y0 - amount, x1 + amount, y1 + amount]
}

fn overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

fn contains(outer: [f32; 4], inner: [f32; 4]) -> bool {
    outer[0] <= inner[0] && outer[1] <= inner[1] && inner[2] <= outer[2] && inner[3] <= outer[3]
}

impl Solid {
    /// How its shaders read an instance.
    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array!(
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
            // Border only (where a kept shadow fits its mask; else unused)
            12 => Uint32,
            // Border dash [on, off]
            13 => Float32x2,
        );

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }

    /// Whether the quad has a shadow or a dashed border, which only the full shader draws.
    pub fn has_effects(&self) -> bool {
        self.quad.shadow_color.components()[3] > 0.0 || self.quad.border_dash[0] > 0.0
    }

    /// Whether the quad paints every pixel of `target` (physical pixels) with its opaque
    /// fill: no border, rounding or effect, and its box holds the target. A snapped quad's
    /// edges are on whole pixels, as the shader puts them; another's may be a thousandth of
    /// a pixel short, which shades the pixel all the same: 1600 points at 1.2 are 1919.9999
    /// pixels.
    pub fn covers(&self, scale: f32, target: Rectangle) -> bool {
        const SHORT: f32 = 0.001;
        let snapped = self.quad.snap == 1;
        let snap = |edge: f32| {
            // WGSL's round takes a half to the even side.
            if snapped {
                (edge + 0.001).round_ties_even()
            } else {
                edge
            }
        };
        let quad = &self.quad;
        let [x, y] = quad.position.map(|v| v * scale);
        let [width, height] = quad.size.map(|v| v * scale);
        let bordered =
            quad.border_widths.iter().any(|w| *w > 0.0) && quad.border_color.components()[3] > 0.0;

        self.is_opaque()
            && !self.has_effects()
            && !bordered
            && quad.border_only == 0
            && quad.snap <= 1
            && quad.border_radius == [0.0; 4]
            && snap(x) <= target.x + SHORT
            && snap(y) <= target.y + SHORT
            && snap(x + width) >= target.x + target.width - SHORT
            && snap(y + height) >= target.y + target.height - SHORT
    }

    fn is_opaque(&self) -> bool {
        self.color.components()[3] >= 1.0
    }

    /// The outer bounds and the middle cell of `solid_vs_split`, in physical pixels, as
    /// `[x0, y0, x1, y1]`; within a pixel, since snapping is left out.
    fn cells(&self, scale: f32) -> ([f32; 4], [f32; 4]) {
        let quad = &self.quad;
        let [x, y] = quad.position.map(|v| v * scale);
        let [width, height] = quad.size.map(|v| v * scale);
        let radius = quad
            .border_radius
            .map(|r| r.min(quad.size[0].min(quad.size[1]) / 2.0) * scale);
        let [top, right, bottom, left] = quad.border_widths.map(|w| w * scale);
        let [top_left, top_right, bottom_right, bottom_left] = radius;

        let outer = [x - 0.5, y - 0.5, x + width + 0.5, y + height + 0.5];
        let x0 = (x + top_left.max(bottom_left).max(left) + 1.0).clamp(outer[0], outer[2]);
        let y0 = (y + top_left.max(top_right).max(top) + 1.0).clamp(outer[1], outer[3]);
        let x1 = (x + width - top_right.max(bottom_right).max(right) - 1.0).clamp(x0, outer[2]);
        let y1 = (y + height - bottom_left.max(bottom_right).max(bottom) - 1.0).clamp(y0, outer[3]);

        (outer, [x0, y0, x1, y1])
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
    build_with(
        device,
        format,
        layout,
        shader,
        "solid_vs_main",
        fragment,
        true,
    )
}

/// A solid quad pipeline with the given entry points, blending or overwriting.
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
    if !blend && let Some(target) = &mut targets[0] {
        target.blend = None;
    }

    crate::profile::render_pipeline(
        device,
        &wgpu::RenderPipelineDescriptor {
            label: Some("iced_wgpu.quad.solid.pipeline"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(vertex),
                buffers: &[Some(Solid::layout())],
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
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxes(count: usize, side: f32) -> Vec<Solid> {
        let place = |index: usize| {
            let mut solid = Solid::zeroed();
            solid.color = color::pack(crate::core::Color::BLACK);
            solid.quad.position = [index as f32 * (side + 4.0), 0.0];
            solid.quad.size = [side; 2];
            solid.quad.border_radius = [side.min(24.0) / 2.0; 4];
            solid
        };
        (0..count).map(place).collect()
    }

    /// In pieces, a page of a thousand small boxes takes two to three times as long to draw.
    #[test]
    fn only_large_boxes_draw_in_pieces() {
        for side in [12.0, 24.0, 64.0] {
            assert_eq!(split_run(&boxes(9, side), 1.0), (9, false), "{side}");
        }
        assert_eq!(split_run(&boxes(9, 200.0), 1.0), (9, true));
        assert_eq!(split_run(&boxes(9, 100.0), 2.0), (9, true), "at 2x");

        let card = [boxes(1, 600.0), boxes(8, 24.0)].concat();
        assert!(split_run(&card, 1.0).1, "small boxes after a large one");
    }
}
