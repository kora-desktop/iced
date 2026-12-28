//! Dismiss events from the compositor.
//!
//! This module provides events for the dismiss protocol, notifying
//! the client when the user clicks/touches outside an armed dismiss group.
//!
//! A window hears them for a press on its title bar, on the desktop or on another window, while
//! it has the keyboard, which it keeps.

/// Dismiss events sent to windows and layer shell surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The user clicked/touched outside the armed dismiss group.
    /// A popover's surface should close or hide itself; a window closes the menus open in it.
    Requested,
}
