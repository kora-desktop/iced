//! Popup surface management for Wayland xdg_popup.
//!
//! This module provides infrastructure for rendering content to popup surfaces
//! that can extend outside their parent window bounds.

use crate::core::time::{Duration, Instant};
use crate::core::{Event, Point, Size, mouse, theme, touch, window};
use crate::graphics::compositor::SurfaceError;
use crate::graphics::{Compositor, Viewport};
use crate::program::Program;
use crate::runtime::platform_specific::wayland::popup as runtime_popup;
use crate::runtime::user_interface;
use crate::window::{SurfaceErrors, Window};

use std::collections::{BTreeMap, BTreeSet};
use std::ptr::NonNull;

use winit::event::WindowEvent;
use winit::keyboard::ModifiersState;
use winit::platform::wayland::PopupFrames;
use winit::raw_window_handle;

/// Unique ID for a popup surface within iced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PopupId(pub u64);

impl PopupId {
    /// Generate a new unique popup ID.
    #[allow(dead_code)]
    pub fn unique() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        Self(COUNTER.fetch_add(1, Ordering::Relaxed))
    }
}

/// Where the mouse and the last finger are on a popup.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pointer {
    mouse: Option<Point>,
    /// The finger stays here once it lifts, until the mouse is used.
    finger: Option<Point>,
}

impl Pointer {
    pub fn mouse(at: Point) -> Self {
        Self {
            mouse: Some(at),
            finger: None,
        }
    }

    pub fn update(&mut self, event: &Event) {
        use mouse::Event::{ButtonPressed, ButtonReleased, CursorLeft, CursorMoved, WheelScrolled};
        use touch::Event::{FingerLifted, FingerLost, FingerMoved, FingerPressed};

        match event {
            Event::Mouse(CursorMoved { position }) => *self = Self::mouse(*position),
            Event::Mouse(CursorLeft) => self.mouse = None,
            // A mouse at rest is used where it was.
            Event::Mouse(ButtonPressed(_) | ButtonReleased(_) | WheelScrolled { .. })
                if self.mouse.is_some() =>
            {
                self.finger = None;
            }
            Event::Touch(
                FingerPressed { position, .. }
                | FingerMoved { position, .. }
                | FingerLifted { position, .. }
                | FingerLost { position, .. },
            ) => self.finger = Some(*position),
            _ => {}
        }
    }

    /// The cursor widgets see. A finger's levitates, as a window's does.
    pub fn cursor(self) -> mouse::Cursor {
        match (self.finger, self.mouse) {
            (Some(at), _) => mouse::Cursor::Levitating(at),
            (None, Some(at)) => mouse::Cursor::Available(at),
            (None, None) => mouse::Cursor::Unavailable,
        }
    }

    pub fn is_mouse_over(self) -> bool {
        self.mouse.is_some()
    }
}

/// Asks `window`, which draws a popup, for the frame the popup `wants`. One that is due stays due.
pub fn request_redraw<P, C>(window: &mut Window<P, C>, wants: window::RedrawRequest)
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    let due = window.redraw_at;
    window.request_redraw(wants, "popup");
    window.redraw_at = due.into_iter().chain(window.redraw_at).min();
}

/// The frame a popup wants after it was `updated`.
pub fn wanted_frame(updated: &user_interface::State) -> window::RedrawRequest {
    match updated {
        user_interface::State::Updated { redraw_request, .. } => *redraw_request,
        user_interface::State::Outdated { .. } => window::RedrawRequest::Wait,
    }
}

/// Raw window handles for a Wayland popup surface.
/// Implements HasWindowHandle and HasDisplayHandle for wgpu surface creation.
#[derive(Clone)]
pub struct PopupSurface {
    surface_ptr: NonNull<std::ffi::c_void>,
    display_ptr: NonNull<std::ffi::c_void>,
}

impl PopupSurface {
    /// Create a new popup surface wrapper from raw pointers.
    ///
    /// # Safety
    /// The pointers must be valid wl_surface and wl_display pointers.
    pub fn new(
        surface_ptr: NonNull<std::ffi::c_void>,
        display_ptr: NonNull<std::ffi::c_void>,
    ) -> Self {
        Self {
            surface_ptr,
            display_ptr,
        }
    }
}

// Safety: The pointers are from the Wayland event loop which is Send
#[allow(unsafe_code)]
unsafe impl Send for PopupSurface {}
// Safety: The pointers are from the Wayland event loop which is Sync
#[allow(unsafe_code)]
unsafe impl Sync for PopupSurface {}

#[allow(unsafe_code)]
impl raw_window_handle::HasWindowHandle for PopupSurface {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        let handle = raw_window_handle::WaylandWindowHandle::new(self.surface_ptr);
        // Safety: The surface pointer is valid for the lifetime of self
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(handle.into()) })
    }
}

#[allow(unsafe_code)]
impl raw_window_handle::HasDisplayHandle for PopupSurface {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        let handle = raw_window_handle::WaylandDisplayHandle::new(self.display_ptr);
        // Safety: The display pointer is valid for the lifetime of self
        Ok(unsafe { raw_window_handle::DisplayHandle::borrow_raw(handle.into()) })
    }
}

/// State for a popup being managed by iced.
pub struct Popup<C>
where
    C: Compositor,
{
    /// The popup's iced ID.
    ///
    /// Also the manager's key, and `PopupId(winit_popup_id)` -- so this is the
    /// one field that identifies the underlying xdg_popup from the moment it is
    /// inserted. Destroy against this, not [`Popup::winit_popup_id`].
    pub id: PopupId,
    /// The frames drawn so far, for the transitions of its widgets.
    pub frames: crate::core::animation::transition::Frames,
    /// The popup's iced window ID (used for view lookup).
    pub iced_id: window::Id,
    /// Direct parent's ID: a toplevel window, or the popup in `parent_popup`.
    pub parent_id: window::Id,
    /// The toplevel this popup's tree hangs off; it renders, scales and redraws the popup.
    pub root_window: window::Id,
    /// The popup this one is parented to, if not a toplevel.
    pub parent_popup: Option<PopupId>,
    /// The winit popup ID, once the compositor has configured the popup.
    ///
    /// `None` between `PopupCreated` and `PopupConfigured`, when the xdg_popup
    /// already exists -- so it is NOT a safe "does this have a surface to
    /// destroy?" test. Use [`Popup::id`] for that.
    pub winit_popup_id: Option<u64>,
    /// Size of the popup, in physical pixels.
    pub size: Size<u32>,
    /// Size of the popup, in logical pixels: what winit sized the surface to.
    pub logical_size: Size<u32>,
    /// The bounds a popup fitted to its content is laid out within; `None`
    /// for one with a set size.
    pub fit_within: Option<Size>,
    /// Whether the last frame was skipped to resize the popup to its content.
    pub refitted: bool,
    /// Scale factor (inherited from the root window).
    pub scale_factor: f32,
    /// Viewport for rendering.
    pub viewport: Option<Viewport>,
    /// Compositor surface for rendering.
    pub surface: Option<C::Surface>,
    /// Renderer for this popup.
    pub renderer: Option<C::Renderer>,
    /// Whether the popup has been configured by the compositor.
    pub configured: bool,
    /// Whether a frame has been presented, which maps the popup.
    pub presented: bool,
    /// Tells whether the compositor has shown the last frame, once the popup is configured.
    pub frame_answers: Option<PopupFrames>,
    /// The frames that failed, and when the surface was last configured anew for one.
    surface_errors: SurfaceErrors,
    /// Since when it waits for its last frame to be shown, for the automation door.
    #[cfg(all(feature = "automation", target_os = "linux"))]
    pub left_out_at: Option<Instant>,
    /// Where the compositor put the popup's surface, from its parent's
    /// surface origin, in logical pixels; `None` until configured.
    pub offset: Option<(i32, i32)>,
    /// Modifiers held while the popup has keyboard focus, if it takes keyboard input.
    pub modifiers: ModifiersState,
    /// Whether it has keyboard focus, if it takes keyboard input.
    has_keyboard: bool,
}

impl<C> Popup<C>
where
    C: Compositor,
{
    /// The bounds the popup's view is laid out within: those it is fitted
    /// within, or its surface. `None` before it is configured.
    pub fn layout_bounds(&self) -> Option<Size> {
        self.fit_within
            .or_else(|| self.viewport.as_ref().map(Viewport::logical_size))
    }

    /// The logical size the popup has to take for its view to draw `content`,
    /// when that is not its size already. Only a popup fitted to its content
    /// follows it, and never down to nothing: a view that went empty is one
    /// whose popup is closing.
    pub fn refit(&self, content: Size) -> Option<Size<u32>> {
        refit(self.fit_within.is_some(), self.logical_size, content)
    }

    /// Keeps the popup's keyboard focus and the modifiers held meanwhile.
    pub fn track_keyboard(&mut self, event: &WindowEvent) {
        self.modifiers = track_modifiers(self.modifiers, event);
        if let WindowEvent::Focused(focused) = event {
            self.has_keyboard = *focused;
        }
    }

    /// Whether the popup can't be drawn before the compositor has shown its last frame.
    ///
    /// Presenting waits for that, and nothing shows a popup that is covered or was dismissed. Its
    /// next frame is drawn once `Event::PopupShown` comes, also one of a new size: OpenGL keeps
    /// the surface for it.
    pub fn must_wait(&mut self) -> bool {
        let waits = (self.frame_answers.as_ref()).is_some_and(PopupFrames::must_wait);
        #[cfg(all(feature = "automation", target_os = "linux"))]
        {
            self.left_out_at = waits.then(|| self.left_out_at.unwrap_or_else(Instant::now));
        }
        waits
    }

    /// Follows up on a frame that was `presented`, or on one that failed, and returns when to
    /// draw that again. `is_announced` is whether the compositor was asked to tell once it shows
    /// the frame.
    pub fn follow_up(
        &mut self,
        presented: Result<(), SurfaceError>,
        is_announced: bool,
        compositor: &mut C,
    ) -> window::RedrawRequest {
        let Err(error) = presented else {
            // Mapped now, so it can parent a popup.
            self.presented = true;
            self.surface_errors.reset_outdated();
            return window::RedrawRequest::Wait;
        };

        // Where memory ran out after that, the frame is on its way all the same.
        if is_announced
            && error != SurfaceError::OutOfMemory
            && let Some(frames) = &self.frame_answers
        {
            frames.present_failed();
        }

        let again = retry(&mut self.surface_errors, &error, Instant::now());
        if again == window::RedrawRequest::NextFrame
            && let Some(surface) = self.surface.as_mut()
        {
            log::warn!("Error {error:?} when presenting a popup. Configuring it again.");
            compositor.configure_surface(surface, self.size.width, self.size.height);
        }
        again
    }

    /// Resize the surface the popup renders to, to `logical` pixels.
    pub fn resize(&mut self, logical: Size<u32>, compositor: &mut C) {
        let scale = self.scale_factor;
        let physical_w = (logical.width as f32 * scale).ceil() as u32;
        let physical_h = (logical.height as f32 * scale).ceil() as u32;

        self.logical_size = logical;
        self.size = Size::new(physical_w, physical_h);
        self.viewport = Some(Viewport::with_physical_size(
            Size::new(physical_w, physical_h),
            scale,
        ));

        if let Some(ref mut surface) = self.surface {
            compositor.configure_surface(surface, physical_w, physical_h);
        }
    }
}

/// When to draw a popup again whose frame failed with `error`: the next one is worth a surface
/// configured anew, a later one is not.
fn retry(errors: &mut SurfaceErrors, error: &SurfaceError, now: Instant) -> window::RedrawRequest {
    window::RedrawRequest::At(match error {
        SurfaceError::OutOfMemory => now + Duration::from_millis(100),
        // It held up everything for a second.
        SurfaceError::Timeout => now + SurfaceErrors::PAUSE,
        _ if errors.recover(error, now) => return window::RedrawRequest::NextFrame,
        _ => now + SurfaceErrors::PAUSE,
    })
}

/// The size a popup at `current` logical pixels takes for its view to draw
/// `content`, when it is `fitted` to its content and that differs.
fn refit(fitted: bool, current: Size<u32>, content: Size) -> Option<Size<u32>> {
    if !fitted {
        return None;
    }
    let (width, height) = runtime_popup::fitted_size(content);
    let size = Size::new(width, height);
    (width > 0 && height > 0 && size != current).then_some(size)
}

/// The modifiers a keyboard popup holds after `event`: losing focus drops them, as for a window.
fn track_modifiers(held: ModifiersState, event: &WindowEvent) -> ModifiersState {
    match event {
        WindowEvent::ModifiersChanged(modifiers) => modifiers.state(),
        WindowEvent::Focused(false) => ModifiersState::empty(),
        _ => held,
    }
}

/// Popups opted into keyboard input, by iced ID, from their request until they go.
#[derive(Debug, Default)]
struct KeyboardOptIns(BTreeSet<window::Id>);

impl KeyboardOptIns {
    /// Opts popup `iced_id` in or out when it is `known`, as requested or live; returns `known`.
    fn set(&mut self, iced_id: window::Id, enabled: bool, known: bool) -> bool {
        if known && enabled {
            let _ = self.0.insert(iced_id);
        } else if known {
            let _ = self.0.remove(&iced_id);
        }
        known
    }

    fn enabled(&self, iced_id: window::Id) -> bool {
        self.0.contains(&iced_id)
    }

    fn forget(&mut self, iced_id: window::Id) {
        let _ = self.0.remove(&iced_id);
    }
}

/// A popup that went while it had the keyboard.
///
/// What is typed before the compositor gives the keyboard to another surface still comes for the
/// popup, which hears nothing anymore, and is meant for the window under it.
#[derive(Debug, Clone, Copy)]
struct Gone {
    id: PopupId,
    root_window: window::Id,
    parent_popup: Option<PopupId>,
    modifiers: ModifiersState,
}

impl Gone {
    /// The popup `id` that went, if it is `last`, with the modifiers held after `event`. Its leave
    /// ends it.
    fn hear(last: &mut Option<Self>, id: PopupId, event: &WindowEvent) -> Option<Self> {
        let gone = last.as_mut().filter(|gone| gone.id == id)?;
        gone.modifiers = track_modifiers(gone.modifiers, event);
        if matches!(event, WindowEvent::Focused(false)) {
            return last.take();
        }
        Some(*gone)
    }
}

/// Where a popup hangs in its tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopupParent {
    /// The direct parent's ID: a toplevel window, or the popup in `popup`.
    pub id: window::Id,
    /// The toplevel at the root of the tree.
    pub root_window: window::Id,
    /// The parent popup, if `id` isn't a toplevel.
    pub popup: Option<PopupId>,
}

impl PopupParent {
    /// A toplevel parent, which is its own root.
    pub fn window(id: window::Id) -> Self {
        Self {
            id,
            root_window: id,
            popup: None,
        }
    }
}

/// Why a popup can't be parented to another popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParentError {
    /// No popup has that ID, nor is one being created with it.
    NotFound,
    /// Not drawn yet, so not mapped; xdg-shell needs a mapped parent.
    NotMapped,
}

/// Resolves popup `iced_id` as a parent: `found` is its `(key, root window, presented)` when the
/// manager has it, `requested` whether its creation is still in flight.
fn resolve_parent(
    iced_id: window::Id,
    found: Option<(PopupId, window::Id, bool)>,
    requested: bool,
) -> Result<PopupParent, ParentError> {
    match found {
        Some((popup, root_window, true)) => Ok(PopupParent {
            id: iced_id,
            root_window,
            popup: Some(popup),
        }),
        Some(_) => Err(ParentError::NotMapped),
        None if requested => Err(ParentError::NotMapped),
        None => Err(ParentError::NotFound),
    }
}

/// `id` and every popup below it, each child ahead of its parent: the order xdg-shell requires
/// popups be destroyed in. Siblings are sorted by id only to keep the order deterministic.
///
/// `links` pairs each popup with the popup it is parented to.
fn subtree_leaf_first(links: &[(PopupId, Option<PopupId>)], id: PopupId) -> Vec<PopupId> {
    // Breadth-first from `id`, so the reversal puts every child ahead of its parent.
    let mut order = vec![id];
    let mut next = 0;
    while let Some(&parent) = order.get(next) {
        // `order.contains` also stops a malformed cycle.
        let mut children: Vec<_> = links
            .iter()
            .filter(|(child, link)| *link == Some(parent) && !order.contains(child))
            .map(|(child, _)| *child)
            .collect();
        children.sort_unstable();
        order.extend(children);
        next += 1;
    }
    order.reverse();
    order
}

/// Manages popup surfaces and their rendering state.
pub struct PopupManager<P, C>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    entries: BTreeMap<PopupId, Popup<C>>,
    /// Popups asked of winit and not reported back yet.
    requested: BTreeSet<window::Id>,
    /// What each requested popup fitted to its content is laid out within.
    fits: BTreeMap<window::Id, Size>,
    keyboard: KeyboardOptIns,
    gone: Option<Gone>,
    _marker: std::marker::PhantomData<P>,
}

impl<P, C> PopupManager<P, C>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    /// Create a new popup manager.
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            requested: BTreeSet::new(),
            fits: BTreeMap::new(),
            keyboard: KeyboardOptIns::default(),
            gone: None,
            _marker: std::marker::PhantomData,
        }
    }

    /// Note that popup `iced_id` was asked of winit, until it is inserted or its creation fails.
    /// `fit_within` is set for a popup fitted to its content.
    pub fn request(&mut self, iced_id: window::Id, fit_within: Option<Size>) {
        let _ = self.requested.insert(iced_id);
        match fit_within {
            Some(bounds) => {
                let _ = self.fits.insert(iced_id, bounds);
            }
            None => {
                let _ = self.fits.remove(&iced_id);
            }
        }
    }

    /// Forget a requested popup winit couldn't create.
    pub fn creation_failed(&mut self, iced_id: window::Id) {
        let _ = self.requested.remove(&iced_id);
        let _ = self.fits.remove(&iced_id);
        self.keyboard.forget(iced_id);
        runtime_popup::forget_keyboard_input(iced_id);
        runtime_popup::forget_blur_style(iced_id);
    }

    /// Opt popup `iced_id` in or out of keyboard input; `false` if it is neither requested nor
    /// live.
    pub fn set_keyboard_input(&mut self, iced_id: window::Id, enabled: bool) -> bool {
        let known = self.requested.contains(&iced_id) || self.find_by_iced_id(iced_id).is_some();
        self.keyboard.set(iced_id, enabled, known)
    }

    /// The popup keyed `id`, if it takes keyboard input. By key, not winit ID: keyboard focus can
    /// reach a popup before its configure.
    pub fn keyboard_popup_mut(&mut self, id: PopupId) -> Option<&mut Popup<C>> {
        let keyboard = &self.keyboard;
        self.entries
            .get_mut(&id)
            .filter(|popup| keyboard.enabled(popup.iced_id))
    }

    /// The window a key is typed into that comes for the popup `id` after it went, and the
    /// modifiers held. None while the popup it hung from is open, which has the keyboard next, and
    /// for the repeats of the key that closed it.
    pub fn window_after(
        &mut self,
        id: PopupId,
        event: &WindowEvent,
    ) -> Option<(window::Id, ModifiersState)> {
        let gone = Gone::hear(&mut self.gone, id, event)?;
        let is_key = matches!(event, WindowEvent::KeyboardInput { event, .. } if !event.repeat);
        let parent = gone.parent_popup.and_then(|id| self.entries.get(&id));
        (is_key && parent.is_none()).then_some((gone.root_window, gone.modifiers))
    }

    /// Insert a new popup (before it's configured).
    pub fn insert(
        &mut self,
        id: PopupId,
        iced_id: window::Id,
        parent: PopupParent,
        size: Size<u32>,
        scale_factor: f32,
    ) {
        let _ = self.requested.remove(&iced_id);
        let fit_within = self.fits.remove(&iced_id);
        let _ = self.entries.insert(
            id,
            Popup {
                frames: crate::core::animation::transition::Frames::default(),
                id,
                iced_id,
                parent_id: parent.id,
                root_window: parent.root_window,
                parent_popup: parent.popup,
                winit_popup_id: None,
                size,
                logical_size: size,
                fit_within,
                refitted: false,
                scale_factor,
                viewport: None,
                surface: None,
                renderer: None,
                configured: false,
                presented: false,
                frame_answers: None,
                surface_errors: SurfaceErrors::default(),
                #[cfg(all(feature = "automation", target_os = "linux"))]
                left_out_at: None,
                offset: None,
                modifiers: ModifiersState::empty(),
                has_keyboard: false,
            },
        );
    }

    /// Mark a popup as configured and set up rendering surfaces.
    ///
    /// Only the first configure does: a later one (the popup placed again
    /// after a resize, or as its parent moved) is acked already and lands with
    /// the next frame, so it returns `false` and keeps the surfaces. Every
    /// configure keeps where the popup was put, `offset`.
    #[allow(clippy::too_many_arguments)]
    pub fn configure(
        &mut self,
        id: PopupId,
        winit_popup_id: u64,
        width: u32,
        height: u32,
        offset: (i32, i32),
        popup_surface: PopupSurface,
        frame_answers: PopupFrames,
        compositor: &mut C,
    ) -> bool {
        if let Some(popup) = self.entries.get_mut(&id) {
            popup.offset = Some(offset);

            if popup.configured {
                return false;
            }
            popup.winit_popup_id = Some(winit_popup_id);
            popup.configured = true;
            popup.frame_answers = Some(frame_answers);
            popup.logical_size = Size::new(width, height);

            // width/height from Wayland are in logical coordinates
            // Convert to physical size for rendering
            let physical_width = (width as f32 * popup.scale_factor).ceil() as u32;
            let physical_height = (height as f32 * popup.scale_factor).ceil() as u32;

            popup.size = Size::new(physical_width, physical_height);

            // Create viewport for rendering using physical size
            popup.viewport = Some(Viewport::with_physical_size(
                Size::new(physical_width, physical_height),
                popup.scale_factor,
            ));

            // Create compositor surface for rendering at physical size
            let surface = compositor.create_surface(popup_surface, physical_width, physical_height);
            let renderer = compositor.create_renderer();

            popup.surface = Some(surface);
            popup.renderer = Some(renderer);

            true
        } else {
            false
        }
    }

    /// Get a popup by ID.
    #[allow(dead_code)]
    pub fn get(&self, id: PopupId) -> Option<&Popup<C>> {
        self.entries.get(&id)
    }

    /// Get a mutable reference to a popup.
    #[allow(dead_code)]
    pub fn get_mut(&mut self, id: PopupId) -> Option<&mut Popup<C>> {
        self.entries.get_mut(&id)
    }

    /// Remove a popup.
    pub fn remove(&mut self, id: PopupId) -> Option<Popup<C>> {
        let removed = self.entries.remove(&id)?;
        if removed.has_keyboard {
            self.gone = Some(Gone {
                id,
                root_window: removed.root_window,
                parent_popup: removed.parent_popup,
                modifiers: removed.modifiers,
            });
        }
        self.keyboard.forget(removed.iced_id);
        runtime_popup::forget_keyboard_input(removed.iced_id);
        runtime_popup::forget_blur_style(removed.iced_id);
        Some(removed)
    }

    /// Find a popup by its iced window ID.
    pub fn find_by_iced_id(&self, iced_id: window::Id) -> Option<&Popup<C>> {
        self.entries.values().find(|p| p.iced_id == iced_id)
    }

    /// The popup `iced_id` as a parent for a new popup.
    pub fn parent_popup(&self, iced_id: window::Id) -> Result<PopupParent, ParentError> {
        resolve_parent(
            iced_id,
            self.find_by_iced_id(iced_id)
                .map(|p| (p.id, p.root_window, p.presented)),
            self.requested.contains(&iced_id),
        )
    }

    /// Each of `tops` with its subtree, children ahead of parents, as `(key, iced ID)`.
    /// Unknown IDs are skipped.
    pub fn subtrees_leaf_first(
        &self,
        tops: impl IntoIterator<Item = PopupId>,
    ) -> Vec<(PopupId, window::Id)> {
        let links: Vec<_> = self
            .entries
            .values()
            .map(|p| (p.id, p.parent_popup))
            .collect();
        tops.into_iter()
            .filter(|id| self.entries.contains_key(id))
            .flat_map(|id| subtree_leaf_first(&links, id))
            .filter_map(|id| self.entries.get(&id).map(|p| (id, p.iced_id)))
            .collect()
    }

    /// Find a popup by its winit popup ID.
    pub fn find_by_winit_id(&self, winit_popup_id: u64) -> Option<&Popup<C>> {
        self.entries
            .values()
            .find(|p| p.winit_popup_id == Some(winit_popup_id))
    }

    /// Resize a popup by its iced window ID.
    ///
    /// Updates the popup's size, viewport, and reconfigures the compositor
    /// surface. Returns the winit popup ID and root window ID if successful.
    pub fn resize(
        &mut self,
        iced_id: window::Id,
        width: u32,
        height: u32,
        compositor: &mut C,
    ) -> Option<(u64, window::Id)> {
        let popup = self.entries.values_mut().find(|p| p.iced_id == iced_id)?;

        // The app sizes it from now on.
        popup.fit_within = None;
        popup.resize(Size::new(width, height), compositor);

        let winit_id = popup.winit_popup_id?;
        Some((winit_id, popup.root_window))
    }

    /// Check if manager is empty.
    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterate over all popups.
    pub fn iter(&self) -> impl Iterator<Item = (&PopupId, &Popup<C>)> {
        self.entries.iter()
    }

    /// Iterate mutably over all popups.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&PopupId, &mut Popup<C>)> {
        self.entries.iter_mut()
    }

    /// Get all configured popups that are ready for rendering.
    #[allow(dead_code)]
    pub fn configured_popups(&mut self) -> impl Iterator<Item = &mut Popup<C>> {
        self.entries.values_mut().filter(|p| p.configured)
    }
}

impl<P, C> Default for PopupManager<P, C>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Gone, KeyboardOptIns, ParentError, Pointer, PopupId, PopupParent, SurfaceErrors, refit,
        resolve_parent, retry, subtree_leaf_first, track_modifiers, wanted_frame,
    };
    use crate::core::time::{Duration, Instant};
    use crate::core::{Event, Point, Size, mouse, touch, window};
    use crate::runtime::UserInterface;
    use crate::runtime::user_interface::Cache;
    use iced_widget::{Space, mouse_area};
    use winit::event::WindowEvent;
    use winit::keyboard::ModifiersState;

    // A file's context menu as it opened, with Open and Open With rows, and
    // once the app lookup found nothing to open it: Open With… alone, a row
    // (36px) shorter.
    const OPENED: Size<u32> = Size::new(280, 356);
    const SHRUNK: Size = Size::new(280.0, 320.0);

    #[test]
    fn a_finger_held_on_a_popup_is_due_a_frame_at_the_long_press() {
        let row = mouse_area(Space::new().width(100).height(40)).on_right_press(());
        let mut ui: UserInterface<'_, (), crate::core::Theme, ()> =
            UserInterface::build(row, Size::new(100.0, 40.0), Cache::default(), &mut ());
        let press = Event::Touch(touch::Event::FingerPressed {
            id: touch::Finger(0),
            position: Point::new(10.0, 10.0),
        });
        let mut pointer = Pointer::default();
        pointer.update(&press);
        let mut messages = Vec::new();
        let mut frame_after = |event| {
            let (updated, _) = ui.update(&[event], pointer.cursor(), &mut (), &mut messages);
            wanted_frame(&updated)
        };

        let pressed = Instant::now();
        let redrawn = || Event::Window(window::Event::RedrawRequested(Instant::now()));
        for event in [press, redrawn()] {
            let window::RedrawRequest::At(at) = frame_after(event) else {
                panic!("a finger that stays sends nothing more")
            };
            let long_press = at.saturating_duration_since(pressed);
            assert!(long_press >= Duration::from_millis(500), "{long_press:?}");
            std::thread::sleep(at.saturating_duration_since(Instant::now()) / 2);
        }
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(frame_after(redrawn()), window::RedrawRequest::Wait);
        assert_eq!(messages, [()]);
    }

    #[test]
    fn the_mouse_hovers_on_a_popup_and_a_finger_does_not() {
        let (at_mouse, at_finger) = (Point::new(10.0, 20.0), Point::new(30.0, 40.0));
        let moved = Event::Mouse(mouse::Event::CursorMoved { position: at_mouse });
        let left = Event::Mouse(mouse::Event::CursorLeft);
        let clicked = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let delta = mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 };
        let turned = Event::Mouse(mouse::Event::WheelScrolled { delta });
        let id = touch::Finger(0);
        let tapped =
            |event: fn(touch::Finger, Point) -> touch::Event| Event::Touch(event(id, at_finger));
        let down = tapped(|id, position| touch::Event::FingerPressed { id, position });
        let up = tapped(|id, position| touch::Event::FingerLifted { id, position });

        let mut pointer = Pointer::default();
        let mut after = |event| {
            pointer.update(event);
            pointer.cursor()
        };
        assert_eq!(after(&down), mouse::Cursor::Levitating(at_finger));
        assert_eq!(after(&up), mouse::Cursor::Levitating(at_finger));
        assert_eq!(after(&moved), mouse::Cursor::Available(at_mouse));
        for used in [&clicked, &turned] {
            assert_eq!(after(&up), mouse::Cursor::Levitating(at_finger));
            let at_rest = mouse::Cursor::Available(at_mouse);
            assert_eq!(after(used), at_rest, "{used:?}");
        }
        assert_eq!(after(&left), mouse::Cursor::Unavailable);
    }

    #[test]
    fn when_a_popup_whose_frame_failed_is_tried_again() {
        use crate::graphics::compositor::SurfaceError::{Lost, OutOfMemory, Outdated, Timeout};
        use window::RedrawRequest::{At, NextFrame};

        let now = Instant::now();
        let soon = now + Duration::from_millis(100);
        let mut errors = SurfaceErrors::default();
        let later = now + SurfaceErrors::PAUSE;
        assert_eq!(retry(&mut errors, &OutOfMemory, now), At(soon));
        assert_eq!(retry(&mut errors, &Timeout, now), At(later));
        assert_eq!(retry(&mut errors, &Outdated, now), NextFrame);
        assert_eq!(retry(&mut errors, &Lost, now), NextFrame);
        assert_eq!(
            retry(&mut errors, &Lost, soon),
            At(soon + SurfaceErrors::PAUSE)
        );
    }

    #[test]
    fn a_fitted_popup_shrinks_to_a_view_that_lost_a_row() {
        assert_eq!(refit(true, OPENED, SHRUNK), Some(Size::new(280, 320)));
    }

    #[test]
    fn a_fitted_popup_grows_to_a_view_that_gained_a_row() {
        assert_eq!(
            refit(true, Size::new(280, 320), Size::new(280.0, 356.0)),
            Some(OPENED)
        );
    }

    #[test]
    fn a_fitted_popup_its_view_still_fills_keeps_its_size() {
        assert_eq!(refit(true, OPENED, Size::new(280.0, 356.0)), None);
        assert_eq!(
            refit(true, OPENED, Size::new(279.6, 355.2)),
            None,
            "a fraction of a pixel rounds up to the size it has"
        );
    }

    #[test]
    fn a_popup_with_a_set_size_never_follows_its_view() {
        assert_eq!(refit(false, OPENED, SHRUNK), None);
    }

    #[test]
    fn a_closing_popup_keeps_its_size() {
        // Its view is gone a frame before the popup is.
        assert_eq!(refit(true, OPENED, Size::ZERO), None);
        assert_eq!(refit(true, OPENED, Size::new(280.0, 0.0)), None);
    }

    #[test]
    fn keyboard_input_needs_a_requested_or_live_popup() {
        let mut opt_ins = KeyboardOptIns::default();
        let id = window::Id::unique();
        assert!(!opt_ins.set(id, true, false));
        assert!(!opt_ins.enabled(id));
    }

    #[test]
    fn keyboard_opt_in_lasts_until_the_popup_goes() {
        let mut opt_ins = KeyboardOptIns::default();
        let (id, other) = (window::Id::unique(), window::Id::unique());
        assert!(opt_ins.set(id, true, true));
        assert!(opt_ins.enabled(id));
        assert!(
            !opt_ins.enabled(other),
            "other popups still drop their keys"
        );
        assert!(opt_ins.set(id, false, true));
        assert!(!opt_ins.enabled(id));
        assert!(opt_ins.set(id, true, true));
        opt_ins.forget(id);
        assert!(!opt_ins.enabled(id), "a closed or failed popup forgets it");
    }

    #[test]
    fn a_popup_that_went_with_the_keyboard_is_known_until_its_leave() {
        let (id, root_window) = (PopupId(7), window::Id::unique());
        let mut last = Some(Gone {
            id,
            root_window,
            parent_popup: None,
            modifiers: ModifiersState::empty(),
        });
        let shift = WindowEvent::ModifiersChanged(ModifiersState::SHIFT.into());
        assert!(Gone::hear(&mut last, PopupId(8), &shift).is_none());
        for event in [shift, WindowEvent::CloseRequested] {
            let gone = Gone::hear(&mut last, id, &event).expect("it has the keyboard");
            assert_eq!(gone.root_window, root_window);
            assert_eq!(gone.modifiers, ModifiersState::SHIFT);
        }
        let _ = Gone::hear(&mut last, id, &WindowEvent::Focused(false));
        assert!(Gone::hear(&mut last, id, &WindowEvent::CloseRequested).is_none());
    }

    #[test]
    fn popup_modifiers_follow_changes_and_drop_with_focus() {
        let shift = WindowEvent::ModifiersChanged(ModifiersState::SHIFT.into());
        let held = track_modifiers(ModifiersState::empty(), &shift);
        assert_eq!(held, ModifiersState::SHIFT);
        assert_eq!(
            track_modifiers(held, &WindowEvent::Focused(true)),
            ModifiersState::SHIFT
        );
        assert_eq!(
            track_modifiers(held, &WindowEvent::Focused(false)),
            ModifiersState::empty()
        );
    }

    #[test]
    fn unknown_parent_is_not_found() {
        let id = window::Id::unique();
        assert_eq!(resolve_parent(id, None, false), Err(ParentError::NotFound));
    }

    #[test]
    fn parent_in_flight_or_undrawn_is_not_mapped() {
        let (id, root) = (window::Id::unique(), window::Id::unique());
        assert_eq!(resolve_parent(id, None, true), Err(ParentError::NotMapped));
        assert_eq!(
            resolve_parent(id, Some((PopupId(7), root, false)), false),
            Err(ParentError::NotMapped)
        );
    }

    #[test]
    fn drawn_parent_nests_under_its_root() {
        let (id, root) = (window::Id::unique(), window::Id::unique());
        assert_eq!(
            resolve_parent(id, Some((PopupId(7), root, true)), false),
            Ok(PopupParent {
                id,
                root_window: root,
                popup: Some(PopupId(7)),
            })
        );
    }

    fn ids(raw: &[u64]) -> Vec<PopupId> {
        raw.iter().copied().map(PopupId).collect()
    }

    fn links(raw: &[(u64, Option<u64>)]) -> Vec<(PopupId, Option<PopupId>)> {
        raw.iter()
            .map(|&(id, parent)| (PopupId(id), parent.map(PopupId)))
            .collect()
    }

    #[test]
    fn toplevel_popups_are_only_themselves() {
        let links = links(&[(1, None), (2, None), (3, None)]);
        for id in 1..=3 {
            assert_eq!(subtree_leaf_first(&links, PopupId(id)), ids(&[id]));
        }
    }

    #[test]
    fn window_parent_is_its_own_root() {
        let id = window::Id::unique();
        let parent = PopupParent::window(id);
        assert_eq!(parent.root_window, id);
        assert_eq!(parent.popup, None);
    }

    #[test]
    fn chain_destroys_deepest_first() {
        let links = links(&[(1, None), (2, Some(1)), (3, Some(2))]);
        assert_eq!(subtree_leaf_first(&links, PopupId(1)), ids(&[3, 2, 1]));
    }

    #[test]
    fn branches_put_children_before_parents() {
        // 1 -> {2 -> 3, 4}; input order must not matter.
        let links = links(&[(4, Some(1)), (3, Some(2)), (1, None), (2, Some(1))]);
        assert_eq!(subtree_leaf_first(&links, PopupId(1)), ids(&[3, 4, 2, 1]));
    }

    #[test]
    fn subtree_excludes_parent_and_siblings() {
        let links = links(&[
            (1, None),
            (2, Some(1)),
            (3, Some(2)),
            (4, Some(1)),
            (5, None),
        ]);
        assert_eq!(subtree_leaf_first(&links, PopupId(2)), ids(&[3, 2]));
    }

    #[test]
    fn orphan_is_only_itself() {
        // A child whose parent iced already dropped, awaiting winit's `Done`.
        let links = links(&[(2, Some(1)), (3, None)]);
        assert_eq!(subtree_leaf_first(&links, PopupId(2)), ids(&[2]));
    }

    #[test]
    fn cycle_terminates() {
        let links = links(&[(1, Some(2)), (2, Some(1))]);
        assert_eq!(subtree_leaf_first(&links, PopupId(1)), ids(&[2, 1]));
    }
}
