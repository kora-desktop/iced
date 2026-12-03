use crate::blur;
use crate::cached_draw;
use crate::cached_scale;
use crate::gradient_fade;
use crate::graphics::{Antialiasing, Shell};
use crate::health::Health;
use crate::primitive;
use crate::quad;
use crate::text;
use crate::triangle;

use std::sync::{Arc, OnceLock, RwLock};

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

            quad_pipeline: quad::Pipeline::new(&device, format),
            text_pipeline: text::Pipeline::new(&device, &queue, format),
            triangle_pipeline: triangle::Pipeline::new(&device, format, antialiasing),

            #[cfg(any(feature = "image", feature = "svg"))]
            image_pipeline: {
                let backend = _adapter.get_info().backend;

                crate::image::Pipeline::new(&device, format, backend)
            },

            gradient_fade_pipeline: Arc::default(),
            cached_scale_pipeline: Arc::default(),
            cached_draw_pipeline: Arc::default(),
            blur_pipeline: Arc::default(),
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
        self.gradient_fade_pipeline
            .get_or_init(|| gradient_fade::Pipeline::new(&self.device, self.format))
    }

    pub(crate) fn cached_scale_pipeline(&self) -> &cached_scale::Pipeline {
        self.cached_scale_pipeline
            .get_or_init(|| cached_scale::Pipeline::new(&self.device, self.format))
    }

    pub(crate) fn cached_draw_pipeline(&self) -> &cached_draw::Pipeline {
        self.cached_draw_pipeline
            .get_or_init(|| cached_draw::Pipeline::new(&self.device, self.format))
    }

    pub(crate) fn blur_pipeline(&self) -> &blur::Pipeline {
        self.blur_pipeline
            .get_or_init(|| blur::Pipeline::new(&self.device, self.format))
    }

    /// Builds the lazy pipelines a first screen usually draws, so it does not wait on them.
    #[cfg(target_os = "android")]
    pub(crate) fn warm(&self) {
        let _ = self.gradient_fade_pipeline();
        let _ = self.blur_pipeline();
    }

    #[cfg(any(feature = "image", feature = "svg"))]
    pub fn create_image_cache(&self) -> crate::image::Cache {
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
