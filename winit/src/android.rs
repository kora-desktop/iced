//! Run an iced program inside an Android activity.
//!
//! Call [`set_app`] with the [`AndroidApp`] that `android_main` receives, then run the
//! program as usual. The event loop takes the app when it starts.
use std::sync::Mutex;

pub use winit::platform::android::activity::{self, AndroidApp};

static APP: Mutex<Option<AndroidApp>> = Mutex::new(None);

/// Hands the activity to the next program that runs.
///
/// Android may start `android_main` again for a new activity in the same process, so each
/// run takes the app it was given.
pub fn set_app(app: AndroidApp) {
    *APP.lock().expect("Lock Android app") = Some(app);
}

pub(crate) fn take_app() -> Option<AndroidApp> {
    APP.lock().expect("Lock Android app").take()
}
