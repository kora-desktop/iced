use crate::core::{self, Size};
use crate::graphics::Shell;
use crate::image::atlas::{self, Atlas};

#[cfg(all(feature = "image", not(target_arch = "wasm32")))]
use worker::Worker;

#[cfg(feature = "image")]
use std::collections::HashMap;

use std::sync::Arc;

pub struct Cache {
    atlas: Atlas,
    #[cfg(feature = "image")]
    raster: Raster,
    #[cfg(feature = "svg")]
    vector: crate::image::vector::Cache,
    #[cfg(all(feature = "image", not(target_arch = "wasm32")))]
    worker: Worker,
    /// When the worker asks for a [`tick`](Self::tick), if it does.
    #[cfg(all(feature = "image", not(target_arch = "wasm32")))]
    wake: Option<crate::core::time::Instant>,
}

impl Cache {
    pub fn new(
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        backend: wgpu::Backend,
        layout: wgpu::BindGroupLayout,
        _shell: &Shell,
    ) -> Self {
        #[cfg(all(feature = "image", not(target_arch = "wasm32")))]
        let worker = Worker::new(device, _queue, backend, layout.clone(), _shell);

        Self {
            atlas: Atlas::new(device, backend, layout),
            #[cfg(feature = "image")]
            raster: Raster {
                cache: crate::image::raster::Cache::default(),
                pending: HashMap::new(),
                belt: wgpu::util::StagingBelt::new(device.clone(), 2 * 1024 * 1024),
            },
            #[cfg(feature = "svg")]
            vector: crate::image::vector::Cache::default(),
            #[cfg(all(feature = "image", not(target_arch = "wasm32")))]
            worker,
            #[cfg(all(feature = "image", not(target_arch = "wasm32")))]
            wake: None,
        }
    }

    #[cfg(feature = "image")]
    pub fn allocate_image(
        &mut self,
        handle: &core::image::Handle,
        callback: impl FnOnce(Result<core::image::Allocation, core::image::Error>) + Send + 'static,
    ) {
        use crate::image::raster::Memory;

        let callback = Box::new(callback);

        if let Some(callbacks) = self.raster.pending.get_mut(&handle.id()) {
            callbacks.push(callback);
            return;
        }

        if let Some(Memory::Device {
            allocation, size, ..
        }) = self.raster.cache.get_mut(handle)
        {
            if let Some(allocation) = allocation
                .as_ref()
                .and_then(core::image::Allocation::upgrade)
            {
                callback(Ok(allocation));
                return;
            }

            #[allow(unsafe_code)]
            let new = unsafe { core::image::allocate(handle, *size) };
            *allocation = Some(new.downgrade());
            callback(Ok(new));

            return;
        }

        let _ = self.raster.pending.insert(handle.id(), vec![callback]);

        #[cfg(not(target_arch = "wasm32"))]
        self.worker.load(handle, true);
    }

    #[cfg(feature = "image")]
    pub fn load_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        handle: &core::image::Handle,
    ) -> Result<core::image::Allocation, core::image::Error> {
        use crate::image::raster::Memory;

        if !self.raster.cache.contains(handle) {
            let _ = self.raster.cache.insert(handle, Memory::load(handle));
        }

        match self.raster.cache.get_mut(handle).unwrap() {
            Memory::Host(image) => {
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("raster image upload"),
                });

                let entry = self.atlas.upload(
                    device,
                    &mut encoder,
                    &mut self.raster.belt,
                    image.width(),
                    image.height(),
                    image,
                );

                self.raster.belt.finish();
                let submission = queue.submit([encoder.finish()]);
                self.raster.belt.recall();

                let Some(entry) = entry else {
                    return Err(core::image::Error::OutOfMemory);
                };

                let _ = device.poll(wgpu::PollType::Wait {
                    submission_index: submission,
                    timeout: None,
                });

                let size = Size::new(image.width(), image.height());

                #[allow(unsafe_code)]
                let allocation = unsafe { core::image::allocate(handle, size) };

                let _ = self.raster.cache.insert(
                    handle,
                    Memory::Device {
                        entry,
                        bind_group: None,
                        allocation: Some(allocation.downgrade()),
                        size,
                        levels: 0,
                    },
                );

                Ok(allocation)
            }
            Memory::Device {
                allocation, size, ..
            } => {
                if let Some(allocation) = allocation
                    .as_ref()
                    .and_then(core::image::Allocation::upgrade)
                {
                    return Ok(allocation);
                }

                #[allow(unsafe_code)]
                let new = unsafe { core::image::allocate(handle, *size) };

                *allocation = Some(new.downgrade());

                Ok(new)
            }
            Memory::Error(error) => Err(error.clone()),
        }
    }

    #[cfg(feature = "image")]
    pub fn measure_image(&mut self, handle: &core::image::Handle) -> Option<Size<u32>> {
        self.receive();

        // One that went is only loaded again once it is drawn.
        if let Some(size) = self.raster.cache.measure(handle.id()) {
            return Some(size);
        }

        let image = load_image(
            &mut self.raster.cache,
            &mut self.raster.pending,
            #[cfg(not(target_arch = "wasm32"))]
            &self.worker,
            handle,
            None,
        )?;

        Some(image.dimensions())
    }

    #[cfg(feature = "svg")]
    pub fn measure_svg(&mut self, handle: &core::svg::Handle) -> Size<u32> {
        // TODO: Concurrency
        self.vector.load(handle).viewport_dimensions()
    }

    #[cfg(feature = "image")]
    pub fn upload_raster(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        handle: &core::image::Handle,
        drawn: Size<f32>,
    ) -> Option<(&atlas::Entry, &Arc<wgpu::BindGroup>)> {
        use crate::graphics::image::{LARGE, reduction};
        use crate::image::raster::Memory;

        self.receive();

        let memory = load_image(
            &mut self.raster.cache,
            &mut self.raster.pending,
            #[cfg(not(target_arch = "wasm32"))]
            &self.worker,
            handle,
            None,
        )?;

        let uploading = self.raster.pending.contains_key(&handle.id());

        let (source, size, levels) = match memory {
            Memory::Host(image) if !uploading => {
                let size = Size::new(image.width(), image.height());

                (image.clone(), size, reduction(size, drawn))
            }
            // Halved further than this draw needs: halve the image's own
            // pixels less, and draw this copy until they land. Never the
            // other way, so an image drawn at two sizes is not halved again
            // every frame.
            Memory::Device { size, levels, .. }
                if !uploading && reduction(*size, drawn) < *levels =>
            {
                let size = *size;

                match crate::graphics::image::load(handle) {
                    Ok(image) => (image, size, reduction(size, drawn)),
                    Err(_) => return drawable(memory, &self.atlas),
                }
            }
            Memory::Host(_) | Memory::Device { .. } | Memory::Error(_) => {
                return drawable(memory, &self.atlas);
            }
        };

        let image = halve(source, levels);

        // TODO: Concurrent Wasm support
        if image.len() < LARGE || cfg!(target_arch = "wasm32") {
            let entry =
                self.atlas
                    .upload(device, encoder, belt, image.width(), image.height(), &image)?;

            let allocation = match memory {
                Memory::Device { allocation, .. } => allocation.take(),
                Memory::Host(_) | Memory::Error(_) => None,
            };

            let replaced = std::mem::replace(
                memory,
                Memory::Device {
                    entry,
                    bind_group: None,
                    allocation,
                    size,
                    levels,
                },
            );

            free(
                replaced,
                &mut self.atlas,
                #[cfg(not(target_arch = "wasm32"))]
                &self.worker,
            );

            return drawable(memory, &self.atlas);
        }

        let _ = self.raster.pending.insert(handle.id(), Vec::new());

        #[cfg(not(target_arch = "wasm32"))]
        self.worker.upload(handle, image, size, levels);

        drawable(memory, &self.atlas)
    }

    #[cfg(feature = "svg")]
    pub fn upload_vector(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        handle: &core::svg::Handle,
        color: Option<core::Color>,
        size: Size<u32>,
    ) -> Option<(&atlas::Entry, &Arc<wgpu::BindGroup>)> {
        // TODO: Concurrency
        self.vector
            .upload(device, encoder, belt, handle, color, size, &mut self.atlas)
            .map(|entry| (entry, self.atlas.bind_group()))
    }

    /// Makes the worker only decode until [`open_uploads`](Self::open_uploads),
    /// so its uploads don't hold the GL context while a window's first frame is drawn.
    pub fn hold_uploads(&self) {
        #[cfg(all(feature = "image", not(target_arch = "wasm32")))]
        self.worker.uploads.set(false);
    }

    pub fn open_uploads(&self) {
        #[cfg(all(feature = "image", not(target_arch = "wasm32")))]
        self.worker.uploads.set(true);
    }

    /// Ends a frame, and frees what was not drawn for long enough.
    pub fn trim(&mut self) {
        #[cfg(feature = "image")]
        self.raster.cache.end_frame();

        self.free_idle(false);
    }

    /// Frees every idle large image too, after the device ran out of memory.
    pub fn release(&mut self) {
        self.free_idle(true);
    }

    fn free_idle(&mut self, _all: bool) {
        #[cfg(feature = "image")]
        {
            self.receive();
            self.raster.cache.trim(&mut self.atlas, |_bind_group| {
                #[cfg(not(target_arch = "wasm32"))]
                self.worker.drop(_bind_group);
            });
            self.trim_large(_all);
        }

        #[cfg(feature = "svg")]
        self.vector.trim(&mut self.atlas); // TODO: Concurrency
    }

    /// Takes in what landed, and frees the large images that were idle for long enough, though
    /// no frame is drawn.
    #[cfg(feature = "image")]
    pub fn tick(&mut self) {
        self.receive();
        self.trim_large(false);
    }

    /// Keeps the image for another frame, as drawing it does.
    #[cfg(feature = "image")]
    pub fn keep_image(&mut self, id: core::image::Id) {
        self.raster.cache.keep(id);
    }

    #[cfg(feature = "image")]
    fn trim_large(&mut self, all: bool) {
        let now = crate::core::time::Instant::now();
        let _next = self.raster.cache.trim_large(now, all, |_bind_group| {
            #[cfg(not(target_arch = "wasm32"))]
            self.worker.drop(_bind_group);
        });

        #[cfg(not(target_arch = "wasm32"))]
        {
            let is_set = |at| self.wake.is_some_and(|wake| wake > now && wake <= at);
            // Images that went idle one after another go together.
            let next = _next.map(|at| at + crate::image::large::TOGETHER);

            if let Some(at) = next.filter(|at| !is_set(*at)) {
                self.worker.wake(at);
                self.wake = Some(at);
            }
        }
    }

    #[cfg(all(test, feature = "image"))]
    pub fn raster(&self) -> &crate::image::raster::Cache {
        &self.raster.cache
    }

    /// What `image` is drawn with now, to tell whether it still is later; `None` while its
    /// pixels, or finer ones, are still to come.
    pub fn drawn(&self, image: &crate::graphics::Image) -> Option<usize> {
        match image {
            #[cfg(feature = "image")]
            crate::graphics::Image::Raster { image, .. } => {
                use crate::image::raster::Memory;

                let id = image.handle.id();
                if self.is_pending(id) {
                    return None;
                }
                match self.raster.cache.peek(id)? {
                    Memory::Device { levels, .. } => Some(*levels as usize),
                    Memory::Error(_) => Some(usize::MAX),
                    Memory::Host(_) => None,
                }
            }
            // Rasterized as it is drawn, at the size it is drawn.
            #[cfg(feature = "svg")]
            crate::graphics::Image::Vector { .. } => Some(0),
            #[allow(unreachable_patterns)]
            _ => None,
        }
    }

    /// Keeps what `images` are drawn with, as drawing them does: they are still on the screen.
    pub fn keep(&mut self, images: &[crate::graphics::Image], scale: f32) {
        #[cfg(not(feature = "svg"))]
        let _ = scale;

        for image in images {
            match image {
                #[cfg(feature = "image")]
                crate::graphics::Image::Raster { image, .. } => {
                    self.raster.cache.keep(image.handle.id());
                }
                #[cfg(feature = "svg")]
                crate::graphics::Image::Vector { svg, bounds, .. } => {
                    let size = super::rasterize_size(svg, (*bounds * scale).round(), scale);
                    self.vector.keep(&svg.handle, svg.color, size);
                }
                #[allow(unreachable_patterns)]
                _ => {}
            }
        }
    }

    /// Whether the pixels of an image, or finer ones, are on their way to the device.
    #[cfg(feature = "image")]
    pub fn is_pending(&self, id: core::image::Id) -> bool {
        self.raster.pending.contains_key(&id)
    }

    #[cfg(feature = "image")]
    pub fn receive(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        while let Ok(work) = self.worker.try_recv() {
            use crate::image::raster::Memory;

            match work {
                worker::Work::Upload {
                    handle,
                    entry,
                    bind_group,
                    size,
                    levels,
                    large,
                } => {
                    let callbacks = self.raster.pending.remove(&handle.id());
                    let callbacks = callbacks.unwrap_or_default();

                    // A finer copy of an image already on the device takes
                    // over the allocation the program holds.
                    let held = match self.raster.cache.peek(handle.id()) {
                        Some(Memory::Device {
                            allocation: Some(allocation),
                            ..
                        }) => core::image::Allocation::upgrade(allocation),
                        _ => None,
                    };
                    let allocation = held.or_else(|| {
                        #[allow(unsafe_code)]
                        (!callbacks.is_empty())
                            .then(|| unsafe { core::image::allocate(&handle, size) })
                    });

                    if let Some(allocation) = &allocation {
                        for callback in callbacks {
                            callback(Ok(allocation.clone()));
                        }
                    }

                    let replaced = self.raster.cache.insert(
                        &handle,
                        Memory::Device {
                            entry,
                            bind_group: Some(bind_group),
                            allocation: allocation.as_ref().map(core::image::Allocation::downgrade),
                            size,
                            levels,
                        },
                    );

                    if let Some(bytes) = large {
                        self.raster.cache.landed(handle.id(), bytes);
                    }

                    if let Some(replaced) = replaced {
                        free(replaced, &mut self.atlas, &self.worker);
                    }
                }
                worker::Work::Error { handle, error } => {
                    let callbacks = self.raster.pending.remove(&handle.id());

                    if let Some(callbacks) = callbacks {
                        for callback in callbacks {
                            callback(Err(error.clone()));
                        }
                    }

                    let _ = self.raster.cache.insert(&handle, Memory::Error(error));
                }
            }
        }
    }
}

#[cfg(all(feature = "image", not(target_arch = "wasm32")))]
impl Drop for Cache {
    fn drop(&mut self) {
        self.worker.quit();
    }
}

#[cfg(feature = "image")]
struct Raster {
    cache: crate::image::raster::Cache,
    pending: HashMap<core::image::Id, Vec<Callback>>,
    belt: wgpu::util::StagingBelt,
}

#[cfg(feature = "image")]
type Callback = Box<dyn FnOnce(Result<core::image::Allocation, core::image::Error>) + Send>;

#[cfg(feature = "image")]
fn load_image<'a>(
    cache: &'a mut crate::image::raster::Cache,
    pending: &mut HashMap<core::image::Id, Vec<Callback>>,
    #[cfg(not(target_arch = "wasm32"))] worker: &Worker,
    handle: &core::image::Handle,
    callback: Option<Callback>,
) -> Option<&'a mut crate::image::raster::Memory> {
    use crate::image::raster::Memory;

    if !cache.contains(handle) {
        if cfg!(target_arch = "wasm32") {
            // TODO: Concurrent support for Wasm
            let _ = cache.insert(handle, Memory::load(handle));
        } else if let core::image::Handle::Rgba { .. } = handle {
            // Load RGBA handles synchronously, since it's very cheap
            let _ = cache.insert(handle, Memory::load(handle));
        } else if !pending.contains_key(&handle.id()) {
            let _ = pending.insert(handle.id(), Vec::from_iter(callback));

            #[cfg(not(target_arch = "wasm32"))]
            worker.load(handle, false);
        }
    }

    cache.get_mut(handle)
}

/// The atlas entry and bind group that draw `memory`, once it is on the device.
#[cfg(feature = "image")]
fn drawable<'a>(
    memory: &'a crate::image::raster::Memory,
    atlas: &'a Atlas,
) -> Option<(&'a atlas::Entry, &'a Arc<wgpu::BindGroup>)> {
    use crate::image::raster::Memory;

    match memory {
        Memory::Device {
            entry, bind_group, ..
        } => Some((entry, bind_group.as_ref().unwrap_or(atlas.bind_group()))),
        Memory::Host(_) | Memory::Error(_) => None,
    }
}

/// `image` halved `levels` times.
#[cfg(feature = "image")]
fn halve(image: crate::image::raster::Image, levels: u32) -> crate::image::raster::Image {
    if levels == 0 {
        return image;
    }

    crate::graphics::image::reduce(&image, levels)
}

/// Frees the device copy `memory` holds, if any.
#[cfg(feature = "image")]
fn free(
    memory: crate::image::raster::Memory,
    atlas: &mut Atlas,
    #[cfg(not(target_arch = "wasm32"))] worker: &Worker,
) {
    use crate::image::raster::Memory;

    let Memory::Device {
        entry, bind_group, ..
    } = memory
    else {
        return;
    };

    match bind_group {
        #[cfg(not(target_arch = "wasm32"))]
        Some(bind_group) => worker.drop(bind_group),
        #[cfg(target_arch = "wasm32")]
        Some(_) => {}
        None => atlas.remove(&entry),
    }
}

#[cfg(all(feature = "image", not(target_arch = "wasm32")))]
mod worker {
    use crate::core::image;
    use crate::core::time::{Duration, Instant};
    use crate::core::{Bytes, Size};
    use crate::graphics::Shell;
    use crate::image::atlas::{self, Atlas};
    use crate::image::raster;

    use std::sync::mpsc;
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread;

    /// Longest an upload is held, for a renderer whose frames never reach a surface.
    const UPLOAD_HOLD: Duration = Duration::from_secs(1);

    pub struct Gate {
        open: Mutex<bool>,
        opened: Condvar,
    }

    impl Gate {
        pub fn set(&self, open: bool) {
            let mut state = self
                .open
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *state = open;
            if open {
                self.opened.notify_all();
            }
        }

        fn wait(&self) {
            let open = self
                .open
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = self
                .opened
                .wait_timeout_while(open, UPLOAD_HOLD, |open| !*open);
        }
    }

    pub struct Worker {
        jobs: mpsc::SyncSender<Job>,
        quit: mpsc::SyncSender<()>,
        work: mpsc::Receiver<Work>,
        handle: Option<std::thread::JoinHandle<()>>,
        pub uploads: Arc<Gate>,
    }

    impl Worker {
        pub fn new(
            device: &wgpu::Device,
            queue: &wgpu::Queue,
            backend: wgpu::Backend,
            texture_layout: wgpu::BindGroupLayout,
            shell: &Shell,
        ) -> Self {
            let (jobs_sender, jobs_receiver) = mpsc::sync_channel(1_000);
            let (quit_sender, quit_receiver) = mpsc::sync_channel(1);
            let (work_sender, work_receiver) = mpsc::sync_channel(1_000);
            let uploads = Arc::new(Gate {
                open: Mutex::new(true),
                opened: Condvar::new(),
            });

            let instance = Instance {
                device: device.clone(),
                queue: queue.clone(),
                backend,
                texture_layout,
                shell: shell.clone(),
                belt: wgpu::util::StagingBelt::new(device.clone(), 4 * 1024 * 1024),
                jobs: jobs_receiver,
                output: work_sender,
                quit: quit_receiver,
                uploads: uploads.clone(),
            };

            let handle = thread::spawn(move || instance.run());

            Self {
                jobs: jobs_sender,
                quit: quit_sender,
                work: work_receiver,
                handle: Some(handle),
                uploads,
            }
        }

        pub fn load(&self, handle: &image::Handle, is_allocation: bool) {
            let _ = self.jobs.send(Job::Load {
                handle: handle.clone(),
                is_allocation,
            });
        }

        /// Uploads `image`, which is the image of `handle` halved `levels`
        /// times from its own `size`.
        pub fn upload(
            &self,
            handle: &image::Handle,
            image: raster::Image,
            size: Size<u32>,
            levels: u32,
        ) {
            let _ = self.jobs.send(Job::Upload {
                handle: handle.clone(),
                width: image.width(),
                height: image.height(),
                rgba: image.into_raw(),
                size,
                levels,
            });
        }

        pub fn drop(&self, bind_group: Arc<wgpu::BindGroup>) {
            let _ = self.jobs.send(Job::Drop(bind_group));
        }

        /// Asks the shell for a tick at `at`.
        pub fn wake(&self, at: Instant) {
            let _ = self.jobs.send(Job::Wake(at));
        }

        pub fn try_recv(&self) -> Result<Work, mpsc::TryRecvError> {
            self.work.try_recv()
        }

        pub fn quit(&mut self) {
            self.uploads.set(true);
            let _ = self.quit.try_send(());
            let _ = self.jobs.send(Job::Quit);
            let _ = self.handle.take().map(thread::JoinHandle::join);
        }
    }

    pub struct Instance {
        device: wgpu::Device,
        queue: wgpu::Queue,
        backend: wgpu::Backend,
        texture_layout: wgpu::BindGroupLayout,
        shell: Shell,
        belt: wgpu::util::StagingBelt,
        jobs: mpsc::Receiver<Job>,
        output: mpsc::SyncSender<Work>,
        quit: mpsc::Receiver<()>,
        uploads: Arc<Gate>,
    }

    #[derive(Debug)]
    enum Job {
        Load {
            handle: image::Handle,
            is_allocation: bool,
        },
        Upload {
            handle: image::Handle,
            rgba: Bytes,
            width: u32,
            height: u32,
            size: Size<u32>,
            levels: u32,
        },
        Drop(Arc<wgpu::BindGroup>),
        Wake(Instant),
        Quit,
    }

    pub enum Work {
        Upload {
            handle: image::Handle,
            entry: atlas::Entry,
            bind_group: Arc<wgpu::BindGroup>,
            size: Size<u32>,
            levels: u32,
            /// The bytes of its texture, if the image is large. An encoded one has a
            /// texture of its own whatever its size.
            large: Option<u64>,
        },
        Error {
            handle: image::Handle,
            error: image::Error,
        },
    }

    impl Instance {
        fn run(mut self) {
            let mut wake: Option<Instant> = None;

            loop {
                if self.quit.try_recv().is_ok() {
                    return;
                }

                if wake.is_some_and(|at| at <= Instant::now()) {
                    wake = None;
                    self.shell.tick();
                }

                let job = match wake {
                    Some(at) => self
                        .jobs
                        .recv_timeout(at.saturating_duration_since(Instant::now())),
                    None => self.jobs.recv().map_err(Into::into),
                };

                let job = match job {
                    Ok(job) => job,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                };

                match job {
                    Job::Load {
                        handle,
                        is_allocation,
                    } => match crate::debug::trace::with("image decode", || {
                        crate::graphics::image::load(&handle)
                    }) {
                        Ok(image) => {
                            let size = Size::new(image.width(), image.height());

                            self.upload(
                                handle,
                                size,
                                image.into_raw(),
                                size,
                                0,
                                if is_allocation {
                                    Shell::tick
                                } else {
                                    Shell::invalidate_layout
                                },
                            );
                        }
                        Err(error) => {
                            let _ = self.output.send(Work::Error { handle, error });
                        }
                    },
                    Job::Upload {
                        handle,
                        rgba,
                        width,
                        height,
                        size,
                        levels,
                    } => {
                        self.upload(
                            handle,
                            Size::new(width, height),
                            rgba,
                            size,
                            levels,
                            Shell::request_redraw,
                        );
                    }
                    Job::Drop(bind_group) => {
                        drop(bind_group);
                        // Its memory is freed here, not with the next frame: there may be none.
                        let _ = self.device.poll(wgpu::PollType::Poll);
                    }
                    Job::Wake(at) => {
                        wake = Some(wake.map_or(at, |wake| wake.min(at)));
                    }
                    Job::Quit => return,
                }
            }
        }

        /// Uploads the `rgba` pixels of an image of its own `size`, halved
        /// `levels` times to `uploaded`.
        fn upload(
            &mut self,
            handle: image::Handle,
            uploaded: Size<u32>,
            rgba: Bytes,
            size: Size<u32>,
            levels: u32,
            callback: fn(&Shell),
        ) {
            let Size { width, height } = uploaded;

            crate::debug::trace::with("image upload held", || self.uploads.wait());
            let _section = crate::debug::trace::section("image upload");

            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("raster image upload"),
                });

            let mut atlas = Atlas::with_size(
                &self.device,
                self.backend,
                self.texture_layout.clone(),
                uploaded,
            );

            let Some(entry) = atlas.upload(
                &self.device,
                &mut encoder,
                &mut self.belt,
                width,
                height,
                &rgba,
            ) else {
                return;
            };

            let output = self.output.clone();
            let shell = self.shell.clone();

            self.belt.finish();
            let submission = self.queue.submit([encoder.finish()]);
            self.belt.recall();

            let bind_group = atlas.bind_group().clone();
            let is_large = rgba.len() >= crate::graphics::image::LARGE;
            let large = is_large.then(|| atlas.bytes());

            self.queue.on_submitted_work_done(move || {
                let _ = output.send(Work::Upload {
                    handle,
                    entry,
                    bind_group,
                    size,
                    levels,
                    large,
                });

                callback(&shell);
            });

            let _ = self.device.poll(wgpu::PollType::Wait {
                submission_index: submission,
                timeout: None,
            });
        }
    }
}
