//! A still picture of the window, drawn without the GPU.
//!
//! iOS photographs an app that goes to the background for its app switcher, and may do so in a
//! shape the window is not shown in, like the other screen of a phone that folds. It sizes the
//! window, lets the view lay out, takes the picture and sizes it back, all after the app lost the
//! GPU. A still is drawn in that layout and lies over the Metal layer, whose last frame has the
//! other shape.
//!
//! Everything here runs in the event loop, on the main thread.
#![allow(unsafe_code)]

use super::layer::{self, Layer};
use crate::core::{Color, Size};
use crate::runtime::window::raw_window_handle::{HasWindowHandle, RawWindowHandle};

use objc2::encode::{Encoding, RefEncode};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send, msg_send_id};
use objc2_foundation::{CGPoint, CGRect, CGSize, NSString, ns_string};

use std::ffi::c_void;

/// How long a still takes to fade into the first frame the GPU draws again, in seconds.
const FADE: f64 = 0.15;

#[repr(C)]
struct CGImage([u8; 0]);

// SAFETY: the type CoreGraphics names `CGImage`, only used behind a pointer.
unsafe impl RefEncode for CGImage {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
}

#[repr(C)]
struct CGColor([u8; 0]);

// SAFETY: the type CoreGraphics names `CGColor`, only used behind a pointer.
unsafe impl RefEncode for CGColor {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGColor", &[]));
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceSRGB: *const c_void;

    fn CGColorSpaceCreateWithName(name: *const c_void) -> *mut c_void;
    fn CGColorSpaceRelease(space: *mut c_void);
    fn CGColorCreateSRGB(red: f64, green: f64, blue: f64, alpha: f64) -> *mut CGColor;
    fn CGColorRelease(color: *mut CGColor);
    fn CGDataProviderCreateWithCFData(data: *const AnyObject) -> *mut c_void;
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
    ) -> *mut CGImage;
    fn CGImageRelease(image: *mut CGImage);
}

/// A still over the Metal layer of a window.
pub struct Still {
    layer: Layer,
    size: Size<u32>,
}

impl Still {
    /// Puts `pixels`, premultiplied RGBA of `size`, over the Metal layers of `window`.
    pub fn new(
        window: &winit::window::Window,
        pixels: &[u8],
        size: Size<u32>,
        scale: f32,
    ) -> Option<Self> {
        let metal = layer::all(window).pop()?;
        let image = image(pixels, size)?;
        let (width, height, scale) = (
            f64::from(size.width),
            f64::from(size.height),
            f64::from(scale),
        );
        let frame = CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(width / scale, height / scale),
        );

        // SAFETY: plain Core Animation calls on live layers; the new layer keeps the image.
        let layer = unsafe {
            let parent: Option<Layer> = msg_send_id![&metal, superlayer];
            let layer: Layer = msg_send_id![class!(CALayer), layer];
            let _: () = msg_send![&layer, setFrame: frame];
            let _: () = msg_send![&layer, setContents: image.cast::<AnyObject>()];
            CGImageRelease(image);
            if let Some(parent) = parent {
                at_once(|| msg_send![&parent, insertSublayer: &*layer, above: &*metal]);
            }
            layer
        };

        Some(Self { layer, size })
    }

    pub fn size(&self) -> Size<u32> {
        self.size
    }

    pub fn show(&self, shown: bool) {
        // SAFETY: a plain Core Animation call on a live layer.
        at_once(|| unsafe { msg_send![&self.layer, setHidden: !shown] });
    }

    /// Fades into the frame the GPU drew under it, and leaves.
    pub fn fade(self) {
        // SAFETY: plain Core Animation and Foundation calls; the run loop keeps the layer until
        // it left.
        unsafe {
            let fade: Retained<AnyObject> = msg_send_id![
                class!(CABasicAnimation),
                animationWithKeyPath: ns_string!("opacity")
            ];
            let from: Retained<AnyObject> =
                msg_send_id![class!(NSNumber), numberWithDouble: 1.0f64];
            let _: () = msg_send![&fade, setFromValue: &*from];
            let _: () = msg_send![&fade, setDuration: FADE];
            at_once(|| msg_send![&self.layer, setOpacity: 0.0f32]);
            let _: () = msg_send![&self.layer, addAnimation: &*fade, forKey: ns_string!("opacity")];
            let _: () = msg_send![
                &self.layer,
                performSelector: objc2::sel!(removeFromSuperlayer),
                withObject: std::ptr::null::<AnyObject>(),
                afterDelay: FADE
            ];
        }
    }

    pub fn remove(self) {
        layer::remove(&self.layer);
    }
}

/// Whether the app is in the background. On its way back to the front a window that folded is
/// given its new shape too, before it is told that it shows.
pub fn in_background() -> bool {
    const BACKGROUND: isize = 2;

    // SAFETY: plain getters, on the main thread.
    unsafe {
        let app: Retained<AnyObject> = msg_send_id![class!(UIApplication), sharedApplication];
        let state: isize = msg_send![&app, applicationState];
        state == BACKGROUND
    }
}

/// Keeps the last frame of `window` in its own shape when the window takes another: it stays in
/// the top left corner instead of being pulled over the new size.
pub fn never_stretch(window: &winit::window::Window) {
    // The names are for a y axis that points up, and a view's points down.
    let corner: &NSString = ns_string!("bottomLeft");

    for metal in layer::all(window) {
        // SAFETY: a plain Core Animation call on a live layer.
        let _: () = unsafe { msg_send![&metal, setContentsGravity: corner] };
    }
}

/// Fills what no frame covers of `window` with `color`.
pub fn ground(window: &winit::window::Window, color: Color) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::UiKit(handle) = handle.as_raw() else {
        return;
    };
    let view = handle.ui_view.as_ptr().cast::<AnyObject>();

    // SAFETY: plain calls on the window's live view, whose layer keeps the color.
    unsafe {
        let root: Option<Layer> = msg_send_id![view, layer];
        let Some(root) = root else {
            return;
        };
        let color = CGColorCreateSRGB(
            f64::from(color.r),
            f64::from(color.g),
            f64::from(color.b),
            f64::from(color.a),
        );
        at_once(|| msg_send![&root, setBackgroundColor: color]);
        CGColorRelease(color);
    }
}

/// Runs `change` without Core Animation's own quarter of a second of fade.
fn at_once(change: impl FnOnce()) {
    // SAFETY: plain Core Animation calls, a begin for each commit.
    unsafe {
        let _: () = msg_send![class!(CATransaction), begin];
        let _: () = msg_send![class!(CATransaction), setDisableActions: true];
        change();
        let _: () = msg_send![class!(CATransaction), commit];
    }
}

/// An image of premultiplied RGBA `pixels`, for the caller to release.
fn image(pixels: &[u8], size: Size<u32>) -> Option<*mut CGImage> {
    const PREMULTIPLIED_LAST: u32 = 1;
    const BIG_ENDIAN_32: u32 = 4 << 12;

    let (width, height) = (size.width as usize, size.height as usize);
    if pixels.is_empty() || pixels.len() != width * height * 4 {
        return None;
    }

    // SAFETY: the data copies the pixels, and each object made here is released once; the image
    // keeps the provider, and the provider the data.
    let image = unsafe {
        let data: Retained<AnyObject> = msg_send_id![
            class!(NSData),
            dataWithBytes: pixels.as_ptr().cast::<c_void>(),
            length: pixels.len()
        ];
        let provider = CGDataProviderCreateWithCFData(Retained::as_ptr(&data));
        let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        let image = CGImageCreate(
            width,
            height,
            8,
            32,
            width * 4,
            space,
            PREMULTIPLIED_LAST | BIG_ENDIAN_32,
            provider,
            std::ptr::null(),
            false,
            0,
        );
        CGColorSpaceRelease(space);
        CGDataProviderRelease(provider);
        image
    };

    (!image.is_null()).then_some(image)
}
