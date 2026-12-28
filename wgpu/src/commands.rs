//! What a frame records, handed to the GPU in parts when it has very many render passes.
//!
//! One submission may hold only so many command buffers, and wgpu makes two or three of a pass.

/// The most command buffers counted into one submission.
///
/// Adreno's kernel driver writes at most 8 submissions at once into a ring of 8191 words, each of
/// 124 words and 4 for a command buffer. 8 submissions of 224 fit, and ours had at most 207 with
/// what wgpu and the driver add, so none waits for room in the ring, which has hung the GPU,
/// however many frames, windows and programs draw. Not covered is what others submit: another
/// program's large submission, or one a primitive makes on the queue itself, such as a page's
/// WebGPU canvas.
const MOST_BUFFERS: usize = 200;

/// wgpu's command buffers for a render pass, and for what is copied between two.
const PASS: usize = 2;
const COPIES: usize = 1;

/// What a custom primitive that records its own passes is taken for, eight with copies between:
/// they are not seen here.
const PRIMITIVE: usize = 8 * (PASS + COPIES);

/// The encoder of a frame, and the parts before it.
pub struct Commands {
    device: wgpu::Device,
    encoder: wgpu::CommandEncoder,
    /// The command buffers `encoder` makes.
    buffers: usize,
    /// Whether the copies since the last pass are counted.
    copied: bool,
    most: usize,
    full: Vec<wgpu::CommandBuffer>,
}

impl Commands {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            encoder: encoder(device),
            device: device.clone(),
            buffers: 0,
            copied: false,
            #[cfg(not(test))]
            most: MOST_BUFFERS,
            #[cfg(test)]
            most: parts::most(),
            full: Vec::new(),
        }
    }

    pub fn begin_render_pass(
        &mut self,
        descriptor: &wgpu::RenderPassDescriptor<'_>,
    ) -> wgpu::RenderPass<'_> {
        self.make_room(PASS);
        self.encoder.begin_render_pass(descriptor)
    }

    /// The encoder for a custom primitive that records passes of its own.
    pub fn for_primitive(&mut self) -> &mut wgpu::CommandEncoder {
        self.make_room(PRIMITIVE);
        &mut self.encoder
    }

    /// Starts a new part when this one has no room for `buffers` more.
    fn make_room(&mut self, buffers: usize) {
        self.copied = false;

        if self.buffers > 0 && self.buffers + buffers > self.most {
            let full = std::mem::replace(&mut self.encoder, encoder(&self.device));
            self.full.push(full.finish());
            #[cfg(test)]
            parts::ended(self.buffers);
            self.buffers = 0;
        }

        self.buffers += buffers;
    }

    pub fn finish(self) -> Recorded {
        #[cfg(test)]
        parts::ended(self.buffers);

        Recorded {
            full: self.full,
            last: self.encoder.finish(),
        }
    }
}

impl std::ops::Deref for Commands {
    type Target = wgpu::CommandEncoder;

    fn deref(&self) -> &Self::Target {
        &self.encoder
    }
}

/// For copies: all between two passes make one command buffer. A pass begun on the encoder itself
/// is missed.
impl std::ops::DerefMut for Commands {
    fn deref_mut(&mut self) -> &mut Self::Target {
        if !std::mem::replace(&mut self.copied, true) {
            self.buffers += COPIES;
        }

        &mut self.encoder
    }
}

fn encoder(device: &wgpu::Device) -> wgpu::CommandEncoder {
    device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("iced_wgpu encoder"),
    })
}

/// A recorded frame.
#[must_use]
pub struct Recorded {
    full: Vec<wgpu::CommandBuffer>,
    last: wgpu::CommandBuffer,
}

impl Recorded {
    /// Submits the parts one after the other. None goes out while the frame is still recorded, so
    /// what that writes to the queue is there for the first part too, as in a single submission.
    pub fn submit(self, queue: &wgpu::Queue) -> Option<wgpu::SubmissionIndex> {
        for part in self.full {
            let _ = queue.submit([part]);
        }

        queue.submit([self.last])
    }
}

/// Lets a test have smaller parts, and see them. `MOST_BUFFERS=2` runs any test with a part for
/// each pass. None can have larger ones, which may hang the GPU.
#[cfg(test)]
pub mod parts {
    use std::cell::{Cell, RefCell};

    thread_local! {
        static MOST: Cell<Option<usize>> = const { Cell::new(None) };
        static ENDED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    }

    pub fn most() -> usize {
        MOST.get()
            .or_else(|| std::env::var("MOST_BUFFERS").ok()?.parse().ok())
            .unwrap_or(super::MOST_BUFFERS)
            .min(super::MOST_BUFFERS)
    }

    pub fn set_most(most: Option<usize>) {
        MOST.set(most);
    }

    pub fn ended(buffers: usize) {
        ENDED.with_borrow_mut(|ended| ended.push(buffers));
    }

    /// The command buffers of each part recorded since the last call.
    pub fn take() -> Vec<usize> {
        ENDED.take()
    }
}
