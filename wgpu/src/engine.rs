use crate::blur;
use crate::cached_draw;
use crate::cached_scale;
use crate::debug::trace;
use crate::gradient_fade;
use crate::graphics::{Antialiasing, Shell};
use crate::health::Health;
use crate::primitive;
use crate::quad;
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
    gradient_fade_pipeline: Arc<OnceLock<gradient_fade::Pipeline>>,
    cached_scale_pipeline: Arc<OnceLock<cached_scale::Pipeline>>,
    cached_draw_pipeline: Arc<OnceLock<cached_draw::Pipeline>>,
    blur_pipeline: Arc<OnceLock<blur::Pipeline>>,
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
        _adapter: &wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
        format: wgpu::TextureFormat,
        antialiasing: Option<Antialiasing>, // TODO: Initialize AA pipelines lazily
        shell: Shell,
    ) -> Self {
        let health = Health::watch(&device);

        Self {
            format,

            quad_pipeline: trace::with("quad pipeline", || quad::Pipeline::new(&device, format)),
            text_pipeline: trace::with("text pipeline", || {
                text::Pipeline::new(&device, &queue, format)
            }),
            triangle_pipeline: trace::with("triangle pipeline", || {
                triangle::Pipeline::new(&device, format, antialiasing)
            }),

            #[cfg(any(feature = "image", feature = "svg"))]
            image_pipeline: {
                let backend = _adapter.get_info().backend;

                trace::with("image pipeline", || {
                    crate::image::Pipeline::new(&device, format, backend)
                })
            },

            gradient_fade_pipeline: Arc::default(),
            cached_scale_pipeline: Arc::default(),
            cached_draw_pipeline: Arc::default(),
            blur_pipeline: Arc::default(),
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

    // Each pipeline below compiles its shaders on first use: most screens draw none of them, and
    // on a phone's GL driver every pipeline costs milliseconds at start-up.

    pub(crate) fn gradient_fade_pipeline(&self) -> &gradient_fade::Pipeline {
        self.gradient_fade_pipeline.get_or_init(|| {
            trace::with("gradient fade pipeline", || {
                gradient_fade::Pipeline::new(&self.device, self.format)
            })
        })
    }

    pub(crate) fn cached_scale_pipeline(&self) -> &cached_scale::Pipeline {
        self.cached_scale_pipeline.get_or_init(|| {
            trace::with("cached scale pipeline", || {
                cached_scale::Pipeline::new(&self.device, self.format)
            })
        })
    }

    pub(crate) fn cached_draw_pipeline(&self) -> &cached_draw::Pipeline {
        self.cached_draw_pipeline.get_or_init(|| {
            trace::with("cached draw pipeline", || {
                cached_draw::Pipeline::new(&self.device, self.format)
            })
        })
    }

    pub(crate) fn blur_pipeline(&self) -> &blur::Pipeline {
        self.blur_pipeline.get_or_init(|| {
            trace::with("blur pipeline", || {
                blur::Pipeline::new(&self.device, self.format)
            })
        })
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
    /// and the pipelines otherwise built when first drawn.
    ///
    /// On GL every call holds the one context. Without compiled programs (the first launch)
    /// a pipeline takes 50-100 ms, so they wait for the first frame, which builds the ones it
    /// draws with itself.
    #[cfg(target_os = "android")]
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

        if !crate::pipeline_cache::is_warm(&self.device) {
            trace::with("wait for first present", || self.presented.wait());
        }

        let _ = self.quad_pipeline.gradient();
        self.triangle_pipeline.build_gradient();
        let _ = self.gradient_fade_pipeline();
        let _ = self.cached_draw_pipeline();
        let _ = self.cached_scale_pipeline();
        let _ = self.blur_pipeline();

        crate::pipeline_cache::save(&self.device);
    }

    /// Tells [`warm_up`](Self::warm_up) a window presented a frame.
    pub(crate) fn presented(&self) {
        self.presented.set();
    }

    #[cfg(all(target_os = "android", any(feature = "image", feature = "svg")))]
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

/// Whether a window presented a frame with this engine.
#[derive(Default)]
struct Presented {
    done: Mutex<bool>,
    changed: Condvar,
}

impl Presented {
    /// How long [`wait`](Self::wait) waits for a window that never presents.
    #[cfg(target_os = "android")]
    const LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

    fn set(&self) {
        let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        if !*done {
            *done = true;
            self.changed.notify_all();
        }
    }

    #[cfg(target_os = "android")]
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
