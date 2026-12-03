//! The raster thread: it submits each encoded window frame and presents it, so the thread
//! that runs the program can build the next frame meanwhile, as Flutter's raster thread does.
//!
//! At most one frame is in flight. Every GPU call of the program's thread waits for it first
//! ([`Raster::wait`]), so a frame's queue writes can never be flushed by the previous frame's
//! submit, a GL surface's single texture is never acquired twice, and input never waits
//! behind more than one frame.
use crate::health::Health;

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

/// A window frame encoded on the program's thread.
pub(crate) struct Frame {
    pub queue: wgpu::Queue,
    pub commands: wgpu::CommandBuffer,
    pub texture: wgpu::SurfaceTexture,
    pub health: Arc<Health>,
}

/// Why the raster thread dropped a frame, for the next present to report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    /// Part of the frame failed to allocate; it was dropped to keep the last good one on screen.
    OutOfMemory,
    /// Presenting panicked, as on a Wayland broken pipe; the surface needs configuring again.
    Outdated,
}

#[derive(Default)]
struct State {
    busy: bool,
    failure: Option<Failure>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    idle: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The raster thread of an engine, started by its first frame.
#[derive(Default)]
pub(crate) struct Raster {
    shared: Arc<Shared>,
    #[cfg(not(target_arch = "wasm32"))]
    frames: Mutex<Option<std::sync::mpsc::Sender<Frame>>>,
}

impl Raster {
    /// Blocks until the frame in flight, if any, is submitted and presented.
    pub fn wait(&self) {
        let mut state = self.shared.lock();

        while state.busy {
            state = self
                .shared
                .idle
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Why the last frame was dropped, once.
    pub fn take_failure(&self) -> Option<Failure> {
        self.shared.lock().failure.take()
    }

    /// Hands `frame` to the raster thread, or gives it back when there is none.
    pub fn submit(&self, frame: Frame) -> Result<(), Frame> {
        #[cfg(target_arch = "wasm32")]
        {
            Err(frame)
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut frames = self.frames.lock().unwrap_or_else(PoisonError::into_inner);

            if frames.is_none() {
                *frames = self.start();
            }

            let Some(sender) = frames.as_ref() else {
                return Err(frame);
            };

            self.wait();
            self.shared.lock().busy = true;

            sender.send(frame).map_err(|error| {
                self.shared.lock().busy = false;
                *frames = None;
                error.0
            })
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start(&self) -> Option<std::sync::mpsc::Sender<Frame>> {
        let (sender, receiver) = std::sync::mpsc::channel::<Frame>();
        let shared = Arc::clone(&self.shared);

        let spawned = std::thread::Builder::new()
            .name(String::from("iced_wgpu raster"))
            .spawn(move || {
                for frame in receiver {
                    // Frees the program's thread even if presenting panics past its guard.
                    let mut done = Done {
                        shared: &shared,
                        failure: Some(Failure::Outdated),
                    };

                    done.failure = present(frame);
                }
            });

        match spawned {
            Ok(_) => Some(sender),
            Err(error) => {
                log::warn!("No raster thread, presenting inline: {error}");
                None
            }
        }
    }
}

/// Marks the raster thread idle when its frame is done.
#[cfg(not(target_arch = "wasm32"))]
struct Done<'a> {
    shared: &'a Shared,
    failure: Option<Failure>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Done<'_> {
    fn drop(&mut self) {
        let mut state = self.shared.lock();

        state.busy = false;
        state.failure = state.failure.or(self.failure);
        self.shared.idle.notify_all();
    }
}

/// Submits and presents `frame` on the calling thread.
pub(crate) fn present(frame: Frame) -> Option<Failure> {
    let Frame {
        queue,
        commands,
        texture,
        health,
    } = frame;

    let out_of_memory = health.out_of_memory_count();
    let start = std::time::Instant::now();

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _ = queue.submit([commands]);

        // Dropping the frame unpresented keeps the last good one on screen.
        if health.out_of_memory_count() != out_of_memory {
            return Some(Failure::OutOfMemory);
        }

        texture.present();
        None
    }));

    crate::graphics::frame_stats::set(2, start.elapsed());

    result.unwrap_or_else(|_| {
        log::error!("Present panicked (treating as outdated)");
        Some(Failure::Outdated)
    })
}

/// Whether window frames are submitted and presented on a raster thread: on Android and iOS
/// by default. `ICED_RASTER_THREAD=0` (or `setprop debug.iced.raster 0` on Android) turns it
/// off, and `1` turns it on elsewhere.
pub(crate) fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

    *ENABLED.get_or_init(|| {
        let setting = std::env::var("ICED_RASTER_THREAD")
            .ok()
            .or_else(property)
            .filter(|setting| !setting.trim().is_empty());

        let enabled = match setting.as_deref().map(str::trim) {
            Some("0" | "false" | "off") => false,
            Some(_) => true,
            None => cfg!(any(target_os = "android", target_os = "ios")),
        };

        !cfg!(target_arch = "wasm32") && enabled
    })
}

#[cfg(target_os = "android")]
fn property() -> Option<String> {
    use std::ffi::{CStr, c_char, c_int};

    unsafe extern "C" {
        fn __system_property_get(name: *const c_char, value: *mut c_char) -> c_int;
    }

    // PROP_VALUE_MAX in <sys/system_properties.h>.
    let mut value = [0 as c_char; 92];

    // SAFETY: the name is NUL-terminated and the buffer holds PROP_VALUE_MAX bytes.
    #[allow(unsafe_code)]
    let length =
        unsafe { __system_property_get(c"debug.iced.raster".as_ptr(), value.as_mut_ptr()) };

    if length <= 0 {
        return None;
    }

    // SAFETY: the property call NUL-terminates what it wrote.
    #[allow(unsafe_code)]
    let value = unsafe { CStr::from_ptr(value.as_ptr()) };

    Some(value.to_string_lossy().into_owned())
}

#[cfg(not(target_os = "android"))]
fn property() -> Option<String> {
    None
}
