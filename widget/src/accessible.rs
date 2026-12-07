//! Name a widget for assistive technology.
//!
//! [`accessible`] gives the widget it wraps an accessible label, description
//! or state, such as whether it is the current item of its set. Without a
//! [`Role`], it amends the first accessible node its content reports (the
//! button inside, say). With one, it reports a node of its own, with the
//! content beneath it: use that for content that reports no node, such as an
//! icon standing for a status.
//!
//! [`Accessible::merged`] reads the whole content as that one node, as a chat
//! message reads as its sender, words and time: the text and static nodes
//! inside are hidden, and only the controls inside stay elements of their own.
//!
//! The wrapper is otherwise invisible: it draws, lays out, handles events and
//! keeps state exactly as the widget it wraps.
use crate::core::layout::{self, Layout};
use crate::core::mouse;
use crate::core::overlay;
use crate::core::renderer;
use crate::core::widget::operation::accessible::{self as info, Role};
use crate::core::widget::operation::{
    FocusGroup, Focusable, Outcome, Scrollable, Selectable, TextInput,
};
use crate::core::widget::tree::{self, Tree};
use crate::core::widget::{Id, Operation};
use crate::core::{Element, Event, Length, Rectangle, Shell, Size, Vector, Widget};

use std::any::Any;

/// A transparent wrapper that names its content for assistive technology.
#[allow(missing_debug_implementations)]
pub struct Accessible<'a, Message, Theme = crate::Theme, Renderer = crate::Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
    id: Option<Id>,
    role: Option<Role>,
    merged: bool,
    overrides: Overrides,
}

#[derive(Debug, Clone, Default)]
struct Overrides {
    label: Option<String>,
    description: Option<String>,
    selected: Option<bool>,
    toggled: Option<bool>,
    disabled: Option<bool>,
    current: bool,
}

impl Overrides {
    fn apply<'b>(&'b self, mut base: info::Accessible<'b>) -> info::Accessible<'b> {
        if let Some(label) = &self.label {
            base.label = Some(label);
        }
        if let Some(description) = &self.description {
            base.description = Some(description);
        }
        if self.selected.is_some() {
            base.selected = self.selected;
        }
        if self.toggled.is_some() {
            base.toggled = self.toggled;
        }
        if let Some(disabled) = self.disabled {
            base.disabled = disabled;
        }
        base.current |= self.current;
        base
    }
}

impl<'a, Message, Theme, Renderer> Accessible<'a, Message, Theme, Renderer> {
    /// Wraps `content`.
    pub fn new(content: impl Into<Element<'a, Message, Theme, Renderer>>) -> Self {
        Self {
            content: content.into(),
            id: None,
            role: None,
            merged: false,
            overrides: Overrides::default(),
        }
    }

    /// Sets the [`Id`] of the node the wrapper reports, with a
    /// [`role`](Self::role) or when [`merged`](Self::merged). A row of a list
    /// whose rows come and go keeps its node by it, with the controls read
    /// after it; without one, a node is known by its place among its siblings.
    pub fn id(mut self, id: impl Into<Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Reports a node of this [`Role`] for the content, instead of amending
    /// the content's own node.
    pub fn role(mut self, role: Role) -> Self {
        self.role = Some(role);
        self
    }

    /// Reports the content as one node, named by [`label`](Self::label), with
    /// the text and static nodes inside hidden. Controls inside (buttons,
    /// links, fields) stay elements of their own, read after it. A screen
    /// reader then stops once on the content instead of on each piece of it,
    /// and has fewer nodes to read. Without a [`role`](Self::role), the node
    /// is a [`Role::Group`].
    pub fn merged(mut self) -> Self {
        self.merged = true;
        self
    }

    /// Sets the name assistive technology reads for the widget.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.overrides.label = Some(label.into());
        self
    }

    /// Sets a longer description, read after the name.
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.overrides.description = Some(description.into());
        self
    }

    /// Marks the widget as the current item of its set (`aria-current`).
    pub fn current(mut self, current: bool) -> Self {
        self.overrides.current = current;
        self
    }

    /// Sets whether the widget is selected.
    pub fn selected(mut self, selected: bool) -> Self {
        self.overrides.selected = Some(selected);
        self
    }

    /// Sets whether the widget is toggled on.
    pub fn toggled(mut self, toggled: bool) -> Self {
        self.overrides.toggled = Some(toggled);
        self
    }

    /// Sets whether the widget is disabled.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.overrides.disabled = Some(disabled);
        self
    }
}

/// Whether assistive technology must reach a node of this role on its own.
fn is_control(role: Role) -> bool {
    matches!(
        role,
        Role::Button
            | Role::CheckBox
            | Role::ComboBox
            | Role::Link
            | Role::MenuItem
            | Role::MultilineTextInput
            | Role::RadioButton
            | Role::Slider
            | Role::Switch
            | Role::Tab
            | Role::TextInput
            | Role::TreeItem
    )
}

/// Passes an operation through a merged wrapper's content, keeping only the
/// controls (with everything inside them) and the state operations that
/// focus, scrolling and text input need.
struct ControlsOnly<'a> {
    inner: &'a mut dyn Operation,
    /// The control just reported, until its content is traversed: that
    /// traversal passes through whole.
    control: Option<(Option<Id>, Rectangle)>,
}

impl<'a> ControlsOnly<'a> {
    fn new(inner: &'a mut dyn Operation) -> Self {
        Self {
            inner,
            control: None,
        }
    }

    /// Ends a control that had no content to traverse, as a slider, so the
    /// next widget's content is not taken for its own.
    fn end_control(&mut self) {
        if self.control.take().is_some() {
            self.inner.traverse(&mut |_| {});
        }
    }
}

impl Operation for ControlsOnly<'_> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        if self.control.take().is_some() {
            self.inner.traverse(operate);
        } else {
            self.inner
                .traverse(&mut |inner| operate(&mut ControlsOnly::new(inner)));
        }
    }

    fn accessible(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        accessible: &info::Accessible<'_>,
    ) {
        self.end_control();
        if is_control(accessible.role) {
            self.control = Some((id.cloned(), bounds));
            self.inner.accessible(id, bounds, accessible);
        }
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        // A control reports its own container before its content.
        if self
            .control
            .as_ref()
            .is_some_and(|(control, at)| control.as_ref() == id && *at == bounds)
        {
            self.inner.container(id, bounds);
        } else {
            self.end_control();
        }
    }

    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        self.inner.focusable(id, bounds, state);
    }

    fn auto_focusable(&mut self, id: Option<&Id>, bounds: Rectangle) {
        self.inner.auto_focusable(id, bounds);
    }

    fn focus_order_hint(&mut self, order: u32) {
        self.inner.focus_order_hint(order);
    }

    fn enter_focus_group(&mut self, group: FocusGroup) {
        self.inner.enter_focus_group(group);
    }

    fn exit_focus_group(&mut self) {
        self.inner.exit_focus_group();
    }

    fn action_hintable(&mut self, id: Option<&Id>, bounds: Rectangle, hints: &dyn Any) {
        self.inner.action_hintable(id, bounds, hints);
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        self.inner
            .scrollable(id, bounds, content_bounds, translation, state);
    }

    fn text_input(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn TextInput) {
        self.inner.text_input(id, bounds, state);
    }

    fn text(&mut self, _id: Option<&Id>, _bounds: Rectangle, _text: &str) {
        self.end_control();
    }

    fn selectable_text(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Selectable) {
        self.inner.selectable_text(id, bounds, state);
    }

    fn custom(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Any) {
        self.inner.custom(id, bounds, state);
    }

    fn finish(&self) -> Outcome<()> {
        self.inner.finish()
    }
}

/// Passes an operation through, amending the first accessible node with
/// the wrapper's overrides.
struct Decorate<'a, 'b> {
    inner: &'a mut dyn Operation,
    overrides: &'b Overrides,
    done: &'a mut bool,
}

impl Operation for Decorate<'_, '_> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        let overrides = self.overrides;
        let done = &mut *self.done;
        self.inner.traverse(&mut |inner| {
            operate(&mut Decorate {
                inner,
                overrides,
                done: &mut *done,
            });
        });
    }

    fn accessible(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        accessible: &info::Accessible<'_>,
    ) {
        if *self.done {
            self.inner.accessible(id, bounds, accessible);
        } else {
            *self.done = true;
            self.inner
                .accessible(id, bounds, &self.overrides.apply(accessible.clone()));
        }
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        self.inner.container(id, bounds);
    }

    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        self.inner.focusable(id, bounds, state);
    }

    fn auto_focusable(&mut self, id: Option<&Id>, bounds: Rectangle) {
        self.inner.auto_focusable(id, bounds);
    }

    fn focus_order_hint(&mut self, order: u32) {
        self.inner.focus_order_hint(order);
    }

    fn enter_focus_group(&mut self, group: FocusGroup) {
        self.inner.enter_focus_group(group);
    }

    fn exit_focus_group(&mut self) {
        self.inner.exit_focus_group();
    }

    fn action_hintable(&mut self, id: Option<&Id>, bounds: Rectangle, hints: &dyn Any) {
        self.inner.action_hintable(id, bounds, hints);
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        self.inner
            .scrollable(id, bounds, content_bounds, translation, state);
    }

    fn text_input(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn TextInput) {
        self.inner.text_input(id, bounds, state);
    }

    fn text(&mut self, id: Option<&Id>, bounds: Rectangle, text: &str) {
        self.inner.text(id, bounds, text);
    }

    fn selectable_text(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Selectable) {
        self.inner.selectable_text(id, bounds, state);
    }

    fn custom(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Any) {
        self.inner.custom(id, bounds, state);
    }

    fn finish(&self) -> Outcome<()> {
        self.inner.finish()
    }
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for Accessible<'_, Message, Theme, Renderer>
where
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
        let bounds = layout.bounds();
        let content = &mut self.content;

        if self.merged {
            operation.accessible(
                self.id.as_ref(),
                bounds,
                &self.overrides.apply(info::Accessible {
                    role: self.role.unwrap_or(Role::Group),
                    ..info::Accessible::default()
                }),
            );
            // An empty traversal ends the node, so the controls inside are
            // read after it rather than inside it: a node holding controls is
            // a container on iOS, which reads none of its own label.
            operation.traverse(&mut |_| {});
            content.as_widget_mut().operate(
                tree,
                layout,
                renderer,
                &mut ControlsOnly::new(operation),
            );
            return;
        }

        if let Some(role) = self.role {
            operation.accessible(
                self.id.as_ref(),
                bounds,
                &self.overrides.apply(info::Accessible {
                    role,
                    ..info::Accessible::default()
                }),
            );
            operation.container(self.id.as_ref(), bounds);
            operation.traverse(&mut |operation| {
                content
                    .as_widget_mut()
                    .operate(tree, layout, renderer, operation);
            });
            return;
        }

        let mut decorated = false;
        let mut decorate = Decorate {
            inner: operation,
            overrides: &self.overrides,
            done: &mut decorated,
        };
        content
            .as_widget_mut()
            .operate(tree, layout, renderer, &mut decorate);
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

impl<'a, Message, Theme, Renderer> From<Accessible<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a,
    Renderer: renderer::Renderer + 'a,
{
    fn from(accessible: Accessible<'a, Message, Theme, Renderer>) -> Self {
        Self::new(accessible)
    }
}

/// Wraps `content` so it can be named for assistive technology.
///
/// See the [module docs](self).
pub fn accessible<'a, Message, Theme, Renderer>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
) -> Accessible<'a, Message, Theme, Renderer>
where
    Renderer: renderer::Renderer,
{
    Accessible::new(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::core::Point;
    use crate::{Space, button};

    /// Records the accessible nodes an operation is told about, in order.
    #[derive(Default)]
    struct Recorder {
        seen: Vec<(Role, Option<String>, bool, Option<bool>)>,
        texts: Vec<String>,
        ids: Vec<Option<Id>>,
        /// The node each node is inside, as the accessibility tree nests them.
        parents: Vec<Option<usize>>,
        current: Option<usize>,
        inside: Vec<usize>,
    }

    impl Operation for Recorder {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            let parent = self.current.take();
            self.inside.extend(parent);
            operate(self);
            self.current = None;
            if parent.is_some() {
                let _ = self.inside.pop();
            }
        }

        fn accessible(
            &mut self,
            id: Option<&Id>,
            _bounds: Rectangle,
            accessible: &info::Accessible<'_>,
        ) {
            self.current = Some(self.seen.len());
            self.parents.push(self.inside.last().copied());
            self.ids.push(id.cloned());
            self.seen.push((
                accessible.role,
                accessible.label.map(str::to_owned),
                accessible.current,
                accessible.selected,
            ));
        }

        fn text(&mut self, _id: Option<&Id>, _bounds: Rectangle, text: &str) {
            self.texts.push(text.to_owned());
        }
    }

    fn operate(widget: &mut Accessible<'_, (), crate::Theme, ()>) -> Recorder {
        let bounds = Rectangle::new(Point::new(10.0, 20.0), Size::new(48.0, 48.0));
        let mut tree = Tree::new(&*widget as &dyn Widget<(), crate::Theme, ()>);
        let node =
            layout::Node::with_children(bounds.size(), vec![layout::Node::new(bounds.size())])
                .move_to(bounds.position());
        let mut recorder = Recorder::default();

        widget.operate(&mut tree, Layout::new(&node), &(), &mut recorder);

        recorder
    }

    fn laid_out(widget: &mut Accessible<'_, (), crate::Theme, ()>) -> Recorder {
        let mut tree = Tree::new(&*widget as &dyn Widget<(), crate::Theme, ()>);
        let node = Widget::<(), crate::Theme, ()>::layout(
            widget,
            &mut tree,
            &(),
            &layout::Limits::new(Size::ZERO, Size::new(400.0, 400.0)),
        );
        let mut recorder = Recorder::default();

        widget.operate(&mut tree, Layout::new(&node), &(), &mut recorder);

        recorder
    }

    #[test]
    fn names_the_button_it_wraps_and_marks_it_current() {
        let mut tile = accessible(button(Space::new()).on_press(()))
            .label("Files")
            .current(true);

        let recorder = operate(&mut tile);

        assert_eq!(
            recorder.seen,
            vec![(Role::Button, Some("Files".to_owned()), true, None)]
        );
    }

    #[test]
    fn with_a_role_it_reports_a_node_of_its_own() {
        let mut status = accessible(Space::new())
            .role(Role::Image)
            .label("Battery 80%")
            .selected(false);

        let recorder = operate(&mut status);

        assert_eq!(
            recorder.seen,
            vec![(
                Role::Image,
                Some("Battery 80%".to_owned()),
                false,
                Some(false)
            )]
        );
    }

    #[test]
    fn merged_reads_as_one_node_and_keeps_its_controls() {
        let message = crate::column![
            crate::text("Mira"),
            crate::text("The shadow flickers on the second load."),
            button(crate::text("Open picture")).on_press(()),
            crate::text("10:42"),
        ];
        let mut message = accessible(message)
            .merged()
            .id("message-1")
            .label("Mira, 10:42: The shadow flickers on the second load.");

        let recorder = laid_out(&mut message);

        assert_eq!(
            recorder.seen,
            vec![
                (
                    Role::Group,
                    Some("Mira, 10:42: The shadow flickers on the second load.".to_owned()),
                    false,
                    None
                ),
                (Role::Button, None, false, None),
            ]
        );
        assert_eq!(recorder.texts, ["Open picture"], "only the control's text");
        assert_eq!(recorder.ids, [Some(Id::new("message-1")), None]);
        assert_eq!(recorder.parents, [None, None], "read after it, not inside");
    }

    #[test]
    fn a_control_with_no_content_does_not_let_the_next_words_through() {
        let message = crate::column![
            crate::slider(0.0..=1.0, 0.5, |_| ()),
            crate::column![
                crate::text("Volume"),
                button(crate::text("Mute")).on_press(()),
            ],
        ];
        let mut message = accessible(message).merged().label("Volume");

        let recorder = laid_out(&mut message);

        let roles: Vec<_> = recorder.seen.iter().map(|(role, ..)| *role).collect();
        assert_eq!(roles, [Role::Group, Role::Slider, Role::Button]);
        assert_eq!(recorder.texts, ["Mute"]);
        assert_eq!(
            recorder.parents,
            [None, None, None],
            "the button is not inside the slider"
        );
    }

    #[test]
    fn a_control_inside_a_scrollable_stays() {
        let code = crate::scrollable(crate::column![
            crate::text("nix build"),
            button(crate::text("Copy code")).on_press(()),
        ]);
        let mut message = accessible(code).merged().label("Kora, Run: nix build");

        let recorder = laid_out(&mut message);

        let roles: Vec<_> = recorder.seen.iter().map(|(role, ..)| *role).collect();
        assert_eq!(roles, [Role::Group, Role::Button]);
        assert_eq!(recorder.texts, ["Copy code"]);
    }

    #[test]
    fn keeps_the_state_of_the_widget_it_wraps() {
        let plain: Element<'_, (), crate::Theme, ()> = button(Space::new()).on_press(()).into();
        let named = accessible(button(Space::new()).on_press(())).label("Files");

        assert_eq!(
            Widget::<(), crate::Theme, ()>::tag(&named),
            plain.as_widget().tag()
        );
    }
}
