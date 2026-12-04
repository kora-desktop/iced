//! The first frames drawn on the CPU while the GPU starts, on phones.
//!
//! The window opens with [`Compositor::cpu_first_frame`], which draws with tiny-skia into a
//! layer under the window's GPU surface. Once that compositor has shown a frame and the GPU
//! is set up, the windows move to the GPU compositor, and the CPU surfaces stay until the
//! GPU's first frame is presented over them.
//!
//! Off unless `ICED_CPU_FIRST_FRAME=1`, or on Android `setprop debug.iced.cpu_first_frame 1`,
//! so one build can compare both.
use crate::graphics::Compositor;

use std::sync::Arc;
use std::sync::atomic::{self, AtomicBool};

/// Whether the switch is on, on a platform that has the layer.
pub fn enabled() -> bool {
    if !cfg!(any(target_os = "android", target_os = "ios")) {
        return false;
    }

    // A named backend draws from the first frame on.
    if std::env::var_os("ICED_BACKEND").is_some() {
        return false;
    }

    let value = std::env::var("ICED_CPU_FIRST_FRAME")
        .ok()
        .or_else(system_property);

    matches!(value.as_deref().map(str::trim), Some("1" | "true" | "on"))
}

#[cfg(target_os = "android")]
#[allow(unsafe_code)]
fn system_property() -> Option<String> {
    use std::ffi::{c_char, c_int};

    unsafe extern "C" {
        fn __system_property_get(name: *const c_char, value: *mut c_char) -> c_int;
    }

    // PROP_VALUE_MAX
    let mut value = [0 as c_char; 92];

    // SAFETY: the name is a C string and the value holds `PROP_VALUE_MAX` bytes.
    let length = unsafe {
        __system_property_get(c"debug.iced.cpu_first_frame".as_ptr(), value.as_mut_ptr())
    };

    let length = usize::try_from(length).ok().filter(|length| *length > 0)?;
    let bytes: Vec<u8> = value[..length]
        .iter()
        .map(|byte| byte.to_ne_bytes()[0])
        .collect();

    String::from_utf8(bytes).ok()
}

#[cfg(not(target_os = "android"))]
fn system_property() -> Option<String> {
    None
}

/// Where the hand-over from the CPU to the GPU stands.
pub enum Handoff<C: Compositor> {
    /// The CPU compositor draws, until it has shown a frame and the GPU is ready.
    Cpu {
        gpu_ready: Arc<AtomicBool>,
        presented: bool,
    },
    /// The GPU compositor draws; the CPU surfaces stay until its first frame is presented.
    Retiring {
        // Fields drop in order: the surfaces before their compositor.
        _surfaces: Vec<C::Surface>,
        _compositor: C,
    },
}

impl<C: Compositor> Handoff<C> {
    /// Starts on the CPU, and has `wake` run the event loop again once the GPU is ready.
    pub fn new(wake: impl FnOnce() + Send + 'static) -> Self {
        let gpu_ready = Arc::new(AtomicBool::new(false));

        let ready = Arc::clone(&gpu_ready);
        C::when_prepared(Box::new(move || {
            ready.store(true, atomic::Ordering::Release);
            wake();
        }));

        Self::Cpu {
            gpu_ready,
            presented: false,
        }
    }

    /// Whether the windows should move to the GPU now.
    pub fn should_switch(&self) -> bool {
        match self {
            Self::Cpu {
                gpu_ready,
                presented,
            } => *presented && gpu_ready.load(atomic::Ordering::Acquire),
            Self::Retiring { .. } => false,
        }
    }

    /// Keeps the CPU compositor and its surfaces until the GPU presents.
    pub fn retire(&mut self, compositor: C, surfaces: Vec<C::Surface>) {
        *self = Self::Retiring {
            _surfaces: surfaces,
            _compositor: compositor,
        };
    }

    /// Records a presented frame. Returns whether the hand-over is over.
    pub fn presented(&mut self) -> bool {
        match self {
            Self::Cpu { presented, .. } => {
                *presented = true;
                false
            }
            Self::Retiring { .. } => true,
        }
    }
}
