use crate::cached_draw::Cached;
#[cfg(feature = "css")]
use crate::core::Vector;
use crate::core::{self, Background, Color, Point, Rectangle, Svg, Transformation, renderer};
use crate::graphics;
use crate::graphics::Mesh;
use crate::graphics::color;
use crate::graphics::layer;
use crate::graphics::mesh;
use crate::graphics::text::{Editor, Paragraph, cosmic_text};
use crate::image::{self, Image};
use crate::primitive::{self, Primitive};
use crate::quad::{self, Quad};
use crate::text::{self, Text};
use crate::triangle;

pub type Stack = layer::Stack<Layer>;

#[derive(Debug)]
pub struct Layer {
    pub bounds: Rectangle,
    /// When `Some`, this layer's quads are clipped to this *rounded* rectangle
    /// (in the layer's own logical-pixel space) on top of the rectangular scissor.
    pub rounded: Option<(Rectangle, core::border::Radius)>,
    pub quads: quad::Batch,
    pub triangles: triangle::Batch,
    pub primitives: primitive::Batch,
    pub images: image::Batch,
    pub text: text::Batch,
    /// Quads drawn *after* the text of this layer (e.g. strikethrough), so they
    /// overlay the glyphs instead of being occluded by them.
    pub overlay_quads: quad::Batch,
    /// Captured content, in a layer of its own.
    pub cached: Option<Cached>,
    /// Whether it holds shapes of a drawing. Nothing merges into those: shapes that meet on an
    /// edge each soften it, as in a browser, which one antialiased pass for both does not.
    holds_drawing: bool,
    pending_meshes: Vec<Mesh>,
    pending_text: Vec<Text>,
    /// What started this layer, for the frame profiler.
    #[cfg(feature = "profile")]
    pub(crate) label: Option<crate::core::profile::Label>,
}

impl Layer {
    /// What started this layer, for the frame profiler.
    #[inline]
    pub(crate) fn label(&self) -> Option<crate::core::profile::Label> {
        #[cfg(feature = "profile")]
        {
            self.label
        }
        #[cfg(not(feature = "profile"))]
        {
            None
        }
    }

    /// How many primitives this layer draws, for the frame profiler.
    pub(crate) fn primitive_count(&self) -> u32 {
        (self.quads.len()
            + self.overlay_quads.len()
            + self.triangles.len()
            + self.primitives.len()
            + self.images.len()
            + self.text.len()) as u32
    }

    /// Around what this layer draws, in its lengths: the rectangles a browser
    /// joins into a picture's outline.
    #[cfg(feature = "css")]
    pub fn outline(&self, cache: &mut graphics::text::Cache) -> Option<Rectangle> {
        let meshes = self.triangles.iter().flat_map(|item| match item {
            triangle::Item::Group {
                transformation,
                meshes,
            } => meshes
                .iter()
                .map(|mesh| mesh.clip_bounds() * *transformation)
                .collect::<Vec<_>>(),
            triangle::Item::Cached {
                transformation,
                cache,
            } => cache
                .batch()
                .iter()
                .map(|mesh| mesh.clip_bounds() * *transformation)
                .collect(),
        });

        self.quads
            .bounds()
            .into_iter()
            .chain(self.cached.as_ref().map(|cached| cached.target))
            .chain(self.overlay_quads.bounds())
            .chain(self.text.iter().filter_map(|item| item.bounds(cache)))
            .chain(self.images.iter().map(Image::bounds))
            .chain(self.primitives.iter().map(|primitive| primitive.bounds))
            .chain(meshes)
            .filter_map(|bounds| bounds.intersection(&self.bounds))
            .reduce(|a, b| a.union(&b))
    }

    /// Its rounded clip in physical pixels, if it has one.
    #[cfg(feature = "css")]
    pub(crate) fn rounded_clip(&self, scale_factor: f32) -> Option<crate::in_place::Clip> {
        self.rounded.map(|(bounds, radius)| {
            crate::in_place::Clip::new(bounds * scale_factor, Some((radius * scale_factor).into()))
        })
    }

    /// Moves it, with all it holds but its primitives.
    #[cfg(feature = "css")]
    pub(crate) fn shift(&mut self, pixels: Vector, pixel: f32) {
        let by = pixels * pixel;
        let transformation = Transformation::translate(by.x, by.y);
        self.bounds = self.bounds + by;
        self.rounded = self.rounded.map(|(bounds, radius)| (bounds + by, radius));
        self.quads.shift(pixels, pixel);
        self.overlay_quads.shift(pixels, pixel);
        for item in &mut self.triangles {
            let (triangle::Item::Group {
                transformation: at, ..
            }
            | triangle::Item::Cached {
                transformation: at, ..
            }) = item;
            *at = transformation * *at;
        }
        for item in &mut self.text {
            let (text::Item::Group {
                transformation: at, ..
            }
            | text::Item::Cached {
                transformation: at, ..
            }) = item;
            *at = transformation * *at;
        }
        for image in &mut self.images {
            let (Image::Raster {
                bounds,
                clip_bounds,
                ..
            }
            | Image::Vector {
                bounds,
                clip_bounds,
                ..
            }) = image;
            *bounds = *bounds + by;
            *clip_bounds = *clip_bounds + by;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.cached.is_none()
            && self.quads.is_empty()
            && self.triangles.is_empty()
            && self.primitives.is_empty()
            && self.images.is_empty()
            && self.text.is_empty()
            && self.overlay_quads.is_empty()
            && self.pending_meshes.is_empty()
            && self.pending_text.is_empty()
    }

    pub fn draw_quad(
        &mut self,
        quad: renderer::Quad,
        background: Background,
        transformation: Transformation,
        css: core::css::Only<bool>,
    ) {
        #[cfg(feature = "css")]
        let background = background.moved(quad.bounds, transformation);
        let mut quad = to_gpu_quad(quad, transformation);
        // The shaders read the second bit as a CSS box.
        if css.get().is_some_and(|css| *css) {
            quad.snap |= 2;
        }
        self.quads.add(quad, &background);
    }

    #[cfg(feature = "css")]
    pub fn draw_panel(
        &mut self,
        panel: renderer::Panel,
        transformation: Transformation,
        snap: bool,
    ) {
        self.quads.add_panel(panel * transformation, snap);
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

        self.pending_text.push(paragraph);
    }

    pub fn draw_editor(
        &mut self,
        editor: &Editor,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        // Quads render before text within a layer, so highlight backgrounds and
        // underlines drawn here sit behind/below the glyphs (correct z-order).
        self.add_text_decorations(editor.buffer(), position, color, transformation);

        let editor = Text::Editor {
            editor: editor.downgrade(),
            position,
            color,
            clip_bounds,
            transformation,
        };

        self.pending_text.push(editor);
    }

    /// Adds highlight-background and underline decoration quads for a laid-out
    /// text `buffer` to this layer's quad batch.
    ///
    /// A layer renders its quads before its text, so backgrounds (behind the
    /// glyphs) and underlines (below the baseline) go in the normal quad batch.
    /// Strikethrough crosses the glyphs, so it must render *after* the text — it
    /// goes in `overlay_quads`, which is rendered as a post-text pass.
    fn add_text_decorations(
        &mut self,
        buffer: &cosmic_text::Buffer,
        position: Point,
        color: Color,
        transformation: Transformation,
    ) {
        let decoration_color = |decoration: cosmic_text::Decoration, glyph_color| match decoration
            .color_opt
            .or(glyph_color)
        {
            Some(c) => {
                let mut fill = from_cosmic_color(c);
                fill.a *= color.a;
                fill
            }
            None => color,
        };

        for run in buffer.layout_runs() {
            // Highlight backgrounds (behind the glyphs).
            for glyph in run.glyphs {
                let Some(background) = glyph.background_opt else {
                    continue;
                };
                let mut fill = from_cosmic_color(background);
                fill.a *= color.a;
                self.fill_decoration(
                    Rectangle {
                        x: position.x + glyph.x,
                        y: position.y + run.line_top,
                        width: glyph.w,
                        height: run.line_height,
                    },
                    fill,
                    transformation,
                    false,
                );
            }

            // Underlines (below the baseline).
            for glyph in run.glyphs {
                let Some(underline) = glyph.underline_opt else {
                    continue;
                };
                let thickness = (glyph.font_size * 0.06).max(1.0);
                self.fill_decoration(
                    Rectangle {
                        x: position.x + glyph.x,
                        y: position.y + run.line_y + glyph.font_size * 0.1,
                        width: glyph.w,
                        height: thickness,
                    },
                    decoration_color(underline, glyph.color_opt),
                    transformation,
                    false,
                );
            }

            // Strikethrough (over the glyphs, via the overlay batch).
            for glyph in run.glyphs {
                let Some(strikethrough) = glyph.strikethrough_opt else {
                    continue;
                };
                let thickness = (glyph.font_size * 0.06).max(1.0);
                self.fill_decoration(
                    Rectangle {
                        x: position.x + glyph.x,
                        y: position.y + run.line_y - glyph.font_size * 0.3,
                        width: glyph.w,
                        height: thickness,
                    },
                    decoration_color(strikethrough, glyph.color_opt),
                    transformation,
                    true,
                );
            }
        }
    }

    fn fill_decoration(
        &mut self,
        bounds: Rectangle,
        fill: Color,
        transformation: Transformation,
        overlay: bool,
    ) {
        if bounds.width <= 0.0 || bounds.height <= 0.0 || fill.a <= 0.0 {
            return;
        }
        let quad = to_gpu_quad(
            renderer::Quad {
                bounds,
                border: core::Border::default(),
                shadow: core::Shadow::default(),
                snap: true,
                border_only: false,
            },
            transformation,
        );
        let background = Background::Color(fill);
        if overlay {
            self.overlay_quads.add(quad, &background);
        } else {
            self.quads.add(quad, &background);
        }
    }

    pub fn draw_text(
        &mut self,
        text: crate::core::Text,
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

        self.pending_text.push(text);
    }

    pub fn draw_text_raw(&mut self, raw: graphics::text::Raw, transformation: Transformation) {
        let raw = Text::Raw {
            raw,
            transformation,
        };

        self.pending_text.push(raw);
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

    pub fn draw_mesh(&mut self, mut mesh: Mesh, transformation: Transformation) {
        match &mut mesh {
            Mesh::Solid {
                transformation: local_transformation,
                ..
            }
            | Mesh::Gradient {
                transformation: local_transformation,
                ..
            } => {
                *local_transformation = *local_transformation * transformation;
            }
        }

        self.pending_meshes.push(mesh);
    }

    pub fn draw_mesh_group(&mut self, meshes: Vec<Mesh>, transformation: Transformation) {
        self.flush_meshes();

        // A drawing of text alone.
        if meshes.is_empty() {
            return;
        }

        self.holds_drawing = true;
        self.triangles.push(triangle::Item::Group {
            meshes: meshes.into(),
            transformation,
        });
    }

    pub fn draw_mesh_cache(&mut self, cache: mesh::Cache, transformation: Transformation) {
        self.flush_meshes();

        self.triangles.push(triangle::Item::Cached {
            cache,
            transformation,
        });
    }

    pub fn draw_text_group(&mut self, text: Vec<Text>, transformation: Transformation) {
        self.flush_text();

        // A drawing of shapes alone.
        if text.is_empty() {
            return;
        }

        self.text.push(text::Item::Group {
            text,
            transformation,
        });
    }

    pub fn draw_text_cache(&mut self, cache: text::Cache, transformation: Transformation) {
        self.flush_text();

        self.text.push(text::Item::Cached {
            cache,
            transformation,
        });
    }

    pub fn draw_primitive(
        &mut self,
        bounds: Rectangle,
        primitive: impl Primitive,
        transformation: Transformation,
    ) {
        let bounds = bounds * transformation;

        self.primitives
            .push(primitive::Instance::new(bounds, primitive));
    }

    /// Whether it holds meshes or nothing.
    pub fn holds_meshes_alone(&self) -> bool {
        use graphics::Layer as _;

        let (first, last) = (self.start(), self.last());
        first > last || (first, last) == (2, 2)
    }

    /// The highest level it holds anything on, or 0.
    fn last(&self) -> usize {
        if self.cached.is_some() {
            return usize::MAX;
        }

        if !self.overlay_quads.is_empty() {
            return 7;
        }

        if !self.text.is_empty() {
            return 6;
        }

        if !self.images.is_empty() {
            return 5;
        }

        // A layer draws the primitives that need their own pass after its other ones,
        // so two layers with primitives never merge: the lower could end up on top.
        if !self.primitives.is_empty() {
            return 4;
        }

        if !self.triangles.is_empty() {
            return 2;
        }

        if !self.quads.is_empty() {
            return 1;
        }

        0
    }

    fn flush_meshes(&mut self) {
        if !self.pending_meshes.is_empty() {
            self.triangles.push(triangle::Item::Group {
                transformation: Transformation::IDENTITY,
                meshes: std::mem::take(&mut self.pending_meshes).into(),
            });
        }
    }

    fn flush_text(&mut self) {
        if !self.pending_text.is_empty() {
            self.text.push(text::Item::Group {
                transformation: Transformation::IDENTITY,
                text: std::mem::take(&mut self.pending_text),
            });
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

    fn flush(&mut self) {
        self.flush_meshes();
        self.flush_text();
    }

    fn resize(&mut self, bounds: Rectangle) {
        self.bounds = bounds;
        self.rounded = None;
    }

    fn reset(&mut self) {
        self.bounds = Rectangle::INFINITE;
        self.rounded = None;

        self.quads.clear();
        self.triangles.clear();
        self.primitives.clear();
        self.text.clear();
        self.images.clear();
        self.overlay_quads.clear();
        self.cached = None;
        self.holds_drawing = false;
        self.pending_meshes.clear();
        self.pending_text.clear();
        #[cfg(feature = "profile")]
        {
            self.label = None;
        }
    }

    fn set_clip_radius(&mut self, radius: core::border::Radius) {
        self.rounded = Some((self.bounds, radius));
    }

    fn clip_radius(&self) -> Option<core::border::Radius> {
        self.rounded.map(|(_, radius)| radius)
    }

    fn rounded_bounds(&self) -> Option<Rectangle> {
        self.rounded.map(|(bounds, _)| bounds)
    }

    fn start(&self) -> usize {
        // It has a layer of its own: nothing merges above or below it.
        if self.cached.is_some() {
            return 0;
        }

        if !self.quads.is_empty() {
            return 1;
        }

        if !self.triangles.is_empty() {
            return 2;
        }

        if !self.primitives.is_empty() {
            return 3;
        }

        if !self.images.is_empty() {
            return 5;
        }

        if !self.text.is_empty() {
            return 6;
        }

        if !self.overlay_quads.is_empty() {
            return 7;
        }

        usize::MAX
    }

    fn end(&self) -> usize {
        // As if text followed the shapes: only text and what goes over it merges in.
        let least = if self.holds_drawing { 6 } else { 0 };

        self.last().max(least)
    }

    fn merge(&mut self, layer: &mut Self) {
        self.quads.append(&mut layer.quads);
        self.triangles.append(&mut layer.triangles);
        self.primitives.append(&mut layer.primitives);
        self.images.append(&mut layer.images);
        self.text.append(&mut layer.text);
        self.overlay_quads.append(&mut layer.overlay_quads);
        self.holds_drawing |= layer.holds_drawing;
    }
}

impl Default for Layer {
    #[allow(clippy::default_constructed_unit_structs)]
    fn default() -> Self {
        Self {
            bounds: Rectangle::INFINITE,
            rounded: None,
            quads: quad::Batch::default(),
            triangles: triangle::Batch::default(),
            primitives: primitive::Batch::default(),
            text: text::Batch::default(),
            images: image::Batch::default(),
            overlay_quads: quad::Batch::default(),
            cached: None,
            holds_drawing: false,
            pending_meshes: Vec::new(),
            pending_text: Vec::new(),
            #[cfg(feature = "profile")]
            label: None,
        }
    }
}

/// Build a GPU [`Quad`] from a renderer quad under a transformation.
fn to_gpu_quad(quad: renderer::Quad, transformation: Transformation) -> Quad {
    let bounds = quad.bounds * transformation;

    Quad {
        position: [bounds.x, bounds.y],
        size: [bounds.width, bounds.height],
        border_color: color::pack(quad.border.color),
        border_radius: (quad.border.radius * transformation.scale_factor()).into(),
        border_widths: {
            let w = quad.border.widths();
            let s = transformation.scale_factor();
            [w[0] * s, w[1] * s, w[2] * s, w[3] * s]
        },
        shadow_color: color::pack(quad.shadow.color),
        shadow_offset: (quad.shadow.offset * transformation.scale_factor()).into(),
        shadow_blur_radius: quad.shadow.blur_radius * transformation.scale_factor(),
        shadow_inset: quad.shadow.inset as u32,
        shadow_spread_radius: quad.shadow.spread_radius * transformation.scale_factor(),
        snap: quad.snap as u32,
        border_only: quad.border_only as u32,
        border_dash: quad.border.dash.map_or([0.0; 2], |dash| {
            let width = quad.border.widths().into_iter().fold(0.0, f32::max);
            let dash = dash.around(quad.bounds.size(), quad.border.radius.into(), width);
            let s = transformation.scale_factor();
            [dash.on * s, dash.off * s]
        }),
    }
}

/// Convert a cosmic-text color to an iced [`Color`].
fn from_cosmic_color(color: cosmic_text::Color) -> Color {
    let [r, g, b, a] = color.as_rgba();
    Color::from_rgba8(r, g, b, a as f32 / 255.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> Rectangle {
        Rectangle::new(Point::ORIGIN, core::Size::new(100.0, 50.0))
    }

    #[test]
    fn a_split_keeps_the_rounded_clip() {
        // An opacity group continues in a split layer, which must keep the corners.
        let mut stack = Stack::new();
        stack.push_clip_rounded(card(), 12.0.into());
        stack.split();
        let split = stack.as_slice().last().expect("a layer");
        assert_eq!(split.bounds, card());
        assert_eq!(split.rounded, Some((card(), 12.0.into())));
    }

    /// Blurred shapes share a picture only in layers that hold nothing else.
    #[test]
    fn drawings_stay_apart_and_hold_meshes_alone() {
        let mesh = || Mesh::Solid {
            buffers: graphics::mesh::Indexed {
                vertices: Vec::new(),
                indices: Vec::new(),
            },
            transformation: Transformation::IDENTITY,
            clip_bounds: card(),
        };
        let mut stack = Stack::new();
        for _ in 0..2 {
            stack.push_clip(card());
            let (layer, transformation) = stack.current_mut();
            layer.draw_mesh_group(vec![mesh()], transformation);
            layer.draw_text_group(Vec::new(), transformation);
            stack.pop_clip();
        }
        stack.merge();

        let drawings: Vec<_> = stack
            .iter()
            .filter(|layer| !layer.triangles.is_empty())
            .collect();
        assert_eq!(drawings.len(), 2);
        assert!(drawings.iter().all(|layer| layer.holds_meshes_alone()));
    }

    #[derive(Debug)]
    struct Nothing;

    struct NoPipeline;

    impl primitive::Pipeline for NoPipeline {
        fn new(_: &wgpu::Device, _: &wgpu::Queue, _: wgpu::TextureFormat) -> Self {
            Self
        }
    }

    impl Primitive for Nothing {
        type Pipeline = NoPipeline;

        fn prepare(
            &self,
            _: &mut Self::Pipeline,
            _: &wgpu::Device,
            _: &wgpu::Queue,
            _: &Rectangle,
            _: &graphics::Viewport,
        ) {
        }
    }

    #[test]
    fn layers_with_primitives_stay_apart() {
        let mut stack = Stack::new();
        for _ in 0..2 {
            stack.push_clip(card());
            let (layer, transformation) = stack.current_mut();
            layer.draw_primitive(card(), Nothing, transformation);
            stack.pop_clip();
        }
        stack.merge();

        let left: Vec<_> = stack.iter().map(|layer| layer.primitives.len()).collect();
        assert_eq!(left, [0, 1, 1]);
    }
}
