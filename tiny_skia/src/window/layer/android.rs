//! A child `ASurfaceControl` of the window's surface, showing CPU frames in hardware buffers.
//!
//! The layer sits under the window's own buffer (z -1), so the first frame EGL queues covers
//! it in the same composition and nothing flashes. Locking the window itself
//! (`ANativeWindow_lock`) would connect it as a CPU producer and keep EGL from connecting.
#![allow(unsafe_code)]

use std::ffi::{c_char, c_int};
use std::ptr::{self, NonNull};
use std::time::Duration;

use ndk_sys::{
    AHardwareBuffer, AHardwareBuffer_Desc, AHardwareBuffer_Format, AHardwareBuffer_UsageFlags,
    ANativeWindow,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::graphics::compositor;

#[repr(C)]
struct ASurfaceControl {
    _private: [u8; 0],
}

#[repr(C)]
struct ASurfaceTransaction {
    _private: [u8; 0],
}

// API 29, which the phone app's minimum SDK is.
#[link(name = "android")]
unsafe extern "C" {
    fn ASurfaceControl_createFromWindow(
        parent: *mut ANativeWindow,
        debug_name: *const c_char,
    ) -> *mut ASurfaceControl;
    fn ASurfaceControl_release(surface_control: *mut ASurfaceControl);
    fn ASurfaceTransaction_create() -> *mut ASurfaceTransaction;
    fn ASurfaceTransaction_delete(transaction: *mut ASurfaceTransaction);
    fn ASurfaceTransaction_apply(transaction: *mut ASurfaceTransaction);
    fn ASurfaceTransaction_reparent(
        transaction: *mut ASurfaceTransaction,
        surface_control: *mut ASurfaceControl,
        new_parent: *mut ASurfaceControl,
    );
    fn ASurfaceTransaction_setBuffer(
        transaction: *mut ASurfaceTransaction,
        surface_control: *mut ASurfaceControl,
        buffer: *mut AHardwareBuffer,
        acquire_fence_fd: c_int,
    );
    fn ASurfaceTransaction_setZOrder(
        transaction: *mut ASurfaceTransaction,
        surface_control: *mut ASurfaceControl,
        z_order: i32,
    );
    fn ASurfaceTransaction_setBufferDataSpace(
        transaction: *mut ASurfaceTransaction,
        surface_control: *mut ASurfaceControl,
        data_space: i32,
    );
}

/// `ADATASPACE_SRGB`: what tiny-skia draws and what wgpu's sRGB surface shows.
const DATASPACE_SRGB: i32 = 142_671_872;

/// How long the layer stays after it is dropped. The GPU frame that replaces it reaches the
/// screen a frame or two after `present` returns, and a buffer under it shows nothing.
const RETIRE_AFTER: Duration = Duration::from_millis(250);

pub struct Layer {
    control: NonNull<ASurfaceControl>,
    /// Two buffers, so a frame is never drawn into the one on screen.
    buffers: [Option<Buffer>; 2],
    next: usize,
}

struct Buffer {
    raw: NonNull<AHardwareBuffer>,
    width: u32,
    height: u32,
    stride: u32,
}

impl Layer {
    pub fn new(window: &dyn compositor::Window) -> Option<Self> {
        let RawWindowHandle::AndroidNdk(handle) = window.window_handle().ok()?.as_raw() else {
            return None;
        };

        // SAFETY: the window handle stays valid while the window lives, and the call only
        // reads it to find the surface to parent the new layer to.
        let control = NonNull::new(unsafe {
            ASurfaceControl_createFromWindow(
                handle.a_native_window.as_ptr().cast(),
                c"iced first frame".as_ptr(),
            )
        })?;

        Some(Self {
            control,
            buffers: [None, None],
            next: 0,
        })
    }

    /// Shows tiny-skia's premultiplied `0xAARRGGBB` words.
    pub fn present(&mut self, pixels: &[u32], width: u32, height: u32) {
        let index = self.next;
        let reusable = self.buffers[index]
            .as_ref()
            .is_some_and(|buffer| buffer.width == width && buffer.height == height);

        if !reusable {
            self.buffers[index] = Buffer::new(width, height);
        }

        let Some(buffer) = &self.buffers[index] else {
            return;
        };

        if !buffer.write(pixels) {
            return;
        }

        self.next = 1 - index;

        // SAFETY: the control and buffer are alive; the transaction takes its own references.
        unsafe {
            let transaction = ASurfaceTransaction_create();
            if transaction.is_null() {
                return;
            }
            ASurfaceTransaction_setBuffer(
                transaction,
                self.control.as_ptr(),
                buffer.raw.as_ptr(),
                -1,
            );
            ASurfaceTransaction_setBufferDataSpace(
                transaction,
                self.control.as_ptr(),
                DATASPACE_SRGB,
            );
            ASurfaceTransaction_setZOrder(transaction, self.control.as_ptr(), -1);
            ASurfaceTransaction_apply(transaction);
            ASurfaceTransaction_delete(transaction);
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        let retired = Retired {
            control: self.control,
            buffers: std::mem::take(&mut self.buffers),
        };

        let _ = std::thread::Builder::new()
            .name(String::from("iced first frame"))
            .spawn(move || {
                std::thread::sleep(RETIRE_AFTER);
                drop(retired);
            });
    }
}

/// A layer on its way off the screen.
struct Retired {
    control: NonNull<ASurfaceControl>,
    buffers: [Option<Buffer>; 2],
}

// SAFETY: surface controls, transactions and hardware buffers may be used from any thread.
unsafe impl Send for Retired {}

impl Drop for Retired {
    fn drop(&mut self) {
        // SAFETY: the control is alive until released here.
        unsafe {
            let transaction = ASurfaceTransaction_create();
            if !transaction.is_null() {
                ASurfaceTransaction_reparent(transaction, self.control.as_ptr(), ptr::null_mut());
                ASurfaceTransaction_apply(transaction);
                ASurfaceTransaction_delete(transaction);
            }
            ASurfaceControl_release(self.control.as_ptr());
        }

        self.buffers = [None, None];
    }
}

impl Buffer {
    fn new(width: u32, height: u32) -> Option<Self> {
        let desc = AHardwareBuffer_Desc {
            width,
            height,
            layers: 1,
            format: AHardwareBuffer_Format::AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM.0,
            usage: AHardwareBuffer_UsageFlags::AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN.0
                | AHardwareBuffer_UsageFlags::AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE.0
                | AHardwareBuffer_UsageFlags::AHARDWAREBUFFER_USAGE_COMPOSER_OVERLAY.0,
            stride: 0,
            rfu0: 0,
            rfu1: 0,
        };

        let mut raw = ptr::null_mut();
        let mut actual = desc;

        // SAFETY: `desc` and `raw` are valid for the calls; `describe` fills in the stride.
        unsafe {
            if ndk_sys::AHardwareBuffer_allocate(&desc, &mut raw) != 0 {
                log::warn!("No {width}x{height} buffer for the CPU first frame");
                return None;
            }
            ndk_sys::AHardwareBuffer_describe(raw, &mut actual);
        }

        Some(Self {
            raw: NonNull::new(raw)?,
            width,
            height,
            stride: actual.stride,
        })
    }

    /// Copies the words in as RGBA bytes, the only 32-bit format every device composes.
    fn write(&self, pixels: &[u32]) -> bool {
        let (width, height, stride) = (
            self.width as usize,
            self.height as usize,
            self.stride as usize,
        );
        if pixels.len() < width * height {
            return false;
        }

        let mut address = ptr::null_mut();

        // SAFETY: the buffer was made for CPU writes, and the lock maps `stride * height`
        // pixels until `unlock`.
        unsafe {
            if ndk_sys::AHardwareBuffer_lock(
                self.raw.as_ptr(),
                AHardwareBuffer_UsageFlags::AHARDWAREBUFFER_USAGE_CPU_WRITE_OFTEN.0,
                -1,
                ptr::null(),
                &mut address,
            ) != 0
            {
                return false;
            }

            let target = std::slice::from_raw_parts_mut(address.cast::<u32>(), stride * height);

            for (source, target) in pixels.chunks_exact(width).zip(target.chunks_mut(stride)) {
                for (word, out) in source.iter().zip(target.iter_mut()) {
                    // 0xAARRGGBB to the bytes R, G, B, A.
                    *out = (word & 0xFF00_FF00) | ((word >> 16) & 0xFF) | ((word & 0xFF) << 16);
                }
            }

            let _ = ndk_sys::AHardwareBuffer_unlock(self.raw.as_ptr(), ptr::null_mut());
        }

        true
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: this holds the one reference it allocated.
        unsafe { ndk_sys::AHardwareBuffer_release(self.raw.as_ptr()) };
    }
}
