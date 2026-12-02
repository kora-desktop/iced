//! A chat screen for phones: a long thread above a multi-line composer, both kept above the
//! soft keyboard by the window's safe area. The Android example uses it too.
//!
//! It logs every change to the composer's text and cursor, so a test driving the platform's
//! keyboard can check what reached the field.
use iced::clipboard;
use iced::widget::text_editor::{Action, Content, Edit};
use iced::widget::{button, column, container, row, scrollable, text, text_editor as editor};
use iced::window;
use iced::{Color, Element, Fill, Padding, Subscription, Task, Theme};

use std::sync::Arc;

/// Where the screen writes its log lines.
pub type Log = fn(&str);

/// Runs the chat screen on its own.
pub fn run(log: Log) -> iced::Result {
    iced::application(move || Screen::new(log), Screen::update, Screen::view)
        .subscription(Screen::subscription)
        .theme(Theme::Dark)
        .run()
}

struct Screen {
    chat: Chat,
    safe_area: Padding,
}

#[derive(Debug, Clone)]
enum ScreenMessage {
    Chat(Message),
    Window(window::Event),
}

impl Screen {
    fn new(log: Log) -> Self {
        Self {
            chat: Chat::new(log),
            safe_area: Padding::ZERO,
        }
    }

    fn update(&mut self, message: ScreenMessage) -> Task<ScreenMessage> {
        match message {
            ScreenMessage::Chat(message) => self.chat.update(message).map(ScreenMessage::Chat),
            ScreenMessage::Window(event) => {
                match event {
                    window::Event::Opened { size, .. } | window::Event::Resized(size) => {
                        (self.chat.log)(&format!("chat window {}x{}", size.width, size.height));
                    }
                    window::Event::SafeAreaChanged(padding) => {
                        (self.chat.log)(&format!(
                            "chat safe area: top {} bottom {} left {} right {}",
                            padding.top, padding.bottom, padding.left, padding.right
                        ));
                        self.safe_area = padding;
                    }
                    _ => {}
                }
                Task::none()
            }
        }
    }

    fn view(&self) -> Element<'_, ScreenMessage> {
        self.chat.view(self.safe_area).map(ScreenMessage::Chat)
    }

    fn subscription(&self) -> Subscription<ScreenMessage> {
        window::events().map(|(_id, event)| ScreenMessage::Window(event))
    }
}

pub struct Chat {
    thread: Vec<String>,
    composer: Content,
    logged: (String, String),
    log: Log,
}

#[derive(Debug, Clone)]
pub enum Message {
    Composer(Action),
    Send,
    Copy,
    Cut,
    Paste,
    Pasted(Option<Arc<String>>),
    Done,
}

impl Chat {
    pub fn new(log: Log) -> Self {
        let thread = (1..=40)
            .map(|n| match n % 3 {
                0 => format!(
                    "{n}. A longer message that wraps onto a second line on a phone held upright."
                ),
                1 => format!("{n}. Short one."),
                _ => format!("{n}. Somewhere in between, with a few more words."),
            })
            .chain(std::iter::once("41. The last message".to_owned()))
            .collect();

        Self {
            thread,
            composer: Content::new(),
            logged: Default::default(),
            log,
        }
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let task = match message {
            Message::Composer(action) => {
                self.composer.perform(action);
                Task::none()
            }
            Message::Send => {
                let text = self.composer.text().trim_end().to_owned();
                if !text.is_empty() {
                    (self.log)(&format!("chat sent {text:?}"));
                    self.thread.push(text);
                    self.composer = Content::new();
                }
                Task::none()
            }
            Message::Copy | Message::Cut => {
                let text = self.selection_or_all();
                (self.log)(&format!("chat copied {text:?}"));
                if matches!(message, Message::Cut) {
                    if self.composer.selection().is_none() {
                        self.composer.perform(Action::SelectAll);
                    }
                    self.composer.perform(Action::Edit(Edit::Delete));
                }
                clipboard::write(text).map(|_| Message::Done)
            }
            Message::Paste => clipboard::read_text().map(|result| Message::Pasted(result.ok())),
            Message::Pasted(Some(text)) => {
                (self.log)(&format!("chat pasted {text:?}"));
                self.composer.perform(Action::Edit(Edit::Paste(text)));
                Task::none()
            }
            Message::Pasted(None) => {
                (self.log)("chat pasted nothing");
                Task::none()
            }
            Message::Done => Task::none(),
        };

        self.log_composer();
        task
    }

    fn selection_or_all(&self) -> String {
        self.composer
            .selection()
            .unwrap_or_else(|| self.composer.text().trim_end().to_owned())
    }

    fn log_composer(&mut self) {
        let cursor = self.composer.cursor();
        let state = (
            self.composer.text().trim_end_matches('\n').to_owned(),
            format!(
                "{}:{}{}",
                cursor.position.line,
                cursor.position.column,
                cursor
                    .selection
                    .map(|anchor| format!(" from {}:{}", anchor.line, anchor.column))
                    .unwrap_or_default()
            ),
        );
        if state != self.logged {
            (self.log)(&format!("composer {:?} at {}", state.0, state.1));
            self.logged = state;
        }
    }

    /// The screen, inset by the window's safe area, which includes a docked keyboard.
    pub fn view(&self, safe_area: Padding) -> Element<'_, Message> {
        let tool = |label: &'static str, message: Message| {
            button(text(label).size(16).center().width(Fill))
                .padding([10, 0])
                .width(Fill)
                .on_press(message)
        };
        let tools = row![
            tool("Copy", Message::Copy),
            tool("Cut", Message::Cut),
            tool("Paste", Message::Paste),
            tool("Send", Message::Send),
        ]
        .spacing(8);

        fn bubble(line: &String) -> Element<'_, Message> {
            container(text(line).size(16))
                .padding([8, 12])
                .style(|_theme: &Theme| container::Style {
                    background: Some(Color::from_rgb8(38, 44, 58).into()),
                    border: iced::border::rounded(12),
                    ..container::Style::default()
                })
                .into()
        }
        let thread = scrollable(column(self.thread.iter().map(bubble)).spacing(8))
            .anchor_bottom()
            .height(Fill)
            .width(Fill);

        let composer = editor(&self.composer)
            .placeholder("Message")
            .on_action(Message::Composer)
            .padding(10)
            .size(16)
            .max_height(120.0);

        container(column![tools, thread, composer].spacing(8))
            .padding(Padding {
                top: safe_area.top + 8.0,
                right: safe_area.right + 8.0,
                bottom: safe_area.bottom + 8.0,
                left: safe_area.left + 8.0,
            })
            .into()
    }
}
