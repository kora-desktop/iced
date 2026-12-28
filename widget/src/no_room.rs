//! Every layout with gaps, in less room than the gaps need: its children are given no
//! room at all, never less than none.
use crate::core::layout::{self, Layout};
use crate::core::widget::Tree;
use crate::core::{Element, Length, Rectangle, Size, Theme, Widget, mouse, renderer};
use crate::pane_grid::{self, Axis, Configuration};
use crate::{grid, keyed_column, pin, scrollable, stack, table};

use std::cell::RefCell;
use std::rc::Rc;

use Length::{Fill, Fixed, Shrink};

type View = Element<'static, (), Theme, ()>;
type Seen = Rc<RefCell<Vec<layout::Limits>>>;

/// A child that notes the limits it is laid out with.
struct Probe {
    width: Length,
    height: Length,
    seen: Seen,
}

impl Widget<(), Theme, ()> for Probe {
    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(&mut self, _: &mut Tree, (): &(), limits: &layout::Limits) -> layout::Node {
        self.seen.borrow_mut().push(*limits);

        layout::Node::new(limits.resolve(self.width, self.height, Size::new(20.0, 20.0)))
    }

    fn draw(
        &self,
        _: &Tree,
        (): &mut (),
        _: &Theme,
        _: &renderer::Style,
        _: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
    }
}

/// Lays out the view made of the probes `view` asks for at every size, and checks what
/// they saw.
fn check(name: &str, view: impl Fn(&dyn Fn(Length, Length) -> View) -> View) {
    for size in 0..=200 {
        let seen = Seen::default();
        let probe = |width, height| {
            Element::new(Probe {
                width,
                height,
                seen: seen.clone(),
            })
        };

        let mut view = view(&probe);
        let mut tree = Tree::new(&view);
        let size = Size::new(size as f32, size as f32);

        let _node =
            view.as_widget_mut()
                .layout(&mut tree, &(), &layout::Limits::new(Size::ZERO, size));

        assert!(!seen.borrow().is_empty(), "{name} laid out nothing");

        for limits in seen.borrow().iter() {
            let (min, max) = (limits.min(), limits.max());

            assert!(
                min.width >= 0.0 && min.height >= 0.0 && max.width >= 0.0 && max.height >= 0.0,
                "{name} of {size:?} gave {limits:?}"
            );
        }
    }
}

#[test]
fn in_a_column_or_a_row() {
    for length in [Shrink, Fill] {
        check("column", |probe| {
            crate::column![
                probe(Shrink, Shrink),
                probe(Fill, Shrink),
                probe(Fill, Fill)
            ]
            .spacing(40)
            .padding(10)
            .width(length)
            .height(length)
            .into()
        });
        check("row", |probe| {
            crate::row![
                probe(Shrink, Shrink),
                probe(Shrink, Fill),
                probe(Fill, Fill)
            ]
            .spacing(40)
            .padding(10)
            .width(length)
            .height(length)
            .into()
        });
    }

    check("baseline row", |probe| {
        crate::row![
            probe(Shrink, Shrink),
            probe(Shrink, Shrink),
            probe(Shrink, Shrink)
        ]
        .spacing(40)
        .align_baseline()
        .into()
    });
    check("keyed column", |probe| {
        keyed_column((0..3).map(|key| (key, probe(Shrink, Shrink))))
            .spacing(40)
            .padding(10)
            .into()
    });
    check("wrapping column", |probe| {
        crate::column![
            probe(Shrink, Shrink),
            probe(Shrink, Shrink),
            probe(Shrink, Shrink)
        ]
        .spacing(40)
        .padding(10)
        .wrap()
        .into()
    });
    check("wrapping row", |probe| {
        crate::row![
            probe(Shrink, Shrink),
            probe(Shrink, Shrink),
            probe(Shrink, Shrink)
        ]
        .spacing(40)
        .padding(10)
        .wrap()
        .into()
    });
}

#[test]
fn in_a_grid() {
    for height in [
        grid::aspect_ratio(3, 2),
        grid::Sizing::from(Shrink),
        grid::Sizing::from(Fill),
    ] {
        let probes = |probe: &dyn Fn(Length, Length) -> View| {
            grid((0..7).map(|_| probe(Fill, Shrink)).collect::<Vec<_>>())
                .spacing(40)
                .height(height)
        };

        check("grid", |probe| probes(probe).columns(3).into());
        check("fluid grid", |probe| probes(probe).fluid(30).into());
    }
}

#[test]
fn in_a_table() {
    for width in [Shrink, Fill, Fixed(60.0)] {
        for height in [Shrink, Fill] {
            check("table", |probe| {
                let cell = |_| probe(Shrink, height);

                table(
                    [
                        table::column(probe(Shrink, Shrink), cell).width(width),
                        table::column(probe(Shrink, Shrink), |_| probe(Fill, height)),
                        table::column(probe(Shrink, Shrink), cell).width(width),
                    ],
                    0..3,
                )
                .padding(10)
                .separator(20)
                .into()
            });
        }
    }
}

#[test]
fn in_a_pane_grid() {
    for axis in [Axis::Horizontal, Axis::Vertical] {
        let split = |a, b| Configuration::Split {
            axis,
            ratio: 0.5,
            a: Box::new(a),
            b: Box::new(b),
        };

        let state = pane_grid::State::with_configuration(split(
            split(Configuration::Pane(()), Configuration::Pane(())),
            Configuration::Pane(()),
        ));

        // The view borrows the state, so it lives as long as the test does
        let state: &'static _ = Box::leak(Box::new(state));

        check("pane grid", |probe| {
            pane_grid::PaneGrid::new(state, |_, (), _| {
                pane_grid::Content::new(probe(Fill, Fill)).title_bar(
                    pane_grid::TitleBar::new(probe(Shrink, Fixed(30.0)))
                        .controls(pane_grid::Controls::new(probe(Shrink, Shrink)))
                        .padding(10),
                )
            })
            .spacing(40)
            .min_size(30)
            .into()
        });
    }
}

#[test]
fn in_what_moves_or_covers_its_content() {
    check("pin", |probe| pin(probe(Shrink, Shrink)).x(50).y(70).into());
    check("stack", |probe| {
        stack([probe(Shrink, Shrink), probe(Fill, Fill)])
            .width(Shrink)
            .into()
    });
    check("scrollable", |probe| {
        scrollable(probe(Shrink, Shrink)).spacing(40).into()
    });
}
