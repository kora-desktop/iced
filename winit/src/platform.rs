//! What the platform knows about the first window before the window exists.
use crate::core::Padding;

/// The first window's size and system insets in physical pixels, and its scale factor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowMetrics {
    pub width: u32,
    pub height: u32,
    pub scale_factor: f64,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
    pub left: u32,
}

impl WindowMetrics {
    /// The safe area in logical pixels, as the window reports it once it exists.
    pub fn safe_area(&self, scale_factor: f32) -> Padding {
        Padding {
            top: self.top as f32 / scale_factor,
            right: self.right as f32 / scale_factor,
            bottom: self.bottom as f32 / scale_factor,
            left: self.left as f32 / scale_factor,
        }
    }
}

#[cfg(target_os = "android")]
pub fn first_window_metrics() -> Option<WindowMetrics> {
    let metrics = crate::android::first_window_metrics();
    log::info!("First window metrics: {metrics:?}");
    metrics
}

#[cfg(not(target_os = "android"))]
pub fn first_window_metrics() -> Option<WindowMetrics> {
    None
}
