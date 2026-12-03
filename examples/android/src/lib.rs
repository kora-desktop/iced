//! A phone screen: touch, text input with the soft keyboard, safe-area insets, rotation and
//! a native video layer under the interface.
use iced::mouse;
use iced::touch;
use iced::widget::canvas::{self, Canvas, Event, Geometry, Path, Stroke};
use iced::widget::{button, column, container, row, text, text_input};
use iced::window;
use iced::{
    Center, Color, Element, Fill, Font, Padding, Point, Rectangle, Renderer, Size, Subscription,
    Task, Theme, Vector,
};

use std::collections::BTreeMap;

#[cfg(target_os = "android")]
mod video;

#[cfg(target_os = "android")]
#[path = "../../ios_demo/src/chat.rs"]
mod chat;

#[cfg(target_os = "android")]
#[path = "../../ios_demo/src/frame_rate.rs"]
mod frame_rate;

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: iced::android::AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Debug)
            // winit's Android backend logs what the soft keyboard sends and what it made of it,
            // and how many vsyncs each run of redraws took.
            .with_filter(
                android_logger::FilterBuilder::new()
                    .parse("info,winit::platform_impl::android=debug,winit::android::vsync=debug")
                    .build(),
            )
            .with_tag("iced"),
    );

    // `setprop debug.iced.backend gl` forces the GLES path, `tiny-skia` the software renderer,
    // and so does a `backend` file in the app's own files, which needs no device setting:
    // `adb shell run-as rs.iced.android sh -c 'mkdir -p files && echo gl > files/backend'`.
    // Without one, iced tries each GPU backend and then draws in software.
    let backend = system_property("debug.iced.backend").or_else(|| {
        let file = app.internal_data_path()?.join("backend");
        Some(std::fs::read_to_string(file).ok()?.trim().to_owned())
    });
    if let Some(backend) = backend.filter(|backend| !backend.is_empty()) {
        log::info!("backend: {backend}");
        let variable = if backend == "tiny-skia" {
            "ICED_BACKEND"
        } else {
            "WGPU_BACKEND"
        };
        // SAFETY: nothing else runs yet.
        unsafe { std::env::set_var(variable, backend) };
    }

    // `setprop debug.iced.screen chat` opens the chat screen the text tests drive, and
    // `frame-rate` redraws for a few seconds, logs the rate and keeps a frame log in `files`.
    let screen = system_property("debug.iced.screen");
    if screen.as_deref() == Some("frame-rate")
        && let Some(files) = app.internal_data_path()
    {
        // SAFETY: nothing else runs yet.
        unsafe { std::env::set_var("ICED_FRAME_LOG", files.join("frames.log")) };
    }

    video::start(&app);
    iced::android::set_app(app);

    let result = match screen.as_deref() {
        Some("chat") => chat::run(|line| log::info!("{line}")),
        Some("frame-rate") => frame_rate::run(|line| log::info!("{line}")),
        _ => run(),
    };
    if let Err(error) = result {
        log::error!("{error}");
    }
}

#[cfg(target_os = "android")]
fn system_property(name: &str) -> Option<String> {
    let name = std::ffi::CString::new(name).ok()?;
    let mut value = [0u8; 92];
    // SAFETY: the buffer is PROP_VALUE_MAX bytes.
    let len = unsafe { libc::__system_property_get(name.as_ptr(), value.as_mut_ptr().cast()) };
    (len > 0).then(|| String::from_utf8_lossy(&value[..len as usize]).into_owned())
}

/// Runs the screen.
pub fn run() -> iced::Result {
    iced::application(Phone::default, Phone::update, Phone::view)
        .subscription(Phone::subscription)
        .style(|_state: &Phone, theme: &Theme| iced::theme::Style {
            // Clear to transparent, so the video layer shows through.
            background_color: Color::TRANSPARENT,
            text_color: theme.palette().text,
        })
        .theme(Theme::Dark)
        .run()
}

#[derive(Default)]
struct Phone {
    taps: u32,
    draft: String,
    sent: Vec<String>,
    size: Size,
    safe_area: Padding,
    fingers: BTreeMap<u64, Point>,
    trail: Vec<Point>,
    pad: canvas::Cache,
}

#[derive(Debug, Clone)]
enum Message {
    Tapped,
    Edited(String),
    Submitted,
    Window(window::Event),
    Finger(u64, Option<Point>),
}

impl Phone {
    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tapped => self.taps += 1,
            Message::Edited(draft) => {
                log::info!("draft: {draft:?}");
                self.draft = draft;
            }
            Message::Submitted => {
                if !self.draft.is_empty() {
                    log::info!("sent: {:?}", self.draft);
                    self.sent.push(std::mem::take(&mut self.draft));
                }
            }
            Message::Window(event) => match event {
                window::Event::Opened { size, .. } | window::Event::Resized(size) => {
                    self.size = size;
                    log::info!("window: {}x{}", size.width, size.height);

                    #[cfg(target_os = "android")]
                    video::follow_window();
                }
                window::Event::SafeAreaChanged(safe_area) => {
                    log::info!(
                        "safe area: top {} bottom {} left {} right {}",
                        safe_area.top,
                        safe_area.bottom,
                        safe_area.left,
                        safe_area.right
                    );
                    self.safe_area = safe_area;
                }
                _ => {}
            },
            Message::Finger(id, position) => {
                match position {
                    Some(position) => {
                        let _ = self.fingers.insert(id, position);
                        self.trail.push(position);
                        if self.trail.len() > 64 {
                            let _ = self.trail.remove(0);
                        }
                    }
                    None => {
                        let _ = self.fingers.remove(&id);
                        if self.fingers.is_empty() {
                            self.trail.clear();
                        }
                    }
                }
                self.pad.clear();
            }
        }

        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        fn panel<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
            container(content)
                .padding(12)
                .width(Fill)
                .style(|_theme: &Theme| container::Style {
                    background: Some(Color::from_rgba8(16, 18, 24, 0.82).into()),
                    border: iced::border::rounded(12),
                    ..container::Style::default()
                })
                .into()
        }

        let status = text!(
            "{:.0}×{:.0} · safe area top {:.0} bottom {:.0} left {:.0} right {:.0}",
            self.size.width,
            self.size.height,
            self.safe_area.top,
            self.safe_area.bottom,
            self.safe_area.left,
            self.safe_area.right
        )
        .size(13);

        let header = panel(
            column![
                text("iced on Android").size(24).font(Font::MONOSPACE),
                status,
            ]
            .spacing(4),
        );

        let tap = row![
            button(text("Tap").size(18))
                .padding([12, 28])
                .on_press(Message::Tapped),
            text!("{} taps · {} fingers down", self.taps, self.fingers.len()).size(16),
        ]
        .spacing(16)
        .align_y(Center);

        let input = column![
            text_input("Type with the soft keyboard", &self.draft)
                .on_input(Message::Edited)
                .on_submit(Message::Submitted)
                .padding(12)
                .size(18),
            text(if self.sent.is_empty() {
                String::from("Nothing sent yet")
            } else {
                format!("Sent: {}", self.sent.join(" · "))
            })
            .size(14),
        ]
        .spacing(8);

        let pad = Canvas::new(Pad(self)).width(Fill).height(Fill);

        container(
            column![header, panel(tap), panel(input), pad]
                .spacing(12)
                .padding(12),
        )
        .padding(self.safe_area)
        .into()
    }

    fn subscription(&self) -> Subscription<Message> {
        window::events().map(|(_id, event)| Message::Window(event))
    }
}

/// A touch pad: a ring per finger and a trail of the last drag.
struct Pad<'a>(&'a Phone);

impl canvas::Program<Message> for Pad<'_> {
    type State = ();

    fn update(
        &self,
        _state: &mut (),
        event: &Event,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let message = match *event {
            Event::Touch(
                touch::Event::FingerPressed { id, position }
                | touch::Event::FingerMoved { id, position },
            ) => {
                if !bounds.contains(position) && !self.0.fingers.contains_key(&id.0) {
                    return None;
                }
                Message::Finger(id.0, Some(position - Vector::new(bounds.x, bounds.y)))
            }
            Event::Touch(
                touch::Event::FingerLifted { id, .. } | touch::Event::FingerLost { id, .. },
            ) if self.0.fingers.contains_key(&id.0) => Message::Finger(id.0, None),
            _ => return None,
        };

        Some(canvas::Action::publish(message).and_capture())
    }

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let phone = self.0;

        vec![phone.pad.draw(renderer, bounds.size(), |frame| {
            frame.fill(
                &Path::rounded_rectangle(Point::ORIGIN, frame.size(), 12.0.into()),
                Color::from_rgba8(255, 255, 255, 0.08),
            );
            frame.fill_text(canvas::Text {
                content: String::from("Touch pad: drag with one or more fingers"),
                position: Point::new(12.0, 12.0),
                color: Color::from_rgba8(255, 255, 255, 0.7),
                size: 14.into(),
                ..canvas::Text::default()
            });

            if phone.trail.len() > 1 {
                let trail = Path::new(|path| {
                    path.move_to(phone.trail[0]);
                    for point in &phone.trail[1..] {
                        path.line_to(*point);
                    }
                });
                frame.stroke(
                    &trail,
                    Stroke::default()
                        .with_width(4.0)
                        .with_color(Color::from_rgb8(120, 200, 255)),
                );
            }

            for (index, (id, position)) in phone.fingers.iter().enumerate() {
                let hue = [
                    Color::from_rgb8(255, 120, 120),
                    Color::from_rgb8(120, 255, 160),
                    Color::from_rgb8(255, 210, 90),
                    Color::from_rgb8(200, 140, 255),
                ][index % 4];
                frame.stroke(
                    &Path::circle(*position, 36.0),
                    Stroke::default().with_width(5.0).with_color(hue),
                );
                frame.fill_text(canvas::Text {
                    content: format!("{id}"),
                    position: *position,
                    color: hue,
                    size: 18.into(),
                    align_x: iced::widget::text::Alignment::Center,
                    align_y: iced::alignment::Vertical::Center,
                    ..canvas::Text::default()
                });
            }
        })]
    }
}
