//! The same screen on the desktop, without the video underneath.
pub fn main() -> iced::Result {
    tracing_subscriber::fmt::init();

    iced_android::run()
}
