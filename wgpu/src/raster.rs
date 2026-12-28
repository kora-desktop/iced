//! The raster thread: it submits each encoded window frame and presents it, so the thread
//! that runs the program can build the next frame meanwhile, as Flutter's raster thread does.
//!
//! At most one frame is in flight. Every GPU call of the program's thread waits for it first
//! ([`Raster::wait`]), so a frame's queue writes can never be flushed by the previous frame's
//! submit, a GL surface's single texture is never acquired twice, and input never waits
//! behind more than one frame.
use crate::commands::Recorded;
use crate::health::Health;

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

/// A window frame encoded on the program's thread.
pub(crate) struct Frame {
    pub queue: wgpu::Queue,
    pub recorded: Recorded,
    pub texture: wgpu::SurfaceTexture,
    pub health: Arc<Health>,
    /// Called once the frame is queued for the display.
    pub queued: Option<crate::graphics::compositor::FrameQueued>,
}

/// Why the raster thread dropped a frame, for the next present to report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    /// Part of the frame failed to allocate; it was dropped to keep the last good one on screen.
    OutOfMemory,
    /// Presenting panicked, as on a Wayland broken pipe; the surface needs configuring again.
    Panicked,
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

/// Whether the raster thread runs.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
enum Thread {
    /// Not started: the first frame is presented inline, so launch waits for no thread.
    #[default]
    Idle,
    Running(std::sync::mpsc::Sender<Frame>),
    /// It could not start, or it died: frames are presented inline.
    Inline,
}

/// The raster thread of an engine, started once its first frame is on screen.
#[derive(Default)]
pub(crate) struct Raster {
    shared: Arc<Shared>,
    #[cfg(not(target_arch = "wasm32"))]
    thread: Mutex<Thread>,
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

    /// Whether frames go to the raster thread.
    pub fn running(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            false
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            matches!(*self.lock_thread(), Thread::Running(_))
        }
    }

    /// Hands `frame` to the raster thread, or gives it back when it does not run.
    pub fn submit(&self, frame: Frame) -> Result<(), Frame> {
        #[cfg(target_arch = "wasm32")]
        {
            Err(frame)
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut thread = self.lock_thread();

            let Thread::Running(sender) = &*thread else {
                return Err(frame);
            };

            self.wait();
            self.shared.lock().busy = true;

            sender.send(frame).map_err(|error| {
                self.shared.lock().busy = false;
                *thread = Thread::Inline;
                error.0
            })
        }
    }

    /// Starts the raster thread, once. Call it after the first frame is presented.
    pub fn start(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut thread = self.lock_thread();

            if !matches!(*thread, Thread::Idle) {
                return;
            }

            let (sender, receiver) = std::sync::mpsc::channel::<Frame>();
            let shared = Arc::clone(&self.shared);

            let spawned = std::thread::Builder::new()
                .name(String::from("iced_wgpu raster"))
                .spawn(move || {
                    for frame in receiver {
                        // Frees the program's thread even if presenting panics past its guard.
                        let mut done = Done {
                            shared: &shared,
                            failure: Some(Failure::Panicked),
                        };

                        done.failure = present(frame);
                    }
                });

            *thread = match spawned {
                Ok(_) => Thread::Running(sender),
                Err(error) => {
                    log::warn!("No raster thread, presenting inline: {error}");
                    Thread::Inline
                }
            };
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn lock_thread(&self) -> MutexGuard<'_, Thread> {
        self.thread.lock().unwrap_or_else(PoisonError::into_inner)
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

/// Queues a frame for the display with `present`, then calls `queued`, on the calling thread.
pub(crate) fn queue_then_tell(
    present: impl FnOnce(),
    queued: Option<crate::graphics::compositor::FrameQueued>,
) {
    present();

    if let Some(queued) = queued {
        queued();
    }
}

/// Submits and presents `frame` on the calling thread.
pub(crate) fn present(frame: Frame) -> Option<Failure> {
    let Frame {
        queue,
        recorded,
        texture,
        health,
        queued,
    } = frame;

    let out_of_memory = health.out_of_memory_count();
    let start = crate::core::time::Instant::now();

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _ = crate::debug::trace::frame::with_section("submit", || recorded.submit(&queue));

        // Dropping the frame unpresented keeps the last good one on screen.
        if health.out_of_memory_count() != out_of_memory {
            return Some(Failure::OutOfMemory);
        }

        queue_then_tell(
            || crate::debug::trace::frame::with_section("queue present", || queue.present(texture)),
            queued,
        );
        None
    }));

    crate::graphics::frame_stats::set(2, start.elapsed());

    result.unwrap_or_else(|_| {
        log::error!("Present panicked");
        Some(Failure::Panicked)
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
            .or_else(|| property(c"debug.iced.raster"))
            .filter(|setting| !setting.trim().is_empty());

        let enabled = match setting.as_deref().map(str::trim) {
            Some("0" | "false" | "off") => false,
            Some(_) => true,
            None => cfg!(any(target_os = "android", target_os = "ios")),
        };

        !cfg!(target_arch = "wasm32") && enabled
    })
}

/// The Android system property `name`, when set.
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
pub(crate) fn property(name: &std::ffi::CStr) -> Option<String> {
    use std::ffi::{CStr, c_char, c_int};

    unsafe extern "C" {
        fn __system_property_get(name: *const c_char, value: *mut c_char) -> c_int;
    }

    // PROP_VALUE_MAX in <sys/system_properties.h>.
    let mut value = [0 as c_char; 92];

    // SAFETY: the name is NUL-terminated and the buffer holds PROP_VALUE_MAX bytes.
    let length = unsafe { __system_property_get(name.as_ptr(), value.as_mut_ptr()) };

    if length <= 0 {
        return None;
    }

    // SAFETY: the property call NUL-terminates what it wrote.
    let value = unsafe { CStr::from_ptr(value.as_ptr()) };

    Some(value.to_string_lossy().into_owned())
}

#[cfg(not(target_os = "android"))]
pub(crate) fn property(_name: &std::ffi::CStr) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::queue_then_tell;

    use std::sync::{Arc, Mutex};

    #[test]
    fn a_frame_is_told_queued_right_after_it_is_presented() {
        let steps = Arc::new(Mutex::new(Vec::new()));
        let told = Arc::clone(&steps);

        queue_then_tell(
            || steps.lock().unwrap().push("present"),
            Some(Arc::new(move || told.lock().unwrap().push("queued"))),
        );

        assert_eq!(*steps.lock().unwrap(), ["present", "queued"]);
    }

    #[test]
    fn a_frame_is_told_queued_on_the_thread_that_presents_it() {
        let thread = Arc::new(Mutex::new(None));
        let told = Arc::clone(&thread);
        let queued: crate::graphics::compositor::FrameQueued = Arc::new(move || {
            *told.lock().unwrap() = Some(std::thread::current().id());
        });

        let raster = std::thread::spawn(move || {
            queue_then_tell(|| {}, Some(queued));
            std::thread::current().id()
        })
        .join()
        .unwrap();

        assert_eq!(*thread.lock().unwrap(), Some(raster));
    }
}
