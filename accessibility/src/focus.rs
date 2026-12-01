//! Which window a screen reader treats as focused.
use crate::core::window;

/// Tracks the window that holds the keyboard, the one window of a desktop a
/// screen reader treats as focused and the one announcements are said on.
#[derive(Debug, Default)]
pub struct Focus {
    window: Option<window::Id>,
    /// The window whose popup holds the keyboard.
    popup: Option<window::Id>,
    last_input: Option<window::Id>,
    /// What assistive technology was last told; `None` until it is told.
    reported: Option<Option<window::Id>>,
}

impl Focus {
    /// Records that `window` gained or lost the keyboard.
    pub fn keyboard(&mut self, window: window::Id, focused: bool) {
        if focused {
            self.window = Some(window);
        } else if self.window == Some(window) {
            self.window = None;
        }
    }

    /// Records that a popup of `window` gained or lost the keyboard. The
    /// window stays focused while its popup holds the keyboard.
    pub fn popup_keyboard(&mut self, window: window::Id, focused: bool) {
        if focused {
            self.popup = Some(window);
        } else if self.popup == Some(window) {
            self.popup = None;
        }
    }

    /// Records input to `window`, where announcements go while no window
    /// holds the keyboard.
    pub fn input(&mut self, window: window::Id) {
        self.last_input = Some(window);
    }

    /// Records that a window opened, whose adapter must be told whether it
    /// is focused.
    pub fn window_opened(&mut self) {
        self.reported = None;
    }

    /// The window that holds the keyboard, if any.
    pub fn focused(&self) -> Option<window::Id> {
        self.window.or(self.popup)
    }

    /// Returns the focused window when assistive technology has not been
    /// told it yet, and counts it as told.
    pub fn take_change(&mut self) -> Option<Option<window::Id>> {
        let focused = self.focused();
        if self.reported == Some(focused) {
            return None;
        }
        self.reported = Some(focused);
        Some(focused)
    }

    /// The window to say an announcement on: the focused one, else the one
    /// that last had input, else `fallback`. Windows `is_open` rejects are
    /// skipped.
    pub fn speaker(
        &self,
        is_open: impl Fn(window::Id) -> bool,
        fallback: Option<window::Id>,
    ) -> Option<window::Id> {
        self.focused()
            .filter(|id| is_open(*id))
            .or(self.last_input.filter(|id| is_open(*id)))
            .or(fallback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_window_with_the_keyboard_is_focused() {
        let (a, b) = (window::Id::unique(), window::Id::unique());
        let mut focus = Focus::default();
        focus.input(b);
        focus.keyboard(a, true);
        assert_eq!(focus.focused(), Some(a));

        // A click elsewhere moves no focus; the keyboard moving does.
        focus.input(b);
        assert_eq!(focus.focused(), Some(a));
        focus.keyboard(a, false);
        focus.keyboard(b, true);
        assert_eq!(focus.focused(), Some(b));
    }

    #[test]
    fn a_late_leave_does_not_unfocus_the_new_window() {
        let (a, b) = (window::Id::unique(), window::Id::unique());
        let mut focus = Focus::default();
        focus.keyboard(a, true);
        focus.keyboard(b, true);
        focus.keyboard(a, false);
        assert_eq!(focus.focused(), Some(b));
    }

    #[test]
    fn a_window_stays_focused_while_its_popup_has_the_keyboard() {
        let a = window::Id::unique();
        let mut focus = Focus::default();
        focus.keyboard(a, true);
        focus.keyboard(a, false);
        focus.popup_keyboard(a, true);
        assert_eq!(focus.focused(), Some(a));

        // The window's enter may arrive before the popup's leave.
        focus.keyboard(a, true);
        focus.popup_keyboard(a, false);
        assert_eq!(focus.focused(), Some(a));
    }

    #[test]
    fn a_change_is_reported_once_and_again_after_a_window_opens() {
        let a = window::Id::unique();
        let mut focus = Focus::default();
        assert_eq!(focus.take_change(), Some(None));
        assert_eq!(focus.take_change(), None);

        focus.keyboard(a, true);
        assert_eq!(focus.take_change(), Some(Some(a)));
        assert_eq!(focus.take_change(), None);

        focus.window_opened();
        assert_eq!(focus.take_change(), Some(Some(a)));
    }

    #[test]
    fn announcements_go_to_the_focused_window_else_the_last_input() {
        let (a, b, c) = (
            window::Id::unique(),
            window::Id::unique(),
            window::Id::unique(),
        );
        let mut focus = Focus::default();
        let open = |_| true;
        assert_eq!(focus.speaker(open, Some(c)), Some(c));

        focus.input(b);
        assert_eq!(focus.speaker(open, Some(c)), Some(b));

        focus.keyboard(a, true);
        assert_eq!(focus.speaker(open, Some(c)), Some(a));

        // A closed window is skipped.
        assert_eq!(focus.speaker(|id| id != a, Some(c)), Some(b));
    }
}
