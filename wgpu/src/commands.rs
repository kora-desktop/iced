//! What a frame records, handed to the GPU in parts when it has very many render passes.
//!
//! wgpu makes two command buffers of each pass, and a third where something is copied between
//! two. A kernel driver may have room for only so many in one submission: Adreno's takes about
//! 2030, and hangs the GPU with more.

/// The most render passes in one submission.
const MOST_PASSES: usize = 400;

/// How many passes a custom primitive that records its own is taken for: they are not seen here.
const PRIMITIVE_PASSES: usize = 8;

/// The encoder of a frame, and the parts before it.
pub struct Commands {
    device: wgpu::Device,
    encoder: wgpu::CommandEncoder,
    /// The passes in `encoder`.
    passes: usize,
    most: usize,
    full: Vec<wgpu::CommandBuffer>,
}

impl Commands {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            encoder: encoder(device),
            device: device.clone(),
            passes: 0,
            #[cfg(not(test))]
            most: MOST_PASSES,
            #[cfg(test)]
            most: parts::most(),
            full: Vec::new(),
        }
    }

    pub fn begin_render_pass(
        &mut self,
        descriptor: &wgpu::RenderPassDescriptor<'_>,
    ) -> wgpu::RenderPass<'_> {
        self.make_room(1);
        self.encoder.begin_render_pass(descriptor)
    }

    /// The encoder for a custom primitive that records passes of its own.
    pub fn for_primitive(&mut self) -> &mut wgpu::CommandEncoder {
        self.make_room(PRIMITIVE_PASSES);
        &mut self.encoder
    }

    /// Starts a new part when this one has no room for `passes` more.
    fn make_room(&mut self, passes: usize) {
        if self.passes > 0 && self.passes + passes > self.most {
            let full = std::mem::replace(&mut self.encoder, encoder(&self.device));
            self.full.push(full.finish());
            #[cfg(test)]
            parts::ended(self.passes);
            self.passes = 0;
        }

        self.passes += passes;
    }

    pub fn finish(self) -> Recorded {
        #[cfg(test)]
        parts::ended(self.passes);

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

/// For copies, which need no counting. A pass begun on the encoder itself is missed.
impl std::ops::DerefMut for Commands {
    fn deref_mut(&mut self) -> &mut Self::Target {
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

/// Lets a test have smaller parts, and see them. `MOST_PASSES=1` runs any test with parts of one
/// pass.
#[cfg(test)]
pub mod parts {
    use std::cell::{Cell, RefCell};

    thread_local! {
        static MOST: Cell<Option<usize>> = const { Cell::new(None) };
        static ENDED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    }

    pub fn most() -> usize {
        MOST.get()
            .or_else(|| std::env::var("MOST_PASSES").ok()?.parse().ok())
            .unwrap_or(super::MOST_PASSES)
    }

    pub fn set_most(most: Option<usize>) {
        MOST.set(most);
    }

    pub fn ended(passes: usize) {
        ENDED.with_borrow_mut(|ended| ended.push(passes));
    }

    /// The passes of each part recorded since the last call.
    pub fn take() -> Vec<usize> {
        ENDED.take()
    }
}
