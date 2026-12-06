//! Run an iced program inside an Android activity.
//!
//! Call [`set_app`] with the [`AndroidApp`] that `android_main` receives, then run the
//! program as usual. The event loop takes the app when it starts.
use std::sync::Mutex;

pub use winit::platform::android::activity::{self, AndroidApp};

static APP: Mutex<Option<AndroidApp>> = Mutex::new(None);

/// The activity of the latest run, kept for the window manager query that runs before its window.
static ACTIVITY: Mutex<Option<AndroidApp>> = Mutex::new(None);

/// Hands the activity to the next program that runs.
///
/// Android may start `android_main` again for a new activity in the same process, so each
/// run takes the app it was given.
pub fn set_app(app: AndroidApp) {
    // The app's cache directory, a sibling of its files directory.
    if let Some(cache) = app
        .internal_data_path()
        .and_then(|files| Some(files.parent()?.join("cache")))
    {
        crate::graphics::disk_cache::set_directory(cache);
    }
    *ACTIVITY.lock().expect("Lock Android activity") = Some(app.clone());
    *APP.lock().expect("Lock Android app") = Some(app);
}

pub(crate) fn take_app() -> Option<AndroidApp> {
    APP.lock().expect("Lock Android app").take()
}

/// The activity of the latest run.
pub(crate) fn activity() -> Option<AndroidApp> {
    ACTIVITY.lock().ok()?.clone()
}

/// The activity's window bounds and system insets from the window manager, which knows them
/// before the window exists. Needs Android 11 (`getCurrentWindowMetrics`).
#[allow(unsafe_code)]
pub(crate) fn first_window_metrics() -> Option<crate::platform::WindowMetrics> {
    use jni::JavaVM;
    use jni::objects::{JObject, JValue};

    // The activity itself: `ndk_context`'s context is the Application, which has no window
    // manager of its own and whose metrics are not those of a window.
    let app = ACTIVITY.lock().ok()?.clone()?;
    let context = ndk_context::android_context();
    // SAFETY: android-activity sets the VM before `android_main` runs, and keeps the activity
    // object alive for as long as `app` is.
    let vm = unsafe { JavaVM::from_raw(context.vm().cast()) }.ok()?;
    let mut env = vm.attach_current_thread().ok()?;
    let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };

    let metrics = (|| -> jni::errors::Result<Option<crate::platform::WindowMetrics>> {
        let version = env
            .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
            .i()?;
        if version < 30 {
            return Ok(None);
        }

        let manager = env
            .call_method(
                &activity,
                "getWindowManager",
                "()Landroid/view/WindowManager;",
                &[],
            )?
            .l()?;
        let metrics = env
            .call_method(
                &manager,
                "getCurrentWindowMetrics",
                "()Landroid/view/WindowMetrics;",
                &[],
            )?
            .l()?;
        let bounds = env
            .call_method(&metrics, "getBounds", "()Landroid/graphics/Rect;", &[])?
            .l()?;
        let width = env.call_method(&bounds, "width", "()I", &[])?.i()?;
        let height = env.call_method(&bounds, "height", "()I", &[])?.i()?;

        // The same insets winit reads from the window once it exists.
        let types = "android/view/WindowInsets$Type";
        let mut mask = 0;
        for kind in ["systemBars", "displayCutout", "ime"] {
            mask |= env.call_static_method(types, kind, "()I", &[])?.i()?;
        }
        let insets = env
            .call_method(
                &metrics,
                "getWindowInsets",
                "()Landroid/view/WindowInsets;",
                &[],
            )?
            .l()?;
        let edges = env
            .call_method(
                &insets,
                "getInsets",
                "(I)Landroid/graphics/Insets;",
                &[JValue::Int(mask)],
            )?
            .l()?;
        let mut edge = |name: &str| -> jni::errors::Result<u32> {
            Ok(env.get_field(&edges, name, "I")?.i()?.max(0) as u32)
        };
        let (top, right, bottom, left) =
            (edge("top")?, edge("right")?, edge("bottom")?, edge("left")?);

        let resources = env
            .call_method(
                &activity,
                "getResources",
                "()Landroid/content/res/Resources;",
                &[],
            )?
            .l()?;
        let display = env
            .call_method(
                &resources,
                "getDisplayMetrics",
                "()Landroid/util/DisplayMetrics;",
                &[],
            )?
            .l()?;
        let density = env.get_field(&display, "densityDpi", "I")?.i()?;

        Ok(
            (width > 0 && height > 0 && density > 0).then(|| crate::platform::WindowMetrics {
                width: width as u32,
                height: height as u32,
                // winit's scale factor: the configuration's density over 160.
                scale_factor: f64::from(density) / 160.0,
                top,
                right,
                bottom,
                left,
            }),
        )
    })();

    // An exception left pending would abort the next JNI call.
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }

    metrics
        .inspect_err(|error| log::warn!("No window metrics before the window: {error}"))
        .ok()
        .flatten()
}
