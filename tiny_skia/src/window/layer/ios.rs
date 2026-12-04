//! The window view's own `CALayer`, showing CPU frames as its contents.
//!
//! A layer's contents draw under its sublayers, and wgpu's `CAMetalLayer` is one, so the first
//! Metal frame covers them as it appears.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use objc2::runtime::AnyObject;
use objc2::{class, msg_send, sel};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::graphics::compositor;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
    fn CGColorSpaceRelease(space: *mut c_void);
    fn CGDataProviderCreateWithCFData(data: *const c_void) -> *mut c_void;
    fn CGDataProviderRelease(provider: *mut c_void);
    fn CGImageCreate(
        width: usize,
        height: usize,
        bits_per_component: usize,
        bits_per_pixel: usize,
        bytes_per_row: usize,
        space: *mut c_void,
        bitmap_info: u32,
        provider: *mut c_void,
        decode: *const f64,
        should_interpolate: bool,
        intent: i32,
    ) -> *mut c_void;
    fn CGImageRelease(image: *mut c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataCreate(allocator: *const c_void, bytes: *const u8, length: isize) -> *const c_void;
    fn CFRelease(object: *const c_void);
}

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {}

/// `kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little`: tiny-skia's words.
const BITMAP_INFO: u32 = 2 | (2 << 12);

/// Seconds the contents stay after the layer is dropped, under the Metal frame that
/// replaces them.
const RETIRE_AFTER: f64 = 0.25;

pub struct Layer {
    layer: NonNull<AnyObject>,
}

impl Layer {
    pub fn new(window: &dyn compositor::Window) -> Option<Self> {
        let RawWindowHandle::UiKit(handle) = window.window_handle().ok()?.as_raw() else {
            return None;
        };

        let view = handle.ui_view.as_ptr().cast::<AnyObject>();

        // SAFETY: the view is alive while its window is, and every `UIView` has a layer.
        let layer: *mut AnyObject = unsafe { msg_send![view, layer] };

        Some(Self {
            layer: NonNull::new(layer)?,
        })
    }

    /// Shows tiny-skia's premultiplied `0xAARRGGBB` words.
    pub fn present(&mut self, pixels: &[u32], width: u32, height: u32) {
        let (width, height) = (width as usize, height as usize);
        if pixels.len() < width * height {
            return;
        }

        let bytes: &[u8] = bytemuck::cast_slice(&pixels[..width * height]);

        // SAFETY: CoreGraphics copies the bytes into its own data; every object made here is
        // released once the layer holds the image.
        unsafe {
            let data = CFDataCreate(ptr::null(), bytes.as_ptr(), bytes.len() as isize);
            if data.is_null() {
                return;
            }
            let provider = CGDataProviderCreateWithCFData(data);
            CFRelease(data);
            if provider.is_null() {
                return;
            }
            let space = CGColorSpaceCreateDeviceRGB();
            let image = CGImageCreate(
                width,
                height,
                8,
                32,
                width * 4,
                space,
                BITMAP_INFO,
                provider,
                ptr::null(),
                false,
                0,
            );
            CGColorSpaceRelease(space);
            CGDataProviderRelease(provider);
            if image.is_null() {
                return;
            }

            let layer = self.layer.as_ptr();
            let _: () = msg_send![layer, setContents: image.cast::<AnyObject>()];
            CGImageRelease(image);

            // Shows the frame now, even when the main thread goes on to set up the GPU
            // before the run loop would commit it.
            let _: () = msg_send![class!(CATransaction), flush];
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        // SAFETY: `performSelector` keeps the layer alive until it clears the contents.
        unsafe {
            let _: () = msg_send![
                self.layer.as_ptr(),
                performSelector: sel!(setContents:),
                withObject: ptr::null_mut::<AnyObject>(),
                afterDelay: RETIRE_AFTER
            ];
        }
    }
}
