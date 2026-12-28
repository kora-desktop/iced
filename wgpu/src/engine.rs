use crate::blur;
use crate::cached_draw;
use crate::cached_scale;
use crate::debug::trace;
use crate::filter;
use crate::glass;
use crate::gradient_fade;
use crate::graphics::{Antialiasing, Shell};
use crate::group;
use crate::health::Health;
use crate::pipeline_cache;
use crate::primitive;
use crate::quad;
use crate::sheet;
use crate::text;
use crate::triangle;

use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, RwLock};

#[derive(Clone)]
pub struct Engine {
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) format: wgpu::TextureFormat,

    pub(crate) quad_pipeline: quad::Pipeline,
    pub(crate) text_pipeline: text::Pipeline,
    pub(crate) triangle_pipeline: triangle::Pipeline,
    #[cfg(any(feature = "image", feature = "svg"))]
    pub(crate) image_pipeline: crate::image::Pipeline,
    lazy: Arc<Lazy>,
    presented: Arc<Presented>,
    #[cfg(any(feature = "image", feature = "svg"))]
    spare_image_cache: Arc<Mutex<SpareImageCache>>,
    pub(crate) primitive_storage: Arc<RwLock<primitive::Storage>>,
    pub(crate) health: Arc<Health>,
    pub(crate) raster: Arc<crate::raster::Raster>,
    _shell: Shell,
}

impl Engine {
    pub fn new(
        adapter: &wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
        format: wgpu::TextureFormat,
        antialiasing: Option<Antialiasing>, // TODO: Initialize AA pipelines lazily
        shell: Shell,
    ) -> Self {
        #[cfg(all(target_os = "ios", not(target_abi = "sim")))]
        crate::metal::register();

        let health = Health::watch(&device);
        health.set_backend(adapter.get_info().backend);

        #[cfg(any(feature = "image", feature = "svg"))]
        let image = {
            let backend = adapter.get_info().backend;
            let device = &device;

            move || {
                trace::with("image pipeline", || {
                    crate::image::Pipeline::new(device, format, backend)
                })
            }
        };
        #[cfg(not(any(feature = "image", feature = "svg")))]
        let image = || {};

        let lazy = Arc::new(Lazy::default());

        // The lazy pipelines a first frame is likely to draw with build alongside the others,
        // each on a thread of its own, so the first frame compiles none.
        #[cfg(target_os = "android")]
        let first_frame = pipeline_cache::first_frame().unwrap_or_else(|| {
            vec![
                String::from(pipeline_cache::QUAD_GRADIENT),
                String::from(pipeline_cache::CACHED_DRAW),
                String::from(pipeline_cache::BLUR),
            ]
        });
        #[cfg(not(target_os = "android"))]
        let first_frame: Vec<String> = Vec::new();

        #[cfg(target_os = "android")]
        let early = || {
            let (lazy, device) = (&lazy, &device);
            std::thread::scope(|scope| {
                for name in first_frame.iter().filter(|name| Lazy::builds(name)) {
                    let _ = scope.spawn(move || {
                        pipeline_cache::ahead(|| lazy.build(name, device, format));
                    });
                }
            });
        };
        #[cfg(not(target_os = "android"))]
        let early = || {};

        let ((), (quad_pipeline, (text_pipeline, (triangle_pipeline, _image_pipeline)))) =
            both(early, || {
                both(
                    || {
                        trace::with("quad pipeline", || {
                            quad::Pipeline::new(&device, format, shell.clone(), &first_frame)
                        })
                    },
                    || {
                        both(
                            || {
                                trace::with("text pipeline", || {
                                    text::Pipeline::new(&device, &queue, format)
                                })
                            },
                            || {
                                both(
                                    || {
                                        trace::with("triangle pipeline", || {
                                            triangle::Pipeline::new(&device, format, antialiasing)
                                        })
                                    },
                                    image,
                                )
                            },
                        )
                    },
                )
            });

        #[cfg(target_os = "ios")]
        crate::metal::report("engine");

        Self {
            format,

            quad_pipeline,
            text_pipeline,
            triangle_pipeline,
            #[cfg(any(feature = "image", feature = "svg"))]
            image_pipeline: _image_pipeline,

            lazy,
            presented: Arc::default(),
            #[cfg(any(feature = "image", feature = "svg"))]
            spare_image_cache: Arc::default(),
            primitive_storage: Arc::new(RwLock::new(primitive::Storage::default())),
            health,
            raster: Arc::default(),

            device,
            queue,
            _shell: shell,
        }
    }

    pub(crate) fn gradient_fade_pipeline(&self) -> Option<&gradient_fade::Pipeline> {
        pipeline_cache::used(pipeline_cache::GRADIENT_FADE);
        self.lazy.gradient_fade(&self.device, self.format)
    }

    pub(crate) fn cached_scale_pipeline(&self) -> Option<&cached_scale::Pipeline> {
        pipeline_cache::used(pipeline_cache::CACHED_SCALE);
        self.lazy.cached_scale(&self.device, self.format)
    }

    pub(crate) fn cached_draw_pipeline(&self) -> Option<&cached_draw::Pipeline> {
        pipeline_cache::used(pipeline_cache::CACHED_DRAW);
        self.lazy.cached_draw(&self.device, self.format)
    }

    pub(crate) fn filter_pipeline(&self) -> Option<&filter::Pipeline> {
        pipeline_cache::used(pipeline_cache::FILTER);
        self.lazy.filter(&self.device, self.format)
    }

    pub(crate) fn sheet_pipeline(&self) -> Option<&sheet::Pipeline> {
        pipeline_cache::used(pipeline_cache::SHEET);
        self.lazy.sheet(&self.device, self.format)
    }

    pub(crate) fn group_pipeline(&self) -> Option<&group::Pipeline> {
        pipeline_cache::used(pipeline_cache::GROUP);
        self.lazy.group(&self.device, self.format)
    }

    pub(crate) fn glass_pipeline(&self) -> Option<&glass::Pipeline> {
        pipeline_cache::used(pipeline_cache::GLASS);
        self.lazy.glass(&self.device, self.format)
    }

    /// Whether the driver refused the cached draw pipeline, without building it.
    pub(crate) fn cached_draw_refused(&self) -> bool {
        matches!(self.lazy.cached_draw.get(), Some(None))
    }

    pub(crate) fn blur_pipeline(&self) -> Option<&blur::Pipeline> {
        pipeline_cache::used(pipeline_cache::BLUR);
        self.lazy.blur(&self.device, self.format)
    }

    #[cfg(any(feature = "image", feature = "svg"))]
    pub fn create_image_cache(&self) -> crate::image::Cache {
        let mut spare = self
            .spare_image_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        spare.taken = true;

        if let Some(cache) = spare.cache.take() {
            return cache;
        }
        drop(spare);

        self.image_pipeline
            .create_cache(&self.device, &self.queue, &self._shell)
    }

    /// Builds, ahead of the first window's first frame, the image cache its renderer takes
    /// and the lazy pipelines the last launch's first frame drew with, in that order; then,
    /// once a frame is presented, every other lazy pipeline. With no launch recorded, every
    /// lazy pipeline is built at once.
    ///
    /// On GL these compile on a context of their own, so frames and uploads go on meanwhile.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    pub(crate) fn warm_up(&self) {
        #[cfg(any(feature = "image", feature = "svg"))]
        {
            let mut spare = self
                .spare_image_cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner);

            if !spare.taken {
                spare.cache = Some(self.create_spare_image_cache());
            }
        }

        // One save at the end, not one per pipeline built after the first frame.
        let saving = pipeline_cache::hold_saves();
        let first_frame = pipeline_cache::first_frame();
        let recorded = first_frame.is_some();

        pipeline_cache::ahead(|| {
            for name in first_frame.unwrap_or_default() {
                self.build_lazy(&name);
            }
            if !recorded {
                self.build_every_lazy();
            }
        });

        trace::with("wait for first present", || self.presented.wait());

        pipeline_cache::record_first_frame();

        if recorded {
            self.build_every_lazy();
        }
        drop(saving);
        pipeline_cache::save(&self.device);

        #[cfg(target_os = "ios")]
        crate::metal::report("warm-up");
    }

    /// Builds the lazy pipelines that do not exist yet.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn build_every_lazy(&self) {
        trace::with("build other pipelines", || {
            for name in pipeline_cache::LAZY {
                self.build_lazy(name);
            }
        });
    }

    /// Builds the lazy pipeline a launch recorded as `name`, unless it exists.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn build_lazy(&self, name: &str) {
        match name {
            pipeline_cache::QUAD_FULL => {
                let _ = self.quad_pipeline.full();
            }
            pipeline_cache::QUAD_SHADOW => {
                let _ = self.quad_pipeline.shadow();
            }
            pipeline_cache::QUAD_GRADIENT => {
                let _ = self.quad_pipeline.gradient();
            }
            pipeline_cache::QUAD_GRADIENT_CSS => {
                let _ = self.quad_pipeline.css_gradient();
            }
            pipeline_cache::TRIANGLE_GRADIENT => self.triangle_pipeline.build_gradient(),
            _ => self.lazy.build(name, &self.device, self.format),
        }
    }

    /// Notes that a window presented a frame. A phone's `warm_up` waits for it; elsewhere the
    /// first one starts the returned thread, which builds the lazy pipelines before a page that
    /// casts a shadow or fades needs them.
    pub(crate) fn presented(&self) -> Option<std::thread::JoinHandle<()>> {
        pipeline_cache::presented();
        let first = self.presented.set();

        if !first || cfg!(any(target_os = "android", target_os = "ios")) {
            return None;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let engine = self.clone();
            std::thread::Builder::new()
                .name(String::from("iced_wgpu warm"))
                .spawn(move || {
                    // One save at the end, not one per pipeline.
                    let saving = pipeline_cache::hold_saves();
                    engine.build_every_lazy();
                    drop(saving);
                    pipeline_cache::save(&engine.device);
                })
                .ok()
        }
        #[cfg(target_arch = "wasm32")]
        None
    }

    #[cfg(all(
        any(target_os = "android", target_os = "ios"),
        any(feature = "image", feature = "svg")
    ))]
    fn create_spare_image_cache(&self) -> crate::image::Cache {
        self.image_pipeline
            .create_cache(&self.device, &self.queue, &self._shell)
    }

    /// The errors and loss of this engine's device.
    pub fn health(&self) -> &Arc<Health> {
        &self.health
    }

    pub fn trim(&mut self) {
        self.text_pipeline.trim();

        self.primitive_storage
            .write()
            .expect("primitive storage should be writable")
            .trim();
    }
}

/// The pipelines of an [`Engine`] built on first use: most screens draw none of them, and on a
/// phone's GL driver every pipeline costs milliseconds at start-up.
#[derive(Default)]
struct Lazy {
    gradient_fade: OnceLock<Option<gradient_fade::Pipeline>>,
    cached_scale: OnceLock<Option<cached_scale::Pipeline>>,
    cached_draw: OnceLock<Option<cached_draw::Pipeline>>,
    blur: OnceLock<Option<blur::Pipeline>>,
    filter: OnceLock<Option<filter::Pipeline>>,
    group: OnceLock<Option<group::Pipeline>>,
    sheet: OnceLock<Option<sheet::Pipeline>>,
    glass: OnceLock<Option<glass::Pipeline>>,
}

impl Lazy {
    fn gradient_fade(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> Option<&gradient_fade::Pipeline> {
        build(
            &self.gradient_fade,
            "gradient fade pipeline",
            device,
            || gradient_fade::Pipeline::new(device, format),
        )
    }

    fn cached_scale(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> Option<&cached_scale::Pipeline> {
        build(&self.cached_scale, "cached scale pipeline", device, || {
            cached_scale::Pipeline::new(device, format)
        })
    }

    fn cached_draw(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> Option<&cached_draw::Pipeline> {
        build(&self.cached_draw, "cached draw pipeline", device, || {
            cached_draw::Pipeline::new(device, format)
        })
    }

    fn blur(&self, device: &wgpu::Device, format: wgpu::TextureFormat) -> Option<&blur::Pipeline> {
        build(&self.blur, "blur pipeline", device, || {
            blur::Pipeline::new(device, format)
        })
    }

    fn filter(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> Option<&filter::Pipeline> {
        build(&self.filter, "filter pipeline", device, || {
            filter::Pipeline::new(device, format)
        })
    }

    fn group(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> Option<&group::Pipeline> {
        build(&self.group, "group pipeline", device, || {
            group::Pipeline::new(device, format)
        })
    }

    fn sheet(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> Option<&sheet::Pipeline> {
        build(&self.sheet, "sheet pipeline", device, || {
            sheet::Pipeline::new(device, format)
        })
    }

    fn glass(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> Option<&glass::Pipeline> {
        build(&self.glass, "glass pipeline", device, || {
            glass::Pipeline::new(device, format)
        })
    }

    /// Whether [`build`](Self::build) builds the pipeline a launch recorded as `name`.
    #[cfg(target_os = "android")]
    fn builds(name: &str) -> bool {
        match name {
            pipeline_cache::GRADIENT_FADE
            | pipeline_cache::CACHED_SCALE
            | pipeline_cache::CACHED_DRAW
            | pipeline_cache::BLUR
            | pipeline_cache::SHEET => true,
            pipeline_cache::FILTER | pipeline_cache::GROUP | pipeline_cache::GLASS => {
                crate::core::css::ENABLED
            }
            _ => false,
        }
    }

    /// Builds the pipeline a launch recorded as `name`, if it is one of these.
    #[cfg(not(target_arch = "wasm32"))]
    fn build(&self, name: &str, device: &wgpu::Device, format: wgpu::TextureFormat) {
        match name {
            pipeline_cache::GRADIENT_FADE => {
                let _ = self.gradient_fade(device, format);
            }
            pipeline_cache::CACHED_SCALE => {
                let _ = self.cached_scale(device, format);
            }
            pipeline_cache::CACHED_DRAW => {
                let _ = self.cached_draw(device, format);
            }
            pipeline_cache::BLUR => {
                let _ = self.blur(device, format);
            }
            pipeline_cache::SHEET => {
                let _ = self.sheet(device, format);
            }
            pipeline_cache::FILTER if crate::core::css::ENABLED => {
                let _ = self.filter(device, format);
            }
            pipeline_cache::GROUP if crate::core::css::ENABLED => {
                let _ = self.group(device, format);
            }
            pipeline_cache::GLASS if crate::core::css::ENABLED => {
                let _ = self.glass(device, format);
            }
            _ => {}
        }
    }
}

fn build<'a, T>(
    pipeline: &'a OnceLock<Option<T>>,
    name: &str,
    device: &wgpu::Device,
    new: impl FnOnce() -> T,
) -> Option<&'a T> {
    pipeline
        .get_or_init(|| {
            let pipeline = trace::with(name, || refusable(device, name, new));
            pipeline_cache::built(device);
            pipeline
        })
        .as_ref()
}

/// Builds a pipeline after start-up under error scopes of its own. One the driver refuses is
/// `None`, so its feature draws without it: drawing with it would void every frame's commands.
pub(crate) fn refusable<T>(
    device: &wgpu::Device,
    name: &str,
    new: impl FnOnce() -> T,
) -> Option<T> {
    // WebGPU reports the error later; the device's uncaptured error handler logs it.
    if device.adapter_info().backend == wgpu::Backend::BrowserWebGpu {
        return Some(new());
    }

    let scopes = [wgpu::ErrorFilter::Validation, wgpu::ErrorFilter::Internal]
        .map(|filter| device.push_error_scope(filter));
    let pipeline = new();
    #[cfg(test)]
    refuse::provoke(device, name);

    let mut refused = None;
    for scope in scopes.into_iter().rev() {
        if let Some(error) = ready(scope.pop()) {
            refused = refused.or(Some(error));
        }
    }

    match refused {
        None => Some(pipeline),
        Some(error) => {
            log::error!("the GPU refused the {name}, drawing without it: {error}");
            None
        }
    }
}

/// The output of a future that is ready at once, as popping an error scope is on every
/// backend but WebGPU.
fn ready<T>(future: impl std::future::Future<Output = Option<T>>) -> Option<T> {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        std::task::Poll::Ready(output) => output,
        std::task::Poll::Pending => None,
    }
}

/// Makes the driver refuse one named pipeline on this thread, through a real error in its
/// scope.
#[cfg(test)]
pub(crate) mod refuse {
    use std::cell::Cell;

    thread_local! {
        static NAME: Cell<Option<&'static str>> = const { Cell::new(None) };
    }

    pub(crate) fn set(name: Option<&'static str>) {
        NAME.set(name);
    }

    pub(super) fn provoke(device: &wgpu::Device, name: &str) {
        if NAME.get() == Some(name) {
            // Mapped at creation, a size that is not a multiple of four is invalid.
            let _ = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("iced_wgpu refused on purpose"),
                size: 3,
                usage: wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: true,
            });
        }
    }
}

/// Runs `a` and `b` at once on Android, where wgpu compiles each pipeline on a GL context of
/// its own: a phone's driver takes hundreds of milliseconds for some.
#[cfg(target_os = "android")]
pub(crate) fn both<A: Send, B: Send>(
    a: impl FnOnce() -> A + Send,
    b: impl FnOnce() -> B + Send,
) -> (A, B) {
    std::thread::scope(|scope| {
        let b = scope.spawn(b);
        let a = a();
        let b = b
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        (a, b)
    })
}

/// Runs `a`, then `b`. Only Android builds pipelines on two threads, and a web device is not
/// `Send`, so nothing here may require it.
#[cfg(not(target_os = "android"))]
pub(crate) fn both<A, B>(a: impl FnOnce() -> A, b: impl FnOnce() -> B) -> (A, B) {
    (a(), b())
}

/// Whether a window presented a frame with this engine.
#[derive(Default)]
struct Presented {
    done: Mutex<bool>,
    changed: Condvar,
}

impl Presented {
    /// How long [`wait`](Self::wait) waits for a window that never presents.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    const LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

    /// Returns whether this is the first time.
    fn set(&self) -> bool {
        let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        let first = !std::mem::replace(&mut *done, true);
        if first {
            self.changed.notify_all();
        }
        first
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    fn wait(&self) {
        let done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = self
            .changed
            .wait_timeout_while(done, Self::LIMIT, |done| !*done);
    }
}

/// The image cache built for the first renderer before it exists.
#[cfg(any(feature = "image", feature = "svg"))]
#[derive(Default)]
struct SpareImageCache {
    cache: Option<crate::image::Cache>,
    /// Whether a renderer asked for it; later ones build their own.
    taken: bool,
}
