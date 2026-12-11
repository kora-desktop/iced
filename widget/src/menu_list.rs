//! Add linear keyboard navigation to a list of items.
//!
//! Wrapping a list with [`menu_list`] gives it the menu key bindings —
//! Up/Down, Home/End, Enter/Space, Escape — without imposing any layout or
//! styling. The caller owns the highlighted index and draws it however it
//! likes; this widget only reports where navigation moved.
//!
//! This complements [`focus_order`](crate::focus_order), which biases the
//! *spatial* focus algorithm. Menus are linear, so they need their own.
//!
//! ```no_run
//! # mod iced { pub mod widget { pub use iced_widget::*; } pub use iced_widget::core::*; pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>; }
//! use iced::widget::{column, menu_list, text};
//! use iced::Element;
//!
//! #[derive(Clone)]
//! enum Message {
//!     Highlight(usize),
//!     Activate(usize),
//!     Dismiss,
//! }
//!
//! fn view(highlighted: Option<usize>) -> Element<'static, Message> {
//!     let items = column![text("Profile"), text("Settings")];
//!
//!     menu_list(items, 2)
//!         .highlighted(highlighted)
//!         .on_highlight(Message::Highlight)
//!         .on_activate(Message::Activate)
//!         .on_dismiss(Message::Dismiss)
//!         .into()
//! }
//! ```
use crate::core::widget::Operation;
use crate::core::widget::tree::{self, Tree};
use crate::core::{Element, Event, Layout, Length, Rectangle, Shell, Size, Vector, Widget};
use crate::core::{keyboard, layout, mouse, overlay, renderer};

use crate::core::keyboard::key;

/// A transparent wrapper that gives its content menu keyboard navigation.
///
/// The highlighted index is owned by the caller: pass the current value to
/// [`MenuList::highlighted`] and update it from [`MenuList::on_highlight`].
#[allow(missing_debug_implementations)]
pub struct MenuList<'a, Message, Theme = crate::Theme, Renderer = crate::Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
    item_count: usize,
    highlighted: Option<usize>,
    wrap: bool,
    #[allow(clippy::type_complexity)]
    on_highlight: Option<Box<dyn Fn(usize) -> Message + 'a>>,
    #[allow(clippy::type_complexity)]
    on_activate: Option<Box<dyn Fn(usize) -> Message + 'a>>,
    on_dismiss: Option<Message>,
}

impl<'a, Message, Theme, Renderer> MenuList<'a, Message, Theme, Renderer> {
    /// Creates a new [`MenuList`] over `item_count` navigable items.
    pub fn new(
        content: impl Into<Element<'a, Message, Theme, Renderer>>,
        item_count: usize,
    ) -> Self {
        Self {
            content: content.into(),
            item_count,
            highlighted: None,
            wrap: true,
            on_highlight: None,
            on_activate: None,
            on_dismiss: None,
        }
    }

    /// Sets the currently highlighted item.
    pub fn highlighted(mut self, highlighted: Option<usize>) -> Self {
        self.highlighted = highlighted;
        self
    }

    /// Sets whether navigation wraps past the ends. Defaults to `true`.
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// Sets the message produced when navigation moves the highlight.
    pub fn on_highlight(mut self, on_highlight: impl Fn(usize) -> Message + 'a) -> Self {
        self.on_highlight = Some(Box::new(on_highlight));
        self
    }

    /// Sets the message produced when the highlighted item is activated with
    /// Enter or Space.
    pub fn on_activate(mut self, on_activate: impl Fn(usize) -> Message + 'a) -> Self {
        self.on_activate = Some(Box::new(on_activate));
        self
    }

    /// Sets the message produced when Escape is pressed.
    pub fn on_dismiss(mut self, on_dismiss: Message) -> Self {
        self.on_dismiss = Some(on_dismiss);
        self
    }

    /// The index Up/Down would move to, or `None` when the list is empty or
    /// the move would run off an end with wrapping disabled.
    fn step(&self, forward: bool) -> Option<usize> {
        let last = self.item_count.checked_sub(1)?;

        let Some(current) = self.highlighted else {
            return Some(if forward { 0 } else { last });
        };

        if forward {
            if current >= last {
                self.wrap.then_some(0)
            } else {
                Some(current + 1)
            }
        } else if current == 0 {
            self.wrap.then_some(last)
        } else {
            Some(current - 1)
        }
    }
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for MenuList<'_, Message, Theme, Renderer>
where
    Message: Clone,
    Renderer: renderer::Renderer,
{
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(named),
            modifiers,
            repeat,
            ..
        }) = event
        {
            let moved = match named {
                key::Named::ArrowDown => self.step(true),
                key::Named::ArrowUp => self.step(false),
                key::Named::Tab if modifiers.shift() => self.step(false),
                key::Named::Tab => self.step(true),
                key::Named::Home => (self.item_count > 0).then_some(0),
                key::Named::End => self.item_count.checked_sub(1),
                _ => None,
            };

            if let Some(index) = moved {
                if let Some(on_highlight) = &self.on_highlight {
                    shell.publish(on_highlight(index));
                }
                shell.capture_event();
                shell.request_redraw();
                return;
            }

            match named {
                key::Named::Enter | key::Named::Space => {
                    if let Some((on_activate, index)) =
                        self.on_activate.as_ref().zip(self.highlighted)
                    {
                        // Arrows repeat; a held Enter activates once.
                        if !repeat {
                            shell.publish(on_activate(index));
                        }
                        shell.capture_event();
                        shell.request_redraw();
                        return;
                    }
                }
                // A phone's Back dismisses as Escape does.
                key::Named::Escape | key::Named::BrowserBack => {
                    if let Some(on_dismiss) = &self.on_dismiss {
                        // Once per press: a held Escape closes one layer.
                        if !repeat {
                            shell.publish(on_dismiss.clone());
                        }
                        shell.capture_event();
                        shell.request_redraw();
                        return;
                    }
                }
                _ => {}
            }
        }

        self.content
            .as_widget_mut()
            .update(tree, event, layout, cursor, renderer, shell, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }
}

impl<'a, Message, Theme, Renderer> From<MenuList<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: Clone + 'a,
    Theme: 'a,
    Renderer: renderer::Renderer + 'a,
{
    fn from(menu_list: MenuList<'a, Message, Theme, Renderer>) -> Self {
        Self::new(menu_list)
    }
}

/// Creates a [`MenuList`] that gives `content` menu keyboard navigation over
/// `item_count` items.
///
/// See the [module documentation](self) for an example.
pub fn menu_list<'a, Message, Theme, Renderer>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
    item_count: usize,
) -> MenuList<'a, Message, Theme, Renderer> {
    MenuList::new(content, item_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq)]
    enum Message {}

    fn list(item_count: usize, highlighted: Option<usize>) -> MenuList<'static, Message> {
        menu_list(crate::Space::new(), item_count).highlighted(highlighted)
    }

    #[derive(Debug, Clone, PartialEq)]
    enum Nav {
        Highlight(usize),
        Activate(usize),
        Dismiss,
    }

    fn press(named: key::Named, modifiers: keyboard::Modifiers) -> Event {
        key_event(named, modifiers, false)
    }

    fn repeat(named: key::Named) -> Event {
        key_event(named, keyboard::Modifiers::empty(), true)
    }

    fn key_event(named: key::Named, modifiers: keyboard::Modifiers, repeat: bool) -> Event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(named),
            modified_key: keyboard::Key::Named(named),
            physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
            location: keyboard::Location::Standard,
            modifiers,
            text: None,
            repeat,
        })
    }

    /// Feeds one key to a three-item list, returning what it published and
    /// whether it captured the event.
    fn feed(highlighted: Option<usize>, event: &Event) -> (Vec<Nav>, bool) {
        let mut list: MenuList<'_, Nav, (), ()> = menu_list(crate::Space::new(), 3)
            .highlighted(highlighted)
            .on_highlight(Nav::Highlight)
            .on_activate(Nav::Activate)
            .on_dismiss(Nav::Dismiss);

        let mut tree = Tree::new(&list as &dyn Widget<Nav, (), ()>);
        let node = layout::Node::new(Size::new(100.0, 100.0));
        let mut messages = Vec::new();
        let mut shell = Shell::new(&mut messages);

        list.update(
            &mut tree,
            event,
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &(),
            &mut shell,
            &Rectangle::with_size(Size::new(100.0, 100.0)),
        );

        let captured = shell.is_event_captured();
        (messages, captured)
    }

    #[test]
    fn arrow_down_highlights_the_first_item() {
        let none = keyboard::Modifiers::empty();
        assert_eq!(
            feed(None, &press(key::Named::ArrowDown, none)),
            (vec![Nav::Highlight(0)], true)
        );
    }

    #[test]
    fn shift_tab_moves_back_and_wraps() {
        assert_eq!(
            feed(Some(0), &press(key::Named::Tab, keyboard::Modifiers::SHIFT)),
            (vec![Nav::Highlight(2)], true)
        );
    }

    #[test]
    fn enter_activates_only_a_highlighted_item() {
        let none = keyboard::Modifiers::empty();
        assert_eq!(
            feed(Some(1), &press(key::Named::Enter, none)),
            (vec![Nav::Activate(1)], true)
        );
        assert_eq!(feed(None, &press(key::Named::Enter, none)), (vec![], false));
    }

    #[test]
    fn a_held_enter_or_space_activates_once() {
        let none = keyboard::Modifiers::empty();
        for named in [key::Named::Enter, key::Named::Space] {
            assert_eq!(
                feed(Some(1), &press(named, none)),
                (vec![Nav::Activate(1)], true)
            );
            for _ in 0..20 {
                assert_eq!(feed(Some(1), &repeat(named)), (vec![], true));
            }
            assert_eq!(
                feed(Some(1), &press(named, none)),
                (vec![Nav::Activate(1)], true)
            );
        }
    }

    #[test]
    fn a_held_escape_dismisses_once() {
        let none = keyboard::Modifiers::empty();
        assert_eq!(
            feed(Some(1), &press(key::Named::Escape, none)),
            (vec![Nav::Dismiss], true)
        );
        for _ in 0..20 {
            assert_eq!(feed(Some(1), &repeat(key::Named::Escape)), (vec![], true));
        }
        assert_eq!(
            feed(Some(1), &press(key::Named::Escape, none)),
            (vec![Nav::Dismiss], true)
        );
    }

    #[test]
    fn a_held_arrow_keeps_moving() {
        assert_eq!(
            feed(Some(0), &repeat(key::Named::ArrowDown)),
            (vec![Nav::Highlight(1)], true)
        );
    }

    #[test]
    fn back_dismisses_once_per_press() {
        let none = keyboard::Modifiers::empty();
        assert_eq!(
            feed(Some(1), &press(key::Named::BrowserBack, none)),
            (vec![Nav::Dismiss], true)
        );
        assert_eq!(
            feed(Some(1), &repeat(key::Named::BrowserBack)),
            (vec![], true)
        );
    }

    #[test]
    fn escape_dismisses() {
        let none = keyboard::Modifiers::empty();
        assert_eq!(
            feed(Some(1), &press(key::Named::Escape, none)),
            (vec![Nav::Dismiss], true)
        );
    }

    #[test]
    fn other_keys_pass_through_to_the_content() {
        let none = keyboard::Modifiers::empty();
        assert_eq!(feed(Some(1), &press(key::Named::F1, none)), (vec![], false));
    }

    #[test]
    fn navigation_starts_at_an_end_when_nothing_is_highlighted() {
        assert_eq!(list(3, None).step(true), Some(0));
        assert_eq!(list(3, None).step(false), Some(2));
    }

    #[test]
    fn navigation_wraps_by_default() {
        assert_eq!(list(3, Some(2)).step(true), Some(0));
        assert_eq!(list(3, Some(0)).step(false), Some(2));
    }

    #[test]
    fn wrap_disabled_stops_at_the_ends() {
        assert_eq!(list(3, Some(2)).wrap(false).step(true), None);
        assert_eq!(list(3, Some(0)).wrap(false).step(false), None);
        assert_eq!(list(3, Some(1)).wrap(false).step(true), Some(2));
    }

    #[test]
    fn an_empty_list_never_navigates() {
        assert_eq!(list(0, None).step(true), None);
        assert_eq!(list(0, Some(0)).step(false), None);
    }
}
