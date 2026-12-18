//! GPU time per pass and per labelled layer, for the frame profiler.
//!
//! With the `profile` feature, and while profiling is [`active`], every render pass is timed
//! with timestamp queries, and so is each kind of primitive of each layer where the GPU can
//! write timestamps inside a pass. The timestamps are resolved at the end of a frame and read a
//! few frames later, so the frame never waits for them. A finished [`Frame`] goes to
//! [`publish`](crate::graphics::profile::publish), to the system trace as counter tracks, to
//! the debugger as spans, and to `tracing` as events.
//!
//! A tiled GPU, as on phones, runs a pass tile by tile, so time inside a pass does not split
//! by draw there. Leaving each label out of some frames (`ICED_PROFILE_ABLATE`) measures it
//! instead. Without the feature every function here is empty.
pub use crate::graphics::profile::*;

/// The kind of primitive a timed stretch of a pass draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum Kind {
    Quads,
    Meshes,
    Shaders,
    Images,
    Text,
}

/// Device features the profiler uses where the adapter has them.
pub(crate) fn features(adapter: &wgpu::Adapter) -> wgpu::Features {
    features_for(adapter.get_info().backend, adapter.features())
}

/// What the profiler asks of a `backend` that offers `available`. GL reports timestamps
/// through `GL_ARB_timer_query`, whose readback stalls every frame, so only Vulkan, Metal and
/// DX12 time passes; elsewhere the profiler only counts.
fn features_for(backend: wgpu::Backend, available: wgpu::Features) -> wgpu::Features {
    let times = matches!(
        backend,
        wgpu::Backend::Vulkan | wgpu::Backend::Metal | wgpu::Backend::Dx12
    );
    if !cfg!(feature = "profile") || !times {
        return wgpu::Features::empty();
    }
    available & (wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES)
}

/// A pass's timestamp writes; the pass's descriptor borrows them with [`Writes::get`].
#[cfg(feature = "profile")]
pub(crate) struct Writes {
    set: wgpu::QuerySet,
    begin: u32,
}

/// A pass's timestamp writes; without the feature there are none.
#[cfg(not(feature = "profile"))]
pub(crate) enum Writes {}

impl Writes {
    /// The writes, for a `RenderPassDescriptor`'s `timestamp_writes`.
    pub(crate) fn get(&self) -> wgpu::RenderPassTimestampWrites<'_> {
        #[cfg(feature = "profile")]
        {
            wgpu::RenderPassTimestampWrites {
                query_set: &self.set,
                beginning_of_pass_write_index: Some(self.begin),
                end_of_pass_write_index: Some(self.begin + 1),
            }
        }
        #[cfg(not(feature = "profile"))]
        match *self {}
    }
}

pub(crate) use imp::*;

#[cfg(feature = "profile")]
mod imp {
    use super::{Frame, Kind, Label, Pass};
    use crate::graphics::profile as shared;

    use std::cell::RefCell;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Timestamps one frame can write; a frame past it times the rest as one.
    const QUERIES: u32 = 512;
    /// Frames whose timestamps can be on their way back at once.
    const SLOTS: usize = 4;

    #[derive(Debug, Clone, Copy)]
    enum Entry {
        Pass {
            name: &'static str,
            label: Option<Label>,
            begin: u32,
        },
        Segment {
            label: Option<Label>,
            at: u32,
            end: u32,
        },
    }

    #[derive(PartialEq, Eq)]
    enum State {
        Free,
        Resolved,
        Mapping,
    }

    struct Slot {
        resolve: wgpu::Buffer,
        read: wgpu::Buffer,
        state: State,
        ready: Arc<AtomicBool>,
        frame: Frame,
        entries: Vec<Entry>,
        queries: u32,
    }

    struct Gpu {
        device: wgpu::Device,
        set: wgpu::QuerySet,
        inside: bool,
        period: f64,
        slots: Vec<Slot>,
    }

    struct Recording {
        frame: Frame,
        entries: Vec<Entry>,
        queries: u32,
        slot: Option<usize>,
        target: Option<wgpu::Texture>,
        label: Option<Label>,
        pass_end: Option<u32>,
    }

    #[derive(Default)]
    struct Profiler {
        gpu: Option<Gpu>,
        recording: Option<Recording>,
        spare_entries: Vec<Vec<Entry>>,
        cpu: Vec<shared::Cpu>,
    }

    thread_local! {
        static PROFILER: RefCell<Profiler> = RefCell::new(Profiler::default());
    }

    fn with<T>(f: impl FnOnce(&mut Profiler) -> T) -> T {
        PROFILER.with(|profiler| f(&mut profiler.borrow_mut()))
    }

    fn recording<T: Default>(f: impl FnOnce(&mut Recording, Option<&Gpu>) -> T) -> T {
        if !shared::active() {
            return T::default();
        }
        with(|profiler| match &mut profiler.recording {
            Some(recording) => f(recording, profiler.gpu.as_ref()),
            None => T::default(),
        })
    }

    /// Starts profiling a frame drawn with `device`, and reads back what earlier frames timed.
    pub(crate) fn begin(device: &wgpu::Device, queue: &wgpu::Queue) {
        if !shared::active() {
            return;
        }
        shared::set_trace(
            |label| {
                if iced_debug::trace::enabled() {
                    iced_debug::trace::begin(&label.to_string());
                }
            },
            iced_debug::trace::end,
        );

        with(|profiler| {
            if profiler
                .gpu
                .as_ref()
                .is_none_or(|gpu| gpu.device != *device)
            {
                profiler.gpu = Gpu::new(device, queue);
            }

            let mut finished = Vec::new();
            if let Some(gpu) = &mut profiler.gpu {
                gpu.collect(&mut finished);
            }
            for (frame, entries) in finished {
                profiler.spare_entries.push(entries);
                emit(frame);
            }

            let slot = profiler
                .gpu
                .as_mut()
                .and_then(|gpu| gpu.slots.iter().position(|slot| slot.state == State::Free));
            let mut entries = profiler.spare_entries.pop().unwrap_or_default();
            entries.clear();
            let mut frame = shared::begin_frame();
            frame.inside_passes = profiler.gpu.as_ref().is_some_and(|gpu| gpu.inside);
            profiler.recording = Some(Recording {
                frame,
                entries,
                queries: 0,
                slot,
                target: None,
                label: None,
                pass_end: None,
            });
        });
    }

    /// Names the texture the frame is drawn into; passes into any other are offscreen.
    pub(crate) fn target(texture: Option<&wgpu::Texture>) {
        recording(|recording, _| recording.target = texture.cloned());
    }

    /// Counts the pixels drawn again this frame.
    pub(crate) fn damaged(area: u64) {
        shared::count(|counters| counters.damaged_area += area);
    }

    /// Times a pass called `name` drawing into `view`; its result goes in the pass's
    /// descriptor.
    pub(crate) fn pass(name: &'static str, view: &wgpu::TextureView) -> Option<super::Writes> {
        recording(|recording, gpu| {
            let texture = view.texture();
            let offscreen = recording
                .target
                .as_ref()
                .is_some_and(|target| target != texture);
            let area = u64::from(texture.width()) * u64::from(texture.height());
            let blur = name.contains("blur");
            shared::count(|counters| {
                counters.passes += 1;
                if offscreen {
                    counters.offscreen_passes += 1;
                    counters.offscreen_area += area;
                }
                if blur {
                    counters.blur_passes += 1;
                }
            });

            let gpu = gpu?;
            let _slot = recording.slot?;
            if recording.queries + 2 > QUERIES {
                recording.pass_end = None;
                return None;
            }
            let begin = recording.queries;
            recording.queries += 2;
            recording.pass_end = Some(begin + 1);
            recording.entries.push(Entry::Pass {
                name,
                label: recording.label,
                begin,
            });
            Some(super::Writes {
                set: gpu.set.clone(),
                begin,
            })
        })
    }

    /// Sets the label of the layer drawn now: the passes begun for it are its.
    pub(crate) fn layer_label(label: Option<Label>) {
        recording(|recording, _| recording.label = label);
    }

    /// Counts a layer of `label` with `primitives` in it.
    pub(crate) fn layer(label: Option<Label>, primitives: u32) {
        recording(|recording, _| {
            let spent = recording.frame.spent(label);
            spent.layers += 1;
            spent.primitives += primitives;
        });
        shared::count(|counters| counters.layers += 1);
    }

    /// Starts a timed stretch of `kind` primitives of `label` inside `pass`, where the GPU can.
    pub(crate) fn segment(pass: &mut wgpu::RenderPass<'_>, label: Option<Label>, _kind: Kind) {
        recording(|recording, gpu| {
            let Some(gpu) = gpu.filter(|gpu| gpu.inside) else {
                return;
            };
            let Some(end) = recording.pass_end else {
                return;
            };
            if recording.slot.is_none() || recording.queries + 1 > QUERIES {
                return;
            }
            let at = recording.queries;
            recording.queries += 1;
            pass.write_timestamp(&gpu.set, at);
            recording.entries.push(Entry::Segment { label, at, end });
        });
    }

    /// Whether this frame leaves the layers of `label` out, to measure them.
    pub(crate) fn skips(label: Option<Label>) -> bool {
        label.is_some() && recording(|recording, _| recording.frame.skipped == label)
    }

    /// Counts a draw call.
    #[inline]
    pub(crate) fn draw_call() {
        shared::count(|counters| counters.draw_calls += 1);
    }

    /// Counts bytes written to the GPU.
    #[inline]
    pub(crate) fn uploaded(bytes: u64) {
        shared::count(|counters| counters.uploaded_bytes += bytes);
    }

    /// Ends the frame: resolves its timestamps in `encoder`, to be read once it is submitted.
    pub(crate) fn end(encoder: &mut wgpu::CommandEncoder) {
        if !shared::active() {
            return;
        }
        with(|profiler| {
            let Some(mut recording) = profiler.recording.take() else {
                return;
            };
            recording.frame.counters = shared::take_counters();
            shared::take_cpu(&mut profiler.cpu);
            recording.frame.add_cpu(&profiler.cpu);
            profiler.cpu.clear();

            let slot = recording
                .slot
                .filter(|_| recording.queries > 0)
                .zip(profiler.gpu.as_mut());
            match slot {
                Some((index, gpu)) => {
                    let slot = &mut gpu.slots[index];
                    let bytes = u64::from(recording.queries) * 8;
                    encoder.resolve_query_set(&gpu.set, 0..recording.queries, &slot.resolve, 0);
                    encoder.copy_buffer_to_buffer(&slot.resolve, 0, &slot.read, 0, bytes);
                    slot.state = State::Resolved;
                    slot.queries = recording.queries;
                    slot.frame = recording.frame;
                    slot.entries = recording.entries;
                }
                None => {
                    profiler.spare_entries.push(recording.entries);
                    emit(recording.frame);
                }
            }
        });
    }

    impl Gpu {
        fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
            let features = device.features();
            if !features.contains(wgpu::Features::TIMESTAMP_QUERY) {
                return None;
            }
            // Dropped with this profiler's state when drawing moves to another device.
            let set = device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("iced_wgpu profile timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: QUERIES,
            });
            let size = u64::from(QUERIES) * 8;
            let slots = (0..SLOTS)
                .map(|_| Slot {
                    resolve: device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("iced_wgpu profile resolve"),
                        size,
                        usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                        mapped_at_creation: false,
                    }),
                    read: device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("iced_wgpu profile read"),
                        size,
                        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }),
                    state: State::Free,
                    ready: Arc::new(AtomicBool::new(false)),
                    frame: Frame::default(),
                    entries: Vec::new(),
                    queries: 0,
                })
                .collect();

            Some(Self {
                device: device.clone(),
                set,
                inside: features.contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES),
                period: f64::from(queue.get_timestamp_period()),
                slots,
            })
        }

        /// Maps the frames submitted since, and takes those whose timestamps are back.
        fn collect(&mut self, finished: &mut Vec<(Frame, Vec<Entry>)>) {
            for slot in &mut self.slots {
                if slot.state == State::Resolved {
                    slot.state = State::Mapping;
                    let ready = slot.ready.clone();
                    slot.read.slice(..u64::from(slot.queries) * 8).map_async(
                        wgpu::MapMode::Read,
                        move |result| {
                            ready.store(result.is_ok(), Ordering::Release);
                        },
                    );
                }
            }
            let _ = self.device.poll(wgpu::PollType::Poll);

            for slot in &mut self.slots {
                if slot.state != State::Mapping || !slot.ready.swap(false, Ordering::Acquire) {
                    continue;
                }
                let mut frame = std::mem::take(&mut slot.frame);
                let entries = std::mem::take(&mut slot.entries);
                if let Ok(view) = slot
                    .read
                    .slice(..u64::from(slot.queries) * 8)
                    .get_mapped_range()
                {
                    let stamps: &[u64] = bytemuck::cast_slice(&view);
                    time(&mut frame, &entries, stamps, self.period);
                }
                slot.read.unmap();
                slot.state = State::Free;
                finished.push((frame, entries));
            }
        }
    }

    /// Puts the timestamps of `entries` on the frame's passes and labels.
    fn time(frame: &mut Frame, entries: &[Entry], stamps: &[u64], period: f64) {
        let nanos = |from: u32, to: u32| -> u64 {
            let (Some(from), Some(to)) = (stamps.get(from as usize), stamps.get(to as usize))
            else {
                return 0;
            };
            (to.saturating_sub(*from) as f64 * period) as u64
        };

        let mut total = 0;
        for (index, entry) in entries.iter().enumerate() {
            match *entry {
                Entry::Pass { name, label, begin } => {
                    let pass = nanos(begin, begin + 1);
                    total += pass;
                    frame.passes.push(Pass {
                        name,
                        label,
                        nanos: pass,
                    });
                    // What its segments do not cover is the pass's own.
                    let inside: u64 = entries[index + 1..]
                        .iter()
                        .take_while(|entry| matches!(entry, Entry::Segment { .. }))
                        .map(|entry| match *entry {
                            Entry::Segment { at, end, .. } => {
                                let next = next_stamp(entries, at, end);
                                nanos(at, next)
                            }
                            Entry::Pass { .. } => 0,
                        })
                        .sum();
                    frame.add_gpu(label, pass.saturating_sub(inside));
                }
                Entry::Segment { label, at, end } => {
                    let next = next_stamp(entries, at, end);
                    frame.add_gpu(label, nanos(at, next));
                }
            }
        }
        frame.gpu_nanos = Some(total);
        frame
            .labels
            .sort_by(|a, b| b.gpu_nanos.cmp(&a.gpu_nanos).then(a.label.cmp(&b.label)));
    }

    /// Where the segment that starts at `at` ends: the next segment of its pass, or the pass's
    /// end.
    fn next_stamp(entries: &[Entry], at: u32, end: u32) -> u32 {
        entries
            .iter()
            .filter_map(|entry| match *entry {
                Entry::Segment {
                    at: other, end: e, ..
                } if e == end && other > at => Some(other),
                _ => None,
            })
            .min()
            .unwrap_or(end)
    }

    /// Sends a finished frame to every report.
    fn emit(frame: Frame) {
        if iced_debug::trace::enabled() {
            if let Some(nanos) = frame.gpu_nanos {
                iced_debug::trace::counter("iced gpu", nanos as i64);
            }
            for spent in &frame.labels {
                let label = spent
                    .label
                    .map_or_else(|| "unlabelled".to_owned(), |label| label.to_string());
                iced_debug::trace::counter(&format!("gpu {label}"), spent.gpu_nanos as i64);
                iced_debug::trace::counter(
                    &format!("cpu {label}"),
                    (spent.layout_nanos + spent.draw_nanos) as i64,
                );
            }
        }
        for spent in &frame.labels {
            if spent.gpu_nanos > 0 {
                iced_debug::timed(
                    || {
                        format!(
                            "gpu {}",
                            spent
                                .label
                                .map_or_else(|| "unlabelled".to_owned(), |l| l.to_string())
                        )
                    },
                    std::time::Duration::from_nanos(spent.gpu_nanos),
                );
            }
            tracing::trace!(
                target: "iced_wgpu::profile",
                frame = frame.number,
                label = %spent.label.map_or_else(|| "unlabelled".to_owned(), |l| l.to_string()),
                gpu_ns = spent.gpu_nanos,
                layout_ns = spent.layout_nanos,
                draw_ns = spent.draw_nanos,
                layers = spent.layers,
            );
        }
        shared::publish(frame);
    }
}

#[cfg(not(feature = "profile"))]
mod imp {
    use super::{Kind, Label};

    #[inline(always)]
    pub(crate) fn begin(_device: &wgpu::Device, _queue: &wgpu::Queue) {}

    #[inline(always)]
    pub(crate) fn target(_texture: Option<&wgpu::Texture>) {}

    #[inline(always)]
    pub(crate) fn damaged(_area: u64) {}

    #[inline(always)]
    pub(crate) fn pass(_name: &'static str, _view: &wgpu::TextureView) -> Option<super::Writes> {
        None
    }

    #[inline(always)]
    pub(crate) fn layer_label(_label: Option<Label>) {}

    #[inline(always)]
    pub(crate) fn layer(_label: Option<Label>, _primitives: u32) {}

    #[inline(always)]
    pub(crate) fn segment(_pass: &mut wgpu::RenderPass<'_>, _label: Option<Label>, _kind: Kind) {}

    #[inline(always)]
    pub(crate) fn skips(_label: Option<Label>) -> bool {
        false
    }

    #[inline(always)]
    pub(crate) fn draw_call() {}

    #[inline(always)]
    pub(crate) fn uploaded(_bytes: u64) {}

    #[inline(always)]
    pub(crate) fn end(_encoder: &mut wgpu::CommandEncoder) {}
}

/// Creates a pipeline counted in [`Counters::pipelines`], with its time.
#[inline]
pub(crate) fn render_pipeline(
    device: &wgpu::Device,
    descriptor: &wgpu::RenderPipelineDescriptor<'_>,
) -> wgpu::RenderPipeline {
    pipeline(|| device.create_render_pipeline(descriptor))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noop_adapter() -> wgpu::Adapter {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::NOOP,
            backend_options: wgpu::BackendOptions {
                noop: wgpu::NoopBackendOptions::enabled(),
                ..wgpu::BackendOptions::default()
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        futures::executor::block_on(
            instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
        )
        .expect("the noop adapter")
    }

    const TIMES: wgpu::Features =
        wgpu::Features::TIMESTAMP_QUERY.union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES);

    #[test]
    fn only_vulkan_metal_and_dx12_time_passes() {
        let all = wgpu::Features::all();
        let on = if cfg!(feature = "profile") {
            TIMES
        } else {
            wgpu::Features::empty()
        };
        assert_eq!(features_for(wgpu::Backend::Vulkan, all), on);
        assert_eq!(features_for(wgpu::Backend::Metal, all), on);
        assert_eq!(features_for(wgpu::Backend::Dx12, all), on);
        assert_eq!(
            features_for(wgpu::Backend::Gl, all),
            wgpu::Features::empty()
        );
        // The noop adapter offers every feature, timestamps too, and must get none.
        let adapter = noop_adapter();
        assert!(adapter.features().contains(TIMES));
        assert_eq!(features(&adapter), wgpu::Features::empty());
    }

    /// Without the feature the profiler asks the device for nothing, gives passes no
    /// timestamps, and a span holds nothing.
    #[cfg(not(feature = "profile"))]
    #[test]
    fn the_off_path_adds_nothing() {
        const _: () = assert!(std::mem::size_of::<crate::core::profile::Span>() == 0);

        let adapter = noop_adapter();
        assert_eq!(features(&adapter), wgpu::Features::empty());

        let (device, _queue) =
            futures::executor::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("a noop device");
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        assert!(pass("test", &view).is_none());
        assert!(!skips(Some(Label::new("glass", "tab_bar"))));
    }
}
