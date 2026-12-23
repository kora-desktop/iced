//! Distribute elements using a flex-based layout.
// This code is heavily inspired by the [`druid`] codebase.
//
// [`druid`]: https://github.com/xi-editor/druid
//
// Copyright 2018 The xi-editor Authors, Héctor Ramón
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.
use crate::Element;

use crate::layout::{Limits, Node};
use crate::widget;
use crate::{Alignment, Length, Padding, Point, Size, Vector};

/// The main axis of a flex layout.
#[derive(Debug)]
pub enum Axis {
    /// The horizontal axis
    Horizontal,

    /// The vertical axis
    Vertical,
}

impl Axis {
    fn main(&self, size: Size) -> f32 {
        match self {
            Axis::Horizontal => size.width,
            Axis::Vertical => size.height,
        }
    }

    fn cross(&self, size: Size) -> f32 {
        match self {
            Axis::Horizontal => size.height,
            Axis::Vertical => size.width,
        }
    }

    fn pack<T>(&self, main: T, cross: T) -> (T, T) {
        match self {
            Axis::Horizontal => (main, cross),
            Axis::Vertical => (cross, main),
        }
    }
}

/// The most an item may take of what is `available`: nothing once the spacing and the
/// items before it took more than there is. What an endless item leaves of an endless
/// axis is not a number, and still endless.
fn room(available: f32) -> f32 {
    if available.is_nan() {
        f32::INFINITY
    } else {
        available.max(0.0)
    }
}

/// Computes the flex layout with the given axis and limits, applying spacing,
/// padding and alignment to the items as needed.
///
/// It returns a new layout [`Node`].
pub fn resolve<Message, Theme, Renderer>(
    axis: Axis,
    renderer: &Renderer,
    limits: &Limits,
    width: Length,
    height: Length,
    padding: Padding,
    spacing: f32,
    align_items: Alignment,
    items: &mut [Element<'_, Message, Theme, Renderer>],
    trees: &mut [widget::Tree],
) -> Node
where
    Renderer: crate::Renderer,
{
    resolve_with(
        axis,
        renderer,
        limits,
        width,
        height,
        padding,
        spacing,
        align_items,
        false,
        items,
        trees,
    )
}

/// Computes a horizontal flex layout like [`resolve`], placing the items so their
/// first baselines line up, as CSS `align-items: baseline` does. An item with no
/// baseline of its own aligns its bottom edge.
pub fn resolve_baseline<Message, Theme, Renderer>(
    renderer: &Renderer,
    limits: &Limits,
    width: Length,
    height: Length,
    padding: Padding,
    spacing: f32,
    items: &mut [Element<'_, Message, Theme, Renderer>],
    trees: &mut [widget::Tree],
) -> Node
where
    Renderer: crate::Renderer,
{
    resolve_with(
        Axis::Horizontal,
        renderer,
        limits,
        width,
        height,
        padding,
        spacing,
        Alignment::Start,
        true,
        items,
        trees,
    )
}

fn resolve_with<Message, Theme, Renderer>(
    axis: Axis,
    renderer: &Renderer,
    limits: &Limits,
    width: Length,
    height: Length,
    padding: Padding,
    spacing: f32,
    align_items: Alignment,
    baseline: bool,
    items: &mut [Element<'_, Message, Theme, Renderer>],
    trees: &mut [widget::Tree],
) -> Node
where
    Renderer: crate::Renderer,
{
    let limits = limits.width(width).height(height).shrink(padding);
    let total_spacing = spacing * items.len().saturating_sub(1) as f32;
    let max_cross = axis.cross(limits.max());

    let (main_compress, cross_compress) = {
        let compression = limits.compression();
        axis.pack(compression.width, compression.height)
    };

    let compression = {
        let (compress_x, compress_y) = axis.pack(main_compress, false);
        Size::new(compress_x, compress_y)
    };

    let mut fill_main_sum = 0;
    let mut some_fill_cross = false;
    let mut cross = if cross_compress { 0.0 } else { max_cross };
    let mut available = axis.main(limits.max()) - total_spacing;

    let mut nodes: Vec<Node> = Vec::with_capacity(items.len());
    nodes.resize(items.len(), Node::default());

    // PRELIMINARY PASS: Calculate total fixed space BEFORE laying out shrink items
    // This ensures Fixed items get their requested size regardless of order
    let mut total_fixed = 0.0f32;
    for child in items.iter() {
        let child_size = child.as_widget().size();
        let main_length = axis.pack(child_size.width, child_size.height).0;
        if let Length::Fixed(amount) = main_length {
            total_fixed += amount;
        }
    }

    // Reserve space for fixed items
    available -= total_fixed;

    // PASS 0: Lay out Fixed items FIRST (they have predetermined sizes)
    for (i, (child, tree)) in items.iter_mut().zip(trees.iter_mut()).enumerate() {
        let child_size = child.as_widget().size();
        let (main_length, cross_length) = axis.pack(child_size.width, child_size.height);

        if let Length::Fixed(amount) = main_length {
            let fill_cross_factor = cross_length.fill_factor();

            let (max_width, max_height) = axis.pack(
                amount, // Use the fixed amount
                if fill_cross_factor == 0 {
                    max_cross
                } else {
                    cross
                },
            );

            let child_limits =
                Limits::with_compression(Size::ZERO, Size::new(max_width, max_height), compression);

            let layout = child.as_widget_mut().layout(tree, renderer, &child_limits);
            let size = layout.size();

            cross = cross.max(axis.cross(size));
            nodes[i] = layout;
        }
    }

    // FIRST PASS
    // We lay out non-fluid elements in the main axis (Shrink only, Fixed already done).
    // If we need to compress the cross axis, then we skip any of these elements
    // that are also fluid in the cross axis.
    for (i, (child, tree)) in items.iter_mut().zip(trees.iter_mut()).enumerate() {
        let (fill_main_factor, fill_cross_factor) = {
            let size = child.as_widget().size();

            axis.pack(size.width.fill_factor(), size.height.fill_factor())
        };

        let child_size = child.as_widget().size();
        let main_length = axis.pack(child_size.width, child_size.height).0;

        // Skip Fixed items (already laid out in pass 0)
        if matches!(main_length, Length::Fixed(_)) {
            continue;
        }

        if fill_main_factor == 0 && (!cross_compress || fill_cross_factor == 0) {
            let (max_width, max_height) = axis.pack(
                room(available),
                if fill_cross_factor == 0 {
                    max_cross
                } else {
                    cross
                },
            );

            let child_limits =
                Limits::with_compression(Size::ZERO, Size::new(max_width, max_height), compression);

            let layout = child.as_widget_mut().layout(tree, renderer, &child_limits);
            let size = layout.size();

            available -= axis.main(size);
            cross = cross.max(axis.cross(size));

            nodes[i] = layout;
        } else {
            fill_main_sum += fill_main_factor;
            some_fill_cross = some_fill_cross || fill_cross_factor != 0;
        }
    }

    // SECOND PASS (conditional)
    // If we must compress the cross axis and there are fluid elements in the
    // cross axis, we lay out any of these elements that are also non-fluid in
    // the main axis (i.e. the ones we deliberately skipped in the first pass).
    //
    // We use the maximum cross length obtained in the first pass as the maximum
    // cross limit.
    //
    // We can defer the layout of any elements that have a fixed size in the main axis,
    // allowing them to use the cross calculations of the next pass.
    if cross_compress && some_fill_cross {
        for (i, (child, tree)) in items.iter_mut().zip(trees.iter_mut()).enumerate() {
            let (main_size, cross_size) = {
                let size = child.as_widget().size();

                axis.pack(size.width, size.height)
            };

            if main_size.fill_factor() == 0 && cross_size.fill_factor() != 0 {
                if let Length::Fixed(main) = main_size {
                    available -= main;
                    continue;
                }

                let (max_width, max_height) = axis.pack(room(available), cross);

                let child_limits = Limits::with_compression(
                    Size::ZERO,
                    Size::new(max_width, max_height),
                    compression,
                );

                let layout = child.as_widget_mut().layout(tree, renderer, &child_limits);
                let size = layout.size();

                available -= axis.main(size);
                cross = cross.max(axis.cross(size));

                nodes[i] = layout;
            }
        }
    }

    let remaining = available.max(0.0);

    // THIRD PASS (conditional)
    // We lay out the elements that are fluid in the main axis.
    // We use the remaining space to evenly allocate space based on fill factors.
    //
    // Under compression the main axis has no space to share out: a fluid
    // element takes what its siblings left, in order, and no more than it
    // needs. It is laid out here rather than in the first pass so that the
    // elements around it are measured first — a fluid body between a header
    // and a footer used to take the room the footer had yet to ask for.
    if !main_compress {
        for (i, (child, tree)) in items.iter_mut().zip(trees.iter_mut()).enumerate() {
            let (fill_main_factor, fill_cross_factor) = {
                let size = child.as_widget().size();

                axis.pack(size.width.fill_factor(), size.height.fill_factor())
            };

            if fill_main_factor != 0 {
                let max_main = remaining * fill_main_factor as f32 / fill_main_sum as f32;

                let max_main = if max_main.is_nan() {
                    f32::INFINITY
                } else {
                    max_main
                };

                let min_main = if max_main.is_infinite() {
                    0.0
                } else {
                    max_main
                };

                let (min_width, min_height) = axis.pack(min_main, 0.0);
                let (max_width, max_height) = axis.pack(
                    max_main,
                    if fill_cross_factor == 0 {
                        max_cross
                    } else {
                        cross
                    },
                );

                let child_limits = Limits::with_compression(
                    Size::new(min_width, min_height),
                    Size::new(max_width, max_height),
                    compression,
                );

                let layout = child.as_widget_mut().layout(tree, renderer, &child_limits);
                cross = cross.max(axis.cross(layout.size()));

                nodes[i] = layout;
            }
        }
    } else {
        // What the fluid elements have left between them, taken in order.
        let mut left = remaining;

        for (i, (child, tree)) in items.iter_mut().zip(trees.iter_mut()).enumerate() {
            let (fill_main_factor, fill_cross_factor) = {
                let size = child.as_widget().size();

                axis.pack(size.width.fill_factor(), size.height.fill_factor())
            };

            if fill_main_factor == 0 {
                continue;
            }

            let (max_width, max_height) = axis.pack(
                left.max(0.0),
                if fill_cross_factor == 0 {
                    max_cross
                } else {
                    cross
                },
            );

            let child_limits =
                Limits::with_compression(Size::ZERO, Size::new(max_width, max_height), compression);

            let layout = child.as_widget_mut().layout(tree, renderer, &child_limits);
            let size = layout.size();

            left -= axis.main(size);
            cross = cross.max(axis.cross(size));

            nodes[i] = layout;
        }
    }

    // FOURTH PASS (conditional)
    // We lay out any elements that were deferred in the second pass.
    // These are elements that must be compressed in their cross axis and have
    // a fixed length in the main axis.
    if cross_compress && some_fill_cross {
        for (i, (child, tree)) in items.iter_mut().zip(trees).enumerate() {
            let (main_size, cross_size) = {
                let size = child.as_widget().size();

                axis.pack(size.width, size.height)
            };

            if cross_size.fill_factor() != 0 {
                let Length::Fixed(main) = main_size else {
                    continue;
                };

                let (max_width, max_height) = axis.pack(main, cross);

                let child_limits = Limits::new(Size::ZERO, Size::new(max_width, max_height));

                let layout = child.as_widget_mut().layout(tree, renderer, &child_limits);
                let size = layout.size();

                cross = cross.max(axis.cross(size));

                nodes[i] = layout;
            }
        }
    }

    let pad = axis.pack(padding.left, padding.top);
    let mut main = pad.0;

    // With baseline alignment, each item's first baseline (or its bottom edge)
    // and the deepest of them, which the others line up with.
    let baselines = baseline.then(|| {
        let each: Vec<f32> = nodes
            .iter()
            .map(|node| node.baseline().unwrap_or(node.size().height))
            .collect();
        let deepest = each.iter().copied().fold(0.0, f32::max);

        (each, deepest)
    });

    // FIFTH PASS
    // We align all the laid out nodes in the cross axis, if needed.
    for (i, node) in nodes.iter_mut().enumerate() {
        if i > 0 {
            main += spacing;
        }

        let (x, y) = axis.pack(main, pad.1);

        node.move_to_mut(Point::new(x, y));

        if let Some((each, deepest)) = &baselines {
            let offset = deepest - each[i];

            node.translate_mut(Vector::new(0.0, offset));
            cross = cross.max(offset + node.size().height);
        } else {
            match axis {
                Axis::Horizontal => {
                    node.align_mut(Alignment::Start, align_items, Size::new(0.0, cross));
                }
                Axis::Vertical => {
                    node.align_mut(align_items, Alignment::Start, Size::new(cross, 0.0));
                }
            }
        }

        let size = node.size();

        main += axis.main(size);
    }

    let (intrinsic_width, intrinsic_height) = axis.pack(main - pad.0, cross);
    let size = limits.resolve(width, height, Size::new(intrinsic_width, intrinsic_height));
    let row_baseline = baselines.map(|(_, deepest)| padding.top + deepest);

    Node::with_children(size.expand(padding), nodes).with_baseline(row_baseline)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer;
    use crate::widget::{Tree, Widget};
    use crate::{Layout, Rectangle, mouse};

    use std::cell::RefCell;
    use std::rc::Rc;

    type Seen = Rc<RefCell<Vec<Limits>>>;

    /// An item that notes the limits it is laid out with.
    struct Probe {
        width: Length,
        height: Length,
        content: Size,
        seen: Seen,
    }

    impl Widget<(), (), ()> for Probe {
        fn size(&self) -> Size<Length> {
            Size::new(self.width, self.height)
        }

        fn layout(&mut self, _: &mut Tree, (): &(), limits: &Limits) -> Node {
            self.seen.borrow_mut().push(*limits);

            Node::new(limits.resolve(self.width, self.height, self.content))
        }

        fn draw(
            &self,
            _: &Tree,
            (): &mut (),
            (): &(),
            _: &renderer::Style,
            _: Layout<'_>,
            _: mouse::Cursor,
            _: &Rectangle,
        ) {
        }
    }

    /// Lays out items with these main and cross lengths and `content` of their own, and
    /// returns the limits they saw with the resulting node.
    fn lay_out(
        axis: Axis,
        limits: &Limits,
        lengths: Size<Length>,
        padding: f32,
        spacing: f32,
        content: f32,
        items: &[(Length, Length)],
    ) -> (Vec<Limits>, Node) {
        let seen = Seen::default();

        let mut items: Vec<Element<'_, (), (), ()>> = items
            .iter()
            .map(|&(main, cross)| {
                let (width, height) = axis.pack(main, cross);

                Element::new(Probe {
                    width,
                    height,
                    content: Size::new(content, content),
                    seen: seen.clone(),
                })
            })
            .collect();

        let mut trees: Vec<_> = items.iter().map(Tree::new).collect();

        let node = resolve(
            axis,
            &(),
            limits,
            lengths.width,
            lengths.height,
            Padding::new(padding),
            spacing,
            Alignment::Start,
            &mut items,
            &mut trees,
        );

        (seen.take(), node)
    }

    #[test]
    fn no_item_sees_less_than_no_room() {
        use Length::{Fill, Fixed, Shrink};

        let lists: [&[(Length, Length)]; 5] = [
            &[(Shrink, Shrink), (Shrink, Shrink), (Shrink, Shrink)],
            &[(Shrink, Fill), (Shrink, Shrink), (Shrink, Fill)],
            &[(Fill, Shrink), (Shrink, Shrink), (Fill, Fill)],
            &[(Fixed(40.0), Shrink), (Shrink, Shrink), (Shrink, Fill)],
            &[(Fixed(40.0), Fill), (Shrink, Fill), (Fill, Shrink)],
        ];

        for size in 0..=200 {
            let size = size as f32;

            for axis in [|| Axis::Vertical, || Axis::Horizontal] {
                for lengths in [Size::new(Shrink, Shrink), Size::new(Fill, Fill)] {
                    for padding in [0.0, 12.0] {
                        for items in lists {
                            let (seen, _) = lay_out(
                                axis(),
                                &Limits::new(Size::ZERO, Size::new(size, size)),
                                lengths,
                                padding,
                                30.0,
                                20.0,
                                items,
                            );

                            assert!(seen.len() >= items.len());

                            for limits in seen {
                                for side in [
                                    limits.min().width,
                                    limits.min().height,
                                    limits.max().width,
                                    limits.max().height,
                                ] {
                                    assert!(
                                        side >= 0.0,
                                        "{:?} of {size} with {items:?} gave {limits:?}",
                                        axis(),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn an_item_after_an_endless_one_has_endless_room() {
        let (seen, _) = lay_out(
            Axis::Vertical,
            &Limits::new(Size::ZERO, Size::new(100.0, f32::INFINITY)),
            Size::new(Length::Shrink, Length::Shrink),
            0.0,
            30.0,
            f32::INFINITY,
            &[
                (Length::Shrink, Length::Shrink),
                (Length::Shrink, Length::Shrink),
            ],
        );

        assert_eq!(seen[1].max().height, f32::INFINITY);
    }

    #[test]
    fn items_with_room_share_it_as_before() {
        let items = [
            (Length::Shrink, Length::Shrink),
            (Length::Fixed(30.7), Length::Shrink),
            (Length::Fill, Length::Shrink),
            (Length::Shrink, Length::Shrink),
        ];

        for axis in [|| Axis::Vertical, || Axis::Horizontal] {
            let (seen, node) = lay_out(
                axis(),
                &Limits::new(Size::ZERO, Size::new(200.3, 200.3)),
                Size::new(Length::Fill, Length::Fill),
                10.1,
                7.3,
                20.9,
                &items,
            );

            // The exact sums, in the order they are made
            let first = 200.3 - (10.1 + 10.1) - 7.3 * 3.0 - 30.7;
            let second = first - 20.9;
            let rest = second - 20.9;

            // The fixed item is laid out first and the fluid one last
            let mains: Vec<f32> = seen
                .iter()
                .map(|limits| axis().main(limits.max()))
                .collect();
            assert_eq!(mains, [30.7, first, second, rest]);

            let sizes: Vec<f32> = node
                .children()
                .iter()
                .map(|child| axis().main(child.size()))
                .collect();
            assert_eq!(sizes, [20.9, 30.7, rest, 20.9]);
        }
    }
}
