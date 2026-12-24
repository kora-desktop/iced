//! A drag over a window is where the pointer is, and its icon as large as the widgets it
//! came from, whatever scale factor the program draws the window at.
use iced_winit::conversion::{self, DragIconScale};
use iced_winit::core::dnd::Event as DndEvent;
use iced_winit::core::{Event, Point, Size, mouse};
use winit::dpi::LogicalPosition;
use winit::event::{DeviceId, DndWindowEvent, WindowEvent};
use winit::keyboard::ModifiersState;

/// What the widgets hear of `event` in a window at `window` that a program draws at `application`.
fn hear(event: WindowEvent, window: f64, application: f32) -> Option<Event> {
    conversion::window_event(
        conversion::scale_dnd(event, application),
        window as f32 * application,
        ModifiersState::empty(),
    )
}

fn near(a: Point, b: Point) -> bool {
    a.distance(b) < 1e-2
}

#[test]
fn a_drag_is_where_the_cursor_is_at_any_scale() {
    let (x, y) = (900.0, 45.0);

    for window in [1.0, 1.25, 2.0] {
        for application in [0.9, 1.0, 1.25] {
            let moved = WindowEvent::CursorMoved {
                device_id: DeviceId::dummy(),
                position: LogicalPosition::new(x, y).to_physical(window),
            };
            let Some(Event::Mouse(mouse::Event::CursorMoved { position })) =
                hear(moved, window, application)
            else {
                panic!("a cursor's move stays one");
            };

            let mime_types = vec!["text/uri-list".to_owned()];
            let entered = WindowEvent::Dnd(DndWindowEvent::Enter {
                x,
                y,
                mime_types: mime_types.clone(),
            });
            let Some(Event::Dnd(DndEvent::Enter {
                x: at_x,
                y: at_y,
                mime_types: offered,
            })) = hear(entered, window, application)
            else {
                panic!("a drag's enter stays one");
            };
            assert!(
                near(Point::new(at_x as f32, at_y as f32), position),
                "enter at {window} and {application}: {at_x}, {at_y}, not {position:?}"
            );
            assert_eq!(offered, mime_types);

            let motion = WindowEvent::Dnd(DndWindowEvent::Motion { x, y });
            let Some(Event::Dnd(DndEvent::Motion { x: at_x, y: at_y })) =
                hear(motion, window, application)
            else {
                panic!("a drag's motion stays one");
            };
            assert!(
                near(Point::new(at_x as f32, at_y as f32), position),
                "motion at {window} and {application}: {at_x}, {at_y}, not {position:?}"
            );
        }
    }
}

#[test]
fn a_drag_icon_is_as_large_as_the_widgets_it_came_from() {
    for window in [1.0, 1.25, 2.0, 2.5, 3.0] {
        for application in [0.9, 1.0, 1.25, 1.5] {
            let scale = DragIconScale::new(window, application);
            assert!(f64::from(scale.buffer) >= window, "sharp at {window}");

            let whole = scale.buffer as u32;
            let buffer = scale.buffer_size(Size::new(100.0, 41.0));
            assert_eq!((buffer.width % whole, buffer.height % whole), (0, 0));

            let shown = Size::new(buffer.width / whole, buffer.height / whole);
            let side = |length: f32| (length * application - 1e-3).ceil() as u32;
            assert_eq!(
                shown,
                Size::new(side(100.0), side(41.0)),
                "at {window} and {application}"
            );
        }
    }
}
