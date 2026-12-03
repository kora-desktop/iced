//! Named sections in the system trace (Perfetto, systrace) on Android.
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

/// A section of the system trace, ended on drop.
#[derive(Debug)]
#[must_use = "the section ends when this drops"]
pub struct Section {
    #[cfg(target_os = "android")]
    open: bool,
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

#[cfg(not(target_os = "android"))]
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
