//! Where a frame's present time went, for the frame log in `iced_winit`: the compositor stores
//! the length of each part of its last present here and the log reads them.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

static PARTS: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

/// Stores how long part `index` of the last present took: 0 getting the frame to draw into,
/// 1 drawing it, 2 handing it to the display.
pub fn set(index: usize, took: Duration) {
    if let Some(part) = PARTS.get(index) {
        part.store(took.as_micros() as u64, Relaxed);
    }
}

/// The three parts of the last present, in microseconds.
#[must_use]
pub fn get() -> [u64; 3] {
    [
        PARTS[0].load(Relaxed),
        PARTS[1].load(Relaxed),
        PARTS[2].load(Relaxed),
    ]
}
