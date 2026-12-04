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
    #[cfg(target_os = "ios")]
    open: Open,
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

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Section {
    fn begin(_name: &str) -> Self {
        Self {}
    }
}

// Lab only: sections as lines in $TMPDIR/iced-trace.txt, wall-clock microseconds.
#[cfg(target_os = "ios")]
#[derive(Debug)]
pub struct Open(String, u128);

#[cfg(target_os = "ios")]
fn now_us() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros())
        .unwrap_or(0)
}

/// Lab only: writes a line to the trace file.
#[cfg(target_os = "ios")]
pub fn mark(line: &str) {
    use std::io::Write;
    static FILE: std::sync::Mutex<Option<std::fs::File>> = std::sync::Mutex::new(None);
    let Ok(mut file) = FILE.lock() else { return };
    if file.is_none() {
        let dir = std::env::var_os("TMPDIR").unwrap_or_default();
        *file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(std::path::PathBuf::from(dir).join("iced-trace.txt"))
            .ok();
    }
    if let Some(file) = file.as_mut() {
        let thread = std::thread::current();
        let _ = writeln!(
            file,
            "{} {} {}",
            now_us(),
            thread.name().unwrap_or("?"),
            line
        );
    }
}

#[cfg(target_os = "ios")]
impl Section {
    fn begin(name: &str) -> Self {
        Self {
            open: Open(name.to_owned(), now_us()),
        }
    }
}

#[cfg(target_os = "ios")]
impl Drop for Section {
    fn drop(&mut self) {
        let end = now_us();
        mark(&format!(
            "{} {} {}",
            self.open.0,
            self.open.1,
            end - self.open.1
        ));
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
