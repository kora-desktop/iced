//! Lab-only: what each frame asks the GPU to shade, printed when `ICED_GPU_STATS` is set.
use std::cell::RefCell;

#[derive(Debug, Default, Clone)]
pub struct Stats {
    pub viewport_px: f64,
    pub draws: u32,
    pub solids: u32,
    pub split_runs: u32,
    pub mid_opaque_px: f64,
    pub mid_blend_px: f64,
    pub edge_px: f64,
    pub full_px: f64,
    pub full_effects_px: f64,
    pub gradient_px: f64,
    pub panel_px: f64,
    pub images: u32,
    pub image_px: f64,
    pub text_layers: u32,
    pub text_items: u32,
    pub offscreen: u32,
    pub blur_regions: u32,
    pub frame_offscreen: bool,
    pub passes: u32,
    pub pass_sites: Vec<String>,
    pub mesh_layers: u32,
    pub meshes: u32,
    pub mesh_px: f64,
    pub msaa: bool,
    pub primitive_breaks: u32,
    pub image_uploads: u32,
    pub image_upload_bytes: u64,
    pub big: Vec<String>,
    pub groups: Vec<String>,
}

thread_local! {
    static STATS: RefCell<Stats> = RefCell::new(Stats::default());
}

/// An Android system property, read once per name by the callers below.
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
fn property(name: &str) -> Option<String> {
    use std::ffi::{CStr, CString, c_char, c_int};
    unsafe extern "C" {
        fn __system_property_get(name: *const c_char, value: *mut c_char) -> c_int;
    }
    let name = CString::new(name).ok()?;
    let mut value = [0 as c_char; 92];
    // SAFETY: `value` has room for PROP_VALUE_MAX bytes, as the call requires.
    let len = unsafe { __system_property_get(name.as_ptr(), value.as_mut_ptr()) };
    // SAFETY: the call wrote a NUL-terminated string.
    (len > 0).then(|| {
        unsafe { CStr::from_ptr(value.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    })
}

#[cfg(not(target_os = "android"))]
fn property(_name: &str) -> Option<String> {
    None
}

/// `ICED_GPU_STATS` set, or `debug.iced.gpu_stats` = 1 on Android.
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("ICED_GPU_STATS").is_some()
            || property("debug.iced.gpu_stats").as_deref() == Some("1")
    })
}

/// `ICED_GROUND=0`, or `debug.iced.ground` = 0 on Android: draw the ground as quads (A/B).
pub fn ground_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| {
        let off = std::env::var("ICED_GROUND").as_deref() == Ok("0")
            || property("debug.iced.ground").as_deref() == Some("0");
        log::warn!("GPUSTATS ground {}", if off { "off" } else { "on" });
        off
    })
}

/// `ICED_GROUPS=0`, or `debug.iced.groups` = 0 on Android: composite every group where its
/// layers come, and fade none in its colour (A/B).
pub fn groups_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| {
        let off = std::env::var("ICED_GROUPS").as_deref() == Ok("0")
            || property("debug.iced.groups").as_deref() == Some("0");
        log::warn!("GPUSTATS groups {}", if off { "off" } else { "on" });
        off
    })
}

pub fn with(f: impl FnOnce(&mut Stats)) {
    if enabled() {
        STATS.with(|s| f(&mut s.borrow_mut()));
    }
}

/// Area of `[x0,y0,x1,y1]` inside `clip` (physical px).
pub fn area(r: [f32; 4], clip: [f32; 4]) -> f64 {
    let w = (r[2].min(clip[2]) - r[0].max(clip[0])).max(0.0);
    let h = (r[3].min(clip[3]) - r[1].max(clip[1])).max(0.0);
    f64::from(w) * f64::from(h)
}

/// Counts each render pass a frame begins.
pub trait Counted {
    #[track_caller]
    fn counted(&mut self) -> &mut Self;
}

impl Counted for wgpu::CommandEncoder {
    #[track_caller]
    fn counted(&mut self) -> &mut Self {
        let at = std::panic::Location::caller();
        with(|s| {
            s.passes += 1;
            s.pass_sites.push(format!(
                "{}:{}",
                at.file().rsplit('/').next().unwrap_or(""),
                at.line()
            ));
        });
        self
    }
}

pub fn finish() {
    if !enabled() {
        return;
    }
    STATS.with(|s| {
        let s = std::mem::take(&mut *s.borrow_mut());
        let v = s.viewport_px.max(1.0);
        let shaded = s.mid_opaque_px
            + s.mid_blend_px
            + s.edge_px
            + s.full_px
            + s.full_effects_px
            + s.gradient_px
            + s.panel_px
            + s.image_px;
        let (glyphs, glyph_px, text_uploads, text_upload_bytes, text_prepares) =
            cryoglyph::lab_stats::take();
        let glyph_px = glyph_px as f64;
        let blended = shaded - s.mid_opaque_px + glyph_px;
        let line = format!(
            "GPUSTATS passes={} mesh_layers={} meshes={} mesh={:.3} msaa={} prim_breaks={} glyphs={} glyph={:.3} blended={:.2} text_prepares={} text_up={}/{}B image_up={}/{}B draws={} solids={} runs={} mid_opaque={:.2} mid_blend={:.2} edge={:.2} full={:.2} full_fx={:.2} grad={:.2} panel={:.2} images={} image={:.2} text_layers={} text_items={} offscreen={} blur={} frame_offscreen={} shaded={:.2} big={:?} pass_sites={:?} groups={:?}",
            s.passes,
            s.mesh_layers,
            s.meshes,
            s.mesh_px / v,
            s.msaa,
            s.primitive_breaks,
            glyphs,
            glyph_px / v,
            blended / v,
            text_prepares,
            text_uploads,
            text_upload_bytes,
            s.image_uploads,
            s.image_upload_bytes,
            s.draws,
            s.solids,
            s.split_runs,
            s.mid_opaque_px / v,
            s.mid_blend_px / v,
            s.edge_px / v,
            s.full_px / v,
            s.full_effects_px / v,
            s.gradient_px / v,
            s.panel_px / v,
            s.images,
            s.image_px / v,
            s.text_layers,
            s.text_items,
            s.offscreen,
            s.blur_regions,
            s.frame_offscreen,
            (shaded + glyph_px) / v,
            s.big,
            s.pass_sites,
            s.groups,
        );
        if cfg!(target_os = "android") {
            log::warn!("{line}");
        } else {
            eprintln!("{line}");
        }
    });
}
