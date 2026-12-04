//! A platform layer for frames drawn on the CPU while the GPU starts, under the window's GPU
//! surface. See [`Compositor::cpu_first_frame`](crate::graphics::Compositor::cpu_first_frame).
#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "ios")]
mod ios;

#[cfg(target_os = "android")]
pub use android::Layer;
#[cfg(target_os = "ios")]
pub use ios::Layer;

/// Whether this platform has a layer.
pub const SUPPORTED: bool = cfg!(any(target_os = "android", target_os = "ios"));

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub enum Layer {}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Layer {
    pub fn new(_window: &dyn crate::graphics::compositor::Window) -> Option<Self> {
        None
    }

    pub fn present(&mut self, _pixels: &[u32], _width: u32, _height: u32) {
        match *self {}
    }
}
