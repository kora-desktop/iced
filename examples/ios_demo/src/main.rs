//! A phone demo: touch with several fingers, the soft keyboard, the safe
//! area, rotation, the app going to the background, and a native video layer
//! drawn under the interface.
//!
//! It runs on the desktop too, without the video. `ios/simulator.sh` builds it
//! for the iOS simulator.
mod chat;
mod frame_rate;
mod h264;
#[cfg(target_os = "ios")]
mod ios;

use iced::event;
use iced::mouse;
use iced::touch;
use iced::widget::canvas::{self, Canvas, Geometry, Path, Stroke};
use iced::widget::{button, column, container, row, text, text_input};
use iced::window;
use iced::{
    Color, Element, Event, Fill, Padding, Point, Rectangle, Renderer, Subscription, Task, Theme,
};

use std::collections::HashMap;

/// The message field, which Compose focuses.
const DRAFT: &str = "draft";

#[cfg(target_os = "ios")]
fn pause(seconds: u64) -> Task<Message> {
    Task::future(async move {
        tokio::time::sleep(std::time::Duration::from_secs(seconds)).await;
        Message::Done(Ok(()))
    })
}

pub fn main() -> iced::Result {
    #[cfg(target_os = "ios")]
    ios::log_panics();

    fn log(line: &str) {
        println!("ios_demo: {line}");
        #[cfg(target_os = "ios")]
        ios::log(line);
    }

    // The UI test launches the chat screen with this argument.
    if std::env::args().any(|argument| argument == "--chat") {
        #[cfg(target_os = "ios")]
        ios::log_winit();
        return chat::run(log);
    }

    // `simulator.sh` checks the frame rate with this argument.
    if std::env::args().any(|argument| argument == "--frame-rate") {
        #[cfg(target_os = "ios")]
        ios::log_winit();
        return frame_rate::run(log);
    }

    iced::application(Demo::new, Demo::update, Demo::view)
        .subscription(Demo::subscription)
        .transparent(true)
        .style(|_state, _theme| iced::theme::Style {
            background_color: Color::TRANSPARENT,
            text_color: Color::WHITE,
        })
        .theme(Theme::Dark)
        .run()
}

#[derive(Default)]
struct Demo {
    window: Option<window::Id>,
    safe_area: Padding,
    landscape: bool,
    log: Vec<String>,
    fingers: HashMap<touch::Finger, Point>,
    most_fingers: usize,
    trail: Vec<Point>,
    taps: u32,
    draft: String,
    sent: Vec<String>,
    touches: canvas::Cache,
}

#[derive(Debug, Clone)]
enum Message {
    Window(window::Id, window::Event),
    Touch(touch::Event),
    Tap,
    Draft(String),
    Send,
    Compose,
    Done(Result<(), String>),
}

impl Demo {
    fn new() -> Self {
        Self::default()
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Window(id, event) => return self.window_event(id, event),
            Message::Touch(event) => self.touch(event),
            Message::Tap => {
                self.taps += 1;
                self.note(format!("tap {}", self.taps));
            }
            Message::Draft(draft) => self.draft = draft,
            Message::Send => {
                let draft = std::mem::take(&mut self.draft);
                self.note(format!("sent {draft:?}"));
                self.sent.push(draft);
            }
            Message::Compose => return self.compose(),
            Message::Done(Ok(())) => {}
            Message::Done(Err(error)) => self.note(error),
        }

        Task::none()
    }

    fn window_event(&mut self, id: window::Id, event: window::Event) -> Task<Message> {
        match event {
            window::Event::Opened { size, .. } => {
                self.window = Some(id);
                self.landscape = size.width > size.height;
                self.note(format!("opened {}x{}", size.width, size.height));

                return self.on_window(Self::start_video);
            }
            window::Event::Resized(size) => {
                self.landscape = size.width > size.height;
                self.note(format!("resized {}x{}", size.width, size.height));
                self.touches.clear();

                return self.on_window(Self::layout_video);
            }
            window::Event::SafeAreaChanged(padding) => {
                self.safe_area = padding;
                self.note(format!(
                    "safe area {} {} {} {}",
                    padding.top, padding.right, padding.bottom, padding.left
                ));
            }
            window::Event::Occluded(occluded) => {
                #[cfg(target_os = "ios")]
                ios::PAUSED.store(occluded, std::sync::atomic::Ordering::Relaxed);

                self.note(if occluded { "background" } else { "foreground" }.to_owned());
            }
            window::Event::Focused => self.note("focused".to_owned()),
            window::Event::Unfocused => self.note("unfocused".to_owned()),
            _ => {}
        }

        Task::none()
    }

    fn touch(&mut self, event: touch::Event) {
        match event {
            touch::Event::FingerPressed { id, position } => {
                self.fingers.insert(id, position);
                self.most_fingers = self.most_fingers.max(self.fingers.len());
                self.trail = vec![position];
                self.note(format!("finger {} down, {} held", id.0, self.fingers.len()));
            }
            touch::Event::FingerMoved { id, position } => {
                self.fingers.insert(id, position);
                if self.trail.len() < 512 {
                    self.trail.push(position);
                }
            }
            touch::Event::FingerLifted { id, .. } | touch::Event::FingerLost { id, .. } => {
                self.fingers.remove(&id);
                self.note(format!(
                    "finger {} up after {} points",
                    id.0,
                    self.trail.len()
                ));
            }
        }

        self.touches.clear();
    }

    /// Logs to the screen, to standard output and, on iOS, to a file the
    /// simulator run collects.
    fn note(&mut self, line: String) {
        println!("ios_demo: {line}");
        #[cfg(target_os = "ios")]
        ios::log(&line);
        self.log.push(line);
        if self.log.len() > 6 {
            let _ = self.log.remove(0);
        }
    }

    fn on_window(&self, f: fn(&dyn window::Window) -> Result<(), String>) -> Task<Message> {
        match self.window {
            Some(id) => window::run(id, f).map(Message::Done),
            None => Task::none(),
        }
    }

    #[cfg(target_os = "ios")]
    fn start_video(window: &dyn window::Window) -> Result<(), String> {
        ios::start_video(window)
    }

    #[cfg(target_os = "ios")]
    fn layout_video(window: &dyn window::Window) -> Result<(), String> {
        ios::layout_video(window);
        Ok(())
    }

    /// Sends marked text, then its commit, to the message field. Tapping the
    /// button took the focus from the field, so it gets it back first and the
    /// keyboard comes up again before the marked text arrives.
    #[cfg(target_os = "ios")]
    fn compose(&self) -> Task<Message> {
        let mark = self.on_window(|window| {
            ios::compose(window, ios::Compose::Mark);
            Ok(())
        });
        let commit = self.on_window(|window| {
            ios::compose(window, ios::Compose::Commit);
            Ok(())
        });

        iced::widget::operation::focus(DRAFT)
            .chain(pause(1))
            .chain(mark)
            .chain(pause(3))
            .chain(commit)
    }

    #[cfg(not(target_os = "ios"))]
    fn start_video(_window: &dyn window::Window) -> Result<(), String> {
        Ok(())
    }

    #[cfg(not(target_os = "ios"))]
    fn layout_video(_window: &dyn window::Window) -> Result<(), String> {
        Ok(())
    }

    #[cfg(not(target_os = "ios"))]
    fn compose(&self) -> Task<Message> {
        Task::done(Message::Done(Err("marked text is for phones".to_owned())))
    }

    fn view(&self) -> Element<'_, Message> {
        let panel = |content| {
            container(content)
                .padding(12)
                .width(Fill)
                .style(|_theme| container::Style {
                    background: Some(Color::from_rgba8(16, 18, 24, 0.82).into()),
                    border: iced::border::rounded(14),
                    ..container::Style::default()
                })
        };

        let header = panel(
            column![
                text("iced on iOS").size(22),
                text(format!(
                    "Safe area {:.0} {:.0} {:.0} {:.0} · {}",
                    self.safe_area.top,
                    self.safe_area.right,
                    self.safe_area.bottom,
                    self.safe_area.left,
                    if self.landscape {
                        "landscape"
                    } else {
                        "portrait"
                    }
                ))
                .size(14),
            ]
            .spacing(4),
        );

        let compose = panel(
            column![
                text_input("Type a message", &self.draft)
                    .id(DRAFT)
                    .on_input(Message::Draft)
                    .on_submit(Message::Send)
                    .padding(10)
                    .size(18),
                text(match self.sent.last() {
                    Some(sent) => format!("Sent: {sent}"),
                    None => "Tap the field to bring up the keyboard.".to_owned(),
                })
                .size(14),
            ]
            .spacing(8),
        );

        let actions = row![
            button(text(format!("Tap ({})", self.taps)).center())
                .width(Fill)
                .on_press(Message::Tap),
            button(text("Compose").center())
                .width(Fill)
                .on_press(Message::Compose),
        ]
        .spacing(8);

        let touches = panel(
            column![
                text(format!(
                    "{} fingers down · most at once {}",
                    self.fingers.len(),
                    self.most_fingers
                ))
                .size(14),
                Canvas::new(self).width(Fill).height(Fill),
            ]
            .spacing(6),
        )
        .height(Fill);

        let log = panel(column(self.log.iter().map(|line| text(line).size(12).into())).spacing(2));

        container(column![header, compose, actions, touches, log].spacing(10))
            .padding(Padding {
                top: self.safe_area.top + 8.0,
                right: self.safe_area.right + 8.0,
                bottom: self.safe_area.bottom + 8.0,
                left: self.safe_area.left + 8.0,
            })
            .width(Fill)
            .height(Fill)
            .into()
    }

    fn subscription(&self) -> Subscription<Message> {
        event::listen_with(|event, _status, id| match event {
            Event::Window(event) => Some(Message::Window(id, event)),
            _ => None,
        })
    }
}

/// The touch pad: a dot under each finger and the last drag's trail.
impl canvas::Program<Message> for Demo {
    type State = ();

    fn update(
        &self,
        _state: &mut (),
        event: &Event,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let Event::Touch(touch) = event else {
            return None;
        };

        let inside = match touch {
            touch::Event::FingerPressed { position, .. } => bounds.contains(*position),
            touch::Event::FingerMoved { id, .. }
            | touch::Event::FingerLifted { id, .. }
            | touch::Event::FingerLost { id, .. } => self.fingers.contains_key(id),
        };

        inside.then(|| canvas::Action::publish(Message::Touch(*touch)).and_capture())
    }

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let geometry = self.touches.draw(renderer, bounds.size(), |frame| {
            let local = |point: Point| Point::new(point.x - bounds.x, point.y - bounds.y);

            frame.stroke(
                &Path::rectangle(Point::ORIGIN, frame.size()),
                Stroke::default().with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.3)),
            );

            if self.trail.len() > 1 {
                let trail = Path::new(|path| {
                    path.move_to(local(self.trail[0]));
                    for point in &self.trail[1..] {
                        path.line_to(local(*point));
                    }
                });

                frame.stroke(
                    &trail,
                    Stroke::default()
                        .with_width(3.0)
                        .with_color(Color::from_rgb8(0x5e, 0xc8, 0xff)),
                );
            }

            for (index, position) in self.fingers.values().enumerate() {
                let hue = [
                    Color::from_rgb8(0xff, 0x7a, 0x59),
                    Color::from_rgb8(0x7c, 0xff, 0x9b),
                    Color::from_rgb8(0xc0, 0x8b, 0xff),
                    Color::from_rgb8(0xff, 0xe0, 0x5c),
                ][index % 4];

                frame.fill(&Path::circle(local(*position), 28.0), hue);
            }
        });

        vec![geometry]
    }
}
