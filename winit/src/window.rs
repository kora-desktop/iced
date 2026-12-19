#[cfg(target_os = "ios")]
mod layer;
mod state;
#[cfg(target_os = "ios")]
mod still;

use state::State;

pub use crate::core::window::{Event, Id, RedrawRequest, Settings};

use crate::conversion;
use crate::core::alignment;
use crate::core::animation::transition;
use crate::core::input_method;
use crate::core::mouse;
use crate::core::renderer;
use crate::core::text;
use crate::core::theme;
use crate::core::time::{Duration, Instant};
use crate::core::{Color, InputMethod, Padding, Point, Rectangle, Size, Text, Vector};
use crate::futures::futures::channel::oneshot;
use crate::graphics::Compositor;
use crate::graphics::compositor::SurfaceError;
use crate::program::{self, Program};
use crate::runtime::window::raw_window_handle;

use winit::dpi::{LogicalPosition, LogicalSize};
use winit::monitor::MonitorHandle;

use std::collections::BTreeMap;

/// Creates the surface of `window`. On Android it tells winit when each frame is queued, which
/// paces redraws before API 33: the raster thread queues frames after their redraw ends.
pub(crate) fn create_surface<C: Compositor>(
    compositor: &mut C,
    window: &Arc<winit::window::Window>,
    width: u32,
    height: u32,
) -> C::Surface {
    #[allow(unused_mut)]
    let mut surface = compositor.create_surface(window.clone(), width, height);

    #[cfg(target_os = "android")]
    {
        use winit::platform::android::WindowExtAndroid;

        let queued = Arc::downgrade(window);
        compositor.on_frame_queued(
            &mut surface,
            Arc::new(move || {
                if let Some(window) = queued.upgrade() {
                    window.frame_queued();
                }
            }),
        );

        // The refreshes each frame can be shown at, so that it names its own.
        let offered = Arc::downgrade(window);
        let skipped = Arc::downgrade(window);
        compositor.on_frame_timelines(
            &mut surface,
            Arc::new(move || {
                let offered = offered.upgrade()?.frame_timelines()?;

                Some(crate::graphics::compositor::FrameTimelines {
                    vsync: offered.frame_time(),
                    timelines: offered
                        .timelines()
                        .iter()
                        .map(|timeline| crate::graphics::compositor::FrameTimeline {
                            vsync_id: timeline.vsync_id,
                            presentation: timeline.expected_presentation_time,
                            deadline: timeline.deadline,
                        })
                        .collect(),
                })
            }),
            Arc::new(move || {
                if let Some(window) = skipped.upgrade() {
                    window.skip_next_vsync();
                }
            }),
        );
    }

    surface
}
use std::sync::Arc;

pub struct WindowManager<P, C>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    aliases: BTreeMap<winit::window::WindowId, Id>,
    entries: BTreeMap<Id, Window<P, C>>,
}

impl<P, C> WindowManager<P, C>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    pub fn new() -> Self {
        Self {
            aliases: BTreeMap::new(),
            entries: BTreeMap::new(),
        }
    }

    pub fn insert(
        &mut self,
        id: Id,
        window: Arc<winit::window::Window>,
        program: &program::Instance<P>,
        compositor: &mut C,
        exit_on_close_request: bool,
        system_theme: theme::Mode,
    ) -> &mut Window<P, C> {
        let state = State::new(program, id, &window, system_theme);
        let surface_size = state.physical_size();
        let surface_version = state.surface_version();
        #[cfg(target_os = "ios")]
        let before = layer::all(&window);
        let surface = create_surface(compositor, &window, surface_size.width, surface_size.height);
        #[cfg(target_os = "ios")]
        let surface_layer = layer::added(&window, &before);
        #[cfg(target_os = "ios")]
        still::never_stretch(&window);
        let renderer = compositor.create_renderer();

        let _ = self.aliases.insert(window.id(), id);

        let _ = self.entries.insert(
            id,
            Window {
                raw: window,
                state,
                exit_on_close_request,
                frames: transition::Frames::default(),
                surface: Some(surface),
                #[cfg(target_os = "ios")]
                surface_layer,
                #[cfg(target_os = "ios")]
                still: None,
                #[cfg(target_os = "ios")]
                drawn: None,
                surface_version,
                surface_errors: SurfaceErrors::default(),
                safe_area: crate::core::Padding::ZERO,
                occluded: false,
                renderer,
                mouse_interaction: mouse::Interaction::None,
                redraw_at: None,
                #[cfg(any(target_os = "android", target_os = "ios"))]
                last_frame: None,
                #[cfg(all(feature = "automation", target_os = "linux"))]
                redraw_requested_at: None,
                preedit: None,
                ime_state: None,
                ime_surrounding: None,
                pointer_locked: false,
                activation_tokens: Vec::new(),
                #[cfg(feature = "a11y")]
                adapter: None,
                #[cfg(feature = "a11y")]
                a11y_node_map: std::collections::HashMap::new(),
            },
        );

        self.entries
            .get_mut(&id)
            .expect("Get window that was just inserted")
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn is_idle(&self) -> bool {
        self.entries
            .values()
            .all(|window| window.redraw_at.is_none())
    }

    pub fn redraw_at(&self) -> Option<Instant> {
        self.entries
            .values()
            .filter_map(|window| window.redraw_at)
            .min()
    }

    pub fn first(&self) -> Option<&Window<P, C>> {
        self.entries.first_key_value().map(|(_id, window)| window)
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (Id, &mut Window<P, C>)> {
        self.entries.iter_mut().map(|(k, v)| (*k, v))
    }

    pub fn get(&self, id: Id) -> Option<&Window<P, C>> {
        self.entries.get(&id)
    }

    pub fn get_mut(&mut self, id: Id) -> Option<&mut Window<P, C>> {
        self.entries.get_mut(&id)
    }

    pub fn get_mut_alias(
        &mut self,
        id: winit::window::WindowId,
    ) -> Option<(Id, &mut Window<P, C>)> {
        let id = self.aliases.get(&id).copied()?;

        Some((id, self.get_mut(id)?))
    }

    pub fn last_monitor(&self) -> Option<MonitorHandle> {
        self.entries.values().last()?.raw.current_monitor()
    }

    pub fn remove(&mut self, id: Id) -> Option<Window<P, C>> {
        let window = self.entries.remove(&id)?;
        let _ = self.aliases.remove(&window.raw.id());

        Some(window)
    }
}

impl<P, C> Default for WindowManager<P, C>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    fn default() -> Self {
        Self::new()
    }
}

pub struct Window<P, C>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    pub raw: Arc<winit::window::Window>,
    pub state: State<P>,
    pub exit_on_close_request: bool,
    /// The frames drawn so far, for the transitions of its widgets.
    pub frames: transition::Frames,
    pub mouse_interaction: mouse::Interaction,
    /// `None` while the app is suspended: Android destroys the native window then.
    pub surface: Option<C::Surface>,
    /// The Metal layer wgpu added to the view for `surface`.
    #[cfg(target_os = "ios")]
    surface_layer: Option<layer::Layer>,
    /// What lies over that layer while its frame has another shape than the window.
    #[cfg(target_os = "ios")]
    still: Option<still::Still>,
    /// The size and ground of the last frame on that layer.
    #[cfg(target_os = "ios")]
    drawn: Option<(Size<u32>, Color)>,
    pub surface_version: u64,
    pub surface_errors: SurfaceErrors,
    /// The last safe area the program was told about, in logical pixels.
    pub safe_area: crate::core::Padding,
    /// Whether the window is hidden; iOS stops an app that draws then.
    pub occluded: bool,
    pub renderer: P::Renderer,
    pub redraw_at: Option<Instant>,
    /// The time the last frame was drawn for.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    last_frame: Option<Instant>,
    /// When a frame was last asked for and not yet drawn, for the automation door.
    #[cfg(all(feature = "automation", target_os = "linux"))]
    pub redraw_requested_at: Option<Instant>,
    preedit: Option<Preedit<P::Renderer>>,
    ime_state: Option<(Rectangle, input_method::Purpose)>,
    ime_surrounding: Option<input_method::Surrounding>,
    /// Whether the window holds the pointer lock, so hears the mouse's raw motion.
    pub pointer_locked: bool,
    /// Activation tokens asked of the windowing system and not yet delivered.
    pub activation_tokens: Vec<(
        winit::event_loop::AsyncRequestSerial,
        oneshot::Sender<Option<String>>,
    )>,
    #[cfg(feature = "a11y")]
    pub adapter: Option<crate::a11y::Adapter>,
    #[cfg(feature = "a11y")]
    pub a11y_node_map: std::collections::HashMap<
        crate::a11y::accesskit::NodeId,
        (Option<crate::core::widget::Id>, crate::core::Rectangle),
    >,
}

impl<P, C> Window<P, C>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    pub fn position(&self) -> Option<Point> {
        self.raw
            .outer_position()
            .ok()
            .map(|position| position.to_logical(self.raw.scale_factor()))
            .map(|position| Point {
                x: position.x,
                y: position.y,
            })
    }

    pub fn logical_size(&self) -> Size {
        self.state.logical_size()
    }

    /// The time to draw the frame that begins now for. A phone's frames begin up to a few
    /// milliseconds after their vsync, and what moves by the time they begin at moves unevenly, so
    /// there it is the vsync's own time: the one the frame follows on Android, the one that shows
    /// it on iOS. The clock when no vsync is behind the frame, and never earlier than the last.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    pub fn frame_time(&mut self) -> Instant {
        #[cfg(target_os = "android")]
        use winit::platform::android::WindowExtAndroid;
        #[cfg(target_os = "ios")]
        use winit::platform::ios::WindowExtIOS;

        let time = self.raw.frame_time().unwrap_or_else(Instant::now);
        let time = self.last_frame.map_or(time, |last| last.max(time));
        self.last_frame = Some(time);

        time
    }

    /// The time to draw the frame that begins now for: the clock, since no vsync's time is known.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn frame_time(&mut self) -> Instant {
        Instant::now()
    }

    /// Reads the platform's safe area and returns it when it changed.
    pub fn update_safe_area(&mut self) -> Option<crate::core::Padding> {
        let safe_area = safe_area(&self.raw, self.state.scale_factor());

        (safe_area != self.safe_area).then(|| {
            self.safe_area = safe_area;
            safe_area
        })
    }

    /// Asks winit for a frame; profiling builds name `reason` in the system trace.
    pub fn request_frame(&mut self, reason: &'static str) {
        crate::debug::trace::frame::mark_with(|| format!("ask {reason}"));
        self.ask_frame();
    }

    /// With the automation door compiled in, also notes when, so the door's `idle` knows a
    /// frame is still coming.
    fn ask_frame(&mut self) {
        self.raw.request_redraw();

        #[cfg(all(feature = "automation", target_os = "linux"))]
        {
            // The oldest frame still undrawn: asking again doesn't restart it
            // (see `iced_automation::frame_due`).
            let _ = self.redraw_requested_at.get_or_insert_with(Instant::now);
        }
    }

    /// Draws into a new surface from now on.
    ///
    /// On iOS the old one's layer leaves the view with it: wgpu leaves it there, over what the
    /// app put under its own layer, with the last picture it showed.
    pub fn replace_surface(&mut self, compositor: &mut C, width: u32, height: u32) {
        #[cfg(target_os = "ios")]
        let before = layer::all(&self.raw);

        self.surface = Some(create_surface(compositor, &self.raw, width, height));

        #[cfg(target_os = "ios")]
        if let Some(added) = layer::added(&self.raw, &before)
            && let Some(old) = self.surface_layer.replace(added)
        {
            layer::remove(&old);
        }

        #[cfg(target_os = "ios")]
        still::never_stretch(&self.raw);
    }

    /// Covers a frame of another shape with the still of this one, after the window was sized.
    /// Returns whether a still has to be drawn: the app is in the background, where iOS takes a
    /// picture of the window in this shape and the GPU is out of reach.
    #[cfg(target_os = "ios")]
    pub fn needs_still(&self) -> bool {
        let size = self.state.physical_size();
        let drawn = self.drawn.is_some_and(|(drawn, _)| drawn == size);
        let kept = self
            .still
            .as_ref()
            .is_some_and(|still| still.size() == size);

        if let Some(still) = &self.still {
            still.show(kept && !drawn);
        }

        self.occluded
            && !drawn
            && !kept
            && size.width > 0
            && size.height > 0
            && still::in_background()
    }

    /// Shows `pixels`, premultiplied RGBA of the window's size, until the GPU draws again.
    #[cfg(target_os = "ios")]
    pub fn set_still(&mut self, pixels: &[u8]) {
        if let Some(still) = self.still.take() {
            still.remove();
        }

        self.still = still::Still::new(
            &self.raw,
            pixels,
            self.state.physical_size(),
            self.state.scale_factor(),
        );
    }

    /// Notes that the GPU drew a frame of the window's size, which ends a still.
    #[cfg(target_os = "ios")]
    pub fn drew(&mut self) {
        let drawn = (self.state.physical_size(), self.state.background_color());

        if self.drawn.is_none_or(|(_, ground)| ground != drawn.1) {
            still::ground(&self.raw, drawn.1);
        }
        self.drawn = Some(drawn);

        if let Some(still) = self.still.take() {
            if still.size() == drawn.0 {
                still.fade();
            } else {
                still.remove();
            }
        }
    }

    /// Asks for the frame `redraw_request` names; `reason` and the code that asked go to
    /// profiling builds' system trace.
    pub fn request_redraw(&mut self, redraw_request: RedrawRequest, reason: &'static str) {
        let caller = crate::core::frame_trace::take_caller();
        if redraw_request != RedrawRequest::Wait {
            crate::debug::trace::frame::mark_with(|| {
                let when = match redraw_request {
                    RedrawRequest::At(at) => format!(
                        " in {} ms",
                        at.saturating_duration_since(Instant::now()).as_millis()
                    ),
                    _ => String::new(),
                };
                let from = caller.map(|at| format!(" from {}:{}", at.file(), at.line()));
                format!("ask {reason}{when}{}", from.unwrap_or_default())
            });
        }
        match redraw_request {
            RedrawRequest::NextFrame => {
                self.ask_frame();
                self.redraw_at = None;
            }
            RedrawRequest::At(at) => {
                self.redraw_at = Some(at);
            }
            RedrawRequest::Wait => {}
        }
    }

    pub fn request_input_method(&mut self, input_method: InputMethod) {
        match input_method {
            InputMethod::Disabled => {
                self.disable_ime();
            }
            InputMethod::Enabled {
                cursor,
                purpose,
                preedit,
                surrounding,
            } => {
                self.enable_ime(cursor, purpose, surrounding);

                if let Some(preedit) = preedit {
                    if preedit.content.is_empty() {
                        self.preedit = None;
                    } else {
                        let mut overlay = self.preedit.take().unwrap_or_else(Preedit::new);

                        overlay.update(
                            cursor,
                            &preedit,
                            self.state.background_color(),
                            &self.renderer,
                        );

                        self.preedit = Some(overlay);
                    }
                } else {
                    self.preedit = None;
                }
            }
        }
    }

    pub fn update_mouse(&mut self, interaction: mouse::Interaction) {
        if interaction != self.mouse_interaction {
            if let Some(icon) = conversion::mouse_interaction(interaction) {
                self.raw.set_cursor(icon);

                if self.mouse_interaction == mouse::Interaction::Hidden {
                    self.raw.set_cursor_visible(true);
                }
            } else {
                self.raw.set_cursor_visible(false);
            }

            self.mouse_interaction = interaction;
        }
    }

    pub fn draw_preedit(&mut self) {
        if let Some(preedit) = &self.preedit {
            preedit.draw(
                &mut self.renderer,
                self.state.text_color(),
                self.state.background_color(),
                &Rectangle::new(Point::ORIGIN, self.state.viewport().logical_size()),
            );
        }
    }

    fn enable_ime(
        &mut self,
        cursor: Rectangle,
        purpose: input_method::Purpose,
        surrounding: Option<input_method::Surrounding>,
    ) {
        if self.ime_state.is_none() {
            self.raw.set_ime_allowed(true);
        }

        if self.ime_state != Some((cursor, purpose)) {
            self.raw.set_ime_cursor_area(
                LogicalPosition::new(cursor.x, cursor.y),
                LogicalSize::new(cursor.width, cursor.height),
            );
            self.raw.set_ime_purpose(conversion::ime_purpose(purpose));

            self.ime_state = Some((cursor, purpose));
        }

        // Where the platform selects text, a password field tells the bullets it draws.
        let surrounding = surrounding.filter(|surrounding| {
            purpose != input_method::Purpose::Secure || surrounding.layout.is_some()
        });

        if self.ime_surrounding != surrounding {
            self.raw.set_ime_surrounding_text(
                surrounding
                    .as_ref()
                    .map(conversion::ime_surrounding_text)
                    .as_ref(),
            );
            let history = surrounding
                .as_ref()
                .map(|surrounding| surrounding.history)
                .unwrap_or_default();
            self.raw.set_ime_history(history.undo, history.redo);
            self.raw.set_ime_takes_files(
                surrounding
                    .as_ref()
                    .is_some_and(|surrounding| surrounding.takes_files),
            );

            self.raw.set_ime_text_layout(
                surrounding
                    .as_ref()
                    .and_then(|surrounding| surrounding.layout.as_ref())
                    .map(conversion::ime_text_layout)
                    .as_ref(),
            );
            input_method::set_platform_selects(
                surrounding
                    .as_ref()
                    .is_some_and(|surrounding| surrounding.layout.is_some()),
            );

            self.ime_surrounding = surrounding;
        }
    }

    fn disable_ime(&mut self) {
        if self.ime_state.is_some() {
            self.raw.set_ime_allowed(false);
            self.raw.set_ime_history(false, false);
            self.ime_state = None;
            input_method::set_platform_selects(false);
        }

        self.ime_surrounding = None;

        self.preedit = None;
    }
}

impl<P, C> raw_window_handle::HasWindowHandle for Window<P, C>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
{
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        self.raw.window_handle()
    }
}

impl<P, C> raw_window_handle::HasDisplayHandle for Window<P, C>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
{
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        self.raw.display_handle()
    }
}

struct Preedit<Renderer>
where
    Renderer: text::Renderer,
{
    position: Point,
    content: Renderer::Paragraph,
    spans: Vec<text::Span<'static, (), Renderer::Font>>,
}

impl<Renderer> Preedit<Renderer>
where
    Renderer: text::Renderer,
{
    fn new() -> Self {
        Self {
            position: Point::ORIGIN,
            spans: Vec::new(),
            content: Renderer::Paragraph::default(),
        }
    }

    fn update(
        &mut self,
        cursor: Rectangle,
        preedit: &input_method::Preedit,
        background: Color,
        renderer: &Renderer,
    ) {
        self.position = cursor.position() + Vector::new(0.0, cursor.height);

        let background = Color {
            a: 1.0,
            ..background
        };

        let spans = match &preedit.selection {
            Some(selection) => {
                vec![
                    text::Span::new(&preedit.content[..selection.start]),
                    text::Span::new(if selection.start == selection.end {
                        "\u{200A}"
                    } else {
                        &preedit.content[selection.start..selection.end]
                    })
                    .color(background),
                    text::Span::new(&preedit.content[selection.end..]),
                ]
            }
            _ => vec![text::Span::new(&preedit.content)],
        };

        if spans != self.spans.as_slice() {
            use text::Paragraph as _;

            self.content = Renderer::Paragraph::with_spans(Text {
                content: &spans,
                bounds: Size::INFINITE,
                size: preedit.text_size.unwrap_or_else(|| renderer.default_size()),
                line_height: text::LineHeight::default(),
                font: renderer.default_font(),
                align_x: text::Alignment::Default,
                align_y: alignment::Vertical::Top,
                shaping: text::Shaping::Advanced,
                wrapping: text::Wrapping::None,
                ellipsis: text::Ellipsis::None,
                hint_factor: renderer.scale_factor(),
                letter_spacing: None,
            });

            self.spans.clear();
            self.spans
                .extend(spans.into_iter().map(text::Span::to_static));
        }
    }

    fn draw(&self, renderer: &mut Renderer, color: Color, background: Color, viewport: &Rectangle) {
        use text::Paragraph as _;

        if self.content.min_width() < 1.0 {
            return;
        }

        let mut bounds = Rectangle::new(
            self.position - Vector::new(0.0, self.content.min_height()),
            self.content.min_bounds(),
        );

        bounds.x = bounds
            .x
            .max(viewport.x)
            .min(viewport.x + viewport.width - bounds.width);

        bounds.y = bounds
            .y
            .max(viewport.y)
            .min(viewport.y + viewport.height - bounds.height);

        renderer.with_layer(bounds, |renderer| {
            let background = Color {
                a: 1.0,
                ..background
            };

            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    ..Default::default()
                },
                background,
            );

            renderer.fill_paragraph(&self.content, bounds.position(), color, bounds);

            const UNDERLINE: f32 = 2.0;

            renderer.fill_quad(
                renderer::Quad {
                    bounds: bounds.shrink(Padding {
                        top: bounds.height - UNDERLINE,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                color,
            );

            for span_bounds in self.content.span_bounds(1) {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: span_bounds + (bounds.position() - Point::ORIGIN),
                        ..Default::default()
                    },
                    color,
                );
            }
        });
    }
}

/// The part of the window that system UI leaves uncovered; zero where winit reports none.
fn safe_area(window: &winit::window::Window, scale_factor: f32) -> crate::core::Padding {
    let insets = window.safe_area();

    crate::core::Padding {
        top: insets.top as f32 / scale_factor,
        right: insets.right as f32 / scale_factor,
        bottom: insets.bottom as f32 / scale_factor,
        left: insets.left as f32 / scale_factor,
    }
}

/// The surface of a window that failed to present, and when it was last recovered.
#[derive(Debug, Default)]
pub struct SurfaceErrors {
    recovered_at: Option<Instant>,
    outdated: u32,
}

impl SurfaceErrors {
    /// How many times in a row an outdated surface is recovered at once.
    const OUTDATED_IN_A_ROW: u32 = 5;

    /// The time between two recoveries of a surface that keeps failing. A failure that is not
    /// recovered at once must ask for a frame after it, or nothing draws the window again.
    pub const PAUSE: Duration = Duration::from_secs(1);

    /// Whether to recover a surface that failed to present with `error`, and draw again.
    ///
    /// A window that changed under its surface gets a new frame at once, a few times in a
    /// row. Any other failure may repeat, so it is recovered once a second: a surface that
    /// keeps failing must not spin the loop.
    pub fn recover(&mut self, error: &SurfaceError, now: Instant) -> bool {
        if *error == SurfaceError::Outdated && self.outdated < Self::OUTDATED_IN_A_ROW {
            self.outdated += 1;
            return true;
        }

        let due = self
            .recovered_at
            .is_none_or(|last| now.saturating_duration_since(last) >= Self::PAUSE);

        if due {
            self.recovered_at = Some(now);
        }

        due
    }

    /// The surface presented, or its window changed size: an outdated one is worth
    /// recovering at once again.
    pub fn reset_outdated(&mut self) {
        self.outdated = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The frames, of 200 that all fail 16 ms apart, that recover the surface.
    fn recovered(errors: &mut SurfaceErrors, error: &SurfaceError) -> Vec<u64> {
        let start = Instant::now();

        (0..200)
            .filter(|frame| errors.recover(error, start + Duration::from_millis(16 * frame)))
            .collect()
    }

    #[test]
    fn an_outdated_surface_is_recovered_at_once() {
        let mut errors = SurfaceErrors::default();

        for _ in 0..20 {
            assert!(errors.recover(&SurfaceError::Outdated, Instant::now()));
            errors.reset_outdated();
        }
    }

    #[test]
    fn a_surface_that_stays_outdated_is_recovered_once_a_second() {
        assert_eq!(
            recovered(&mut SurfaceErrors::default(), &SurfaceError::Outdated),
            [0, 1, 2, 3, 4, 5, 68, 131, 194]
        );
    }

    #[test]
    fn a_surface_that_keeps_failing_is_recovered_once_a_second() {
        for error in [
            SurfaceError::Panicked,
            SurfaceError::Lost,
            SurfaceError::Other,
        ] {
            assert_eq!(
                recovered(&mut SurfaceErrors::default(), &error),
                [0, 63, 126, 189],
                "{error:?}"
            );
        }
    }

    /// The frame asked for after a failure that was not recovered finds the surface due, so a
    /// failing surface costs two frames a second and is never given up.
    #[test]
    fn the_frame_after_the_pause_recovers_the_surface() {
        for error in [
            SurfaceError::Panicked,
            SurfaceError::Lost,
            SurfaceError::Other,
        ] {
            let mut errors = SurfaceErrors::default();
            let mut now = Instant::now();

            for _ in 0..5 {
                assert!(errors.recover(&error, now), "{error:?}");
                now += Duration::from_millis(16);
                assert!(!errors.recover(&error, now), "{error:?}");
                now += SurfaceErrors::PAUSE;
            }
        }
    }

    #[test]
    fn an_outdated_surface_does_not_hold_up_a_lost_one() {
        let now = Instant::now();
        let mut errors = SurfaceErrors::default();

        assert!(errors.recover(&SurfaceError::Outdated, now));
        assert!(errors.recover(&SurfaceError::Lost, now));
    }
}
