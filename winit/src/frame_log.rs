//! A per-frame timing log, for measuring how smoothly an app draws on a phone.
//!
//! Set `ICED_FRAME_LOG` to a file path and every presented frame appends one line:
//! when it started, then how long the event pass (with any relayout), the draw and the
//! present took, and how long rebuilding the interface after messages took since the last
//! frame, all in microseconds. Nothing is read or written when the variable is unset.

use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::{Mutex, OnceLock};

use crate::core::time::{Duration, Instant, SystemTime};
use crate::graphics;

struct Log {
    buffer: String,
    epoch: Instant,
    parts: [Duration; 3],
}

static LOG: OnceLock<Option<Mutex<Log>>> = OnceLock::new();

fn log() -> Option<&'static Mutex<Log>> {
    LOG.get_or_init(|| {
        let path = std::env::var_os("ICED_FRAME_LOG")?;
        let mut file = std::fs::File::create(&path).ok()?;
        let wall = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_micros());
        let mut buffer = String::new();
        let _ = writeln!(buffer, "# wall_us_at_zero {wall}");
        let _ = writeln!(buffer, "# start_us event_us draw_us present_us update_us view_us build_us acquire_us record_us swap_us");
        // A writer of its own, so a burst of frames ends up in the file without the draw
        // having to wait for the disk.
        let _ = std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(400));
            let Some(log) = LOG.get().and_then(Option::as_ref) else {
                continue;
            };
            let text = std::mem::take(&mut log.lock().expect("frame log").buffer);
            if !text.is_empty() {
                let _ = file.write_all(text.as_bytes());
            }
        });
        Some(Mutex::new(Log {
            buffer,
            epoch: Instant::now(),
            parts: [Duration::ZERO; 3],
        }))
    })
    .as_ref()
}

/// Which part of rebuilding the interface after messages the time was spent in.
#[derive(Clone, Copy)]
pub(crate) enum Part {
    Update,
    View,
    Build,
}

/// Adds time spent updating the program and rebuilding its interface to the next frame's line.
pub(crate) fn rebuild(part: Part, spent: Duration) {
    if let Some(log) = log() {
        log.lock().expect("frame log").parts[part as usize] += spent;
    }
}

/// Records one presented frame that began at `start`.
pub(crate) fn frame(start: Instant, event: Duration, draw: Duration, present: Duration) {
    if let Some(log) = log() {
        let mut log = log.lock().expect("frame log");
        let at = start.saturating_duration_since(log.epoch).as_micros();
        let [update, view, build] = std::mem::take(&mut log.parts).map(|d| d.as_micros());
        let [acquire, record, swap] = graphics::frame_stats::get();
        let (event, draw, present) = (
            event.as_micros(),
            draw.saturating_sub(event).as_micros(),
            present.saturating_sub(draw).as_micros(),
        );
        let _ = writeln!(
            log.buffer,
            "{at} {event} {draw} {present} {update} {view} {build} {acquire} {record} {swap}"
        );
    }
}
