//! Which code asked for the next frame, for profiling builds.
//!
//! With the `frame-trace` feature, [`Shell::request_redraw`] and
//! [`Shell::request_redraw_at`] note their caller, and the runtime names it in the system trace.
//! Every event of a batch has its own [`Shell`], so the noted request is kept per thread: the
//! earliest one wins, as it does for the frame that goes out. Without the feature,
//! [`take_caller`] is always `None` and nothing is noted.
//!
//! [`Shell`]: crate::Shell
//! [`Shell::request_redraw`]: crate::Shell::request_redraw
//! [`Shell::request_redraw_at`]: crate::Shell::request_redraw_at
use std::panic::Location;

#[cfg(feature = "frame-trace")]
use crate::window::RedrawRequest;

#[cfg(feature = "frame-trace")]
thread_local! {
    static ASKED: std::cell::Cell<Option<(RedrawRequest, &'static Location<'static>)>> =
        const { std::cell::Cell::new(None) };
}

/// Returns and forgets the code whose request for the next frame was the earliest since the
/// last call.
#[cfg(feature = "frame-trace")]
pub fn take_caller() -> Option<&'static Location<'static>> {
    ASKED.with(std::cell::Cell::take).map(|(_, caller)| caller)
}

/// Returns and forgets the code whose request for the next frame was the earliest since the
/// last call.
#[cfg(not(feature = "frame-trace"))]
#[inline(always)]
pub fn take_caller() -> Option<&'static Location<'static>> {
    None
}

#[cfg(feature = "frame-trace")]
pub(crate) fn note(request: RedrawRequest, caller: &'static Location<'static>) {
    ASKED.with(|asked| {
        if asked.get().is_none_or(|(earliest, _)| request < earliest) {
            asked.set(Some((request, caller)));
        }
    });
}

#[cfg(all(test, feature = "frame-trace"))]
mod tests {
    use super::*;
    use crate::Shell;
    use crate::window::RedrawRequest;
    use std::time::{Duration, Instant};

    #[test]
    fn the_earliest_request_names_the_caller_across_shells() {
        let _ = take_caller();

        // Two events of one batch, each with its own shell: the first asks for the next frame,
        // the second for one 1.5 s later.
        let (mut first_messages, mut second_messages) = (Vec::<()>::new(), Vec::<()>::new());
        let mut first = Shell::new(&mut first_messages);
        let first_line = line!() + 1;
        first.request_redraw();
        let mut second = Shell::new(&mut second_messages);
        second.request_redraw_at(Instant::now() + Duration::from_millis(1500));

        assert_eq!(
            first.redraw_request().min(second.redraw_request()),
            RedrawRequest::NextFrame
        );
        let caller = take_caller().expect("a request was noted");
        assert_eq!(caller.line(), first_line);
        assert_eq!(take_caller(), None);
    }

    #[test]
    fn a_later_request_does_not_replace_an_earlier_one() {
        let _ = take_caller();

        let mut messages = Vec::<()>::new();
        let mut shell = Shell::new(&mut messages);
        let soon = Instant::now() + Duration::from_millis(10);
        let soon_line = line!() + 1;
        shell.request_redraw_at(soon);
        shell.request_redraw_at(soon + Duration::from_secs(1));

        assert_eq!(take_caller().map(Location::line), Some(soon_line));
    }
}
