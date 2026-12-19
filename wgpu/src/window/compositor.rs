//! Connect a window with a renderer.
use crate::core::Color;
use crate::graphics::color;
use crate::graphics::compositor;
use crate::graphics::error;
use crate::graphics::{self, Shell, Viewport};
use crate::settings::{self, Settings};
use crate::{Engine, Renderer};

use std::sync::{Arc, OnceLock};

/// Frames queued ahead of the display. On iOS the compositor keeps a presented
/// drawable a vsync longer than the display does, so with the two drawables of a
/// latency of 1 every `nextDrawable` waits a whole vsync and frames halve. Android's
/// SurfaceFlinger frees a buffer only once the next one is on screen, so a frame
/// started on vsync needs a third image too. winit starts frames on vsync there, so
/// the extra image does not let frames queue up.
#[cfg(any(target_os = "ios", target_os = "android"))]
const MAX_FRAME_LATENCY: u32 = 2;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
const MAX_FRAME_LATENCY: u32 = 1;

/// A window graphics backend for iced powered by `wgpu`.
pub struct Compositor {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    format: wgpu::TextureFormat,
    alpha_mode: wgpu::CompositeAlphaMode,
    engine: Engine,
    settings: Settings,
    /// The first window's surface, when it was made while the window's interface was laid out.
    prepared: Option<Prepared>,
}

/// A surface created and configured on another thread, for [`Compositor::create_surface`] to
/// hand out once its window asks for it at the same size.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
struct Prepared {
    surface: wgpu::Surface<'static>,
    size: (u32, u32),
    present_mode: wgpu::PresentMode,
}

/// A window's surface. Dropping it waits for the frame the raster thread may still be
/// presenting into it: Android destroys the native window once the app lets go of it.
pub struct Surface {
    surface: wgpu::Surface<'static>,
    raster: std::sync::Arc<crate::raster::Raster>,
    /// The size it was last configured at, until a failed present asks for it again.
    configured: Option<(u32, u32)>,
    /// Names the refresh each frame is for, and calls the app once each is queued.
    stamper: crate::present_time::Stamper,
}

/// Whether a surface must be configured to be `wanted` when it was last set up as `configured`.
fn needs_configure(configured: Option<(u32, u32)>, wanted: (u32, u32)) -> bool {
    configured != Some(wanted)
}

impl std::ops::Deref for Surface {
    type Target = wgpu::Surface<'static>;

    fn deref(&self) -> &Self::Target {
        &self.surface
    }
}

impl std::ops::DerefMut for Surface {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.surface
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.raster.wait();
    }
}

/// A compositor error.
#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    /// The surface creation failed.
    #[error("the surface creation failed: {0}")]
    SurfaceCreationFailed(#[from] wgpu::CreateSurfaceError),
    /// The surface is not compatible.
    #[error("the surface is not compatible")]
    IncompatibleSurface,
    /// No adapter was found for the options requested.
    #[error("no adapter was found for the options requested: {0:?}")]
    NoAdapterFound(String),
    /// No device request succeeded.
    #[error("no device request succeeded: {0:?}")]
    RequestDeviceFailed(Vec<(wgpu::Limits, wgpu::RequestDeviceError)>),
    /// The device could not create its first pipelines, as when a driver runs out of memory
    /// or rejects a shader.
    #[error("the {backend} device could not create its pipelines: {reason}")]
    PipelinesFailed {
        /// The backend of the device.
        backend: wgpu::Backend,
        /// What failed.
        reason: String,
    },
}

impl From<Error> for graphics::Error {
    fn from(error: Error) -> Self {
        Self::GraphicsAdapterNotFound {
            backend: "wgpu",
            reason: error::Reason::RequestFailed(error.to_string()),
        }
    }
}

impl Compositor {
    /// Requests a new [`Compositor`] with the given [`Settings`].
    ///
    /// Returns `None` if no compatible graphics adapter could be found.
    pub async fn request<W: compositor::Window + Clone>(
        settings: Settings,
        compatible_window: Option<W>,
        shell: Shell,
    ) -> Result<Self, Error> {
        #[cfg(all(
            unix,
            any(feature = "wayland", feature = "x11"),
            not(target_vendor = "apple"),
            not(target_os = "redox"),
            not(target_os = "android")
        ))]
        let scanout_ids = compatible_window
            .as_ref()
            .and_then(super::scanout_device_ids);

        #[cfg(not(all(
            unix,
            any(feature = "wayland", feature = "x11"),
            not(target_vendor = "apple"),
            not(target_os = "redox"),
            not(target_os = "android")
        )))]
        let scanout_ids: Option<(u16, u16)> = None;

        // Loading the nvidia icd can spin up the discrete gpu and cost seconds on a hybrid
        // system. Skip it unless something indicates nvidia is actually wanted.
        #[cfg(all(unix, not(target_os = "macos"), not(target_os = "redox")))]
        let disabled_nvidia_icd = if !matches!(scanout_ids, Some((0x10de, _)))
            && std::env::var_os("__NV_PRIME_RENDER_OFFLOAD").is_none_or(|var| var == "0")
            && std::env::var_os("WGPU_ADAPTER_NAME").is_none()
            && std::env::var("WGPU_POWER_PREF").as_deref() != Ok("high")
        {
            #[allow(unsafe_code)]
            unsafe {
                std::env::set_var("VK_LOADER_DRIVERS_DISABLE", "nvidia*");
            }
            true
        } else {
            false
        };
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let early = early::take(&settings);
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let early: Option<(wgpu::Instance, wgpu::Adapter, Option<Ready>)> = None;
        #[cfg(target_os = "android")]
        let mut prepared = early::take_surface();
        #[cfg(not(target_os = "android"))]
        let mut prepared: Option<Prepared> = None;

        let (instance, early_adapter, mut ready) = match early {
            Some((instance, adapter, ready)) => (instance, Some(adapter), ready),
            None => (
                instance_for(
                    settings.backends,
                    compatible_window.as_ref().and_then(Display::of),
                )
                .await,
                None,
                None,
            ),
        };

        // The surface belongs to the early instance and to the engine's device, and to the
        // present mode it was configured for.
        if early_adapter.is_none()
            || ready.is_none()
            || prepared
                .as_ref()
                .is_some_and(|prepared| prepared.present_mode != settings.present_mode)
        {
            prepared = None;
        }

        // The loader has read it by now; leave the environment as we found it.
        #[cfg(all(unix, not(target_os = "macos"), not(target_os = "redox")))]
        if disabled_nvidia_icd {
            #[allow(unsafe_code)]
            unsafe {
                std::env::remove_var("VK_LOADER_DRIVERS_DISABLE");
            }
        }

        log::info!("{settings:#?}");

        // Listing the adapters creates each one, which on Android's GL is a second
        // EGL start-up (over 100 ms on a slow phone), so only when debugging.
        #[cfg(not(target_arch = "wasm32"))]
        if log::log_enabled!(log::Level::Debug) {
            let available_adapters: Vec<_> = instance
                .enumerate_adapters(settings.backends)
                .await
                .iter()
                .map(wgpu::Adapter::get_info)
                .collect();
            log::debug!("Available adapters: {available_adapters:#?}");
        }

        // The window's surface made during its first layout stands in for a new one, which
        // would be a second surface on the same window.
        let prepared_size = prepared.as_ref().map(|prepared| prepared.size);
        let compatible_surface = match prepared.take() {
            Some(prepared) => Some(prepared.surface),
            None => compatible_window
                .clone()
                .and_then(|window| instance.create_surface(window).ok()),
        };

        let adapter_options = wgpu::RequestAdapterOptions {
            power_preference: power_preference(),
            compatible_surface: compatible_surface.as_ref(),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        };

        // Prefer the gpu the compositor scans out from: wgpu ranks the discrete one
        // first, which on a hybrid system pushes every frame across the pci bus.
        #[cfg(all(
            unix,
            any(feature = "wayland", feature = "x11"),
            not(target_vendor = "apple"),
            not(target_os = "redox"),
            not(target_os = "android")
        ))]
        let preferred = match scanout_ids {
            // An explicit preference is the caller overriding us; leave it alone.
            Some((vendor, device)) if std::env::var_os("WGPU_POWER_PREF").is_none() => instance
                .enumerate_adapters(settings.backends)
                .await
                .into_iter()
                .filter(|adapter| {
                    let info = adapter.get_info();
                    info.vendor == u32::from(vendor) && info.device == u32::from(device)
                })
                .find(|adapter| {
                    compatible_surface
                        .as_ref()
                        .is_none_or(|surface| adapter.is_surface_supported(surface))
                }),
            _ => None,
        };

        #[cfg(not(all(
            unix,
            any(feature = "wayland", feature = "x11"),
            not(target_vendor = "apple"),
            not(target_os = "redox"),
            not(target_os = "android")
        )))]
        let preferred: Option<wgpu::Adapter> = None;

        let early_adapter = early_adapter.filter(|adapter| {
            compatible_surface
                .as_ref()
                .is_none_or(|surface| adapter.is_surface_supported(surface))
        });
        // The early engine belongs to the early adapter.
        if early_adapter.is_none() || preferred.is_some() {
            ready = None;
        }

        let adapter = match preferred.or(early_adapter) {
            Some(adapter) => adapter,
            None => {
                let adapter = instance
                    .request_adapter(&adapter_options)
                    .await
                    .map_err(|_error| Error::NoAdapterFound(format!("{adapter_options:?}")))?;

                avoid_known_bad(
                    &instance,
                    adapter,
                    settings.backends,
                    compatible_surface.as_ref(),
                )
                .await
            }
        };

        log::info!("Selected: {:#?}", adapter.get_info());

        let (format, alpha_mode) = compatible_surface
            .as_ref()
            .and_then(|surface| pick_format(&adapter, surface))
            .ok_or(Error::IncompatibleSurface)?;

        log::info!("Selected format: {format:?} with alpha mode: {alpha_mode:?}");

        // The engine built before the window, when it drew to the format this window takes.
        let ready = ready.filter(|ready| ready.format == format);
        let engine_is_early = ready.is_some();
        let engine = match ready {
            Some(ready) => {
                let _ = ready.shell.set(shell);
                ready.engine
            }
            None => open(&adapter, format, settings.antialiasing, shell).await?,
        };

        // A surface configured for another device is of no use to this one.
        let prepared = prepared_size
            .filter(|_| engine_is_early)
            .zip(compatible_surface)
            .map(|(size, surface)| Prepared {
                surface,
                size,
                present_mode: settings.present_mode,
            });

        Ok(Compositor {
            instance,
            adapter,
            format,
            alpha_mode,
            engine,
            settings,
            prepared,
        })
    }
}

impl Compositor {
    /// A surface for `window` on this compositor's instance.
    fn new_surface<W: compositor::Window + Clone>(&self, window: W) -> wgpu::Surface<'static> {
        match self.instance.create_surface(window.clone()) {
            Ok(s) => s,
            Err(e) => {
                // On Wayland, create_surface can fail with a broken pipe
                // during rapid maximize/unmaximize transitions.
                // Retry once after a brief yield, then panic if still failing.
                log::warn!("Surface creation failed: {e}. Retrying...");
                match self.instance.create_surface(window) {
                    Ok(s) => s,
                    Err(e2) => {
                        log::error!("Surface creation retry also failed: {e2}");
                        panic!("Cannot recover from surface creation failure: {e2}");
                    }
                }
            }
        }
    }
}

/// Asks for frames drawn straight into the window on Android's GL, skipping the copy wgpu
/// makes into it there, when `debug.wgpu.gles_direct_present` is `1`. Other backends and
/// platforms ignore it.
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
fn draw_into_window(surface: &wgpu::Surface<'_>) {
    let setting = crate::raster::property(c"debug.wgpu.gles_direct_present");
    if !direct_present_wanted(setting.as_deref()) {
        return;
    }
    // SAFETY: only reads the surface to set a flag its next configure reads.
    if let Some(surface) = unsafe { surface.as_hal::<wgpu::hal::api::Gles>() } {
        surface.set_direct_present(true);
    }
}

/// Direct present is opt-in: the window keeps a vertical flip, which some display engines
/// apply in an extra pass over every frame, slower than wgpu's copy.
#[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
fn direct_present_wanted(setting: Option<&str>) -> bool {
    setting.map(str::trim) == Some("1")
}

#[cfg(not(target_os = "android"))]
fn draw_into_window(_surface: &wgpu::Surface<'_>) {}

/// Whether the last frame drawn straight into the window was shown without the compositor's
/// flip, upside down. wgpu drops that status of a present, so it is asked for here; it stays
/// true until the surface is configured again.
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
fn direct_present_lost(surface: &wgpu::Surface<'_>) -> bool {
    // SAFETY: only reads the surface's state.
    unsafe { surface.as_hal::<wgpu::hal::api::Gles>() }
        .is_some_and(|surface| surface.direct_present_lost())
}

#[cfg(not(target_os = "android"))]
fn direct_present_lost(_surface: &wgpu::Surface<'_>) -> bool {
    false
}

/// An engine made before its window existed, for the format it guessed the window takes.
#[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
#[derive(Clone)]
struct Ready {
    format: wgpu::TextureFormat,
    engine: Engine,
    /// Where the engine's shell sends redraws once the window's own is known.
    shell: Arc<OnceLock<Shell>>,
}

/// Forwards to the window's shell once there is one.
#[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
struct Late(Arc<OnceLock<Shell>>);

impl graphics::shell::Notifier for Late {
    fn tick(&self) {
        if let Some(shell) = self.0.get() {
            shell.tick();
        }
    }

    fn request_redraw(&self) {
        if let Some(shell) = self.0.get() {
            shell.request_redraw();
        }
    }

    fn invalidate_layout(&self) {
        if let Some(shell) = self.0.get() {
            shell.invalidate_layout();
        }
    }
}

/// The bind groups to ask a device for: wgpu's default, which an application's own primitives
/// may count on, or what the adapter has when that is fewer.
pub(crate) fn bind_groups(adapter: &wgpu::Limits) -> u32 {
    wgpu::Limits::default()
        .max_bind_groups
        .min(adapter.max_bind_groups)
}

/// The limits to ask a device for, the first that works, on an adapter with these of its own.
fn device_limits(adapter: wgpu::Limits) -> impl Iterator<Item = wgpu::Limits> {
    let max_bind_groups = bind_groups(&adapter);

    #[cfg(target_arch = "wasm32")]
    let limits = [wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter)];

    #[cfg(not(target_arch = "wasm32"))]
    let limits = [
        wgpu::Limits::default().using_resolution(adapter.clone()),
        wgpu::Limits::downlevel_defaults().using_resolution(adapter),
    ];

    limits.into_iter().map(move |limits| wgpu::Limits {
        max_bind_groups,
        max_non_sampler_bindings: 2048,
        ..limits
    })
}

/// Opens a device on `adapter` and builds the engine's pipelines for `format`.
async fn open(
    adapter: &wgpu::Adapter,
    format: wgpu::TextureFormat,
    antialiasing: Option<graphics::Antialiasing>,
    shell: Shell,
) -> Result<Engine, Error> {
    // Request SHADER_F16 only if the adapter supports it (e.g., not available in WebGL2)
    let mut required_features = if adapter.features().contains(wgpu::Features::SHADER_F16) {
        wgpu::Features::SHADER_F16
    } else {
        wgpu::Features::empty()
    };

    // Enable 16-bit normalized texture formats for 10-bit HDR video (P010)
    if adapter
        .features()
        .contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM)
    {
        required_features |= wgpu::Features::TEXTURE_FORMAT_16BIT_NORM;
    }

    required_features |= crate::pipeline_cache::feature(adapter);
    required_features |= crate::profile::features(adapter);

    let mut errors = Vec::new();

    for required_limits in device_limits(adapter.limits()) {
        let result = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("iced_wgpu::window::compositor device descriptor"),
                required_features,
                required_limits: required_limits.clone(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                trace: wgpu::Trace::Off,
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                default_queue: wgpu::QueueDescriptor::default(),
            })
            .await;

        match result {
            Ok((device, queue)) => {
                // Some drivers only fail once the pipelines are built: out of memory on
                // old PowerVR Vulkan, or a shader the GLES compiler rejects.
                let scopes = [
                    wgpu::ErrorFilter::OutOfMemory,
                    wgpu::ErrorFilter::Validation,
                    wgpu::ErrorFilter::Internal,
                ]
                .map(|filter| device.push_error_scope(filter));

                crate::pipeline_cache::open(adapter, &device).await;

                let engine = crate::debug::trace::with("iced_wgpu engine", || {
                    Engine::new(adapter, device, queue, format, antialiasing, shell)
                });

                let mut failures = Vec::new();

                for scope in scopes.into_iter().rev() {
                    if let Some(error) = scope.pop().await {
                        failures.push(error.to_string());
                    }
                }

                if engine.health().is_lost() {
                    failures.push(String::from("device lost"));
                }

                if !failures.is_empty() {
                    return Err(Error::PipelinesFailed {
                        backend: adapter.get_info().backend,
                        reason: failures.join("; "),
                    });
                }

                crate::pipeline_cache::save(&engine.device);

                return Ok(engine);
            }
            Err(error) => {
                errors.push((required_limits, error));
            }
        }
    }

    Err(Error::RequestDeviceFailed(errors))
}

/// The instance to pick an adapter from.
///
/// On Android, a Vulkan surface on a window keeps GL from drawing to it, so an instance with
/// both cannot move from a Vulkan driver known to fail to GL. Vulkan is tried on its own first.
async fn instance_for(backends: wgpu::Backends, display: Option<Display>) -> wgpu::Instance {
    #[cfg(target_os = "android")]
    if backends.contains(wgpu::Backends::VULKAN)
        && backends != wgpu::Backends::VULKAN
        && std::env::var_os("WGPU_BACKEND").is_none()
    {
        // Starting a Vulkan driver to learn again that it fails costs every launch tens of ms.
        let remembered = crate::graphics::disk_cache::directory().map(known_bad_vulkan::file);

        if remembered.as_deref().is_some_and(known_bad_vulkan::read) {
            return new_instance(backends.difference(wgpu::Backends::VULKAN), display).await;
        }

        let vulkan = new_instance(wgpu::Backends::VULKAN, display).await;
        let options = wgpu::RequestAdapterOptions {
            power_preference: power_preference(),
            compatible_surface: None,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        };

        if let Ok(adapter) = vulkan.request_adapter(&options).await {
            let info = adapter.get_info();

            if !known_bad(&info) {
                return vulkan;
            }

            log::warn!("{} on Vulkan is known to fail; drawing with GL", info.name);

            if let Some(file) = remembered {
                known_bad_vulkan::write(&file, &info);
            }

            return new_instance(backends.difference(wgpu::Backends::VULKAN), display).await;
        }
    }

    new_instance(backends, display).await
}

async fn new_instance(backends: wgpu::Backends, display: Option<Display>) -> wgpu::Instance {
    let descriptor = match display {
        Some(display) => wgpu::InstanceDescriptor::new_with_display_handle(Box::new(display)),
        None => wgpu::InstanceDescriptor::new_without_display_handle(),
    };

    wgpu::util::new_instance_with_webgpu_detection(wgpu::InstanceDescriptor {
        backends,
        flags: if cfg!(feature = "strict-assertions") {
            wgpu::InstanceFlags::debugging()
        } else {
            wgpu::InstanceFlags::empty()
        },
        ..descriptor
    })
    .await
}

/// The display of the window the compositor starts with. EGL needs it to start on Wayland.
#[derive(Debug, Clone, Copy)]
struct Display(wgpu::rwh::RawDisplayHandle);

impl Display {
    fn of(window: &impl compositor::Window) -> Option<Self> {
        window
            .display_handle()
            .ok()
            .map(|handle| Self(handle.as_raw()))
    }
}

// SAFETY: the handle is only read, and the display it names outlives the event loop's windows
// and every compositor made for them.
#[allow(unsafe_code)]
unsafe impl Send for Display {}
#[allow(unsafe_code)]
unsafe impl Sync for Display {}

impl wgpu::rwh::HasDisplayHandle for Display {
    fn display_handle(&self) -> Result<wgpu::rwh::DisplayHandle<'_>, wgpu::rwh::HandleError> {
        // SAFETY: see above.
        #[allow(unsafe_code)]
        Ok(unsafe { wgpu::rwh::DisplayHandle::borrow_raw(self.0) })
    }
}

/// Whether `info` names a driver known to fail with iced's pipelines.
///
/// Like Flutter's Impeller, Vulkan on PowerVR GPUs older than the CXT series: building a
/// pipeline runs out of memory there, which loses the device.
fn known_bad(info: &wgpu::AdapterInfo) -> bool {
    info.backend == wgpu::Backend::Vulkan && known_bad_on_vulkan(info.vendor, &info.name)
}

fn known_bad_on_vulkan(vendor: u32, name: &str) -> bool {
    const IMAGINATION: u32 = 0x1010;

    vendor == IMAGINATION && !["CXT", "DXT"].iter().any(|series| name.contains(series))
}

/// The Vulkan adapter found known to fail, kept in the cache directory so later launches go
/// straight to GL. Its vendor and name are checked against [`known_bad_on_vulkan`] again on every
/// read, so a change to that list takes effect. Any rule beyond vendor and name (a driver version,
/// say) must also be saved in the file, or the cache would skip it.
#[cfg(any(test, target_os = "android"))]
mod known_bad_vulkan {
    use std::path::{Path, PathBuf};

    pub fn file(directory: &Path) -> PathBuf {
        directory.join("iced_wgpu-known-bad-vulkan.txt")
    }

    /// Whether `file` names an adapter that is still known to fail.
    pub fn read(file: &Path) -> bool {
        let Ok(text) = std::fs::read_to_string(file) else {
            return false;
        };
        let Some((vendor, name)) = text.split_once(' ') else {
            return false;
        };

        u32::from_str_radix(vendor, 16)
            .is_ok_and(|vendor| super::known_bad_on_vulkan(vendor, name.trim_end()))
    }

    pub fn write(file: &Path, info: &wgpu::AdapterInfo) {
        if let Err(error) = std::fs::write(file, format!("{:x} {}\n", info.vendor, info.name)) {
            log::warn!("Remembering the Vulkan adapter known to fail: {error}");
        }
    }
}

/// `adapter`, or the first adapter of another of the `backends` that can draw to `surface`
/// when its driver is known to fail. Backends named in `WGPU_BACKEND` are taken as asked.
async fn avoid_known_bad(
    instance: &wgpu::Instance,
    adapter: wgpu::Adapter,
    backends: wgpu::Backends,
    surface: Option<&wgpu::Surface<'_>>,
) -> wgpu::Adapter {
    let info = adapter.get_info();

    if !known_bad(&info) || std::env::var_os("WGPU_BACKEND").is_some() {
        return adapter;
    }

    let others = backends.difference(wgpu::Backends::from(info.backend));

    if others.is_empty() {
        return adapter;
    }

    let other = instance
        .enumerate_adapters(others)
        .await
        .into_iter()
        .find(|other| surface.is_none_or(|surface| other.is_surface_supported(surface)));

    match other {
        Some(other) => {
            log::warn!(
                "{} on {:?} is known to fail; drawing with {:?} instead",
                info.name,
                info.backend,
                other.get_info().backend
            );
            other
        }
        None => adapter,
    }
}

fn power_preference() -> wgpu::PowerPreference {
    wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::HighPerformance)
}

/// The instance, adapter and engine, set up on a thread before the first window exists: Android
/// takes a while to hand the app its window, and the GL driver as long again to start and to
/// build the pipelines. Once the window is there, its surface is made on a thread too, while
/// the first interface is laid out.
///
/// On iOS the same overlaps Metal's start and the pipelines with UIKit's launch; the surface
/// stays on the main thread, which Core Animation requires.
#[cfg(any(target_os = "android", target_os = "ios"))]
mod early {
    use std::pin::pin;
    use std::sync::{Condvar, Mutex};
    use std::task::{Context, Poll, Waker};
    #[cfg(target_os = "android")]
    use std::thread::JoinHandle;

    #[cfg(target_os = "android")]
    use super::Prepared;
    use super::{Arc, Late, OnceLock, Ready, Settings, Shell};
    #[cfg(target_os = "android")]
    use crate::graphics::compositor::Window;

    type Gpu = (wgpu::Instance, wgpu::Adapter, Option<Ready>);

    /// Where the early thread leaves what it made, for the window's setup and its surface
    /// thread to both read.
    struct Slot {
        gpu: Mutex<Option<Option<Gpu>>>,
        done: Condvar,
    }

    impl Slot {
        fn finish(&self, gpu: Option<Gpu>) {
            if let Ok(mut slot) = self.gpu.lock() {
                *slot = Some(gpu);
            }
            self.done.notify_all();
        }

        fn wait(&self) -> Option<Gpu> {
            let mut slot = self.gpu.lock().ok()?;
            loop {
                if let Some(gpu) = slot.as_ref() {
                    return gpu.clone();
                }
                slot = self.done.wait(slot).ok()?;
            }
        }
    }

    static EARLY: Mutex<Option<(Settings, Arc<Slot>)>> = Mutex::new(None);
    #[cfg(target_os = "android")]
    static SURFACE: Mutex<Option<JoinHandle<Option<Prepared>>>> = Mutex::new(None);

    pub fn start(settings: Settings) {
        let Ok(mut early) = EARLY.lock() else {
            return;
        };
        if early.is_some() {
            return;
        }
        let slot = Arc::new(Slot {
            gpu: Mutex::new(None),
            done: Condvar::new(),
        });
        let thread = std::thread::Builder::new()
            .name(String::from("iced_wgpu early"))
            .spawn({
                let slot = Arc::clone(&slot);

                move || {
                    // A thread that dies leaves its waiters with nothing, not waiting.
                    let gpu = std::panic::catch_unwind(|| make(settings)).ok().flatten();
                    slot.finish(gpu);
                }
            });
        if thread.is_ok() {
            *early = Some((settings, slot));
        }
    }

    fn make(settings: Settings) -> Option<Gpu> {
        let _thread = crate::debug::trace::section("iced_wgpu early");
        let instance = crate::debug::trace::with("wgpu instance", || {
            ready(super::instance_for(settings.backends, None))
        })?;
        let options = wgpu::RequestAdapterOptions {
            power_preference: super::power_preference(),
            compatible_surface: None,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        };
        let adapter = crate::debug::trace::with("wgpu adapter", || {
            ready(instance.request_adapter(&options))
                .and_then(Result::ok)
                .and_then(|adapter| {
                    ready(super::avoid_known_bad(
                        &instance,
                        adapter,
                        settings.backends,
                        None,
                    ))
                })
        })?;
        // The format a window surface is picked in (RGBA on Android, BGRA on Metal), which a
        // window checks before it takes the engine.
        let format = match (
            cfg!(target_os = "ios"),
            crate::graphics::color::GAMMA_CORRECTION,
        ) {
            (false, true) => wgpu::TextureFormat::Rgba8UnormSrgb,
            (false, false) => wgpu::TextureFormat::Rgba8Unorm,
            (true, true) => wgpu::TextureFormat::Bgra8UnormSrgb,
            (true, false) => wgpu::TextureFormat::Bgra8Unorm,
        };
        let shell = Arc::new(OnceLock::new());
        let engine = ready(super::open(
            &adapter,
            format,
            settings.antialiasing,
            Shell::new(Late(Arc::clone(&shell))),
        ))
        .and_then(Result::ok)
        .map(|engine| {
            let warm = engine.clone();
            let _ = std::thread::Builder::new()
                .name(String::from("iced_wgpu warm"))
                .spawn(move || crate::debug::trace::with("iced_wgpu warm", || warm.warm_up()));

            Ready {
                format,
                engine,
                shell,
            }
        });
        Some((instance, adapter, engine))
    }

    /// The early instance, adapter and engine, when they were made for these `settings`.
    pub fn take(settings: &Settings) -> Option<Gpu> {
        let (started, slot) = EARLY.lock().ok()?.take()?;
        let gpu = crate::debug::trace::with("wait for early GPU", || slot.wait())?;
        (started.backends == settings.backends && started.antialiasing == settings.antialiasing)
            .then_some(gpu)
    }

    /// Starts making and configuring `window`'s surface once the early device is ready, while
    /// the caller lays out the window's first interface. Not for a window that has none.
    #[cfg(target_os = "android")]
    pub fn prepare_surface<W: Window + Clone>(window: W, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        let Ok(mut surface) = SURFACE.lock() else {
            return;
        };
        if surface.is_some() {
            return;
        }
        let Some((settings, slot)) = EARLY
            .lock()
            .ok()
            .and_then(|early| early.as_ref().map(|(s, slot)| (*s, Arc::clone(slot))))
        else {
            return;
        };

        *surface = std::thread::Builder::new()
            .name(String::from("iced_wgpu surface"))
            .spawn(move || {
                let _thread = crate::debug::trace::section("iced_wgpu surface");
                let (instance, adapter, ready) = slot.wait()?;
                let ready = ready?;
                let surface = instance.create_surface(window).ok()?;
                let (format, alpha_mode) = super::pick_format(&adapter, &surface)?;

                // The engine draws to its own format, which the window has to take.
                if format != ready.format {
                    return None;
                }

                let config = super::surface_configuration(
                    &adapter,
                    &ready.engine.device,
                    &surface,
                    format,
                    alpha_mode,
                    settings.present_mode,
                    (width, height),
                );
                super::draw_into_window(&surface);
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    surface.configure(&ready.engine.device, &config);
                }))
                .ok()?;

                Some(Prepared {
                    surface,
                    size: (width, height),
                    present_mode: settings.present_mode,
                })
            })
            .ok();
    }

    /// The surface [`prepare_surface`] made, once it is done.
    #[cfg(target_os = "android")]
    pub fn take_surface() -> Option<Prepared> {
        let thread = SURFACE.lock().ok()?.take()?;
        crate::debug::trace::with("wait for surface", || thread.join())
            .ok()
            .flatten()
    }

    /// Native wgpu resolves these futures at once; anything else is left to the window.
    fn ready<F: Future>(future: F) -> Option<F::Output> {
        match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(output) => Some(output),
            Poll::Pending => None,
        }
    }
}

/// Creates a [`Compositor`] with the given [`Settings`] and window.
pub async fn new<W: compositor::Window + Clone>(
    settings: Settings,
    compatible_window: W,
    shell: Shell,
) -> Result<Compositor, Error> {
    Compositor::request(settings, Some(compatible_window), shell).await
}

/// Reports a lost device: on Android to the window loop, which draws on with a new
/// compositor, since nothing starts an app that exits again. Elsewhere the app exits for
/// the session to restart it.
fn lost(health: &crate::Health) -> Result<(), compositor::SurfaceError> {
    if cfg!(target_os = "android") {
        if health.is_lost() {
            return Err(compositor::SurfaceError::Lost);
        }
    } else {
        health.exit_if_lost();
    }

    Ok(())
}

/// Presents the given primitives with the given [`Compositor`].
pub fn present(
    renderer: &mut Renderer,
    surface: &mut wgpu::Surface<'static>,
    viewport: &Viewport,
    background_color: Color,
    on_pre_present: impl FnOnce(),
) -> Result<(), compositor::SurfaceError> {
    present_and_tell(
        renderer,
        surface,
        viewport,
        background_color,
        on_pre_present,
        None,
        None,
    )
}

/// Presents as [`present`] does, and calls `queued` once the frame is queued for the display.
fn present_and_tell(
    renderer: &mut Renderer,
    surface: &mut wgpu::Surface<'static>,
    viewport: &Viewport,
    background_color: Color,
    on_pre_present: impl FnOnce(),
    queued: Option<compositor::FrameQueued>,
    stamper: Option<&crate::present_time::Stamper>,
) -> Result<(), compositor::SurfaceError> {
    let health = std::sync::Arc::clone(renderer.health());
    lost(&health)?;

    // The frame in flight goes first: a GL surface has one texture, and our writes to the
    // queue would otherwise go out with it.
    let raster = std::sync::Arc::clone(&renderer.engine.raster);
    let wait_start = crate::core::time::Instant::now();
    crate::debug::trace::frame::with_section("raster wait", || raster.wait());
    let waited = wait_start.elapsed();

    match raster.take_failure() {
        Some(crate::raster::Failure::OutOfMemory) => {
            renderer.release_memory();
            return Err(compositor::SurfaceError::OutOfMemory);
        }
        Some(crate::raster::Failure::Panicked) => {
            return Err(compositor::SurfaceError::Panicked);
        }
        None => {}
    }

    let out_of_memory = health.out_of_memory_count();
    let ran_out = || health.out_of_memory_count() != out_of_memory;

    // Wrap the entire present flow in catch_unwind to handle Wayland
    // broken pipe panics (EPIPE / os error 32) that surface operations
    // can trigger during rapid maximize/unmaximize transitions.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let acquire_start = crate::core::time::Instant::now();
        let acquired = {
            let _acquire = crate::debug::trace::frame::section("acquire");
            surface.get_current_texture()
        };
        crate::graphics::frame_stats::set(0, waited + acquire_start.elapsed());
        match acquired {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                let view = &frame
                    .texture
                    .create_view(&wgpu::TextureViewDescriptor::default());
                let record_start = crate::core::time::Instant::now();

                if raster.running() {
                    let commands = {
                        let _encode = crate::debug::trace::frame::section("encode");
                        renderer.encode(Some(background_color), view, &frame.texture, viewport)
                    };

                    crate::graphics::frame_stats::set(1, record_start.elapsed());

                    if ran_out() {
                        return Err(compositor::SurfaceError::OutOfMemory);
                    }

                    on_pre_present();

                    if let Some(stamper) = stamper {
                        stamper.stamp(surface, &renderer.engine.device);
                    }

                    let frame = crate::raster::Frame {
                        queue: renderer.engine.queue.clone(),
                        commands,
                        texture: frame,
                        health: std::sync::Arc::clone(&health),
                        queued,
                    };

                    return match raster.submit(frame) {
                        Ok(()) => Ok(()),
                        Err(frame) => match crate::raster::present(frame) {
                            Some(crate::raster::Failure::OutOfMemory) => {
                                Err(compositor::SurfaceError::OutOfMemory)
                            }
                            Some(crate::raster::Failure::Panicked) => {
                                Err(compositor::SurfaceError::Panicked)
                            }
                            None if direct_present_lost(surface) => {
                                Err(compositor::SurfaceError::Outdated)
                            }
                            None => Ok(()),
                        },
                    };
                }

                // Use present_with_texture to enable backdrop blur effects
                let encode = crate::debug::trace::frame::section("encode and submit");
                let _submission = renderer.present_with_texture(
                    Some(background_color),
                    frame.texture.format(),
                    view,
                    &frame.texture,
                    viewport,
                );

                crate::graphics::frame_stats::set(1, record_start.elapsed());
                drop(encode);

                // Part of this frame failed to allocate. Dropping it unpresented
                // keeps the last good frame on screen.
                if ran_out() {
                    return Err(compositor::SurfaceError::OutOfMemory);
                }

                // Present the frame
                on_pre_present();

                if let Some(stamper) = stamper {
                    stamper.stamp(surface, &renderer.engine.device);
                }

                let swap_start = crate::core::time::Instant::now();
                crate::raster::queue_then_tell(
                    || {
                        let _present = crate::debug::trace::frame::section("queue present");
                        renderer.engine.queue.present(frame);
                    },
                    queued,
                );
                crate::graphics::frame_stats::set(2, swap_start.elapsed());
                renderer.open_image_uploads();
                let _warming = renderer.engine.presented();

                // Started only now, so the first frame waits for no thread.
                if crate::raster::enabled() {
                    raster.start();
                }

                // Configured again and redrawn at once, not at the next event. A frame the
                // raster thread presents is caught by the next acquire.
                if direct_present_lost(surface) {
                    return Err(compositor::SurfaceError::Outdated);
                }

                Ok(())
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                Err(compositor::SurfaceError::Timeout)
            }
            wgpu::CurrentSurfaceTexture::Outdated => Err(compositor::SurfaceError::Outdated),
            wgpu::CurrentSurfaceTexture::Lost => Err(compositor::SurfaceError::Lost),
            wgpu::CurrentSurfaceTexture::Validation => Err(compositor::SurfaceError::Other),
        }
    }));

    lost(&health)?;

    // Also catches an acquire that ran out, which wgpu then reports as `Other`.
    if ran_out() {
        renderer.release_memory();
        return Err(compositor::SurfaceError::OutOfMemory);
    }

    match result {
        Ok(inner) => inner,
        Err(e) => {
            let msg = if let Some(s) = e.downcast_ref::<String>() {
                s.clone()
            } else if let Some(s) = e.downcast_ref::<&str>() {
                s.to_string()
            } else {
                "unknown panic".to_string()
            };
            // Not Lost, which recreates the surface instead of reconfiguring it.
            // Recreating the surface on Wayland can trigger a fatal protocol
            // error ("surface already has a syncobj_surface") when the
            // underlying surface is still valid.
            log::error!("Present panicked: {msg}");
            Err(compositor::SurfaceError::Panicked)
        }
    }
}

impl graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    fn prepare(_settings: graphics::Settings) {
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            let mut settings = Settings::from(_settings);
            if let Some(backends) = wgpu::Backends::from_env() {
                settings.backends = backends;
            }
            early::start(settings);
        }
    }

    fn prepare_surface(_window: impl compositor::Window + Clone, _width: u32, _height: u32) {
        #[cfg(target_os = "android")]
        early::prepare_surface(_window, _width, _height);
    }

    async fn with_backend(
        settings: graphics::Settings,
        _display: impl compositor::Display,
        compatible_window: impl compositor::Window + Clone,
        shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, graphics::Error> {
        match backend {
            None | Some("wgpu") => {
                let mut settings = Settings::from(settings);

                if let Some(backends) = wgpu::Backends::from_env() {
                    settings.backends = backends;
                }

                if let Some(present_mode) = settings::present_mode_from_env() {
                    settings.present_mode = present_mode;
                }

                // A backend that lost a device gives way to the others, when there are any.
                #[cfg(target_os = "android")]
                {
                    let usable = settings.backends.difference(crate::health::lost_backends());
                    if !usable.is_empty() {
                        settings.backends = usable;
                    }
                }

                // A backend that cannot draw gives way to the next one, and the last
                // error to a software renderer, when there is one.
                loop {
                    match new(settings, compatible_window.clone(), shell.clone()).await {
                        Err(Error::PipelinesFailed { backend, reason })
                            if settings.backends != wgpu::Backends::from(backend) =>
                        {
                            log::warn!("{backend} cannot draw ({reason}), trying another backend");
                            settings.backends.remove(backend.into());
                        }
                        result => return Ok(result?),
                    }
                }
            }
            Some(backend) => Err(graphics::Error::GraphicsAdapterNotFound {
                backend: "wgpu",
                reason: error::Reason::DidNotMatch {
                    preferred_backend: backend.to_owned(),
                },
            }),
        }
    }

    fn create_renderer(&self) -> Self::Renderer {
        let _section = crate::debug::trace::section("create renderer");
        let renderer = Renderer::new(
            self.engine.clone(),
            self.settings.default_font,
            self.settings.default_text_size,
        );

        // Its first frame draws sooner when the image worker's uploads don't take the GL
        // context meanwhile; `present` lets them go once that frame is on screen.
        renderer.hold_image_uploads();
        renderer
    }

    fn create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        // The surface made while the window's first interface was laid out, at the size the
        // window has now, is already configured.
        let prepared = self
            .prepared
            .take()
            .filter(|prepared| prepared.size == (width, height));

        let (surface, configured) = match prepared {
            Some(prepared) => (prepared.surface, Some(prepared.size)),
            None => (self.new_surface(window), None),
        };

        let mut surface = Surface {
            surface,
            raster: std::sync::Arc::clone(&self.engine.raster),
            configured,
            stamper: crate::present_time::Stamper::default(),
        };

        if width > 0 && height > 0 {
            self.configure_surface(&mut surface, width, height);
        }

        surface
    }

    fn configure_surface(&mut self, surface: &mut Self::Surface, width: u32, height: u32) {
        // Configuring a surface as it already is costs the main thread milliseconds on a phone.
        if !needs_configure(surface.configured, (width, height)) {
            return;
        }

        // A resize must not reconfigure the surface under the frame being presented.
        surface.raster.wait();

        let config = surface_configuration(
            &self.adapter,
            &self.engine.device,
            surface,
            self.format,
            self.alpha_mode,
            self.settings.present_mode,
            (width, height),
        );

        // Wrap surface.configure in catch_unwind to handle Wayland broken pipe
        // errors (EPIPE / os error 32) that can occur during rapid window
        // resize or maximize/unmaximize transitions.
        draw_into_window(surface);
        let device = &self.engine.device;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            surface.configure(device, &config);
        }));

        if let Err(e) = result {
            let msg = if let Some(s) = e.downcast_ref::<String>() {
                s.clone()
            } else if let Some(s) = e.downcast_ref::<&str>() {
                s.to_string()
            } else {
                "unknown panic".to_string()
            };
            log::error!("Surface configure failed (will retry next frame): {msg}");
        } else {
            surface.configured = Some((width, height));
        }
    }

    fn information(&self) -> compositor::Information {
        let information = self.adapter.get_info();

        compositor::Information {
            adapter: information.name,
            backend: format!("{:?}", information.backend),
        }
    }

    fn is_lost(&self) -> bool {
        self.engine.health().is_lost()
    }

    fn on_frame_queued(&mut self, surface: &mut Self::Surface, queued: compositor::FrameQueued) {
        surface.stamper.set_queued(queued);
    }

    fn on_frame_timelines(
        &mut self,
        surface: &mut Self::Surface,
        timelines: compositor::TimelineSource,
        skip: compositor::SkipVsync,
    ) {
        surface.stamper.set_timelines(timelines, skip);
    }

    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        let queued = surface.stamper.queued();
        let result = present_and_tell(
            renderer,
            &mut surface.surface,
            viewport,
            background_color,
            on_pre_present,
            queued,
            Some(&surface.stamper),
        );

        // An outdated or lost surface is configured again at the size it has.
        if result.is_err() {
            surface.configured = None;
            // It may have been drawn and never submitted.
            renderer.forget_frame();
        }

        result
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        renderer.screenshot(viewport, background_color)
    }
}

/// How a window surface is configured at `size`.
fn surface_configuration(
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
    surface: &wgpu::Surface<'static>,
    format: wgpu::TextureFormat,
    alpha_mode: wgpu::CompositeAlphaMode,
    present_mode: wgpu::PresentMode,
    (width, height): (u32, u32),
) -> wgpu::SurfaceConfiguration {
    // Always need RENDER_ATTACHMENT; request COPY_SRC for backdrop blur only if supported
    let mut usage = wgpu::TextureUsages::RENDER_ATTACHMENT;

    #[cfg(not(target_arch = "wasm32"))]
    {
        let caps = surface.get_capabilities(adapter);
        if caps.usages.contains(wgpu::TextureUsages::COPY_SRC) {
            usage |= wgpu::TextureUsages::COPY_SRC;
        } else {
            log::debug!("Surface does not support COPY_SRC; backdrop blur is drawn offscreen");
        }
        // Frames are then drawn apart and copied in, redrawing only what changed. Not on
        // phones, whose tiled GPUs pay for every copy of the frame and draw small windows.
        if !cfg!(any(target_os = "android", target_os = "ios"))
            && caps.usages.contains(wgpu::TextureUsages::COPY_DST)
        {
            usage |= wgpu::TextureUsages::COPY_DST;
        }
    }

    #[cfg(target_arch = "wasm32")]
    let _ = (adapter, surface);

    wgpu::SurfaceConfiguration {
        usage,
        format,
        present_mode,
        width,
        height,
        alpha_mode,
        view_formats: vec![],
        desired_maximum_frame_latency: crate::present_time::frame_latency(
            device,
            surface,
            MAX_FRAME_LATENCY,
        ),
        color_space: wgpu::SurfaceColorSpace::Auto,
    }
}

/// The format and alpha mode a window surface is drawn in, when it supports any.
fn pick_format(
    adapter: &wgpu::Adapter,
    surface: &wgpu::Surface<'static>,
) -> Option<(wgpu::TextureFormat, wgpu::CompositeAlphaMode)> {
    let capabilities = surface.get_capabilities(adapter);

    let formats = capabilities.formats.iter().copied();

    log::info!("Available formats: {formats:#?}");

    const BLACKLIST: &[wgpu::TextureFormat] = &[
        wgpu::TextureFormat::Rgb10a2Unorm,
        wgpu::TextureFormat::Rgb10a2Uint,
    ];

    let formats = formats.filter(|format| {
        format.required_features() == wgpu::Features::empty() && !BLACKLIST.contains(format)
    });

    let formats_vec: Vec<_> = formats.collect();

    log::info!("Filtered formats (no special features): {formats_vec:#?}");

    // TODO: Explore how to make this better on AMD
    // Prefer 8-bit sRGB formats over 10-bit HDR for better alpha blending compatibility
    // especially on AMD GPUs where Rgb10a2Unorm can cause visual artifacts
    let format = if color::GAMMA_CORRECTION {
        // First try 8-bit sRGB formats explicitly
        formats_vec
            .iter()
            .copied()
            .find(|f| {
                matches!(
                    f,
                    wgpu::TextureFormat::Bgra8UnormSrgb | wgpu::TextureFormat::Rgba8UnormSrgb
                )
            })
            .or_else(|| {
                // Fall back to any sRGB format
                formats_vec
                    .iter()
                    .copied()
                    .find(wgpu::TextureFormat::has_srgb_suffix)
            })
    } else {
        // For non-gamma-corrected, prefer 8-bit over 10-bit
        formats_vec
            .iter()
            .copied()
            .find(|f| {
                matches!(
                    f,
                    wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
                )
            })
            .or_else(|| {
                formats_vec
                    .iter()
                    .copied()
                    .find(wgpu::TextureFormat::has_srgb_suffix)
            })
    };

    let format = format.or_else(|| {
        log::warn!("No format found!");

        capabilities.formats.first().copied()
    });

    let alpha_modes = capabilities.alpha_modes;

    log::info!("Available alpha modes: {alpha_modes:#?}");

    let preferred_alpha = if alpha_modes.contains(&wgpu::CompositeAlphaMode::PreMultiplied) {
        wgpu::CompositeAlphaMode::PreMultiplied
    } else if cfg!(target_os = "ios")
        && alpha_modes.contains(&wgpu::CompositeAlphaMode::PostMultiplied)
    {
        // Metal's only see-through mode, so native layers under
        // iced's (video, say) can show. Core Animation still
        // reads the pixels as premultiplied.
        wgpu::CompositeAlphaMode::PostMultiplied
    } else {
        wgpu::CompositeAlphaMode::Auto
    };

    format.zip(Some(preferred_alpha))
}

#[cfg(test)]
mod tests {
    use super::{device_limits, direct_present_wanted, needs_configure};

    #[test]
    fn frames_are_copied_into_the_window_unless_direct_present_is_asked_for() {
        assert!(!direct_present_wanted(None));
        assert!(!direct_present_wanted(Some("")));
        assert!(!direct_present_wanted(Some("0")));
        assert!(direct_present_wanted(Some("1")));
        assert!(direct_present_wanted(Some(" 1\n")));
    }

    #[test]
    fn a_surface_is_configured_once_for_a_size() {
        assert!(needs_configure(None, (1080, 2400)));
        assert!(!needs_configure(Some((1080, 2400)), (1080, 2400)));
    }

    #[test]
    fn a_new_size_configures_the_surface_again() {
        assert!(needs_configure(Some((1080, 2400)), (1080, 2200)));
        assert!(needs_configure(Some((1080, 2400)), (2400, 1080)));
    }

    #[test]
    fn every_device_draws_to_the_largest_surface_of_its_adapter() {
        // A phone's GL driver, short of the default limits.
        let phone = wgpu::Limits {
            max_texture_dimension_2d: 4096,
            ..wgpu::Limits::downlevel_defaults()
        };

        for limits in device_limits(phone) {
            assert_eq!(limits.max_texture_dimension_2d, 4096);
        }
    }

    #[test]
    fn every_device_has_the_bind_groups_of_its_adapter_up_to_the_default() {
        for (adapter, device) in [(2, 2), (4, 4), (8, 4)] {
            let adapter = wgpu::Limits {
                max_bind_groups: adapter,
                ..wgpu::Limits::default()
            };

            for limits in device_limits(adapter) {
                assert_eq!(limits.max_bind_groups, device);
            }
        }
    }
}

#[cfg(test)]
mod driver_tests {
    use super::known_bad;

    fn adapter(name: &str, vendor: u32, backend: wgpu::Backend) -> wgpu::AdapterInfo {
        wgpu::AdapterInfo {
            name: name.to_owned(),
            vendor,
            device: 0,
            device_type: wgpu::DeviceType::IntegratedGpu,
            device_pci_bus_id: String::new(),
            driver: String::new(),
            driver_info: String::new(),
            backend,
            subgroup_min_size: 0,
            subgroup_max_size: 0,
            transient_saves_memory: Some(false),
            limit_bucket: None,
        }
    }

    #[test]
    fn old_powervr_vulkan_is_known_bad() {
        assert!(known_bad(&adapter(
            "PowerVR Rogue GE8320",
            0x1010,
            wgpu::Backend::Vulkan
        )));
        assert!(known_bad(&adapter(
            "PowerVR B-Series BXM-8-256",
            0x1010,
            wgpu::Backend::Vulkan
        )));
    }

    #[test]
    fn newer_powervr_and_other_backends_are_not() {
        assert!(!known_bad(&adapter(
            "PowerVR D-Series DXT-48-1536",
            0x1010,
            wgpu::Backend::Vulkan
        )));
        assert!(!known_bad(&adapter(
            "PowerVR Rogue GE8320",
            0x1010,
            wgpu::Backend::Gl
        )));
        assert!(!known_bad(&adapter(
            "Mali-G57",
            0x13B5,
            wgpu::Backend::Vulkan
        )));
    }

    #[test]
    fn a_vulkan_adapter_known_to_fail_is_remembered() {
        use super::known_bad_vulkan::{file, read, write};

        let directory =
            std::env::temp_dir().join(format!("iced-known-bad-vulkan-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("create a test directory");
        let file = file(&directory);

        assert!(!read(&file), "nothing remembered yet");

        write(
            &file,
            &adapter("PowerVR Rogue GE8320", 0x1010, wgpu::Backend::Vulkan),
        );
        assert!(read(&file));

        // A later list that no longer names the adapter probes Vulkan again.
        write(
            &file,
            &adapter(
                "PowerVR D-Series DXT-48-1536",
                0x1010,
                wgpu::Backend::Vulkan,
            ),
        );
        assert!(!read(&file));

        std::fs::write(&file, "not a vendor").expect("write the file");
        assert!(!read(&file));

        std::fs::remove_dir_all(&directory).expect("remove the test directory");
    }
}
