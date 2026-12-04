use crate::blur;
use crate::cached_draw;
use crate::cached_scale;
use crate::debug::trace;
use crate::gradient_fade;
use crate::graphics::{Antialiasing, Shell};
use crate::health::Health;
use crate::pipeline_cache;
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

        #[cfg(any(feature = "image", feature = "svg"))]
        let image = {
            let backend = _adapter.get_info().backend;
            let device = &device;

            move || {
                trace::with("image pipeline", || {
                    crate::image::Pipeline::new(device, format, backend)
                })
            }
        };
        #[cfg(not(any(feature = "image", feature = "svg")))]
        let image = || {};

        let (quad_pipeline, (text_pipeline, (triangle_pipeline, _image_pipeline))) = both(
            || {
                trace::with("quad pipeline", || {
                    quad::Pipeline::new(&device, format, shell.clone())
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
        );

        Self {
            format,

            quad_pipeline,
            text_pipeline,
            triangle_pipeline,
            #[cfg(any(feature = "image", feature = "svg"))]
            image_pipeline: _image_pipeline,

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
        pipeline_cache::used(pipeline_cache::GRADIENT_FADE);
        self.gradient_fade_pipeline.get_or_init(|| {
            let pipeline = trace::with("gradient fade pipeline", || {
                gradient_fade::Pipeline::new(&self.device, self.format)
            });
            pipeline_cache::built(&self.device);
            pipeline
        })
    }

    pub(crate) fn cached_scale_pipeline(&self) -> &cached_scale::Pipeline {
        pipeline_cache::used(pipeline_cache::CACHED_SCALE);
        self.cached_scale_pipeline.get_or_init(|| {
            let pipeline = trace::with("cached scale pipeline", || {
                cached_scale::Pipeline::new(&self.device, self.format)
            });
            pipeline_cache::built(&self.device);
            pipeline
        })
    }

    pub(crate) fn cached_draw_pipeline(&self) -> &cached_draw::Pipeline {
        pipeline_cache::used(pipeline_cache::CACHED_DRAW);
        self.cached_draw_pipeline.get_or_init(|| {
            let pipeline = trace::with("cached draw pipeline", || {
                cached_draw::Pipeline::new(&self.device, self.format)
            });
            pipeline_cache::built(&self.device);
            pipeline
        })
    }

    pub(crate) fn blur_pipeline(&self) -> &blur::Pipeline {
        pipeline_cache::used(pipeline_cache::BLUR);
        self.blur_pipeline.get_or_init(|| {
            let pipeline = trace::with("blur pipeline", || {
                blur::Pipeline::new(&self.device, self.format)
            });
            pipeline_cache::built(&self.device);
            pipeline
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
    /// and the lazy pipelines the last launch's first frame drew with, in that order; then,
    /// once a frame is presented, every other lazy pipeline. With no launch recorded, every
    /// lazy pipeline is built at once.
    ///
    /// On GL these compile on a context of their own, so frames and uploads go on meanwhile.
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

        // One save at the end, not one per pipeline built after the first frame.
        let saving = pipeline_cache::hold_saves();
        let first_frame = pipeline_cache::first_frame();
        let recorded = first_frame.is_some();

        pipeline_cache::ahead(|| {
            for name in first_frame.unwrap_or_default() {
                self.build_lazy(&name);
            }
            if !recorded {
                trace::with("build other pipelines", || {
                    for name in pipeline_cache::LAZY {
                        self.build_lazy(name);
                    }
                });
            }
        });

        trace::with("wait for first present", || self.presented.wait());

        pipeline_cache::record_first_frame();

        if recorded {
            trace::with("build other pipelines", || {
                for name in pipeline_cache::LAZY {
                    self.build_lazy(name);
                }
            });
        }
        drop(saving);
        pipeline_cache::save(&self.device);
    }

    /// Builds the lazy pipeline a launch recorded as `name`, unless it exists.
    #[cfg(target_os = "android")]
    fn build_lazy(&self, name: &str) {
        match name {
            pipeline_cache::QUAD_FULL => {
                let _ = self.quad_pipeline.full();
            }
            pipeline_cache::QUAD_GRADIENT => {
                let _ = self.quad_pipeline.gradient();
            }
            pipeline_cache::TRIANGLE_GRADIENT => self.triangle_pipeline.build_gradient(),
            pipeline_cache::GRADIENT_FADE => {
                let _ = self.gradient_fade_pipeline();
            }
            pipeline_cache::CACHED_DRAW => {
                let _ = self.cached_draw_pipeline();
            }
            pipeline_cache::CACHED_SCALE => {
                let _ = self.cached_scale_pipeline();
            }
            pipeline_cache::BLUR => {
                let _ = self.blur_pipeline();
            }
            _ => {}
        }
    }

    /// Tells [`warm_up`](Self::warm_up) a window presented a frame.
    pub(crate) fn presented(&self) {
        pipeline_cache::presented();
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

/// Runs `a` and `b` at once on Android, where wgpu compiles each pipeline on a GL context of
/// its own: a phone's driver takes hundreds of milliseconds for some.
fn both<A: Send, B: Send>(a: impl FnOnce() -> A + Send, b: impl FnOnce() -> B + Send) -> (A, B) {
    if cfg!(target_os = "android") {
        std::thread::scope(|scope| {
            let b = scope.spawn(b);
            let a = a();
            let b = b
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            (a, b)
        })
    } else {
        (a(), b())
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
