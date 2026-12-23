//! Implement your own event loop to drive a user interface.
use crate::core::event::{self, Event};
use crate::core::input_method;
use crate::core::keyboard;
use crate::core::layout;
use crate::core::mouse;
use crate::core::overlay;
use crate::core::renderer;
use crate::core::text;
use crate::core::touch;
use crate::core::widget;
use crate::core::widget::operation::{self, Operation};
use crate::core::window;
use crate::core::{Clipboard, Element, InputMethod, Layout, Point, Rectangle, Shell, Size, Vector};

/// A set of interactive graphical elements with a specific [`Layout`].
///
/// It can be updated and drawn.
///
/// Iced tries to avoid dictating how to write your event loop. You are in
/// charge of using this type in your system in any way you want.
///
/// # Example
/// The [`integration`] example uses a [`UserInterface`] to integrate Iced in an
/// existing graphical application.
///
/// [`integration`]: https://github.com/iced-rs/iced/tree/master/examples/integration
pub struct UserInterface<'a, Message, Theme, Renderer> {
    root: Element<'a, Message, Theme, Renderer>,
    base: layout::Node,
    state: widget::Tree,
    overlay: Option<Overlay>,
    bounds: Size,
    selection: Selection,
    needs_update_before_draw: bool,
}

struct Overlay {
    layout: layout::Node,
    interaction: mouse::Interaction,
}

impl<'a, Message, Theme, Renderer> UserInterface<'a, Message, Theme, Renderer>
where
    Renderer: crate::core::Renderer,
{
    /// Builds a user interface for an [`Element`].
    ///
    /// It is able to avoid expensive computations when using a [`Cache`]
    /// obtained from a previous instance of a [`UserInterface`].
    ///
    /// # Example
    /// Imagine we want to build a [`UserInterface`] for
    /// [the counter example that we previously wrote](index.html#usage). Here
    /// is naive way to set up our application loop:
    ///
    /// ```no_run
    /// # mod iced_wgpu {
    /// #     pub type Renderer = ();
    /// # }
    /// #
    /// # pub struct Counter;
    /// #
    /// # impl Counter {
    /// #     pub fn new() -> Self { Counter }
    /// #     pub fn view(&self) -> iced_core::Element<(), (), Renderer> { unimplemented!() }
    /// #     pub fn update(&mut self, _: ()) {}
    /// # }
    /// use iced_runtime::core::Size;
    /// use iced_runtime::user_interface::{self, UserInterface};
    /// use iced_wgpu::Renderer;
    ///
    /// // Initialization
    /// let mut counter = Counter::new();
    /// let mut cache = user_interface::Cache::new();
    /// let mut renderer = Renderer::default();
    /// let mut window_size = Size::new(1024.0, 768.0);
    ///
    /// // Application loop
    /// loop {
    ///     // Process system events here...
    ///
    ///     // Build the user interface
    ///     let user_interface = UserInterface::build(
    ///         counter.view(),
    ///         window_size,
    ///         cache,
    ///         &mut renderer,
    ///     );
    ///
    ///     // Update and draw the user interface here...
    ///     // ...
    ///
    ///     // Obtain the cache for the next iteration
    ///     cache = user_interface.into_cache();
    /// }
    /// ```
    pub fn build<E: Into<Element<'a, Message, Theme, Renderer>>>(
        root: E,
        bounds: Size,
        cache: Cache,
        renderer: &mut Renderer,
    ) -> Self {
        let mut root = root.into();

        let Cache {
            mut state,
            selection,
        } = cache;
        state.diff(root.as_widget());

        let base = root.as_widget_mut().layout(
            &mut state,
            renderer,
            &layout::Limits::new(Size::ZERO, bounds),
        );

        UserInterface {
            root,
            base,
            state,
            overlay: None,
            bounds,
            selection,
            needs_update_before_draw: false,
        }
    }

    /// Updates the [`UserInterface`] by processing each provided [`Event`].
    ///
    /// It returns __messages__ that may have been produced as a result of user
    /// interactions. You should feed these to your __update logic__.
    ///
    /// # Example
    /// Let's allow our [counter](index.html#usage) to change state by
    /// completing [the previous example](#example):
    ///
    /// ```no_run
    /// # mod iced_wgpu {
    /// #     pub type Renderer = ();
    /// # }
    /// #
    /// # pub struct Counter;
    /// #
    /// # impl Counter {
    /// #     pub fn new() -> Self { Counter }
    /// #     pub fn view(&self) -> iced_core::Element<(), (), Renderer> { unimplemented!() }
    /// #     pub fn update(&mut self, _: ()) {}
    /// # }
    /// use iced_runtime::core::mouse;
    /// use iced_runtime::core::Size;
    /// use iced_runtime::user_interface::{self, UserInterface};
    /// use iced_wgpu::Renderer;
    ///
    /// let mut counter = Counter::new();
    /// let mut cache = user_interface::Cache::new();
    /// let mut renderer = Renderer::default();
    /// let mut window_size = Size::new(1024.0, 768.0);
    /// let mut cursor = mouse::Cursor::default();
    ///
    /// // Initialize our event storage
    /// let mut events = Vec::new();
    /// let mut messages = Vec::new();
    ///
    /// loop {
    ///     // Obtain system events...
    ///
    ///     let mut user_interface = UserInterface::build(
    ///         counter.view(),
    ///         window_size,
    ///         cache,
    ///         &mut renderer,
    ///     );
    ///
    ///     // Update the user interface
    ///     let (state, event_statuses) = user_interface.update(
    ///         &events,
    ///         cursor,
    ///         &mut renderer,
    ///         &mut messages
    ///     );
    ///
    ///     cache = user_interface.into_cache();
    ///
    ///     // Process the produced messages
    ///     for message in messages.drain(..) {
    ///         counter.update(message);
    ///     }
    /// }
    /// ```
    pub fn update(
        &mut self,
        events: &[Event],
        cursor: mouse::Cursor,
        renderer: &mut Renderer,
        messages: &mut Vec<Message>,
    ) -> (State, Vec<event::Status>) {
        let mut outdated = false;
        let mut redraw_request = window::RedrawRequest::Wait;
        let mut input_method = InputMethod::Disabled;
        let mut clipboard = Clipboard::new();
        let mut has_layout_changed = false;
        let mut auto_focus_pending = false;
        let mut needs_update_before_draw = false;
        let viewport = Rectangle::with_size(self.bounds);

        let held = operation::focusable::held_buttons();
        events.iter().for_each(operation::focusable::note_event);
        held.restore();

        let mut maybe_overlay = self
            .root
            .as_widget_mut()
            .overlay(
                &mut self.state,
                Layout::new(&self.base),
                renderer,
                &viewport,
                Vector::ZERO,
            )
            .map(overlay::Nested::new);

        let (base_cursor, covered, overlay_statuses, overlay_interaction) = if maybe_overlay
            .is_some()
        {
            let bounds = self.bounds;

            let mut overlay = maybe_overlay.as_mut().unwrap();
            let mut layout = overlay.layout(renderer, bounds);
            let mut event_statuses = Vec::new();

            for event in events {
                operation::focusable::note_buttons(event);

                let mut shell = Shell::new(messages);

                overlay.update(
                    event,
                    Layout::new(&layout),
                    event_cursor(event, cursor),
                    renderer,
                    &mut shell,
                );

                if let Some(reach) = shell.take_reach()
                    && is_free(overlay.mouse_interaction(
                        Layout::new(&layout),
                        event_cursor(event, cursor),
                        renderer,
                    ))
                {
                    reach.grant();
                }

                event_statuses.push(shell.event_status());
                redraw_request = redraw_request.min(shell.redraw_request());
                input_method.merge(shell.input_method());
                clipboard.merge(shell.clipboard_mut());
                needs_update_before_draw |= shell.needs_update_before_draw();

                if shell.is_layout_invalid() {
                    drop(maybe_overlay);

                    self.base = self.root.as_widget_mut().layout(
                        &mut self.state,
                        renderer,
                        &layout::Limits::new(Size::ZERO, self.bounds),
                    );

                    maybe_overlay = self
                        .root
                        .as_widget_mut()
                        .overlay(
                            &mut self.state,
                            Layout::new(&self.base),
                            renderer,
                            &viewport,
                            Vector::ZERO,
                        )
                        .map(overlay::Nested::new);

                    if maybe_overlay.is_none() {
                        event_statuses.resize(events.len(), event::Status::Ignored);
                        break;
                    }

                    overlay = maybe_overlay.as_mut().unwrap();

                    shell.revalidate_layout(|| {
                        layout = overlay.layout(renderer, bounds);
                        has_layout_changed = true;
                    });
                }

                if shell.are_widgets_invalid() {
                    outdated = true;
                }

                if shell.is_auto_focus_pending() {
                    auto_focus_pending = true;
                }
            }

            let (base_cursor, covered, interaction) = if let Some(overlay) = maybe_overlay.as_mut()
            {
                let mut interaction_at = |position: Point| {
                    overlay.mouse_interaction(
                        Layout::new(&layout),
                        mouse::Cursor::Available(position),
                        renderer,
                    )
                };

                // The overlay hides a finger from the base where it would hide the cursor.
                let covered = events
                    .iter()
                    .map(|event| {
                        finger_position(event)
                            .is_some_and(|at| interaction_at(at) != mouse::Interaction::None)
                    })
                    .collect();

                let interaction = cursor
                    .land()
                    .position()
                    .map(interaction_at)
                    .unwrap_or_default();

                if interaction == mouse::Interaction::None {
                    (cursor, covered, mouse::Interaction::None)
                } else {
                    (mouse::Cursor::Unavailable, covered, interaction)
                }
            } else {
                (cursor, vec![false; events.len()], mouse::Interaction::None)
            };

            self.overlay = maybe_overlay.as_ref().map(|_| Overlay {
                layout,
                interaction,
            });

            (base_cursor, covered, event_statuses, interaction)
        } else {
            self.overlay = None;

            (
                cursor,
                vec![false; events.len()],
                vec![event::Status::Ignored; events.len()],
                mouse::Interaction::None,
            )
        };

        drop(maybe_overlay);
        held.restore();

        // The latest drag to apply, kept apart from `self.selection.drag` so a
        // release in the same batch as the last move doesn't drop it.
        let mut reselect = None;
        let mut select_all = false;
        let mut publish_primary = false;

        let event_statuses = events
            .iter()
            .zip(overlay_statuses)
            .zip(covered)
            .map(|((event, overlay_status), covered)| {
                operation::focusable::note_buttons(event);

                if matches!(overlay_status, event::Status::Captured) {
                    return overlay_status;
                }

                let mut shell = Shell::new(messages);

                let cursor = if covered {
                    mouse::Cursor::Unavailable
                } else {
                    event_cursor(event, base_cursor)
                };

                self.root.as_widget_mut().update(
                    &mut self.state,
                    event,
                    Layout::new(&self.base),
                    cursor,
                    renderer,
                    &mut shell,
                    &viewport,
                );

                if let Some(reach) = shell.take_reach()
                    && is_free(self.root.as_widget().mouse_interaction(
                        &self.state,
                        Layout::new(&self.base),
                        cursor,
                        &viewport,
                        renderer,
                    ))
                {
                    reach.grant();
                }

                if shell.event_status() == event::Status::Captured {
                    self.overlay = None;
                }

                redraw_request = redraw_request.min(shell.redraw_request());
                input_method.merge(shell.input_method());
                {
                    let shell_cb = shell.clipboard_mut();
                    clipboard.merge(shell_cb);
                }
                needs_update_before_draw |= shell.needs_update_before_draw();

                shell.revalidate_layout(|| {
                    has_layout_changed = true;

                    self.base = self.root.as_widget_mut().layout(
                        &mut self.state,
                        renderer,
                        &layout::Limits::new(Size::ZERO, self.bounds),
                    );

                    if let Some(mut overlay) = self
                        .root
                        .as_widget_mut()
                        .overlay(
                            &mut self.state,
                            Layout::new(&self.base),
                            renderer,
                            &viewport,
                            Vector::ZERO,
                        )
                        .map(overlay::Nested::new)
                    {
                        let layout = overlay.layout(renderer, self.bounds);
                        let interaction =
                            overlay.mouse_interaction(Layout::new(&layout), cursor, renderer);

                        self.overlay = Some(Overlay {
                            layout,
                            interaction,
                        });
                    }
                });

                if shell.are_widgets_invalid() {
                    outdated = true;
                }

                if shell.is_auto_focus_pending() {
                    auto_focus_pending = true;
                }

                let status = shell.event_status().merge(overlay_status);

                // Text selection belongs to the runtime: it starts wherever no
                // widget took the press, and crosses the selectable widgets in
                // the scrollable it started in.
                match event {
                    Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                        self.selection.modifiers = *modifiers;
                    }
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                        if status == event::Status::Ignored =>
                    {
                        if let Some(position) = base_cursor.position() {
                            let click = mouse::Click::new(
                                position,
                                mouse::Button::Left,
                                self.selection.last_click,
                            );

                            let start = self
                                .selection
                                .anchor
                                .filter(|_| {
                                    self.selection.modifiers.shift()
                                        && click.kind() == mouse::click::Kind::Single
                                })
                                .unwrap_or(position);

                            self.selection.last_click = Some(click);
                            self.selection.anchor = Some(start);
                            self.selection.drag = Some((start, position));
                            self.selection.target = match click.kind() {
                                mouse::click::Kind::Single => text::Target::Character,
                                mouse::click::Kind::Double => text::Target::Word,
                                mouse::click::Kind::Triple => text::Target::Line,
                            };
                            reselect = self.selection.drag;
                        }
                    }
                    Event::Mouse(mouse::Event::CursorMoved { position }) => {
                        if let Some((_, end)) = self.selection.drag.as_mut()
                            && end != position
                        {
                            *end = *position;
                            reselect = self.selection.drag;
                        }
                    }
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                        if self.selection.drag.take().is_some() =>
                    {
                        publish_primary = true;
                    }
                    Event::Keyboard(keyboard::Event::KeyPressed {
                        key: keyboard::Key::Character(c),
                        modifiers,
                        repeat: false,
                        ..
                    }) if status == event::Status::Ignored
                        && modifiers.command()
                        && !modifiers.alt()
                        && !modifiers.shift() =>
                    {
                        match c.as_str() {
                            // A widget's own copy, such as an app-managed
                            // selection's, wins.
                            "c" if clipboard.write.is_none() => {
                                if let Some(text) = self.copy_selection(renderer) {
                                    clipboard.write =
                                        Some(crate::core::clipboard::Content::Text(text));
                                }
                            }
                            // Only once the selection has been used, so the
                            // shortcut doesn't paint a window that never asked.
                            "a" if self.selection.anchor.is_some() => select_all = true,
                            _ => {}
                        }
                    }
                    _ => {}
                }

                status
            })
            .collect();

        if let Some((start, end)) = reselect {
            let scope = self.selection_scope(renderer, start);
            let mut select = operation::selection::select(start, end, self.selection.target, scope);
            self.operate(renderer, &mut select);
            redraw_request = window::RedrawRequest::NextFrame;
        }

        if select_all && let Some(anchor) = self.selection.anchor {
            let scope = self.selection_scope(renderer, anchor);
            self.operate(renderer, &mut operation::selection::select_all(scope));
            redraw_request = window::RedrawRequest::NextFrame;
        }

        if (publish_primary || select_all)
            && let Some(text) = self.copy_selection(renderer)
        {
            clipboard.primary_write = Some(text);
        }

        let mouse_interaction = if overlay_interaction == mouse::Interaction::None {
            self.root.as_widget().mouse_interaction(
                &self.state,
                Layout::new(&self.base),
                base_cursor,
                &viewport,
                renderer,
            )
        } else {
            overlay_interaction
        };

        self.needs_update_before_draw = needs_update_before_draw;

        (
            if outdated {
                State::Outdated {
                    input_method,
                    clipboard,
                    auto_focus_pending,
                }
            } else {
                State::Updated {
                    mouse_interaction,
                    redraw_request,
                    input_method,
                    clipboard,
                    has_layout_changed,
                    auto_focus_pending,
                }
            },
            event_statuses,
        )
    }

    /// Brings the [`UserInterface`] up to date for a draw, without an event.
    ///
    /// Widgets ask for the input method again at every redraw, so an update without one would
    /// report none and close an on-screen keyboard. `input_method` is what they last asked for.
    pub fn settle(
        &mut self,
        input_method: InputMethod,
        cursor: mouse::Cursor,
        renderer: &mut Renderer,
        messages: &mut Vec<Message>,
    ) -> State {
        let (mut state, _) = self.update(&[], cursor, renderer, messages);
        if let State::Updated {
            input_method: asked,
            ..
        } = &mut state
        {
            *asked = input_method;
        }
        state
    }

    /// Draws the [`UserInterface`] with the provided [`Renderer`].
    ///
    /// It returns the current [`mouse::Interaction`]. You should update the
    /// icon of the mouse cursor accordingly in your system.
    ///
    /// [`Renderer`]: crate::core::Renderer
    ///
    /// # Example
    /// We can finally draw our [counter](index.html#usage) by
    /// [completing the last example](#example-1):
    ///
    /// ```no_run
    /// # mod iced_wgpu {
    /// #     pub type Renderer = ();
    /// #     pub type Theme = ();
    /// # }
    /// #
    /// # pub struct Counter;
    /// #
    /// # impl Counter {
    /// #     pub fn new() -> Self { Counter }
    /// #     pub fn view(&self) -> Element<(), (), Renderer> { unimplemented!() }
    /// #     pub fn update(&mut self, _: ()) {}
    /// # }
    /// use iced_runtime::core::mouse;
    /// use iced_runtime::core::renderer;
    /// use iced_runtime::core::{Element, Size};
    /// use iced_runtime::user_interface::{self, UserInterface};
    /// use iced_wgpu::{Renderer, Theme};
    ///
    /// let mut counter = Counter::new();
    /// let mut cache = user_interface::Cache::new();
    /// let mut renderer = Renderer::default();
    /// let mut window_size = Size::new(1024.0, 768.0);
    /// let mut cursor = mouse::Cursor::default();
    /// let mut events = Vec::new();
    /// let mut messages = Vec::new();
    /// let mut theme = Theme::default();
    ///
    /// loop {
    ///     // Obtain system events...
    ///
    ///     let mut user_interface = UserInterface::build(
    ///         counter.view(),
    ///         window_size,
    ///         cache,
    ///         &mut renderer,
    ///     );
    ///
    ///     // Update the user interface
    ///     let event_statuses = user_interface.update(
    ///         &events,
    ///         cursor,
    ///         &mut renderer,
    ///         &mut messages
    ///     );
    ///
    ///     // Draw the user interface
    ///     let mouse_interaction = user_interface.draw(&mut renderer, &theme, &renderer::Style::default(), cursor);
    ///
    ///     cache = user_interface.into_cache();
    ///
    ///     for message in messages.drain(..) {
    ///         counter.update(message);
    ///     }
    ///
    ///     // Update mouse cursor icon...
    ///     // Flush rendering operations...
    /// }
    /// ```
    pub fn draw(
        &mut self,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        cursor: mouse::Cursor,
    ) {
        let viewport = Rectangle::with_size(self.bounds);
        renderer.reset(viewport);

        let base_cursor = match &self.overlay {
            None
            | Some(Overlay {
                interaction: mouse::Interaction::None,
                ..
            }) => cursor,
            _ => mouse::Cursor::Unavailable,
        };

        self.root.as_widget().draw(
            &self.state,
            renderer,
            theme,
            style,
            Layout::new(&self.base),
            base_cursor,
            &viewport,
        );

        let Self {
            overlay,
            root,
            base,
            ..
        } = self;

        let Some(Overlay { layout, .. }) = overlay.as_ref() else {
            return;
        };

        let overlay = root
            .as_widget_mut()
            .overlay(
                &mut self.state,
                Layout::new(base),
                renderer,
                &viewport,
                Vector::ZERO,
            )
            .map(overlay::Nested::new);

        if let Some(mut overlay) = overlay {
            // Above everything, including anything the base tree is holding
            // back for the pass that follows the backdrop blur — which is
            // drawn last and so would otherwise cover it. A dialog on a pane
            // of frosted glass is exactly that, and a menu opened inside one
            // was being painted over by the card it belonged to: built, sized,
            // taking clicks where it should be, and invisible.
            //
            // Only when there is such a pass to join. Deferring content is
            // what makes the renderer copy the scene and composite it, and an
            // interface with no blur in it should not start paying for that
            // the moment a tooltip appears.
            if renderer.has_post_blur_content() {
                renderer.with_post_blur_layer(viewport, |renderer| {
                    overlay.draw(renderer, theme, style, Layout::new(layout), cursor);
                });
            } else {
                overlay.draw(renderer, theme, style, Layout::new(layout), cursor);
            }
        }
    }

    /// What lies over the focused input in the frame that was just drawn with `renderer`: parts
    /// of it where a hit test, the one of a mouse, finds something else.
    pub fn input_covers(&mut self, renderer: &Renderer) -> Vec<Rectangle> {
        let Some(place) = renderer.input_place() else {
            return Vec::new();
        };

        let viewport = Rectangle::with_size(self.bounds);
        let Self {
            overlay,
            root,
            base,
            state,
            ..
        } = self;

        place.covers(renderer.painted_over_input(), |point| {
            let cursor = mouse::Cursor::Available(point);

            input_method::probe(|| {
                let over = overlay.as_ref().and_then(|Overlay { layout, .. }| {
                    let overlay = root.as_widget_mut().overlay(
                        state,
                        Layout::new(base),
                        renderer,
                        &viewport,
                        Vector::ZERO,
                    )?;

                    Some(overlay::Nested::new(overlay).mouse_interaction(
                        Layout::new(layout),
                        cursor,
                        renderer,
                    ))
                });

                match over.unwrap_or_default() {
                    mouse::Interaction::None => root.as_widget().mouse_interaction(
                        state,
                        Layout::new(base),
                        cursor,
                        &viewport,
                        renderer,
                    ),
                    over => over,
                }
            })
        })
    }

    /// Applies a [`widget::Operation`] to the [`UserInterface`].
    pub fn operate(&mut self, renderer: &Renderer, operation: &mut dyn widget::Operation) {
        let viewport = Rectangle::with_size(self.bounds);

        self.root.as_widget_mut().operate(
            &mut self.state,
            Layout::new(&self.base),
            renderer,
            operation,
        );

        if let Some(mut overlay) = self
            .root
            .as_widget_mut()
            .overlay(
                &mut self.state,
                Layout::new(&self.base),
                renderer,
                &viewport,
                Vector::ZERO,
            )
            .map(overlay::Nested::new)
        {
            if self.overlay.is_none() {
                self.overlay = Some(Overlay {
                    layout: overlay.layout(renderer, self.bounds),
                    interaction: mouse::Interaction::None,
                });
            }

            overlay.operate(
                Layout::new(&self.overlay.as_ref().unwrap().layout),
                renderer,
                operation,
            );
        }
    }

    /// Where a selection that starts at `start` may reach.
    fn selection_scope(
        &mut self,
        renderer: &Renderer,
        start: Point,
    ) -> operation::selection::Scope {
        let mut scope = operation::selection::scope(start);
        self.operate(renderer, &mut operation::black_box(&mut scope));

        match scope.finish() {
            operation::Outcome::Some(scope) => scope,
            _ => operation::selection::Scope::default(),
        }
    }

    /// The text selected across the selectable widgets, one line per widget.
    fn copy_selection(&mut self, renderer: &Renderer) -> Option<String> {
        let mut copy = operation::selection::copy();
        self.operate(renderer, &mut operation::black_box(&mut copy));

        match copy.finish() {
            operation::Outcome::Some(text) => Some(text),
            _ => None,
        }
    }

    /// Whether the last [`update`](Self::update) published a message the application must
    /// handle before the next draw: any message but those published with
    /// [`Shell::publish_after_draw`].
    pub fn needs_update_before_draw(&self) -> bool {
        self.needs_update_before_draw
    }

    /// Relayouts and returns a new  [`UserInterface`] using the provided
    /// bounds.
    pub fn relayout(self, bounds: Size, renderer: &mut Renderer) -> Self {
        Self::build(
            self.root,
            bounds,
            Cache {
                state: self.state,
                selection: self.selection,
            },
            renderer,
        )
    }

    /// Returns the size of the root content after layout.
    ///
    /// This is the actual size that the content wants to be, which may be
    /// smaller than the bounds passed to `build` or `relayout`.
    pub fn content_size(&self) -> Size {
        self.base.size()
    }

    /// Extract the [`Cache`] of the [`UserInterface`], consuming it in the
    /// process.
    pub fn into_cache(self) -> Cache {
        Cache {
            state: self.state,
            selection: self.selection,
        }
    }
}

/// Reusable data of a specific [`UserInterface`].
#[derive(Debug)]
pub struct Cache {
    state: widget::Tree,
    selection: Selection,
}

/// The text selection the runtime drives across selectable widgets.
#[derive(Debug, Clone, Copy, Default)]
struct Selection {
    last_click: Option<mouse::Click>,
    /// Where the latest selection started, so a shift-click can extend it.
    anchor: Option<Point>,
    /// The drag in progress: where it started and where the cursor is now.
    drag: Option<(Point, Point)>,
    target: text::Target,
    modifiers: keyboard::Modifiers,
}

impl Cache {
    /// Creates an empty [`Cache`].
    ///
    /// You should use this to initialize a [`Cache`] before building your first
    /// [`UserInterface`].
    pub fn new() -> Cache {
        Cache {
            state: widget::Tree::empty(),
            selection: Selection::default(),
        }
    }
}

impl Default for Cache {
    fn default() -> Cache {
        Cache::new()
    }
}

/// The resulting state after updating a [`UserInterface`].
#[derive(Debug)]
pub enum State {
    /// The [`UserInterface`] is outdated and needs to be rebuilt.
    ///
    /// Clipboard requests from the update cycle are still preserved so they
    /// can be processed even when the widget tree needs rebuilding.
    Outdated {
        /// What its widgets asked of the [`InputMethod`] before they were outdated.
        input_method: InputMethod,
        /// The set of [`Clipboard`] requests that the user interface has produced.
        clipboard: Clipboard,
        /// Whether an auto-focus operation should be run after the tree is rebuilt.
        auto_focus_pending: bool,
    },

    /// The [`UserInterface`] is up-to-date and can be reused without
    /// rebuilding.
    Updated {
        /// The current [`mouse::Interaction`] of the user interface.
        mouse_interaction: mouse::Interaction,
        /// The [`window::RedrawRequest`] describing when a redraw should be performed.
        redraw_request: window::RedrawRequest,
        /// The current [`InputMethod`] strategy of the user interface.
        input_method: InputMethod,
        /// The set of [`Clipboard`] requests that the user interface has produced.
        clipboard: Clipboard,
        /// Whether the layout of the [`UserInterface`] has changed.
        has_layout_changed: bool,
        /// Whether an auto-focus operation should be run after the tree is rebuilt.
        auto_focus_pending: bool,
    },
}

impl State {
    /// Returns whether the layout of the [`UserInterface`] has changed.
    pub fn has_layout_changed(&self) -> bool {
        match self {
            State::Outdated { .. } => true,
            State::Updated {
                has_layout_changed, ..
            } => *has_layout_changed,
        }
    }

    /// Returns whether an auto-focus operation is pending.
    pub fn is_auto_focus_pending(&self) -> bool {
        match self {
            State::Outdated {
                auto_focus_pending, ..
            }
            | State::Updated {
                auto_focus_pending, ..
            } => *auto_focus_pending,
        }
    }
}

/// Where a finger came down or left, for the cursor of that event.
///
/// One batch can hold several fingers, and the batch's cursor is where the last
/// one was, so a press or a lift is judged at its own finger.
fn finger_position(event: &Event) -> Option<Point> {
    match event {
        Event::Touch(
            touch @ (touch::Event::FingerPressed { .. }
            | touch::Event::FingerLifted { .. }
            | touch::Event::FingerLost { .. }),
        ) => Some(touch.position()),
        _ => None,
    }
}

/// Whether nothing takes a press where the cursor has this `interaction`.
fn is_free(interaction: mouse::Interaction) -> bool {
    matches!(
        interaction,
        mouse::Interaction::None | mouse::Interaction::Idle
    )
}

/// The cursor a widget sees for an event.
///
/// A finger's cursor levitates, so nothing hovers under it. It lands for the finger's
/// own events, which widgets hit-test with it.
///
/// A move has its own place, not the batch's: what scrolls or moves its content passes
/// only the cursor on in the content's place, so a widget in it can't read the event's.
fn event_cursor(event: &Event, cursor: mouse::Cursor) -> mouse::Cursor {
    if let Some(position) = finger_position(event) {
        return mouse::Cursor::Available(position);
    }

    match (event, cursor) {
        (_, mouse::Cursor::Unavailable) => cursor,
        (Event::Touch(finger), _) => mouse::Cursor::Available(finger.position()),
        (Event::Mouse(mouse::Event::CursorMoved { position }), mouse::Cursor::Available(_)) => {
            mouse::Cursor::Available(*position)
        }
        _ => cursor,
    }
}

#[cfg(test)]
mod tests {
    use super::{Cache, State, UserInterface};

    use crate::core;
    use crate::core::layout;
    use crate::core::overlay;
    use crate::core::renderer;
    use crate::core::widget;
    use crate::core::window;
    use crate::core::{Element, Event, InputMethod, Length, Rectangle, Shell, Size};

    type Renderer = ();

    struct Root {
        overlay_visible: bool,
    }

    impl widget::Widget<(), core::Theme, Renderer> for Root {
        fn size(&self) -> Size<Length> {
            Size::new(Length::Shrink, Length::Shrink)
        }

        fn layout(
            &mut self,
            _tree: &mut widget::Tree,
            _renderer: &Renderer,
            _limits: &layout::Limits,
        ) -> layout::Node {
            layout::Node::new(Size::ZERO)
        }

        fn draw(
            &self,
            _tree: &widget::Tree,
            _renderer: &mut Renderer,
            _theme: &core::Theme,
            _style: &renderer::Style,
            _layout: layout::Layout<'_>,
            _cursor: core::mouse::Cursor,
            _viewport: &Rectangle,
        ) {
        }

        fn update(
            &mut self,
            _tree: &mut widget::Tree,
            event: &Event,
            _layout: layout::Layout<'_>,
            _cursor: core::mouse::Cursor,
            _renderer: &Renderer,
            shell: &mut Shell<'_, ()>,
            _viewport: &Rectangle,
        ) {
            if matches!(event, Event::Mouse(core::mouse::Event::ButtonReleased(_))) {
                shell.publish(());
            }
        }

        fn overlay<'a>(
            &'a mut self,
            _tree: &'a mut widget::Tree,
            _layout: layout::Layout<'a>,
            _renderer: &Renderer,
            _viewport: &Rectangle,
            _translation: core::Vector,
        ) -> Option<overlay::Element<'a, (), core::Theme, Renderer>> {
            if self.overlay_visible {
                Some(overlay::Element::new(Box::new(HidingOverlay {
                    overlay_visible: &mut self.overlay_visible,
                })))
            } else {
                None
            }
        }
    }

    struct HidingOverlay<'a> {
        overlay_visible: &'a mut bool,
    }

    impl<'a> overlay::Overlay<(), core::Theme, Renderer> for HidingOverlay<'a> {
        fn layout(&mut self, _renderer: &Renderer, _bounds: Size) -> layout::Node {
            layout::Node::new(Size::new(1.0, 1.0))
        }

        fn draw(
            &self,
            _renderer: &mut Renderer,
            _theme: &core::Theme,
            _style: &renderer::Style,
            _layout: layout::Layout<'_>,
            _cursor: core::mouse::Cursor,
        ) {
        }

        fn update(
            &mut self,
            event: &Event,
            _layout: layout::Layout<'_>,
            _cursor: core::mouse::Cursor,
            _renderer: &Renderer,
            shell: &mut Shell<'_, ()>,
        ) {
            if matches!(event, Event::Mouse(core::mouse::Event::ButtonPressed(_))) {
                *self.overlay_visible = false;
                shell.invalidate_layout();
            }

            if matches!(event, Event::Keyboard(_)) {
                shell.capture_event();
            }
        }
    }

    #[test]
    fn events_after_an_overlay_disappears_reach_the_base_widget() {
        let mut renderer = ();

        let mut user_interface = UserInterface::build(
            Element::new(Root {
                overlay_visible: true,
            }),
            window::Settings::default().size,
            Cache::default(),
            &mut renderer,
        );

        let mut messages = Vec::new();

        let events = [
            Event::Mouse(core::mouse::Event::ButtonPressed(core::mouse::Button::Left)),
            Event::Mouse(core::mouse::Event::ButtonReleased(
                core::mouse::Button::Left,
            )),
        ];

        let (_state, statuses) = user_interface.update(
            &events,
            core::mouse::Cursor::Unavailable,
            &mut renderer,
            &mut messages,
        );

        assert_eq!(statuses.len(), 2);
        assert_eq!(messages.len(), 1);
    }

    /// The widgets beneath never see it, and one of them may be focused next.
    #[test]
    fn a_key_an_overlay_captures_is_the_last_act() {
        use crate::core::keyboard::{self, key};
        use crate::core::widget::operation::focusable::{LastAct, last_act};

        let mut user_interface = UserInterface::build(
            Element::new(Root {
                overlay_visible: true,
            }),
            window::Settings::default().size,
            Cache::default(),
            &mut (),
        );

        let press = |named| {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(named),
                modified_key: keyboard::Key::Named(named),
                physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
                text: None,
                repeat: false,
            })
        };

        for (key, act) in [
            (key::Named::Tab, LastAct::Moved),
            (key::Named::Shift, LastAct::Moved),
            (key::Named::Enter, LastAct::Used),
        ] {
            let (_state, statuses) = user_interface.update(
                &[press(key)],
                core::mouse::Cursor::Unavailable,
                &mut (),
                &mut Vec::new(),
            );

            assert_eq!(statuses, [core::event::Status::Captured]);
            assert_eq!(last_act(), act);
        }
    }

    /// Tells for each event whether a mouse button was held at it, as its overlay does.
    struct Holding {
        has_overlay: bool,
    }

    impl widget::Widget<bool, core::Theme, ()> for Holding {
        fn size(&self) -> Size<Length> {
            Size::new(Length::Fill, Length::Fill)
        }

        fn layout(
            &mut self,
            _tree: &mut widget::Tree,
            _renderer: &(),
            limits: &layout::Limits,
        ) -> layout::Node {
            layout::Node::new(limits.max())
        }

        fn update(
            &mut self,
            _tree: &mut widget::Tree,
            _event: &Event,
            _layout: layout::Layout<'_>,
            _cursor: core::mouse::Cursor,
            _renderer: &(),
            shell: &mut Shell<'_, bool>,
            _viewport: &Rectangle,
        ) {
            shell.publish(widget::operation::focusable::is_pointer_held());
        }

        fn draw(
            &self,
            _tree: &widget::Tree,
            _renderer: &mut (),
            _theme: &core::Theme,
            _style: &renderer::Style,
            _layout: layout::Layout<'_>,
            _cursor: core::mouse::Cursor,
            _viewport: &Rectangle,
        ) {
        }

        fn overlay<'a>(
            &'a mut self,
            _tree: &'a mut widget::Tree,
            _layout: layout::Layout<'a>,
            _renderer: &(),
            _viewport: &Rectangle,
            _translation: core::Vector,
        ) -> Option<overlay::Element<'a, bool, core::Theme, ()>> {
            self.has_overlay
                .then(|| overlay::Element::new(Box::new(HoldingOverlay)))
        }
    }

    struct HoldingOverlay;

    impl overlay::Overlay<bool, core::Theme, ()> for HoldingOverlay {
        fn layout(&mut self, _renderer: &(), _bounds: Size) -> layout::Node {
            layout::Node::new(Size::new(1.0, 1.0))
        }

        fn draw(
            &self,
            _renderer: &mut (),
            _theme: &core::Theme,
            _style: &renderer::Style,
            _layout: layout::Layout<'_>,
            _cursor: core::mouse::Cursor,
        ) {
        }

        fn update(
            &mut self,
            _event: &Event,
            _layout: layout::Layout<'_>,
            _cursor: core::mouse::Cursor,
            _renderer: &(),
            shell: &mut Shell<'_, bool>,
        ) {
            shell.publish(widget::operation::focusable::is_pointer_held());
        }
    }

    #[test]
    fn a_button_released_later_in_a_batch_is_held_until_then() {
        use crate::core::mouse::{Button, Cursor, Event::ButtonPressed, Event::ButtonReleased};

        let moved = Event::Mouse(core::mouse::Event::CursorMoved {
            position: core::Point::new(10.0, 10.0),
        });

        for has_overlay in [false, true] {
            let mut user_interface = UserInterface::build(
                Element::new(Holding { has_overlay }),
                window::Settings::default().size,
                Cache::default(),
                &mut (),
            );
            let mut send = |events: &[Event]| {
                let mut held = Vec::new();
                let _ = user_interface.update(events, Cursor::Unavailable, &mut (), &mut held);
                held
            };

            let _ = send(&[Event::Mouse(ButtonPressed(Button::Left))]);
            let held = send(&[
                moved.clone(),
                Event::Mouse(ButtonReleased(Button::Left)),
                moved.clone(),
            ]);

            // The overlay handles the whole batch, then the widget does.
            for held in held.chunks(3) {
                assert_eq!(held, [true, false, false], "with an overlay: {has_overlay}");
            }
            assert_eq!(held.len(), if has_overlay { 6 } else { 3 });
        }
    }

    /// Publishes one message per redraw, after the draw or before it, and holds the keyboard.
    struct Publisher {
        after_draw: bool,
    }

    impl widget::Widget<(), core::Theme, Renderer> for Publisher {
        fn size(&self) -> Size<Length> {
            Size::new(Length::Shrink, Length::Shrink)
        }

        fn layout(
            &mut self,
            _tree: &mut widget::Tree,
            _renderer: &Renderer,
            _limits: &layout::Limits,
        ) -> layout::Node {
            layout::Node::new(Size::ZERO)
        }

        fn draw(
            &self,
            _tree: &widget::Tree,
            _renderer: &mut Renderer,
            _theme: &core::Theme,
            _style: &renderer::Style,
            _layout: layout::Layout<'_>,
            _cursor: core::mouse::Cursor,
            _viewport: &Rectangle,
        ) {
        }

        fn update(
            &mut self,
            _tree: &mut widget::Tree,
            event: &Event,
            _layout: layout::Layout<'_>,
            _cursor: core::mouse::Cursor,
            _renderer: &Renderer,
            shell: &mut Shell<'_, ()>,
            _viewport: &Rectangle,
        ) {
            if matches!(event, Event::Window(window::Event::RedrawRequested(_))) {
                if self.after_draw {
                    shell.publish_after_draw(());
                } else {
                    shell.publish(());
                }
                shell.request_input_method(&writing());
            }
        }
    }

    fn writing() -> InputMethod {
        InputMethod::Enabled {
            cursor: Rectangle::with_size(Size::new(1.0, 20.0)),
            purpose: core::input_method::Purpose::Normal,
            preedit: None,
            surrounding: None,
        }
    }

    /// A window stops after a few rounds of messages and draws what it has.
    #[test]
    fn a_settled_interface_keeps_the_keyboard_open() {
        let mut renderer = ();
        let mut messages = Vec::new();
        let cursor = core::mouse::Cursor::Unavailable;
        let mut user_interface = UserInterface::build(
            Element::new(Publisher { after_draw: false }),
            window::Settings::default().size,
            Cache::default(),
            &mut renderer,
        );
        let redraw = Event::Window(window::Event::RedrawRequested(core::time::Instant::now()));

        let (state, _) = user_interface.update(&[redraw], cursor, &mut renderer, &mut messages);
        let State::Updated { input_method, .. } = state else {
            panic!("the redraw changed no widget");
        };
        assert_eq!(input_method, writing());

        let state = user_interface.settle(input_method, cursor, &mut renderer, &mut messages);
        assert!(matches!(state, State::Updated { input_method, .. } if input_method == writing()));
    }

    fn redraw(root: Element<'_, (), core::Theme, Renderer>) -> (usize, bool) {
        let mut renderer = ();
        let mut user_interface = UserInterface::build(
            root,
            window::Settings::default().size,
            Cache::default(),
            &mut renderer,
        );
        let mut messages = Vec::new();

        let _ = user_interface.update(
            &[Event::Window(window::Event::RedrawRequested(
                core::time::Instant::now(),
            ))],
            core::mouse::Cursor::Unavailable,
            &mut renderer,
            &mut messages,
        );

        (messages.len(), user_interface.needs_update_before_draw())
    }

    #[test]
    fn only_messages_published_after_draw_let_the_frame_draw_first() {
        assert_eq!(
            redraw(Element::new(Publisher { after_draw: true })),
            (1, false)
        );
        assert_eq!(
            redraw(Element::new(Publisher { after_draw: false })),
            (1, true)
        );
    }

    #[test]
    fn a_mapped_element_keeps_whether_its_messages_wait_for_the_draw() {
        let mapped = |after_draw| Element::new(Publisher { after_draw }).map(|()| ());

        assert_eq!(redraw(mapped(true)), (1, false));
        assert_eq!(redraw(mapped(false)), (1, true));
    }

    /// Says where the cursor was for each pointer event.
    struct Places;

    impl widget::Widget<core::mouse::Cursor, core::Theme, Renderer> for Places {
        fn size(&self) -> Size<Length> {
            Size::new(Length::Fill, Length::Fill)
        }

        fn layout(
            &mut self,
            _tree: &mut widget::Tree,
            _renderer: &Renderer,
            limits: &layout::Limits,
        ) -> layout::Node {
            layout::Node::new(limits.max())
        }

        fn draw(
            &self,
            _tree: &widget::Tree,
            _renderer: &mut Renderer,
            _theme: &core::Theme,
            _style: &renderer::Style,
            _layout: layout::Layout<'_>,
            _cursor: core::mouse::Cursor,
            _viewport: &Rectangle,
        ) {
        }

        fn update(
            &mut self,
            _tree: &mut widget::Tree,
            _event: &Event,
            _layout: layout::Layout<'_>,
            cursor: core::mouse::Cursor,
            _renderer: &Renderer,
            shell: &mut Shell<'_, core::mouse::Cursor>,
            _viewport: &Rectangle,
        ) {
            shell.publish(cursor);
        }
    }

    fn places(events: &[Event], cursor: core::mouse::Cursor) -> Vec<core::mouse::Cursor> {
        let mut renderer = ();
        let mut messages = Vec::new();
        let mut user_interface = UserInterface::build(
            Element::new(Places),
            window::Settings::default().size,
            Cache::default(),
            &mut renderer,
        );
        let _ = user_interface.update(events, cursor, &mut renderer, &mut messages);
        messages
    }

    #[test]
    fn each_move_in_a_batch_has_its_own_cursor() {
        use core::mouse::Cursor::{Available, Levitating, Unavailable};
        use core::{Point, touch};

        let (a, b) = (Point::new(10.0, 20.0), Point::new(30.0, 40.0));
        let mouse =
            [a, b].map(|position| Event::Mouse(core::mouse::Event::CursorMoved { position }));
        assert_eq!(places(&mouse, Available(b)), [Available(a), Available(b)]);
        // The pointer is on something above, such as an open menu.
        assert_eq!(places(&mouse, Unavailable), [Unavailable, Unavailable]);

        let fingers = [(1, a), (2, b)].map(|(id, position)| {
            Event::Touch(touch::Event::FingerMoved {
                id: touch::Finger(id),
                position,
            })
        });
        assert_eq!(
            places(&fingers, Levitating(b)),
            [Available(a), Available(b)]
        );
    }
}
