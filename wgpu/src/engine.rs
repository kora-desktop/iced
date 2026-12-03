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

use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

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
    #[cfg(any(feature = "image", feature = "svg"))]
    spare_image_cache: Arc<Mutex<SpareImageCache>>,
    pub(crate) primitive_storage: Arc<RwLock<primitive::Storage>>,
    pub(crate) health: Arc<Health>,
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
            #[cfg(any(feature = "image", feature = "svg"))]
            spare_image_cache: Arc::default(),
            primitive_storage: Arc::new(RwLock::new(primitive::Storage::default())),
            health,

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

    /// Builds the lazy pipelines a first screen usually draws, so it does not wait on them.
    #[cfg(target_os = "android")]
    pub(crate) fn warm(&self) {
        let _ = self.gradient_fade_pipeline();
        let _ = self.blur_pipeline();

        crate::pipeline_cache::save(&self.device);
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

        let _ = self.gradient_fade_pipeline();
        let _ = self.cached_draw_pipeline();
        let _ = self.cached_scale_pipeline();
        let _ = self.blur_pipeline();

        crate::pipeline_cache::save(&self.device);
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

/// The image cache built for the first renderer before it exists.
#[cfg(any(feature = "image", feature = "svg"))]
#[derive(Default)]
struct SpareImageCache {
    cache: Option<crate::image::Cache>,
    /// Whether a renderer asked for it; later ones build their own.
    taken: bool,
}
