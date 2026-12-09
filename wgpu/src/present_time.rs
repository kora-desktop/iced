//! Gives each frame of an Android Vulkan window the time it was drawn at as its present time.
//!
//! SurfaceFlinger takes one buffer of a window per vsync. A buffer that arrives just after it
//! woke waits for the next vsync, and while the program draws a frame per vsync every buffer
//! behind it waits too: the window then runs a vsync late until a frame is skipped. A buffer
//! that names its own present time is not held that way. SurfaceFlinger shows the newest
//! buffer that is due and drops the one before it, so a late frame costs one frame and the
//! ones after it are on time again.
//!
//! `ICED_PRESENT_TIME=0` (or `setprop debug.iced.present_time 0`) leaves the time to Android.

/// Whether `setting` leaves frames their present time: anything but an explicit off.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn enabled(setting: Option<&str>) -> bool {
    !matches!(setting.map(str::trim), Some("0" | "false" | "off"))
}

/// The present time of a frame drawn `now` nanoseconds into the monotonic clock. Never 0,
/// which Android reads as no time given.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn desired(now: u64) -> u64 {
    now.max(1)
}

/// Stamps the frame `surface` presents next. Does nothing unless the surface is a Vulkan
/// one whose device has `VK_GOOGLE_display_timing`.
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
pub(crate) fn stamp(surface: &wgpu::Surface<'_>, device: &wgpu::Device) {
    use ash::vk;
    use std::sync::OnceLock;

    static ENABLED: OnceLock<bool> = OnceLock::new();

    let on = *ENABLED.get_or_init(|| {
        let setting = std::env::var("ICED_PRESENT_TIME")
            .ok()
            .or_else(|| crate::raster::property(c"debug.iced.present_time"));

        enabled(setting.as_deref())
    });

    if !on {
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

    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };

    // SAFETY: `now` is a valid timespec to write to.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) } != 0 {
        return;
    }

    let now = (now.tv_sec as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(now.tv_nsec as u64);

    // SAFETY: the surface is only told the time of its next present; its swapchain exists,
    // since the caller holds a texture acquired from it.
    if let Some(surface) = unsafe { surface.as_hal::<wgpu::hal::api::Vulkan>() } {
        surface.set_next_present_time(vk::PresentTimeGOOGLE {
            present_id: 0,
            desired_present_time: desired(now),
        });
    }
}

#[cfg(not(target_os = "android"))]
pub(crate) fn stamp(_surface: &wgpu::Surface<'_>, _device: &wgpu::Device) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_stamped_unless_turned_off() {
        assert!(enabled(None));
        assert!(enabled(Some("1")));
        assert!(enabled(Some("")));

        for off in ["0", " 0\n", "false", "off"] {
            assert!(!enabled(Some(off)), "{off:?} turns the stamp off");
        }
    }

    #[test]
    fn a_stamp_is_never_the_zero_android_ignores() {
        assert_eq!(desired(0), 1);
        assert_eq!(desired(7_261_862_609_000), 7_261_862_609_000);
    }
}
