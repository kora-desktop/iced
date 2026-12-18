//! The frame profiler's counters and reports, shared by the renderers.
//!
//! With the `profile` feature, and while [`active`] is on, a renderer counts what each frame
//! draws in [`Counters`], times it per pass and per [`Label`], and sends one [`Frame`] per frame
//! to `publish`. Counters do not depend on the hardware, so tests can assert them. Without
//! the feature every function here is empty.
//!
//! Widgets label what they draw with [`draw`] and time their layout with [`span`]; apps reach
//! this module as `iced::advanced::graphics::profile`.
//!
//! Reports go to [`take_frames`] on the thread that drew them, and as one JSON object per line
//! to the file named by `set_output` or the `ICED_PROFILE_OUT` setting (`log` writes them to the
//! log, as `iced_profile` lines: on Android, to logcat).
pub use crate::core::profile::{
    Cpu, Label, Phase, active, draw, set_active, set_trace, span, take_cpu,
};

/// What a frame drew, counted the same way on every machine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    /// Layers drawn.
    pub layers: u32,
    /// Render passes begun.
    pub passes: u32,
    /// Render passes that drew somewhere other than the frame.
    pub offscreen_passes: u32,
    /// Pixels of the targets of those passes, added up.
    pub offscreen_area: u64,
    /// Blur passes, each direction and level counted.
    pub blur_passes: u32,
    /// Pixels of the regions blurred, added up.
    pub blurred_area: u64,
    /// Draw calls.
    pub draw_calls: u32,
    /// Solid quads, shadows and borders included.
    pub quads: u32,
    /// Gradient quads.
    pub gradients: u32,
    /// Meshes.
    pub meshes: u32,
    /// Images and vector images.
    pub images: u32,
    /// Text items.
    pub text: u32,
    /// Custom shader primitives.
    pub shaders: u32,
    /// Bytes written to GPU buffers and textures.
    pub uploaded_bytes: u64,
    /// Pipelines created, on any thread.
    pub pipelines: u32,
    /// Time spent creating them, in nanoseconds.
    pub pipeline_nanos: u64,
    /// Pixels drawn again: the damaged region, or the whole frame.
    pub damaged_area: u64,
    /// Gradients drawn from the gradient cache.
    pub gradient_cache_hits: u32,
    /// Gradients worked out anew.
    pub gradient_cache_misses: u32,
}

/// The GPU time of one render pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pass {
    /// The pass's name in the renderer.
    pub name: &'static str,
    /// The label of the layer the pass was begun for, if any.
    pub label: Option<Label>,
    /// Its GPU time, in nanoseconds.
    pub nanos: u64,
}

/// What one label cost in a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spent {
    /// The label; `None` for what no label covers.
    pub label: Option<Label>,
    /// GPU time of its layers and of the passes begun for them, in nanoseconds.
    pub gpu_nanos: u64,
    /// CPU time laying it out, in nanoseconds.
    pub layout_nanos: u64,
    /// CPU time drawing it, in nanoseconds.
    pub draw_nanos: u64,
    /// Layers it started.
    pub layers: u32,
    /// Primitives in those layers.
    pub primitives: u32,
}

/// One profiled frame.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frame {
    /// The frame's number since profiling started.
    pub number: u64,
    /// What it drew.
    pub counters: Counters,
    /// The GPU time of all its passes, when the GPU can time them.
    pub gpu_nanos: Option<u64>,
    /// Whether GPU time was split inside passes, per labelled layer.
    pub inside_passes: bool,
    /// Its passes.
    pub passes: Vec<Pass>,
    /// What each label cost, most GPU time first.
    pub labels: Vec<Spent>,
    /// The label left out of this frame to measure what it costs, if any.
    pub skipped: Option<Label>,
}

impl Frame {
    /// Adds `nanos` of GPU time to `label`.
    pub fn add_gpu(&mut self, label: Option<Label>, nanos: u64) {
        self.spent(label).gpu_nanos += nanos;
    }

    /// The entry of `label`, added when missing.
    pub fn spent(&mut self, label: Option<Label>) -> &mut Spent {
        let index = match self.labels.iter().position(|spent| spent.label == label) {
            Some(index) => index,
            None => {
                self.labels.push(Spent {
                    label,
                    gpu_nanos: 0,
                    layout_nanos: 0,
                    draw_nanos: 0,
                    layers: 0,
                    primitives: 0,
                });
                self.labels.len() - 1
            }
        };
        &mut self.labels[index]
    }

    /// Adds the CPU time recorded on this thread.
    pub fn add_cpu(&mut self, spent: &[Cpu]) {
        for cpu in spent {
            let entry = self.spent(Some(cpu.label));
            match cpu.phase {
                Phase::Layout => entry.layout_nanos += cpu.nanos,
                Phase::Draw => entry.draw_nanos += cpu.nanos,
            }
        }
    }

    /// Clears the frame for reuse, keeping its allocations.
    pub fn clear(&mut self) {
        self.number = 0;
        self.counters = Counters::default();
        self.gpu_nanos = None;
        self.inside_passes = false;
        self.passes.clear();
        self.labels.clear();
        self.skipped = None;
    }

    /// Writes the frame as one line of JSON.
    pub fn write_json(&self, out: &mut String) {
        use std::fmt::Write;

        let c = &self.counters;
        let _ = write!(
            out,
            "{{\"frame\":{},\"gpu_ns\":{},\"inside_passes\":{},\"skipped\":",
            self.number,
            self.gpu_nanos
                .map_or_else(|| "null".to_owned(), |nanos| nanos.to_string()),
            self.inside_passes,
        );
        match self.skipped {
            Some(label) => {
                let _ = write!(out, "\"{}\"", Escaped(label));
            }
            None => out.push_str("null"),
        }
        let _ = write!(
            out,
            ",\"counters\":{{\"layers\":{},\"passes\":{},\"offscreen_passes\":{},\
             \"offscreen_area\":{},\"blur_passes\":{},\"blurred_area\":{},\"draw_calls\":{},\
             \"quads\":{},\"gradients\":{},\"meshes\":{},\"images\":{},\"text\":{},\
             \"shaders\":{},\"uploaded_bytes\":{},\"pipelines\":{},\"pipeline_ns\":{},\
             \"damaged_area\":{},\"gradient_cache_hits\":{},\"gradient_cache_misses\":{}}}",
            c.layers,
            c.passes,
            c.offscreen_passes,
            c.offscreen_area,
            c.blur_passes,
            c.blurred_area,
            c.draw_calls,
            c.quads,
            c.gradients,
            c.meshes,
            c.images,
            c.text,
            c.shaders,
            c.uploaded_bytes,
            c.pipelines,
            c.pipeline_nanos,
            c.damaged_area,
            c.gradient_cache_hits,
            c.gradient_cache_misses,
        );
        out.push_str(",\"passes\":[");
        for (i, pass) in self.passes.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let _ = write!(out, "{{\"name\":\"{}\",\"label\":", pass.name);
            write_label(out, pass.label);
            let _ = write!(out, ",\"gpu_ns\":{}}}", pass.nanos);
        }
        out.push_str("],\"labels\":[");
        for (i, spent) in self.labels.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str("{\"label\":");
            write_label(out, spent.label);
            let _ = write!(
                out,
                ",\"gpu_ns\":{},\"layout_ns\":{},\"draw_ns\":{},\"layers\":{},\"primitives\":{}}}",
                spent.gpu_nanos,
                spent.layout_nanos,
                spent.draw_nanos,
                spent.layers,
                spent.primitives,
            );
        }
        out.push_str("]}");
    }
}

fn write_label(out: &mut String, label: Option<Label>) {
    use std::fmt::Write;

    match label {
        Some(label) => {
            let _ = write!(out, "\"{}\"", Escaped(label));
        }
        None => out.push_str("null"),
    }
}

struct Escaped(Label);

impl std::fmt::Display for Escaped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use std::fmt::Write;

        for c in self.0.to_string().chars() {
            match c {
                '"' | '\\' => {
                    f.write_char('\\')?;
                    f.write_char(c)?;
                }
                c if c.is_control() => f.write_char(' ')?,
                c => f.write_char(c)?,
            }
        }
        Ok(())
    }
}

pub use imp::*;

#[cfg(feature = "profile")]
mod imp {
    use super::{Counters, Frame, Label};

    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::io::Write;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
    use std::time::Instant;

    /// How many frames [`take_frames`] keeps.
    const KEPT: usize = 1200;

    /// What a rendering thread records: its frames and their counters.
    #[derive(Default)]
    struct State {
        counters: Counters,
        frames: VecDeque<Frame>,
        spare: Vec<Frame>,
        number: u64,
        ablate: Option<Ablate>,
    }

    /// Leaves one label out of a stretch of frames at a time, with a stretch of whole frames
    /// between, so the GPU time a label costs shows on GPUs that cannot time inside a pass.
    struct Ablate {
        period: u64,
        seen: Vec<Label>,
    }

    struct Output {
        named: bool,
        log: bool,
        file: Option<std::io::BufWriter<std::fs::File>>,
        line: String,
    }

    thread_local! {
        static STATE: RefCell<State> = RefCell::new(State::default());
    }

    // Pipelines are also built on helper threads, so they are counted for the whole process.
    static PIPELINES: AtomicU32 = AtomicU32::new(0);
    static PIPELINE_NANOS: AtomicU64 = AtomicU64::new(0);

    static OUTPUT: Mutex<Output> = Mutex::new(Output {
        named: false,
        log: false,
        file: None,
        line: String::new(),
    });

    fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
        STATE.with(|state| f(&mut state.borrow_mut()))
    }

    /// Adds to this thread's counters for the frame, while profiling.
    #[inline]
    pub fn count(f: impl FnOnce(&mut Counters)) {
        if super::active() {
            with(|state| f(&mut state.counters));
        }
    }

    /// Creates a pipeline with `f`, counting it and its time.
    #[inline]
    pub fn pipeline<T>(f: impl FnOnce() -> T) -> T {
        if !super::active() {
            return f();
        }
        let start = Instant::now();
        let pipeline = f();
        let _ = PIPELINES.fetch_add(1, Ordering::Relaxed);
        let _ = PIPELINE_NANOS.fetch_add(start.elapsed().as_nanos() as u64, Ordering::Relaxed);
        pipeline
    }

    /// Starts a frame: a cleared [`Frame`] with its number and the label to leave out of it.
    pub fn begin_frame() -> Frame {
        with(|state| {
            let mut frame = state.spare.pop().unwrap_or_default();
            frame.clear();
            frame.number = state.number;
            state.number += 1;
            if state.ablate.is_none()
                && let Some(period) = crate::core::profile::setting("ICED_PROFILE_ABLATE")
                    .and_then(|value| value.parse::<u64>().ok())
                    .filter(|period| *period > 0)
            {
                state.ablate = Some(Ablate {
                    period,
                    seen: Vec::new(),
                });
            }
            frame.skipped = state.ablate.as_ref().and_then(|ablate| {
                let step = frame.number / ablate.period;
                (step % 2 == 1 && !ablate.seen.is_empty())
                    .then(|| ablate.seen[(step / 2) as usize % ablate.seen.len()])
            });
            frame
        })
    }

    /// Leaves one label at a time out of `period` frames, with `period` whole frames between.
    pub fn set_ablate(period: Option<u64>) {
        with(|state| {
            state.ablate = period.filter(|period| *period > 0).map(|period| Ablate {
                period,
                seen: Vec::new(),
            });
        });
    }

    /// Takes the counters counted on this thread since the last call, with the pipelines
    /// created on any thread.
    pub fn take_counters() -> Counters {
        let mut counters = with(|state| std::mem::take(&mut state.counters));
        counters.pipelines = PIPELINES.swap(0, Ordering::Relaxed);
        counters.pipeline_nanos = PIPELINE_NANOS.swap(0, Ordering::Relaxed);
        counters
    }

    /// Sends a finished frame to the reports.
    pub fn publish(frame: Frame) {
        {
            let mut output = OUTPUT
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let output = &mut *output;
            if !output.named {
                output.named = true;
                match crate::core::profile::setting("ICED_PROFILE_OUT").as_deref() {
                    Some("log") => output.log = true,
                    Some(path) => output.file = open(std::path::Path::new(path)),
                    None => {}
                }
            }
            if output.log {
                output.line.clear();
                frame.write_json(&mut output.line);
                log::info!(target: "iced_profile", "{}", output.line);
            }
            if let Some(file) = &mut output.file {
                output.line.clear();
                frame.write_json(&mut output.line);
                output.line.push('\n');
                if file.write_all(output.line.as_bytes()).is_err() {
                    output.file = None;
                }
            }
        }

        with(|state| {
            if let Some(ablate) = &mut state.ablate {
                for spent in &frame.labels {
                    if let Some(label) = spent.label
                        && spent.layers > 0
                        && !ablate.seen.contains(&label)
                    {
                        ablate.seen.push(label);
                        ablate.seen.sort();
                    }
                }
            }
            if state.frames.len() == KEPT
                && let Some(old) = state.frames.pop_front()
            {
                state.spare.push(old);
            }
            state.frames.push_back(frame);
        });
    }

    /// Writes every frame from now on to `path`, one JSON object per line.
    pub fn set_output(path: &std::path::Path) {
        let mut output = OUTPUT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        output.named = true;
        output.file = open(path);
    }

    /// Writes out what [`set_output`] holds back.
    pub fn flush() {
        let mut output = OUTPUT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(file) = &mut output.file {
            let _ = file.flush();
        }
    }

    fn open(path: &std::path::Path) -> Option<std::io::BufWriter<std::fs::File>> {
        match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            Ok(file) => Some(std::io::BufWriter::new(file)),
            Err(error) => {
                log::warn!("profile: cannot write {}: {error}", path.display());
                None
            }
        }
    }

    /// Takes the frames this thread reported since the last call, oldest first; the last
    /// 1200 are kept.
    pub fn take_frames() -> Vec<Frame> {
        with(|state| state.frames.drain(..).collect())
    }
}

#[cfg(not(feature = "profile"))]
mod imp {
    use super::{Counters, Frame};

    /// Does nothing without the `profile` feature.
    #[inline(always)]
    pub fn count(_f: impl FnOnce(&mut Counters)) {}

    /// Creates a pipeline with `f`.
    #[inline(always)]
    pub fn pipeline<T>(f: impl FnOnce() -> T) -> T {
        f()
    }

    /// Takes nothing without the `profile` feature.
    pub fn take_frames() -> Vec<Frame> {
        Vec::new()
    }
}

#[cfg(all(test, feature = "profile"))]
mod tests {
    use super::*;

    #[test]
    fn a_frame_writes_one_line_of_json() {
        let mut frame = Frame::default();
        frame.counters.blur_passes = 2;
        frame.gpu_nanos = Some(1500);
        frame.passes.push(Pass {
            name: "iced_wgpu render pass",
            label: None,
            nanos: 1500,
        });
        frame.add_gpu(Some(Label::new("glass", "tab_bar")), 700);
        frame.add_cpu(&[Cpu {
            label: Label::new("glass", "tab_bar"),
            phase: Phase::Draw,
            nanos: 40,
            count: 1,
        }]);

        let mut json = String::new();
        frame.write_json(&mut json);
        assert!(!json.contains('\n'));
        assert!(json.contains("\"blur_passes\":2"));
        assert!(json.contains(
            "{\"label\":\"glass:tab_bar\",\"gpu_ns\":700,\"layout_ns\":0,\"draw_ns\":40"
        ));
        assert!(json.starts_with("{\"frame\":0,\"gpu_ns\":1500,"));
    }
}
