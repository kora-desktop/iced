//! A compositor is responsible for initializing a renderer and managing window
//! surfaces.
use crate::core::Color;
use crate::futures::{MaybeSend, MaybeSync};
use crate::{Error, Settings, Shell, Viewport};

use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use thiserror::Error;

use std::borrow::Cow;

/// A graphics compositor that can draw to windows.
pub trait Compositor: Sized {
    /// The iced renderer of the backend.
    type Renderer;

    /// The surface of the backend.
    type Surface;

    /// Creates a new [`Compositor`].
    fn new(
        settings: Settings,
        display: impl Display + Clone,
        compatible_window: impl Window + Clone,
        shell: Shell,
    ) -> impl Future<Output = Result<Self, Error>> {
        Self::with_backend(settings, display, compatible_window, shell, None)
    }

    /// Starts setting up the device before the first window exists, for [`Self::new`] to
    /// pick up. Does nothing unless the compositor gains from it.
    fn prepare(_settings: Settings) {}

    /// A renderer that lays out but never draws, available before any compositor exists, so
    /// the first frame can be laid out while [`Self::new`] sets up the device. Lay out again
    /// with the window's own renderer before drawing.
    fn layout_renderer(_settings: Settings) -> Option<Self::Renderer> {
        None
    }

    /// Starts creating the surface of the first window on another thread, for
    /// [`Self::create_surface`] to pick up, while its interface is laid out. Does nothing unless
    /// the compositor gains from it.
    fn prepare_surface(_window: impl Window + Clone, _width: u32, _height: u32) {}

    /// Creates a new [`Compositor`] with a backend preference.
    ///
    /// If the backend does not match the preference, it will return
    /// [`Error::GraphicsAdapterNotFound`].
    fn with_backend(
        settings: Settings,
        display: impl Display + Clone,
        compatible_window: impl Window + Clone,
        shell: Shell,
        backend: Option<&str>,
    ) -> impl Future<Output = Result<Self, Error>>;

    /// Creates a [`Self::Renderer`] for the [`Compositor`].
    fn create_renderer(&self) -> Self::Renderer;

    /// Crates a new [`Surface`] for the given window.
    ///
    /// [`Surface`]: Self::Surface
    fn create_surface<W: Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface;

    /// Configures a new [`Surface`] with the given dimensions.
    ///
    /// [`Surface`]: Self::Surface
    fn configure_surface(&mut self, surface: &mut Self::Surface, width: u32, height: u32);

    /// Returns [`Information`] used by this [`Compositor`].
    fn information(&self) -> Information;

    /// Whether the GPU device behind this [`Compositor`] was lost.
    ///
    /// Nothing it draws reaches the screen again: a new [`Compositor`] has to replace it,
    /// with new renderers and surfaces.
    fn is_lost(&self) -> bool {
        false
    }

    /// Loads a font from its bytes.
    fn load_font(&mut self, font: Cow<'static, [u8]>) {
        crate::text::font_system()
            .write()
            .expect("Write to font system")
            .load_font(font);
    }

    /// Presents the [`Renderer`] primitives to the next frame of the given [`Surface`].
    ///
    /// [`Renderer`]: Self::Renderer
    /// [`Surface`]: Self::Surface
    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), SurfaceError>;

    /// Calls `queued` right after each frame of the [`Surface`] is queued for the display, on
    /// the thread that queues it, which may not be the program's. Does nothing by default.
    ///
    /// [`Surface`]: Self::Surface
    fn on_frame_queued(&mut self, _surface: &mut Self::Surface, _queued: FrameQueued) {}

    /// Calls `timelines` before each frame of the [`Surface`] is queued, for the display refreshes
    /// the frame can be shown at, so that it can name the one it is for, and `skip` when the
    /// window's next vsync should draw nothing, as a frame goes a refresh later than its own.
    /// Does nothing by default.
    ///
    /// [`Surface`]: Self::Surface
    fn on_frame_timelines(
        &mut self,
        _surface: &mut Self::Surface,
        _timelines: TimelineSource,
        _skip: SkipVsync,
    ) {
    }

    /// Screenshots the current [`Renderer`] primitives to an offscreen texture, and returns the bytes of
    /// the texture ordered as `RGBA` in the `sRGB` color space.
    ///
    /// [`Renderer`]: Self::Renderer
    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8>;
}

/// What [`Compositor::on_frame_queued`] calls.
pub type FrameQueued = std::sync::Arc<dyn Fn() + Send + Sync>;

/// What [`Compositor::on_frame_timelines`] calls: the refreshes the display offered at the vsync
/// behind the frame being drawn, or `None` when the platform tells none.
pub type TimelineSource = std::sync::Arc<dyn Fn() -> Option<FrameTimelines> + Send + Sync>;

/// What [`Compositor::on_frame_timelines`] calls for the window's next vsync to draw nothing.
pub type SkipVsync = std::sync::Arc<dyn Fn() + Send + Sync>;

/// The display refreshes a frame can be shown at, as offered at one vsync, earliest first.
/// Times are nanoseconds of the clock the platform presents by (`CLOCK_MONOTONIC` on Android).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrameTimelines {
    /// When the vsync that offered them happened.
    pub vsync: i64,
    /// The refreshes, earliest first.
    pub timelines: Vec<FrameTimeline>,
}

/// One display refresh that a frame can be shown at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameTimeline {
    /// The platform's id of the vsync it belongs to.
    pub vsync_id: i64,
    /// When a frame for it is expected to be on the display.
    pub presentation: i64,
    /// When a frame must reach the compositor to be shown at it.
    pub deadline: i64,
}

/// A window that can be used in a [`Compositor`].
///
/// This is just a convenient super trait of the `raw-window-handle`
/// traits.
pub trait Window: HasWindowHandle + HasDisplayHandle + MaybeSend + MaybeSync + 'static {}

impl<T> Window for T where T: HasWindowHandle + HasDisplayHandle + MaybeSend + MaybeSync + 'static {}

/// An owned display handle that can be used in a [`Compositor`].
///
/// This is just a convenient super trait of the `raw-window-handle`
/// trait.
pub trait Display: HasDisplayHandle + MaybeSend + MaybeSync + 'static {}

impl<T> Display for T where T: HasDisplayHandle + MaybeSend + MaybeSync + 'static {}

/// Defines the default compositor of a renderer.
pub trait Default {
    /// The compositor of the renderer.
    type Compositor: Compositor<Renderer = Self>;
}

/// Result of an unsuccessful call to [`Compositor::present`].
#[derive(Clone, PartialEq, Eq, Debug, Error)]
pub enum SurfaceError {
    /// A timeout was encountered while trying to acquire the next frame.
    #[error("A timeout was encountered while trying to acquire the next frame")]
    Timeout,
    /// The underlying surface has changed, and therefore the surface must be updated.
    #[error("The underlying surface has changed, and therefore the surface must be updated.")]
    Outdated,
    /// Presenting panicked, as a broken connection to the display server makes it. The
    /// surface must be updated, but may well fail again.
    #[error("Presenting the surface panicked")]
    Panicked,
    /// The swap chain has been lost and needs to be recreated.
    #[error("The surface has been lost and needs to be recreated")]
    Lost,
    /// There is no more memory left to allocate a new frame.
    #[error("There is no more memory left to allocate a new frame")]
    OutOfMemory,
    /// Acquiring a texture failed with a generic error.
    #[error("Acquiring a texture failed with a generic error")]
    Other,
}

/// Contains information about the graphics (e.g. graphics adapter, graphics backend).
#[derive(Debug)]
pub struct Information {
    /// Contains the graphics adapter.
    pub adapter: String,
    /// Contains the graphics backend.
    pub backend: String,
}

#[cfg(debug_assertions)]
impl Compositor for () {
    type Renderer = ();
    type Surface = ();

    async fn with_backend(
        _settings: Settings,
        _display: impl Display,
        _compatible_window: impl Window + Clone,
        _shell: Shell,
        _preferred_backend: Option<&str>,
    ) -> Result<Self, Error> {
        Ok(())
    }

    fn create_renderer(&self) -> Self::Renderer {}

    fn create_surface<W: Window + Clone>(
        &mut self,
        _window: W,
        _width: u32,
        _height: u32,
    ) -> Self::Surface {
    }

    fn configure_surface(&mut self, _surface: &mut Self::Surface, _width: u32, _height: u32) {}

    fn load_font(&mut self, _font: Cow<'static, [u8]>) {}

    fn information(&self) -> Information {
        Information {
            adapter: String::from("Null Renderer"),
            backend: String::from("Null"),
        }
    }

    fn present(
        &mut self,
        _renderer: &mut Self::Renderer,
        _surface: &mut Self::Surface,
        _viewport: &Viewport,
        _background_color: Color,
        _on_pre_present: impl FnOnce(),
    ) -> Result<(), SurfaceError> {
        Ok(())
    }

    fn screenshot(
        &mut self,
        _renderer: &mut Self::Renderer,
        _viewport: &Viewport,
        _background_color: Color,
    ) -> Vec<u8> {
        vec![]
    }
}

#[cfg(debug_assertions)]
impl Default for () {
    type Compositor = ();
}
