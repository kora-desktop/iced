//! Tells Android which display refresh each frame of a Vulkan window is for.
//!
//! SurfaceFlinger takes one buffer of a window per refresh. A buffer with no present time of its
//! own waits behind the one before it, so once one frame reaches the compositor late, every frame
//! after it is shown a refresh late too, until the app skips one. A buffer that names its present
//! time waits for no other buffer: the compositor shows it at the first refresh at or after
//! that time, and drops it if a newer buffer is due by then.
//!
//! So each frame names a refresh of its own, from those its vsync offered: as many periods past
//! the soonest as the deepest of the last frames needed (judged by when each was really queued),
//! so that a frame that is quicker than the one before waits in the queue rather than leave a
//! refresh without a new frame. It never names one sooner than a refresh after the one the frame
//! before it reaches, so no two frames name the same refresh and the compositor never drops one.
//! A frame that is pushed past its own refresh that way (the frame before was late, or frames
//! have needed less for a while) asks the window to skip the next vsync, so the frame after it is
//! back at its own refresh: a late frame costs one refresh, not a refresh of latency for every
//! frame after it. The time named is half a refresh before the refresh's expected presentation,
//! so the compositor takes the frame there and not a refresh sooner.
//!
//! Without a recent vsync to go by (the first frame after a rest, or no frame timeline before
//! Android 13), a frame is left to the compositor as without this.
//!
//! `ICED_PRESENT_TIME=0` (or `setprop debug.iced.present_time 0`) turns it off;
//! `debug.iced.present_margin` sets how long before a refresh's deadline, in microseconds, a frame
//! must be queued to count on it (1000 by default), `debug.iced.present_window` how many of the
//! last frames decide how deep frames go (30 by default), and `debug.iced.present_hysteresis` how
//! much sooner, in microseconds, all of them must have been queued for frames to go shallower
//! (2000 by default).
// Only Android stamps frames; elsewhere the pacing is built for its tests alone.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]
use crate::graphics::compositor::{FrameQueued, FrameTimelines, SkipVsync, TimelineSource};

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

/// How long before a deadline a frame must be queued to count on it. SurfaceFlinger took all
/// but 4 of 3,428 frames queued this long before it woke (a 90 Hz Android 12 phone).
const MARGIN: i64 = 1_000_000;

/// How long a frame takes from being stamped to being queued, until the first is measured.
const FIRST_LEAD: i64 = 2_000_000;

/// How many of the last frames' leads to take the median of. A slow present now and then (up to
/// 14 ms on a Galaxy S24 Ultra, about one frame in seven) must not hold every frame after it a
/// refresh late: a frame it makes late moves the next one along instead.
const LEADS: usize = 8;

/// How many of the last frames decide how many periods past its vsync's soonest refresh a frame
/// goes: a quarter of a second at 120 Hz. Fewer go back sooner after a slow frame, and leave more
/// refreshes without a new frame when slow frames come again.
const WINDOW: usize = 30;

/// How much sooner than the margin all frames of the window must have been queued for frames to
/// go a refresh shallower. Without it, frames queued near a deadline move frames deeper and
/// shallower again and again, and each move deeper leaves a refresh without a new frame.
const HYSTERESIS: i64 = 2_000_000;

/// How many refreshes old a vsync's timelines may be: the refresh rate may have changed since.
const FRESH: i64 = 4;

/// How many refreshes past the one it goes to a frame may be pushed before it is left to the
/// compositor instead.
const FURTHEST: i64 = 2;

/// Names the refresh of each frame of one surface.
#[derive(Default)]
pub(crate) struct Stamper {
    timelines: Option<TimelineSource>,
    skip: Option<SkipVsync>,
    queued: Option<FrameQueued>,
    told: Option<FrameQueued>,
    pacing: Arc<Mutex<Pacing>>,
}

impl Stamper {
    /// Reads the display's refreshes from `timelines` from now on, and calls `skip` when the
    /// next vsync should draw nothing.
    pub fn set_timelines(&mut self, timelines: TimelineSource, skip: SkipVsync) {
        self.timelines = Some(timelines);
        self.skip = Some(skip);
        self.wrap();
    }

    /// Calls `queued` each time a frame is queued.
    pub fn set_queued(&mut self, queued: FrameQueued) {
        self.queued = Some(queued);
        self.wrap();
    }

    /// What to call once a frame is queued: the app's callback, and with timelines, the note of
    /// when the frame was queued that places the next one.
    pub fn queued(&self) -> Option<FrameQueued> {
        self.told.clone()
    }

    fn wrap(&mut self) {
        self.told = match (&self.timelines, &self.queued) {
            (None, queued) => queued.clone(),
            (Some(_), queued) => {
                let pacing = Arc::clone(&self.pacing);
                let queued = queued.clone();

                Some(Arc::new(move || {
                    pacing
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .queued(now());

                    if let Some(queued) = &queued {
                        queued();
                    }
                }))
            }
        };
    }

    /// Names the refresh of the frame `surface` presents next. Call it right before the frame
    /// is handed over to be presented.
    #[cfg(target_os = "android")]
    #[allow(unsafe_code)]
    pub fn stamp(&self, surface: &wgpu::Surface<'_>, device: &wgpu::Device) {
        use ash::vk;

        let Some(timelines) = &self.timelines else {
            return;
        };

        if !enabled() {
            return;
        }

        // SAFETY: the device is only read.
        let timed = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }.is_some_and(|device| {
            device
                .enabled_device_extensions()
                .contains(&ash::google::display_timing::NAME)
        });

        if !timed {
            return;
        }

        let offered = timelines();
        let at = now();
        let mut pacing = self.pacing.lock().unwrap_or_else(PoisonError::into_inner);
        pacing.window = window();
        pacing.hysteresis = hysteresis();

        let stamp = pacing.next(at, offered.as_ref(), margin());
        let deepest = pacing.depth.unwrap_or(-1);
        drop(pacing);

        if stamp.skip
            && let Some(skip) = &self.skip
        {
            skip();
        }

        let Some(time) = stamp.time else {
            return;
        };

        // In a Perfetto trace, how far ahead each frame names its refresh, against the soonest
        // the vsync offered, in microseconds.
        if crate::debug::trace::enabled() {
            let ahead = |time: i64| (time - at) / 1_000;
            let soonest = offered
                .as_ref()
                .and_then(|offered| offered.timelines.first());

            crate::debug::trace::counter(
                "present named",
                if time == AUTO { -1 } else { ahead(time as i64) },
            );
            if let Some(soonest) = soonest {
                crate::debug::trace::counter("present soonest", ahead(soonest.presentation));
                crate::debug::trace::counter("present deadline", ahead(soonest.deadline));
            }
            crate::debug::trace::counter("present deepest", deepest);
            crate::debug::trace::counter("present skip", i64::from(stamp.skip));
        }

        // SAFETY: the surface is only told the time of its next present; its swapchain exists,
        // since the caller holds a texture acquired from it.
        if let Some(surface) = unsafe { surface.as_hal::<wgpu::hal::api::Vulkan>() } {
            surface.set_next_present_time(vk::PresentTimeGOOGLE {
                present_id: 0,
                desired_present_time: time,
            });
        }
    }

    #[cfg(not(target_os = "android"))]
    pub fn stamp(&self, _surface: &wgpu::Surface<'_>, _device: &wgpu::Device) {}
}

/// `NATIVE_WINDOW_TIMESTAMP_AUTO`: the compositor times the frame itself. Android keeps the last
/// time a window was told for every frame after it, so a frame that names none says this.
const AUTO: u64 = 1 << 63;

/// Where a frame goes.
#[derive(Debug, Clone, Copy)]
struct Plan {
    /// Whether it names its refresh, or is left to the compositor.
    named: bool,
    /// The expected presentation of the refresh it reaches at the soonest.
    reached: i64,
    period: i64,
    /// How many periods past the soonest refresh offered frames go now.
    depth: i64,
    /// It goes later than it needs: the frame before reaches the refresh it would take.
    pushed: bool,
}

/// What a stamped frame does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    /// The present time it names, or `None` to leave the window as it is.
    time: Option<u64>,
    /// The next vsync draws nothing: this frame is shown a refresh later than its vsync gives it,
    /// and the next one would be too.
    skip: bool,
}

/// The frame last stamped.
#[derive(Debug, Clone)]
struct Stamped {
    /// The expected presentation of the refresh it reaches at the soonest: the one it names, or
    /// for a frame left to the compositor, the one after the refresh of the frame before.
    reached: Option<i64>,
    /// When it was stamped.
    at: i64,
    /// When it was queued.
    queued: Option<i64>,
    /// The refreshes its vsync offered.
    offered: Option<FrameTimelines>,
}

/// Where the frames of a surface go.
#[derive(Debug)]
struct Pacing {
    last: Option<Stamped>,
    /// How long the last frames took from their stamp to being queued, newest last.
    leads: Vec<i64>,
    /// How many periods past the soonest refresh of its vsync each of the last frames needed,
    /// newest last: queued `margin` before the deadline, and `margin + hysteresis` before it.
    needs: VecDeque<(i64, i64)>,
    /// How many frames `needs` keeps.
    window: usize,
    /// How much sooner than `margin` all frames of the window must have been queued for frames
    /// to go a refresh shallower.
    hysteresis: i64,
    /// How many periods past the soonest refresh of their vsync frames go, once one named a time.
    depth: Option<i64>,
    /// Whether a frame ever named a time, after which every frame must name one.
    named: bool,
}

impl Default for Pacing {
    fn default() -> Self {
        Self {
            last: None,
            leads: Vec::new(),
            needs: VecDeque::new(),
            window: WINDOW,
            hysteresis: HYSTERESIS,
            depth: None,
            named: false,
        }
    }
}

impl Pacing {
    /// What to do with the frame stamped `now`, drawn for the vsync that offered `offered`.
    fn next(&mut self, now: i64, offered: Option<&FrameTimelines>, margin: i64) -> Stamp {
        let last = self.last.take();

        if let Some(last) = &last {
            if let Some(queued) = last.queued {
                if self.leads.len() == LEADS {
                    let _ = self.leads.remove(0);
                }

                self.leads.push((queued - last.at).max(0));
            }

            // A frame not queued yet is queued later than now.
            let queued = last.queued.unwrap_or(now);

            if let Some(offered) = &last.offered
                && let Some(period) = period(offered)
                && let Some(reached) = made(offered, period, queued + margin)
                && let Some(easily) = made(offered, period, queued + margin + self.hysteresis)
            {
                while self.needs.len() >= self.window {
                    let _ = self.needs.pop_front();
                }

                self.needs.push_back((
                    depth(offered, period, reached),
                    depth(offered, period, easily),
                ));
            }
        }

        let plan = offered.and_then(|offered| self.plan(now, offered, margin, last.as_ref()));

        self.last = Some(Stamped {
            reached: plan.map(|plan| plan.reached),
            at: now,
            queued: None,
            offered: offered.cloned().filter(|_| plan.is_some()),
        });

        if let Some(plan) = plan {
            self.depth = Some(plan.depth);
        }

        match plan {
            Some(Plan {
                named: true,
                reached,
                period,
                pushed,
                ..
            }) => {
                self.named = true;

                Stamp {
                    time: Some((reached - period / 2).max(1) as u64),
                    skip: pushed,
                }
            }
            plan => Stamp {
                time: self.named.then_some(AUTO),
                skip: plan.is_some_and(|plan| plan.pushed),
            },
        }
    }

    /// Where the frame stamped `now` goes; `None` without a recent offer.
    fn plan(
        &self,
        now: i64,
        offered: &FrameTimelines,
        margin: i64,
        last: Option<&Stamped>,
    ) -> Option<Plan> {
        let period = period(offered)?;

        if now - offered.vsync > FRESH * period {
            return None;
        }

        // As deep as the deepest of the last frames needed: a frame that needs less waits in
        // the queue rather than leave the refresh after it without a frame. Frames go deeper as
        // soon as one needed it, and shallower once all of the window had time to spare.
        let depth = match self.depth {
            None => {
                let lead = median(&self.leads).unwrap_or(FIRST_LEAD);

                depth(offered, period, made(offered, period, now + lead + margin)?)
            }
            Some(depth) => {
                let needed = self.needs.iter().map(|need| need.0).max().unwrap_or(depth);
                let easily = self.needs.iter().map(|need| need.1).max().unwrap_or(depth);

                if needed > depth {
                    needed
                } else {
                    depth.min(easily)
                }
            }
        };

        // Never a refresh whose deadline has passed.
        let floor = made(offered, period, now + margin)?
            .max(offered.timelines.first()?.presentation + depth * period);

        // The refresh the last frame reaches: the one it counted on, or a later one when it was
        // queued too late for that. One not queued yet is queued later than now.
        let reached = last.and_then(|last| {
            let queued = made(offered, period, last.queued.unwrap_or(now) + margin);

            match (last.reached, queued) {
                (Some(counted), Some(queued)) => Some(counted.max(queued)),
                (counted, queued) => counted.or(queued),
            }
        });

        // Refreshes of offers from different vsyncs differ by a few microseconds.
        let refresh = match reached {
            Some(reached) if reached + period > floor + period / 2 => reached + period,
            _ => floor,
        };

        Some(Plan {
            named: refresh - floor <= FURTHEST * period,
            reached: refresh,
            period,
            depth,
            pushed: refresh > floor + period / 2,
        })
    }

    /// Notes that the frame last stamped was queued `at`.
    fn queued(&mut self, at: i64) {
        if let Some(last) = &mut self.last {
            let _ = last.queued.get_or_insert(at);
        }
    }
}

/// How many periods past the soonest refresh of `offered` the refresh shown at `presentation` is.
fn depth(offered: &FrameTimelines, period: i64, presentation: i64) -> i64 {
    offered.timelines.first().map_or(0, |soonest| {
        (presentation - soonest.presentation + period / 2).div_euclid(period)
    })
}

/// The middle of `values`, the higher one of the two middle ones for an even count.
fn median(values: &[i64]) -> Option<i64> {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();

    sorted.get(sorted.len() / 2).copied()
}

/// The time between the refreshes offered.
fn period(offered: &FrameTimelines) -> Option<i64> {
    let [first, second, ..] = offered.timelines.as_slice() else {
        return None;
    };

    Some(second.presentation - first.presentation).filter(|period| *period > 0)
}

/// The expected presentation of the earliest refresh whose deadline a frame queued `at` meets,
/// a whole number of periods from the offered ones when it is before or past them all.
fn made(offered: &FrameTimelines, period: i64, at: i64) -> Option<i64> {
    let first = offered.timelines.first()?;

    // A later vsync offers no refresh that an earlier frame may still make.
    if at <= first.deadline {
        return Some(first.presentation - (first.deadline - at) / period * period);
    }

    if let Some(timeline) = offered
        .timelines
        .iter()
        .find(|timeline| timeline.deadline >= at)
    {
        return Some(timeline.presentation);
    }

    let last = offered.timelines.last()?;
    let periods = (at - last.deadline + period - 1) / period;

    Some(last.presentation + periods * period)
}

/// The window `setting` asks for, in frames.
fn window_of(setting: Option<&str>) -> usize {
    setting
        .and_then(|setting| setting.trim().parse::<usize>().ok())
        .filter(|window| (1..=1000).contains(window))
        .unwrap_or(WINDOW)
}

/// Whether `setting` leaves frames their present time: anything but an explicit off.
fn enabled_by(setting: Option<&str>) -> bool {
    !matches!(setting.map(str::trim), Some("0" | "false" | "off"))
}

/// The margin `setting` asks for, in microseconds.
fn margin_of(setting: Option<&str>) -> i64 {
    setting
        .and_then(|setting| setting.trim().parse::<i64>().ok())
        .filter(|margin| (0..100_000).contains(margin))
        .map_or(MARGIN, |margin| margin * 1000)
}

#[cfg(target_os = "android")]
fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

    *ENABLED.get_or_init(|| {
        let setting = std::env::var("ICED_PRESENT_TIME")
            .ok()
            .or_else(|| crate::raster::property(c"debug.iced.present_time"));

        enabled_by(setting.as_deref())
    })
}

#[cfg(target_os = "android")]
fn margin() -> i64 {
    static MARGIN: std::sync::OnceLock<i64> = std::sync::OnceLock::new();

    *MARGIN
        .get_or_init(|| margin_of(crate::raster::property(c"debug.iced.present_margin").as_deref()))
}

#[cfg(target_os = "android")]
fn hysteresis() -> i64 {
    static SETTING: std::sync::OnceLock<i64> = std::sync::OnceLock::new();

    *SETTING.get_or_init(|| {
        crate::raster::property(c"debug.iced.present_hysteresis")
            .and_then(|setting| setting.trim().parse::<i64>().ok())
            .filter(|hysteresis| (0..100_000).contains(hysteresis))
            .map_or(HYSTERESIS, |hysteresis| hysteresis * 1000)
    })
}

#[cfg(target_os = "android")]
fn window() -> usize {
    static WINDOW: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

    *WINDOW
        .get_or_init(|| window_of(crate::raster::property(c"debug.iced.present_window").as_deref()))
}

/// `CLOCK_MONOTONIC` in nanoseconds, the clock Android presents by.
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
fn now() -> i64 {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };

    // SAFETY: `now` is a valid timespec to write to.
    let _ = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };

    #[allow(clippy::unnecessary_cast)]
    let nanos = now.tv_sec as i64 * 1_000_000_000 + now.tv_nsec as i64;

    nanos
}

/// Elsewhere no frame is stamped, so no time is needed.
#[cfg(not(target_os = "android"))]
fn now() -> i64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphics::compositor::FrameTimeline;

    const PERIOD: i64 = 8_333_333;
    const MS: i64 = 1_000_000;

    /// A 120 Hz display's offer at the vsync `at`: refreshes 2 to 7 periods later, each taken 10
    /// ms before it is shown.
    fn offer(at: i64) -> FrameTimelines {
        FrameTimelines {
            vsync: at,
            timelines: (2..8)
                .map(|n| FrameTimeline {
                    vsync_id: n,
                    presentation: at + n * PERIOD,
                    deadline: at + n * PERIOD - 10 * MS,
                })
                .collect(),
        }
    }

    /// The time `pacing` names for the frame stamped `now`.
    fn next(
        pacing: &mut Pacing,
        now: i64,
        offered: Option<&FrameTimelines>,
        margin: i64,
    ) -> Option<u64> {
        pacing.next(now, offered, margin).time
    }

    /// The refresh named by `time`, as periods after `at`.
    fn refresh_of(time: Option<u64>, at: i64) -> i64 {
        let time = time.expect("a time") as i64;

        (time + PERIOD / 2 - at + PERIOD / 2) / PERIOD
    }

    #[test]
    fn frames_on_time_name_the_earliest_refresh() {
        let mut pacing = Pacing::default();
        let at = 1_000 * MS;

        // Queued 2 ms after the stamp, 3 ms after the vsync: 13 ms before the deadline of the
        // refresh two periods on, the earliest offered.
        let time = next(&mut pacing, at + MS, Some(&offer(at)), MARGIN);
        assert_eq!(refresh_of(time, at), 2);
        assert_eq!(time, Some((at + 2 * PERIOD - PERIOD / 2) as u64));
        pacing.queued(at + 3 * MS);

        for n in 1..20 {
            let vsync = at + n * PERIOD;
            let time = next(&mut pacing, vsync + MS, Some(&offer(vsync)), MARGIN);

            assert_eq!(refresh_of(time, vsync), 2, "frame {n}");
            pacing.queued(vsync + 3 * MS);
        }
    }

    #[test]
    fn a_frame_drawn_late_names_a_later_refresh() {
        let mut pacing = Pacing::default();
        let at = 1_000 * MS;

        // Stamped 7 ms after the vsync: queued by 10 ms, it misses the deadline 6.7 ms after.
        let time = next(&mut pacing, at + 7 * MS, Some(&offer(at)), MARGIN);
        assert_eq!(refresh_of(time, at), 3);
    }

    #[test]
    fn two_frames_never_name_the_same_refresh() {
        let mut pacing = Pacing::default();
        let at = 1_000 * MS;

        let first = next(&mut pacing, at + MS, Some(&offer(at)), MARGIN);
        pacing.queued(at + 2 * MS);

        // A second frame within the same period could meet the same deadline.
        let second = next(&mut pacing, at + 3 * MS, Some(&offer(at)), MARGIN);

        assert_eq!(refresh_of(first, at), 2);
        assert_eq!(refresh_of(second, at), 3);

        // The second goes later than it needs, so the next vsync draws nothing.
        let mut pacing = Pacing::default();
        let _ = pacing.next(at + MS, Some(&offer(at)), MARGIN);
        pacing.queued(at + 2 * MS);
        assert!(pacing.next(at + 3 * MS, Some(&offer(at)), MARGIN).skip);
    }

    #[test]
    fn a_frame_queued_too_late_moves_the_next_along() {
        let mut pacing = Pacing::default();
        let at = 1_000 * MS;

        let first = next(&mut pacing, at + MS, Some(&offer(at)), MARGIN);
        assert_eq!(refresh_of(first, at), 2);

        // Queued 6 ms after the vsync, less than the margin before the deadline it counted on:
        // it reaches the refresh after.
        pacing.queued(at + 6 * MS);

        // The next frame could make that same refresh, so it names the one after.
        let vsync = at + PERIOD;
        let second = next(&mut pacing, vsync, Some(&offer(vsync)), MARGIN);
        assert_eq!(refresh_of(second, vsync), 3);
    }

    #[test]
    fn frames_after_one_left_to_the_compositor_wait_for_it() {
        let mut pacing = Pacing::default();
        let at = 1_000 * MS;
        let mut refreshes = Vec::new();

        for n in 0..5 {
            let time = next(&mut pacing, at + MS + n * 100_000, Some(&offer(at)), MARGIN);
            pacing.queued(at + 2 * MS + n * 100_000);
            refreshes.push(time);
        }

        // The fourth went to the compositor behind the third, which waits for refresh 4: the
        // fifth must not share a refresh with it.
        assert_eq!(refreshes[3], Some(AUTO));
        assert_eq!(refreshes[4], Some(AUTO));

        // Once frames come once a refresh again, they name refreshes again, after the one the
        // fifth reaches (refresh 6 from the first vsync).
        let vsync = at + 4 * PERIOD;
        let time = next(&mut pacing, vsync + MS, Some(&offer(vsync)), MARGIN);
        assert_eq!(refresh_of(time, vsync), 3);
    }

    #[test]
    fn the_lead_follows_most_recent_frames() {
        let at = 1_000 * MS;

        // Frames that take 3 ms from stamp to queue, and one that takes 9. A frame with no depth
        // yet, as the first, goes by the lead.
        let mut pacing = Pacing {
            window: 1,
            ..Pacing::default()
        };

        for n in 0..8 {
            let vsync = at + n * PERIOD;
            let _ = next(&mut pacing, vsync + MS, Some(&offer(vsync)), MARGIN);
            pacing.queued(vsync + if n == 3 { 10 } else { 4 } * MS);
        }

        // Stamped 5 ms after the vsync, it would be queued by 8 ms, too late for the deadline
        // at 6.7 ms.
        let vsync = at + 8 * PERIOD;
        pacing.depth = None;
        let time = next(&mut pacing, vsync + 5 * MS, Some(&offer(vsync)), MARGIN);
        assert_eq!(refresh_of(time, vsync), 3);

        // Stamped 0.5 ms after it, by 1.5 ms: in time, whatever the one slow frame took.
        let mut pacing = Pacing {
            window: 1,
            ..Pacing::default()
        };

        for n in 0..8 {
            let vsync = at + n * PERIOD;
            let _ = next(&mut pacing, vsync, Some(&offer(vsync)), MARGIN);
            pacing.queued(vsync + if n == 3 { 9 } else { 1 } * MS);
        }

        let vsync = at + 9 * PERIOD;
        pacing.depth = None;
        let time = next(&mut pacing, vsync + MS / 2, Some(&offer(vsync)), MARGIN);
        assert_eq!(refresh_of(time, vsync), 2);
    }

    #[test]
    fn after_a_late_frame_frames_go_deeper_for_the_window_then_skip_back() {
        let at = 1_000 * MS;
        let mut pacing = Pacing {
            window: 4,
            ..Pacing::default()
        };
        let mut refreshes = Vec::new();
        let mut vsync = at;
        let mut skip = false;

        // Each frame is stamped 1 ms after its vsync and queued 2 ms later, but the third: 7 ms,
        // past the deadline 6.7 ms after its vsync.
        for n in 0..12 {
            if skip {
                vsync += PERIOD;
            }

            let stamp = pacing.next(vsync + MS, Some(&offer(vsync)), MARGIN);
            pacing.queued(vsync + if n == 2 { 7 } else { 3 } * MS);
            refreshes.push((n, refresh_of(stamp.time, at), stamp.skip));
            skip = stamp.skip;
            vsync += PERIOD;
        }

        let shown: Vec<i64> = refreshes.iter().map(|(_, refresh, _)| *refresh).collect();
        let skips: Vec<i64> = refreshes
            .iter()
            .filter(|(_, _, skip)| *skip)
            .map(|(n, _, _)| *n)
            .collect();

        // The third frame reaches refresh 5, not 4: refresh 4 has no new frame. The four after
        // it go a refresh later than they need, which keeps a new frame in every refresh; then
        // one skips a vsync and frames are back at their own refresh, with none missing.
        assert_eq!(shown, vec![2, 3, 4, 6, 7, 8, 9, 10, 11, 12, 13, 14]);
        assert_eq!(skips, vec![7]);
    }

    /// What a phone shows of 1,339 recorded frames when paced so (see the recording's header),
    /// with each skip dropping the next recorded frame: how many refreshes go without a new
    /// frame, how many frames the compositor drops, and how many periods past their vsync's
    /// soonest refresh frames are shown, on average.
    fn replay(window: usize, hysteresis: i64) -> (usize, usize, f64) {
        const TAKEN: i64 = 300_000;

        let mut pacing = Pacing {
            window,
            hysteresis,
            ..Pacing::default()
        };
        let mut shown: Vec<i64> = Vec::new();
        let mut depths = 0;
        let mut skip = false;

        for line in include_str!("present_time_recorded.csv")
            .lines()
            .filter(|line| !line.starts_with('#'))
        {
            let [stamped, soonest, queued] =
                [0, 1, 2].map(|n| line.split(',').nth(n).unwrap().parse::<i64>().unwrap() * 1_000);

            if std::mem::take(&mut skip) {
                continue;
            }

            let soonest = stamped + soonest;
            let offered = FrameTimelines {
                vsync: soonest - 2 * PERIOD,
                timelines: (0..6)
                    .map(|n| FrameTimeline {
                        vsync_id: n,
                        presentation: soonest + n * PERIOD,
                        deadline: soonest + (n - 1) * PERIOD,
                    })
                    .collect(),
            };

            let stamp = pacing.next(stamped, Some(&offered), MARGIN);
            pacing.queued(stamped + queued);
            skip = stamp.skip;

            let ready = made(&offered, PERIOD, stamped + queued + TAKEN).unwrap();
            let refresh = match stamp.time {
                Some(AUTO) | None => shown.last().map_or(ready, |last| ready.max(last + PERIOD)),
                Some(time) => ready.max(time as i64 + PERIOD / 2),
            };

            depths += (refresh - soonest + PERIOD / 2) / PERIOD;
            shown.push(refresh);
        }

        let mut drops = 0;
        let mut missed = 0;

        for pair in shown.windows(2) {
            let periods = (pair[1] - pair[0] + PERIOD / 2).div_euclid(PERIOD);

            if periods <= 0 {
                drops += 1;
            } else if periods <= 4 {
                missed += periods as usize - 1;
            }
        }

        (missed, drops, depths as f64 / shown.len() as f64)
    }

    #[test]
    fn recorded_frames_are_never_dropped_and_rarely_miss_a_refresh() {
        // Paced by the frame before alone, these frames went 2.64 periods deep and missed 9
        // refreshes in the same replay. The recording comes from that pacing, whose deep queue
        // made acquiring a buffer wait, so it overstates how late frames are here.
        let (missed, drops, depth) = replay(WINDOW, HYSTERESIS);
        assert_eq!(drops, 0);
        assert!(missed <= 18, "{missed} refreshes missed");
        assert!(depth < 2.25, "{depth:.2} periods deep");

        // Without the hysteresis and with a short window, frames go shallower and miss more.
        let (more, drops, shallower) = replay(8, 0);
        assert_eq!(drops, 0);
        assert!(shallower < depth && more > missed);
    }

    #[test]
    fn median() {
        assert_eq!(super::median(&[]), None);
        assert_eq!(super::median(&[3, 1, 2]), Some(2));
        assert_eq!(super::median(&[4, 1, 3, 2]), Some(3));
    }

    #[test]
    fn without_a_recent_vsync_the_compositor_decides() {
        let mut pacing = Pacing::default();
        let at = 1_000 * MS;

        // Never named a time: the window is left alone.
        assert_eq!(next(&mut pacing, at, None, MARGIN), None);

        let _ = next(&mut pacing, at + MS, Some(&offer(at)), MARGIN);
        pacing.queued(at + 2 * MS);

        // Once a time was named, a frame without one says so.
        assert_eq!(next(&mut pacing, at + PERIOD, None, MARGIN), Some(AUTO));

        let stale = at + 2 * PERIOD + FRESH * PERIOD + MS;
        assert_eq!(
            next(&mut pacing, stale, Some(&offer(at)), MARGIN),
            Some(AUTO)
        );
    }

    #[test]
    fn frames_piling_up_are_left_to_the_compositor() {
        let mut pacing = Pacing::default();
        let at = 1_000 * MS;
        let mut refreshes = Vec::new();

        // Five frames within one period each name a later refresh, up to two past the earliest.
        for n in 0..5 {
            let time = next(&mut pacing, at + MS + n * 100_000, Some(&offer(at)), MARGIN);
            pacing.queued(at + 2 * MS + n * 100_000);
            refreshes.push(time);
        }

        assert_eq!(refresh_of(refreshes[0], at), 2);
        assert_eq!(refresh_of(refreshes[1], at), 3);
        assert_eq!(refresh_of(refreshes[2], at), 4);
        assert_eq!(refreshes[3], Some(AUTO));
    }

    #[test]
    fn past_the_offer_refreshes_follow_the_period() {
        let offered = offer(0);
        let last = offered.timelines.last().unwrap();

        assert_eq!(
            made(&offered, PERIOD, last.deadline + 1),
            Some(last.presentation + PERIOD)
        );
        assert_eq!(made(&offered, PERIOD, 0), Some(2 * PERIOD));
        assert_eq!(period(&offered), Some(PERIOD));
        assert_eq!(
            period(&FrameTimelines {
                vsync: 0,
                timelines: offered.timelines[..1].to_vec(),
            }),
            None
        );
    }

    #[test]
    fn settings() {
        assert!(enabled_by(None));
        assert!(enabled_by(Some("1")));

        for off in ["0", " 0\n", "false", "off"] {
            assert!(!enabled_by(Some(off)), "{off:?} turns it off");
        }

        assert_eq!(window_of(None), WINDOW);
        assert_eq!(window_of(Some("8")), 8);
        assert_eq!(window_of(Some("0")), WINDOW);

        assert_eq!(margin_of(None), MARGIN);
        assert_eq!(margin_of(Some("500")), 500_000);
        assert_eq!(margin_of(Some("x")), MARGIN);
    }

    #[test]
    fn the_queue_note_reaches_the_app() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        let mut stamper = Stamper::default();

        stamper.set_queued(Arc::new(move || {
            let _ = counted.fetch_add(1, Ordering::Relaxed);
        }));
        stamper.set_timelines(Arc::new(|| None), Arc::new(|| {}));

        let _ = stamper
            .pacing
            .lock()
            .unwrap()
            .next(5, Some(&offer(0)), MARGIN);
        stamper.queued().expect("a callback")();

        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert!(
            stamper
                .pacing
                .lock()
                .unwrap()
                .last
                .as_ref()
                .unwrap()
                .queued
                .is_some()
        );
    }
}
