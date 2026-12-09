//! Skips a frame instead of blocking the main thread for a drawable.
//!
//! After a rest a ProMotion screen comes back at 40-60 Hz for about 40 ms while the app draws
//! at 120 Hz from its first vsync, so the third frame waits 8-16 ms in `nextDrawable` with
//! the main thread stopped. Skipping that vsync shows the same frames on the screen and keeps
//! the main thread free; the next vsync draws the newest state.
#![cfg_attr(not(target_os = "ios"), allow(dead_code))]

use std::cell::Cell;

/// Vsyncs in a row a frame may skip before it takes the drawable anyway (and waits as before),
/// in case the display never reports a drawable back.
pub const MAX_SKIPS: u32 = 3;

/// Whether the gate is on: unless `ICED_IOS_DRAWABLE_GATE` is `0`.
pub fn enabled(value: Option<&str>) -> bool {
    value.is_none_or(|value| value.trim() != "0")
}

/// The frames skipped in a row.
#[derive(Debug, Clone, Copy, Default)]
pub struct Gate {
    skipped: u32,
}

impl Gate {
    /// Whether this frame skips: the gate is on, the next drawable would wait, and fewer than
    /// [`MAX_SKIPS`] frames in a row skipped already.
    pub fn skip(&mut self, enabled: bool, would_wait: bool) -> bool {
        if enabled && would_wait && self.skipped < MAX_SKIPS {
            self.skipped += 1;
            true
        } else {
            self.skipped = 0;
            false
        }
    }
}

thread_local! {
    static GATE: Cell<Gate> = Cell::new(Gate::default());
}

/// Whether the frame about to acquire should skip; `would_wait` asks the surface.
pub fn should_skip(would_wait: impl FnOnce() -> bool) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(|| enabled(std::env::var("ICED_IOS_DRAWABLE_GATE").ok().as_deref()));
    if !on {
        return false;
    }
    let mut gate = GATE.get();
    let skip = gate.skip(true, would_wait());
    GATE.set(gate);
    skip
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_switch() {
        assert!(enabled(None));
        assert!(enabled(Some("1")));
        assert!(!enabled(Some("0")));
    }

    #[test]
    fn skips_only_while_the_drawable_would_wait() {
        let mut gate = Gate::default();
        assert!(!gate.skip(true, false));
        assert!(gate.skip(true, true));
        assert!(!gate.skip(true, false));
        assert!(!gate.skip(false, true));
    }

    #[test]
    fn takes_the_drawable_after_too_many_skips() {
        let mut gate = Gate::default();
        for _ in 0..MAX_SKIPS {
            assert!(gate.skip(true, true));
        }
        assert!(!gate.skip(true, true));
        // The count starts again after a frame that drew.
        assert!(gate.skip(true, true));
    }
}
