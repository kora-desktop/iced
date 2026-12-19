//! Tells Android which display refresh each frame of a Vulkan window is for.
//!
//! SurfaceFlinger takes one buffer of a window per refresh. A buffer with no present time of its
//! own waits behind the one before it, so once one frame reaches the compositor late, every frame
//! after it is shown a refresh late too, until the app skips one. A buffer that names its present
//! time waits for no other buffer: the compositor shows it at the first refresh at or after
//! that time, and drops it if a newer buffer is due by then.
//!
//! So each frame names a refresh of its own, from those its vsync offered: as many periods past
//! the soonest as the deepest of the last frames needed, so that a frame that is quicker than the
//! one before waits in the queue rather than leave a refresh without a new frame. It never names
//! one sooner than a refresh after the one the frame before it reaches, so no two frames name the
//! same refresh and the compositor never drops one. A frame that is pushed past its own refresh
//! that way asks the window to skip the next vsync, so the frame after it is back at its own
//! refresh: a late frame costs one refresh, not a refresh of latency for every frame after it.
//! The time named is half a refresh before the refresh's expected presentation, so the
//! compositor takes the frame there and not a refresh sooner.
//!
//! Each frame waiting for its refresh holds a swapchain image. Frames never go so deep that the
//! next frame would find every image taken, since acquiring one would then block and the app
//! would miss vsyncs; a frame that still leaves none free skips the next vsync instead.
//!
//! Whether a frame was ready in time is judged by the display too, from the extension's past
//! presentation timing: a frame shown a refresh later than it named moves the frames queued
//! after it along and makes frames go deeper, and frames go a refresh shallower only once their
//! GPU work, not only their queueing, finished a refresh before the compositor took them.
//!
//! The swapchain gets an image more than it would without this, so that frames can wait a refresh
//! longer without the next frame waiting for an image. They do only for a while after a frame
//! was shown late: the late frame already left a refresh without a new frame, so the frames
//! behind it keep the refresh it pushed them to instead of skipping back, and a frame late again
//! in that while is caught by the refresh it has to spare. When a vsync draws no frame while
//! they wait deeper, the next frame takes the refresh left free rather than leave it without a
//! new frame, and frames are back at their own depth.
//!
//! Without a recent vsync to go by (the first frame after a rest, or no frame timeline before
//! Android 13), a frame is left to the compositor as without this.
//!
//! `ICED_PRESENT_TIME=0` (or `setprop debug.iced.present_time 0`) turns it off;
//! `debug.iced.present_margin` sets how long before a refresh's deadline, in microseconds, a frame
//! must be queued to count on it (1000 by default), `debug.iced.present_window` how many of the
//! last frames decide how deep frames go (30 by default), `debug.iced.present_hysteresis` how
//! much sooner, in microseconds, all of them must have been ready for frames to go shallower
//! (2000 by default), `debug.iced.present_feedback 0` stops reading when frames were shown,
//! `debug.iced.present_hold` how long, in milliseconds, frames wait a refresh deeper after one was
//! shown late (1000 by default; 0 never), and `debug.iced.present_extra 0` asks for no extra
//! swapchain image.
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

/// How much sooner than the margin all frames of the window must have been queued, and their
/// GPU work done, for frames to go a refresh shallower. Without it, frames ready near a deadline
/// move frames deeper and shallower again and again, and each move deeper leaves a refresh
/// without a new frame.
const HYSTERESIS: i64 = 2_000_000;

/// How many refreshes old a vsync's timelines may be: the refresh rate may have changed since.
const FRESH: i64 = 4;

/// How many refreshes past the one it goes to a frame may be pushed before it is left to the
/// compositor instead.
const FURTHEST: i64 = 2;

/// How many frames are kept until the display reports when it showed them; it does a few
/// refreshes after.
const SENT: usize = 16;

/// How long frames wait a refresh deeper after one was shown late. Late frames come about once
/// a second while scrolling on a Galaxy S24, rarely two in a quarter of a second.
const HOLD: i64 = 1_000_000_000;

/// Names the refresh of each frame of one surface.
#[derive(Default)]
pub(crate) struct Stamper {
    timelines: Option<TimelineSource>,
    skip: Option<SkipVsync>,
    queued: Option<FrameQueued>,
    told: Option<FrameQueued>,
    pacing: Arc<Mutex<Pacing>>,
    #[cfg(target_os = "android")]
    vulkan: Mutex<Option<Vulkan>>,
}

/// What the stamper reads from the device about its swapchain.
#[cfg(target_os = "android")]
struct Vulkan {
    device: ash::vk::Device,
    timing: ash::google::display_timing::Device,
    swapchains: ash::khr::swapchain::Device,
    swapchain: ash::vk::SwapchainKHR,
    images: Option<usize>,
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
    /// is handed over to be presented, once the frame before it was presented.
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

        // SAFETY: only the swapchain's handle is read.
        let Some(swapchain) = (unsafe { surface.as_hal::<wgpu::hal::api::Vulkan>() })
            .and_then(|surface| surface.raw_native_swapchain())
        else {
            return;
        };

        let mut vulkan = self.vulkan.lock().unwrap_or_else(PoisonError::into_inner);
        let mut pacing = self.pacing.lock().unwrap_or_else(PoisonError::into_inner);

        {
            // SAFETY: the device is only read.
            let Some(device) = (unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }) else {
                return;
            };

            if !device
                .enabled_device_extensions()
                .contains(&ash::google::display_timing::NAME)
            {
                return;
            }

            let raw = device.raw_device();

            if vulkan
                .as_ref()
                .is_none_or(|vulkan| vulkan.device != raw.handle())
            {
                let instance = device.shared_instance().raw_instance();

                *vulkan = Some(Vulkan {
                    device: raw.handle(),
                    timing: ash::google::display_timing::Device::new(instance, raw),
                    swapchains: ash::khr::swapchain::Device::new(instance, raw),
                    swapchain: vk::SwapchainKHR::null(),
                    images: None,
                });
            }
        }

        let Some(vulkan) = vulkan.as_mut() else {
            return;
        };

        // SAFETY: the swapchain is alive, since the caller holds a texture acquired from it, and
        // no other thread uses it now: the frame before was presented already and this one is
        // presented after this returns.
        unsafe {
            if vulkan.swapchain != swapchain {
                vulkan.swapchain = swapchain;
                vulkan.images = vulkan
                    .swapchains
                    .get_swapchain_images(swapchain)
                    .ok()
                    .map(|images| images.len());
                pacing.forget();
            }

            if feedback()
                && let Ok(past) = vulkan.timing.get_past_presentation_timing(swapchain)
            {
                for timing in past {
                    // Unsigned on the wire, the margin is negative when the GPU finished after
                    // the compositor took the frame.
                    pacing.presented(
                        timing.present_id,
                        timing.actual_present_time as i64,
                        timing.earliest_present_time as i64,
                        timing.present_margin as i64,
                    );
                }
            }
        }

        let offered = timelines();
        let at = now();
        pacing.images = vulkan.images;
        pacing.window = window();
        pacing.hysteresis = hysteresis();
        pacing.hold = hold();

        let stamp = pacing.next(at, offered.as_ref(), margin());
        let deepest = pacing.depth.unwrap_or(-1);
        let late = pacing.late;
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
            crate::debug::trace::counter("present pending", stamp.pending as i64);
            crate::debug::trace::counter(
                "present images",
                vulkan.images.map_or(-1, |images| images as i64),
            );
            if let Some((late, gpu)) = late {
                crate::debug::trace::counter("present shown late", late);
                crate::debug::trace::counter("present gpu margin", gpu / 1_000);
            }
        }

        // SAFETY: the surface is only told the time of its next present; its swapchain exists,
        // since the caller holds a texture acquired from it.
        if let Some(surface) = unsafe { surface.as_hal::<wgpu::hal::api::Vulkan>() } {
            surface.set_next_present_time(vk::PresentTimeGOOGLE {
                present_id: stamp.id,
                desired_present_time: time,
            });
        }
    }

    #[cfg(not(target_os = "android"))]
    pub fn stamp(&self, _surface: &wgpu::Surface<'_>, _device: &wgpu::Device) {}
}

/// How many frames `surface` on `device` may queue ahead of the display, `latency` without
/// stamping. Where frames name their refresh, the swapchain gets an image more than the fewest
/// it may have, for a frame waiting a refresh deeper. wgpu asks for one image more than the
/// latency, and Android gives the fewest it may have for any fewer, so `latency + 1` alone
/// often adds none.
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
pub(crate) fn frame_latency(
    device: &wgpu::Device,
    surface: &wgpu::Surface<'_>,
    latency: u32,
) -> u32 {
    if !enabled() || !extra() {
        return latency;
    }

    // SAFETY: the device and the surface are only read.
    let Some(device) = (unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }) else {
        return latency;
    };

    if !device
        .enabled_device_extensions()
        .contains(&ash::google::display_timing::NAME)
    {
        return latency;
    }

    // SAFETY: as above; the handle is only used to read the surface's capabilities.
    let Some(raw) = (unsafe { surface.as_hal::<wgpu::hal::api::Vulkan>() })
        .and_then(|surface| unsafe { surface.raw_native_handle() })
    else {
        return latency;
    };

    let shared = device.shared_instance();
    let surfaces = ash::khr::surface::Instance::new(shared.entry(), shared.raw_instance());

    // SAFETY: the physical device and the surface are alive while `device` and `surface` are.
    let Ok(capabilities) = (unsafe {
        surfaces.get_physical_device_surface_capabilities(device.raw_physical_device(), raw)
    }) else {
        return latency;
    };

    let wanted = more_images(
        latency,
        capabilities.min_image_count,
        capabilities.max_image_count,
    );

    log::info!(
        "present time: frame latency {wanted} (images {}..{}, {latency} without stamping)",
        capabilities.min_image_count,
        capabilities.max_image_count
    );

    wanted
}

#[cfg(not(target_os = "android"))]
pub(crate) fn frame_latency(
    _device: &wgpu::Device,
    _surface: &wgpu::Surface<'_>,
    latency: u32,
) -> u32 {
    latency
}

/// The latency that asks for an image more than the fewest of `min` a swapchain may have, and
/// than `latency` asks for; `latency` when `max` (0 for no limit) allows no more.
fn more_images(latency: u32, min: u32, max: u32) -> u32 {
    let wanted = (latency + 1).max(min);

    if max != 0 && wanted + 1 > max {
        latency
    } else {
        wanted
    }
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
    /// How many frames, this one too, still wait for their refresh when the next vsync comes.
    pending: usize,
    /// They hold every image the next frame could take.
    full: bool,
    /// It takes a refresh a vsync without a frame left free, at this depth, and frames stop
    /// waiting deeper.
    caught: Option<i64>,
}

/// What a stamped frame does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    /// The present time it names, or `None` to leave the window as it is.
    time: Option<u64>,
    /// The next vsync draws nothing: this frame is shown a refresh later than its vsync gives it,
    /// and the next one would be too, or the next frame would find no free image.
    skip: bool,
    /// The id the display reports the frame by.
    id: u32,
    /// How many frames, this one too, still wait for their refresh when the next vsync comes.
    pending: usize,
}

/// A frame sent to be presented.
#[derive(Debug, Clone)]
struct Sent {
    id: u32,
    /// When it was stamped.
    at: i64,
    /// When it was queued.
    queued: Option<i64>,
    /// The refreshes its vsync offered, when it went by them.
    offered: Option<FrameTimelines>,
    /// The expected presentation of the refresh it counted on: the one it names, or for a frame
    /// left to the compositor, the one after the refresh of the frame before.
    counted: Option<i64>,
    /// How many periods past its soonest refresh it needed by when it was queued, and with time
    /// to spare; known at the next stamp.
    need: Option<(i64, i64)>,
    /// Its lead and need were taken into account.
    noted: bool,
    /// Its need went into the window.
    weighed: bool,
    /// What the display reported of it was taken into account.
    judged: bool,
    /// The refresh the display showed it at.
    shown: Option<i64>,
    /// How long before the compositor took it its GPU work finished.
    gpu: Option<i64>,
}

/// Where the frames of a surface go.
#[derive(Debug)]
struct Pacing {
    /// The last frames, newest last.
    sent: VecDeque<Sent>,
    /// The id of the last frame.
    id: u32,
    /// How long the last frames took from their stamp to being queued, newest last.
    leads: Vec<i64>,
    /// How many periods past the soonest refresh of its vsync each of the last frames needed,
    /// newest last: ready `margin` before the deadline, and `margin + hysteresis` before it.
    needs: VecDeque<(i64, i64)>,
    /// How many frames `needs` keeps.
    window: usize,
    /// How much sooner than `margin` all frames of the window must have been ready for frames
    /// to go a refresh shallower.
    hysteresis: i64,
    /// How many periods past the soonest refresh of their vsync frames go, once one named a time.
    depth: Option<i64>,
    /// Whether a frame ever named a time, after which every frame must name one.
    named: bool,
    /// How many images the swapchain has.
    images: Option<usize>,
    /// Whether the display reports when it showed frames, after which their needs wait for it.
    reported: bool,
    /// The period of the last offer.
    period: Option<i64>,
    /// How many refreshes after the one it counted on the frame reported last was shown, and how
    /// long before the compositor took it its GPU work finished.
    late: Option<(i64, i64)>,
    /// How long frames wait deeper after one was shown late.
    hold: i64,
    /// How deep frames go, and until when, since a frame was shown late.
    held: Option<(i64, i64)>,
}

impl Default for Pacing {
    fn default() -> Self {
        Self {
            sent: VecDeque::new(),
            id: 0,
            leads: Vec::new(),
            needs: VecDeque::new(),
            window: WINDOW,
            hysteresis: HYSTERESIS,
            depth: None,
            named: false,
            images: None,
            reported: false,
            period: None,
            late: None,
            hold: HOLD,
            held: None,
        }
    }
}

impl Pacing {
    /// What to do with the frame stamped `now`, drawn for the vsync that offered `offered`.
    fn next(&mut self, now: i64, offered: Option<&FrameTimelines>, margin: i64) -> Stamp {
        self.note(now, margin);

        let plan = offered.and_then(|offered| self.plan(now, offered, margin));

        self.id = self.id.wrapping_add(1).max(1);
        self.sent.push_back(Sent {
            id: self.id,
            at: now,
            queued: None,
            offered: offered.cloned().filter(|_| plan.is_some()),
            counted: plan.map(|plan| plan.reached),
            need: None,
            noted: false,
            weighed: false,
            judged: false,
            shown: None,
            gpu: None,
        });

        while self.sent.len() > SENT {
            // Never reported: what its queueing says is all there is.
            if let Some(old) = self.sent.pop_front()
                && !old.weighed
                && let Some(need) = old.need
            {
                self.weigh(need);
            }
        }

        if let Some(plan) = plan {
            self.depth = Some(plan.depth);
            self.period = Some(plan.period);

            if let Some(caught) = plan.caught {
                self.depth = Some(caught);
                self.held = None;

                for need in &mut self.needs {
                    *need = (need.0.min(caught), need.1.min(caught));
                }
            }
        }

        let skip = plan.is_some_and(|plan| plan.pushed || plan.full);
        let pending = plan.map_or(0, |plan| plan.pending);

        match plan {
            Some(Plan {
                named: true,
                reached,
                period,
                ..
            }) => {
                self.named = true;

                Stamp {
                    time: Some((reached - period / 2).max(1) as u64),
                    skip,
                    id: self.id,
                    pending,
                }
            }
            _ => Stamp {
                time: self.named.then_some(AUTO),
                skip,
                id: self.id,
                pending,
            },
        }
    }

    /// Takes the frames sent so far into account: the lead and need of the last, now that it
    /// was queued (or is queued later than `now`), and the needs of those the display reported.
    fn note(&mut self, now: i64, margin: i64) {
        let hysteresis = self.hysteresis;
        let mut weigh = None;

        if let Some(last) = self.sent.back_mut()
            && !last.noted
        {
            last.noted = true;

            if let Some(queued) = last.queued {
                if self.leads.len() == LEADS {
                    let _ = self.leads.remove(0);
                }

                self.leads.push((queued - last.at).max(0));
            }

            // A frame not queued yet is queued later than now.
            let queued = last.queued.unwrap_or(now);

            last.need = last.offered.as_ref().and_then(|offered| {
                let period = period(offered)?;
                let reached = made(offered, period, queued + margin)?;
                let easily = made(offered, period, queued + margin + hysteresis)?;

                Some((
                    depth(offered, period, reached),
                    depth(offered, period, easily),
                ))
            });

            if !self.reported {
                last.weighed = true;
                weigh = last.need;
            }
        }

        if let Some(need) = weigh {
            self.weigh(need);
        }

        if !self.reported {
            return;
        }

        // A frame the display showed later than its queueing and the frame before it allow
        // needed that much more; one whose GPU work finished late had no time to spare.
        let reaches = self.reaches(now, margin, None);
        let mut needs = Vec::new();
        let mut held = None;

        for (sent, (expected, _)) in self.sent.iter_mut().zip(reaches) {
            if sent.judged || !sent.noted {
                continue;
            }

            let (Some(shown), Some(offered)) = (sent.shown, &sent.offered) else {
                continue;
            };

            let Some(period) = period(offered) else {
                continue;
            };

            let (need, easily) = sent.need.unwrap_or((0, 0));
            let shown_at = depth(offered, period, shown);
            let late = expected.is_some_and(|expected| shown > expected + period / 2);
            let need = if late { need.max(shown_at) } else { need };
            let ready = sent.gpu.map_or(shown_at, |gpu| {
                shown_at - (gpu - hysteresis).div_euclid(period).max(0)
            });

            sent.judged = true;

            if late {
                held = held.max(Some(shown_at));
            }

            // Weighed by its queueing before the display reported any frame: only lateness adds.
            if !sent.weighed {
                sent.weighed = true;
                needs.push((need, easily.max(need).max(ready)));
            } else if late {
                needs.push((need, need));
            }
        }

        for need in needs {
            self.weigh(need);
        }

        if let Some(depth) = held
            && self.hold > 0
        {
            let deeper = self.held.filter(|(_, until)| *until > now).map(|(d, _)| d);

            self.held = Some((depth.max(deeper.unwrap_or(0)), now + self.hold));
        }
    }

    /// Adds a frame's need to the window.
    fn weigh(&mut self, need: (i64, i64)) {
        while self.needs.len() >= self.window {
            let _ = self.needs.pop_front();
        }

        self.needs.push_back(need);
    }

    /// For each frame sent, the refresh it should reach by when it was queued and the frame
    /// before it, and the one it reaches: the display's word, once it reported the frame.
    /// `offered`, the refreshes of the frame being stamped, places frames that had none.
    fn reaches(
        &self,
        now: i64,
        margin: i64,
        offered: Option<(&FrameTimelines, i64)>,
    ) -> Vec<(Option<i64>, Option<i64>)> {
        let mut before: Option<i64> = None;

        self.sent
            .iter()
            .map(|sent| {
                let queued = sent.queued.unwrap_or(now) + margin;
                let by_queue = sent
                    .offered
                    .as_ref()
                    .and_then(|offered| made(offered, period(offered)?, queued))
                    .or_else(|| {
                        offered.and_then(|(offered, period)| made(offered, period, queued))
                    });
                let period = sent
                    .offered
                    .as_ref()
                    .and_then(period)
                    .or(self.period)
                    .or(offered.map(|(_, period)| period));

                let mut expected = match (sent.counted, by_queue) {
                    (Some(counted), Some(queued)) => Some(counted.max(queued)),
                    (counted, queued) => counted.or(queued),
                };

                // Shown in order, one a refresh.
                if let (Some(before), Some(period)) = (before, period) {
                    expected = Some(expected.map_or(before + period, |e| e.max(before + period)));
                }

                let reached = sent.shown.or(expected);
                before = reached;

                (expected, reached)
            })
            .collect()
    }

    /// Where the frame stamped `now` goes; `None` without a recent offer.
    fn plan(&self, now: i64, offered: &FrameTimelines, margin: i64) -> Option<Plan> {
        let period = period(offered)?;

        if now - offered.vsync > FRESH * period {
            return None;
        }

        let soonest = offered.timelines.first()?.presentation;

        // As deep as the deepest of the last frames needed: a frame that needs less waits in
        // the queue rather than leave the refresh after it without a frame. Frames go deeper as
        // soon as one needed it, and shallower once all of the window had time to spare.
        let mut deep = match self.depth {
            None => {
                let lead = median(&self.leads).unwrap_or(FIRST_LEAD);

                depth(offered, period, made(offered, period, now + lead + margin)?)
            }
            Some(deep) => {
                let needed = self.needs.iter().map(|need| need.0).max().unwrap_or(deep);
                let easily = self.needs.iter().map(|need| need.1).max().unwrap_or(deep);

                if needed > deep {
                    needed
                } else {
                    deep.min(easily)
                }
            }
        };

        // A while after a frame was shown late, frames keep the refresh it pushed them to.
        let held = self
            .held
            .filter(|(_, until)| *until > now)
            .map(|(held, _)| held);

        if let Some(held) = held {
            deep = deep.max(held);
        }

        // The next frame takes its image at the next vsync at the soonest, once this one is
        // queued. Each frame still waiting for its refresh then holds one, and the frame on
        // screen another; one must be left free. A frame waits until half a period before its
        // refresh.
        let acquire = (offered.vsync + period).max(now);
        let room = self.images.map(|images| images as i64 - 2);

        if let Some(room) = room {
            let latest = acquire + room * period + period / 2;

            deep = deep.min((latest - soonest).div_euclid(period).max(0));
        }

        // Never a refresh whose deadline has passed.
        let earliest = made(offered, period, now + margin)?;
        let floor = earliest.max(soonest + deep * period);

        // The refresh the last frame reaches.
        let reaches = self.reaches(now, margin, Some((offered, period)));
        let reached = reaches.last().and_then(|(_, reached)| *reached);

        // Refreshes of offers from different vsyncs differ by a few microseconds.
        let mut caught = None;
        let refresh = match reached {
            Some(reached) if reached + period > floor + period / 2 => reached + period,
            // A vsync drew no frame while frames wait deeper: this one takes the refresh it left,
            // a refresh shallower than its own but no shallower than before the late frame.
            Some(reached)
                if held.is_some()
                    && reached + period < floor - period / 2
                    && reached + period > earliest - period / 2
                    && reached + period > soonest + (deep - 1) * period - period / 2 =>
            {
                caught = Some(depth(offered, period, reached + period));
                reached + period
            }
            _ => floor,
        };

        let waiting = |refresh: i64| refresh - period / 2 > acquire;
        let pending = self
            .sent
            .iter()
            .zip(&reaches)
            .filter(|(sent, (_, reached))| sent.shown.is_none() && reached.is_some_and(waiting))
            .count()
            + usize::from(waiting(refresh));

        Some(Plan {
            named: refresh - floor <= FURTHEST * period,
            reached: refresh,
            period,
            depth: deep,
            pushed: refresh > floor + period / 2,
            pending,
            full: room.is_some_and(|room| pending as i64 > room),
            caught,
        })
    }

    /// Notes that the frame last stamped was queued `at`.
    fn queued(&mut self, at: i64) {
        if let Some(last) = self.sent.back_mut() {
            let _ = last.queued.get_or_insert(at);
        }
    }

    /// Notes that the display showed frame `id` at `actual`, and how long before the compositor
    /// took it its GPU work finished: `margin`, after `actual - earliest` was taken off it.
    fn presented(&mut self, id: u32, actual: i64, earliest: i64, margin: i64) {
        // An invalid report has no times.
        if actual <= 0 {
            return;
        }

        let fallback = self.period;
        let Some(sent) = self.sent.iter_mut().find(|sent| sent.id == id) else {
            return;
        };

        let period = sent.offered.as_ref().and_then(period).or(fallback);
        let base = sent.counted.or_else(|| {
            sent.offered
                .as_ref()
                .and_then(|offered| offered.timelines.first())
                .map(|soonest| soonest.presentation)
        });

        // On the grid of the refreshes offered, which the display's clock is a little off.
        let shown = match (base, period) {
            (Some(base), Some(period)) => {
                base + (actual - base + period / 2).div_euclid(period) * period
            }
            _ => actual,
        };
        let gpu = margin + (actual - earliest).max(0);

        sent.shown = Some(shown);
        sent.gpu = Some(gpu);
        self.reported = true;

        if let (Some(counted), Some(period)) = (sent.counted, period) {
            self.late = Some(((shown - counted + period / 2).div_euclid(period), gpu));
        }
    }

    /// Forgets the frames sent: a new swapchain reports none of them.
    fn forget(&mut self) {
        self.sent.clear();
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
fn feedback() -> bool {
    static FEEDBACK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

    *FEEDBACK.get_or_init(|| {
        enabled_by(crate::raster::property(c"debug.iced.present_feedback").as_deref())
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
fn extra() -> bool {
    static EXTRA: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

    *EXTRA
        .get_or_init(|| enabled_by(crate::raster::property(c"debug.iced.present_extra").as_deref()))
}

#[cfg(target_os = "android")]
fn hold() -> i64 {
    static HOLD: std::sync::OnceLock<i64> = std::sync::OnceLock::new();

    *HOLD.get_or_init(|| hold_of(crate::raster::property(c"debug.iced.present_hold").as_deref()))
}

/// How long `setting`, in milliseconds, asks frames to wait deeper after a late one.
fn hold_of(setting: Option<&str>) -> i64 {
    setting
        .and_then(|setting| setting.trim().parse::<i64>().ok())
        .filter(|hold| (0..=60_000).contains(hold))
        .map_or(HOLD, |hold| hold * 1_000_000)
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

    /// How a replay went.
    #[derive(Debug, Default)]
    struct Replayed {
        /// Refreshes that went without a new frame.
        missed: usize,
        /// Frames the compositor dropped.
        drops: usize,
        /// How many periods past their vsync's soonest refresh frames were shown, on average.
        depth: f64,
        /// Frames that found no free image: every image held by the frame on screen or one
        /// waiting for its refresh.
        blocked: usize,
        /// The most frames waiting for their refresh when a frame took its image.
        waiting: usize,
    }

    /// What a phone shows of the 1,339 recorded frames (see the recording's header), each queued
    /// `later` after it was, when paced so with a swapchain of `images` images. Each skip drops
    /// the next recorded frame. With `reported`, the display reports each frame a refresh after
    /// it showed it, its GPU work done 6 ms after it was queued; `slow` frames are shown a
    /// refresh after they could be, as when the compositor or the GPU is late.
    fn replay(
        mut pacing: Pacing,
        later: i64,
        images: Option<usize>,
        reported: bool,
        slow: impl Fn(usize) -> bool,
    ) -> Replayed {
        const TAKEN: i64 = 300_000;
        const GPU: i64 = 6 * MS;

        // A swapchain the pacing does not know of has four images.
        let all = images.unwrap_or(4);
        pacing.images = images;

        let mut sent: Vec<(u32, i64, i64)> = Vec::new();
        let mut queues: Vec<i64> = Vec::new();
        let mut own: Vec<i64> = Vec::new();
        let mut shown: Vec<i64> = Vec::new();
        let mut held: Vec<i64> = Vec::new();
        let mut told = 0;
        let mut depths = 0;
        let mut skip = false;
        let mut replayed = Replayed::default();

        for (n, line) in include_str!("present_time_recorded.csv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let [stamped, soonest, queued] =
                [0, 1, 2].map(|n| line.split(',').nth(n).unwrap().parse::<i64>().unwrap() * 1_000);

            if std::mem::take(&mut skip) {
                continue;
            }

            let soonest = stamped + soonest;
            let queued = stamped + queued + later;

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

            // The image this frame draws into: taken at its vsync, once the frame before is
            // queued, and before it is stamped. One is on screen, the rest wait for their
            // refresh.
            let acquired = offered
                .vsync
                .max(queues.last().copied().unwrap_or(0))
                .min(stamped);
            let waiting = held.iter().filter(|held| **held > acquired).count();
            replayed.waiting = replayed.waiting.max(waiting);

            // Every image taken: it waits until the compositor takes the first frame waiting,
            // and so does all of the frame after.
            let mut stamped = stamped;
            let mut queued = queued;

            if waiting + 1 >= all {
                replayed.blocked += 1;

                let freed = held.iter().filter(|held| **held > acquired).min().unwrap();
                stamped += freed - acquired;
                queued += freed - acquired;
            }

            if reported {
                while let Some((id, at, queued)) = sent.get(told).copied() {
                    if at + PERIOD > stamped {
                        break;
                    }

                    let latched = at - PERIOD;
                    pacing.presented(id, at, at, latched - (queued + GPU));
                    told += 1;
                }
            }

            let stamp = pacing.next(stamped, Some(&offered), MARGIN);
            pacing.queued(queued);
            skip = stamp.skip;

            let ready = made(&offered, PERIOD, queued + TAKEN).unwrap();
            let refresh = match stamp.time {
                Some(AUTO) | None => shown.last().map_or(ready, |last| ready.max(last + PERIOD)),
                Some(time) => ready.max(time as i64 + PERIOD / 2),
            };

            // Two frames due at the same refresh: the compositor drops the older.
            if own.last().is_some_and(|last| refresh <= *last) {
                replayed.drops += 1;
            }

            own.push(refresh);

            // A slow frame is shown a refresh late, and every frame behind it is shown in order.
            let refresh = (refresh + if slow(n) { PERIOD } else { 0 })
                .max(shown.last().map_or(0, |last| last + PERIOD));

            depths += (refresh - soonest + PERIOD / 2) / PERIOD;
            shown.push(refresh);
            held.push(refresh - PERIOD / 2);
            queues.push(queued);
            sent.push((stamp.id, refresh, queued));
        }

        for pair in shown.windows(2) {
            let periods = (pair[1] - pair[0] + PERIOD / 2).div_euclid(PERIOD);

            if periods <= 4 {
                replayed.missed += periods as usize - 1;
            }
        }

        replayed.depth = depths as f64 / shown.len() as f64;
        replayed
    }

    fn paced(window: usize, hysteresis: i64) -> Pacing {
        Pacing {
            window,
            hysteresis,
            ..Pacing::default()
        }
    }

    #[test]
    fn recorded_frames_are_never_dropped_and_rarely_miss_a_refresh() {
        // Paced by the frame before alone, these frames went 2.64 periods deep and missed 9
        // refreshes in the same replay. The recording comes from that pacing, whose deep queue
        // made acquiring a buffer wait, so it overstates how late frames are here.
        let replayed = replay(paced(WINDOW, HYSTERESIS), 0, None, false, |_| false);
        assert_eq!(replayed.drops, 0);
        assert!(replayed.missed <= 18, "{replayed:?}");
        assert!(replayed.depth < 2.64, "{replayed:?}");

        // Without the hysteresis and with a short window, frames go shallower and miss more.
        let shallower = replay(paced(8, 0), 0, None, false, |_| false);
        assert_eq!(shallower.drops, 0);
        assert!(shallower.depth < replayed.depth && shallower.missed > replayed.missed);
    }

    #[test]
    fn recorded_frames_leave_an_image_free() {
        // Paced by need alone, frames went so deep that a frame found every image of a
        // four-image swapchain taken 455 times; with the cap, once. The recording was made with
        // such waits, so it has frames stamped late in their vsync and needing more than they
        // would; frames that cannot go that deep miss more refreshes in the replay than they
        // would on a phone.
        let uncapped = replay(paced(WINDOW, HYSTERESIS), 0, None, false, |_| false);
        let capped = replay(paced(WINDOW, HYSTERESIS), 0, Some(4), false, |_| false);
        println!("REPLAY uncapped {uncapped:?}\nREPLAY capped {capped:?}");

        assert!(uncapped.blocked > 400, "{uncapped:?}");
        assert!(capped.blocked <= 1, "{capped:?}");
        assert!(capped.depth < uncapped.depth);
        assert_eq!(uncapped.drops + capped.drops, 0);
    }

    #[test]
    fn reported_frames_keep_an_image_free_when_frames_are_shown_late() {
        // One frame in a hundred is shown a refresh late however early it was queued, and the
        // frames behind it too. Only the display's report says so.
        let slow = |n: usize| n % 100 == 50;

        let unreported = replay(paced(WINDOW, HYSTERESIS), 0, Some(4), false, slow);
        let reported = replay(paced(WINDOW, HYSTERESIS), 0, Some(4), true, slow);
        println!("REPLAY slow unreported {unreported:?}\nREPLAY slow reported {reported:?}");

        assert_eq!(unreported.drops + reported.drops, 0);
        assert!(
            reported.blocked * 10 < unreported.blocked,
            "{reported:?} {unreported:?}"
        );
    }

    /// Frames each stamped 1 ms after their vsync and queued 2 ms after that, one vsync after
    /// another from `at`, with `pacing`; what each named, in periods past its own vsync.
    fn steady(pacing: &mut Pacing, at: i64, frames: i64) -> Vec<(i64, Stamp)> {
        (0..frames)
            .map(|n| {
                let vsync = at + n * PERIOD;
                let stamp = pacing.next(vsync + MS, Some(&offer(vsync)), MARGIN);
                pacing.queued(vsync + 3 * MS);

                (refresh_of(stamp.time, vsync), stamp)
            })
            .collect()
    }

    #[test]
    fn frames_never_go_so_deep_that_they_hold_every_image() {
        // Frames needed three periods past their soonest refresh: with four images, frames
        // waiting would hold three, and the next frame would wait for an image.
        let deep = || Pacing {
            depth: Some(3),
            needs: VecDeque::from([(3, 3)]),
            ..Pacing::default()
        };

        let mut uncapped = deep();
        let named = steady(&mut uncapped, 1_000 * MS, 10);
        assert!(named.iter().all(|(refresh, _)| *refresh == 5), "{named:?}");
        assert!(named.last().unwrap().1.pending >= 3);

        // The next vsync is a period on, and a frame waits until half a period before its
        // refresh: frames name at most 2.5 periods past it, which leaves two waiting.
        let mut capped = Pacing {
            images: Some(4),
            ..deep()
        };
        let named = steady(&mut capped, 1_000 * MS, 10);
        assert!(named.iter().all(|(refresh, _)| *refresh == 3), "{named:?}");
        assert!(
            named
                .iter()
                .all(|(_, stamp)| stamp.pending <= 2 && !stamp.skip)
        );
        assert_eq!(capped.depth, Some(1));
    }

    #[test]
    fn a_frame_that_would_leave_no_image_free_skips_the_next_vsync() {
        let at = 1_000 * MS;

        // Frames two periods past their soonest refresh, before the swapchain was known.
        let mut pacing = Pacing {
            depth: Some(2),
            needs: VecDeque::from([(2, 2)]),
            ..Pacing::default()
        };
        let named = steady(&mut pacing, at, 3);
        assert!(named.iter().all(|(refresh, _)| *refresh == 4), "{named:?}");

        // With four images, the next frame goes a period less deep, but still after the third,
        // and three would wait at the next vsync: it skips it.
        pacing.images = Some(4);

        let vsync = at + 3 * PERIOD;
        let stamp = pacing.next(vsync + MS, Some(&offer(vsync)), MARGIN);
        assert_eq!(refresh_of(stamp.time, vsync), 4);
        assert_eq!(pacing.depth, Some(1));
        assert!(stamp.pending == 3 && stamp.skip, "{stamp:?}");
    }

    #[test]
    fn a_frame_shown_late_makes_frames_go_deeper_behind_it() {
        let at = 1_000 * MS;
        let mut pacing = Pacing::default();

        let named = steady(&mut pacing, at, 4);
        assert!(named.iter().all(|(refresh, _)| *refresh == 2));

        // Queued in time, the second frame was shown a refresh late all the same, and the third
        // and fourth behind it.
        for n in 1..4 {
            let sent = &pacing.sent[n];
            let shown = sent.counted.unwrap() + PERIOD;
            pacing.presented(sent.id, shown, shown, 0);
        }

        assert_eq!(pacing.late, Some((1, 0)));

        // The second needed a refresh more, so frames go a period deeper: the next names the
        // refresh after the fourth's, and none goes without a new frame.
        let vsync = at + 4 * PERIOD;
        let stamp = pacing.next(vsync + MS, Some(&offer(vsync)), MARGIN);
        assert_eq!(refresh_of(stamp.time, vsync), 3);
        assert!(!stamp.skip);
        assert_eq!(pacing.depth, Some(1));

        // Without the report, it would have named the fourth's refresh.
        let mut unreported = Pacing::default();
        let _ = steady(&mut unreported, at, 4);
        let stamp = unreported.next(vsync + MS, Some(&offer(vsync)), MARGIN);
        assert_eq!(refresh_of(stamp.time, vsync), 2);
    }

    #[test]
    fn frames_go_shallower_only_once_their_gpu_work_was_done_in_time() {
        let at = 1_000 * MS;

        // Frames a period past their soonest refresh, queued with time to spare.
        let shallower = |gpu: i64| {
            let mut pacing = Pacing {
                window: 4,
                depth: Some(1),
                ..Pacing::default()
            };
            let mut vsync = at;

            for _ in 0..12 {
                let stamp = pacing.next(vsync + MS, Some(&offer(vsync)), MARGIN);
                pacing.queued(vsync + 3 * MS);

                let sent = pacing.sent.back().unwrap();
                let shown = sent.counted.unwrap();
                let id = sent.id;
                pacing.presented(id, shown, shown, gpu);

                vsync += if stamp.skip { 2 } else { 1 } * PERIOD;
            }

            pacing.depth
        };

        // The GPU finished 4 ms before the compositor took each: a period sooner, it would not
        // have.
        assert_eq!(shallower(4 * MS), Some(1));

        // 11 ms before: a period sooner, it would have, with 2.7 ms to spare.
        assert_eq!(shallower(11 * MS), Some(0));
    }

    /// Frames stamped 1 ms after each vsync from `vsync` and queued 2 ms after, `frames` of them,
    /// with `skipped` vsyncs drawing none; the refreshes named, in periods after `at`, the vsync
    /// after the last, and the frames that skipped the next vsync.
    fn run(
        pacing: &mut Pacing,
        at: i64,
        mut vsync: i64,
        frames: usize,
        skipped: &[usize],
    ) -> (Vec<i64>, i64, Vec<usize>) {
        let mut refreshes = Vec::new();
        let mut skips = Vec::new();

        for n in 0..frames {
            if skipped.contains(&n) {
                vsync += PERIOD;
            }

            let stamp = pacing.next(vsync + MS, Some(&offer(vsync)), MARGIN);
            pacing.queued(vsync + 3 * MS);
            refreshes.push(refresh_of(stamp.time, at));
            vsync += if stamp.skip { 2 } else { 1 } * PERIOD;

            if stamp.skip {
                skips.push(n);
            }
        }

        (refreshes, vsync, skips)
    }

    /// Refreshes between those named that have no new frame.
    fn missed(refreshes: &[i64]) -> i64 {
        refreshes.windows(2).map(|pair| pair[1] - pair[0] - 1).sum()
    }

    /// Reports the second to fourth of the frames `pacing` sent as shown a refresh late.
    fn second_shown_late(pacing: &mut Pacing) {
        for n in 1..4 {
            let sent = &pacing.sent[n];
            let shown = sent.counted.unwrap() + PERIOD;
            pacing.presented(sent.id, shown, shown, 0);
        }
    }

    #[test]
    fn after_a_late_frame_frames_wait_deeper_for_the_hold_then_skip_back() {
        let at = 1_000 * MS;
        let after = |hold: i64| {
            let mut pacing = Pacing {
                images: Some(5),
                hold,
                ..Pacing::default()
            };
            let (before, vsync, _) = run(&mut pacing, at, at, 4, &[]);
            assert_eq!(before, vec![2, 3, 4, 5]);
            second_shown_late(&mut pacing);

            // The fourth frame is on the refresh after the one it named, so the frames after go
            // a refresh deeper with no refresh left without a frame, until one skips a vsync and
            // they are back at their own.
            let (refreshes, _, skips) = run(&mut pacing, at, vsync, 200, &[]);
            assert_eq!(missed(&refreshes), 0, "{refreshes:?}");
            assert_eq!(refreshes[0], 7);
            assert_eq!(skips.len(), 1, "{skips:?}");
            assert_eq!(pacing.depth, Some(0));

            skips[0]
        };

        // Without the hold, the window of 30 frames, weighed once 16 newer were sent; with it, a
        // second of frames.
        let unheld = after(0);
        let held = after(HOLD);
        assert!((44..=48).contains(&unheld), "{unheld}");
        assert!((116..=124).contains(&held), "{held}");
    }

    #[test]
    fn a_vsync_without_a_frame_while_frames_wait_deeper_leaves_no_refresh_free() {
        let at = 1_000 * MS;
        let mut pacing = Pacing {
            images: Some(5),
            ..Pacing::default()
        };
        let (_, vsync, _) = run(&mut pacing, at, at, 4, &[]);
        second_shown_late(&mut pacing);

        // The sixth vsync draws nothing: the frame of the seventh takes the refresh the sixth's
        // would have, a refresh less deep, and frames stay there.
        let (refreshes, _, _) = run(&mut pacing, at, vsync, 12, &[5]);
        assert_eq!(missed(&refreshes), 0, "{refreshes:?}");
        assert_eq!(pacing.held, None);
        assert_eq!(pacing.depth, Some(0));

        // Waiting at their own depth, a vsync without a frame leaves a refresh without one.
        let mut unheld = Pacing::default();
        let (refreshes, _, _) = run(&mut unheld, at, at, 12, &[5]);
        assert_eq!(missed(&refreshes), 1, "{refreshes:?}");
    }

    #[test]
    fn frames_with_an_image_more_and_a_late_burst_miss_fewer_refreshes() {
        // A frame now and then, and for two seconds one in 30, is shown a refresh late however
        // early it was queued, and the frames behind it too.
        let slow = |n: usize| n % 250 == 100 || (500..740).contains(&n) && n % 30 == 0;
        let paced = |hold: i64| Pacing {
            hold,
            ..paced(WINDOW, HYSTERESIS)
        };

        let four = replay(paced(0), 0, Some(4), true, slow);
        let unheld = replay(paced(0), 0, Some(5), true, slow);
        let held = replay(paced(HOLD), 0, Some(5), true, slow);
        println!(
            "REPLAY burst four {four:?}\nREPLAY burst unheld {unheld:?}\nREPLAY burst held {held:?}"
        );

        assert_eq!(four.drops + unheld.drops + held.drops, 0);
        assert!(held.blocked <= four.blocked, "{held:?} {four:?}");
        assert!(held.missed < four.missed, "{held:?} {four:?}");
        assert!(held.missed <= unheld.missed, "{held:?} {unheld:?}");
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
    fn an_image_more_than_the_fewest() {
        // wgpu asks for latency + 1 images.
        assert_eq!(more_images(2, 4, 64), 4);
        assert_eq!(more_images(2, 3, 0), 3);
        assert_eq!(more_images(2, 2, 0), 3);
        assert_eq!(more_images(2, 2, 3), 2);
        assert_eq!(more_images(2, 4, 4), 2);
    }

    #[test]
    fn hold_setting() {
        assert_eq!(hold_of(None), HOLD);
        assert_eq!(hold_of(Some("250")), 250 * MS);
        assert_eq!(hold_of(Some("0")), 0);
        assert_eq!(hold_of(Some("-1")), HOLD);
        assert_eq!(hold_of(Some("x")), HOLD);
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
                .sent
                .back()
                .unwrap()
                .queued
                .is_some()
        );
    }
}
