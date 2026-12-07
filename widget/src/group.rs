//! Draw a widget as one picture: transformed, faded, filtered and blended as a whole.
use crate::core::layout;
use crate::core::mouse;
use crate::core::overlay;
use crate::core::renderer;
use crate::core::touch;
use crate::core::widget;
use crate::core::widget::tree;
use crate::core::{
    Element, Event, InputMethod, Layout, Length, Matrix, Point, Rectangle, Shell, Size, Vector,
    Widget, dnd,
};

/// A widget that draws its content as one picture, like a CSS element with a
/// `transform`, an `opacity`, a `filter` or a
/// `mix-blend-mode`.
///
/// It is laid out where it would be without them. The mouse and fingers reach
/// the content where it is drawn; its overlays open untransformed, next to it.
pub struct Group<'a, Message, Theme = crate::Theme, Renderer = crate::Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
    effect: renderer::Group,
    origin: [f32; 2],
    overflow: f32,
}

impl<'a, Message, Theme, Renderer> Group<'a, Message, Theme, Renderer> {
    /// Creates a [`Group`] with the given content.
    pub fn new(content: impl Into<Element<'a, Message, Theme, Renderer>>) -> Self {
        Self {
            content: content.into(),
            effect: renderer::Group::default(),
            origin: [0.5, 0.5],
            overflow: 0.0,
        }
    }

    /// Sets the transform of the content, around its [`origin`](Self::origin).
    #[must_use]
    pub fn transform(mut self, transform: impl Into<Matrix>) -> Self {
        self.effect.transform = transform.into();
        self
    }

    /// Sets the point the transform is done around, as a fraction of the
    /// content's size. By default, its center: `[0.5, 0.5]`.
    #[must_use]
    pub fn origin(mut self, origin: [f32; 2]) -> Self {
        self.origin = origin;
        self
    }

    /// Sets how opaque the content is, from `0.0` to `1.0`.
    #[must_use]
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.effect.opacity = opacity;
        self
    }

    /// Sets what is done to the pixels of the content, in order.
    #[must_use]
    pub fn filters(mut self, filters: impl IntoIterator<Item = renderer::Filter>) -> Self {
        self.effect.filters = filters.into_iter().collect();
        self
    }

    /// Sets how the content is put onto what is below it.
    #[must_use]
    pub fn blend(mut self, blend: renderer::Blend) -> Self {
        self.effect.blend = blend;
        self
    }

    /// Sets how far past its bounds the content draws, as with a shadow. What
    /// is drawn further out may be cut off.
    #[must_use]
    pub fn overflow(mut self, overflow: f32) -> Self {
        self.overflow = overflow;
        self
    }

    fn matrix(&self, bounds: Rectangle) -> Matrix {
        self.effect.transform.around(Point::new(
            bounds.x + bounds.width * self.origin[0],
            bounds.y + bounds.height * self.origin[1],
        ))
    }
}

/// The part of the content the viewport may show.
fn local_viewport(matrix: Matrix, viewport: &Rectangle, bounds: Rectangle) -> Rectangle {
    matrix
        .inverse()
        .and_then(|inverse| inverse.bounds(*viewport))
        .unwrap_or(bounds)
}

/// The cursor as the content sees it.
fn local_cursor(matrix: Matrix, cursor: mouse::Cursor) -> mouse::Cursor {
    let place = |point: Point| matrix.unproject(point);

    match cursor {
        mouse::Cursor::Available(point) => {
            place(point).map_or(mouse::Cursor::Unavailable, mouse::Cursor::Available)
        }
        mouse::Cursor::Levitating(point) => {
            place(point).map_or(mouse::Cursor::Unavailable, mouse::Cursor::Levitating)
        }
        mouse::Cursor::Unavailable => mouse::Cursor::Unavailable,
    }
}

/// An event that happens somewhere, as the content sees it. `None` for any
/// other event.
fn local_event(matrix: Matrix, event: &Event) -> Option<Event> {
    // Behind the viewer, where nothing is.
    const NOWHERE: Point = Point::new(-1.0e6, -1.0e6);

    let place = |point: Point| matrix.unproject(point).unwrap_or(NOWHERE);
    let place_xy = |x: &mut f64, y: &mut f64| {
        let point = place(Point::new(*x as f32, *y as f32));
        (*x, *y) = (f64::from(point.x), f64::from(point.y));
    };

    let mut event = match event {
        Event::Mouse(mouse::Event::CursorMoved { .. }) | Event::Touch(_) | Event::Dnd(_) => {
            event.clone()
        }
        _ => return None,
    };

    match &mut event {
        Event::Mouse(mouse::Event::CursorMoved { position })
        | Event::Touch(
            touch::Event::FingerPressed { position, .. }
            | touch::Event::FingerMoved { position, .. }
            | touch::Event::FingerLifted { position, .. }
            | touch::Event::FingerLost { position, .. },
        ) => *position = place(*position),
        Event::Dnd(dnd::Event::Enter { x, y, .. } | dnd::Event::Motion { x, y }) => place_xy(x, y),
        _ => {}
    }

    Some(event)
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for Group<'_, Message, Theme, Renderer>
where
    Renderer: renderer::Renderer,
{
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<widget::Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut widget::Tree) {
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
        tree: &mut widget::Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut widget::Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut widget::Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let matrix = self.matrix(bounds);

        if matrix == Matrix::IDENTITY {
            return self
                .content
                .as_widget_mut()
                .update(tree, event, layout, cursor, renderer, shell, viewport);
        }

        let moved = local_event(matrix, event);
        let had_input_method = shell.input_method().is_enabled();

        self.content.as_widget_mut().update(
            tree,
            moved.as_ref().unwrap_or(event),
            layout,
            local_cursor(matrix, cursor),
            renderer,
            shell,
            &local_viewport(matrix, viewport, bounds),
        );

        if !had_input_method
            && let InputMethod::Enabled { cursor, .. } = shell.input_method_mut()
            && let Some(bounds) = matrix.bounds(*cursor)
        {
            *cursor = bounds;
        }
    }

    fn draw(
        &self,
        tree: &widget::Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let matrix = self.matrix(bounds);
        let group = renderer::Group {
            transform: matrix,
            ..self.effect.clone()
        };
        let (cursor, viewport) = if matrix == Matrix::IDENTITY {
            (cursor, *viewport)
        } else {
            (
                local_cursor(matrix, cursor),
                local_viewport(matrix, viewport, bounds),
            )
        };

        renderer.with_group(bounds.expand(self.overflow), &group, |renderer| {
            self.content
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, &viewport);
        });
    }

    fn mouse_interaction(
        &self,
        tree: &widget::Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();
        let matrix = self.matrix(bounds);

        self.content.as_widget().mouse_interaction(
            tree,
            layout,
            local_cursor(matrix, cursor),
            &local_viewport(matrix, viewport, bounds),
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut widget::Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        offset: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let bounds = layout.bounds();
        let moved = self
            .matrix(bounds)
            .project(bounds.center())
            .map_or(Vector::ZERO, |center| center - bounds.center());

        self.content
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, offset + moved)
    }
}

impl<'a, Message, Theme, Renderer> From<Group<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a,
    Renderer: renderer::Renderer + 'a,
{
    fn from(group: Group<'a, Message, Theme, Renderer>) -> Self {
        Element::new(group)
    }
}
