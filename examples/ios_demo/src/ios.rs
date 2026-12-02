//! UIKit glue: a video layer under iced's Metal layer, a marked-text check
//! for the keyboard, and a log file.
use crate::h264::Clip;

macro_rules! say {
    ($($arg:tt)*) => {{
        let line = format!($($arg)*);
        println!("ios_demo: {line}");
        log(&line);
    }};
}

use iced::window::raw_window_handle::{HasWindowHandle, RawWindowHandle};

use objc2::encode::{Encode, Encoding, RefEncode};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{msg_send, sel};

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct NSRange {
    location: usize,
    length: usize,
}

unsafe impl Encode for CGPoint {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
}

unsafe impl Encode for CGSize {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}

unsafe impl Encode for CGRect {
    const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
}

unsafe impl Encode for NSRange {
    const ENCODING: Encoding = Encoding::Struct("_NSRange", &[usize::ENCODING, usize::ENCODING]);
}

#[repr(C)]
struct OpaqueSampleBuffer([u8; 0]);

unsafe impl RefEncode for OpaqueSampleBuffer {
    const ENCODING_REF: Encoding =
        Encoding::Pointer(&Encoding::Struct("opaqueCMSampleBuffer", &[]));
}

type OSStatus = i32;
type CFTypeRef = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: CFTypeRef;
    fn CFRelease(object: CFTypeRef);
    fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
    fn CFDictionarySetValue(dictionary: CFTypeRef, key: CFTypeRef, value: CFTypeRef);
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    static kCMSampleAttachmentKey_DisplayImmediately: CFTypeRef;

    fn CMVideoFormatDescriptionCreateFromH264ParameterSets(
        allocator: CFTypeRef,
        count: usize,
        pointers: *const *const u8,
        sizes: *const usize,
        nal_length_size: i32,
        out: *mut CFTypeRef,
    ) -> OSStatus;

    fn CMBlockBufferCreateWithMemoryBlock(
        allocator: CFTypeRef,
        memory: *mut c_void,
        length: usize,
        block_allocator: CFTypeRef,
        custom_source: *const c_void,
        offset: usize,
        data_length: usize,
        flags: u32,
        out: *mut CFTypeRef,
    ) -> OSStatus;

    fn CMBlockBufferReplaceDataBytes(
        source: *const c_void,
        buffer: CFTypeRef,
        offset: usize,
        length: usize,
    ) -> OSStatus;

    fn CMSampleBufferCreateReady(
        allocator: CFTypeRef,
        data: CFTypeRef,
        format: CFTypeRef,
        samples: isize,
        timing_entries: isize,
        timing: *const c_void,
        size_entries: isize,
        sizes: *const usize,
        out: *mut CFTypeRef,
    ) -> OSStatus;

    fn CMSampleBufferGetSampleAttachmentsArray(buffer: CFTypeRef, create: u8) -> CFTypeRef;
}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVLayerVideoGravityResizeAspectFill: &'static AnyObject;
}

const ASSURE_MEMORY_NOW: u32 = 1;
const STATUS_FAILED: isize = 2;

/// The `UIView` iced draws into.
fn view(window: &dyn iced::window::Window) -> Option<&AnyObject> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::UiKit(handle) => {
            Some(unsafe { handle.ui_view.cast::<AnyObject>().as_ref() })
        }
        _ => None,
    }
}

/// A CoreAnimation layer handed to the player thread.
struct Layer(Retained<AnyObject>);

// `AVSampleBufferDisplayLayer` takes samples from any thread.
unsafe impl Send for Layer {}
unsafe impl Sync for Layer {}

thread_local! {
    static VIDEO: RefCell<Option<Arc<Layer>>> = const { RefCell::new(None) };
}

/// Pauses the player while the app is in the background.
pub static PAUSED: AtomicBool = AtomicBool::new(false);

/// Puts an `AVSampleBufferDisplayLayer` under iced's Metal layer and starts
/// playing the bundled clip in a loop on its own thread, so video frames never
/// wait for iced.
pub fn start_video(window: &dyn iced::window::Window) -> Result<(), String> {
    let view = view(window).ok_or("no UIKit view")?;
    let clip = Clip::parse(include_bytes!("../assets/clip.h264"));
    let format = Format::new(&clip)?;

    let class = AnyClass::get(c"AVSampleBufferDisplayLayer").ok_or("no AVFoundation")?;
    let layer: Retained<AnyObject> = unsafe { msg_send![class, new] };

    unsafe {
        let _: () = msg_send![&*layer, setVideoGravity: AVLayerVideoGravityResizeAspectFill];
        let root: *mut AnyObject = msg_send![view, layer];
        let bounds: CGRect = msg_send![view, bounds];
        let _: () = msg_send![&*layer, setFrame: bounds];
        // Index 0 is under the Metal sublayer wgpu adds to the view.
        let _: () = msg_send![root, insertSublayer: &*layer, atIndex: 0u32];
    }

    let layer = Arc::new(Layer(layer));
    VIDEO.with(|video| *video.borrow_mut() = Some(layer.clone()));

    let frames = clip.frames.len();
    let _ = std::thread::Builder::new()
        .name("video".into())
        .spawn(move || play(&layer, &clip, &format));

    say!("video layer attached, {frames} frames");
    Ok(())
}

/// Keeps the video layer the size of the view after a rotation.
pub fn layout_video(window: &dyn iced::window::Window) {
    let Some(view) = view(window) else { return };

    VIDEO.with(|video| {
        if let Some(layer) = video.borrow().as_ref() {
            unsafe {
                let bounds: CGRect = msg_send![view, bounds];
                let transaction = AnyClass::get(c"CATransaction").unwrap();
                let _: () = msg_send![transaction, begin];
                let _: () = msg_send![transaction, setDisableActions: true];
                let _: () = msg_send![&*layer.0, setFrame: bounds];
                let _: () = msg_send![transaction, commit];
            }
        }
    });
}

struct Format(CFTypeRef);

unsafe impl Send for Format {}

impl Format {
    fn new(clip: &Clip) -> Result<Self, String> {
        let pointers = [clip.sps.as_ptr(), clip.pps.as_ptr()];
        let sizes = [clip.sps.len(), clip.pps.len()];
        let mut format = ptr::null();

        let status = unsafe {
            CMVideoFormatDescriptionCreateFromH264ParameterSets(
                ptr::null(),
                2,
                pointers.as_ptr(),
                sizes.as_ptr(),
                4,
                &mut format,
            )
        };

        (status == 0)
            .then_some(Format(format))
            .ok_or(format!("format description: {status}"))
    }
}

impl Drop for Format {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

fn play(layer: &Layer, clip: &Clip, format: &Format) {
    let frame_time = Duration::from_secs(1) / 30;
    let mut next = 0;
    let mut deadline = Instant::now();

    loop {
        deadline += frame_time;
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()));

        if PAUSED.load(Ordering::Relaxed) {
            // Decoding stops in the background; start again from a key frame.
            next = 0;
            deadline = Instant::now();
            continue;
        }

        unsafe {
            let status: isize = msg_send![&*layer.0, status];
            let needs_flush: bool = msg_send![&*layer.0, requiresFlushToResumeDecoding];

            if status == STATUS_FAILED || needs_flush {
                say!("video decoder reset (status {status})");
                let _: () = msg_send![&*layer.0, flush];
                next = 0;
            }
        }

        if let Some(sample) = sample(&clip.frames[next], format) {
            unsafe {
                let _: () =
                    msg_send![&*layer.0, enqueueSampleBuffer: sample.cast::<OpaqueSampleBuffer>()];
                CFRelease(sample);
            }
        }

        next = (next + 1) % clip.frames.len();
    }
}

/// Wraps one frame in a `CMSampleBuffer` shown as soon as it is decoded,
/// as a live stream would be.
fn sample(frame: &[u8], format: &Format) -> Option<CFTypeRef> {
    unsafe {
        let mut block = ptr::null();
        let status = CMBlockBufferCreateWithMemoryBlock(
            ptr::null(),
            ptr::null_mut(),
            frame.len(),
            ptr::null(),
            ptr::null(),
            0,
            frame.len(),
            ASSURE_MEMORY_NOW,
            &mut block,
        );
        if status != 0 {
            return None;
        }

        let _ = CMBlockBufferReplaceDataBytes(frame.as_ptr().cast(), block, 0, frame.len());

        let mut sample = ptr::null();
        let size = frame.len();
        let status = CMSampleBufferCreateReady(
            ptr::null(),
            block,
            format.0,
            1,
            0,
            ptr::null(),
            1,
            &size,
            &mut sample,
        );
        CFRelease(block);
        if status != 0 {
            return None;
        }

        let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, 1);
        if !attachments.is_null() {
            CFDictionarySetValue(
                CFArrayGetValueAtIndex(attachments, 0),
                kCMSampleAttachmentKey_DisplayImmediately,
                kCFBooleanTrue,
            );
        }

        Some(sample)
    }
}

/// Plays the part of a Japanese keyboard on the view that holds the keyboard
/// focus: marks "にほん" as text being composed, then commits "日本".
pub fn compose(window: &dyn iced::window::Window, step: Compose) {
    let Some(view) = view(window) else { return };

    unsafe {
        let responds: bool =
            msg_send![view, respondsToSelector: sel!(setMarkedText:selectedRange:)];
        if !responds {
            say!("the view does not take marked text");
            return;
        }

        let class = AnyClass::get(c"NSString").unwrap();
        let text = match step {
            Compose::Mark => "にほん",
            Compose::Commit => "日本",
        };
        let string: Retained<AnyObject> = msg_send![
            class,
            stringWithUTF8String: format!("{text}\0").as_ptr().cast::<std::ffi::c_char>()
        ];

        match step {
            Compose::Mark => {
                let selection = NSRange {
                    location: 3,
                    length: 0,
                };
                let _: () = msg_send![view, setMarkedText: &*string, selectedRange: selection];
            }
            Compose::Commit => {
                let _: () = msg_send![view, insertText: &*string];
            }
        }
    }

    say!("compose {step:?}");
}

#[derive(Debug, Clone, Copy)]
pub enum Compose {
    Mark,
    Commit,
}

/// Appends a line to `ios_demo.log` in the app's temporary folder.
pub fn log(line: &str) {
    use std::io::Write;

    let path = std::env::temp_dir().join("ios_demo.log");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{line}");
    }
}

/// Copies winit's log of what the keyboard sends the text input, and of the
/// display link that paces redraws, into `ios_demo.log`.
pub fn log_winit() {
    struct Logger;

    const TARGETS: [(&str, &str); 2] = [
        ("winit::ios::text_input", "uikit"),
        ("winit::ios::display_link", "display link:"),
    ];

    impl ::log::Log for Logger {
        fn enabled(&self, metadata: &::log::Metadata<'_>) -> bool {
            TARGETS
                .iter()
                .any(|(target, _)| metadata.target().starts_with(target))
        }

        fn log(&self, record: &::log::Record<'_>) {
            let target = record.metadata().target();
            if let Some((_, prefix)) = TARGETS.iter().find(|(t, _)| target.starts_with(t)) {
                log(&format!("{prefix} {}", record.args()));
            }
        }

        fn flush(&self) {}
    }

    if ::log::set_logger(&Logger).is_ok() {
        ::log::set_max_level(::log::LevelFilter::Debug);
    }
}

/// Writes a panic's message and place into `ios_demo.log`, as a crash report omits them.
pub fn log_panics() {
    std::panic::set_hook(Box::new(|info| {
        log(&format!(
            "panic {info}\n{}",
            std::backtrace::Backtrace::force_capture()
        ));
    }));
}
