use crate::Primitive;
use crate::cached::Cached;
use crate::core::renderer::{Panel, Quad};
use crate::core::{self, Background, Color, Point, Rectangle, Svg, Transformation};
use crate::graphics::damage;
use crate::graphics::layer;
use crate::graphics::text::{Editor, Paragraph, Text};
use crate::graphics::{self, Image};

use std::sync::Arc;

pub type Stack = layer::Stack<Layer>;

#[derive(Debug, Clone)]
pub struct Layer {
    pub bounds: Rectangle,
    /// When `Some`, the clip is rounded by these per-corner radii (in physical pixels).
    pub bounds_radius: Option<core::border::Radius>,
    pub backdrop: Option<(core::renderer::BackdropFilter, f32)>,
    /// The filters `backdrop` runs in place of its blur and saturation, in order; only
    /// without the `css` feature, which draws them as glass in paint order.
    pub backdrop_steps: Vec<graphics::filter::Step>,
    /// The opacity of the composited groups this layer is drawn in, multiplied;
    /// kept so damage tracking sees a group fade.
    pub group_opacity: f32,
    /// The stretch of the innermost stretched group this layer is drawn in;
    /// kept so damage tracking sees a stretch move or end.
    pub group_stretch: Option<graphics::stretch::Stretch>,
    /// The pictures of the groups this layer is drawn in, innermost first;
    /// kept so damage tracking sees a group change.
    pub pictures: core::css::Only<Vec<graphics::group::Picture>>,
    pub quads: Vec<(Quad, Background)>,
    /// The panels, each with how many quads are drawn before it and whether
    /// it lands on whole pixels.
    pub panels: core::css::Only<Vec<(usize, Panel, bool)>>,
    /// Which quads are CSS boxes, in order.
    pub css_quads: core::css::Only<Vec<usize>>,
    pub primitives: Vec<Item<Primitive>>,
    pub images: Vec<Image>,
    pub text: Vec<Item<Text>>,
    inks: Inks,
    /// Content captured earlier, drawn in a layer of its own.
    pub cached: Option<Cached>,
}

/// Where each text of a [`Layer`] draws its glyphs at a scale factor, in logical pixels. Kept
/// with the layer: the texts of a past frame may be gone when the next is compared with it.
#[derive(Debug, Clone, Default)]
struct Inks {
    scale_factor: f32,
    items: Vec<Vec<Option<Rectangle>>>,
}

/// A quad whose border and shadow are `scale` times as large.
pub fn scaled(mut quad: Quad, scale: f32) -> Quad {
    if scale != 1.0 {
        let Quad { border, shadow, .. } = &mut quad;
        border.width *= scale;
        border.radius = border.radius * scale;
        border.sides = border.sides.map(|sides| sides.map(|side| side * scale));
        if let Some(dash) = &mut border.dash {
            dash.on *= scale;
            dash.off *= scale;
        }
        shadow.offset *= scale;
        shadow.blur_radius *= scale;
        shadow.spread_radius *= scale;
    }
    quad
}

impl Layer {
    pub fn draw_quad(
        &mut self,
        mut quad: Quad,
        background: Background,
        transformation: Transformation,
    ) {
        #[cfg(feature = "css")]
        let background = background.moved(quad.bounds, transformation);
        quad.bounds = quad.bounds * transformation;
        self.quads.push((quad, background));
    }

    #[cfg(feature = "css")]
    pub fn draw_panel(&mut self, panel: Panel, transformation: Transformation, snap: bool) {
        if let Some(panels) = self.panels.get_mut() {
            panels.push((self.quads.len(), panel * transformation, snap));
        }
    }

    pub fn panels(&self) -> &[(usize, Panel, bool)] {
        self.panels.get().map_or(&[], Vec::as_slice)
    }

    /// Marks the last quad drawn as a CSS box.
    #[cfg(feature = "css")]
    pub fn mark_css(&mut self) {
        if let (Some(marks), Some(last)) =
            (self.css_quads.get_mut(), self.quads.len().checked_sub(1))
        {
            marks.push(last);
        }
    }

    /// Whether the quad at `index` is drawn as a CSS box.
    pub fn is_css(&self, index: usize) -> bool {
        self.css_quads
            .get()
            .is_some_and(|marks| marks.binary_search(&index).is_ok())
    }

    pub fn draw_paragraph(
        &mut self,
        paragraph: &Paragraph,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        let paragraph = Text::Paragraph {
            paragraph: paragraph.downgrade(),
            position,
            color,
            clip_bounds,
            transformation,
        };

        self.text.push(Item::Live(paragraph));
    }

    pub fn draw_editor(
        &mut self,
        editor: &Editor,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        let editor = Text::Editor {
            editor: editor.downgrade(),
            position,
            color,
            clip_bounds,
            transformation,
        };

        self.text.push(Item::Live(editor));
    }

    pub fn draw_text(
        &mut self,
        text: core::Text,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        let text = Text::Cached {
            content: text.content,
            bounds: Rectangle::new(position, text.bounds) * transformation,
            color,
            size: text.size * transformation.scale_factor(),
            line_height: text.line_height.to_absolute(text.size) * transformation.scale_factor(),
            font: text.font,
            align_x: text.align_x,
            align_y: text.align_y,
            shaping: text.shaping,
            wrapping: text.wrapping,
            ellipsis: text.ellipsis,
            letter_spacing: text.letter_spacing,
            clip_bounds: clip_bounds * transformation,
        };

        self.text.push(Item::Live(text));
    }

    pub fn draw_text_raw(&mut self, raw: graphics::text::Raw, transformation: Transformation) {
        let raw = Text::Raw {
            raw,
            transformation,
        };

        self.text.push(Item::Live(raw));
    }

    pub fn draw_text_group(
        &mut self,
        text: Vec<Text>,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        self.text
            .push(Item::Group(text, clip_bounds, transformation));
    }

    pub fn draw_text_cache(
        &mut self,
        text: Arc<[Text]>,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        self.text
            .push(Item::Cached(text, clip_bounds, transformation));
    }

    pub fn draw_image(&mut self, image: Image, transformation: Transformation) {
        match image {
            Image::Raster {
                image,
                bounds,
                clip_bounds,
            } => {
                self.draw_raster(image, bounds, clip_bounds, transformation);
            }
            Image::Vector {
                svg,
                bounds,
                clip_bounds,
            } => {
                self.draw_svg(svg, bounds, clip_bounds, transformation);
            }
        }
    }

    pub fn draw_raster(
        &mut self,
        image: core::Image,
        bounds: Rectangle,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        let image = Image::Raster {
            image: core::Image {
                border_radius: image.border_radius * transformation.scale_factor(),
                ..image
            },
            bounds: bounds * transformation,
            clip_bounds: clip_bounds * transformation,
        };

        self.images.push(image);
    }

    pub fn draw_svg(
        &mut self,
        svg: Svg,
        bounds: Rectangle,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        let svg = Image::Vector {
            svg,
            bounds: bounds * transformation,
            clip_bounds: clip_bounds * transformation,
        };

        self.images.push(svg);
    }

    pub fn draw_primitive_group(
        &mut self,
        primitives: Vec<Primitive>,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        self.primitives.push(Item::Group(
            primitives,
            clip_bounds * transformation,
            transformation,
        ));
    }

    pub fn draw_primitive_cache(
        &mut self,
        primitives: Arc<[Primitive]>,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        self.primitives.push(Item::Cached(
            primitives,
            clip_bounds * transformation,
            transformation,
        ));
    }

    /// Around what this layer draws, without the slack damage tracking
    /// keeps: the rectangles a browser joins into a picture's outline.
    #[cfg(feature = "css")]
    pub fn outline(&self, cache: &mut graphics::text::Cache) -> Option<Rectangle> {
        let quads = self.quads.iter().map(|(quad, _)| {
            if quad.shadow.color.a > 0.0 {
                quad.bounds.union(&crate::shadow::bounds(quad))
            } else {
                quad.bounds
            }
        });
        let panels = self.panels().iter().map(|(_, panel, _)| panel.bounds);
        let text = self.text.iter().flat_map(|item| {
            let transformation = item.transformation();
            item.as_slice()
                .iter()
                .filter_map(|text| text.laid_out(cache))
                .map(move |bounds| bounds * transformation)
                .collect::<Vec<_>>()
        });
        let primitives = self.primitives.iter().flat_map(|item| match item {
            Item::Live(primitive) => vec![primitive.visible_bounds()],
            Item::Group(primitives, group_bounds, transformation) => primitives
                .iter()
                .map(|primitive| primitive.visible_bounds() * *transformation)
                .filter_map(|bounds| bounds.intersection(group_bounds))
                .collect(),
            Item::Cached(_primitives, bounds, _transformation) => vec![*bounds],
        });
        let images = self.images.iter().map(Image::bounds);
        let cached = self.cached.iter().map(|cached| cached.target);

        quads
            .chain(panels)
            .chain(text)
            .chain(primitives)
            .chain(images)
            .chain(cached)
            .filter_map(|bounds| bounds.intersection(&self.bounds))
            .reduce(|a, b| a.union(&b))
    }

    /// Measures where the texts draw their glyphs at `scale_factor`, laid out with `cache`.
    pub fn measure(&mut self, cache: &mut graphics::text::Cache, scale_factor: f32) {
        if self.inks.scale_factor == scale_factor && self.inks.items.len() == self.text.len() {
            return;
        }

        let items = self.text.iter().map(|item| {
            let transformation = Transformation::scale(scale_factor) * item.transformation();
            item.as_slice()
                .iter()
                .map(|text| Some(text.ink(cache, transformation)? * (1.0 / scale_factor)))
                .collect()
        });
        self.inks = Inks {
            items: items.collect(),
            scale_factor,
        };
    }

    /// Where the text at `index` of the text item at `item` draws its glyphs, in logical
    /// pixels: the box it is laid out in when the layer is not measured.
    pub fn ink(&self, item: usize, index: usize) -> Option<Rectangle> {
        if let Some(inks) = self.inks.items.get(item) {
            return inks.get(index).copied().flatten();
        }

        let item = self.text.get(item)?;
        let bounds = item.as_slice().get(index)?.visible_bounds()?;
        Some((bounds * item.transformation()).expand(2.0))
    }

    /// Each quad and panel, in the order they are drawn.
    fn boxes(&self) -> Vec<Shape<'_>> {
        let mut panels = self.panels().iter().peekable();
        let mut boxes = Vec::with_capacity(self.quads.len() + self.panels().len());

        for index in 0..=self.quads.len() {
            while let Some((_, panel, snap)) = panels.next_if(|(below, ..)| *below <= index) {
                boxes.push(Shape::Panel(panel, *snap));
            }
            if let Some(quad) = self.quads.get(index) {
                boxes.push(Shape::Quad(quad, self.is_css(index)));
            }
        }

        boxes
    }

    /// Each text, with how it is placed and where it draws its glyphs, in logical pixels.
    fn texts(&self) -> Vec<(Transformation, &Text, Option<Rectangle>)> {
        let items = self.text.iter().enumerate();

        items
            .flat_map(|(item, group)| {
                let transformation = group.transformation();
                let texts = group.as_slice().iter().enumerate();
                texts.map(move |(index, text)| (transformation, text, self.ink(item, index)))
            })
            .collect()
    }

    /// The area this layer draws on, as damage tracking measures it; `None`
    /// when it draws nothing.
    pub fn content_bounds(&self) -> Option<Rectangle> {
        let layer_bounds = self.bounds.expand(1.0);

        let quads = self.quads.iter().map(|(quad, _)| reach(quad));

        // Only `css` draws panels; without it the code goes.
        #[cfg(feature = "css")]
        let panels = self
            .panels()
            .iter()
            .map(|(_, panel, _)| panel.bounds.expand(1.0));
        #[cfg(not(feature = "css"))]
        let panels = std::iter::empty();

        let text = self.texts().into_iter().filter_map(|(_, _, ink)| ink);

        let primitives = self.primitives.iter().flat_map(|item| match item {
            Item::Live(primitive) => vec![primitive.ink_bounds(Transformation::IDENTITY)],
            Item::Group(primitives, group_bounds, transformation) => primitives
                .iter()
                .map(|primitive| primitive.ink_bounds(*transformation))
                .filter_map(|bounds| bounds.intersection(group_bounds))
                .collect(),
            Item::Cached(_primitives, bounds, _transformation) => vec![*bounds],
        });

        let images = self.images.iter().map(image_reach);

        let backdrop = self
            .backdrop
            .iter()
            .map(|(filter, _)| filter.bounds.expand(1.0));
        let cached = self.cached.iter().map(Cached::area);

        quads
            .chain(panels)
            .chain(text)
            .chain(primitives)
            .chain(images)
            .chain(backdrop)
            .chain(cached)
            .filter_map(|bounds| bounds.intersection(&layer_bounds))
            .reduce(|a, b| a.union(&b))
    }

    pub fn damage(previous: &Self, current: &Self) -> Vec<Rectangle> {
        if previous.pictures().is_empty() && current.pictures().is_empty() {
            return Self::content_damage(previous, current);
        }

        // What changes inside a group can show anywhere the group draws.
        if previous.pictures == current.pictures
            && Self::content_damage(previous, current).is_empty()
        {
            return vec![];
        }

        let areas = [previous.drawn_area(), current.drawn_area()];
        areas.into_iter().flatten().collect()
    }

    fn pictures(&self) -> &[graphics::group::Picture] {
        self.pictures.get().map_or(&[], Vec::as_slice)
    }

    /// Where the glass this layer holds the place of is on the frame, if it is one.
    pub fn glass_area(&self) -> Option<Rectangle> {
        let (glass, around) = self.pictures().split_first()?;
        let _ = glass.glass?;
        around.iter().try_fold(glass.area(), |area, picture| {
            let landed = match picture.tile {
                Some(_) => None,
                None => picture
                    .matrix
                    .bounds(area.expand(graphics::filter::reach(&picture.filters))),
            };
            landed.map_or(Some(picture.clip), |landed| {
                landed.intersection(&picture.clip)
            })
        })
    }

    /// Everywhere this layer draws on the frame, if it draws anything.
    pub fn drawn_area(&self) -> Option<Rectangle> {
        if let Some(picture) = self.pictures().last() {
            return Some(picture.area());
        }
        let stretch = self.group_stretch.map(|stretch| stretch.bounds);
        let areas = self.content_bounds().into_iter().chain(stretch);
        areas.reduce(|a, b| a.union(&b))
    }

    fn content_damage(previous: &Self, current: &Self) -> Vec<Rectangle> {
        if previous.bounds != current.bounds || previous.bounds_radius != current.bounds_radius {
            return vec![previous.bounds, current.bounds];
        }

        if previous.group_opacity != current.group_opacity
            || previous.group_stretch != current.group_stretch
        {
            return previous
                .content_bounds()
                .into_iter()
                .chain(current.content_bounds())
                .chain(previous.group_stretch.map(|stretch| stretch.bounds))
                .chain(current.group_stretch.map(|stretch| stretch.bounds))
                .collect();
        }

        let layer_bounds = current.bounds.expand(1.0);

        let mut damage = damage::list(
            &previous.boxes(),
            &current.boxes(),
            |item| {
                let reach = match item {
                    Shape::Quad((quad, _), _) => reach(quad),
                    Shape::Panel(panel, _) => panel.bounds.expand(1.0),
                };
                reach.intersection(&layer_bounds).into_iter().collect()
            },
            Shape::eq,
        );

        let text = damage::list(
            &previous.texts(),
            &current.texts(),
            |(_, _, ink)| {
                ink.and_then(|ink| ink.intersection(&layer_bounds))
                    .into_iter()
                    .collect()
            },
            |(transformation_a, text_a, _), (transformation_b, text_b, _)| {
                transformation_a == transformation_b && text_a == text_b
            },
        );

        let primitives = damage::list(
            &previous.primitives,
            &current.primitives,
            |item| match item {
                Item::Live(primitive) => vec![primitive.ink_bounds(Transformation::IDENTITY)],
                Item::Group(primitives, group_bounds, transformation) => primitives
                    .as_slice()
                    .iter()
                    .map(|primitive| primitive.ink_bounds(*transformation))
                    .filter_map(|bounds| bounds.intersection(group_bounds))
                    .collect(),
                Item::Cached(_primitives, bounds, _transformation) => {
                    vec![*bounds]
                }
            },
            |primitive_a, primitive_b| match (primitive_a, primitive_b) {
                (
                    Item::Cached(cache_a, bounds_a, transformation_a),
                    Item::Cached(cache_b, bounds_b, transformation_b),
                ) => {
                    Arc::ptr_eq(cache_a, cache_b)
                        && bounds_a == bounds_b
                        && transformation_a == transformation_b
                }
                _ => false,
            },
        );

        let images = damage::list(
            &previous.images,
            &current.images,
            |image| vec![image_reach(image)],
            Image::eq,
        );

        damage.extend(text);
        damage.extend(primitives);
        damage.extend(images);
        if previous.backdrop != current.backdrop
            || previous.backdrop_steps != current.backdrop_steps
        {
            damage.extend(
                previous
                    .backdrop
                    .iter()
                    .chain(current.backdrop.iter())
                    .map(|(filter, _)| filter.bounds.expand(1.0)),
            );
        }
        let cached = || previous.cached.iter().chain(&current.cached);
        if previous.cached != current.cached {
            // Where it was and where it is, each as large as it is drawn.
            damage.extend(cached().filter_map(|cached| cached.area().intersection(&layer_bounds)));
        }
        damage
    }
}

/// A quad or a panel of a [`Layer`].
#[derive(Clone, Copy, PartialEq)]
enum Shape<'a> {
    /// With whether it is drawn as a CSS box.
    Quad(&'a (Quad, Background), bool),
    /// With whether it lands on whole pixels.
    Panel(&'a Panel, bool),
}

/// Everywhere `quad` can draw: a box outside its layer can still cast a shadow into it.
fn reach(quad: &Quad) -> Rectangle {
    // Antialiasing and snapping reach a pixel past it.
    let bounds = quad.bounds.expand(1.0);

    if quad.shadow.color.a > 0.0 {
        bounds.expand(
            quad.shadow.offset.x.abs().max(quad.shadow.offset.y.abs())
                + crate::shadow::reach(&quad.shadow),
        )
    } else {
        bounds
    }
}

/// Everywhere `image` can draw.
fn image_reach(image: &Image) -> Rectangle {
    image.bounds().expand(match image {
        Image::Raster { .. } => 1.0,
        // Its corner and its size are each cut to whole pixels, which moves the centre it
        // is turned on too.
        Image::Vector { .. } => 2.0,
    })
}

impl Default for Layer {
    fn default() -> Self {
        Self {
            bounds: Rectangle::INFINITE,
            bounds_radius: None,
            backdrop: None,
            backdrop_steps: Vec::new(),
            group_opacity: 1.0,
            group_stretch: None,
            pictures: core::css::Only::default(),
            quads: Vec::new(),
            panels: core::css::Only::default(),
            css_quads: core::css::Only::default(),
            primitives: Vec::new(),
            text: Vec::new(),
            images: Vec::new(),
            inks: Inks::default(),
            cached: None,
        }
    }
}

impl graphics::Layer for Layer {
    fn with_bounds(bounds: Rectangle) -> Self {
        Self {
            bounds,
            ..Self::default()
        }
    }

    fn bounds(&self) -> Rectangle {
        self.bounds
    }

    fn flush(&mut self) {}

    fn resize(&mut self, bounds: Rectangle) {
        self.bounds = bounds;
        self.bounds_radius = None;
    }

    fn reset(&mut self) {
        self.bounds = Rectangle::INFINITE;
        self.bounds_radius = None;

        self.backdrop = None;
        self.backdrop_steps.clear();
        self.group_opacity = 1.0;
        self.group_stretch = None;
        if let Some(pictures) = self.pictures.get_mut() {
            pictures.clear();
        }
        self.quads.clear();
        if let Some(panels) = self.panels.get_mut() {
            panels.clear();
        }
        if let Some(marks) = self.css_quads.get_mut() {
            marks.clear();
        }
        self.primitives.clear();
        self.text.clear();
        self.inks = Inks::default();
        self.images.clear();
        self.cached = None;
    }

    fn set_clip_radius(&mut self, radius: core::border::Radius) {
        self.bounds_radius = Some(radius);
    }

    fn clip_radius(&self) -> Option<core::border::Radius> {
        self.bounds_radius
    }

    fn start(&self) -> usize {
        if self.backdrop.is_some() || self.cached.is_some() {
            return 0;
        }
        if !self.quads.is_empty() || !self.panels().is_empty() {
            return 1;
        }

        if !self.primitives.is_empty() {
            return 2;
        }

        if !self.images.is_empty() {
            return 3;
        }

        if !self.text.is_empty() {
            return 4;
        }

        usize::MAX
    }

    fn end(&self) -> usize {
        if self.backdrop.is_some() || self.cached.is_some() {
            return usize::MAX;
        }
        if !self.text.is_empty() {
            return 4;
        }

        if !self.images.is_empty() {
            return 3;
        }

        if !self.primitives.is_empty() {
            return 2;
        }

        if !self.quads.is_empty() || !self.panels().is_empty() {
            return 1;
        }

        0
    }

    fn merge(&mut self, layer: &mut Self) {
        if let Some(panels) = self.panels.get_mut()
            && let Some(added) = layer.panels.get_mut()
        {
            let below = self.quads.len();
            panels.extend(
                added
                    .drain(..)
                    .map(|(quads, panel, snap)| (below + quads, panel, snap)),
            );
        }
        if let Some(marks) = self.css_quads.get_mut()
            && let Some(added) = layer.css_quads.get_mut()
        {
            let below = self.quads.len();
            marks.extend(added.drain(..).map(|index| below + index));
        }
        self.quads.append(&mut layer.quads);
        self.primitives.append(&mut layer.primitives);
        self.text.append(&mut layer.text);
        self.images.append(&mut layer.images);
    }
}

#[derive(Debug, Clone)]
pub enum Item<T> {
    Live(T),
    Group(Vec<T>, Rectangle, Transformation),
    Cached(Arc<[T]>, Rectangle, Transformation),
}

impl<T> Item<T> {
    pub fn transformation(&self) -> Transformation {
        match self {
            Item::Live(_) => Transformation::IDENTITY,
            Item::Group(_, _, transformation) | Item::Cached(_, _, transformation) => {
                *transformation
            }
        }
    }

    pub fn clip_bounds(&self) -> Rectangle {
        match self {
            Item::Live(_) => Rectangle::INFINITE,
            Item::Group(_, clip_bounds, _) | Item::Cached(_, clip_bounds, _) => *clip_bounds,
        }
    }

    /// The items, copied first when a cache shares them.
    pub fn make_mut(&mut self) -> &mut [T]
    where
        T: Clone,
    {
        match self {
            Item::Live(item) => std::slice::from_mut(item),
            Item::Group(group, _, _) => group.as_mut_slice(),
            Item::Cached(cache, _, _) => Arc::make_mut(cache),
        }
    }

    pub fn as_slice(&self) -> &[T] {
        match self {
            Item::Live(item) => std::slice::from_ref(item),
            Item::Group(group, _, _) => group.as_slice(),
            Item::Cached(cache, _, _) => cache,
        }
    }
}

#[cfg(all(test, feature = "css"))]
mod panel_tests {
    use super::*;
    use graphics::Layer as _;

    #[test]
    fn merging_layers_keeps_panels_between_their_quads() {
        let mut below = Layer::default();
        below.draw_quad(
            Quad::default(),
            Color::WHITE.into(),
            Transformation::IDENTITY,
        );
        let mut above = Layer::default();
        above.draw_panel(Panel::default(), Transformation::IDENTITY, true);
        above.draw_quad(
            Quad::default(),
            Color::WHITE.into(),
            Transformation::IDENTITY,
        );

        below.merge(&mut above);
        assert_eq!(below.quads.len(), 2);
        assert_eq!(below.panels()[0].0, 1);
    }
}
