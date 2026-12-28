//! Compiled pipelines kept across launches, where the backend supports it: GL program
//! binaries, and Vulkan pipelines.
//!
//! Only used when the platform gives a cache directory, which Android does.
//!
//! A wgpu device is not `Send` on the web (WebGPU), and the web has no cache directory, so the
//! cache lives in a module that is only built where devices are `Send`.
use crate::graphics::disk_cache;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// The feature to request from `adapter` for a cache.
pub fn feature(adapter: &wgpu::Adapter) -> wgpu::Features {
    if disk_cache::directory().is_some()
        && keeps_cache(adapter.get_info().backend, emulator())
        && adapter.features().contains(wgpu::Features::PIPELINE_CACHE)
    {
        wgpu::Features::PIPELINE_CACHE
    } else {
        wgpu::Features::empty()
    }
}

/// Whether pipelines on `backend` are kept. The Android emulator's Vulkan (gfxstream) crashed
/// after an activity restart with a cache, so it keeps none.
fn keeps_cache(backend: wgpu::Backend, emulator: bool) -> bool {
    match backend {
        wgpu::Backend::Gl => true,
        wgpu::Backend::Vulkan => !emulator,
        _ => false,
    }
}

/// Whether this runs in the Android emulator.
#[cfg(target_os = "android")]
fn emulator() -> bool {
    use std::ffi::{CStr, c_char, c_int};

    #[allow(unsafe_code)]
    unsafe extern "C" {
        fn __system_property_get(name: *const c_char, value: *mut c_char) -> c_int;
    }

    [c"ro.boot.qemu", c"ro.kernel.qemu"].iter().any(|name| {
        // PROP_VALUE_MAX
        let mut value = [0 as c_char; 92];
        // SAFETY: the name ends with a nul, and the buffer holds the longest value bionic returns.
        #[allow(unsafe_code)]
        let length = unsafe { __system_property_get(name.as_ptr(), value.as_mut_ptr()) };
        // SAFETY: bionic writes a nul-terminated value, empty when the property is unset.
        #[allow(unsafe_code)]
        let value = unsafe { CStr::from_ptr(value.as_ptr()) };
        length > 0 && value.to_bytes() == b"1"
    })
}

#[cfg(not(target_os = "android"))]
fn emulator() -> bool {
    false
}

#[cfg(not(target_arch = "wasm32"))]
/// The file a cache of `info`'s adapter is kept in, for the program build `build`.
///
/// A driver refuses another driver's data, so each adapter and driver version has its own file;
/// a new build of the program starts a new one, so pipelines it no longer draws with do not pile
/// up across updates.
fn file_name(info: &wgpu::AdapterInfo, build: u64) -> String {
    let driver = fnv(
        fnv(FNV_OFFSET, info.driver.as_bytes()),
        info.driver_info.as_bytes(),
    );

    format!(
        "{PREFIX}{:?}-{:x}-{:x}-{driver:016x}-{build:016x}.bin",
        info.backend, info.vendor, info.device
    )
}

#[cfg(not(target_arch = "wasm32"))]
const PREFIX: &str = "iced_wgpu-pipelines-";
#[cfg(not(target_arch = "wasm32"))]
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

#[cfg(not(target_arch = "wasm32"))]
/// FNV-1a: stable across Rust versions, unlike the standard library's hasher.
fn fnv(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// What tells this build of the program from another: the path and file times of the library
/// this code is in. Android installs every update in a new directory.
#[cfg(target_os = "android")]
fn build() -> u64 {
    use std::ffi::{CStr, c_char, c_int, c_void};

    #[repr(C)]
    struct DlInfo {
        fname: *const c_char,
        fbase: *mut c_void,
        sname: *const c_char,
        saddr: *mut c_void,
    }

    #[allow(unsafe_code)]
    unsafe extern "C" {
        fn dladdr(address: *const c_void, info: *mut DlInfo) -> c_int;
    }

    let mut info = DlInfo {
        fname: std::ptr::null(),
        fbase: std::ptr::null_mut(),
        sname: std::ptr::null(),
        saddr: std::ptr::null_mut(),
    };
    // SAFETY: `dladdr` only writes `info`, and the address is a function of this library.
    #[allow(unsafe_code)]
    let found = unsafe { dladdr(build as *const c_void, &mut info) } != 0;
    if !found || info.fname.is_null() {
        return 0;
    }
    // SAFETY: the dynamic linker keeps the library's nul-terminated path while it is loaded.
    #[allow(unsafe_code)]
    let path = unsafe { CStr::from_ptr(info.fname) }.to_bytes();

    library_build(path)
}

/// The build of the library at `path`: its path, size and time of change, when it has them.
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn library_build(path: &[u8]) -> u64 {
    let hash = fnv(FNV_OFFSET, path);
    let Some(metadata) = std::str::from_utf8(path)
        .ok()
        .and_then(|path| std::fs::metadata(path).ok())
    else {
        return hash;
    };
    let changed = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |time| time.as_nanos() as u64);

    fnv(
        fnv(hash, &metadata.len().to_le_bytes()),
        &changed.to_le_bytes(),
    )
}

#[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
fn build() -> u64 {
    std::env::current_exe()
        .ok()
        .map_or(0, |path| library_build(path.as_os_str().as_encoded_bytes()))
}

#[cfg(not(target_arch = "wasm32"))]
pub use store::{get, open, save};

#[cfg(not(target_arch = "wasm32"))]
mod store {
    use super::disk_cache;

    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    /// The device, its cache, the file it is saved to, and whether that file was read.
    static CACHE: Mutex<Option<(wgpu::Device, wgpu::PipelineCache, PathBuf, bool)>> =
        Mutex::new(None);
    static SAVING: Mutex<()> = Mutex::new(());

    /// Loads the cache of `device` from disk, or starts an empty one.
    pub async fn open(adapter: &wgpu::Adapter, device: &wgpu::Device) {
        let Some(directory) = disk_cache::directory() else {
            return;
        };
        if !device.features().contains(wgpu::Features::PIPELINE_CACHE) {
            return;
        }
        let path = directory.join(super::file_name(&adapter.get_info(), super::build()));
        let (cache, read) = load(device, &path).await;

        if let Ok(mut current) = CACHE.lock() {
            *current = Some((device.clone(), cache, path, read));
        }
    }

    /// The cache saved at `path`, and whether it was read. wgpu refuses data whose header names
    /// another adapter even with `fallback`; such a file is deleted and the cache starts empty.
    pub(super) async fn load(device: &wgpu::Device, path: &Path) -> (wgpu::PipelineCache, bool) {
        if let Ok(data) = std::fs::read(path) {
            let scopes = [wgpu::ErrorFilter::Validation, wgpu::ErrorFilter::Internal]
                .map(|filter| device.push_error_scope(filter));
            let cache = create(device, Some(&data));
            let mut refused = false;
            for scope in scopes.into_iter().rev() {
                refused |= scope.pop().await.is_some();
            }
            if !refused {
                return (cache, true);
            }
            log::warn!(
                "Dropping a pipeline cache this device refused: {}",
                path.display()
            );
            let _ = std::fs::remove_file(path);
        }
        (create(device, None), false)
    }

    fn create(device: &wgpu::Device, data: Option<&[u8]>) -> wgpu::PipelineCache {
        // SAFETY: the data was written by `save` for this device's adapter, and is checked against
        // its driver; wgpu checks the header, and refused data is dropped by `load`.
        #[allow(unsafe_code)]
        crate::debug::trace::with("pipeline cache", || unsafe {
            device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
                label: Some("iced_wgpu pipeline cache"),
                data,
                fallback: true,
            })
        })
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
                if let Err(error) = write(&path, &data) {
                    log::warn!("Saving the pipeline cache: {error}");
                }
                remove_others(&path);
            });
    }

    /// Writes `data` to `path` aside, flushed, then renamed: a launch reads the old file or the
    /// new one, never half of one, even after a crash or a power loss.
    pub(super) fn write(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
        use std::io::Write as _;

        let partial = path.with_extension(format!("{}.partial", std::process::id()));
        let written = std::fs::File::create(&partial).and_then(|mut file| {
            file.write_all(data)?;
            file.sync_all()
        });
        let result = written.and_then(|()| std::fs::rename(&partial, path));
        if result.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        result
    }

    /// Removes the caches of other builds, drivers and adapters beside `path`, and partial
    /// writes a crash left.
    pub(super) fn remove_others(path: &std::path::Path) {
        let (Some(directory), Some(keep)) = (path.parent(), path.file_name()) else {
            return;
        };
        let Ok(entries) = std::fs::read_dir(directory) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name != keep && name.to_string_lossy().starts_with(super::PREFIX) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// The web keeps no pipeline cache: it has no directory to save one to.
#[cfg(target_arch = "wasm32")]
pub use stub::{get, open, save};

#[cfg(target_arch = "wasm32")]
mod stub {
    /// Does nothing: [`feature`](super::feature) asks for no cache here.
    pub async fn open(_adapter: &wgpu::Adapter, _device: &wgpu::Device) {}

    /// There is no cache.
    pub fn get(_device: &wgpu::Device) -> Option<wgpu::PipelineCache> {
        None
    }

    /// There is nothing to save.
    pub fn save(_device: &wgpu::Device) {}
}

// The pipelines built on first use, by the names a launch records.
pub const QUAD_FULL: &str = "quad full";
pub const QUAD_SHADOW: &str = "quad shadow";
pub const QUAD_GRADIENT: &str = "quad gradient";
pub const QUAD_GRADIENT_CSS: &str = "quad gradient css";
pub const TRIANGLE_GRADIENT: &str = "triangle gradient";
pub const GRADIENT_FADE: &str = "gradient fade";
pub const CACHED_DRAW: &str = "cached draw";
pub const CACHED_SCALE: &str = "cached scale";
pub const BLUR: &str = "blur";
pub const FILTER: &str = "filter";
pub const GROUP: &str = "group";
pub const GLASS: &str = "glass";
pub const SHEET: &str = "sheet";

/// Every pipeline built on first use, the likeliest to be drawn first, then the cheapest.
#[cfg(not(target_arch = "wasm32"))]
pub const LAZY: [&str; 8] = [
    CACHED_DRAW,
    BLUR,
    QUAD_GRADIENT,
    QUAD_FULL,
    QUAD_SHADOW,
    TRIANGLE_GRADIENT,
    CACHED_SCALE,
    GRADIENT_FADE,
];

/// How many callers hold back the save [`built`] makes.
static HELD: AtomicUsize = AtomicUsize::new(0);

/// Holds back the save after each build until dropped, for one save after many builds.
#[cfg(not(target_arch = "wasm32"))]
pub fn hold_saves() -> HeldSaves {
    let _ = HELD.fetch_add(1, Ordering::Relaxed);
    HeldSaves(())
}

/// Returned by [`hold_saves`].
#[cfg(not(target_arch = "wasm32"))]
pub struct HeldSaves(());

#[cfg(not(target_arch = "wasm32"))]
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
    #[cfg(test)]
    crate::warm_tests::built();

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

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    fn adapter(backend: wgpu::Backend, driver_info: &str) -> wgpu::AdapterInfo {
        wgpu::AdapterInfo {
            vendor: 0x5143,
            device: 0x4301_0002,
            driver: String::from("Qualcomm Technologies Inc. Adreno Vulkan Driver"),
            driver_info: String::from(driver_info),
            ..wgpu::AdapterInfo::new(wgpu::DeviceType::IntegratedGpu, backend)
        }
    }

    #[test]
    fn vulkan_keeps_pipelines_except_in_the_emulator() {
        assert!(keeps_cache(wgpu::Backend::Gl, false));
        assert!(keeps_cache(wgpu::Backend::Gl, true));
        assert!(keeps_cache(wgpu::Backend::Vulkan, false));
        assert!(!keeps_cache(wgpu::Backend::Vulkan, true));
        assert!(!keeps_cache(wgpu::Backend::Metal, false));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_new_driver_or_build_starts_a_new_file() {
        let vulkan = adapter(wgpu::Backend::Vulkan, "Driver Build: 0762.10");
        let name = file_name(&vulkan, 1);

        assert_eq!(name, file_name(&vulkan, 1));
        assert!(name.starts_with(PREFIX) && name.ends_with(".bin"));
        assert_ne!(name, file_name(&vulkan, 2));
        assert_ne!(
            name,
            file_name(&adapter(wgpu::Backend::Vulkan, "Driver Build: 0762.12"), 1)
        );
        assert_ne!(
            name,
            file_name(&adapter(wgpu::Backend::Gl, "Driver Build: 0762.10"), 1)
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn another_library_is_another_build() {
        assert_ne!(
            library_build(b"/data/app/~~a==/app-b==/lib/arm64/libapp.so"),
            library_build(b"/data/app/~~c==/app-d==/lib/arm64/libapp.so")
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_save_replaces_the_file_and_removes_other_caches() {
        let directory = std::env::temp_dir().join(format!(
            "iced-pipeline-cache-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&directory).expect("a scratch directory");
        let path = directory.join(format!("{PREFIX}Vulkan-1-2-3-4.bin"));
        let old = directory.join(format!("{PREFIX}Vulkan-1-2-3-0.bin"));
        let other = directory.join("iced_wgpu-first-frame.txt");
        for file in [&path, &old, &other] {
            std::fs::write(file, b"old").expect("a file");
        }

        store::write(&path, b"new").expect("a save");
        store::remove_others(&path);

        let mut left: Vec<_> = std::fs::read_dir(&directory)
            .expect("the directory")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        left.sort();
        assert_eq!(std::fs::read(&path).expect("the cache"), b"new");
        assert_eq!(
            left,
            [other.file_name().unwrap(), path.file_name().unwrap()]
        );

        std::fs::remove_dir_all(&directory).expect("a cleanup");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "needs a GPU adapter"]
    fn a_cache_another_adapter_wrote_is_dropped() {
        use futures::executor::block_on;

        let instance = wgpu::Instance::default();
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("a GPU adapter");
        assert!(
            adapter.features().contains(wgpu::Features::PIPELINE_CACHE),
            "{:?} keeps no pipeline cache",
            adapter.get_info().backend
        );
        let (device, _queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: wgpu::Features::PIPELINE_CACHE,
            ..Default::default()
        }))
        .expect("a device");

        let directory = std::env::temp_dir().join(format!(
            "iced-pipeline-cache-gpu-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&directory).expect("a scratch directory");
        let path = directory.join(format!("{PREFIX}test.bin"));

        let (cache, read) = block_on(store::load(&device, &path));
        assert!(!read);
        let mut data = cache.get_data().expect("the data of an empty cache");
        // Bytes 17 to 31 of wgpu's header: the adapter's key, here another adapter's.
        for byte in &mut data[17..32] {
            *byte ^= 0xff;
        }
        std::fs::write(&path, &data).expect("a cache file");

        let (cache, read) = block_on(store::load(&device, &path));

        assert!(!read, "another adapter's cache was used");
        assert!(!path.exists(), "the refused file was kept");
        assert!(cache.get_data().is_some());

        std::fs::remove_dir_all(&directory).expect("a cleanup");
    }
}
