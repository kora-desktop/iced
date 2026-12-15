use crate::clipboard;
use crate::dnd;
use crate::event;
use crate::window;
use crate::{Clipboard, InputMethod};

use std::cell::Cell;
use std::rc::Rc;

/// A finger's press beside a widget that takes it only if nothing else does.
///
/// The widget asks with [`Shell::reach`] and keeps this. The runtime answers once every
/// widget has seen the press, so before the next event.
#[derive(Debug, Clone)]
pub struct Reach {
    distance: f32,
    is_granted: Rc<Cell<bool>>,
}

impl Reach {
    /// Gives the press to the widget that asked.
    pub fn grant(&self) {
        self.is_granted.set(true);
    }

    /// Whether the press went to the widget that asked.
    #[must_use]
    pub fn is_granted(&self) -> bool {
        self.is_granted.get()
    }
}

/// A connection to the state of a shell.
///
/// A [`Widget`] can leverage a [`Shell`] to trigger changes in an application,
/// like publishing messages or invalidating the current layout.
///
/// [`Widget`]: crate::Widget
#[derive(Debug)]
pub struct Shell<'a, Message> {
    messages: &'a mut Vec<Message>,
    event_status: event::Status,
    redraw_request: window::RedrawRequest,
    input_method: InputMethod,
    is_layout_invalid: bool,
    are_widgets_invalid: bool,
    is_auto_focus_pending: bool,
    needs_update_before_draw: bool,
    clipboard: Clipboard,
    reach: Option<Reach>,
}

impl<'a, Message> Shell<'a, Message> {
    /// Creates a new [`Shell`] with the provided buffer of messages.
    pub fn new(messages: &'a mut Vec<Message>) -> Self {
        Self {
            messages,
            event_status: event::Status::Ignored,
            redraw_request: window::RedrawRequest::Wait,
            is_layout_invalid: false,
            are_widgets_invalid: false,
            is_auto_focus_pending: false,
            needs_update_before_draw: false,
            input_method: InputMethod::Disabled,
            clipboard: Clipboard {
                reads: Vec::new(),
                write: None,
                dnd_requests: Vec::new(),
                primary_reads: false,
                primary_write: None,
            },
            reach: None,
        }
    }

    /// Returns true if the [`Shell`] contains no published messages
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    /// Publish the given `Message` for an application to process it.
    pub fn publish(&mut self, message: Message) {
        self.messages.push(message);
        self.needs_update_before_draw = true;
    }

    /// Publishes a `Message` whose effect may show one frame late.
    ///
    /// When a redraw publishes only such messages, the shell draws the widgets as they
    /// stand and updates the application right after the frame, so a costly update, like a
    /// list building the rows a scroll brings near, does not make the frame late.
    pub fn publish_after_draw(&mut self, message: Message) {
        self.messages.push(message);
    }

    /// Whether a published message must reach the application before the next draw.
    #[must_use]
    pub fn needs_update_before_draw(&self) -> bool {
        self.needs_update_before_draw
    }

    /// Marks the current event as captured. Prevents "event bubbling".
    ///
    /// A widget should capture an event when no ancestor should
    /// handle it.
    pub fn capture_event(&mut self) {
        self.event_status = event::Status::Captured;
        self.reach = None;
    }

    /// Captures an event for a widget that holds others, as a scrolled list or a card does.
    /// Unlike [`capture_event`](Self::capture_event) it leaves a press to the one of them that
    /// asked for it with [`reach`](Self::reach).
    pub fn capture_around(&mut self) {
        self.event_status = event::Status::Captured;
    }

    /// Returns the current [`event::Status`] of the [`Shell`].
    #[must_use]
    pub fn event_status(&self) -> event::Status {
        self.event_status
    }

    /// Returns whether the current event has been captured.
    #[must_use]
    pub fn is_event_captured(&self) -> bool {
        self.event_status == event::Status::Captured
    }

    /// Requests a new frame to be drawn as soon as possible.
    #[cfg_attr(feature = "frame-trace", track_caller)]
    pub fn request_redraw(&mut self) {
        #[cfg(feature = "frame-trace")]
        crate::frame_trace::note(
            window::RedrawRequest::NextFrame,
            std::panic::Location::caller(),
        );
        self.redraw_request = window::RedrawRequest::NextFrame;
    }

    /// Requests a new frame to be drawn at the given [`window::RedrawRequest`].
    #[cfg_attr(feature = "frame-trace", track_caller)]
    pub fn request_redraw_at(&mut self, redraw_request: impl Into<window::RedrawRequest>) {
        let redraw_request = redraw_request.into();
        #[cfg(feature = "frame-trace")]
        crate::frame_trace::note(redraw_request, std::panic::Location::caller());
        self.redraw_request = self.redraw_request.min(redraw_request);
    }

    /// Returns the request a redraw should happen, if any.
    #[must_use]
    pub fn redraw_request(&self) -> window::RedrawRequest {
        self.redraw_request
    }

    /// Replaces the redraw request of the [`Shell`]; without conflict resolution.
    ///
    /// This is useful if you want to overwrite the redraw request to a previous value.
    /// Since it's a fairly advanced use case and should rarely be used, it is a static
    /// method.
    pub fn replace_redraw_request(shell: &mut Self, redraw_request: window::RedrawRequest) {
        shell.redraw_request = redraw_request;
    }

    /// Requests the runtime to read the clipboard contents expecting the given [`clipboard::Kind`].
    ///
    /// The runtime will produce a [`clipboard::Event::Read`] when the contents have been read.
    pub fn read_clipboard(&mut self, kind: clipboard::Kind) {
        self.clipboard.reads.push(kind);
    }

    /// Requests the runtime to write the given [`clipboard::Content`] to the clipboard.
    ///
    /// The runtime will produce a [`clipboard::Event::Written`] when the contents have been written.
    pub fn write_clipboard(&mut self, content: clipboard::Content) {
        self.clipboard.write = Some(content);
    }

    /// Requests the runtime to publish the given text as the primary selection,
    /// which a middle click pastes and other programs read on Linux.
    pub fn write_primary(&mut self, text: String) {
        self.clipboard.primary_write = Some(text);
    }

    /// Returns the [`Clipboard`] requests of the [`Shell`], mutably.
    pub fn clipboard_mut(&mut self) -> &mut Clipboard {
        &mut self.clipboard
    }

    /// Start a Wayland drag-and-drop operation.
    ///
    /// The runtime will create a `wl_data_source`, offer the given MIME
    /// types, and call `wl_data_device.start_drag(…)` with the current
    /// pointer serial.
    pub fn start_dnd(
        &mut self,
        mime_types: Vec<String>,
        actions: dnd::DndAction,
        data: Vec<Vec<u8>>,
        internal: bool,
    ) {
        self.clipboard.dnd_requests.push(dnd::Request::StartDrag {
            internal,
            mime_types,
            actions,
            data,
            icon: None,
            hotspot: None,
        });
    }

    /// Start a Wayland drag-and-drop operation with a custom icon.
    ///
    /// Same as [`start_dnd`](Self::start_dnd) but with pre-rendered
    /// pixel data that the compositor will display under the cursor.
    ///
    /// `scale` is the buffer scale for HiDPI support (1 for standard, 2 for 2x).
    pub fn start_dnd_with_icon(
        &mut self,
        mime_types: Vec<String>,
        actions: dnd::DndAction,
        data: Vec<Vec<u8>>,
        internal: bool,
        width: u32,
        height: u32,
        pixels: Vec<u8>,
        scale: i32,
    ) {
        self.clipboard.dnd_requests.push(dnd::Request::StartDrag {
            internal,
            mime_types,
            actions,
            data,
            icon: Some(dnd::DndIcon::Pixels {
                width,
                height,
                pixels,
                scale,
            }),
            hotspot: None,
        });
    }

    /// Start a Wayland drag-and-drop operation with an iced widget
    /// [`Element`] as the icon.
    ///
    /// The runtime will render the element offscreen using the
    /// compositor, convert to pre-multiplied ARGB, and use it as the
    /// Wayland drag icon surface.
    ///
    /// [`Element`]: crate::Element
    pub fn start_dnd_with_icon_element(
        &mut self,
        mime_types: Vec<String>,
        actions: dnd::DndAction,
        data: Vec<Vec<u8>>,
        internal: bool,
        icon_surface: dnd::DndIconSurface,
        hotspot_x: i32,
        hotspot_y: i32,
    ) {
        self.clipboard.dnd_requests.push(dnd::Request::StartDrag {
            internal,
            mime_types,
            actions,
            data,
            icon: Some(dnd::DndIcon::Element(icon_surface)),
            hotspot: Some((hotspot_x, hotspot_y)),
        });
    }

    /// Accept the current DnD offer for a specific MIME type.
    pub fn accept_dnd_mime_type(&mut self, mime_type: Option<String>) {
        self.clipboard
            .dnd_requests
            .push(dnd::Request::AcceptMimeType(mime_type));
    }

    /// Set the accepted DnD actions for the current offer.
    pub fn set_dnd_actions(&mut self, actions: dnd::DndAction, preferred: dnd::DndAction) {
        self.clipboard
            .dnd_requests
            .push(dnd::Request::SetActions { actions, preferred });
    }

    /// Request data for a given MIME type from the current DnD offer.
    pub fn request_dnd_data(&mut self, mime_type: String) {
        self.clipboard
            .dnd_requests
            .push(dnd::Request::RequestData { mime_type });
    }

    /// Signal that the destination has finished processing the DnD drop.
    pub fn finish_dnd(&mut self) {
        self.clipboard.dnd_requests.push(dnd::Request::FinishDnd);
    }

    /// End / cancel the current DnD operation from the source side.
    pub fn end_dnd(&mut self) {
        self.clipboard.dnd_requests.push(dnd::Request::EndDnd);
    }

    /// Requests the current [`InputMethod`] strategy.
    ///
    /// __Important__: This request will only be honored by the
    /// [`Shell`] only during a [`window::Event::RedrawRequested`].
    pub fn request_input_method<T: AsRef<str>>(&mut self, ime: &InputMethod<T>) {
        self.input_method.merge(ime);
    }

    /// Returns the current [`InputMethod`] strategy.
    #[must_use]
    pub fn input_method(&self) -> &InputMethod {
        &self.input_method
    }

    /// Returns the current [`InputMethod`] strategy.
    #[must_use]
    pub fn input_method_mut(&mut self) -> &mut InputMethod {
        &mut self.input_method
    }

    /// Returns whether the current layout is invalid or not.
    #[must_use]
    pub fn is_layout_invalid(&self) -> bool {
        self.is_layout_invalid
    }

    /// Invalidates the current application layout.
    ///
    /// The shell will relayout the application widgets.
    pub fn invalidate_layout(&mut self) {
        self.is_layout_invalid = true;
    }

    /// Triggers the given function if the layout is invalid, cleaning it in the
    /// process.
    pub fn revalidate_layout(&mut self, f: impl FnOnce()) {
        if self.is_layout_invalid {
            self.is_layout_invalid = false;

            f();
        }
    }

    /// Returns whether the widgets of the current application have been
    /// invalidated.
    #[must_use]
    pub fn are_widgets_invalid(&self) -> bool {
        self.are_widgets_invalid
    }

    /// Invalidates the current application widgets.
    ///
    /// The shell will rebuild and relayout the widget tree.
    pub fn invalidate_widgets(&mut self) {
        self.are_widgets_invalid = true;
    }

    /// Returns whether an auto-focus operation is pending.
    #[must_use]
    pub fn is_auto_focus_pending(&self) -> bool {
        self.is_auto_focus_pending
    }

    /// Requests the framework to run the auto-focus operation after
    /// the current event batch is processed.
    pub fn request_auto_focus(&mut self) {
        self.is_auto_focus_pending = true;
    }

    /// Asks for a finger's press `distance` away from the widget, should nothing else take
    /// it. The nearest widget that asks gets it, and a captured press is nobody's.
    pub fn reach(&mut self, distance: f32) -> Reach {
        let reach = Reach {
            distance,
            is_granted: Rc::default(),
        };
        if !self.is_event_captured() && self.is_nearest(&reach) {
            self.reach = Some(reach.clone());
        }
        reach
    }

    /// Puts back what [`take_reach`](Self::take_reach) returned.
    pub fn return_reach(&mut self, reach: Option<Reach>) {
        if reach.as_ref().is_some_and(|reach| self.is_nearest(reach)) {
            self.reach = reach;
        }
    }

    fn is_nearest(&self, other: &Reach) -> bool {
        self.reach
            .as_ref()
            .is_none_or(|reach| other.distance < reach.distance)
    }

    /// Returns the request of the widget nearest to a finger's press, if one asked for it.
    pub fn take_reach(&mut self) -> Option<Reach> {
        self.reach.take()
    }

    /// Merges the current [`Shell`] with another one by applying the given
    /// function to the messages of the latter.
    ///
    /// This method is useful for composition.
    pub fn merge<B>(&mut self, mut other: Shell<'_, B>, f: impl Fn(B) -> Message) {
        self.messages.extend(other.messages.drain(..).map(f));

        self.is_layout_invalid = self.is_layout_invalid || other.is_layout_invalid;
        self.are_widgets_invalid = self.are_widgets_invalid || other.are_widgets_invalid;
        self.is_auto_focus_pending = self.is_auto_focus_pending || other.is_auto_focus_pending;
        self.needs_update_before_draw =
            self.needs_update_before_draw || other.needs_update_before_draw;
        self.redraw_request = self.redraw_request.min(other.redraw_request);
        if !self.is_event_captured() {
            let reach = other.reach.take();

            if other.is_event_captured() || reach.as_ref().is_some_and(|r| self.is_nearest(r)) {
                self.reach = reach;
            }
        }
        self.event_status = self.event_status.merge(other.event_status);

        self.input_method.merge(&other.input_method);
        self.clipboard.merge(&mut other.clipboard);
    }
}
