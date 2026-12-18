//! Which element of a frame costs what: labels for what a widget draws, and CPU time per label.
//!
//! A widget names what it draws with [`draw`], which times its drawing and labels the layers it
//! starts, so the renderer can put GPU time on the label too. Its layout goes in a [`span`].
//!
//! ```ignore
//! const LABEL: Label = Label::new("glass", "tab_bar");
//!
//! profile::draw(renderer, LABEL, |renderer| { /* draw */ });
//! let _span = profile::span(LABEL, Phase::Layout);
//! ```
//!
//! Everything here is empty without the `profile` feature. With it, nothing is recorded until
//! [`set_active`] turns recording on, or the `ICED_PROFILE` setting is 1 at start: a variable,
//! or the property `debug.iced.profile` on Android.
use crate::Renderer;

/// What drew something: a widget's kind and a key that tells two of a kind apart, as
/// `glass:tab_bar` or `virtual_list:chat_rows`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Label {
    kind: &'static str,
    key: &'static str,
}

impl Label {
    /// A label for the widget `kind`, told apart from others of its kind by `key`.
    pub const fn new(kind: &'static str, key: &'static str) -> Self {
        Self { kind, key }
    }

    /// The widget's kind.
    pub const fn kind(&self) -> &'static str {
        self.kind
    }

    /// The key that tells it apart from others of its kind.
    pub const fn key(&self) -> &'static str {
        self.key
    }
}

impl std::fmt::Display for Label {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.key.is_empty() {
            f.write_str(self.kind)
        } else {
            write!(f, "{}:{}", self.kind, self.key)
        }
    }
}

/// The part of a frame a [`span`] times.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Phase {
    /// Laying out the element.
    Layout,
    /// Drawing the element, which records what the renderer sends to the GPU.
    Draw,
}

/// CPU time spent under one label in one phase, over a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cpu {
    /// The label.
    pub label: Label,
    /// The phase.
    pub phase: Phase,
    /// The time, in nanoseconds; a span inside another counts in both.
    pub nanos: u64,
    /// How many spans ended.
    pub count: u32,
}

/// Draws with `f`, timing it and labelling the layers it starts with `label`.
#[inline]
pub fn draw<R: Renderer + ?Sized, T>(
    renderer: &mut R,
    label: Label,
    f: impl FnOnce(&mut R) -> T,
) -> T {
    let _span = span(label, Phase::Draw);
    renderer.push_label(label);
    let result = f(renderer);
    renderer.pop_label();
    result
}

pub use imp::*;

#[cfg(feature = "profile")]
mod imp {
    use super::{Cpu, Label, Phase};

    use std::cell::RefCell;
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::time::Instant;

    const UNKNOWN: u8 = 0;
    const OFF: u8 = 1;
    const ON: u8 = 2;

    static ACTIVE: AtomicU8 = AtomicU8::new(UNKNOWN);

    type Hook = (fn(Label), fn());
    static TRACE: std::sync::OnceLock<Hook> = std::sync::OnceLock::new();

    thread_local! {
        static SPENT: RefCell<Vec<Cpu>> = const { RefCell::new(Vec::new()) };
    }

    /// Whether frames are being profiled.
    #[inline]
    pub fn active() -> bool {
        match ACTIVE.load(Ordering::Relaxed) {
            ON => true,
            OFF => false,
            _ => {
                let on = setting("ICED_PROFILE").is_some_and(|value| value != "0");
                let _ = ACTIVE.compare_exchange(
                    UNKNOWN,
                    if on { ON } else { OFF },
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                );
                ACTIVE.load(Ordering::Relaxed) == ON
            }
        }
    }

    /// The profiler's setting `name`, such as `ICED_PROFILE`: the variable, or on Android, where
    /// apps get no variables, the system property `debug.iced.profile` (set with `adb shell
    /// setprop debug.iced.profile 1`).
    #[cfg_attr(target_os = "android", allow(unsafe_code))]
    pub fn setting(name: &str) -> Option<String> {
        if let Some(value) = std::env::var_os(name) {
            return Some(value.to_string_lossy().into_owned());
        }
        #[cfg(target_os = "android")]
        {
            unsafe extern "C" {
                fn __system_property_get(
                    name: *const std::ffi::c_char,
                    value: *mut std::ffi::c_char,
                ) -> std::ffi::c_int;
            }
            let property = format!("debug.{}", name.to_ascii_lowercase().replacen('_', ".", 1));
            let property = std::ffi::CString::new(property).ok()?;
            // A property's value is at most 92 bytes with its NUL.
            let mut value = [0 as std::ffi::c_char; 92];
            // SAFETY: bionic's call; `value` has room for any property value.
            let length = unsafe { __system_property_get(property.as_ptr(), value.as_mut_ptr()) };
            if length > 0 {
                // SAFETY: the call wrote a NUL-terminated string.
                let value = unsafe { std::ffi::CStr::from_ptr(value.as_ptr()) };
                return Some(value.to_string_lossy().into_owned());
            }
        }
        None
    }

    /// Turns profiling on or off.
    pub fn set_active(active: bool) {
        ACTIVE.store(if active { ON } else { OFF }, Ordering::Relaxed);
    }

    /// Sends each span to a system trace as well: `begin` when it starts, `end` when it ends,
    /// on the same thread. The first call wins.
    pub fn set_trace(begin: fn(Label), end: fn()) {
        let _ = TRACE.set((begin, end));
    }

    /// Times what happens until the returned value drops, under `label`.
    #[inline]
    pub fn span(label: Label, phase: Phase) -> Span {
        if !active() {
            return Span { open: None };
        }
        if let Some((begin, _)) = TRACE.get() {
            begin(label);
        }
        Span {
            open: Some((label, phase, Instant::now())),
        }
    }

    /// Moves the CPU time recorded on this thread since the last call into `into`.
    pub fn take_cpu(into: &mut Vec<Cpu>) {
        SPENT.with(|spent| into.append(&mut spent.borrow_mut()));
    }

    /// A span of CPU time, recorded when it drops.
    #[derive(Debug)]
    #[must_use = "the span ends when this drops"]
    pub struct Span {
        open: Option<(Label, Phase, Instant)>,
    }

    impl Drop for Span {
        fn drop(&mut self) {
            let Some((label, phase, start)) = self.open.take() else {
                return;
            };
            let nanos = start.elapsed().as_nanos() as u64;
            if let Some((_, end)) = TRACE.get() {
                end();
            }
            SPENT.with(|spent| {
                let mut spent = spent.borrow_mut();
                if let Some(cpu) = spent
                    .iter_mut()
                    .find(|cpu| cpu.label == label && cpu.phase == phase)
                {
                    cpu.nanos += nanos;
                    cpu.count += 1;
                } else {
                    spent.push(Cpu {
                        label,
                        phase,
                        nanos,
                        count: 1,
                    });
                }
            });
        }
    }
}

#[cfg(not(feature = "profile"))]
mod imp {
    use super::{Cpu, Label, Phase};

    /// Whether frames are being profiled: never, without the `profile` feature.
    #[inline(always)]
    pub fn active() -> bool {
        false
    }

    /// Does nothing without the `profile` feature.
    #[inline(always)]
    pub fn set_active(_active: bool) {}

    /// Does nothing without the `profile` feature.
    #[inline(always)]
    pub fn set_trace(_begin: fn(Label), _end: fn()) {}

    /// Does nothing without the `profile` feature.
    #[inline(always)]
    pub fn span(_label: Label, _phase: Phase) -> Span {
        Span
    }

    /// Does nothing without the `profile` feature.
    #[inline(always)]
    pub fn take_cpu(_into: &mut Vec<Cpu>) {}

    /// A span that records nothing.
    #[derive(Debug)]
    pub struct Span;
}

#[cfg(all(test, feature = "profile"))]
mod tests {
    use super::*;

    #[test]
    fn spans_add_up_per_label_and_phase() {
        set_active(true);
        let label = Label::new("glass", "tab_bar");
        for _ in 0..3 {
            let _span = span(label, Phase::Draw);
        }
        let _layout = span(label, Phase::Layout);
        drop(_layout);

        let mut spent = Vec::new();
        take_cpu(&mut spent);
        let draw = spent.iter().find(|cpu| cpu.phase == Phase::Draw).unwrap();
        assert_eq!(draw.count, 3);
        assert_eq!(spent.len(), 2);
        assert_eq!(label.to_string(), "glass:tab_bar");

        take_cpu(&mut spent);
        assert_eq!(spent.len(), 2, "taken once");
    }
}
