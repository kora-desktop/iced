//! Controls that ease between their looks on a clock that is held, for the tests of each renderer
//! that compare a frame drawn again in part with one drawn whole.
use crate::core::animation::transition::{self, Frames};
use crate::core::text::Renderer as TextRenderer;
use crate::core::time::{Duration, Instant};
use crate::core::widget::Tree;
use crate::core::{
    Border, Color, Element, Event, Font, Layout, Length, Point, Rectangle, Shadow, Shell, Size,
    Theme, Vector, layout, mouse, renderer, window,
};
use iced_widget::{Button, Checkbox, Column, Container, Space, Text, Toggler, container};

use std::cell::Cell;

/// The window, in logical pixels. The controls take less than half of it.
pub const SIZE: Size = Size::new(320.0, 400.0);

/// How far the shadow of the card may reach outside of it: up to the next control. And the ink of
/// a label outside of its box.
const SHADOW: f32 = 16.0;
const EDGE: f32 = 8.0;

/// When each change is drawn, in milliseconds. The longest one takes 120.
const TIMES: [u64; 7] = [0, 16, 40, 64, 100, 300, 316];

thread_local! {
    static NOW: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn now() -> Instant {
    NOW.get().expect("the clock is held")
}

/// What changes, each on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// The app selects a card: its fill, border, shadow and label.
    Card,
    /// The pointer comes over a button.
    Hover,
    /// The app turns a switch on.
    Switch,
    /// The app ticks a box.
    Tick,
}

const CHANGES: [Change; 4] = [Change::Card, Change::Hover, Change::Switch, Change::Tick];

/// The controls as they are in one frame.
pub struct Frame<'a, R> {
    /// What eases, and the milliseconds since it changed. `None` before the first change.
    pub change: Option<(Change, u64)>,
    /// Everywhere the control that eases draws, in logical pixels.
    pub area: Rectangle,
    tree: &'a Tree,
    element: &'a Element<'static, (), Theme, R>,
    node: &'a layout::Node,
    cursor: mouse::Cursor,
}

impl<R: TextRenderer<Font = Font>> Frame<'_, R> {
    /// Whether nothing is on its way any more, in this frame and in the one before it.
    pub fn rests(&self) -> bool {
        self.change.is_none_or(|(_, time)| time > 300)
    }

    /// Whether the control is between its looks.
    pub fn is_halfway(&self) -> bool {
        self.change
            .is_some_and(|(_, time)| (16..=64).contains(&time))
    }

    pub fn draw(&self, renderer: &mut R) {
        self.element.as_widget().draw(
            self.tree,
            renderer,
            &Theme::Light,
            &renderer::Style {
                text_color: Color::BLACK,
            },
            Layout::new(self.node),
            self.cursor,
            &Rectangle::with_size(SIZE),
        );
    }
}

fn card<R: TextRenderer<Font = Font> + 'static>(
    key: &'static str,
    selected: bool,
) -> Container<'static, (), Theme, R> {
    Container::new(Text::new(key))
        .eased(key)
        .width(Length::Fill)
        .padding(6)
        .style(move |_| container::Style {
            background: Some(if selected {
                Color::from_rgb(0.1, 0.3, 0.8).into()
            } else {
                Color::from_rgb(0.9, 0.9, 0.92).into()
            }),
            text_color: Some(if selected { Color::WHITE } else { Color::BLACK }),
            border: Border {
                color: if selected {
                    Color::from_rgb(0.9, 0.5, 0.1)
                } else {
                    Color::TRANSPARENT
                },
                width: 2.0,
                radius: 8.0.into(),
                ..Border::default()
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, if selected { 0.5 } else { 0.0 }),
                offset: Vector::new(0.0, if selected { 3.0 } else { 0.0 }),
                blur_radius: if selected { 6.0 } else { 0.0 },
                ..Shadow::default()
            },
            ..container::Style::default()
        })
}

/// The controls, of which the first `done` changed.
fn controls<R: TextRenderer<Font = Font> + 'static>(done: usize) -> Element<'static, (), Theme, R> {
    let is = |change| CHANGES[..done].contains(&change);

    Container::new(
        Column::new()
            .spacing(16)
            .width(Length::Fill)
            .push(card("Above", false))
            .push(card("Chosen", is(Change::Card)))
            .push(card("Below", true))
            .push(Button::new(Text::new("Open")).on_press(()))
            .push(
                Toggler::new(is(Change::Switch))
                    .label("Switch")
                    .on_toggle(|_| ()),
            )
            .push(
                Checkbox::new(is(Change::Tick))
                    .label("Tick")
                    .on_toggle(|_| ()),
            )
            .push(Space::new()),
    )
    .padding(20)
    .width(Length::Fill)
    .height(Length::Fill)
    .style(|_| container::Style {
        background: Some(Color::from_rgb(0.97, 0.97, 0.98).into()),
        ..container::Style::default()
    })
    .into()
}

/// Changes one control after the other and hands every frame on the way to `draw`.
pub fn play<R: TextRenderer<Font = Font> + 'static>(
    renderer: &R,
    mut draw: impl FnMut(Frame<'_, R>),
) {
    NOW.set(Some(Instant::now()));
    transition::set_clock(now);
    transition::set_default(transition::built_in);
    transition::enable(true);

    let mut tree = Tree::empty();
    let mut frames = Frames::default();
    let start = (0, None);
    let changes = CHANGES
        .iter()
        .enumerate()
        .flat_map(|(index, change)| TIMES.map(|time| (index + 1, Some((*change, time)))));

    for (done, change) in [start, start].into_iter().chain(changes) {
        let time = match change {
            // The last change ended long ago.
            None | Some((_, 0)) => 1000,
            Some((_, time)) => {
                let last = TIMES.iter().rev().find(|other| **other < time);
                time - last.expect("a time before")
            }
        };
        NOW.set(Some(now() + Duration::from_millis(time)));

        let mut element = controls::<R>(done);
        tree.diff(element.as_widget());
        let limits = layout::Limits::new(Size::ZERO, SIZE);
        let node = element.as_widget_mut().layout(&mut tree, renderer, &limits);

        let area = |change| {
            let column = Layout::new(&node).children().next().expect("a column");
            let (child, reach) = match change {
                Change::Card => (1, SHADOW),
                Change::Hover => (3, EDGE),
                Change::Switch => (4, EDGE),
                Change::Tick => (5, EDGE),
            };
            let child = column.children().nth(child).expect("a control");
            (child.bounds(), reach)
        };
        // It stays on the button, which would ease back behind the next control.
        let cursor = match change {
            None | Some((Change::Card, _)) => mouse::Cursor::Available(Point::new(1.0, 1.0)),
            Some(_) => mouse::Cursor::Available(area(Change::Hover).0.center()),
        };
        let position = cursor.position().expect("a pointer");
        for event in [
            Event::Mouse(mouse::Event::CursorMoved { position }),
            Event::Window(window::Event::RedrawRequested(now())),
        ] {
            let mut messages = Vec::new();
            element.as_widget_mut().update(
                &mut tree,
                &event,
                Layout::new(&node),
                cursor,
                renderer,
                &mut Shell::new(&mut messages),
                &Rectangle::with_size(SIZE),
            );
        }

        frames.begin(&Theme::Light);
        draw(Frame {
            change,
            area: change
                .map(|(change, _)| area(change))
                .map_or_else(Rectangle::default, |(bounds, reach)| bounds.expand(reach)),
            tree: &tree,
            element: &element,
            node: &node,
            cursor,
        });
        let asks = transition::take_frame_request();
        if let Some((change, time)) = change {
            assert_eq!(asks, time < 120, "{change:?} after {time} ms");
        }
    }
    transition::enable(false);
}
