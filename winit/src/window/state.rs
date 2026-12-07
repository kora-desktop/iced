use crate::conversion;
use crate::core::{Color, Size};
use crate::core::{mouse, theme, window};
use crate::graphics::Viewport;
use crate::program::{self, Program};

use winit::event::{Touch, WindowEvent};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::Window;

use std::fmt::{Debug, Formatter};

/// What points at the window, and where.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Pointer {
    #[default]
    Away,
    Mouse(winit::dpi::PhysicalPosition<f64>),
    /// The last finger, which stays here once it lifts.
    Finger(winit::dpi::PhysicalPosition<f64>),
}

impl Pointer {
    /// The cursor widgets see. A finger presses but never hovers, so it levitates
    /// except for its own touch events, where the user interface brings it down.
    fn cursor(self, scale_factor: f32) -> mouse::Cursor {
        match self {
            Self::Away => mouse::Cursor::Unavailable,
            Self::Mouse(at) => {
                mouse::Cursor::Available(conversion::cursor_position(at, scale_factor))
            }
            Self::Finger(at) => {
                mouse::Cursor::Levitating(conversion::cursor_position(at, scale_factor))
            }
        }
    }
}

/// The state of the window of a [`Program`].
pub struct State<P: Program>
where
    P::Theme: theme::Base,
{
    title: String,
    scale_factor: f32,
    viewport: Viewport,
    surface_version: u64,
    pointer: Pointer,
    modifiers: ModifiersState,
    theme: Option<P::Theme>,
    theme_mode: theme::Mode,
    default_theme: P::Theme,
    style: theme::Style,
}

impl<P: Program> Debug for State<P>
where
    P::Theme: theme::Base,
{
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("window::State")
            .field("title", &self.title)
            .field("scale_factor", &self.scale_factor)
            .field("viewport", &self.viewport)
            .field("pointer", &self.pointer)
            .field("style", &self.style)
            .finish()
    }
}

impl<P: Program> State<P>
where
    P::Theme: theme::Base,
{
    /// Creates a new [`State`] for the provided [`Program`]'s `window`.
    pub fn new(
        program: &program::Instance<P>,
        window_id: window::Id,
        window: &Window,
        system_theme: theme::Mode,
    ) -> Self {
        let title = program.title(window_id);
        let scale_factor = program.scale_factor(window_id);
        let theme = program.theme(window_id);
        let theme_mode = theme.as_ref().map(theme::Base::mode).unwrap_or_default();
        let default_theme = <P::Theme as theme::Base>::default(system_theme);
        let style = program.style(theme.as_ref().unwrap_or(&default_theme));

        let viewport = {
            let physical_size = window.inner_size();

            Viewport::with_physical_size(
                Size::new(physical_size.width, physical_size.height),
                window.scale_factor() as f32 * scale_factor,
            )
        };

        Self {
            title,
            scale_factor,
            viewport,
            surface_version: 0,
            pointer: Pointer::default(),
            modifiers: ModifiersState::default(),
            theme,
            theme_mode,
            default_theme,
            style,
        }
    }

    /// Returns the current window title.
    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn viewport(&self) -> &Viewport {
        &self.viewport
    }

    pub fn surface_version(&self) -> u64 {
        self.surface_version
    }

    pub fn physical_size(&self) -> Size<u32> {
        self.viewport.physical_size()
    }

    pub fn logical_size(&self) -> Size<f32> {
        self.viewport.logical_size()
    }

    pub fn scale_factor(&self) -> f32 {
        self.viewport.scale_factor()
    }

    pub fn cursor(&self) -> mouse::Cursor {
        self.pointer.cursor(self.viewport.scale_factor())
    }

    /// Puts the cursor at `position`, in logical pixels, as if the pointer had moved there.
    #[cfg(all(feature = "automation", target_os = "linux"))]
    pub fn place_cursor(&mut self, position: crate::core::Point) {
        let scale_factor = f64::from(self.viewport.scale_factor());

        self.pointer = Pointer::Mouse(winit::dpi::PhysicalPosition::new(
            f64::from(position.x) * scale_factor,
            f64::from(position.y) * scale_factor,
        ));
    }

    /// Forgets the cursor, as if the pointer had left the window.
    #[cfg(all(feature = "automation", target_os = "linux"))]
    pub fn clear_cursor(&mut self) {
        self.pointer = Pointer::Away;
    }

    /// Sets the cursor position from logical coordinates.
    ///
    /// Used by synthetic a11y events to keep the state in sync
    /// with injected `CursorMoved` events.
    pub fn set_cursor_position(&mut self, logical: crate::core::Point) {
        let scale = f64::from(self.viewport.scale_factor());
        self.pointer = Pointer::Mouse(
            winit::dpi::LogicalPosition::new(logical.x, logical.y).to_physical(scale),
        );
    }

    pub fn modifiers(&self) -> ModifiersState {
        self.modifiers
    }

    pub fn theme(&self) -> &P::Theme {
        self.theme.as_ref().unwrap_or(&self.default_theme)
    }

    pub fn theme_mode(&self) -> theme::Mode {
        self.theme_mode
    }

    pub fn background_color(&self) -> Color {
        self.style.background_color
    }

    pub fn text_color(&self) -> Color {
        self.style.text_color
    }

    /// Updates the state from a window event. Returns whether the window
    /// must draw again (its theme changed), for the caller to ask for a frame.
    #[must_use]
    pub fn update(
        &mut self,
        program: &program::Instance<P>,
        window: &Window,
        event: &WindowEvent,
    ) -> bool {
        match event {
            WindowEvent::Resized(new_size) => {
                let size = Size::new(new_size.width, new_size.height);
                let scale_factor = window.scale_factor() as f32 * self.scale_factor;

                if moves_surface(&self.viewport, size, scale_factor) {
                    self.viewport = Viewport::with_physical_size(size, scale_factor);
                    self.surface_version += 1;
                }
            }
            WindowEvent::ScaleFactorChanged {
                scale_factor: new_scale_factor,
                ..
            } => {
                let size = self.viewport.physical_size();
                let scale_factor = *new_scale_factor as f32 * self.scale_factor;

                if moves_surface(&self.viewport, size, scale_factor) {
                    self.viewport = Viewport::with_physical_size(size, scale_factor);
                    self.surface_version += 1;
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer = Pointer::Mouse(*position);
            }
            WindowEvent::Touch(Touch { location, .. }) => {
                self.pointer = Pointer::Finger(*location);
            }
            WindowEvent::CursorLeft { .. } => {
                self.pointer = Pointer::Away;
            }
            WindowEvent::ModifiersChanged(new_modifiers) => {
                self.modifiers = new_modifiers.state();
            }
            // winit reports a hardware keyboard's modifiers there only as the keys they are.
            WindowEvent::KeyboardInput { event, .. } if cfg!(target_os = "android") => {
                let pressed = event.state.is_pressed();
                self.modifiers = held_modifiers(self.modifiers, &event.logical_key, pressed);
            }
            WindowEvent::Focused(false) if cfg!(target_os = "android") => {
                self.modifiers = ModifiersState::empty();
            }
            WindowEvent::ThemeChanged(theme) => {
                self.default_theme =
                    <P::Theme as theme::Base>::default(conversion::theme_mode(*theme));

                if self.theme.is_none() {
                    self.style = program.style(&self.default_theme);
                    return true;
                }
            }
            _ => {}
        }

        false
    }

    pub fn synchronize(
        &mut self,
        program: &program::Instance<P>,
        window_id: window::Id,
        window: &Window,
    ) {
        // Update window title
        let new_title = program.title(window_id);

        if self.title != new_title {
            window.set_title(&new_title);
            self.title = new_title;
        }

        // Update scale factor
        let new_scale_factor = program.scale_factor(window_id);

        if self.scale_factor != new_scale_factor {
            self.viewport = Viewport::with_physical_size(
                self.viewport.physical_size(),
                window.scale_factor() as f32 * new_scale_factor,
            );

            self.scale_factor = new_scale_factor;
        }

        // Update theme and appearance
        self.theme = program.theme(window_id);
        self.style = program.style(self.theme());

        let new_mode = self
            .theme
            .as_ref()
            .map(theme::Base::mode)
            .unwrap_or_default();

        if self.theme_mode != new_mode {
            #[cfg(not(target_os = "linux"))]
            {
                window.set_theme(conversion::window_theme(new_mode));

                // Assume the old mode matches the system one
                // We will be notified otherwise
                if new_mode == theme::Mode::None {
                    self.default_theme = <P::Theme as theme::Base>::default(self.theme_mode);

                    if self.theme.is_none() {
                        self.style = program.style(&self.default_theme);
                    }
                }
            }

            #[cfg(target_os = "linux")]
            {
                // mundy always notifies system theme changes, so we
                // just restore the default theme mode.
                let new_mode = if new_mode == theme::Mode::None {
                    theme::Base::mode(&self.default_theme)
                } else {
                    new_mode
                };

                window.set_theme(conversion::window_theme(new_mode));
            }

            self.theme_mode = new_mode;
        }
    }
}

/// Whether a size and scale factor differ from the viewport's: only then must the surface be
/// configured and the interface laid out again. Android reports a resize when just the insets
/// moved, and at launch, with the size the window already has.
fn moves_surface(viewport: &Viewport, size: Size<u32>, scale_factor: f32) -> bool {
    viewport.physical_size() != size || viewport.scale_factor() != scale_factor
}

/// The modifiers held once `key` is `pressed` or released.
fn held_modifiers(mut held: ModifiersState, key: &Key, pressed: bool) -> ModifiersState {
    let modifier = match key {
        Key::Named(NamedKey::Shift) => ModifiersState::SHIFT,
        Key::Named(NamedKey::Control) => ModifiersState::CONTROL,
        Key::Named(NamedKey::Alt) => ModifiersState::ALT,
        Key::Named(NamedKey::Super | NamedKey::Meta) => ModifiersState::SUPER,
        _ => return held,
    };

    held.set(modifier, pressed);
    held
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mouse_hovers_and_a_finger_does_not() {
        let at = winit::dpi::PhysicalPosition::new(20.0, 40.0);
        let point = crate::core::Point::new(10.0, 20.0);

        assert_eq!(
            Pointer::Mouse(at).cursor(2.0),
            mouse::Cursor::Available(point)
        );
        assert_eq!(
            Pointer::Finger(at).cursor(2.0),
            mouse::Cursor::Levitating(point)
        );
        assert_eq!(Pointer::Away.cursor(2.0), mouse::Cursor::Unavailable);
    }

    #[test]
    fn a_modifier_is_held_until_its_key_is_released() {
        let control = Key::Named(NamedKey::Control);
        let shift = Key::Named(NamedKey::Shift);
        let backspace = Key::Named(NamedKey::Backspace);

        let held = held_modifiers(ModifiersState::empty(), &control, true);
        let held = held_modifiers(held, &shift, true);
        let held = held_modifiers(held, &backspace, true);
        assert_eq!(held, ModifiersState::CONTROL | ModifiersState::SHIFT);

        let held = held_modifiers(held, &control, false);
        assert_eq!(held, ModifiersState::SHIFT);
    }

    #[test]
    fn a_resize_to_the_same_size_leaves_the_surface_alone() {
        let viewport = Viewport::with_physical_size(Size::new(1080, 2400), 2.75);

        assert!(!moves_surface(&viewport, Size::new(1080, 2400), 2.75));
    }

    #[test]
    fn a_new_size_or_scale_factor_moves_the_surface() {
        let viewport = Viewport::with_physical_size(Size::new(1080, 2400), 2.75);

        assert!(moves_surface(&viewport, Size::new(1080, 2200), 2.75));
        assert!(moves_surface(&viewport, Size::new(2400, 1080), 2.75));
        assert!(moves_surface(&viewport, Size::new(1080, 2400), 3.0));
    }
}
