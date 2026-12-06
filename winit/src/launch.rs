//! The hand-off from the system's launch screen to the first frame on a phone.
//!
//! Until a window's first frame is on screen, the system's launch screen stays up instead of
//! an empty, black window.
//!
//! - Android: after every frame it presents, iced calls `onFramePresented()` on the activity,
//!   when the activity defines it. An activity that holds `surfaceRedrawNeededAsync` until then
//!   keeps its splash screen, or its last picture, up until the surface has the new frame.
//! - iOS: a new window is covered with the launch screen the app's `Info.plist` describes
//!   (`UILaunchScreen` with `UIColorName` and `UIImageName`), which fades out on the first
//!   frame. The covered window shows at once, committed before the renderer starts, and its
//!   background takes the launch colour, for any edge a frame leaves.
#![allow(unsafe_code)]

#[cfg(target_os = "android")]
pub(crate) use android::presented;
#[cfg(target_os = "ios")]
pub(crate) use ios::{cover, presented};

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn presented(_window: &winit::window::Window) {}

#[cfg(not(target_os = "ios"))]
pub(crate) fn cover(_window: &winit::window::Window) {}

#[cfg(target_os = "android")]
mod android {
    use std::sync::OnceLock;

    use jni::JavaVM;
    use jni::objects::{JMethodID, JObject};
    use jni::signature::{Primitive, ReturnType};

    /// The activity's `onFramePresented()`, or `None` when it has none.
    static METHOD: OnceLock<Option<JMethodID>> = OnceLock::new();

    pub(crate) fn presented(_window: &winit::window::Window) {
        let Some(app) = crate::android::activity() else {
            return;
        };
        let context = ndk_context::android_context();
        // SAFETY: android-activity sets the VM before `android_main` runs, and keeps the
        // activity object alive for as long as `app` is.
        let Ok(vm) = (unsafe { JavaVM::from_raw(context.vm().cast()) }) else {
            return;
        };
        // Frames are presented on one thread; it stays attached rather than attaching per frame.
        let Ok(mut env) = vm.attach_current_thread_permanently() else {
            return;
        };
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };

        let method = *METHOD.get_or_init(|| {
            let method = env
                .get_object_class(&activity)
                .and_then(|class| env.get_method_id(&class, "onFramePresented", "()V"))
                .ok();
            if method.is_none() {
                let _ = env.exception_clear();
            }
            method
        });
        let Some(method) = method else {
            return;
        };

        // SAFETY: the method was looked up on this activity's class with this signature.
        let called = unsafe {
            env.call_method_unchecked(
                &activity,
                method,
                ReturnType::Primitive(Primitive::Void),
                &[],
            )
        };
        if called.is_err() {
            let _ = env.exception_clear();
        }
    }
}

#[cfg(target_os = "ios")]
mod ios {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};

    use objc2::rc::{Allocated, Retained};
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, msg_send_id};
    use objc2_foundation::NSString;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    /// As long as Flutter's: short enough not to hold the app back, long enough that a frame
    /// late to the screen still lands under the cover.
    const FADE: Duration = Duration::from_millis(200);

    struct Cover {
        view: Retained<AnyObject>,
        fading: Option<Instant>,
    }

    thread_local! {
        static COVER: RefCell<Option<Cover>> = const { RefCell::new(None) };
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Point {
        x: f64,
        y: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Size {
        width: f64,
        height: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect {
        origin: Point,
        size: Size,
    }

    unsafe impl objc2::Encode for Point {
        const ENCODING: objc2::Encoding =
            objc2::Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }

    unsafe impl objc2::Encode for Size {
        const ENCODING: objc2::Encoding =
            objc2::Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }

    unsafe impl objc2::Encode for Rect {
        const ENCODING: objc2::Encoding =
            objc2::Encoding::Struct("CGRect", &[Point::ENCODING, Size::ENCODING]);
    }

    /// The window's `UIView`, the one iced draws in.
    fn ui_view(window: &winit::window::Window) -> Option<Retained<AnyObject>> {
        let RawWindowHandle::UiKit(handle) = window.window_handle().ok()?.as_raw() else {
            return None;
        };
        // SAFETY: winit hands out a live `UIView`.
        unsafe { Retained::retain(handle.ui_view.as_ptr().cast::<AnyObject>()) }
    }

    /// `UILaunchScreen`'s value for `key` in the app's `Info.plist`.
    fn launch_screen(key: &str) -> Option<Retained<NSString>> {
        unsafe {
            let bundle: Retained<AnyObject> = msg_send_id![class!(NSBundle), mainBundle];
            let screen: Option<Retained<AnyObject>> = msg_send_id![
                &bundle,
                objectForInfoDictionaryKey: &*NSString::from_str("UILaunchScreen")
            ];
            let value: Option<Retained<AnyObject>> =
                msg_send_id![&screen?, objectForKey: &*NSString::from_str(key)];
            let value = value?;
            let text: bool = msg_send![&value, isKindOfClass: class!(NSString)];
            text.then(|| Retained::cast::<NSString>(value))
        }
    }

    pub(crate) fn cover(window: &winit::window::Window) {
        if COVER.with_borrow(Option::is_some) {
            return;
        }
        let Some(colour) = launch_screen("UIColorName") else {
            return;
        };
        let Some(host) = ui_view(window) else {
            return;
        };

        unsafe {
            let colour: Option<Retained<AnyObject>> =
                msg_send_id![class!(UIColor), colorNamed: &*colour];
            let Some(colour) = colour else {
                return;
            };
            let image: Option<Retained<AnyObject>> = match launch_screen("UIImageName") {
                Some(name) => msg_send_id![class!(UIImage), imageNamed: &*name],
                None => None,
            };

            let view: Allocated<AnyObject> = msg_send_id![class!(UIImageView), alloc];
            let view: Retained<AnyObject> = msg_send_id![view, initWithImage: image.as_deref()];
            let bounds: Rect = msg_send![&host, bounds];
            let _: () = msg_send![&view, setFrame: bounds];
            // UIViewContentModeCenter, as the launch screen draws its image.
            let _: () = msg_send![&view, setContentMode: 4isize];
            // Flexible width and height.
            let _: () = msg_send![&view, setAutoresizingMask: 2usize | 16usize];
            let _: () = msg_send![&view, setBackgroundColor: &*colour];
            let _: () = msg_send![&view, setUserInteractionEnabled: false];
            // A subview of the drawing view stays above it. On a window that is still being
            // set up, UIKit re-adds that view and would bury a cover added to the window.
            let ui_window: Option<Retained<AnyObject>> = msg_send_id![&host, window];
            if let Some(ui_window) = ui_window {
                let _: () = msg_send![&ui_window, setBackgroundColor: &*colour];
            }
            let _: () = msg_send![&host, addSubview: &*view];

            COVER.set(Some(Cover { view, fading: None }));
        }
        // A new window stays hidden until its renderer is ready, which takes a second on a first
        // launch; covered, it can show at once instead of leaving the screen black.
        window.set_visible(true);
        // The first frame can keep the main thread busy for most of a second before it returns to
        // the run loop, which is when UIKit would show the cover. Committing now shows it at once.
        let _: () = unsafe { msg_send![class!(CATransaction), flush] };
    }

    pub(crate) fn presented(_window: &winit::window::Window) {
        COVER.with_borrow_mut(|cover| {
            let Some(current) = cover else {
                return;
            };
            match current.fading {
                Some(start) if start.elapsed() > FADE * 2 => {
                    let _: () = unsafe { msg_send![&current.view, removeFromSuperview] };
                    *cover = None;
                }
                Some(_) => {}
                None => {
                    fade_out(&current.view);
                    current.fading = Some(Instant::now());
                }
            }
        });
    }

    fn fade_out(view: &AnyObject) {
        unsafe {
            let layer: Retained<AnyObject> = msg_send_id![view, layer];
            let animation: Retained<AnyObject> = msg_send_id![
                class!(CABasicAnimation),
                animationWithKeyPath: &*NSString::from_str("opacity")
            ];
            let from: Retained<AnyObject> = msg_send_id![class!(NSNumber), numberWithFloat: 1.0f32];
            let to: Retained<AnyObject> = msg_send_id![class!(NSNumber), numberWithFloat: 0.0f32];
            let _: () = msg_send![&animation, setFromValue: &*from];
            let _: () = msg_send![&animation, setToValue: &*to];
            let _: () = msg_send![&animation, setDuration: FADE.as_secs_f64()];
            let _: () = msg_send![&layer, setOpacity: 0.0f32];
            let _: () = msg_send![
                &layer,
                addAnimation: &*animation,
                forKey: &*NSString::from_str("iced-launch")
            ];
        }
    }
}
