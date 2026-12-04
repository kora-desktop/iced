//! Compiled pipelines kept across launches, where the backend supports it (GL program binaries).
//!
//! Only used when the platform gives a cache directory, which Android does.
use crate::graphics::disk_cache;

use std::path::PathBuf;
use std::sync::Mutex;

/// The device, its cache, the file it is saved to, and whether that file was read.
static CACHE: Mutex<Option<(wgpu::Device, wgpu::PipelineCache, PathBuf, bool)>> = Mutex::new(None);
static SAVING: Mutex<()> = Mutex::new(());

/// The feature to request from `adapter` for a cache.
///
/// Only GL keeps one: the Android emulator's Vulkan crashes with a pipeline cache.
pub fn feature(adapter: &wgpu::Adapter) -> wgpu::Features {
    if disk_cache::directory().is_some()
        && adapter.get_info().backend == wgpu::Backend::Gl
        && adapter.features().contains(wgpu::Features::PIPELINE_CACHE)
    {
        wgpu::Features::PIPELINE_CACHE
    } else {
        wgpu::Features::empty()
    }
}

/// Loads the cache of `device` from disk, or starts an empty one.
pub fn open(adapter: &wgpu::Adapter, device: &wgpu::Device) {
    let Some(directory) = disk_cache::directory() else {
        return;
    };
    if !device.features().contains(wgpu::Features::PIPELINE_CACHE) {
        return;
    }
    // Another driver's data is refused even with `fallback`, so each adapter has its own file.
    let info = adapter.get_info();
    let path = directory.join(format!(
        "iced_wgpu-pipelines-{:?}-{:x}-{:x}.bin",
        info.backend, info.vendor, info.device
    ));
    let data = std::fs::read(&path).ok();

    // SAFETY: the data was written by `save` for this adapter, and is checked against its driver.
    #[allow(unsafe_code)]
    let cache = unsafe {
        device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
            label: Some("iced_wgpu pipeline cache"),
            data: data.as_deref(),
            fallback: true,
        })
    };

    if let Ok(mut current) = CACHE.lock() {
        *current = Some((device.clone(), cache, path, data.is_some()));
    }
}

/// The cache for pipelines of `device`.
pub fn get(device: &wgpu::Device) -> Option<wgpu::PipelineCache> {
    let current = CACHE.lock().ok()?;
    let (cached_device, cache, _, _) = current.as_ref()?;
    (cached_device == device).then(|| cache.clone())
}

/// Whether pipelines of `device` start from compiled programs: true unless its cache began
/// empty, as on the first launch, when every shader compiles in the driver.
#[cfg(target_os = "android")]
pub fn is_warm(device: &wgpu::Device) -> bool {
    let Ok(current) = CACHE.lock() else {
        return true;
    };
    match current.as_ref() {
        Some((cached_device, _, _, read)) if cached_device == device => *read,
        _ => true,
    }
}

/// Writes the cache to disk on another thread, once the pipelines it should hold exist.
pub fn save(device: &wgpu::Device) {
    let Some((cache, path)) = CACHE.lock().ok().and_then(|current| {
        let (cached_device, cache, path, _) = current.as_ref()?;
        (cached_device == device).then(|| (cache.clone(), path.clone()))
    }) else {
        return;
    };

    let _ = std::thread::Builder::new()
        .name(String::from("iced_wgpu cache"))
        .spawn(move || {
            let Ok(_saving) = SAVING.lock() else {
                return;
            };
            let Some(data) = cache.get_data() else {
                return;
            };
            if std::fs::read(&path).is_ok_and(|old| old == data) {
                return;
            }
            // Written aside and renamed, so a launch never reads half a file.
            let partial = path.with_extension("partial");
            if let Err(error) =
                std::fs::write(&partial, &data).and_then(|()| std::fs::rename(&partial, &path))
            {
                log::warn!("Saving the pipeline cache: {error}");
            }
        });
}
