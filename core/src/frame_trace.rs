//! Which code last asked for a frame, for profiling builds.
//!
//! With the `frame-trace` feature, [`Shell::request_redraw`] and
//! [`Shell::request_redraw_at`] note their caller whenever the request moves the next frame
//! earlier, and the runtime names that caller in the system trace. Without it,
//! [`take_caller`] is always `None` and nothing is noted.
//!
//! [`Shell::request_redraw`]: crate::Shell::request_redraw
//! [`Shell::request_redraw_at`]: crate::Shell::request_redraw_at
use std::panic::Location;

#[cfg(feature = "frame-trace")]
static CALLER: std::sync::Mutex<Option<&'static Location<'static>>> = std::sync::Mutex::new(None);

/// Returns and forgets the code that last moved the next frame earlier.
#[cfg(feature = "frame-trace")]
pub fn take_caller() -> Option<&'static Location<'static>> {
    CALLER.lock().ok().and_then(|mut caller| caller.take())
}

/// Returns and forgets the code that last moved the next frame earlier.
#[cfg(not(feature = "frame-trace"))]
#[inline(always)]
pub fn take_caller() -> Option<&'static Location<'static>> {
    None
}

#[cfg(feature = "frame-trace")]
pub(crate) fn note(caller: &'static Location<'static>) {
    if let Ok(mut last) = CALLER.lock() {
        *last = Some(caller);
    }
}
