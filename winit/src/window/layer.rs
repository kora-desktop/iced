//! The Metal layers in a window's view, which wgpu adds one of for each surface.
//!
//! Everything here runs in the event loop, on the main thread.
#![allow(unsafe_code)]

use crate::runtime::window::raw_window_handle::{HasWindowHandle, RawWindowHandle};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send, msg_send_id};

pub type Layer = Retained<AnyObject>;

/// The Metal layers in the view of `window`, the lowest first.
pub fn all(window: &winit::window::Window) -> Vec<Layer> {
    let Ok(handle) = window.window_handle() else {
        return Vec::new();
    };
    let RawWindowHandle::UiKit(handle) = handle.as_raw() else {
        return Vec::new();
    };
    let view = handle.ui_view.as_ptr().cast::<AnyObject>();

    // SAFETY: plain getters on the window's live view; `sublayers` is a copy that keeps its
    // layers.
    unsafe {
        let root: Option<Layer> = msg_send_id![view, layer];
        let Some(root) = root else {
            return Vec::new();
        };
        let layers: Option<Retained<AnyObject>> = msg_send_id![&root, sublayers];
        let Some(layers) = layers else {
            return Vec::new();
        };
        let count: usize = msg_send![&layers, count];

        (0..count)
            .map(|index| -> Layer { msg_send_id![&layers, objectAtIndex: index] })
            .filter(|layer| -> bool { msg_send![layer, isKindOfClass: class!(CAMetalLayer)] })
            .collect()
    }
}

/// The layer in the view of `window` that was not among `before`.
pub fn added(window: &winit::window::Window, before: &[Layer]) -> Option<Layer> {
    all(window).into_iter().rfind(|layer| {
        before
            .iter()
            .all(|known| Retained::as_ptr(known) != Retained::as_ptr(layer))
    })
}

/// Takes the layer of a surface that is gone out of its view.
pub fn remove(layer: &Layer) {
    log::info!("The layer of the surface before this one leaves the view");

    // SAFETY: a plain Core Animation call on a live layer.
    let _: () = unsafe { msg_send![layer, removeFromSuperlayer] };
}
