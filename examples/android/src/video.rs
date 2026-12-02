//! Plays `clip.mp4` from the APK's assets with MediaCodec into a layer under the window.
//!
//! The decoder renders into an `AImageReader`; each frame's buffer goes to a child
//! `ASurfaceControl` of the window, placed below it. The system compositor blends the two,
//! so the video never waits for iced to draw.
use std::collections::VecDeque;
use std::ffi::{CStr, c_char, c_void};
use std::ptr::{NonNull, null_mut};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use iced::android::AndroidApp;
use ndk_sys as sys;

#[repr(C)]
struct ASurfaceControl(c_void);
#[repr(C)]
struct ASurfaceTransaction(c_void);

#[link(name = "android")]
unsafe extern "C" {
    fn ASurfaceControl_createFromWindow(
        parent: *mut sys::ANativeWindow,
        name: *const c_char,
    ) -> *mut ASurfaceControl;
    fn ASurfaceControl_release(control: *mut ASurfaceControl);
    fn ASurfaceTransaction_create() -> *mut ASurfaceTransaction;
    fn ASurfaceTransaction_delete(transaction: *mut ASurfaceTransaction);
    fn ASurfaceTransaction_apply(transaction: *mut ASurfaceTransaction);
    fn ASurfaceTransaction_setBuffer(
        transaction: *mut ASurfaceTransaction,
        control: *mut ASurfaceControl,
        buffer: *mut sys::AHardwareBuffer,
        acquire_fence: i32,
    );
    fn ASurfaceTransaction_setGeometry(
        transaction: *mut ASurfaceTransaction,
        control: *mut ASurfaceControl,
        source: *const sys::ARect,
        destination: *const sys::ARect,
        transform: i32,
    );
    fn ASurfaceTransaction_setZOrder(
        transaction: *mut ASurfaceTransaction,
        control: *mut ASurfaceControl,
        z: i32,
    );
}

const FORMAT_PRIVATE: i32 = 0x22;
const USAGE_GPU_SAMPLED: u64 = 1 << 8;
const USAGE_COMPOSER_OVERLAY: u64 = 1 << 11;
const END_OF_STREAM: u32 = 4;

struct Layer {
    app: AndroidApp,
    window: Option<ndk::native_window::NativeWindow>,
    control: *mut ASurfaceControl,
    video: (i32, i32),
    shown: VecDeque<*mut sys::AImage>,
}

// SAFETY: the raw pointers are only used while the mutex is held.
unsafe impl Send for Layer {}

static LAYER: Mutex<Option<Layer>> = Mutex::new(None);
static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Starts decoding on its own thread. Frames show once a window exists.
///
/// A recreated activity calls this again with its own app; the decoder keeps running and
/// moves its layer to the new activity's window.
pub fn start(app: &AndroidApp) {
    if let Some(layer) = LAYER.lock().unwrap().as_mut() {
        layer.app = app.clone();
    }
    if STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }

    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("video".into())
        .spawn(move || {
            if let Err(error) = decode(app) {
                log::error!("video: {error}");
            }
        });
}

/// Moves the layer onto the current native window. Android gives the app a new window
/// after every resume, and the old layer goes with the old window.
pub fn follow_window() {
    if let Some(layer) = LAYER.lock().unwrap().as_mut() {
        attach(layer);
    }
}

/// Every frame checks the window too: a resume at the same size sends iced no event.
fn attach(layer: &mut Layer) {
    let window = layer.app.native_window();
    if window.as_ref().map(|w| w.ptr()) == layer.window.as_ref().map(|w| w.ptr()) {
        return;
    }

    if !layer.control.is_null() {
        // SAFETY: created by `ASurfaceControl_createFromWindow` below.
        unsafe { ASurfaceControl_release(layer.control) };
        layer.control = null_mut();
    }

    if let Some(window) = &window {
        // SAFETY: the window is alive while `layer.window` holds a reference to it.
        layer.control =
            unsafe { ASurfaceControl_createFromWindow(window.ptr().as_ptr(), c"video".as_ptr()) };
        log::info!(
            "video: layer on window {}x{}",
            window.width(),
            window.height()
        );
    }
    layer.window = window;
}

unsafe extern "C" fn on_image(_context: *mut c_void, reader: *mut sys::AImageReader) {
    let mut image = null_mut();
    // SAFETY: the reader outlives its listener.
    if unsafe { sys::AImageReader_acquireLatestImage(reader, &mut image) }.0 != 0 || image.is_null()
    {
        return;
    }

    let mut guard = LAYER.lock().unwrap();
    let Some(layer) = guard.as_mut() else {
        // SAFETY: acquired above.
        unsafe { sys::AImage_delete(image) };
        return;
    };

    attach(layer);
    if !layer.control.is_null() {
        if let Some(window) = &layer.window {
            let (width, height) = (window.width(), window.height());
            present(layer.control, image, layer.video, (width, height));
        }
    }

    // SurfaceFlinger may still read the last couple of buffers.
    layer.shown.push_back(image);
    while layer.shown.len() > 2 {
        // SAFETY: acquired from the reader and no longer on screen.
        unsafe { sys::AImage_delete(layer.shown.pop_front().unwrap()) };
    }
}

/// Shows the frame letterboxed in the window, below the window's own surface.
fn present(
    control: *mut ASurfaceControl,
    image: *mut sys::AImage,
    (video_w, video_h): (i32, i32),
    (window_w, window_h): (i32, i32),
) {
    // A window being torn down reports an error code as its size; SurfaceFlinger aborts the
    // process on an empty destination.
    if window_w <= 0 || window_h <= 0 || video_w <= 0 || video_h <= 0 {
        return;
    }

    let mut buffer = null_mut();
    // SAFETY: valid image; the buffer stays owned by the image.
    if unsafe { sys::AImage_getHardwareBuffer(image, &mut buffer) }.0 != 0 || buffer.is_null() {
        return;
    }

    let scale = f64::min(
        window_w as f64 / video_w as f64,
        window_h as f64 / video_h as f64,
    );
    let (w, h) = (
        (video_w as f64 * scale) as i32,
        (video_h as f64 * scale) as i32,
    );
    let (x, y) = ((window_w - w) / 2, (window_h - h) / 2);
    let source = sys::ARect {
        left: 0,
        top: 0,
        right: video_w,
        bottom: video_h,
    };
    let destination = sys::ARect {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    };

    // SAFETY: control and buffer are valid for the transaction's lifetime.
    unsafe {
        let transaction = ASurfaceTransaction_create();
        ASurfaceTransaction_setBuffer(transaction, control, buffer, -1);
        ASurfaceTransaction_setGeometry(transaction, control, &source, &destination, 0);
        ASurfaceTransaction_setZOrder(transaction, control, -1);
        ASurfaceTransaction_apply(transaction);
        ASurfaceTransaction_delete(transaction);
    }
}

fn decode(app: AndroidApp) -> Result<(), String> {
    // SAFETY: plain NDK calls, checked as they go; the objects live until the process ends.
    unsafe {
        let assets = app.asset_manager();
        let asset = sys::AAssetManager_open(assets.ptr().as_ptr(), c"clip.mp4".as_ptr(), 0);
        let asset = NonNull::new(asset).ok_or("clip.mp4 missing from assets")?;
        let (mut start, mut length) = (0, 0);
        let fd = sys::AAsset_openFileDescriptor64(asset.as_ptr(), &mut start, &mut length);
        if fd < 0 {
            return Err("clip.mp4 is compressed in the APK".into());
        }

        let extractor = sys::AMediaExtractor_new();
        if sys::AMediaExtractor_setDataSourceFd(extractor, fd, start, length).0 != 0 {
            return Err("cannot read clip.mp4".into());
        }

        let mut track = None;
        for index in 0..sys::AMediaExtractor_getTrackCount(extractor) {
            let format = sys::AMediaExtractor_getTrackFormat(extractor, index);
            let mut mime: *const c_char = std::ptr::null();
            if sys::AMediaFormat_getString(format, sys::AMEDIAFORMAT_KEY_MIME, &mut mime)
                && CStr::from_ptr(mime).to_bytes().starts_with(b"video/")
            {
                track = Some((index, format, CStr::from_ptr(mime).to_owned()));
                break;
            }
            sys::AMediaFormat_delete(format);
        }
        let (index, format, mime) = track.ok_or("no video track")?;
        let _ = sys::AMediaExtractor_selectTrack(extractor, index);

        let (mut width, mut height) = (0, 0);
        let _ = sys::AMediaFormat_getInt32(format, sys::AMEDIAFORMAT_KEY_WIDTH, &mut width);
        let _ = sys::AMediaFormat_getInt32(format, sys::AMEDIAFORMAT_KEY_HEIGHT, &mut height);

        let mut reader = null_mut();
        if sys::AImageReader_newWithUsage(
            width,
            height,
            FORMAT_PRIVATE,
            USAGE_GPU_SAMPLED | USAGE_COMPOSER_OVERLAY,
            6,
            &mut reader,
        )
        .0 != 0
        {
            return Err("cannot make an image reader".into());
        }
        let mut listener = sys::AImageReader_ImageListener {
            context: null_mut(),
            onImageAvailable: Some(on_image),
        };
        let _ = sys::AImageReader_setImageListener(reader, &mut listener);
        std::mem::forget(listener);
        let mut output = null_mut();
        let _ = sys::AImageReader_getWindow(reader, &mut output);

        *LAYER.lock().unwrap() = Some(Layer {
            app: app.clone(),
            window: None,
            control: null_mut(),
            video: (width, height),
            shown: VecDeque::new(),
        });

        let codec = sys::AMediaCodec_createDecoderByType(mime.as_ptr());
        if codec.is_null() {
            return Err(format!("no decoder for {mime:?}"));
        }
        if sys::AMediaCodec_configure(codec, format, output, null_mut(), 0).0 != 0
            || sys::AMediaCodec_start(codec).0 != 0
        {
            return Err(format!("cannot start the {mime:?} decoder"));
        }
        log::info!("video: decoding {mime:?} {width}x{height}");

        let mut clock = Instant::now();
        let mut input_done = false;
        loop {
            if !input_done {
                let slot = sys::AMediaCodec_dequeueInputBuffer(codec, 2_000);
                if slot >= 0 {
                    let mut capacity = 0;
                    let buffer =
                        sys::AMediaCodec_getInputBuffer(codec, slot as usize, &mut capacity);
                    let size = sys::AMediaExtractor_readSampleData(extractor, buffer, capacity);
                    if size < 0 {
                        let _ = sys::AMediaCodec_queueInputBuffer(
                            codec,
                            slot as usize,
                            0,
                            0,
                            0,
                            END_OF_STREAM,
                        );
                        input_done = true;
                    } else {
                        let time = sys::AMediaExtractor_getSampleTime(extractor);
                        let _ = sys::AMediaCodec_queueInputBuffer(
                            codec,
                            slot as usize,
                            0,
                            size as usize,
                            time as u64,
                            0,
                        );
                        let _ = sys::AMediaExtractor_advance(extractor);
                    }
                }
            }

            let mut info = std::mem::zeroed::<sys::AMediaCodecBufferInfo>();
            let slot = sys::AMediaCodec_dequeueOutputBuffer(codec, &mut info, 2_000);
            if slot >= 0 {
                let due = clock + Duration::from_micros(info.presentationTimeUs.max(0) as u64);
                if let Some(wait) = due.checked_duration_since(Instant::now()) {
                    std::thread::sleep(wait);
                }
                let _ = sys::AMediaCodec_releaseOutputBuffer(codec, slot as usize, info.size > 0);

                if info.flags & END_OF_STREAM != 0 {
                    // Loop the clip.
                    let _ = sys::AMediaCodec_flush(codec);
                    let _ = sys::AMediaExtractor_seekTo(
                        extractor,
                        0,
                        sys::SeekMode::AMEDIAEXTRACTOR_SEEK_CLOSEST_SYNC,
                    );
                    input_done = false;
                    clock = Instant::now();
                }
            }
        }
    }
}
