//! A windowing shell for Iced, on top of [`winit`].
//!
//! ![The native path of the Iced ecosystem](https://github.com/iced-rs/iced/blob/0525d76ff94e828b7b21634fa94a747022001c83/docs/graphs/native.png?raw=true)
//!
//! `iced_winit` offers some convenient abstractions on top of [`iced_runtime`]
//! to quickstart development when using [`winit`].
//!
//! It exposes a renderer-agnostic [`Program`] trait that can be implemented
//! and then run with a simple call. The use of this trait is optional.
//!
//! Additionally, a [`conversion`] module is available for users that decide to
//! implement a custom event loop.
//!
//! [`iced_runtime`]: https://github.com/iced-rs/iced/tree/master/runtime
//! [`winit`]: https://github.com/rust-windowing/winit
//! [`conversion`]: crate::conversion
#![doc(
    html_logo_url = "https://raw.githubusercontent.com/iced-rs/iced/9ab6923e943f784985e9ef9ca28b10278297225d/docs/logo.svg"
)]
#![cfg_attr(docsrs, feature(doc_cfg))]
pub use iced_debug as debug;
pub use iced_program as program;
pub use iced_runtime as runtime;
pub use program::core;
pub use program::graphics;
pub use runtime::futures;
pub use winit;

#[cfg(target_os = "android")]
pub mod android;
pub mod clipboard;
pub mod conversion;
mod launch;
mod platform;

#[cfg(feature = "a11y")]
#[cfg_attr(docsrs, doc(cfg(feature = "a11y")))]
pub use iced_accessibility as a11y;

mod error;
mod frame_log;
mod proxy;
mod scroll;
mod window;

#[cfg(all(feature = "automation", target_os = "linux"))]
mod automation;

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
mod popup;

pub use clipboard::Clipboard;
pub use error::Error;
pub use proxy::Proxy;

use crate::core::mouse;
use crate::core::renderer;
use crate::core::theme;
use crate::core::time::{Duration, Instant};
use crate::core::widget::operation;
use crate::core::widget::operation::focusable::take_focus_dirty;
use crate::core::{Point, Size};
use crate::futures::futures::channel::mpsc;
use crate::futures::futures::channel::oneshot;
use crate::futures::futures::task;
use crate::futures::futures::{Future, StreamExt};
use crate::futures::subscription;
use crate::futures::{Executor, Runtime};
use crate::graphics::{Compositor, Shell, compositor};
use crate::runtime::image;
use crate::runtime::system;
use crate::runtime::user_interface::{self, UserInterface};
use crate::runtime::{Action, Task};

use program::Program;
use window::WindowManager;

use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::mem::ManuallyDrop;
use std::slice;
use std::sync::Arc;

/// Moves a payload across a thread boundary without requiring `Send`. Used by the
/// `off-thread-render` path to hand the program's (effectively single-threaded)
/// state to its dedicated worker thread, which owns it exclusively afterwards.
#[cfg(feature = "off-thread-render")]
struct AssertSend<T>(T);

// SAFETY: the payload is consumed solely on the worker thread and is never
// observed from any other thread after the move.
#[cfg(feature = "off-thread-render")]
#[allow(unsafe_code)]
unsafe impl<T> Send for AssertSend<T> {}

/// Drive a future to completion on the current thread by parking between polls.
///
/// Unlike `futures::executor::block_on`, this introduces no `LocalPool`, so it
/// can host a future (`run_instance`) that itself enters iced's executor without
/// the "cannot execute `LocalPool` from within another executor" panic. The
/// non-off-thread path polls `run_instance` manually for the same reason.
#[cfg(feature = "off-thread-render")]
fn drive_to_completion<F: Future<Output = ()>>(future: F) {
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};

    struct ThreadWaker(std::thread::Thread);
    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = Box::pin(future);

    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(()) => break,
            Poll::Pending => std::thread::park(),
        }
    }
}

/// The program's future: its state, windows, surfaces and renderers.
///
/// Ended when the event loop starts exiting, while the display connection is
/// still open. Dropped after `run_app` returns, it would release GPU objects
/// (EGL tears down Wayland proxies) on a connection that is already closed.
struct ProgramFuture<F>(Option<std::pin::Pin<Box<F>>>);

impl<F: Future<Output = ()>> ProgramFuture<F> {
    fn new(future: F) -> Self {
        Self(Some(Box::pin(future)))
    }

    #[cfg_attr(feature = "off-thread-render", allow(dead_code))]
    fn poll(&mut self, context: &mut task::Context<'_>) -> task::Poll<()> {
        match self.0.as_mut() {
            Some(future) => future.as_mut().poll(context),
            None => task::Poll::Ready(()),
        }
    }

    fn end(&mut self) {
        self.0 = None;
    }
}

/// Runs a [`Program`] with the provided settings.
pub fn run<P>(program: P) -> Result<(), Error>
where
    P: Program + 'static,
    P::Theme: theme::Base,
    P::Message: program::message::MaybeDebug,
{
    use winit::event_loop::EventLoop;

    let boot_span = debug::boot();
    let settings = program.settings();
    let window_settings = program.window();

    // Before anything builds the text system, which reads it once.
    if !graphics::text::set_system_fonts(settings.system_fonts) {
        log::warn!("the text system was built before `system_fonts` could apply");
    }

    let mut event_loop = EventLoop::with_user_event();

    #[cfg(target_os = "android")]
    {
        use winit::platform::android::EventLoopBuilderExtAndroid;

        let app = android::take_app().expect("call `android::set_app` before running on Android");
        // The event loop keeps the app, and with it the activity's reference.
        #[cfg(feature = "a11y")]
        a11y::set_android_activity(app.activity_as_ptr());
        let _ = event_loop.with_android_app(app);
    }

    let event_loop = event_loop.build().expect("Create event loop");

    let graphics_settings = settings.clone().into();
    <P::Renderer as compositor::Default>::Compositor::prepare(graphics_settings);
    let display_handle = event_loop.owned_display_handle();

    let (proxy, worker) = Proxy::new(event_loop.create_proxy());

    #[cfg(feature = "debug")]
    {
        let proxy = proxy.clone();

        debug::on_hotpatch(move || {
            proxy.send_action(Action::Reload);
        });
    }

    // Kept until the loop ends, when dropping it removes the door's socket.
    #[cfg(all(feature = "automation", target_os = "linux"))]
    let _door = {
        let proxy = proxy.clone();
        let app_id = window_settings
            .as_ref()
            .map(|window| window.platform_specific.application_id.clone())
            .filter(|id| !id.is_empty())
            .or_else(|| settings.id.clone());

        automation::start_with(settings.automation.clone(), app_id.as_deref(), move || {
            proxy.send_action(Action::Tick);
        })
    };

    let mut runtime = {
        let executor = P::Executor::new().map_err(Error::ExecutorCreationFailed)?;
        executor.spawn(worker);

        Runtime::new(executor, proxy.clone())
    };

    let (program, task) =
        runtime.enter(|| debug::trace::with("boot", || program::Instance::new(program)));
    let mut first_window = None;

    let task = if let Some(window_settings) = window_settings {
        let mut task = Some(task);

        let (id, open) = runtime::window::open(window_settings);
        first_window = Some(id);

        open.then(move |_| task.take().unwrap_or_else(Task::none))
    } else {
        task
    };

    if let Some(stream) = runtime::task::into_stream(task) {
        runtime.run(stream);
    }

    runtime.track(subscription::into_recipes(
        runtime.enter(|| program.subscription().map(Action::Output)),
    ));

    let (event_sender, event_receiver) = mpsc::unbounded();
    let (control_sender, control_receiver) = mpsc::unbounded();
    let (system_theme_sender, system_theme_receiver) = oneshot::channel();

    // Default: the program future is driven inline on the main (platform) thread.
    #[cfg(not(feature = "off-thread-render"))]
    let instance = ProgramFuture::new(run_instance::<P>(
        program,
        runtime,
        proxy.clone(),
        event_receiver,
        control_sender,
        display_handle,
        first_window,
        graphics_settings,
        settings.fonts,
        system_theme_receiver,
    ));

    // Experimental: drive the program (update/view/layout/draw/present) on a
    // dedicated worker thread so the main thread does nothing but service the
    // winit/Wayland event loop. A slow frame can then no longer stall the socket
    // and get the client dropped by the compositor.
    //
    // The args are moved into the worker and owned exclusively by it for the rest
    // of the run; the main thread never touches them again. `AssertSend` lets us
    // move them across the spawn boundary without threading a `Send` bound
    // through the whole public API (experiment-grade; a production version would
    // use real `Send` bounds on `P`).
    #[cfg(feature = "off-thread-render")]
    let instance = {
        let worker_proxy = proxy.clone();
        let payload = AssertSend((
            program,
            runtime,
            worker_proxy,
            event_receiver,
            control_sender,
            display_handle,
            first_window,
            graphics_settings,
            settings.fonts,
            system_theme_receiver,
        ));

        let _ = std::thread::Builder::new()
            .name("iced-render".into())
            .spawn(move || {
                // Force the closure to capture `payload` whole (so its `Send`
                // wrapper applies) instead of disjointly capturing its !Send
                // fields, which edition-2021 closures would otherwise do.
                let payload = payload;
                let AssertSend((
                    program,
                    runtime,
                    proxy,
                    event_receiver,
                    control_sender,
                    display_handle,
                    first_window,
                    graphics_settings,
                    fonts,
                    system_theme_receiver,
                )) = payload;

                drive_to_completion(run_instance::<P>(
                    program,
                    runtime,
                    proxy,
                    event_receiver,
                    control_sender,
                    display_handle,
                    first_window,
                    graphics_settings,
                    fonts,
                    system_theme_receiver,
                ));
            })
            .expect("spawn iced render thread");

        // The main-thread Runner no longer drives a program future.
        ProgramFuture::new(std::future::pending::<()>())
    };

    let context = task::Context::from_waker(task::noop_waker_ref());

    struct Runner<Message: 'static, F> {
        // Off-thread mode never polls these: the worker drives the program
        // future.
        instance: ProgramFuture<F>,
        #[cfg_attr(feature = "off-thread-render", allow(dead_code))]
        context: task::Context<'static>,
        id: Option<String>,
        sender: mpsc::UnboundedSender<Event<Action<Message>>>,
        receiver: mpsc::UnboundedReceiver<Control>,
        error: Option<Error>,
        system_theme: Option<oneshot::Sender<theme::Mode>>,
        /// Whether the platform has a native window to draw into. Android has none
        /// before the first `resumed` and after `suspended`.
        resumed: bool,
        /// Window requests held until `resumed`.
        deferred: Vec<Control>,

        #[cfg(target_arch = "wasm32")]
        canvas: Option<web_sys::HtmlCanvasElement>,
    }

    let runner = Runner {
        instance,
        context,
        id: settings.id,
        sender: event_sender,
        receiver: control_receiver,
        error: None,
        system_theme: Some(system_theme_sender),
        resumed: !cfg!(target_os = "android"),
        deferred: Vec::new(),

        #[cfg(target_arch = "wasm32")]
        canvas: None,
    };

    boot_span.finish();

    impl<Message, F> winit::application::ApplicationHandler<Action<Message>> for Runner<Message, F>
    where
        F: Future<Output = ()>,
    {
        fn resumed(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
            if let Some(sender) = self.system_theme.take() {
                let _ = sender.send(
                    event_loop
                        .system_theme()
                        .map(conversion::theme_mode)
                        .unwrap_or_default(),
                );
            }

            self.resumed = true;
            self.process_event(
                event_loop,
                Event::EventLoopAwakened(winit::event::Event::Resumed),
            );
        }

        fn suspended(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
            self.process_event(
                event_loop,
                Event::EventLoopAwakened(winit::event::Event::Suspended),
            );

            if cfg!(target_os = "android") {
                self.resumed = false;
            }
        }

        fn new_events(
            &mut self,
            event_loop: &winit::event_loop::ActiveEventLoop,
            cause: winit::event::StartCause,
        ) {
            self.process_event(
                event_loop,
                Event::EventLoopAwakened(winit::event::Event::NewEvents(cause)),
            );
        }

        fn window_event(
            &mut self,
            event_loop: &winit::event_loop::ActiveEventLoop,
            window_id: winit::window::WindowId,
            event: winit::event::WindowEvent,
        ) {
            // What was typed at a popup before the window has the keyboard back comes first.
            if matches!(event, winit::event::WindowEvent::Focused(true)) {
                self.forward_popup_events(event_loop);
            }

            #[cfg(target_os = "windows")]
            let is_move_or_resize = matches!(
                event,
                winit::event::WindowEvent::Resized(_) | winit::event::WindowEvent::Moved(_)
            );

            self.process_event(
                event_loop,
                Event::EventLoopAwakened(winit::event::Event::WindowEvent { window_id, event }),
            );

            // TODO: Remove when unnecessary
            // On Windows, we emulate an `AboutToWait` event after every `Resized` event
            // since the event loop does not resume during resize interaction.
            // More details: https://github.com/rust-windowing/winit/issues/3272
            #[cfg(target_os = "windows")]
            {
                if is_move_or_resize {
                    self.process_event(
                        event_loop,
                        Event::EventLoopAwakened(winit::event::Event::AboutToWait),
                    );
                }
            }
        }

        fn device_event(
            &mut self,
            event_loop: &winit::event_loop::ActiveEventLoop,
            device_id: winit::event::DeviceId,
            event: winit::event::DeviceEvent,
        ) {
            // Only raw mouse motion, which a window holding the pointer lock hears.
            if matches!(event, winit::event::DeviceEvent::MouseMotion { .. }) {
                self.process_event(
                    event_loop,
                    Event::EventLoopAwakened(winit::event::Event::DeviceEvent { device_id, event }),
                );
            }
        }

        fn user_event(
            &mut self,
            event_loop: &winit::event_loop::ActiveEventLoop,
            action: Action<Message>,
        ) {
            self.process_event(
                event_loop,
                Event::EventLoopAwakened(winit::event::Event::UserEvent(action)),
            );
        }

        fn received_url(&mut self, event_loop: &winit::event_loop::ActiveEventLoop, url: String) {
            self.process_event(
                event_loop,
                Event::EventLoopAwakened(winit::event::Event::PlatformSpecific(
                    winit::event::PlatformSpecific::MacOS(winit::event::MacOS::ReceivedUrl(url)),
                )),
            );
        }

        fn exiting(&mut self, _event_loop: &winit::event_loop::ActiveEventLoop) {
            // A loop that stops on a connection error leaves the program
            // mid-flight; it must not outlive the connection.
            self.instance.end();
        }

        fn about_to_wait(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
            // Poll popup events from winit BEFORE processing AboutToWait,
            // so they're in the event channel when AboutToWait dispatches events.
            self.forward_popup_events(event_loop);

            self.process_event(
                event_loop,
                Event::EventLoopAwakened(winit::event::Event::AboutToWait),
            );

            // Off-thread mode: the worker emits `Control` requests (e.g. window
            // creation) asynchronously and cannot wake the winit loop directly,
            // so keep the main thread ticking to drain them promptly. (A
            // production version would wake via the event-loop proxy instead of
            // this small fixed-interval poll.)
            #[cfg(feature = "off-thread-render")]
            event_loop.set_control_flow(winit::event_loop::ControlFlow::WaitUntil(
                std::time::Instant::now() + std::time::Duration::from_millis(4),
            ));
        }
    }

    impl<Message, F> Runner<Message, F>
    where
        F: Future<Output = ()>,
    {
        fn forward_popup_events(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
            #[cfg(all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            ))]
            {
                use winit::platform::wayland::ActiveEventLoopExtWayland;

                for popup_event in event_loop.take_popup_events() {
                    match popup_event {
                        winit::platform::wayland::PopupEvent::Configure {
                            id,
                            width,
                            height,
                            x,
                            y,
                        } => {
                            // Get raw handles for the popup surface
                            if let Some((surface_ptr, display_ptr)) =
                                event_loop.popup_raw_handles(id)
                                && let Some(frames) = event_loop.popup_frames(id)
                            {
                                let _ = self.sender.unbounded_send(Event::PopupConfigured {
                                    winit_popup_id: id.0,
                                    width,
                                    height,
                                    offset: (x, y),
                                    surface_ptr,
                                    display_ptr,
                                    frames,
                                });
                            }
                        }
                        winit::platform::wayland::PopupEvent::Done { id } => {
                            let _ = self.sender.unbounded_send(Event::PopupClosed {
                                winit_popup_id: id.0,
                            });
                        }
                        winit::platform::wayland::PopupEvent::Shown { id } => {
                            let _ = self.sender.unbounded_send(Event::PopupShown {
                                winit_popup_id: id.0,
                            });
                        }
                        winit::platform::wayland::PopupEvent::PointerEnter { id, x, y } => {
                            let _ = self.sender.unbounded_send(Event::PopupPointerEvent {
                                winit_popup_id: id.0,
                                kind: PopupPointerEventKind::Enter { x, y },
                            });
                        }
                        winit::platform::wayland::PopupEvent::PointerLeave { id } => {
                            let _ = self.sender.unbounded_send(Event::PopupPointerEvent {
                                winit_popup_id: id.0,
                                kind: PopupPointerEventKind::Leave,
                            });
                        }
                        winit::platform::wayland::PopupEvent::PointerMotion { id, x, y } => {
                            let _ = self.sender.unbounded_send(Event::PopupPointerEvent {
                                winit_popup_id: id.0,
                                kind: PopupPointerEventKind::Motion { x, y },
                            });
                        }
                        winit::platform::wayland::PopupEvent::PointerButton {
                            id,
                            button,
                            pressed,
                        } => {
                            let _ = self.sender.unbounded_send(Event::PopupPointerEvent {
                                winit_popup_id: id.0,
                                kind: PopupPointerEventKind::Button { button, pressed },
                            });
                        }
                        winit::platform::wayland::PopupEvent::PointerWheel { id, delta, phase } => {
                            let _ = self.sender.unbounded_send(Event::PopupPointerEvent {
                                winit_popup_id: id.0,
                                kind: PopupPointerEventKind::Wheel(
                                    winit::event::WindowEvent::MouseWheel {
                                        device_id: winit::event::DeviceId::dummy(),
                                        delta,
                                        phase,
                                    },
                                ),
                            });
                        }
                        winit::platform::wayland::PopupEvent::Touch {
                            id,
                            finger,
                            phase,
                            x,
                            y,
                        } => {
                            let _ = self.sender.unbounded_send(Event::PopupPointerEvent {
                                winit_popup_id: id.0,
                                kind: PopupPointerEventKind::Touch(winit::event::Touch {
                                    device_id: winit::event::DeviceId::dummy(),
                                    phase,
                                    location: winit::dpi::PhysicalPosition::new(x, y),
                                    force: None,
                                    id: finger,
                                }),
                            });
                        }
                        winit::platform::wayland::PopupEvent::Window { id, event } => {
                            let _ = self.sender.unbounded_send(Event::PopupWindowEvent {
                                winit_popup_id: id.0,
                                event,
                            });
                        }
                    }
                }
            }
            #[cfg(not(all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            )))]
            let _ = event_loop;
        }

        fn next_control(&mut self) -> Option<Control> {
            if self.resumed && !self.deferred.is_empty() {
                return Some(self.deferred.remove(0));
            }

            self.receiver.try_recv().ok()
        }

        fn process_event(
            &mut self,
            event_loop: &winit::event_loop::ActiveEventLoop,
            event: Event<Action<Message>>,
        ) {
            if event_loop.exiting() {
                return;
            }

            self.sender.start_send(event).expect("Send event");

            loop {
                #[cfg(not(feature = "off-thread-render"))]
                let poll = self.instance.poll(&mut self.context);

                // Off-thread mode: the worker thread drives the program future, so
                // the main thread never polls it — it only pumps main-thread-only
                // control requests (window creation, control-flow, popups).
                #[cfg(feature = "off-thread-render")]
                let poll = task::Poll::<()>::Pending;

                match poll {
                    task::Poll::Pending => match self.next_control() {
                        Some(control) => match control {
                            control @ Control::CreateWindow { .. } if !self.resumed => {
                                self.deferred.push(control);
                            }
                            Control::ChangeFlow(flow) => {
                                event_loop.set_control_flow(merge_control_flow(
                                    event_loop.control_flow(),
                                    flow,
                                    Instant::now(),
                                ));
                            }
                            Control::CreateWindow {
                                id,
                                settings,
                                title,
                                scale_factor,
                                monitor,
                                on_open,
                            } => {
                                let exit_on_close_request = settings.exit_on_close_request;

                                let visible = settings.visible;

                                #[cfg(target_arch = "wasm32")]
                                let target = settings.platform_specific.target.clone();

                                let window_attributes = conversion::window_attributes(
                                    settings,
                                    &title,
                                    scale_factor,
                                    monitor.or(event_loop.primary_monitor()),
                                    self.id.clone(),
                                )
                                .with_visible(false);

                                #[cfg(target_arch = "wasm32")]
                                let window_attributes = {
                                    use winit::platform::web::WindowAttributesExtWebSys;
                                    window_attributes.with_canvas(self.canvas.take())
                                };

                                // The launcher's token tells the compositor where the app was
                                // asked for, such as the screen whose panel was clicked. Only the
                                // first window takes it, and children never inherit it.
                                #[cfg(all(
                                    any(feature = "x11", feature = "wayland"),
                                    any(
                                        target_os = "linux",
                                        target_os = "dragonfly",
                                        target_os = "freebsd",
                                        target_os = "netbsd",
                                        target_os = "openbsd",
                                    )
                                ))]
                                let window_attributes = {
                                    use winit::platform::startup_notify::{
                                        EventLoopExtStartupNotify,
                                        WindowAttributesExtStartupNotify,
                                        reset_activation_token_env,
                                    };
                                    match event_loop.read_token_from_env() {
                                        Some(token) => {
                                            reset_activation_token_env();
                                            window_attributes.with_activation_token(token)
                                        }
                                        None => window_attributes,
                                    }
                                };

                                log::info!(
                                    "Window attributes for id `{id:#?}`: {window_attributes:#?}"
                                );

                                // On macOS, the `position` in `WindowAttributes` represents the "inner"
                                // position of the window; while on other platforms it's the "outer" position.
                                // We fix the inconsistency on macOS by positioning the window after creation.
                                #[cfg(target_os = "macos")]
                                let mut window_attributes = window_attributes;

                                #[cfg(target_os = "macos")]
                                let position = window_attributes.position.take();

                                let window = debug::trace::with("create window", || {
                                    event_loop
                                        .create_window(window_attributes)
                                        .expect("Create window")
                                });

                                debug::trace::with("launch cover", || launch::cover(&window));

                                #[cfg(target_os = "macos")]
                                if let Some(position) = position {
                                    window.set_outer_position(position);
                                }

                                #[cfg(target_arch = "wasm32")]
                                {
                                    use winit::platform::web::WindowExtWebSys;

                                    let canvas = window.canvas().expect("Get window canvas");

                                    let _ = canvas.set_attribute(
                                        "style",
                                        "display: block; width: 100%; height: 100%",
                                    );

                                    let window = web_sys::window().unwrap();
                                    let document = window.document().unwrap();
                                    let body = document.body().unwrap();

                                    let target = target.and_then(|target| {
                                        body.query_selector(&format!("#{target}"))
                                            .ok()
                                            .unwrap_or(None)
                                    });

                                    match target {
                                        Some(node) => {
                                            let _ = node.replace_with_with_node_1(&canvas).expect(
                                                &format!("Could not replace #{}", node.id()),
                                            );
                                        }
                                        None => {
                                            let _ = body
                                                .append_child(&canvas)
                                                .expect("Append canvas to HTML body");
                                        }
                                    };
                                }

                                let window = Arc::new(window);

                                self.process_event(
                                    event_loop,
                                    Event::WindowCreated {
                                        id,
                                        window,
                                        exit_on_close_request,
                                        make_visible: visible,
                                        on_open,
                                    },
                                );
                            }
                            Control::Exit => {
                                self.process_event(event_loop, Event::Exit);
                                event_loop.exit();
                                break;
                            }
                            Control::Crash(error) => {
                                self.error = Some(error);
                                event_loop.exit();
                            }
                            #[cfg(all(
                                unix,
                                not(any(
                                    target_os = "macos",
                                    target_os = "ios",
                                    target_os = "android"
                                ))
                            ))]
                            Control::CreatePopup {
                                id,
                                parent,
                                root_winit_id,
                                size,
                                anchor_rect,
                                anchor,
                                gravity,
                                offset,
                                constraint_adjustment,
                                grab,
                                blur,
                                blur_style,
                                shadow,
                                corner_radius,
                                window_geometry,
                                tooltip_offset,
                                tooltip_anchor,
                                tooltip_delay_ms,
                            } => {
                                use winit::platform::wayland::ActiveEventLoopExtWayland;
                                use winit::platform::wayland::{
                                    PopupAnchor, PopupBlurStyle, PopupGravity,
                                    PopupId as WinitPopupId, PopupSettings as WinitPopupSettings,
                                };

                                let settings = WinitPopupSettings {
                                    parent_id: root_winit_id,
                                    size,
                                    anchor_rect,
                                    anchor: PopupAnchor::from(anchor),
                                    gravity: PopupGravity::from(gravity),
                                    offset,
                                    constraint_adjustment,
                                    grab,
                                    blur,
                                    blur_style: PopupBlurStyle {
                                        radius: blur_style.radius,
                                        saturation: blur_style.saturation,
                                        tint: blur_style.tint,
                                        border: blur_style.border,
                                    },
                                    shadow,
                                    corner_radius,
                                    window_geometry,
                                    tooltip_offset,
                                    tooltip_anchor,
                                    tooltip_delay_ms,
                                };

                                // The popup manager's key is the winit popup id.
                                let created = match parent.popup {
                                    None => event_loop.create_popup(settings),
                                    Some(parent_popup) => event_loop
                                        .create_child_popup(WinitPopupId(parent_popup.0), settings),
                                };

                                if let Some(winit_popup_id) = created {
                                    // Send event to run_instance to track the popup
                                    let _ = self.sender.unbounded_send(Event::PopupCreated {
                                        iced_id: id,
                                        winit_popup_id: winit_popup_id.0,
                                        parent,
                                        size,
                                    });
                                } else {
                                    tracing::warn!(
                                        "Failed to create xdg_popup for window {:?}",
                                        id
                                    );
                                    let _ = self
                                        .sender
                                        .unbounded_send(Event::PopupCreateFailed { iced_id: id });
                                }
                            }
                            #[cfg(all(
                                unix,
                                not(any(
                                    target_os = "macos",
                                    target_os = "ios",
                                    target_os = "android"
                                ))
                            ))]
                            Control::DestroyPopup { winit_popup_id } => {
                                use winit::platform::wayland::ActiveEventLoopExtWayland;
                                use winit::platform::wayland::PopupId as WinitPopupId;

                                let popup_id = WinitPopupId(winit_popup_id);
                                let _ = event_loop.destroy_popup(popup_id);
                            }
                            #[cfg(all(
                                unix,
                                not(any(
                                    target_os = "macos",
                                    target_os = "ios",
                                    target_os = "android"
                                ))
                            ))]
                            Control::ResizePopup {
                                winit_popup_id,
                                width,
                                height,
                            } => {
                                use winit::platform::wayland::ActiveEventLoopExtWayland;
                                use winit::platform::wayland::PopupId as WinitPopupId;

                                let popup_id = WinitPopupId(winit_popup_id);
                                let _ = event_loop.resize_popup(popup_id, width, height);
                            }
                            Control::SetAutomaticWindowTabbing(_enabled) => {
                                #[cfg(target_os = "macos")]
                                {
                                    use winit::platform::macos::ActiveEventLoopExtMacOS;
                                    event_loop.set_allows_automatic_window_tabbing(_enabled);
                                }
                            }
                        },
                        _ => {
                            break;
                        }
                    },
                    task::Poll::Ready(_) => {
                        event_loop.exit();
                        break;
                    }
                };
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut runner = runner;
        let _ = event_loop.run_app(&mut runner);

        runner.error.map(Err).unwrap_or(Ok(()))
    }

    #[cfg(target_arch = "wasm32")]
    {
        use winit::platform::web::EventLoopExtWebSys;
        let _ = event_loop.spawn_app(runner);

        Ok(())
    }
}

/// Kind of pointer event on a popup surface.
#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
#[derive(Debug)]
enum PopupPointerEventKind {
    Enter {
        x: f64,
        y: f64,
    },
    Leave,
    Motion {
        x: f64,
        y: f64,
    },
    Button {
        button: u32,
        pressed: bool,
    },
    /// The `MouseWheel` a window would get, in logical pixels.
    Wheel(winit::event::WindowEvent),
    Touch(winit::event::Touch),
}

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
impl PopupPointerEventKind {
    /// The events a window would get for it.
    fn events(&self) -> impl Iterator<Item = core::Event> + use<> {
        use core::Event::Mouse;
        use core::mouse::{Button, Event};

        let entered = matches!(self, Self::Enter { .. }).then_some(Mouse(Event::CursorEntered));
        let event = match *self {
            Self::Enter { x, y } | Self::Motion { x, y } => Some(Mouse(Event::CursorMoved {
                position: core::Point::new(x as f32, y as f32),
            })),
            Self::Leave => Some(Mouse(Event::CursorLeft)),
            Self::Button { button, pressed } => {
                // Convert Linux evdev button codes to iced mouse button
                let button = match button {
                    0x110 => Button::Left,
                    0x111 => Button::Right,
                    0x112 => Button::Middle,
                    0x113 | 0x116 => Button::Back,
                    0x114 | 0x115 => Button::Forward,
                    other => Button::Other(other as u16),
                };
                Some(Mouse(if pressed {
                    Event::ButtonPressed(button)
                } else {
                    Event::ButtonReleased(button)
                }))
            }
            Self::Wheel(ref wheel) => {
                let modifiers = winit::keyboard::ModifiersState::empty();
                conversion::window_event(wheel.clone(), 1.0, modifiers)
            }
            // Its place is in logical pixels already.
            Self::Touch(touch) => Some(core::Event::Touch(conversion::touch_event(touch, 1.0))),
        };

        entered.into_iter().chain(event)
    }
}

#[derive(Debug)]
#[allow(clippy::enum_variant_names)]
enum Event<Message: 'static> {
    WindowCreated {
        id: window::Id,
        window: Arc<winit::window::Window>,
        exit_on_close_request: bool,
        make_visible: bool,
        on_open: oneshot::Sender<window::Id>,
    },
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    PopupCreated {
        iced_id: window::Id,
        winit_popup_id: u64,
        parent: popup::PopupParent,
        size: (u32, u32),
    },
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    PopupCreateFailed {
        iced_id: window::Id,
    },
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    PopupConfigured {
        winit_popup_id: u64,
        width: u32,
        height: u32,
        offset: (i32, i32),
        surface_ptr: std::ptr::NonNull<std::ffi::c_void>,
        display_ptr: std::ptr::NonNull<std::ffi::c_void>,
        frames: winit::platform::wayland::PopupFrames,
    },
    /// The compositor showed the last frame of a popup whose next one waited for that.
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    PopupShown {
        winit_popup_id: u64,
    },
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    PopupClosed {
        winit_popup_id: u64,
    },
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    PopupPointerEvent {
        winit_popup_id: u64,
        kind: PopupPointerEventKind,
    },
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    PopupWindowEvent {
        winit_popup_id: u64,
        event: winit::event::WindowEvent,
    },
    EventLoopAwakened(winit::event::Event<Message>),
    Exit,
}

#[derive(Debug)]
enum Control {
    ChangeFlow(winit::event_loop::ControlFlow),
    Exit,
    Crash(Error),
    CreateWindow {
        id: window::Id,
        settings: window::Settings,
        title: String,
        monitor: Option<winit::monitor::MonitorHandle>,
        on_open: oneshot::Sender<window::Id>,
        scale_factor: f32,
    },
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    CreatePopup {
        id: window::Id,
        parent: popup::PopupParent,
        /// Winit keys pointer and cursor handling on the root toplevel, even for nested popups.
        root_winit_id: winit::window::WindowId,
        size: (u32, u32),
        anchor_rect: (i32, i32, i32, i32),
        anchor: u32,
        gravity: u32,
        offset: (i32, i32),
        constraint_adjustment: u32,
        grab: bool,
        blur: bool,
        blur_style: crate::runtime::platform_specific::wayland::popup::BlurStyle,
        shadow: bool,
        corner_radius: Option<u32>,
        window_geometry: Option<(i32, i32, i32, i32)>,
        tooltip_offset: Option<(i32, i32)>,
        tooltip_anchor: Option<u32>,
        tooltip_delay_ms: Option<u32>,
    },
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    DestroyPopup {
        /// The winit popup ID to destroy.
        winit_popup_id: u64,
    },
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    ResizePopup {
        winit_popup_id: u64,
        width: u32,
        height: u32,
    },
    SetAutomaticWindowTabbing(bool),
}

/// Draws `ui` in the size `window` has now without the GPU, for the picture iOS takes of an app in
/// the background (see `window::still`).
#[cfg(target_os = "ios")]
fn draw_still<'a, P, C>(
    window: &mut window::Window<P, C>,
    ui: UserInterface<'a, P::Message, P::Theme, P::Renderer>,
    settings: graphics::Settings,
    messages: &mut Vec<P::Message>,
) -> UserInterface<'a, P::Message, P::Theme, P::Renderer>
where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    use crate::core::renderer::Headless;
    use crate::futures::futures::FutureExt;

    let start = Instant::now();
    let software = <P::Renderer as Headless>::new(
        settings.default_font,
        settings.default_text_size,
        Some("tiny-skia"),
    );
    // Without the software renderer the last frame stays, in its own shape.
    let Some(mut renderer) = software.now_or_never().flatten() else {
        return ui;
    };
    #[cfg(feature = "hinting")]
    core::Renderer::hint(&mut renderer, window.state.scale_factor());

    let mut ui = ui.relayout(window.state.logical_size(), &mut renderer);
    let cursor = window.state.cursor();
    let redraw = core::Event::Window(window::Event::RedrawRequested(window.frame_time()));
    let _ = ui.update(slice::from_ref(&redraw), cursor, &mut renderer, messages);

    window.frames.begin(window.state.theme());
    ui.draw(
        &mut renderer,
        window.state.theme(),
        &renderer::Style {
            text_color: window.state.text_color(),
        },
        cursor,
    );
    let _ = core::animation::transition::take_frame_request();

    let size = window.state.physical_size();
    let pixels = renderer.screenshot(
        size,
        window.state.scale_factor(),
        window.state.background_color(),
    );
    window.set_still(&pixels);
    log::info!(
        "A still of {}x{} for the app switcher took {:?}",
        size.width,
        size.height,
        start.elapsed()
    );

    ui
}

async fn run_instance<P>(
    mut program: program::Instance<P>,
    mut runtime: Runtime<P::Executor, Proxy<P::Message>, Action<P::Message>>,
    mut proxy: Proxy<P::Message>,
    mut event_receiver: mpsc::UnboundedReceiver<Event<Action<P::Message>>>,
    mut control_sender: mpsc::UnboundedSender<Control>,
    display_handle: winit::event_loop::OwnedDisplayHandle,
    first_window: Option<window::Id>,
    graphics_settings: graphics::Settings,
    default_fonts: Vec<Cow<'static, [u8]>>,
    mut _system_theme: oneshot::Receiver<theme::Mode>,
) where
    P: Program + 'static,
    P::Theme: theme::Base,
    P::Message: program::message::MaybeDebug,
{
    #[cfg(feature = "hinting")]
    use crate::core::Renderer as _;
    use winit::event;
    use winit::event_loop::ControlFlow;

    // Every draw of a window or popup is between `Frames::begin` and `take_frame_request`.
    core::animation::transition::enable(true);

    let is_daemon = first_window.is_none();
    let mut window_manager = WindowManager::new();
    let mut is_window_opening = !is_daemon;

    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    let mut popup_manager: popup::PopupManager<
        P,
        <P::Renderer as compositor::Default>::Compositor,
    > = popup::PopupManager::new();

    // Track cursor position per popup for event dispatch
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    let mut popup_pointers: FxHashMap<window::Id, popup::Pointer> = FxHashMap::default();

    let mut scroll_tracker = scroll::Tracker::default();
    let mut compositor = None;
    // How many compositors lost their device, so one that keeps losing it ends the app.
    #[cfg(target_os = "android")]
    let mut lost_devices = 0_u32;
    let mut events = Vec::new();
    let mut messages = Vec::new();
    let mut actions = 0;

    let mut ui_caches = FxHashMap::default();
    let mut user_interfaces = ManuallyDrop::new(FxHashMap::default());
    let mut clipboard = Clipboard::new();

    let mut pending_announcements: Vec<String> = Vec::new();
    #[cfg(feature = "a11y")]
    let mut a11y_tree_dirty = true;
    #[cfg(feature = "a11y")]
    let mut a11y_focus = a11y::Focus::default();
    #[cfg(feature = "a11y")]
    let mut a11y_spoken = a11y::Spoken::default();

    #[cfg(all(feature = "linux-theme-detection", target_os = "linux"))]
    let mut system_theme = {
        let to_mode = |color_scheme| match color_scheme {
            mundy::ColorScheme::NoPreference => theme::Mode::None,
            mundy::ColorScheme::Light => theme::Mode::Light,
            mundy::ColorScheme::Dark => theme::Mode::Dark,
        };

        runtime.run(
            mundy::Preferences::stream(mundy::Interest::ColorScheme)
                .map(move |preferences| {
                    Action::System(system::Action::NotifyTheme(to_mode(
                        preferences.color_scheme,
                    )))
                })
                .boxed(),
        );

        runtime
            .enter(|| {
                mundy::Preferences::once_blocking(
                    mundy::Interest::ColorScheme,
                    core::time::Duration::from_millis(200),
                )
            })
            .map(|preferences| to_mode(preferences.color_scheme))
            .unwrap_or_default()
    };

    #[cfg(not(all(feature = "linux-theme-detection", target_os = "linux")))]
    let mut system_theme = _system_theme.try_recv().ok().flatten().unwrap_or_default();

    log::info!("System theme: {system_theme:?}");

    // Loaded before any window, so the first layout can start before the compositor exists.
    {
        let _section = debug::trace::section("default fonts");
        let mut font_system = graphics::text::font_system()
            .write()
            .expect("Write to font system");

        for font in default_fonts {
            font_system.load_font(font);
        }
    }

    // Where the platform knows the first window's size and safe area before the window exists
    // (Android), the program hears the safe area and lays out while the activity still starts.
    let early_window = first_window.zip(platform::first_window_metrics());
    let mut early_renderer = early_window.and_then(|_| {
        <P::Renderer as compositor::Default>::Compositor::layout_renderer(graphics_settings)
    });
    let mut early_interface = None;
    let mut early_cache = None;
    let mut early_safe_area = None;

    if let Some((id, metrics)) = early_window
        && early_renderer.is_some()
    {
        let scale_factor = metrics.scale_factor as f32 * program.scale_factor(id);
        let safe_area = metrics.safe_area(scale_factor);

        // The program learns the window's size before its first view, as it does once the
        // window exists, so the first layout is the one at the size it has.
        runtime.broadcast(subscription::Event::Interaction {
            window: id,
            event: core::Event::Window(window::Event::Opened {
                position: None,
                size: Size::new(
                    metrics.width as f32 / scale_factor,
                    metrics.height as f32 / scale_factor,
                ),
            }),
            status: core::event::Status::Ignored,
        });

        if safe_area != core::Padding::ZERO {
            runtime.broadcast(subscription::Event::Interaction {
                window: id,
                event: core::Event::Window(window::Event::SafeAreaChanged(safe_area)),
                status: core::event::Status::Ignored,
            });
        }

        early_safe_area = Some(safe_area);
        early_cache = Some(user_interface::Cache::default());
    }

    'next_event: loop {
        // Empty the queue if possible
        let event = if let Ok(event) = event_receiver.try_recv() {
            Some(event)
        } else {
            event_receiver.next().await
        };

        let Some(event) = event else {
            break;
        };

        match event {
            Event::WindowCreated {
                id,
                window,
                exit_on_close_request,
                make_visible,
                on_open,
            } => {
                // The first window's interface is laid out before the compositor exists, while
                // a device started by `Compositor::prepare` is still setting up.
                if compositor.is_none() {
                    // Its surface is made and configured on a thread meanwhile.
                    {
                        let size = window.inner_size();

                        <P::Renderer as compositor::Default>::Compositor::prepare_surface(
                            window.clone(),
                            size.width,
                            size.height,
                        );
                    }

                    if early_interface.is_some() {
                        // Laid out before the window existed.
                    } else if let Some(mut renderer) =
                        <P::Renderer as compositor::Default>::Compositor::layout_renderer(
                            graphics_settings,
                        )
                    {
                        let physical_size = window.inner_size();
                        let viewport = graphics::Viewport::with_physical_size(
                            Size::new(physical_size.width, physical_size.height),
                            window.scale_factor() as f32 * program.scale_factor(id),
                        );

                        #[cfg(feature = "hinting")]
                        renderer.hint(viewport.scale_factor());

                        early_interface = Some(build_user_interface(
                            &program,
                            user_interface::Cache::default(),
                            &mut renderer,
                            viewport.logical_size(),
                            id,
                        ));
                    }

                    let (compositor_sender, compositor_receiver) = oneshot::channel();

                    let create_compositor = {
                        let window = window.clone();
                        let display_handle = display_handle.clone();
                        let proxy = proxy.clone();

                        async move {
                            let shell = Shell::new(proxy.clone());

                            let compositor = {
                                let _section = debug::trace::section("create compositor");

                                <P::Renderer as compositor::Default>::Compositor::new(
                                    graphics_settings,
                                    display_handle,
                                    window,
                                    shell,
                                )
                                .await
                            };

                            compositor_sender
                                .send(compositor)
                                .ok()
                                .expect("Send compositor");

                            // HACK! Send a proxy event on completion to trigger
                            // a runtime re-poll
                            // TODO: Send compositor through proxy (?)
                            {
                                let (sender, _receiver) = oneshot::channel();

                                proxy.send_action(Action::Window(
                                    runtime::window::Action::GetLatest(sender),
                                ));
                            }
                        }
                    };

                    #[cfg(target_arch = "wasm32")]
                    wasm_bindgen_futures::spawn_local(create_compositor);

                    #[cfg(not(target_arch = "wasm32"))]
                    runtime.block_on(create_compositor);

                    match compositor_receiver.await.expect("Wait for compositor") {
                        Ok(new_compositor) => {
                            compositor = Some(new_compositor);
                        }
                        Err(error) => {
                            let _ = control_sender.start_send(Control::Crash(error.into()));
                            continue;
                        }
                    }
                }

                let window_theme = window
                    .theme()
                    .map(conversion::theme_mode)
                    .unwrap_or_default();

                if system_theme != window_theme {
                    system_theme = window_theme;

                    runtime.broadcast(subscription::Event::SystemThemeChanged(window_theme));
                }

                let is_first = window_manager.is_empty();
                let window = window_manager.insert(
                    id,
                    window,
                    &program,
                    compositor.as_mut().expect("Compositor must be initialized"),
                    exit_on_close_request,
                    system_theme,
                );

                // The program already heard this safe area before the window existed.
                if let Some(safe_area) = early_safe_area.take() {
                    window.safe_area = safe_area;
                }
                early_renderer = None;
                early_cache = None;

                #[cfg(feature = "a11y")]
                {
                    let wake = std::sync::Mutex::new(proxy.clone());
                    window.adapter = Some(a11y::Adapter::for_window(
                        id,
                        window.state.title(),
                        Arc::new(move || {
                            if let Ok(proxy) = wake.lock() {
                                proxy.send_action(Action::Tick);
                            }
                        }),
                        window.raw.as_ref(),
                    ));
                    a11y_focus.window_opened();
                    a11y_tree_dirty = true;
                }

                window
                    .raw
                    .set_theme(conversion::window_theme(window.state.theme_mode()));

                debug::theme_changed(|| {
                    if is_first {
                        theme::Base::palette(window.state.theme())
                    } else {
                        None
                    }
                });

                let logical_size = window.state.logical_size();

                #[cfg(feature = "hinting")]
                window.renderer.hint(window.state.scale_factor());

                // Laying out again with the window's renderer keeps the shaped text, so it
                // costs little next to the first layout.
                let user_interface = match early_interface.take() {
                    Some(interface) => interface.relayout(logical_size, &mut window.renderer),
                    None => build_user_interface(
                        &program,
                        user_interface::Cache::default(),
                        &mut window.renderer,
                        logical_size,
                        id,
                    ),
                };

                let _ = user_interfaces.insert(id, user_interface);
                let _ = ui_caches.insert(id, user_interface::Cache::default());

                if make_visible {
                    window.raw.set_visible(true);
                }

                events.push((
                    id,
                    core::Event::Window(window::Event::Opened {
                        position: window.position(),
                        size: window.logical_size(),
                    }),
                ));

                if let Some(safe_area) = window.update_safe_area() {
                    events.push((
                        id,
                        core::Event::Window(window::Event::SafeAreaChanged(safe_area)),
                    ));
                }

                let _ = on_open.send(id);
                is_window_opening = false;
            }
            #[cfg(all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            ))]
            Event::PopupCreated {
                iced_id,
                winit_popup_id,
                parent,
                size,
            } => {
                // Get scale factor from the root window
                let scale_factor = window_manager
                    .get(parent.root_window)
                    .map(|w| w.state.scale_factor())
                    .unwrap_or(1.0);

                // Store the popup in our popup manager (not yet configured)
                popup_manager.insert(
                    popup::PopupId(winit_popup_id),
                    iced_id,
                    parent,
                    Size::new(size.0, size.1),
                    scale_factor,
                );

                is_window_opening = false;
            }
            #[cfg(all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            ))]
            Event::PopupConfigured {
                winit_popup_id,
                width,
                height,
                offset,
                surface_ptr,
                display_ptr,
                frames,
            } => {
                // Create PopupSurface wrapper for compositor
                let popup_surface = popup::PopupSurface::new(surface_ptr, display_ptr);

                // Configure the popup with the compositor surface
                if let Some(comp) = compositor.as_mut() {
                    let popup_id = popup::PopupId(winit_popup_id);

                    let _ = popup_manager.configure(
                        popup_id,
                        winit_popup_id,
                        width,
                        height,
                        offset,
                        popup_surface,
                        frames,
                        comp,
                    );

                    // Request a redraw on the root window so the popup
                    // gets rendered on the next frame.
                    if let Some(popup) = popup_manager.get(popup_id) {
                        let root_window = popup.root_window;
                        if let Some(root) = window_manager.get_mut(root_window) {
                            root.request_frame("popup");
                        }
                    }
                }
            }
            #[cfg(all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            ))]
            Event::PopupCreateFailed { iced_id } => {
                popup_manager.creation_failed(iced_id);
            }
            #[cfg(all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            ))]
            Event::PopupShown { winit_popup_id } => {
                if let Some(popup) = popup_manager.get(popup::PopupId(winit_popup_id))
                    && let Some(root) = window_manager.get_mut(popup.root_window)
                {
                    root.request_frame("popup shown");
                }
            }
            #[cfg(all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            ))]
            Event::PopupClosed { winit_popup_id } => {
                // Remove from popup manager and notify the application
                if let Some(removed) = popup_manager.remove(popup::PopupId(winit_popup_id)) {
                    let iced_id = removed.iced_id;
                    let _ = ui_caches.remove(&iced_id);
                    let _ = user_interfaces.remove(&iced_id);
                    let _ = popup_pointers.remove(&iced_id);
                    events.push((iced_id, core::Event::Window(core::window::Event::Closed)));
                }
                // A watch on the door looks again: what it follows may have gone.
                #[cfg(all(feature = "automation", target_os = "linux"))]
                automation::presented();
            }
            #[cfg(all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            ))]
            Event::PopupPointerEvent {
                winit_popup_id,
                kind,
            } => {
                if let Some(popup) = popup_manager.find_by_winit_id(winit_popup_id) {
                    let iced_id = popup.iced_id;
                    let root_window = popup.root_window;

                    let mut with_scroll = match &kind {
                        PopupPointerEventKind::Wheel(wheel) => {
                            Some(scroll_tracker.around(iced_id, wheel))
                        }
                        _ => None,
                    };
                    let pointer = popup_pointers.entry(iced_id).or_default();
                    for event in kind.events() {
                        pointer.update(&event);
                        match with_scroll.take() {
                            Some(with_scroll) => events.extend(with_scroll(Some(event))),
                            None => events.push((iced_id, event)),
                        }
                    }

                    // Request redraw on the root window to trigger popup rendering
                    if let Some((_id, window)) =
                        window_manager.iter_mut().find(|(id, _)| *id == root_window)
                    {
                        window.request_frame("popup");
                    }
                }
            }
            #[cfg(all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            ))]
            Event::PopupWindowEvent {
                winit_popup_id,
                event,
            } => {
                // Dropped unless the popup opted in with `popup::keyboard_input`.
                if let Some(popup) =
                    popup_manager.keyboard_popup_mut(popup::PopupId(winit_popup_id))
                {
                    popup.track_keyboard(&event);
                    let (iced_id, root_window) = (popup.iced_id, popup.root_window);

                    #[cfg(feature = "a11y")]
                    if let winit::event::WindowEvent::Focused(focused) = &event {
                        a11y_focus.popup_keyboard(root_window, *focused);
                    }

                    let with_scroll = scroll_tracker.around(iced_id, &event);
                    let event = match window_manager.get_mut(root_window) {
                        Some(root) => {
                            conversion::scale_dnd(event, root.state.application_scale_factor())
                        }
                        None => event,
                    };

                    events.extend(with_scroll(conversion::window_event(
                        event,
                        popup.scale_factor,
                        popup.modifiers,
                    )));

                    if let Some(root) = window_manager.get_mut(root_window) {
                        root.request_frame("popup");
                    }
                } else if let Some((window_id, modifiers)) =
                    popup_manager.window_after(popup::PopupId(winit_popup_id), &event)
                    && let Some(window) = window_manager.get_mut(window_id)
                {
                    let scale_factor = window.state.scale_factor();
                    let event = conversion::window_event(event, scale_factor, modifiers);
                    events.extend(event.map(|event| (window_id, event)));
                    window.request_frame("popup");
                }
            }
            Event::EventLoopAwakened(event) => {
                match event {
                    event::Event::NewEvents(event::StartCause::Init) => {
                        for (_id, window) in window_manager.iter_mut() {
                            window.request_frame("init");
                        }
                    }
                    // iOS keeps the layer across suspend and only forbids drawing in
                    // the background, which `Occluded` reports; a new surface there
                    // would stack another Metal layer on the old one.
                    event::Event::Suspended if cfg!(target_os = "android") => {
                        for (_id, window) in window_manager.iter_mut() {
                            window.surface = None;
                        }
                    }
                    event::Event::Resumed => {
                        let Some(compositor) = compositor.as_mut() else {
                            continue;
                        };

                        for (_id, window) in window_manager.iter_mut() {
                            if window.surface.is_none() {
                                let size = window.state.physical_size();

                                window.surface = Some(window::create_surface(
                                    compositor,
                                    &window.raw,
                                    size.width,
                                    size.height,
                                ));
                                window.surface_version = window.state.surface_version();
                                window.request_frame("surface resize");
                            }
                        }
                    }
                    event::Event::NewEvents(event::StartCause::ResumeTimeReached { .. }) => {
                        let now = Instant::now();

                        for (_id, window) in window_manager.iter_mut() {
                            if let Some(redraw_at) = window.redraw_at
                                && redraw_at <= now
                            {
                                window.request_frame("timer");
                                window.redraw_at = None;
                            }
                        }

                        if let Some(redraw_at) = window_manager.redraw_at() {
                            let _ = control_sender
                                .start_send(Control::ChangeFlow(ControlFlow::WaitUntil(redraw_at)));
                        } else {
                            let _ =
                                control_sender.start_send(Control::ChangeFlow(ControlFlow::Wait));
                        }
                    }
                    event::Event::PlatformSpecific(event::PlatformSpecific::MacOS(
                        event::MacOS::ReceivedUrl(url),
                    )) => {
                        runtime.broadcast(subscription::Event::PlatformSpecific(
                            subscription::PlatformSpecific::MacOS(
                                subscription::MacOS::ReceivedUrl(url),
                            ),
                        ));
                    }
                    event::Event::UserEvent(action) => {
                        run_action(
                            action,
                            &program,
                            &mut runtime,
                            &mut compositor,
                            &mut events,
                            &mut messages,
                            &mut clipboard,
                            &mut control_sender,
                            &mut user_interfaces,
                            &mut window_manager,
                            &mut ui_caches,
                            &mut is_window_opening,
                            &mut system_theme,
                            #[cfg(all(
                                unix,
                                not(any(
                                    target_os = "macos",
                                    target_os = "ios",
                                    target_os = "android"
                                ))
                            ))]
                            &mut popup_manager,
                            &mut pending_announcements,
                        );
                        actions += 1;
                    }
                    event::Event::WindowEvent {
                        window_id: id,
                        event: event::WindowEvent::RedrawRequested,
                        ..
                    } => {
                        let _frame = debug::trace::frame::section("frame");
                        // Android does not start an app that exits again, so the app draws on
                        // with a new device. Elsewhere the device's loss exits for the session
                        // to restart the app.
                        #[cfg(target_os = "android")]
                        if compositor.as_ref().is_some_and(Compositor::is_lost) {
                            let lost = compositor.take();

                            lost_devices += 1;

                            let replaced = if lost_devices > 3 {
                                Err(graphics::Error::BackendError(String::from(
                                    "the GPU device keeps getting lost",
                                )))
                            } else {
                                replace_lost_compositor(
                                    lost,
                                    &mut window_manager,
                                    &mut runtime,
                                    graphics_settings,
                                    &display_handle,
                                    &proxy,
                                )
                            };

                            match replaced {
                                Ok(new_compositor) => compositor = Some(new_compositor),
                                Err(error) => {
                                    let _ = control_sender.start_send(Control::Crash(error.into()));
                                    continue;
                                }
                            }
                        }

                        let Some(mut current_compositor) = compositor.as_mut() else {
                            continue;
                        };

                        let Some((id, mut window)) = window_manager.get_mut_alias(id) else {
                            continue;
                        };

                        if window.surface.is_none() || cfg!(target_os = "ios") && window.occluded {
                            continue;
                        }

                        #[cfg(all(feature = "automation", target_os = "linux"))]
                        {
                            window.redraw_requested_at = None;
                        }

                        let physical_size = window.state.physical_size();
                        let mut logical_size = window.state.logical_size();

                        if physical_size.width == 0 || physical_size.height == 0 {
                            continue;
                        }

                        let frame_start = Instant::now();

                        // Test hook: simulate a heavy/slow frame on the render
                        // thread. With `off-thread-render` this sleep is on the
                        // worker, so the main thread must stay responsive and the
                        // Wayland connection must survive. Set ICED_SLOW_DRAW_MS.
                        #[cfg(feature = "off-thread-render")]
                        if let Some(ms) = std::env::var("ICED_SLOW_DRAW_MS")
                            .ok()
                            .and_then(|s| s.parse::<u64>().ok())
                            .filter(|ms| *ms > 0)
                        {
                            eprintln!(
                                "[slow-draw] sleeping {ms}ms on thread {:?} — main thread must stay alive",
                                std::thread::current().name()
                            );
                            std::thread::sleep(std::time::Duration::from_millis(ms));
                        }

                        // Window was resized between redraws
                        if window.surface_version != window.state.surface_version() {
                            #[cfg(feature = "hinting")]
                            window.renderer.hint(window.state.scale_factor());

                            let ui = user_interfaces.remove(&id).expect("Remove user interface");

                            let layout_span = debug::layout(id);
                            let _ = user_interfaces
                                .insert(id, ui.relayout(logical_size, &mut window.renderer));
                            layout_span.finish();

                            // Wrap in catch_unwind to handle Wayland broken pipe
                            // errors (EPIPE / os error 32) during rapid resize or
                            // maximize/unmaximize transitions (e.g. F11).
                            let configure_result =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    if let Some(surface) = window.surface.as_mut() {
                                        current_compositor.configure_surface(
                                            surface,
                                            physical_size.width,
                                            physical_size.height,
                                        );
                                    }
                                }));

                            if let Err(e) = configure_result {
                                let msg = if let Some(s) = e.downcast_ref::<String>() {
                                    s.as_str()
                                } else if let Some(s) = e.downcast_ref::<&str>() {
                                    s
                                } else {
                                    "unknown panic"
                                };
                                log::error!(
                                    "Surface configure failed during resize: {msg}. Will retry next frame."
                                );
                                window.request_frame("surface retry");
                                continue;
                            }

                            window.surface_version = window.state.surface_version();
                            window.surface_errors.reset_outdated();
                        }

                        let redraw_event = core::Event::Window(window::Event::RedrawRequested(
                            window.frame_time(),
                        ));

                        let cursor = window.state.cursor();

                        let mut interface =
                            user_interfaces.get_mut(&id).expect("Get user interface");

                        let interact_span = debug::interact(id);
                        let mut redraw_count = 0;
                        // Accumulate clipboard/DnD requests across redraw loop
                        // iterations so they aren't silently dropped when the
                        // loop continues past an iteration that produced them.
                        let mut accumulated_clipboard = core::Clipboard::new();

                        let state = loop {
                            let message_count = messages.len();
                            let (state, _) = interface.update(
                                slice::from_ref(&redraw_event),
                                cursor,
                                &mut window.renderer,
                                &mut messages,
                            );

                            // A pass that produced no messages is final. Any layout
                            // it invalidated was already recomputed inside `update`
                            // (the shell relayouts before returning), so the tree is
                            // ready to draw; a widget animating its size re-requests
                            // the next frame itself. Only new messages justify another
                            // pass: the program update may swap the view, and the new
                            // tree must handle this redraw before it is drawn. Looping
                            // on `has_layout_changed` alone made every frame of a size
                            // tween cost three updates and three relayouts.
                            if message_count == messages.len() {
                                break state;
                            }

                            // Messages published to be handled after the draw: the tree as
                            // it stands draws this frame, and the update that follows the
                            // redraw handles them, so a costly one does not make it late.
                            if redraw_count == 0
                                && message_count == 0
                                && !interface.needs_update_before_draw()
                                && matches!(state, user_interface::State::Updated { .. })
                            {
                                break state;
                            }

                            // Before continuing the loop, preserve any clipboard
                            // requests from this iteration.
                            match &state {
                                user_interface::State::Updated { clipboard: cb, .. }
                                | user_interface::State::Outdated { clipboard: cb, .. } => {
                                    if !cb.dnd_requests.is_empty() {
                                        tracing::trace!(
                                            count = cb.dnd_requests.len(),
                                            redraw_count,
                                            "[REDRAW LOOP] saving {} DnD requests from iteration before continuing",
                                            cb.dnd_requests.len()
                                        );
                                    }
                                }
                            }
                            // Move clipboard out of state before dropping it
                            let auto_focus_from_state = state.is_auto_focus_pending();
                            let (user_interface::State::Updated {
                                clipboard: mut intermediate_clipboard,
                                input_method,
                                ..
                            }
                            | user_interface::State::Outdated {
                                clipboard: mut intermediate_clipboard,
                                input_method,
                                ..
                            }) = state;
                            accumulated_clipboard.merge(&mut intermediate_clipboard);

                            // A pass that goes round again asks for no frame of its own.
                            let _ = crate::core::frame_trace::take_caller();

                            if redraw_count >= 2 {
                                log::trace!(
                                    "More than 3 consecutive RedrawRequested events \
                                    produced messages; drawing the tree as it stands"
                                );

                                // Build a minimal state to break with, carrying
                                // accumulated clipboard requests.
                                break interface.settle(
                                    input_method,
                                    cursor,
                                    &mut window.renderer,
                                    &mut messages,
                                );
                            }

                            redraw_count += 1;

                            if !messages.is_empty() {
                                // Check if auto-focus was requested before rebuilding
                                let needs_auto_focus = auto_focus_from_state;

                                drop(early_interface);

                                let caches: FxHashMap<_, _> =
                                    ManuallyDrop::into_inner(user_interfaces)
                                        .into_iter()
                                        .map(|(id, interface)| (id, interface.into_cache()))
                                        .collect();

                                let update_start = Instant::now();
                                let actions = update(&mut program, &mut runtime, &mut messages);
                                frame_log::rebuild(frame_log::Part::Update, update_start.elapsed());
                                early_interface = None;

                                user_interfaces = ManuallyDrop::new(build_user_interfaces(
                                    &program,
                                    &mut window_manager,
                                    caches,
                                ));

                                for action in actions {
                                    // Defer all window actions to avoid compositor
                                    // race conditions while redrawing
                                    if let Action::Window(_) = action {
                                        proxy.send_action(action);
                                        continue;
                                    }

                                    run_action(
                                        action,
                                        &program,
                                        &mut runtime,
                                        &mut compositor,
                                        &mut events,
                                        &mut messages,
                                        &mut clipboard,
                                        &mut control_sender,
                                        &mut user_interfaces,
                                        &mut window_manager,
                                        &mut ui_caches,
                                        &mut is_window_opening,
                                        &mut system_theme,
                                        #[cfg(all(
                                            unix,
                                            not(any(
                                                target_os = "macos",
                                                target_os = "ios",
                                                target_os = "android"
                                            ))
                                        ))]
                                        &mut popup_manager,
                                        &mut pending_announcements,
                                    );
                                }

                                #[cfg(feature = "a11y")]
                                {
                                    a11y_tree_dirty = true;
                                }

                                for (window_id, window) in window_manager.iter_mut() {
                                    // We are already redrawing this window
                                    if window_id == id {
                                        continue;
                                    }

                                    window.request_frame("other window");
                                }

                                let Some(next_compositor) = compositor.as_mut() else {
                                    continue 'next_event;
                                };

                                current_compositor = next_compositor;
                                window = window_manager.get_mut(id).unwrap();

                                // Window scale factor changed during a redraw request
                                if logical_size != window.state.logical_size() {
                                    logical_size = window.state.logical_size();

                                    log::debug!(
                                        "Window scale factor changed during a redraw request"
                                    );

                                    let ui =
                                        user_interfaces.remove(&id).expect("Remove user interface");

                                    let layout_span = debug::layout(id);
                                    let _ = user_interfaces.insert(
                                        id,
                                        ui.relayout(logical_size, &mut window.renderer),
                                    );
                                    layout_span.finish();
                                }

                                interface = user_interfaces.get_mut(&id).unwrap();

                                if needs_auto_focus {
                                    use iced_runtime::core::widget::operation::{
                                        self as op, auto_focusable,
                                    };

                                    let mut current_op: Option<Box<dyn core::widget::Operation>> =
                                        Some(Box::new(auto_focusable::focus_auto::<()>()));

                                    while let Some(mut operation) = current_op.take() {
                                        interface.operate(&window.renderer, operation.as_mut());

                                        match operation.finish() {
                                            op::Outcome::None | op::Outcome::Some(()) => {}
                                            op::Outcome::Chain(next) => {
                                                current_op = Some(next);
                                            }
                                        }
                                    }
                                }
                            }
                        };
                        interact_span.finish();

                        // Handle auto-focus from the final state after the
                        // redraw loop.  The loop may break before reaching
                        // the inner `needs_auto_focus` check (e.g. when no
                        // messages were produced), so we must also check here.
                        if state.is_auto_focus_pending() {
                            use iced_runtime::core::widget::operation::{
                                self as op, auto_focusable,
                            };

                            let mut current_op: Option<Box<dyn core::widget::Operation>> =
                                Some(Box::new(auto_focusable::focus_auto::<()>()));

                            while let Some(mut operation) = current_op.take() {
                                interface.operate(&window.renderer, operation.as_mut());

                                match operation.finish() {
                                    op::Outcome::None | op::Outcome::Some(()) => {}
                                    op::Outcome::Chain(next) => {
                                        current_op = Some(next);
                                    }
                                }
                            }
                        }

                        let frame_events = frame_start.elapsed();
                        let draw_span = debug::draw(id);
                        window.frames.begin(window.state.theme());
                        interface.draw(
                            &mut window.renderer,
                            window.state.theme(),
                            &renderer::Style {
                                text_color: window.state.text_color(),
                            },
                            cursor,
                        );
                        draw_span.finish();
                        if core::animation::transition::take_frame_request() {
                            window.request_frame("transition");
                        }
                        let frame_drawn = frame_start.elapsed();

                        if let user_interface::State::Updated {
                            redraw_request,
                            mut input_method,
                            mouse_interaction,
                            clipboard: mut clipboard_requests,
                            ..
                        } = state
                        {
                            // Merge any DnD/clipboard requests that were
                            // accumulated from earlier redraw-loop iterations.
                            clipboard_requests.merge(&mut accumulated_clipboard);
                            if !clipboard_requests.dnd_requests.is_empty() {
                                tracing::trace!(
                                    count = clipboard_requests.dnd_requests.len(),
                                    "[REDRAW] processing DnD requests (after merge)"
                                );
                            }

                            window.request_redraw(redraw_request, "draw");
                            // Widgets report it before the draw that shows where it is.
                            let covers = if input_method.has_text_layout() {
                                interface.input_covers(&window.renderer)
                            } else {
                                Vec::new()
                            };
                            input_method
                                .place(core::Renderer::input_place(&window.renderer), covers);
                            window.request_input_method(input_method);

                            // Only update the parent window's cursor if no popup
                            // currently owns cursor control. Otherwise the parent
                            // window resets the cursor to Default on every frame,
                            // fighting with the popup's Pointer cursor.
                            #[cfg(all(
                                unix,
                                not(any(
                                    target_os = "macos",
                                    target_os = "ios",
                                    target_os = "android"
                                ))
                            ))]
                            let popup_has_cursor = popup_manager
                                .iter()
                                .any(|(_, p)| p.root_window == id && p.configured)
                                && popup_pointers
                                    .values()
                                    .any(|pointer| pointer.is_mouse_over());

                            #[cfg(not(all(
                                unix,
                                not(any(
                                    target_os = "macos",
                                    target_os = "ios",
                                    target_os = "android"
                                ))
                            )))]
                            let popup_has_cursor = false;

                            if !popup_has_cursor {
                                window.update_mouse(mouse_interaction);
                            }

                            resolve_dnd_icon_elements::<P, _>(
                                &mut clipboard_requests,
                                &mut *current_compositor,
                                window.state.viewport(),
                                conversion::DragIconScale::new(
                                    window.raw.scale_factor(),
                                    window.state.application_scale_factor(),
                                ),
                                window.state.theme(),
                                window.state.text_color(),
                            );

                            run_clipboard(
                                &mut proxy,
                                &mut clipboard,
                                clipboard_requests,
                                id,
                                Some(&window.raw),
                            );
                        } else if let user_interface::State::Outdated {
                            clipboard: mut clipboard_requests,
                            ..
                        } = state
                        {
                            // An outdated tree asks for no frame; drop what its widgets noted.
                            let _ = crate::core::frame_trace::take_caller();

                            // Merge accumulated requests from earlier iterations.
                            clipboard_requests.merge(&mut accumulated_clipboard);
                            if !clipboard_requests.dnd_requests.is_empty() {
                                tracing::trace!(
                                    count = clipboard_requests.dnd_requests.len(),
                                    "[REDRAW Outdated] processing DnD requests (after merge)"
                                );
                            }

                            // Ensure DnD/clipboard requests are not lost when UI is outdated during redraw.
                            resolve_dnd_icon_elements::<P, _>(
                                &mut clipboard_requests,
                                &mut *current_compositor,
                                window.state.viewport(),
                                conversion::DragIconScale::new(
                                    window.raw.scale_factor(),
                                    window.state.application_scale_factor(),
                                ),
                                window.state.theme(),
                                window.state.text_color(),
                            );

                            run_clipboard(
                                &mut proxy,
                                &mut clipboard,
                                clipboard_requests,
                                id,
                                Some(&window.raw),
                            );
                        }

                        runtime.broadcast(subscription::Event::Interaction {
                            window: id,
                            event: redraw_event,
                            status: core::event::Status::Ignored,
                        });

                        window.draw_preedit();

                        let popups_start = Instant::now();
                        // Render child popups for this window, and before it: a compositor that
                        // shows each at once then answers them no later than the window, whose
                        // next frame draws them again. Only a mapped window can parent one.
                        #[cfg(all(
                            unix,
                            not(any(
                                target_os = "macos",
                                target_os = "ios",
                                target_os = "android"
                            ))
                        ))]
                        {
                            for (_popup_id, popup) in popup_manager.iter_mut() {
                                // Only render popups whose tree hangs off this window
                                if !window.presented
                                    || popup.root_window != id
                                    || !popup.configured
                                    || popup.must_wait()
                                {
                                    continue;
                                }

                                let (Some(bounds), Some(renderer)) =
                                    (popup.layout_bounds(), popup.renderer.as_mut())
                                else {
                                    continue;
                                };

                                // Build or rebuild popup UI using cached state
                                let cache = ui_caches.remove(&popup.iced_id).unwrap_or_default();
                                let mut popup_ui = UserInterface::build(
                                    program.view(popup.iced_id),
                                    bounds,
                                    cache,
                                    renderer,
                                );

                                // A popup fitted to its content follows it. winit moves
                                // its viewport, blur and window geometry to the new size
                                // before the next frame, whose buffer then lands with
                                // them in one commit, so this one is skipped. A size that
                                // changes every frame still draws every other one.
                                let refit = popup.refit(popup_ui.content_size());
                                if let Some(size) = refit {
                                    popup.resize(size, current_compositor);
                                    if let Some(winit_popup_id) = popup.winit_popup_id {
                                        let _ = control_sender.start_send(Control::ResizePopup {
                                            winit_popup_id,
                                            width: size.width,
                                            height: size.height,
                                        });
                                    }
                                }
                                if refit.is_some() && !popup.refitted {
                                    popup.refitted = true;
                                    let _ = ui_caches.insert(popup.iced_id, popup_ui.into_cache());
                                    window.request_frame("popup refit");
                                    continue;
                                }
                                popup.refitted = false;

                                if let (Some(surface), Some(renderer), Some(viewport)) = (
                                    popup.surface.as_mut(),
                                    popup.renderer.as_mut(),
                                    popup.viewport.as_ref(),
                                ) {
                                    // Get cursor position for this popup
                                    let popup_cursor = popup_pointers
                                        .get(&popup.iced_id)
                                        .copied()
                                        .unwrap_or_default()
                                        .cursor();

                                    // Send RedrawRequested through update() so widgets
                                    // (like button) can update their visual status
                                    // (hovered, pressed, etc.) based on cursor position.
                                    let redraw_event = core::Event::Window(
                                        window::Event::RedrawRequested(Instant::now()),
                                    );
                                    let (popup_state, _) = popup_ui.update(
                                        std::slice::from_ref(&redraw_event),
                                        popup_cursor,
                                        renderer,
                                        &mut messages,
                                    );

                                    popup::request_redraw(
                                        window,
                                        popup::wanted_frame(&popup_state),
                                    );

                                    // Draw the popup
                                    popup.frames.begin(window.state.theme());
                                    popup_ui.draw(
                                        renderer,
                                        window.state.theme(),
                                        &renderer::Style {
                                            text_color: window.state.text_color(),
                                        },
                                        popup_cursor,
                                    );
                                    if crate::core::animation::transition::take_frame_request() {
                                        window.request_frame("popup transition");
                                    }

                                    // Update cursor icon on parent window based on popup interaction
                                    if let user_interface::State::Updated {
                                        mouse_interaction,
                                        ..
                                    } = popup_state
                                    {
                                        window.update_mouse(mouse_interaction);
                                    }

                                    // Cache the UI for next frame
                                    let cache = popup_ui.into_cache();
                                    let _ = ui_caches.insert(popup.iced_id, cache);

                                    // Present the popup surface with transparent background
                                    // so rounded corners and shadows render correctly
                                    let mut is_announced = false;
                                    let presented = current_compositor.present(
                                        renderer,
                                        surface,
                                        viewport,
                                        crate::core::Color::TRANSPARENT,
                                        || {
                                            if let Some(frames) = &popup.frame_answers {
                                                frames.pre_present_notify();
                                                is_announced = true;
                                            }
                                        },
                                    );
                                    let again = popup.follow_up(
                                        presented,
                                        is_announced,
                                        current_compositor,
                                    );
                                    popup::request_redraw(window, again);
                                }
                            }
                        }

                        let in_popups = popups_start.elapsed();

                        let Some(surface) = window.surface.as_mut() else {
                            continue;
                        };

                        let present_span = debug::present(id);
                        match current_compositor.present(
                            &mut window.renderer,
                            surface,
                            window.state.viewport(),
                            window.state.background_color(),
                            || window.raw.pre_present_notify(),
                        ) {
                            Ok(()) => {
                                present_span.finish();
                                window.surface_errors.reset_outdated();
                                launch::presented(&window.raw);
                                #[cfg(all(
                                    unix,
                                    not(any(
                                        target_os = "macos",
                                        target_os = "ios",
                                        target_os = "android"
                                    ))
                                ))]
                                if !std::mem::replace(&mut window.presented, true)
                                    && popup_manager
                                        .configured_popups()
                                        .any(|popup| popup.root_window == id)
                                {
                                    // They waited until it is mapped.
                                    window.request_frame("popups");
                                }
                                first_present();
                                #[cfg(target_os = "ios")]
                                window.drew();
                                frame_log::frame(
                                    frame_start,
                                    frame_events,
                                    frame_drawn,
                                    // The log tells of the window alone.
                                    frame_start.elapsed().saturating_sub(in_popups),
                                );

                                // The frame is on screen, with its popups: a
                                // watch on the door looks whether it moved.
                                #[cfg(all(feature = "automation", target_os = "linux"))]
                                automation::presented();
                            }
                            Err(error) => match error {
                                // The next redraw replaces the compositor.
                                _ if cfg!(target_os = "android")
                                    && current_compositor.is_lost() =>
                                {
                                    present_span.finish();

                                    window.request_frame("surface lost");
                                }
                                compositor::SurfaceError::OutOfMemory => {
                                    present_span.finish();

                                    // The renderer dropped the frame and freed what it
                                    // could. Try again shortly rather than every frame.
                                    window.request_redraw(
                                        crate::core::window::RedrawRequest::At(
                                            Instant::now() + Duration::from_millis(100),
                                        ),
                                        "out of memory",
                                    );
                                }
                                compositor::SurfaceError::Timeout => {
                                    present_span.finish();

                                    window.request_frame("surface timeout");
                                }
                                compositor::SurfaceError::Lost
                                | compositor::SurfaceError::Outdated
                                | compositor::SurfaceError::Panicked
                                | compositor::SurfaceError::Other => {
                                    present_span.finish();

                                    let now = Instant::now();

                                    if window.surface_errors.recover(&error, now) {
                                        log::warn!(
                                            "Error {error:?} when presenting surface. Recovering it."
                                        );

                                        let physical_size = window.state.physical_size();

                                        // Use catch_unwind to handle Wayland broken pipe errors
                                        // that can occur during rapid maximize/unmaximize.
                                        let recovered = std::panic::catch_unwind(
                                            std::panic::AssertUnwindSafe(|| {
                                                if matches!(
                                                    error,
                                                    compositor::SurfaceError::Outdated
                                                        | compositor::SurfaceError::Panicked
                                                ) {
                                                    if let Some(surface) = window.surface.as_mut() {
                                                        current_compositor.configure_surface(
                                                            surface,
                                                            physical_size.width,
                                                            physical_size.height,
                                                        );
                                                    }
                                                } else {
                                                    window.replace_surface(
                                                        current_compositor,
                                                        physical_size.width,
                                                        physical_size.height,
                                                    );
                                                }
                                            }),
                                        );

                                        if let Err(e) = recovered {
                                            let msg = if let Some(s) = e.downcast_ref::<String>() {
                                                s.as_str()
                                            } else if let Some(s) = e.downcast_ref::<&str>() {
                                                s
                                            } else {
                                                "unknown panic"
                                            };
                                            log::error!(
                                                "Surface recovery failed after {error:?}: {msg}."
                                            );
                                        }

                                        window.request_frame("surface recover");
                                    } else {
                                        // Without a frame nothing recovers the surface until
                                        // something else asks for one, so the window freezes.
                                        window.request_redraw(
                                            crate::core::window::RedrawRequest::At(
                                                now + window::SurfaceErrors::PAUSE,
                                            ),
                                            "surface failing",
                                        );
                                    }
                                }
                            },
                        }
                    }
                    event::Event::WindowEvent {
                        event: window_event,
                        window_id,
                    } => {
                        if !is_daemon
                            && matches!(window_event, winit::event::WindowEvent::Destroyed)
                            && !is_window_opening
                            && window_manager.is_empty()
                        {
                            control_sender
                                .start_send(Control::Exit)
                                .expect("Send control action");

                            continue;
                        }

                        let Some((id, window)) = window_manager.get_mut_alias(window_id) else {
                            continue;
                        };

                        debug::trace::frame::mark_with(|| input_name(&window_event));

                        #[cfg(feature = "a11y")]
                        match &window_event {
                            winit::event::WindowEvent::Focused(focused) => {
                                a11y_focus.keyboard(id, *focused);
                            }
                            winit::event::WindowEvent::KeyboardInput { .. }
                            | winit::event::WindowEvent::MouseInput { .. }
                            | winit::event::WindowEvent::MouseWheel { .. }
                            | winit::event::WindowEvent::Touch(_) => {
                                a11y_focus.input(id);
                            }
                            _ => {}
                        }

                        #[cfg(feature = "a11y")]
                        if let Some(adapter) = &mut window.adapter {
                            match &window_event {
                                winit::event::WindowEvent::Moved(_)
                                | winit::event::WindowEvent::Resized(_) => {
                                    if let Some((outer, inner)) = a11y_window_bounds(&window.raw) {
                                        adapter.set_bounds(outer, inner);
                                    }
                                }
                                _ => {}
                            }
                        }

                        match window_event {
                            winit::event::WindowEvent::Resized(_) => {
                                window.request_frame("resized");

                                #[cfg(feature = "a11y")]
                                {
                                    a11y_tree_dirty = true;
                                }
                            }
                            winit::event::WindowEvent::Occluded(occluded) => {
                                window.occluded = occluded;

                                if !occluded {
                                    window.request_frame("visible");
                                }
                            }
                            winit::event::WindowEvent::ThemeChanged(theme) => {
                                let mode = conversion::theme_mode(theme);

                                if mode != system_theme {
                                    system_theme = mode;

                                    runtime
                                        .broadcast(subscription::Event::SystemThemeChanged(mode));
                                }
                            }
                            winit::event::WindowEvent::ActivationTokenDone {
                                serial,
                                ref token,
                            } => {
                                if let Some(at) = window
                                    .activation_tokens
                                    .iter()
                                    .position(|(asked, _)| *asked == serial)
                                {
                                    let (_, channel) = window.activation_tokens.swap_remove(at);
                                    let _ = channel.send(Some(token.clone().into_raw()));
                                }
                            }
                            _ => {}
                        }

                        if matches!(window_event, winit::event::WindowEvent::CloseRequested)
                            && window.exit_on_close_request
                        {
                            run_action(
                                Action::Window(runtime::window::Action::Close(id)),
                                &program,
                                &mut runtime,
                                &mut compositor,
                                &mut events,
                                &mut messages,
                                &mut clipboard,
                                &mut control_sender,
                                &mut user_interfaces,
                                &mut window_manager,
                                &mut ui_caches,
                                &mut is_window_opening,
                                &mut system_theme,
                                #[cfg(all(
                                    unix,
                                    not(any(
                                        target_os = "macos",
                                        target_os = "ios",
                                        target_os = "android"
                                    ))
                                ))]
                                &mut popup_manager,
                                &mut pending_announcements,
                            );
                        } else {
                            let surface_version = window.state.surface_version();

                            let modifiers = window.state.modifiers();

                            if window.state.update(&program, &window.raw, &window_event) {
                                window.request_frame("window event");
                            }

                            #[cfg(target_os = "ios")]
                            if matches!(window_event, winit::event::WindowEvent::Resized(_))
                                && window.needs_still()
                                && let Some(ui) = user_interfaces.remove(&id)
                            {
                                let ui = draw_still(window, ui, graphics_settings, &mut messages);
                                let _ = user_interfaces.insert(id, ui);
                            }

                            // winit tells every other platform's widgets itself.
                            if cfg!(target_os = "android") && modifiers != window.state.modifiers()
                            {
                                events.push((
                                    id,
                                    core::Event::Keyboard(core::keyboard::Event::ModifiersChanged(
                                        conversion::modifiers(window.state.modifiers()),
                                    )),
                                ));
                            }

                            // A resize to the size it already has, as Android reports when only
                            // the insets moved, tells the widgets nothing the safe area event
                            // below does not.
                            let resized_to_same_size =
                                matches!(window_event, winit::event::WindowEvent::Resized(_))
                                    && surface_version == window.state.surface_version();

                            if matches!(
                                window_event,
                                winit::event::WindowEvent::Resized(_)
                                    | winit::event::WindowEvent::ScaleFactorChanged { .. }
                            ) && let Some(safe_area) = window.update_safe_area()
                            {
                                events.push((
                                    id,
                                    core::Event::Window(window::Event::SafeAreaChanged(safe_area)),
                                ));
                            }

                            // If a mouse button or a finger is pressed on a window that has active
                            // popups, dismiss those popups (click-outside-to-close behavior).
                            #[cfg(all(
                                unix,
                                not(any(
                                    target_os = "macos",
                                    target_os = "ios",
                                    target_os = "android"
                                ))
                            ))]
                            if matches!(
                                window_event,
                                winit::event::WindowEvent::MouseInput {
                                    state: winit::event::ElementState::Pressed,
                                    ..
                                } | winit::event::WindowEvent::Touch(winit::event::Touch {
                                    phase: winit::event::TouchPhase::Started,
                                    ..
                                })
                            ) {
                                let child_popups = popup_manager.subtrees_leaf_first(
                                    popup_manager
                                        .iter()
                                        .filter(|(_, p)| {
                                            p.parent_popup.is_none()
                                                && p.parent_id == id
                                                && p.configured
                                        })
                                        .map(|(pid, _)| *pid),
                                );
                                for (_, iced_id) in &child_popups {
                                    let _ = popup_pointers.remove(iced_id);
                                }
                                destroy_popups(
                                    child_popups,
                                    &mut popup_manager,
                                    &mut user_interfaces,
                                    &mut ui_caches,
                                    &mut events,
                                    &mut control_sender,
                                );
                            }

                            let with_scroll = scroll_tracker.around(id, &window_event);
                            let event = conversion::window_event(
                                conversion::scale_dnd(
                                    window_event,
                                    window.state.application_scale_factor(),
                                ),
                                window.state.scale_factor(),
                                window.state.modifiers(),
                            )
                            .filter(|_| !resized_to_same_size);

                            events.extend(with_scroll(event));
                        }
                    }
                    event::Event::DeviceEvent {
                        event: winit::event::DeviceEvent::MouseMotion { delta: (x, y) },
                        ..
                    } => {
                        #[allow(clippy::cast_possible_truncation)]
                        let delta = core::Vector::new(x as f32, y as f32);
                        for (id, window) in window_manager.iter_mut() {
                            if window.pointer_locked {
                                events.push((
                                    id,
                                    core::Event::Mouse(core::mouse::Event::Movement { delta }),
                                ));
                                window.request_frame("pointer movement");
                            }
                        }
                    }
                    event::Event::AboutToWait => {
                        if actions > 0 {
                            proxy.free_slots(actions);
                            actions = 0;
                        }

                        #[cfg(all(feature = "automation", target_os = "linux"))]
                        core::automation::set_input_injected(false);

                        #[cfg(all(feature = "automation", target_os = "linux"))]
                        automation::serve(
                            &program,
                            &mut window_manager,
                            &mut user_interfaces,
                            &mut popup_manager,
                            &mut popup_pointers,
                            &mut ui_caches,
                            &mut events,
                            &messages,
                        );

                        // Only the window that holds the keyboard is focused, so
                        // screen readers follow focus there, as across a desktop.
                        #[cfg(feature = "a11y")]
                        if let Some(focused) = a11y_focus.take_change() {
                            for (id, window) in window_manager.iter_mut() {
                                if let Some(adapter) = &mut window.adapter {
                                    adapter.set_focused(Some(id) == focused);
                                }
                            }
                        }

                        // N.B. Accessibility actions must be drained BEFORE
                        // the early-continue guard below. Synthetic events
                        // from AT actions need to be in the queue when the
                        // guard checks `events.is_empty()`, otherwise they
                        // are silently dropped when no other events are
                        // pending.
                        #[cfg(feature = "a11y")]
                        let mut a11y_focus_ops: Vec<(
                            window::Id,
                            crate::core::widget::Id,
                        )> = Vec::new();

                        #[cfg(feature = "a11y")]
                        for (id, window) in window_manager.iter_mut() {
                            let at_actions = if let Some(ref adapter) = window.adapter
                                && adapter.is_active()
                            {
                                adapter.drain_action_requests()
                            } else {
                                continue;
                            };

                            for a11y_action in at_actions {
                                let target = a11y_action.request.target_node;
                                let action = a11y_action.request.action;

                                let target_entry = window.a11y_node_map.get(&target);
                                let bounds = target_entry.map(|(_wid, b)| *b);

                                match action {
                                    a11y::accesskit::Action::Focus => {
                                        if let Some((widget_id, b)) = target_entry {
                                            if let Some(wid) = widget_id {
                                                a11y_focus_ops.push((id, wid.clone()));
                                            } else {
                                                let center = b.center();
                                                window.state.set_cursor_position(center);
                                                events.push((
                                                    id,
                                                    a11y::synthetic_cursor_move(center),
                                                ));
                                            }
                                        }
                                    }
                                    a11y::accesskit::Action::Click => {
                                        if let Some(bounds) = bounds {
                                            let center = bounds.center();
                                            window.state.set_cursor_position(center);
                                            for event in a11y::synthetic_click(center) {
                                                events.push((id, event));
                                            }
                                        }
                                    }
                                    a11y::accesskit::Action::Increment => {
                                        if let Some(bounds) = bounds {
                                            let center = bounds.center();
                                            window.state.set_cursor_position(center);
                                            for event in a11y::synthetic_arrow_key(
                                                center,
                                                crate::core::keyboard::key::Named::ArrowUp,
                                            ) {
                                                events.push((id, event));
                                            }
                                        }
                                    }
                                    a11y::accesskit::Action::Decrement => {
                                        if let Some(bounds) = bounds {
                                            let center = bounds.center();
                                            window.state.set_cursor_position(center);
                                            for event in a11y::synthetic_arrow_key(
                                                center,
                                                crate::core::keyboard::key::Named::ArrowDown,
                                            ) {
                                                events.push((id, event));
                                            }
                                        }
                                    }
                                    a11y::accesskit::Action::ScrollUp
                                    | a11y::accesskit::Action::ScrollDown
                                    | a11y::accesskit::Action::ScrollLeft
                                    | a11y::accesskit::Action::ScrollRight => {
                                        // A wheel turn over the view, so the
                                        // scrollable moves the way it does for
                                        // a mouse.
                                        if let Some(bounds) = bounds
                                            && let Some(delta) = a11y::scroll_request_delta(
                                                &a11y_action.request,
                                                bounds,
                                            )
                                        {
                                            let center = bounds.center();
                                            window.state.set_cursor_position(center);
                                            for event in a11y::synthetic_scroll(center, delta) {
                                                events.push((id, event));
                                            }
                                        }
                                    }
                                    other => {
                                        log::debug!("a11y: unhandled action {:?}", other);
                                    }
                                }
                            }
                        }

                        #[cfg(feature = "a11y")]
                        for (win_id, widget_id) in a11y_focus_ops.drain(..) {
                            if let Some(ui) = user_interfaces.get_mut(&win_id)
                                && let Some(window) = window_manager.get_mut(win_id)
                            {
                                let mut focus_op = operation::focusable::focus(widget_id);
                                operation::focusable::note_reader();
                                ui.operate(&window.renderer, &mut focus_op);
                                a11y_tree_dirty = true;
                            }
                        }

                        // An announcement that arrived alone is still published.
                        // A screen reader that just connected wakes an idle loop
                        // with nothing else to do; it still needs the tree.
                        #[cfg(feature = "a11y")]
                        for (_, window) in window_manager.iter_mut() {
                            if let Some(adapter) = &window.adapter
                                && adapter.take_activated()
                            {
                                log::info!("a11y: sending the full tree");
                                a11y_tree_dirty = true;
                            }
                        }

                        #[cfg(feature = "a11y")]
                        let a11y_pending = !pending_announcements.is_empty() || a11y_tree_dirty;
                        #[cfg(not(feature = "a11y"))]
                        let a11y_pending = false;

                        if events.is_empty()
                            && messages.is_empty()
                            && window_manager.is_idle()
                            && !a11y_pending
                            && early_cache.is_none()
                        {
                            continue;
                        }

                        let mut uis_stale = false;
                        let mut auto_focus_requested = false;

                        for (id, window) in window_manager.iter_mut() {
                            let interact_span = debug::interact(id);
                            let mut window_events = vec![];

                            events.retain(|(window_id, event)| {
                                if *window_id == id {
                                    window_events.push(event.clone());
                                    false
                                } else {
                                    true
                                }
                            });

                            if window_events.is_empty() {
                                continue;
                            }

                            // Input can change what a screen reader reads (focus, a
                            // pressed toggle) without a message.
                            #[cfg(feature = "a11y")]
                            {
                                a11y_tree_dirty = true;
                            }

                            let (ui_state, statuses) = user_interfaces
                                .get_mut(&id)
                                .expect("Get user interface")
                                .update(
                                    &window_events,
                                    window.state.cursor(),
                                    &mut window.renderer,
                                    &mut messages,
                                );

                            #[cfg(feature = "unconditional-rendering")]
                            window
                                .request_redraw(window::RedrawRequest::NextFrame, "unconditional");

                            if ui_state.is_auto_focus_pending() {
                                auto_focus_requested = true;
                            }

                            match &ui_state {
                                user_interface::State::Updated { clipboard: cb, .. }
                                | user_interface::State::Outdated { clipboard: cb, .. } => {
                                    if !cb.dnd_requests.is_empty() {
                                        tracing::trace!(
                                            count = cb.dnd_requests.len(),
                                            "[EVENT] ui_state has {} DnD requests after event processing",
                                            cb.dnd_requests.len()
                                        );
                                    }
                                }
                            }

                            match ui_state {
                                user_interface::State::Updated {
                                    redraw_request: _redraw_request,
                                    mouse_interaction,
                                    clipboard: mut clipboard_requests,
                                    ..
                                } => {
                                    window.update_mouse(mouse_interaction);

                                    #[cfg(not(feature = "unconditional-rendering"))]
                                    window.request_redraw(_redraw_request, "events");

                                    if let Some(ref mut comp) = compositor {
                                        resolve_dnd_icon_elements::<P, _>(
                                            &mut clipboard_requests,
                                            comp,
                                            window.state.viewport(),
                                            conversion::DragIconScale::new(
                                                window.raw.scale_factor(),
                                                window.state.application_scale_factor(),
                                            ),
                                            window.state.theme(),
                                            window.state.text_color(),
                                        );
                                    }

                                    run_clipboard(
                                        &mut proxy,
                                        &mut clipboard,
                                        clipboard_requests,
                                        id,
                                        Some(&window.raw),
                                    );
                                }
                                user_interface::State::Outdated {
                                    clipboard: mut clipboard_requests,
                                    ..
                                } => {
                                    // An outdated tree asks for no frame; drop what its widgets noted.
                                    let _ = crate::core::frame_trace::take_caller();

                                    if let Some(ref mut comp) = compositor {
                                        resolve_dnd_icon_elements::<P, _>(
                                            &mut clipboard_requests,
                                            comp,
                                            window.state.viewport(),
                                            conversion::DragIconScale::new(
                                                window.raw.scale_factor(),
                                                window.state.application_scale_factor(),
                                            ),
                                            window.state.theme(),
                                            window.state.text_color(),
                                        );
                                    }

                                    run_clipboard(
                                        &mut proxy,
                                        &mut clipboard,
                                        clipboard_requests,
                                        id,
                                        Some(&window.raw),
                                    );
                                    uis_stale = true;
                                }
                            }

                            let broadcast = debug::trace::frame::section("broadcast");
                            for (event, status) in window_events.into_iter().zip(statuses) {
                                if status == crate::core::event::Status::Ignored
                                    && is_palette_shortcut(&event)
                                {
                                    request_app_palette(&window.raw);
                                }
                                runtime.broadcast(subscription::Event::Interaction {
                                    window: id,
                                    event,
                                    status,
                                });
                            }
                            drop(broadcast);

                            interact_span.finish();
                        }

                        // Process popup events
                        #[cfg(all(
                            unix,
                            not(any(
                                target_os = "macos",
                                target_os = "ios",
                                target_os = "android"
                            ))
                        ))]
                        {
                            for (_popup_id, popup) in popup_manager.iter_mut() {
                                if !popup.configured {
                                    continue;
                                }

                                let iced_id = popup.iced_id;
                                let mut popup_events = vec![];

                                events.retain(|(window_id, event)| {
                                    if *window_id == iced_id {
                                        popup_events.push(event.clone());
                                        false
                                    } else {
                                        true
                                    }
                                });

                                if popup_events.is_empty() {
                                    continue;
                                }

                                if let (Some(bounds), Some(renderer)) =
                                    (popup.layout_bounds(), popup.renderer.as_mut())
                                {
                                    let popup_view = program.view(iced_id);

                                    let cache = ui_caches.remove(&iced_id).unwrap_or_default();

                                    // Laid out as the frame lays it out, so input lands where
                                    // the popup drew.
                                    let mut popup_ui =
                                        UserInterface::build(popup_view, bounds, cache, renderer);

                                    let popup_cursor = popup_pointers
                                        .get(&iced_id)
                                        .copied()
                                        .unwrap_or_default()
                                        .cursor();

                                    let (popup_state, statuses) = popup_ui.update(
                                        &popup_events,
                                        popup_cursor,
                                        renderer,
                                        &mut messages,
                                    );

                                    // A keyboard popup's keys and focus reach subscriptions
                                    // under its own ID, as a window's do; pointer input stays
                                    // with its widgets.
                                    for (event, status) in popup_events.into_iter().zip(statuses) {
                                        if matches!(
                                            event,
                                            core::Event::Keyboard(_)
                                                | core::Event::Window(
                                                    core::window::Event::Focused
                                                        | core::window::Event::Unfocused
                                                )
                                        ) {
                                            runtime.broadcast(subscription::Event::Interaction {
                                                window: iced_id,
                                                event,
                                                status,
                                            });
                                        }
                                    }

                                    // Cache the UI for rendering
                                    let cache = popup_ui.into_cache();
                                    let _ = ui_caches.insert(iced_id, cache);

                                    // Request root window redraw to trigger popup re-render
                                    if let Some((_id, root)) = window_manager
                                        .iter_mut()
                                        .find(|(wid, _)| *wid == popup.root_window)
                                    {
                                        popup::request_redraw(
                                            root,
                                            popup::wanted_frame(&popup_state),
                                        );
                                        root.request_frame("popup");
                                    }
                                }
                            }
                        }

                        let broadcast = debug::trace::frame::section("broadcast");
                        for (id, event) in events.drain(..) {
                            runtime.broadcast(subscription::Event::Interaction {
                                window: id,
                                event,
                                status: core::event::Status::Ignored,
                            });
                        }
                        drop(broadcast);

                        // If mouse click (or other event) changed focus state, broadcast FocusChanged
                        if take_focus_dirty() {
                            for (id, _) in window_manager.iter_mut() {
                                runtime.broadcast(subscription::Event::Interaction {
                                    window: id,
                                    event: core::Event::Focus(core::focus::Event::FocusChanged),
                                    status: core::event::Status::Ignored,
                                });
                            }
                        }

                        if !messages.is_empty() || uis_stale {
                            // Moved out, not taken: the interface borrows the program that
                            // `update` changes.
                            if let Some(cache) = early_interface.map(UserInterface::into_cache) {
                                early_cache = Some(cache);
                            }

                            let cached_interfaces: FxHashMap<_, _> =
                                ManuallyDrop::into_inner(user_interfaces)
                                    .into_iter()
                                    .map(|(id, ui)| (id, ui.into_cache()))
                                    .collect();

                            let update_start = Instant::now();
                            let actions = update(&mut program, &mut runtime, &mut messages);
                            frame_log::rebuild(frame_log::Part::Update, update_start.elapsed());
                            early_interface = None;

                            user_interfaces = ManuallyDrop::new(build_user_interfaces(
                                &program,
                                &mut window_manager,
                                cached_interfaces,
                            ));

                            // A rebuilt interface is a new screen for a screen reader.
                            #[cfg(feature = "a11y")]
                            {
                                a11y_tree_dirty = true;
                            }

                            // Widget tree diff may have dropped a focused
                            // widget (e.g. page navigation).  Check the
                            // dirty flag and broadcast FocusChanged so
                            // subscribers can clear stale state.
                            if take_focus_dirty() {
                                for (id, _) in window_manager.iter_mut() {
                                    runtime.broadcast(subscription::Event::Interaction {
                                        window: id,
                                        event: core::Event::Focus(core::focus::Event::FocusChanged),
                                        status: core::event::Status::Ignored,
                                    });
                                }
                            }

                            let actions_section = debug::trace::frame::section("actions");
                            for action in actions {
                                run_action(
                                    action,
                                    &program,
                                    &mut runtime,
                                    &mut compositor,
                                    &mut events,
                                    &mut messages,
                                    &mut clipboard,
                                    &mut control_sender,
                                    &mut user_interfaces,
                                    &mut window_manager,
                                    &mut ui_caches,
                                    &mut is_window_opening,
                                    &mut system_theme,
                                    #[cfg(all(
                                        unix,
                                        not(any(
                                            target_os = "macos",
                                            target_os = "ios",
                                            target_os = "android"
                                        ))
                                    ))]
                                    &mut popup_manager,
                                    &mut pending_announcements,
                                );
                            }
                            drop(actions_section);

                            for (_id, window) in window_manager.iter_mut() {
                                window.request_frame("messages");
                            }
                        }

                        // The first window's interface, laid out before the window exists and
                        // again whenever the program changes until it does.
                        if window_manager.is_empty()
                            && let Some((id, metrics)) = early_window
                            && let Some(renderer) = early_renderer.as_mut()
                            && let Some(cache) = early_cache.take()
                        {
                            let viewport = graphics::Viewport::with_physical_size(
                                Size::new(metrics.width, metrics.height),
                                metrics.scale_factor as f32 * program.scale_factor(id),
                            );

                            #[cfg(feature = "hinting")]
                            renderer.hint(viewport.scale_factor());

                            early_interface = Some(build_user_interface(
                                &program,
                                cache,
                                renderer,
                                viewport.logical_size(),
                                id,
                            ));
                        }

                        // Run auto-focus after UI rebuild so the operation
                        // walks the freshly-built widget tree.
                        if auto_focus_requested {
                            use iced_runtime::core::widget::operation::{
                                self as op, auto_focusable,
                            };

                            for (id, ui) in user_interfaces.iter_mut() {
                                let Some(window) = window_manager.get_mut(*id) else {
                                    continue;
                                };

                                let mut current_op: Option<Box<dyn core::widget::Operation>> =
                                    Some(Box::new(auto_focusable::focus_auto::<()>()));

                                while let Some(mut operation) = current_op.take() {
                                    ui.operate(&window.renderer, operation.as_mut());

                                    match operation.finish() {
                                        op::Outcome::None | op::Outcome::Some(()) => {}
                                        op::Outcome::Chain(next) => {
                                            current_op = Some(next);
                                        }
                                    }
                                }
                            }

                            #[cfg(feature = "a11y")]
                            {
                                a11y_tree_dirty = true;
                            }
                        }

                        // An announcement is said on one window and stays in its
                        // tree until the next, so a screen reader finds it.
                        #[cfg(feature = "a11y")]
                        if !pending_announcements.is_empty() {
                            let mut active = false;
                            let mut first = None;
                            for (id, window) in window_manager.iter_mut() {
                                first = first.or(Some(id));
                                active |= window
                                    .adapter
                                    .as_ref()
                                    .is_some_and(a11y::Adapter::is_active);
                            }
                            let speaker =
                                a11y_focus.speaker(|id| window_manager.get(id).is_some(), first);

                            match speaker {
                                Some(speaker) if active => {
                                    a11y_spoken
                                        .say(speaker, std::mem::take(&mut pending_announcements));
                                    a11y_tree_dirty = true;
                                }
                                _ => pending_announcements.clear(),
                            }
                        }

                        #[cfg(feature = "a11y")]
                        if a11y_tree_dirty {
                            for (id, ui) in user_interfaces.iter_mut() {
                                if let Some(window) = window_manager.get_mut(*id)
                                    && let Some(ref mut adapter) = window.adapter
                                    && adapter.is_active()
                                {
                                    let mut builder = a11y::TreeBuilder::new(window.state.title())
                                        .with_size(window.state.logical_size())
                                        .with_scale_factor(
                                            adapter.tree_scale(window.state.scale_factor()),
                                        );
                                    ui.operate(&window.renderer, &mut builder);
                                    let mut tree = builder.build();
                                    log::debug!(
                                        "a11y: tree sent, {} nodes",
                                        tree.update.nodes.len()
                                    );
                                    a11y_spoken.attach(*id, &mut tree.update);
                                    window.a11y_node_map = tree.node_map;
                                    adapter.update_if_active(|| tree.update);
                                }
                            }
                            a11y_tree_dirty = false;
                        }

                        if let Some(redraw_at) = window_manager.redraw_at() {
                            let _ = control_sender
                                .start_send(Control::ChangeFlow(ControlFlow::WaitUntil(redraw_at)));
                        } else {
                            let _ =
                                control_sender.start_send(Control::ChangeFlow(ControlFlow::Wait));
                        }
                    }
                    _ => {}
                }
            }
            Event::Exit => break,
        }
    }

    let _ = ManuallyDrop::into_inner(user_interfaces);
}

/// Builds a window's [`UserInterface`] for the [`Program`].
fn build_user_interface<'a, P: Program>(
    program: &'a program::Instance<P>,
    cache: user_interface::Cache,
    renderer: &mut P::Renderer,
    size: Size,
    id: window::Id,
) -> UserInterface<'a, P::Message, P::Theme, P::Renderer>
where
    P::Theme: theme::Base,
{
    let view_span = debug::view(id);
    let view_start = Instant::now();
    let view = program.view(id);
    frame_log::rebuild(frame_log::Part::View, view_start.elapsed());
    view_span.finish();

    let layout_span = debug::layout(id);
    let build_start = Instant::now();
    let user_interface = UserInterface::build(view, size, cache, renderer);
    frame_log::rebuild(frame_log::Part::Build, build_start.elapsed());
    layout_span.finish();

    user_interface
}

/// The variant of a message for a trace; empty unless the `frame-trace` feature makes
/// messages `Debug`.
#[cfg(feature = "frame-trace")]
fn message_name<M: program::message::MaybeDebug>(message: &M) -> String {
    debug::trace::frame::variant(message)
}

#[cfg(not(feature = "frame-trace"))]
fn message_name<M>(_message: &M) -> String {
    String::new()
}

fn update<P: Program, E: Executor>(
    program: &mut program::Instance<P>,
    runtime: &mut Runtime<E, Proxy<P::Message>, Action<P::Message>>,
    messages: &mut Vec<P::Message>,
) -> Vec<Action<P::Message>>
where
    P::Theme: theme::Base,
    P::Message: program::message::MaybeDebug,
{
    use futures::futures;

    let mut actions = Vec::new();
    let mut outputs = Vec::new();

    while !messages.is_empty() {
        for message in messages.drain(..) {
            let _update =
                debug::trace::frame::section_with(|| format!("update {}", message_name(&message)));
            let task = runtime.enter(|| program.update(message));

            if let Some(mut stream) = runtime::task::into_stream(task) {
                let waker = futures::task::noop_waker_ref();
                let mut context = futures::task::Context::from_waker(waker);

                // Run immediately available actions synchronously (e.g. widget operations)
                loop {
                    match runtime.enter(|| stream.poll_next_unpin(&mut context)) {
                        futures::task::Poll::Ready(Some(Action::Output(output))) => {
                            outputs.push(output);
                        }
                        futures::task::Poll::Ready(Some(action)) => {
                            actions.push(action);
                        }
                        futures::task::Poll::Ready(None) => {
                            break;
                        }
                        futures::task::Poll::Pending => {
                            runtime.run(stream);
                            break;
                        }
                    }
                }
            }
        }

        messages.append(&mut outputs);
    }

    let subscription_section = debug::trace::frame::section("subscription");
    let subscription = runtime.enter(|| program.subscription());
    let recipes = subscription::into_recipes(subscription.map(Action::Output));

    runtime.track(recipes);
    drop(subscription_section);

    actions
}

/// Forgets `doomed` popups and destroys their xdg_popups in the order given, which must be
/// leaf-first: destroying a popup under a live child is `not_the_topmost_popup`.
///
/// Destroys by map key, which is the winit popup id -- see the note in `Action::Show`.
#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn destroy_popups<'a, P, C>(
    doomed: Vec<(popup::PopupId, window::Id)>,
    popup_manager: &mut popup::PopupManager<P, C>,
    interfaces: &mut FxHashMap<window::Id, UserInterface<'a, P::Message, P::Theme, P::Renderer>>,
    ui_caches: &mut FxHashMap<window::Id, user_interface::Cache>,
    events: &mut Vec<(window::Id, core::Event)>,
    control_sender: &mut mpsc::UnboundedSender<Control>,
) where
    P: Program,
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    for (popup_id, iced_id) in doomed {
        let _ = ui_caches.remove(&iced_id);
        let _ = interfaces.remove(&iced_id);
        let _ = popup_manager.remove(popup_id);
        events.push((iced_id, core::Event::Window(core::window::Event::Closed)));
        // A watch on the door looks again: what it follows may have gone.
        #[cfg(all(feature = "automation", target_os = "linux"))]
        automation::presented();
        let _ = control_sender.start_send(Control::DestroyPopup {
            winit_popup_id: popup_id.0,
        });
    }
}

/// Replaces a compositor whose GPU device was lost, and the renderers and surfaces of every
/// window, instead of leaving the app drawing nothing.
///
/// The new device avoids the backend that lost the old one, when there is another.
#[cfg(target_os = "android")]
fn replace_lost_compositor<P>(
    lost: Option<<P::Renderer as compositor::Default>::Compositor>,
    window_manager: &mut WindowManager<P, <P::Renderer as compositor::Default>::Compositor>,
    runtime: &mut Runtime<P::Executor, Proxy<P::Message>, Action<P::Message>>,
    graphics_settings: graphics::Settings,
    display_handle: &winit::event_loop::OwnedDisplayHandle,
    proxy: &Proxy<P::Message>,
) -> Result<<P::Renderer as compositor::Default>::Compositor, graphics::Error>
where
    P: Program + 'static,
    P::Theme: theme::Base,
{
    #[cfg(feature = "hinting")]
    use crate::core::Renderer as _;

    log::warn!("The GPU device was lost; drawing with a new one");

    // A window takes one surface at a time, so the old ones go first.
    for (_id, window) in window_manager.iter_mut() {
        window.surface = None;
    }
    drop(lost);

    let Some(compatible_window) = window_manager
        .iter_mut()
        .next()
        .map(|(_id, window)| window.raw.clone())
    else {
        return Err(graphics::Error::List(Vec::new()));
    };

    let mut compositor =
        runtime.block_on(<P::Renderer as compositor::Default>::Compositor::new(
            graphics_settings,
            display_handle.clone(),
            compatible_window,
            Shell::new(proxy.clone()),
        ))?;

    log::info!("Drawing with {:?}", compositor.information());

    for (_id, window) in window_manager.iter_mut() {
        let size = window.state.physical_size();

        window.renderer = compositor.create_renderer();
        #[cfg(feature = "hinting")]
        window.renderer.hint(window.state.scale_factor());
        window.surface = Some(window::create_surface(
            &mut compositor,
            &window.raw,
            size.width,
            size.height,
        ));
        window.surface_version = window.state.surface_version();
        window.request_frame("new surface");
    }

    Ok(compositor)
}

fn run_action<'a, P, C>(
    action: Action<P::Message>,
    program: &'a program::Instance<P>,
    runtime: &mut Runtime<P::Executor, Proxy<P::Message>, Action<P::Message>>,
    compositor: &mut Option<C>,
    events: &mut Vec<(window::Id, core::Event)>,
    messages: &mut Vec<P::Message>,
    clipboard: &mut Clipboard,
    control_sender: &mut mpsc::UnboundedSender<Control>,
    interfaces: &mut FxHashMap<window::Id, UserInterface<'a, P::Message, P::Theme, P::Renderer>>,
    window_manager: &mut WindowManager<P, C>,
    ui_caches: &mut FxHashMap<window::Id, user_interface::Cache>,
    is_window_opening: &mut bool,
    system_theme: &mut theme::Mode,
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    popup_manager: &mut popup::PopupManager<P, C>,
    pending_announcements: &mut Vec<String>,
) where
    P: Program,
    C: Compositor<Renderer = P::Renderer> + 'static,
    P::Theme: theme::Base,
{
    use crate::core::Renderer as _;
    use crate::runtime::clipboard;
    use crate::runtime::user_interface::{self, UserInterface};
    use crate::runtime::window;

    match action {
        Action::Output(message) => {
            messages.push(message);
        }
        Action::Clipboard(action) => match action {
            clipboard::Action::Read { kind, channel } => {
                clipboard.read(kind, move |result| {
                    let _ = channel.send(result);
                });
            }
            clipboard::Action::Write { content, channel } => {
                clipboard.write(content, move |result| {
                    let _ = channel.send(result);
                });
            }
            clipboard::Action::ReadPrimary { channel } => {
                clipboard.read_primary(move |result| {
                    let _ = channel.send(result);
                });
            }
            clipboard::Action::WritePrimary { text, channel } => {
                clipboard.write_primary(text, move |result| {
                    let _ = channel.send(result);
                });
            }
        },
        Action::Window(action) => match action {
            window::Action::Open(id, settings, channel) => {
                let monitor = window_manager.last_monitor();

                control_sender
                    .start_send(Control::CreateWindow {
                        id,
                        settings,
                        title: program.title(id),
                        scale_factor: program.scale_factor(id),
                        monitor,
                        on_open: channel,
                    })
                    .expect("Send control action");

                *is_window_opening = true;
            }
            window::Action::Close(id) => {
                let _ = ui_caches.remove(&id);
                let _ = interfaces.remove(&id);

                if window_manager.remove(id).is_some() {
                    events.push((id, core::Event::Window(core::window::Event::Closed)));
                    // A watch on the door looks again: what it follows may have gone.
                    #[cfg(all(feature = "automation", target_os = "linux"))]
                    automation::presented();
                }

                if window_manager.is_empty() {
                    *compositor = None;
                }
            }
            window::Action::GetOldest(channel) => {
                let id = window_manager.iter_mut().next().map(|(id, _window)| id);

                let _ = channel.send(id);
            }
            window::Action::GetLatest(channel) => {
                let id = window_manager.iter_mut().last().map(|(id, _window)| id);

                let _ = channel.send(id);
            }
            window::Action::Drag(id) => {
                if let Some(window) = window_manager.get_mut(id)
                    && window.raw.drag_window().is_ok()
                {
                    operation::focusable::release_pointer();
                }
            }
            window::Action::DragResize(id, direction) => {
                if let Some(window) = window_manager.get_mut(id)
                    && window
                        .raw
                        .drag_resize_window(conversion::resize_direction(direction))
                        .is_ok()
                {
                    operation::focusable::release_pointer();
                }
            }
            window::Action::Resize(id, size) => {
                if let Some(window) = window_manager.get_mut(id) {
                    let _ = window.raw.request_inner_size(
                        winit::dpi::LogicalSize {
                            width: size.width,
                            height: size.height,
                        }
                        .to_physical::<f32>(f64::from(window.state.scale_factor())),
                    );
                }
            }
            window::Action::AnimatedResize(id, width, height, duration_ms) => {
                if let Some(window) = window_manager.get_mut(id) {
                    #[cfg(all(
                        feature = "wayland",
                        any(
                            target_os = "linux",
                            target_os = "dragonfly",
                            target_os = "freebsd",
                            target_os = "netbsd",
                            target_os = "openbsd",
                        )
                    ))]
                    {
                        use winit::platform::wayland::WindowExtWayland;
                        let _ = window.raw.request_animated_resize(
                            width as i32,
                            height as i32,
                            duration_ms,
                        );
                    }
                    #[cfg(not(all(
                        feature = "wayland",
                        any(
                            target_os = "linux",
                            target_os = "dragonfly",
                            target_os = "freebsd",
                            target_os = "netbsd",
                            target_os = "openbsd",
                        )
                    )))]
                    {
                        // Fall back to instant resize on non-Wayland platforms
                        let _ = window.raw.request_inner_size(
                            winit::dpi::LogicalSize {
                                width: width as f32,
                                height: height as f32,
                            }
                            .to_physical::<f32>(f64::from(window.state.scale_factor())),
                        );
                    }
                }
            }
            window::Action::AnimatedResizeWithPosition(id, x, y, width, height, duration_ms) => {
                if let Some(window) = window_manager.get_mut(id) {
                    #[cfg(all(
                        feature = "wayland",
                        any(
                            target_os = "linux",
                            target_os = "dragonfly",
                            target_os = "freebsd",
                            target_os = "netbsd",
                            target_os = "openbsd",
                        )
                    ))]
                    {
                        use winit::platform::wayland::WindowExtWayland;
                        let _ = window.raw.request_animated_resize_with_position(
                            x,
                            y,
                            width as i32,
                            height as i32,
                            duration_ms,
                        );
                    }
                    #[cfg(not(all(
                        feature = "wayland",
                        any(
                            target_os = "linux",
                            target_os = "dragonfly",
                            target_os = "freebsd",
                            target_os = "netbsd",
                            target_os = "openbsd",
                        )
                    )))]
                    {
                        // Fall back to instant resize on non-Wayland platforms (position ignored)
                        let _ = window.raw.request_inner_size(
                            winit::dpi::LogicalSize {
                                width: width as f32,
                                height: height as f32,
                            }
                            .to_physical::<f32>(f64::from(window.state.scale_factor())),
                        );
                    }
                }
            }
            window::Action::SetMinSize(id, size) => {
                if let Some(window) = window_manager.get_mut(id) {
                    window.raw.set_min_inner_size(size.map(|size| {
                        winit::dpi::LogicalSize {
                            width: size.width,
                            height: size.height,
                        }
                        .to_physical::<f32>(f64::from(window.state.scale_factor()))
                    }));
                }
            }
            window::Action::SetMaxSize(id, size) => {
                if let Some(window) = window_manager.get_mut(id) {
                    window.raw.set_max_inner_size(size.map(|size| {
                        winit::dpi::LogicalSize {
                            width: size.width,
                            height: size.height,
                        }
                        .to_physical::<f32>(f64::from(window.state.scale_factor()))
                    }));
                }
            }
            window::Action::SetResizeIncrements(id, increments) => {
                if let Some(window) = window_manager.get_mut(id) {
                    window.raw.set_resize_increments(increments.map(|size| {
                        winit::dpi::LogicalSize {
                            width: size.width,
                            height: size.height,
                        }
                        .to_physical::<f32>(f64::from(window.state.scale_factor()))
                    }));
                }
            }
            window::Action::SetResizable(id, resizable) => {
                if let Some(window) = window_manager.get_mut(id) {
                    window.raw.set_resizable(resizable);
                }
            }
            window::Action::GetSize(id, channel) => {
                if let Some(window) = window_manager.get_mut(id) {
                    let size = window.logical_size();
                    let _ = channel.send(Size::new(size.width, size.height));
                }
            }
            window::Action::GetMaximized(id, channel) => {
                if let Some(window) = window_manager.get_mut(id) {
                    let _ = channel.send(window.raw.is_maximized());
                }
            }
            window::Action::SetAppCommands(id, commands) => {
                if let Some(window) = window_manager.get_mut(id) {
                    #[cfg(all(
                        feature = "wayland",
                        any(
                            target_os = "linux",
                            target_os = "dragonfly",
                            target_os = "freebsd",
                            target_os = "netbsd",
                            target_os = "openbsd",
                        )
                    ))]
                    {
                        use winit::platform::wayland::WindowExtWayland;
                        window
                            .raw
                            .set_app_commands(&conversion::app_commands(commands));
                    }
                    #[cfg(not(all(
                        feature = "wayland",
                        any(
                            target_os = "linux",
                            target_os = "dragonfly",
                            target_os = "freebsd",
                            target_os = "netbsd",
                            target_os = "openbsd",
                        )
                    )))]
                    {
                        let _ = (window, commands);
                    }
                }
            }
            window::Action::RequestAppPalette(id) => {
                if let Some(window) = window_manager.get_mut(id) {
                    #[cfg(all(
                        feature = "wayland",
                        any(
                            target_os = "linux",
                            target_os = "dragonfly",
                            target_os = "freebsd",
                            target_os = "netbsd",
                            target_os = "openbsd",
                        )
                    ))]
                    {
                        use winit::platform::wayland::WindowExtWayland;
                        window.raw.request_app_palette();
                    }
                    #[cfg(not(all(
                        feature = "wayland",
                        any(
                            target_os = "linux",
                            target_os = "dragonfly",
                            target_os = "freebsd",
                            target_os = "netbsd",
                            target_os = "openbsd",
                        )
                    )))]
                    {
                        let _ = window;
                    }
                }
            }
            window::Action::GetIdentity(id, channel) => {
                let identity = window_manager.get_mut(id).and_then(|window| {
                    #[cfg(all(
                        feature = "wayland",
                        any(
                            target_os = "linux",
                            target_os = "dragonfly",
                            target_os = "freebsd",
                            target_os = "netbsd",
                            target_os = "openbsd",
                        )
                    ))]
                    {
                        use winit::platform::wayland::WindowExtWayland;
                        window.raw.kora_identity().map(conversion::window_identity)
                    }
                    #[cfg(not(all(
                        feature = "wayland",
                        any(
                            target_os = "linux",
                            target_os = "dragonfly",
                            target_os = "freebsd",
                            target_os = "netbsd",
                            target_os = "openbsd",
                        )
                    )))]
                    {
                        let _ = window;
                        None
                    }
                });
                let _ = channel.send(identity);
            }
            window::Action::Maximize(id, maximized) => {
                if let Some(window) = window_manager.get_mut(id) {
                    window.raw.set_maximized(maximized);
                }
            }
            window::Action::GetMinimized(id, channel) => {
                if let Some(window) = window_manager.get_mut(id) {
                    let _ = channel.send(window.raw.is_minimized());
                }
            }
            window::Action::Minimize(id, minimized) => {
                if let Some(window) = window_manager.get_mut(id) {
                    window.raw.set_minimized(minimized);
                }
            }
            window::Action::GetPosition(id, channel) => {
                if let Some(window) = window_manager.get(id) {
                    let position = window
                        .raw
                        .outer_position()
                        .map(|position| {
                            let position = position.to_logical::<f32>(window.raw.scale_factor());

                            Point::new(position.x, position.y)
                        })
                        .ok();

                    let _ = channel.send(position);
                }
            }
            window::Action::GetScaleFactor(id, channel) => {
                if let Some(window) = window_manager.get_mut(id) {
                    let scale_factor = window.raw.scale_factor();

                    let _ = channel.send(scale_factor as f32);
                }
            }
            window::Action::Move(id, position) => {
                if let Some(window) = window_manager.get_mut(id) {
                    window.raw.set_outer_position(winit::dpi::LogicalPosition {
                        x: position.x,
                        y: position.y,
                    });
                }
            }
            window::Action::SetMode(id, mode) => {
                if let Some(window) = window_manager.get_mut(id) {
                    window.raw.set_visible(conversion::visible(mode));
                    window
                        .raw
                        .set_fullscreen(conversion::fullscreen(window.raw.current_monitor(), mode));
                }
            }
            window::Action::SetIcon(id, icon) => {
                if let Some(window) = window_manager.get_mut(id) {
                    window.raw.set_window_icon(conversion::icon(icon));
                }
            }
            window::Action::GetMode(id, channel) => {
                if let Some(window) = window_manager.get_mut(id) {
                    let mode = if window.raw.is_visible().unwrap_or(true) {
                        conversion::mode(window.raw.fullscreen())
                    } else {
                        core::window::Mode::Hidden
                    };

                    let _ = channel.send(mode);
                }
            }
            window::Action::ToggleMaximize(id) => {
                if let Some(window) = window_manager.get_mut(id) {
                    window.raw.set_maximized(!window.raw.is_maximized());
                }
            }
            window::Action::ToggleDecorations(id) => {
                if let Some(window) = window_manager.get_mut(id) {
                    window.raw.set_decorations(!window.raw.is_decorated());
                }
            }
            window::Action::RequestUserAttention(id, attention_type) => {
                if let Some(window) = window_manager.get_mut(id) {
                    window
                        .raw
                        .request_user_attention(attention_type.map(conversion::user_attention));
                }
            }
            window::Action::GainFocus(id) => {
                if let Some(window) = window_manager.get_mut(id) {
                    window.raw.focus_window();
                }
            }
            window::Action::RequestActivationToken(id, channel) => {
                let Some(window) = window_manager.get_mut(id) else {
                    let _ = channel.send(None);
                    return;
                };
                #[cfg(all(
                    any(feature = "x11", feature = "wayland"),
                    any(
                        target_os = "linux",
                        target_os = "dragonfly",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                    )
                ))]
                {
                    use winit::platform::startup_notify::WindowExtStartupNotify;
                    match window.raw.request_activation_token() {
                        // Delivered as `ActivationTokenDone`.
                        Ok(serial) => window.activation_tokens.push((serial, channel)),
                        Err(_) => {
                            let _ = channel.send(None);
                        }
                    }
                }
                #[cfg(not(all(
                    any(feature = "x11", feature = "wayland"),
                    any(
                        target_os = "linux",
                        target_os = "dragonfly",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                    )
                )))]
                {
                    let _ = window;
                    let _ = channel.send(None);
                }
            }
            window::Action::Activate(id, token) => {
                if let Some(window) = window_manager.get_mut(id) {
                    #[cfg(all(
                        any(feature = "x11", feature = "wayland"),
                        any(
                            target_os = "linux",
                            target_os = "dragonfly",
                            target_os = "freebsd",
                            target_os = "netbsd",
                            target_os = "openbsd",
                        )
                    ))]
                    {
                        use winit::platform::startup_notify::WindowExtStartupNotify;
                        window
                            .raw
                            .activate_with_token(winit::window::ActivationToken::from_raw(token));
                    }
                    #[cfg(not(all(
                        any(feature = "x11", feature = "wayland"),
                        any(
                            target_os = "linux",
                            target_os = "dragonfly",
                            target_os = "freebsd",
                            target_os = "netbsd",
                            target_os = "openbsd",
                        )
                    )))]
                    {
                        let _ = token;
                        window.raw.focus_window();
                    }
                }
            }
            window::Action::SetKeyboardShortcutsInhibit(id, inhibit) => {
                #[cfg(all(target_os = "linux", feature = "wayland"))]
                if let Some(window) = window_manager.get_mut(id) {
                    use winit::platform::wayland::WindowExtWayland;
                    window.raw.set_keyboard_shortcuts_inhibit(inhibit);
                }
                #[cfg(not(all(target_os = "linux", feature = "wayland")))]
                let _ = (id, inhibit);
            }
            window::Action::SetLevel(id, level) => {
                if let Some(window) = window_manager.get_mut(id) {
                    window.raw.set_window_level(conversion::window_level(level));
                }
            }
            window::Action::LockPointer(id, lock, channel) => {
                let held = window_manager.get_mut(id).is_some_and(|window| {
                    use winit::window::CursorGrabMode;
                    let held = if lock {
                        window
                            .raw
                            .set_cursor_grab(CursorGrabMode::Locked)
                            .or_else(|_| window.raw.set_cursor_grab(CursorGrabMode::Confined))
                            .is_ok()
                    } else {
                        let _ = window.raw.set_cursor_grab(CursorGrabMode::None);
                        false
                    };
                    window.pointer_locked = held;
                    held
                });
                let _ = channel.send(held);
            }
            window::Action::ShowSystemMenu(id) => {
                if let Some(window) = window_manager.get_mut(id)
                    && let mouse::Cursor::Available(point) = window.state.cursor().land()
                {
                    window.raw.show_window_menu(winit::dpi::LogicalPosition {
                        x: point.x,
                        y: point.y,
                    });
                }
            }
            window::Action::GetRawId(id, channel) => {
                if let Some(window) = window_manager.get_mut(id) {
                    let _ = channel.send(window.raw.id().into());
                }
            }
            window::Action::Run(id, f) => {
                if let Some(window) = window_manager.get_mut(id) {
                    f(window);
                }
            }
            window::Action::Screenshot(id, channel) => {
                if let Some(window) = window_manager.get_mut(id)
                    && let Some(compositor) = compositor
                {
                    let bytes = compositor.screenshot(
                        &mut window.renderer,
                        window.state.viewport(),
                        window.state.background_color(),
                    );

                    let _ = channel.send(core::window::Screenshot::new(
                        bytes,
                        window.state.physical_size(),
                        window.state.scale_factor(),
                    ));
                }
            }
            window::Action::EnableMousePassthrough(id) => {
                if let Some(window) = window_manager.get_mut(id) {
                    let _ = window.raw.set_cursor_hittest(false);
                }
            }
            window::Action::DisableMousePassthrough(id) => {
                if let Some(window) = window_manager.get_mut(id) {
                    let _ = window.raw.set_cursor_hittest(true);
                }
            }
            window::Action::GetMonitorSize(id, channel) => {
                if let Some(window) = window_manager.get(id) {
                    let size = window.raw.current_monitor().map(|monitor| {
                        let scale = window.state.scale_factor();
                        let size = monitor.size().to_logical(f64::from(scale));

                        Size::new(size.width, size.height)
                    });

                    let _ = channel.send(size);
                }
            }
            window::Action::SetAllowAutomaticTabbing(enabled) => {
                control_sender
                    .start_send(Control::SetAutomaticWindowTabbing(enabled))
                    .expect("Send control action");
            }
            window::Action::RedrawAll => {
                for (_id, window) in window_manager.iter_mut() {
                    window.request_frame("redraw all");
                }
            }
            window::Action::RelayoutAll => {
                for (id, window) in window_manager.iter_mut() {
                    if let Some(ui) = interfaces.remove(&id) {
                        let _ = interfaces.insert(
                            id,
                            ui.relayout(window.state.logical_size(), &mut window.renderer),
                        );
                    }

                    window.request_frame("relayout");
                }
            }
            window::Action::EmbedToplevelByPid(
                id,
                pid,
                app_id,
                x,
                y,
                width,
                height,
                interactive,
                channel,
            ) => {
                #[cfg(all(
                    feature = "wayland",
                    any(
                        target_os = "linux",
                        target_os = "dragonfly",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                    )
                ))]
                {
                    use winit::platform::wayland::WindowExtWayland;
                    if let Some(window) = window_manager.get_mut(id) {
                        let result = window.raw.embed_toplevel_by_pid(
                            pid,
                            &app_id,
                            x,
                            y,
                            width,
                            height,
                            interactive,
                        );
                        let _ = channel.send(result);
                    } else {
                        let _ = channel.send(None);
                    }
                }
                #[cfg(not(all(
                    feature = "wayland",
                    any(
                        target_os = "linux",
                        target_os = "dragonfly",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                    )
                )))]
                {
                    // Embedding not supported on non-Wayland platforms
                    let _ = channel.send(None);
                }
            }
            window::Action::SetEmbedGeometry(id, embed_id, x, y, width, height) => {
                #[cfg(all(
                    feature = "wayland",
                    any(
                        target_os = "linux",
                        target_os = "dragonfly",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                    )
                ))]
                {
                    use winit::platform::wayland::WindowExtWayland;
                    if let Some(window) = window_manager.get_mut(id) {
                        let _ = window.raw.set_embed_geometry(embed_id, x, y, width, height);
                    }
                }
            }
            window::Action::SetEmbedAnchor(
                id,
                embed_id,
                anchor,
                margin_top,
                margin_right,
                margin_bottom,
                margin_left,
                width,
                height,
            ) => {
                #[cfg(all(
                    feature = "wayland",
                    any(
                        target_os = "linux",
                        target_os = "dragonfly",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                    )
                ))]
                {
                    use winit::platform::wayland::WindowExtWayland;
                    if let Some(window) = window_manager.get_mut(id) {
                        let _ = window.raw.set_embed_anchor(
                            embed_id,
                            anchor,
                            margin_top,
                            margin_right,
                            margin_bottom,
                            margin_left,
                            width,
                            height,
                        );
                    }
                }
            }
            window::Action::SetEmbedCornerRadius(
                id,
                embed_id,
                top_left,
                top_right,
                bottom_right,
                bottom_left,
            ) => {
                #[cfg(all(
                    feature = "wayland",
                    any(
                        target_os = "linux",
                        target_os = "dragonfly",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                    )
                ))]
                {
                    use winit::platform::wayland::WindowExtWayland;
                    if let Some(window) = window_manager.get_mut(id) {
                        let _ = window.raw.set_embed_corner_radius(
                            embed_id,
                            top_left,
                            top_right,
                            bottom_right,
                            bottom_left,
                        );
                    }
                }
            }
            window::Action::SetEmbedInteractive(id, embed_id, interactive) => {
                #[cfg(all(
                    feature = "wayland",
                    any(
                        target_os = "linux",
                        target_os = "dragonfly",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                    )
                ))]
                {
                    use winit::platform::wayland::WindowExtWayland;
                    if let Some(window) = window_manager.get_mut(id) {
                        let _ = window.raw.set_embed_interactive(embed_id, interactive);
                    }
                }
            }
            window::Action::RemoveEmbed(id, embed_id) => {
                #[cfg(all(
                    feature = "wayland",
                    any(
                        target_os = "linux",
                        target_os = "dragonfly",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                    )
                ))]
                {
                    use winit::platform::wayland::WindowExtWayland;
                    if let Some(window) = window_manager.get_mut(id) {
                        let _ = window.raw.remove_embed(embed_id);
                    }
                }
            }
            window::Action::SetCornerRadius(id, top_left, top_right, bottom_right, bottom_left) => {
                #[cfg(all(
                    feature = "wayland",
                    any(
                        target_os = "linux",
                        target_os = "dragonfly",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                    )
                ))]
                {
                    use winit::platform::wayland::WindowExtWayland;
                    if let Some(window) = window_manager.get_mut(id) {
                        let _ = window.raw.set_corner_radius(
                            top_left,
                            top_right,
                            bottom_right,
                            bottom_left,
                        );
                    }
                }
            }
            window::Action::SetBackdropColor(id, r, g, b, a) => {
                #[cfg(all(
                    feature = "wayland",
                    any(
                        target_os = "linux",
                        target_os = "dragonfly",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                    )
                ))]
                {
                    use winit::platform::wayland::WindowExtWayland;
                    if let Some(window) = window_manager.get_mut(id) {
                        let _ = window.raw.set_backdrop_color(r, g, b, a);
                    }
                }
            }
            window::Action::SetBlur(id, blur) => {
                if let Some(window) = window_manager.get_mut(id) {
                    window.raw.set_blur(blur);
                }
            }
            window::Action::RegisterSpecialAction(id, is_default) => {
                #[cfg(all(
                    feature = "wayland",
                    any(
                        target_os = "linux",
                        target_os = "dragonfly",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                    )
                ))]
                {
                    use winit::platform::wayland::WindowExtWayland;
                    if let Some(window) = window_manager.get_mut(id) {
                        let _ = window.raw.register_special_action(is_default);
                    }
                }
            }
            window::Action::UnregisterSpecialAction(id) => {
                #[cfg(all(
                    feature = "wayland",
                    any(
                        target_os = "linux",
                        target_os = "dragonfly",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                    )
                ))]
                {
                    use winit::platform::wayland::WindowExtWayland;
                    if let Some(window) = window_manager.get_mut(id) {
                        let _ = window.raw.unregister_special_action();
                    }
                }
            }
            window::Action::GetHaloHeaderOverlay(id, channel) => {
                if let Some(window) = window_manager.get_mut(id) {
                    #[cfg(all(
                        feature = "wayland",
                        any(
                            target_os = "linux",
                            target_os = "dragonfly",
                            target_os = "freebsd",
                            target_os = "netbsd",
                            target_os = "openbsd",
                        )
                    ))]
                    let overlay = {
                        use winit::platform::wayland::WindowExtWayland;
                        window.raw.is_halo_header_overlay()
                    };
                    #[cfg(not(all(
                        feature = "wayland",
                        any(
                            target_os = "linux",
                            target_os = "dragonfly",
                            target_os = "freebsd",
                            target_os = "netbsd",
                            target_os = "openbsd",
                        )
                    )))]
                    let overlay = {
                        let _ = window;
                        false
                    };

                    let _ = channel.send(overlay);
                }
            }
        },
        Action::System(action) => match action {
            system::Action::GetInformation(_channel) => {
                #[cfg(feature = "sysinfo")]
                {
                    if let Some(compositor) = compositor {
                        let graphics_info = compositor.information();

                        let _ = std::thread::spawn(move || {
                            let information = system_information(graphics_info);

                            let _ = _channel.send(information);
                        });
                    }
                }
            }
            system::Action::GetTheme(channel) => {
                let _ = channel.send(*system_theme);
            }
            system::Action::NotifyTheme(mode) => {
                if mode != *system_theme {
                    *system_theme = mode;

                    runtime.broadcast(subscription::Event::SystemThemeChanged(mode));
                }

                let Some(theme) = conversion::window_theme(mode) else {
                    return;
                };

                for (_id, window) in window_manager.iter_mut() {
                    if window.state.update(
                        program,
                        &window.raw,
                        &winit::event::WindowEvent::ThemeChanged(theme),
                    ) {
                        window.request_frame("theme");
                    }
                }
            }
        },
        Action::Widget(operation) => {
            let mut current_operation = Some(operation);

            while let Some(mut operation) = current_operation.take() {
                for (id, ui) in interfaces.iter_mut() {
                    if let Some(window) = window_manager.get_mut(*id) {
                        ui.operate(&window.renderer, operation.as_mut());
                    }
                }

                match operation.finish() {
                    operation::Outcome::None => {}
                    operation::Outcome::Some(()) => {}
                    operation::Outcome::Chain(next) => {
                        current_operation = Some(next);
                    }
                }
            }

            // If any focus operation changed focus, broadcast FocusChanged
            if take_focus_dirty() {
                for (id, _) in window_manager.iter_mut() {
                    runtime.broadcast(subscription::Event::Interaction {
                        window: id,
                        event: core::Event::Focus(core::focus::Event::FocusChanged),
                        status: core::event::Status::Ignored,
                    });
                }
            }

            // Redraw all windows
            for (_, window) in window_manager.iter_mut() {
                window.request_frame("theme");
            }
        }
        Action::Image(action) => match action {
            image::Action::Allocate(handle, sender) => {
                // TODO: Shared image cache in compositor
                if let Some((_id, window)) = window_manager.iter_mut().next() {
                    window.renderer.allocate_image(&handle, move |allocation| {
                        let _ = sender.send(allocation);
                    });
                }
            }
        },
        Action::Event { window, event } => {
            events.push((window, event));
        }
        Action::LoadFont { bytes, channel } => {
            if let Some(compositor) = compositor {
                // TODO: Error handling (?)
                compositor.load_font(bytes.clone());

                let _ = channel.send(Ok(()));
            }
        }
        Action::Tick => {
            for (_id, window) in window_manager.iter_mut() {
                window.renderer.tick();
            }
            #[cfg(all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            ))]
            for (_id, popup) in popup_manager.iter_mut() {
                if let Some(renderer) = &mut popup.renderer {
                    renderer.tick();
                }
            }
        }
        Action::Reload => {
            for (id, window) in window_manager.iter_mut() {
                let Some(ui) = interfaces.remove(&id) else {
                    continue;
                };

                let cache = ui.into_cache();
                let size = window.logical_size();

                let _ = interfaces.insert(
                    id,
                    build_user_interface(program, cache, &mut window.renderer, size, id),
                );

                window.request_frame("rebuild");
            }
        }
        Action::Announce(text) => {
            pending_announcements.push(text);
        }
        Action::Exit => {
            control_sender
                .start_send(Control::Exit)
                .expect("Send control action");
        }
        #[cfg(all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        ))]
        Action::PlatformSpecific(action) => {
            use crate::runtime::platform_specific;

            match action {
                platform_specific::Action::Wayland(wayland_action) => {
                    use crate::runtime::platform_specific::wayland::{
                        Action as WaylandAction, popup,
                    };

                    match wayland_action {
                        WaylandAction::Popup(popup_action) => match popup_action {
                            popup::Action::Show { settings } => {
                                // A window parent, else a popup to nest under; winit needs the
                                // root toplevel's ID either way.
                                let (parent, root_winit_id) = match window_manager
                                    .get(settings.parent)
                                {
                                    Some(parent_window) => (
                                        crate::popup::PopupParent::window(settings.parent),
                                        parent_window.raw.id(),
                                    ),
                                    None => {
                                        let nested =
                                            match popup_manager.parent_popup(settings.parent) {
                                                Ok(parent) => window_manager
                                                    .get(parent.root_window)
                                                    .map(|root| (parent, root.raw.id()))
                                                    .ok_or("its root window is gone"),
                                                Err(crate::popup::ParentError::NotMapped) => {
                                                    Err("it isn't drawn yet")
                                                }
                                                Err(crate::popup::ParentError::NotFound) => {
                                                    tracing::warn!(
                                                        "Parent window {:?} not found for popup",
                                                        settings.parent
                                                    );
                                                    return;
                                                }
                                            };
                                        match nested {
                                            Ok(nested) => nested,
                                            Err(reason) => {
                                                tracing::warn!(
                                                    "Can't nest popup {:?} under popup {:?}: {reason}",
                                                    settings.id,
                                                    settings.parent
                                                );
                                                // Never shown; tell the app so it stops counting
                                                // it as open.
                                                events.push((
                                                    settings.id,
                                                    core::Event::Window(
                                                        core::window::Event::Closed,
                                                    ),
                                                ));
                                                return;
                                            }
                                        }
                                    }
                                };

                                // Destroy any existing popups for this parent, each subtree
                                // leaf-first.
                                //
                                // Keyed off the map key, NOT `Popup::winit_popup_id`: the
                                // entry is inserted with that field `None` and only filled
                                // in at `configure`, so a popup replaced before the
                                // compositor's first configure would be dropped from the
                                // manager with its xdg_popup never destroyed. It stays
                                // mapped and grabbed, and the next popup asking for a grab
                                // is then not a child of the topmost popup --
                                // `xdg_wm_base.not_the_topmost_popup`, which kills the
                                // client. The key is the winit popup id (see the
                                // `PopupCreated` insert), so it's always right.
                                let existing = popup_manager.subtrees_leaf_first(
                                    popup_manager
                                        .iter()
                                        .filter(|(_, p)| {
                                            p.parent_popup == parent.popup
                                                && p.parent_id == settings.parent
                                        })
                                        .map(|(id, _)| *id),
                                );
                                destroy_popups(
                                    existing,
                                    popup_manager,
                                    interfaces,
                                    ui_caches,
                                    events,
                                    control_sender,
                                );

                                // Determine popup size: use explicit size or auto-measure content
                                let anchor_rect = settings.positioner.anchor_rect;
                                let shadow_pad = settings.positioner.shadow_padding;
                                let (size, window_geometry) =
                                    if let Some(size) = settings.positioner.size {
                                        (size, settings.positioner.window_geometry)
                                    } else if let Some(comp) = compositor.as_mut() {
                                        // Fitted to its content: measured now, and kept so on
                                        // every frame it draws.
                                        let mut measure_renderer = comp.create_renderer();
                                        let popup_view = program.view(settings.id);
                                        let max_size = settings.positioner.size_limits.max();
                                        let ui = UserInterface::build(
                                            popup_view,
                                            max_size,
                                            user_interface::Cache::default(),
                                            &mut measure_renderer,
                                        );
                                        let (w, h) = popup::fitted_size(ui.content_size());
                                        // Compute window_geometry from shadow_padding
                                        let wg = if shadow_pad > 0 {
                                            let sp = shadow_pad as i32;
                                            let inner_w = w as i32 - 2 * sp;
                                            let inner_h = h as i32 - 2 * sp;
                                            if inner_w > 0 && inner_h > 0 {
                                                Some((sp, sp, inner_w, inner_h))
                                            } else {
                                                None
                                            }
                                        } else {
                                            settings.positioner.window_geometry
                                        };
                                        ((w, h), wg)
                                    } else {
                                        ((200, 200), settings.positioner.window_geometry)
                                    };

                                control_sender
                                    .start_send(Control::CreatePopup {
                                        id: settings.id,
                                        parent,
                                        root_winit_id,
                                        size,
                                        anchor_rect: (
                                            anchor_rect.x,
                                            anchor_rect.y,
                                            anchor_rect.width,
                                            anchor_rect.height,
                                        ),
                                        anchor: settings.positioner.anchor as u32,
                                        gravity: settings.positioner.gravity as u32,
                                        offset: settings.positioner.offset,
                                        constraint_adjustment: settings
                                            .positioner
                                            .constraint_adjustment,
                                        grab: settings.grab,
                                        blur: settings.blur,
                                        blur_style: popup::blur_style(settings.id),
                                        shadow: settings.shadow,
                                        corner_radius: settings.corner_radius,
                                        window_geometry,
                                        tooltip_offset: settings.tooltip_offset,
                                        tooltip_anchor: settings.tooltip_anchor,
                                        tooltip_delay_ms: settings.tooltip_delay_ms,
                                    })
                                    .expect("Send control action");
                                popup_manager
                                    .request(settings.id, settings.positioner.fit_within());
                                // The app's opt-in, taken as the popup is asked for.
                                let _ = popup_manager.set_keyboard_input(
                                    settings.id,
                                    popup::takes_keyboard_input(settings.id),
                                );

                                *is_window_opening = true;
                            }
                            popup::Action::Hide { id } => {
                                // Close the popup and those nested under it - remove from
                                // popup_manager and destroy the winit surfaces
                                let _ = ui_caches.remove(&id);
                                let _ = interfaces.remove(&id);

                                if let Some(popup_id) =
                                    popup_manager.find_by_iced_id(id).map(|p| p.id)
                                {
                                    let doomed = popup_manager.subtrees_leaf_first([popup_id]);
                                    destroy_popups(
                                        doomed,
                                        popup_manager,
                                        interfaces,
                                        ui_caches,
                                        events,
                                        control_sender,
                                    );
                                } else {
                                    tracing::warn!("Popup {:?} not found in popup_manager", id);
                                }
                            }
                            popup::Action::Resize { id, width, height } => {
                                if let Some(comp) = compositor.as_mut()
                                    && let Some((winit_id, root_window)) =
                                        popup_manager.resize(id, width, height, comp)
                                {
                                    let _ = control_sender.start_send(Control::ResizePopup {
                                        winit_popup_id: winit_id,
                                        width,
                                        height,
                                    });

                                    if let Some(root) = window_manager.get_mut(root_window) {
                                        root.request_frame("popup");
                                    }
                                }
                            }
                            popup::Action::Reposition {
                                id: _,
                                positioner: _,
                            } => {
                                // Reposition is only supported on Wayland via xdg_popup.reposition
                                // Not applicable for winit popup manager
                            }
                        },
                    }
                }
            }
        }
        #[cfg(not(all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        )))]
        Action::PlatformSpecific(action) => {
            // Platform-specific actions not supported on this platform
            let _ = action;
        }
    }
}

/// Build the user interface for every window.
pub fn build_user_interfaces<'a, P: Program, C>(
    program: &'a program::Instance<P>,
    window_manager: &mut WindowManager<P, C>,
    mut cached_user_interfaces: FxHashMap<window::Id, user_interface::Cache>,
) -> FxHashMap<window::Id, UserInterface<'a, P::Message, P::Theme, P::Renderer>>
where
    C: Compositor<Renderer = P::Renderer>,
    P::Theme: theme::Base,
{
    #[cfg(feature = "hinting")]
    use crate::core::Renderer as _;

    for (id, window) in window_manager.iter_mut() {
        window.state.synchronize(program, id, &window.raw);

        #[cfg(feature = "hinting")]
        window.renderer.hint(window.state.scale_factor());
    }

    debug::theme_changed(|| {
        window_manager
            .first()
            .and_then(|window| theme::Base::palette(window.state.theme()))
    });

    cached_user_interfaces
        .drain()
        .filter_map(|(id, cache)| {
            let window = window_manager.get_mut(id)?;

            Some((
                id,
                build_user_interface(
                    program,
                    cache,
                    &mut window.renderer,
                    window.state.logical_size(),
                    id,
                ),
            ))
        })
        .collect()
}

/// Returns true if the provided event should cause a [`Program`] to
/// exit.
pub fn user_force_quit(
    event: &winit::event::WindowEvent,
    _modifiers: winit::keyboard::ModifiersState,
) -> bool {
    match event {
        #[cfg(target_os = "macos")]
        winit::event::WindowEvent::KeyboardInput {
            event:
                winit::event::KeyEvent {
                    logical_key: winit::keyboard::Key::Character(c),
                    state: winit::event::ElementState::Pressed,
                    ..
                },
            ..
        } if c == "q" && _modifiers.super_key() => true,
        _ => false,
    }
}

#[cfg(feature = "sysinfo")]
fn system_information(graphics: compositor::Information) -> system::Information {
    use sysinfo::{Process, System};

    let mut system = System::new_all();
    system.refresh_all();

    let cpu_brand = system
        .cpus()
        .first()
        .map(|cpu| cpu.brand().to_string())
        .unwrap_or_default();

    let memory_used = sysinfo::get_current_pid()
        .and_then(|pid| system.process(pid).ok_or("Process not found"))
        .map(Process::memory)
        .ok();

    system::Information {
        system_name: System::name(),
        system_kernel: System::kernel_version(),
        system_version: System::long_os_version(),
        system_short_version: System::os_version(),
        cpu_brand,
        cpu_cores: system.physical_core_count(),
        memory_total: system.total_memory(),
        memory_used,
        graphics_adapter: graphics.adapter,
        graphics_backend: graphics.backend,
    }
}

/// Pre-process any [`DndIcon::Element`] variants in the clipboard's DnD
/// requests by rendering them offscreen and replacing them with
/// [`DndIcon::Pixels`].
///
/// This must be called *before* `run_clipboard`, while the compositor and
/// window state (`viewport`, `theme`, `text_color`) are still available.
fn resolve_dnd_icon_elements<P, C>(
    clipboard_requests: &mut core::Clipboard,
    compositor: &mut C,
    viewport: &graphics::Viewport,
    icon_scale: conversion::DragIconScale,
    theme: &P::Theme,
    text_color: core::Color,
) where
    P: Program + 'static,
    P::Theme: theme::Base + 'static,
    C: Compositor<Renderer = P::Renderer>,
    P::Renderer: 'static,
{
    if !clipboard_requests.dnd_requests.is_empty() {
        tracing::trace!(
            count = clipboard_requests.dnd_requests.len(),
            "resolve_dnd_icon_elements: processing {} DnD requests",
            clipboard_requests.dnd_requests.len()
        );
    }
    for req in &mut clipboard_requests.dnd_requests {
        if let core::dnd::Request::StartDrag { icon, .. } = req {
            let needs_render = matches!(icon, Some(core::dnd::DndIcon::Element(_)));
            if needs_render {
                // Take the Element icon out of the request.
                let Some(core::dnd::DndIcon::Element(elem_icon)) = icon.take() else {
                    unreachable!()
                };

                // Downcast to the program's concrete types.
                if let Some((mut element, state)) = elem_icon.downcast::<P::Theme, P::Renderer>() {
                    // Create a fresh offscreen renderer.
                    let mut icon_renderer = compositor.create_renderer();

                    // Layout the element to determine its natural size.
                    let lim = core::layout::Limits::new(
                        core::Size::new(1.0, 1.0),
                        core::Size::new(
                            viewport.physical_width() as f32,
                            viewport.physical_height() as f32,
                        ),
                    );

                    let mut tree = core::widget::Tree {
                        tag: element.as_widget().tag(),
                        state,
                        children: element.as_widget().children(),
                    };

                    let layout_node =
                        element
                            .as_widget_mut()
                            .layout(&mut tree, &icon_renderer, &lim);

                    let size = lim.resolve(
                        core::Length::Shrink,
                        core::Length::Shrink,
                        layout_node.size(),
                    );

                    // Convert logical size to physical size using our icon scale.
                    let physical = icon_scale.buffer_size(size);
                    let icon_viewport =
                        graphics::Viewport::with_physical_size(physical, icon_scale.draw);

                    // Build a UserInterface for the element and draw it.
                    let mut ui = UserInterface::build(
                        element,
                        size,
                        user_interface::Cache::default(),
                        &mut icon_renderer,
                    );
                    ui.draw(
                        &mut icon_renderer,
                        theme,
                        &renderer::Style { text_color },
                        core::mouse::Cursor::Unavailable,
                    );

                    // Screenshot to RGBA, then convert to pre-multiplied ARGB.
                    let mut bytes = compositor.screenshot(
                        &mut icon_renderer,
                        &icon_viewport,
                        core::Color::TRANSPARENT,
                    );
                    for pix in bytes.as_chunks_mut::<4>().0 {
                        // RGBA → ARGB (little-endian pre-multiplied)
                        pix.swap(0, 2);
                    }

                    let w = icon_viewport.physical_width();
                    let h = icon_viewport.physical_height();
                    let scale_int = icon_scale.buffer;

                    tracing::debug!(
                        w,
                        h,
                        scale = scale_int,
                        bytes_len = bytes.len(),
                        logical_w = size.width,
                        logical_h = size.height,
                        "resolve_dnd_icon_elements: rendered icon to pixels"
                    );

                    *icon = Some(core::dnd::DndIcon::Pixels {
                        width: w,
                        height: h,
                        pixels: bytes,
                        scale: scale_int,
                    });
                } else {
                    tracing::warn!("resolve_dnd_icon_elements: failed to downcast DndIconSurface");
                }
            }
        }
    }
}

fn run_clipboard<Message: Send>(
    proxy: &mut Proxy<Message>,
    clipboard: &mut Clipboard,
    requests: core::Clipboard,
    window: window::Id,
    raw_window: Option<&winit::window::Window>,
) {
    for kind in requests.reads {
        let proxy = proxy.clone();

        clipboard.read(kind, move |result| {
            proxy.send_action(Action::Event {
                window,
                event: core::Event::Clipboard(core::clipboard::Event::Read(result.map(Arc::new))),
            });
        });
    }

    if let Some(content) = requests.write {
        let proxy = proxy.clone();

        clipboard.write(content, move |result| {
            proxy.send_action(Action::Event {
                window,
                event: core::Event::Clipboard(core::clipboard::Event::Written(result)),
            });
        });
    }

    if requests.primary_reads {
        let proxy = proxy.clone();

        clipboard.read_primary(move |result| {
            proxy.send_action(Action::Event {
                window,
                event: core::Event::Clipboard(core::clipboard::Event::PrimaryRead(
                    result.map(Arc::new),
                )),
            });
        });
    }

    if let Some(text) = requests.primary_write {
        let proxy = proxy.clone();

        clipboard.write_primary(text, move |result| {
            proxy.send_action(Action::Event {
                window,
                event: core::Event::Clipboard(core::clipboard::Event::PrimaryWritten(result)),
            });
        });
    }

    // Process DnD requests.
    if !requests.dnd_requests.is_empty() {
        tracing::trace!(
            dnd_requests_count = requests.dnd_requests.len(),
            has_raw_window = raw_window.is_some(),
            "run_clipboard: has DnD requests to process"
        );
    }
    #[cfg(all(
        feature = "wayland",
        any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
        )
    ))]
    if !requests.dnd_requests.is_empty() {
        tracing::trace!(
            count = requests.dnd_requests.len(),
            "run_clipboard: processing DnD requests"
        );
        if let Some(raw) = raw_window {
            use winit::platform::wayland::WindowExtWayland;
            for req in requests.dnd_requests {
                match req {
                    core::dnd::Request::StartDrag {
                        mime_types,
                        actions,
                        data,
                        icon,
                        ..
                    } => {
                        let action_bits = actions.bits();
                        // By this point, Element icons should already have been
                        // resolved to Pixels by `resolve_dnd_icon_elements`.
                        let icon_data = match icon {
                            Some(core::dnd::DndIcon::Pixels {
                                width,
                                height,
                                pixels,
                                scale,
                            }) => Some((width, height, pixels, scale)),
                            Some(core::dnd::DndIcon::Element(_)) => {
                                tracing::error!(
                                    "DnD: Element icon was not resolved to pixels before run_clipboard!"
                                );
                                None
                            }
                            None => None,
                        };
                        let has_icon = icon_data.is_some();
                        let icon_dims = icon_data
                            .as_ref()
                            .map(|(w, h, _, s)| format!("{}x{} scale={}", w, h, s));
                        let (ok, _mime_types, _data) =
                            raw.start_drag(mime_types, action_bits, data, icon_data);
                        if ok {
                            tracing::trace!(has_icon, ?icon_dims, "DnD: start_drag succeeded");
                        } else {
                            tracing::warn!(has_icon, ?icon_dims, "DnD: start_drag failed");
                            // The widget waits for the end of a drag that never began.
                            let cancelled = core::dnd::SourceEvent::Cancelled;
                            proxy.send_action(Action::Event {
                                window,
                                event: core::Event::Dnd(core::dnd::Event::SourceEvent(cancelled)),
                            });
                        }
                    }
                    core::dnd::Request::AcceptMimeType(mime) => {
                        raw.dnd_accept_mime_type(mime.as_deref());
                    }
                    core::dnd::Request::SetActions { actions, preferred } => {
                        raw.dnd_set_actions(actions.bits(), preferred.bits());
                    }
                    core::dnd::Request::RequestData { mime_type } => {
                        raw.dnd_request_data(&mime_type);
                    }
                    core::dnd::Request::FinishDnd => {
                        raw.dnd_finish();
                    }
                    core::dnd::Request::EndDnd => {
                        // EndDnd is handled by the compositor when the drag finishes
                    }
                }
            }
        }
    }
}

/// Ctrl+K (Cmd+K on macOS), the shell's command palette shortcut, by the key's
/// Latin letter so other layouts reach it too.
fn is_palette_shortcut(event: &crate::core::Event) -> bool {
    let crate::core::Event::Keyboard(crate::core::keyboard::Event::KeyPressed {
        key,
        physical_key,
        modifiers,
        ..
    }) = event
    else {
        return false;
    };
    modifiers.command()
        && !modifiers.shift()
        && !modifiers.alt()
        && key.to_latin(*physical_key) == Some('k')
}

/// A shortcut no widget took asks the shell for the window's palette, so it
/// works from a text field and in apps that never bind it.
fn request_app_palette(window: &winit::window::Window) {
    #[cfg(all(
        feature = "wayland",
        any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
        )
    ))]
    {
        use winit::platform::wayland::WindowExtWayland;
        window.request_app_palette();
    }
    #[cfg(not(all(
        feature = "wayland",
        any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
        )
    )))]
    {
        let _ = window;
    }
}

/// The window's outer frame and content area on screen, in physical pixels.
#[cfg(feature = "a11y")]
fn a11y_window_bounds(
    window: &winit::window::Window,
) -> Option<(core::Rectangle, core::Rectangle)> {
    let outer_position = window.outer_position().ok()?;
    let inner_position = window.inner_position().ok()?;
    let outer_size = window.outer_size();
    let inner_size = window.inner_size();

    Some((
        core::Rectangle::new(
            core::Point::new(outer_position.x as f32, outer_position.y as f32),
            core::Size::new(outer_size.width as f32, outer_size.height as f32),
        ),
        core::Rectangle::new(
            core::Point::new(inner_position.x as f32, inner_position.y as f32),
            core::Size::new(inner_size.width as f32, inner_size.height as f32),
        ),
    ))
}

/// Picks the control flow to apply when `new` is requested while `current` is set.
///
/// A pending `WaitUntil` that is still in the future is kept when it is earlier than
/// `new`, or when `new` is `Wait`. One that has already passed is replaced: winit
/// keeps waking the loop until its time is reached again.
fn merge_control_flow(
    current: winit::event_loop::ControlFlow,
    new: winit::event_loop::ControlFlow,
    now: Instant,
) -> winit::event_loop::ControlFlow {
    use winit::event_loop::ControlFlow;

    match (current, new) {
        (ControlFlow::WaitUntil(current), ControlFlow::WaitUntil(new))
            if current > now && current < new =>
        {
            ControlFlow::WaitUntil(current)
        }
        (ControlFlow::WaitUntil(current), ControlFlow::Wait) if current > now => {
            ControlFlow::WaitUntil(current)
        }
        _ => new,
    }
}

/// Marks the first frame any window presents in the system trace.
fn first_present() {
    static MARKED: std::sync::Once = std::sync::Once::new();
    MARKED.call_once(|| debug::trace::mark("first present"));
}

/// The system trace's name for a window event: its kind, and a touch's phase and finger.
fn input_name(event: &winit::event::WindowEvent) -> String {
    match event {
        winit::event::WindowEvent::Touch(touch) => {
            format!("input touch {:?} {}", touch.phase, touch.id)
        }
        _ => {
            let text = debug::trace::frame::short(event);
            let kind = text.split(['(', ' ', '{']).next().unwrap_or_default();
            format!("input {kind}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    #[test]
    fn a_popup_is_told_when_the_pointer_enters_it() {
        use crate::core::mouse::{Button, Event as Mouse, ScrollDelta};
        use crate::core::widget::operation::focusable::{is_pointer_held, note_event};

        let send = |kind: PopupPointerEventKind| {
            kind.events()
                .inspect(note_event)
                .map(|event| match event {
                    crate::core::Event::Mouse(event) => event,
                    event => panic!("{event:?}"),
                })
                .collect::<Vec<_>>()
        };
        let position = crate::core::Point::new(4.0, 8.0);

        // The popup closes on the press, so its release is lost.
        let press = PopupPointerEventKind::Button {
            button: 0x110,
            pressed: true,
        };
        assert_eq!(send(press), [Mouse::ButtonPressed(Button::Left)]);
        assert_eq!(send(PopupPointerEventKind::Leave), [Mouse::CursorLeft]);
        assert!(is_pointer_held());

        assert_eq!(
            send(PopupPointerEventKind::Enter { x: 4.0, y: 8.0 }),
            [Mouse::CursorEntered, Mouse::CursorMoved { position }]
        );
        assert!(!is_pointer_held());
        assert_eq!(
            send(PopupPointerEventKind::Motion { x: 4.0, y: 8.0 }),
            [Mouse::CursorMoved { position }]
        );

        let wheel = |delta| {
            send(PopupPointerEventKind::Wheel(
                winit::event::WindowEvent::MouseWheel {
                    device_id: winit::event::DeviceId::dummy(),
                    delta,
                    phase: winit::event::TouchPhase::Moved,
                },
            ))
        };
        for (told, delta) in [
            (
                winit::event::MouseScrollDelta::LineDelta(0.0, -1.0),
                ScrollDelta::Lines { x: 0.0, y: -1.0 },
            ),
            (
                winit::event::MouseScrollDelta::PixelDelta((0.0, -4.0).into()),
                ScrollDelta::Pixels { x: 0.0, y: -4.0 },
            ),
        ] {
            assert_eq!(wheel(told), [Mouse::WheelScrolled { delta }]);
        }
    }

    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    #[test]
    fn a_popup_is_told_of_a_finger_on_it() {
        use crate::core::touch::{Event as Touch, Finger};

        let down = PopupPointerEventKind::Touch(winit::event::Touch {
            device_id: winit::event::DeviceId::dummy(),
            phase: winit::event::TouchPhase::Started,
            location: winit::dpi::PhysicalPosition::new(4.0, 8.0),
            force: None,
            id: 3,
        });
        let (id, position) = (Finger(3), crate::core::Point::new(4.0, 8.0));
        assert_eq!(
            down.events().collect::<Vec<_>>(),
            [crate::core::Event::Touch(Touch::FingerPressed {
                id,
                position
            })]
        );
    }

    fn key_press(key: &str, modifiers: crate::core::keyboard::Modifiers) -> crate::core::Event {
        use crate::core::keyboard::{Key, Location, key};
        crate::core::Event::Keyboard(crate::core::keyboard::Event::KeyPressed {
            key: Key::Character(key.into()),
            modified_key: Key::Character(key.into()),
            physical_key: key::Physical::Code(key::Code::KeyK),
            location: Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        })
    }

    #[test]
    fn only_a_plain_command_k_is_the_palette_shortcut() {
        use crate::core::keyboard::Modifiers;
        assert!(is_palette_shortcut(&key_press("k", Modifiers::COMMAND)));
        // The key's Latin letter decides, as on a Cyrillic layout.
        assert!(is_palette_shortcut(&key_press("л", Modifiers::COMMAND)));
        assert!(!is_palette_shortcut(&key_press("k", Modifiers::empty())));
        assert!(!is_palette_shortcut(&key_press(
            "k",
            Modifiers::COMMAND | Modifiers::SHIFT
        )));
        assert!(!is_palette_shortcut(&key_press(
            "k",
            Modifiers::COMMAND | Modifiers::ALT
        )));
    }

    /// Stands in for a window's GPU surface: records when it is released.
    struct Surface(Arc<AtomicBool>);

    impl Drop for Surface {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn ending_a_running_program_releases_its_state_at_once() {
        let released = Arc::new(AtomicBool::new(false));
        let surface = Surface(released.clone());
        let mut program = ProgramFuture::new(async move {
            let _surface = surface;
            std::future::pending::<()>().await;
        });
        let mut context = task::Context::from_waker(task::noop_waker_ref());

        assert!(program.poll(&mut context).is_pending());
        assert!(!released.load(Ordering::SeqCst), "held while it runs");

        program.end();

        assert!(
            released.load(Ordering::SeqCst),
            "released when the loop exits, not when the runner is dropped"
        );
        assert!(program.poll(&mut context).is_ready());
    }

    #[test]
    fn a_passed_wait_is_replaced_by_a_later_one() {
        use winit::event_loop::ControlFlow::{Poll, Wait, WaitUntil};

        let t0 = Instant::now();
        let s = Duration::from_secs;

        // Tap at 0 s waits until 4 s; the tap at 3 s wants 7 s. The 4 s wait is
        // still pending then, so it stays.
        assert_eq!(
            merge_control_flow(WaitUntil(t0 + s(4)), WaitUntil(t0 + s(7)), t0 + s(3)),
            WaitUntil(t0 + s(4)),
        );
        // At 5 s the 4 s wait has passed: the later request replaces it.
        assert_eq!(
            merge_control_flow(WaitUntil(t0 + s(4)), WaitUntil(t0 + s(7)), t0 + s(5)),
            WaitUntil(t0 + s(7)),
        );
        // A later wait is replaced by an earlier request, passed or not.
        assert_eq!(
            merge_control_flow(WaitUntil(t0 + s(7)), WaitUntil(t0 + s(4)), t0 + s(3)),
            WaitUntil(t0 + s(4)),
        );
        // `Wait` keeps a pending wait and replaces a passed one.
        assert_eq!(
            merge_control_flow(WaitUntil(t0 + s(4)), Wait, t0 + s(3)),
            WaitUntil(t0 + s(4)),
        );
        assert_eq!(
            merge_control_flow(WaitUntil(t0 + s(4)), Wait, t0 + s(5)),
            Wait
        );
        // Anything else is taken as requested.
        assert_eq!(merge_control_flow(Poll, WaitUntil(t0), t0), WaitUntil(t0));
        assert_eq!(merge_control_flow(Wait, WaitUntil(t0), t0), WaitUntil(t0));
        assert_eq!(merge_control_flow(Wait, Poll, t0), Poll);
        assert_eq!(merge_control_flow(WaitUntil(t0 + s(4)), Poll, t0), Poll);
    }
}
