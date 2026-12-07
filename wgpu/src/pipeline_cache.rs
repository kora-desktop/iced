//! Compiled pipelines kept across launches, where the backend supports it (GL program binaries).
//!
//! Only used when the platform gives a cache directory, which Android does.
//!
//! A wgpu device is not `Send` on the web (WebGPU), and the web has no cache directory, so the
//! cache lives in a module that is only built where devices are `Send`.
use crate::graphics::disk_cache;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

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

#[cfg(not(target_arch = "wasm32"))]
pub use store::{get, open, save};

#[cfg(not(target_arch = "wasm32"))]
mod store {
    use super::disk_cache;

    use std::path::PathBuf;
    use std::sync::Mutex;

    /// The device, its cache, the file it is saved to, and whether that file was read.
    static CACHE: Mutex<Option<(wgpu::Device, wgpu::PipelineCache, PathBuf, bool)>> =
        Mutex::new(None);
    static SAVING: Mutex<()> = Mutex::new(());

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
}

/// The web keeps no pipeline cache: it has no directory to save one to.
#[cfg(target_arch = "wasm32")]
pub use stub::{get, open, save};

#[cfg(target_arch = "wasm32")]
mod stub {
    /// Does nothing: [`feature`](super::feature) asks for no cache here.
    pub fn open(_adapter: &wgpu::Adapter, _device: &wgpu::Device) {}

    /// There is no cache.
    pub fn get(_device: &wgpu::Device) -> Option<wgpu::PipelineCache> {
        None
    }

    /// There is nothing to save.
    pub fn save(_device: &wgpu::Device) {}
}

// The pipelines built on first use, by the names a launch records.
pub const QUAD_FULL: &str = "quad full";
pub const QUAD_GRADIENT: &str = "quad gradient";
pub const QUAD_GRADIENT_CSS: &str = "quad gradient css";
pub const TRIANGLE_GRADIENT: &str = "triangle gradient";
pub const GRADIENT_FADE: &str = "gradient fade";
pub const CACHED_DRAW: &str = "cached draw";
pub const CACHED_SCALE: &str = "cached scale";
pub const BLUR: &str = "blur";
pub const FILTER: &str = "filter";
pub const GROUP: &str = "group";

/// Every pipeline built on first use, the likeliest to be drawn first, then the cheapest.
#[cfg(any(
    target_os = "android",
    target_os = "ios",
    all(test, target_os = "macos")
))]
pub const LAZY: [&str; 7] = [
    CACHED_DRAW,
    BLUR,
    QUAD_GRADIENT,
    QUAD_FULL,
    TRIANGLE_GRADIENT,
    CACHED_SCALE,
    GRADIENT_FADE,
];

/// How many callers hold back the save [`built`] makes.
static HELD: AtomicUsize = AtomicUsize::new(0);

/// Holds back the save after each build until dropped, for one save after many builds.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn hold_saves() -> HeldSaves {
    let _ = HELD.fetch_add(1, Ordering::Relaxed);
    HeldSaves(())
}

/// Returned by [`hold_saves`].
#[cfg(any(target_os = "android", target_os = "ios"))]
pub struct HeldSaves(());

#[cfg(any(target_os = "android", target_os = "ios"))]
impl Drop for HeldSaves {
    fn drop(&mut self) {
        let _ = HELD.fetch_sub(1, Ordering::Relaxed);
    }
}

static PRESENTED: AtomicBool = AtomicBool::new(false);
static FIRST_FRAME: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

std::thread_local! {
    /// Whether this thread builds pipelines ahead, which draws nothing with them.
    static AHEAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `build` without noting the pipelines it builds as drawn with.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn ahead<T>(build: impl FnOnce() -> T) -> T {
    AHEAD.with(|ahead| ahead.set(true));
    let output = build();
    AHEAD.with(|ahead| ahead.set(false));
    output
}

/// Notes that the pipeline `name` is drawn with, which the first frame records in order.
pub fn used(name: &'static str) {
    if PRESENTED.load(Ordering::Relaxed) || AHEAD.with(std::cell::Cell::get) {
        return;
    }
    if let Ok(mut first) = FIRST_FRAME.lock()
        && !first.contains(&name)
    {
        first.push(name);
    }
}

/// Notes that a window presented a frame.
pub fn presented() {
    PRESENTED.store(true, Ordering::Relaxed);
}

/// Saves the cache when a pipeline was built after the first frame, so the next launch has it.
pub fn built(device: &wgpu::Device) {
    if PRESENTED.load(Ordering::Relaxed) && HELD.load(Ordering::Relaxed) == 0 {
        save(device);
    }
}

/// The pipelines the last launch's first frame drew with, in the order it first did, if a
/// launch recorded them.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn first_frame() -> Option<Vec<String>> {
    disk_cache::directory()
        .and_then(|directory| std::fs::read_to_string(directory.join(FIRST_FRAME_FILE)).ok())
        .map(|text| text.lines().map(str::to_owned).collect())
}

/// Writes the pipelines this launch's first frame drew with, for [`first_frame`].
#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn record_first_frame() {
    let Some(directory) = disk_cache::directory() else {
        return;
    };
    let Ok(first) = FIRST_FRAME.lock() else {
        return;
    };
    let text: String = first.iter().map(|name| format!("{name}\n")).collect();
    drop(first);
    let path = directory.join(FIRST_FRAME_FILE);
    if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
        return;
    }
    if let Err(error) = std::fs::write(&path, text) {
        log::warn!("Saving the first frame's pipelines: {error}");
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
const FIRST_FRAME_FILE: &str = "iced_wgpu-first-frame.txt";
