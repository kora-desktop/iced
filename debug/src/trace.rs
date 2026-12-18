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

/// Whether a system trace records the app right now.
pub fn enabled() -> bool {
    #[cfg(target_os = "android")]
    {
        // SAFETY: a plain NDK call with no arguments.
        unsafe { ffi::ATrace_isEnabled() }
    }
    #[cfg(target_os = "ios")]
    {
        ios::enabled()
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        false
    }
}

/// Opens a section called `name` that [`end`] closes on the same thread, for spans whose
/// start and end are apart in the code. Does nothing while no trace records the app.
pub fn begin(name: &str) {
    #[cfg(target_os = "android")]
    if enabled() {
        let name = std::ffi::CString::new(name.replace('\0', " ")).unwrap_or_default();
        // SAFETY: a plain NDK call; the name outlives it.
        unsafe { ffi::ATrace_beginSection(name.as_ptr()) };
    }
    #[cfg(not(target_os = "android"))]
    let _ = name;
}

/// Closes the section the last [`begin`] on this thread opened.
pub fn end() {
    #[cfg(target_os = "android")]
    if enabled() {
        // SAFETY: a plain NDK call.
        unsafe { ffi::ATrace_endSection() };
    }
}

/// Sets the counter track `name` to `value`, as Perfetto's counters show it on Android.
///
/// Elsewhere it does nothing. Older Android versions without counters skip it.
pub fn counter(name: &str, value: i64) {
    #[cfg(target_os = "android")]
    if enabled()
        && let Some(set) = ffi::set_counter()
    {
        let name = std::ffi::CString::new(name.replace('\0', " ")).unwrap_or_default();
        // SAFETY: the function was looked up by its NDK name; the name outlives the call.
        unsafe { set(name.as_ptr(), value) };
    }
    #[cfg(not(target_os = "android"))]
    let _ = (name, value);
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

impl Section {
    /// A section that records nothing.
    pub fn idle() -> Self {
        Self {
            #[cfg(target_os = "android")]
            open: false,
            #[cfg(target_os = "ios")]
            id: 0,
        }
    }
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

    unsafe extern "C" {
        fn dlsym(handle: *mut std::ffi::c_void, symbol: *const c_char) -> *mut std::ffi::c_void;
    }

    pub type SetCounter = unsafe extern "C" fn(*const c_char, i64);

    /// `ATrace_setCounter`, which Android has from API 29 on.
    pub fn set_counter() -> Option<SetCounter> {
        static FOUND: std::sync::OnceLock<Option<SetCounter>> = std::sync::OnceLock::new();
        *FOUND.get_or_init(|| {
            // SAFETY: RTLD_DEFAULT is the null handle on Android; the symbol has this type.
            let symbol = unsafe { dlsym(std::ptr::null_mut(), c"ATrace_setCounter".as_ptr()) };
            (!symbol.is_null()).then(|| unsafe {
                std::mem::transmute::<*mut std::ffi::c_void, SetCounter>(symbol)
            })
        })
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

    pub(super) fn enabled() -> bool {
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
        if id == 0 {
            return;
        }
        // SAFETY: ends the interval `begin` returned.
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

/// Per-frame sections and marks, for profiling builds.
///
/// They are compiled in only with the `frame-trace` feature. Without it every function here is
/// empty and builds no name, so the calls in the frame loop cost nothing.
pub mod frame {
    use super::Section;

    /// Starts a section called `name`.
    #[cfg(feature = "frame-trace")]
    pub fn section(name: &str) -> Section {
        super::section(name)
    }

    /// Starts a section whose name is built only while a trace records the app.
    #[cfg(feature = "frame-trace")]
    pub fn section_with(name: impl FnOnce() -> String) -> Section {
        if super::enabled() {
            super::section(&name())
        } else {
            Section::idle()
        }
    }

    /// Runs `f` inside a section called `name`.
    #[cfg(feature = "frame-trace")]
    pub fn with_section<T>(name: &str, f: impl FnOnce() -> T) -> T {
        super::with(name, f)
    }

    /// Marks an instant called `name`.
    #[cfg(feature = "frame-trace")]
    pub fn mark(name: &str) {
        super::mark(name);
    }

    /// Marks an instant whose name is built only while a trace records the app.
    #[cfg(feature = "frame-trace")]
    pub fn mark_with(name: impl FnOnce() -> String) {
        if super::enabled() {
            super::mark(&name());
        }
    }

    /// Starts a section called `name`.
    #[cfg(not(feature = "frame-trace"))]
    #[inline(always)]
    pub fn section(_name: &str) -> Section {
        Section::idle()
    }

    /// Starts a section whose name is built only while a trace records the app.
    #[cfg(not(feature = "frame-trace"))]
    #[inline(always)]
    pub fn section_with(_name: impl FnOnce() -> String) -> Section {
        Section::idle()
    }

    /// Runs `f` inside a section called `name`.
    #[cfg(not(feature = "frame-trace"))]
    #[inline(always)]
    pub fn with_section<T>(_name: &str, f: impl FnOnce() -> T) -> T {
        f()
    }

    /// Marks an instant called `name`.
    #[cfg(not(feature = "frame-trace"))]
    #[inline(always)]
    pub fn mark(_name: &str) {}

    /// Marks an instant whose name is built only while a trace records the app.
    #[cfg(not(feature = "frame-trace"))]
    #[inline(always)]
    pub fn mark_with(_name: impl FnOnce() -> String) {}

    /// The start of `value`'s debug text, at most 80 bytes; formatting stops there, so a
    /// large message costs no more than a small one.
    pub fn short(value: &impl std::fmt::Debug) -> String {
        use std::fmt::Write;

        struct Capped(String);

        impl Write for Capped {
            fn write_str(&mut self, text: &str) -> std::fmt::Result {
                let room = 80 - self.0.len();
                if text.len() <= room {
                    self.0.push_str(text);
                    return Ok(());
                }
                let mut end = room;
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                self.0.push_str(&text[..end]);
                Err(std::fmt::Error)
            }
        }

        let mut capped = Capped(String::with_capacity(80));
        let _ = write!(capped, "{value:?}");
        capped.0
    }

    /// The variant name of `value`'s debug text and, for a variant that holds another, the
    /// inner one (`Chat(Scroll`): never a field, so no user content reaches a trace.
    pub fn variant(value: &impl std::fmt::Debug) -> String {
        let text = short(value);
        let mut name = String::new();
        let mut rest = text.as_str();
        for depth in 0..2 {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == ':'))
                .unwrap_or(rest.len());
            name.push_str(&rest[..end]);
            rest = &rest[end..];
            match rest.strip_prefix('(') {
                Some(inner)
                    if depth == 0 && inner.starts_with(|c: char| c.is_ascii_uppercase()) =>
                {
                    name.push('(');
                    rest = inner;
                }
                _ => break,
            }
        }
        name
    }
}

#[cfg(test)]
mod tests {
    use super::frame::variant;

    #[derive(Debug)]
    #[allow(dead_code)]
    enum Inner {
        Scroll(f32),
        Idle,
    }

    #[derive(Debug)]
    #[allow(dead_code)]
    enum Message {
        Chat(Inner),
        Typed(String),
        Pick { name: String },
        Tick,
    }

    #[test]
    fn variant_names_hold_no_fields() {
        assert_eq!(variant(&Message::Chat(Inner::Scroll(3.0))), "Chat(Scroll");
        assert_eq!(variant(&Message::Chat(Inner::Idle)), "Chat(Idle");
        assert_eq!(variant(&Message::Typed("secret".into())), "Typed");
        assert_eq!(
            variant(&Message::Pick {
                name: "secret".into()
            }),
            "Pick"
        );
        assert_eq!(variant(&Message::Tick), "Tick");
    }
}
