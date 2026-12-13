use super::Motion;
use crate::{Event, keyboard, mouse, touch};

use std::cell::Cell;

/// What a control that turns on and off, such as a checkbox, keeps in its state to know whether
/// a change is its own or another item took its place.
///
/// For a widget with an [`Eased`](super::Eased) look: it passes every event to
/// [`observe`](Self::observe), says when it was [`asked`](Self::ask) to change, and draws with
/// the [`motion`](Self::motion) this answers.
#[derive(Debug, Default)]
pub struct Turn {
    /// What the last press on it asked for.
    asked: Option<bool>,
    /// What it showed when it last drew.
    shown: Cell<Option<bool>>,
}

impl Turn {
    /// Forgets the last press on the control when the person goes on to something else.
    pub fn observe(&mut self, event: &Event) {
        if matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(_))
                | Event::Touch(touch::Event::FingerPressed { .. })
                | Event::Keyboard(keyboard::Event::KeyPressed { .. })
        ) {
            self.asked = None;
        }
    }

    /// Takes a press on the control, which asks it to be on or off.
    pub fn ask(&mut self, is_on: bool) {
        self.asked = Some(is_on);
    }

    /// How a control that draws now goes to its next look. One that nothing names, neither a
    /// key nor a label, steps unless it was asked for this itself: it may be the control of
    /// another item.
    pub fn motion(&self, is_on: bool, is_named: bool, motion: Motion) -> Motion {
        let has_turned = self.shown.replace(Some(is_on)) == Some(!is_on);

        if has_turned && !is_named && self.asked != Some(is_on) {
            Motion::Snap
        } else {
            motion
        }
    }
}
