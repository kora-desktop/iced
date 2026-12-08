//! Named sections in the system trace: Perfetto and systrace on Android, signposts in the
//! Points of Interest track of Instruments on iOS.
//!
//! A section costs one check while no trace records the app; elsewhere it costs nothing.

/// Starts a section that ends when the returned value drops.
pub fn section(name: &str) -> Section {
    Section::begin(name)
}

/// Runs `f` inside a section called `name`.
pub fn with<T>(name: &str, f: impl FnOnce() -> T) -> T {
    let _section = section(name);
    f()
}

/// Marks an instant called `name`, such as a window's first frame on screen.
pub fn mark(name: &str) {
    #[cfg(target_os = "ios")]
    ios::event(name);
    #[cfg(target_os = "android")]
    drop(section(name));
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let _ = name;
}

/// A section of the system trace, ended on drop.
#[derive(Debug)]
#[must_use = "the section ends when this drops"]
pub struct Section {
    #[cfg(target_os = "android")]
    open: bool,
    #[cfg(target_os = "ios")]
    id: u64,
}

#[cfg(target_os = "android")]
impl Section {
    fn begin(name: &str) -> Self {
        // SAFETY: plain NDK calls; the name is a NUL-terminated copy that outlives the call.
        let open = unsafe { ffi::ATrace_isEnabled() };
        if open {
            let name = std::ffi::CString::new(name.replace('\0', " ")).unwrap_or_default();
            unsafe { ffi::ATrace_beginSection(name.as_ptr()) };
        }
        Self { open }
    }
}

#[cfg(target_os = "ios")]
impl Section {
    fn begin(name: &str) -> Self {
        Self {
            id: ios::begin(name),
        }
    }
}

#[cfg(target_os = "ios")]
impl Drop for Section {
    fn drop(&mut self) {
        ios::end(self.id);
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Section {
    fn begin(_name: &str) -> Self {
        Self {}
    }
}

#[cfg(target_os = "android")]
impl Drop for Section {
    fn drop(&mut self) {
        if self.open {
            // SAFETY: ends the section this thread began in `begin`.
            unsafe { ffi::ATrace_endSection() };
        }
    }
}

#[cfg(target_os = "android")]
mod ffi {
    use std::ffi::c_char;

    #[link(name = "android")]
    unsafe extern "C" {
        pub fn ATrace_isEnabled() -> bool;
        pub fn ATrace_beginSection(name: *const c_char);
        pub fn ATrace_endSection();
    }
}

#[cfg(target_os = "ios")]
mod ios {
    use std::ffi::{CString, c_char};

    unsafe extern "C" {
        fn iced_signpost_enabled() -> bool;
        fn iced_signpost_begin(name: *const c_char) -> u64;
        fn iced_signpost_end(id: u64);
        fn iced_signpost_event(name: *const c_char);
    }

    fn enabled() -> bool {
        // SAFETY: a plain os_signpost check with no arguments.
        unsafe { iced_signpost_enabled() }
    }

    fn c_name(name: &str) -> CString {
        CString::new(name.replace('\0', " ")).unwrap_or_default()
    }

    /// The interval's id, or 0 while no trace records the app.
    pub(super) fn begin(name: &str) -> u64 {
        if !enabled() {
            return 0;
        }
        let name = c_name(name);
        // SAFETY: the name is a NUL-terminated copy that outlives the call.
        unsafe { iced_signpost_begin(name.as_ptr()) }
    }

    pub(super) fn end(id: u64) {
        // SAFETY: ends the interval `begin` returned, or does nothing for 0.
        unsafe { iced_signpost_end(id) }
    }

    pub(super) fn event(name: &str) {
        if !enabled() {
            return;
        }
        let name = c_name(name);
        // SAFETY: as in `begin`.
        unsafe { iced_signpost_event(name.as_ptr()) }
    }
}
