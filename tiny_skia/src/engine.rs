use crate::Primitive;
use crate::clip::{Clip, Damage, LayerClip, Saved};
use crate::core::renderer::Quad;
use crate::core::{Background, Color, Gradient, Point, Rectangle, Size, Transformation, Vector};
use crate::gradient;
use crate::graphics::group::whole_radius;
use crate::graphics::{Image, Text};
use crate::shadow;
use crate::text;

#[derive(Debug)]
pub struct Engine {
    text_pipeline: text::Pipeline,
    /// The pixels per length across and down where a picture drawn upright
    /// lands, for a CSS box's corners.
    pub(crate) css_axes: Option<(f32, f32)>,
    /// Whether a CSS box's border widths keep their lengths, for a piece of
    /// it cached finer than the pixels it lands on.
    pub(crate) css_exact_widths: bool,
    saved: Saved,
    gradients: gradient::Cache,

    covers: crate::cover::Covers,

    #[cfg(feature = "image")]
    pub(crate) raster_pipeline: crate::raster::Pipeline,
    #[cfg(feature = "svg")]
    pub(crate) vector_pipeline: crate::vector::Pipeline,
}

impl Engine {
    /// The layouts of cached text, kept between frames.
    pub fn text_cache(&self) -> std::cell::RefMut<'_, crate::graphics::text::Cache> {
        self.text_pipeline.cache()
    }

    pub fn new() -> Self {
        Self {
            text_pipeline: text::Pipeline::new(),
            css_axes: None,
            css_exact_widths: false,
            covers: crate::cover::Covers::default(),
            saved: Saved::default(),
            gradients: gradient::Cache::default(),
            #[cfg(feature = "image")]
            raster_pipeline: crate::raster::Pipeline::new(),
            #[cfg(feature = "svg")]
            vector_pipeline: crate::vector::Pipeline::new(),
        }
    }

    pub fn draw_quad(
        &mut self,
        quad: &Quad,
        background: &Background,
        transformation: Transformation,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: &tiny_skia::Mask,
        clip_bounds: Rectangle,
        force_clip: bool,
        warp: Option<tiny_skia::Transform>,
        css: crate::core::css::Only<bool>,
        damage: Option<Damage>,
    ) {
        // Whether the quad is drawn as a browser draws a CSS box.
        let css = css.get().copied().unwrap_or(false);
        // Only `css` draws a box through a warp; without it the code goes.
        #[cfg(not(feature = "css"))]
        let warp: Option<tiny_skia::Transform> = warp.and(None);
        let Some(placed) = within_reach(quad.bounds) else {
            return;
        };
        let moved;
        let quad = if quad.snap || placed != quad.bounds {
            let bounds = if quad.snap {
                snap(placed, transformation)
            } else {
                placed
            };
            moved = Quad { bounds, ..*quad };
            &moved
        } else {
            quad
        };

        let local_bounds = quad.bounds * transformation;
        let local_shadow =
            (quad.shadow.color.a > 0.0).then(|| shadow::bounds(quad) * transformation);
        // Through a warp, every test against the clip uses where a box lands.
        let landed =
            |bounds: Rectangle| warp.map_or(Some(bounds), |warp| warped_bounds(bounds, warp));
        let Some(physical_bounds) = landed(local_bounds) else {
            return;
        };
        let shadow_bounds = local_shadow.and_then(landed);
        let is_flat = quad.bounds.width <= 0.0 || quad.bounds.height <= 0.0;
        let fill_damaged = !is_flat && clip_bounds.intersects(&physical_bounds);

        // A shadow reaches past its quad, so damage on the shadow alone must still
        // repaint it; the damaged area was cleared to the background.
        if !fill_damaged && !shadow_bounds.is_some_and(|bounds| clip_bounds.intersects(&bounds)) {
            return;
        }

        let transform = warp.map_or(into_transform(transformation), |warp| {
            into_transform(transformation).post_concat(warp)
        });
        let force_clip = force_clip || warp.is_some();

        // Resolve per-side border widths
        // Through a warp, or into a piece cached for one, the widths were
        // already put on the pixels they land on.
        let border_widths = if warp.is_some() || self.css_exact_widths {
            quad.border.widths()
        } else {
            quad.border
                .widths()
                .map(|width| snap_border_width(width, transformation.scale_factor()))
        };
        let max_border_width = border_widths[0]
            .max(border_widths[1])
            .max(border_widths[2])
            .max(border_widths[3])
            .min(quad.bounds.width / 2.0)
            .min(quad.bounds.height / 2.0);

        // For fill/radius calculations, use max border width
        let border_width = max_border_width;

        let mut fill_border_radius = <[f32; 4]>::from(quad.border.radius);

        for radius in &mut fill_border_radius {
            *radius = (*radius)
                .min(quad.bounds.width / 2.0)
                .min(quad.bounds.height / 2.0);
        }

        // A browser draws a corner between two drawn sides of a solid border,
        // larger than they are wide, at a whole pixel of radius on each axis
        // of the page, which may make it a quarter ellipse here.
        let mut corner_radii = fill_border_radius.map(|radius| (radius, radius));
        if crate::core::css::ENABLED
            && css
            && quad.border.color.a > 0.0
            && quad.border.dash.is_none()
        {
            let scale = transformation.scale_factor();
            let (across, down) = match warp {
                Some(warp) => {
                    let (x, y) =
                        crate::graphics::group::axis_scales([warp.sx, warp.ky], [warp.kx, warp.sy]);
                    (x * scale, y * scale)
                }
                None => self.css_axes.unwrap_or((scale, scale)),
            };
            let [top, right, bottom, left] = border_widths;
            let between = [top, right, bottom, left].map(|width| width > 0.0);
            let between = [
                between[0] && between[3],
                between[0] && between[1],
                between[2] && between[1],
                between[2] && between[3],
            ];
            let sides = [(left, top), (right, top), (right, bottom), (left, bottom)];
            for ((corner, between), (h, v)) in corner_radii.iter_mut().zip(between).zip(sides) {
                if between {
                    *corner = (
                        whole_radius(corner.0, h, across),
                        whole_radius(corner.1, v, down),
                    );
                }
            }
            if corner_radii.iter().all(|(h, v)| h == v) {
                fill_border_radius = corner_radii.map(|(h, _)| h);
            }
        }
        let elliptical = corner_radii.iter().any(|(h, v)| h != v);

        let shadow = |pixels: &mut tiny_skia::PixmapMut<'_>, mask: &tiny_skia::Mask| {
            let Some(bounds) = local_shadow else {
                return;
            };
            if let Some(warp) = warp {
                let warped =
                    shadow::warped(quad, fill_border_radius, transformation, clip_bounds, warp);
                if let Some((pixmap, place)) = warped {
                    pixels.draw_pixmap(
                        0,
                        0,
                        pixmap.as_ref(),
                        &tiny_skia::PixmapPaint {
                            quality: tiny_skia::FilterQuality::Bilinear,
                            ..tiny_skia::PixmapPaint::default()
                        },
                        place,
                        Some(mask),
                    );
                }
            } else if let Some((x, y, pixmap)) = shadow::pixmap(
                quad,
                bounds,
                fill_border_radius,
                transformation,
                clip_bounds,
            ) {
                draw_translated(pixels, x, y, &pixmap, mask);
            }
        };

        // An outset shadow goes under the quad, an inset one over its background
        // and under its border.
        if !quad.shadow.inset {
            shadow(pixels, clip_mask);
        }

        if !fill_damaged {
            return;
        }

        let path = if elliptical {
            elliptical_rectangle(quad.bounds, corner_radii)
        } else {
            rounded_rectangle(quad.bounds, fill_border_radius)
        };
        let under_border =
            max_border_width > 0.0 && quad.border.color.a >= 1.0 && quad.border.dash.is_none();
        // Under an opaque border, the background stops a pixel past the padding
        // edge, as a browser clips it, so the outline's soft edge is border only:
        // painted to the outline, the fill would show through it.
        let background_path = under_border
            .then(|| {
                almost_padding(
                    quad.bounds,
                    corner_radii,
                    border_widths,
                    1.0 / transformation.scale_factor(),
                )
            })
            .flatten();

        let mask: &tiny_skia::Mask = clip_mask;
        let is_cut = !physical_bounds.is_within(&clip_bounds);
        // Only the damage cuts it: a full redraw draws it without the mask.
        let damage = damage
            .filter(|damage| is_cut && !force_clip && physical_bounds.is_within(&damage.whole));
        let clip_mask = (force_clip || is_cut && damage.is_none()).then_some(mask);

        let sampled = match background {
            Background::Gradient(gradient) => gradient::sample(
                gradient,
                quad.bounds,
                placed,
                quad.snap,
                transformation,
                warp,
                clip_bounds,
                css,
                &mut self.gradients,
            ),
            Background::Color(_) => None,
        };

        // A browser moves a CSS box's corner to a whole pixel but lays its
        // gradient out on the box's own size.
        let frame = if css {
            Rectangle::new(quad.bounds.position(), placed.size())
        } else {
            quad.bounds
        };
        let paint = tiny_skia::Paint {
            shader: match background {
                Background::Gradient(_) if sampled.is_some() => sampled.as_ref().map_or(
                    tiny_skia::Shader::SolidColor(tiny_skia::Color::TRANSPARENT),
                    |sampled| sampled.shader(warp.is_some()),
                ),
                Background::Color(color) => tiny_skia::Shader::SolidColor(into_color(*color)),
                Background::Gradient(Gradient::Linear(linear)) => {
                    let (start, end) = linear.angle.to_distance(&frame);

                    let stops: Vec<tiny_skia::GradientStop> = linear
                        .stops
                        .into_iter()
                        .flatten()
                        .map(|stop| {
                            tiny_skia::GradientStop::new(
                                stop.offset,
                                tiny_skia::Color::from_rgba(
                                    stop.color.b,
                                    stop.color.g,
                                    stop.color.r,
                                    stop.color.a,
                                )
                                .expect("Create color"),
                            )
                        })
                        .collect();

                    tiny_skia::LinearGradient::new(
                        tiny_skia::Point {
                            x: start.x,
                            y: start.y,
                        },
                        tiny_skia::Point { x: end.x, y: end.y },
                        if stops.is_empty() {
                            vec![tiny_skia::GradientStop::new(0.0, tiny_skia::Color::BLACK)]
                        } else {
                            stops
                        },
                        tiny_skia::SpreadMode::Pad,
                        tiny_skia::Transform::identity(),
                    )
                    .expect("Create linear gradient")
                }
                Background::Gradient(Gradient::Radial(radial)) => elliptical_gradient(
                    Point::new(
                        frame.x + radial.center.x * frame.width,
                        frame.y + radial.center.y * frame.height,
                    ),
                    Vector::new(
                        radial.radius_x * frame.width,
                        radial.radius_y * frame.height,
                    ),
                    radial
                        .stops
                        .into_iter()
                        .flatten()
                        .map(|stop| (stop.offset, stop.color)),
                ),
                Background::Gradient(Gradient::Conic(conic)) => {
                    // tiny_skia doesn't support conic gradients natively.
                    // Fall back to a solid color from the first stop.
                    let color = conic
                        .stops
                        .iter()
                        .flatten()
                        .next()
                        .map(|stop| stop.color)
                        .unwrap_or(Color::TRANSPARENT);

                    tiny_skia::Shader::SolidColor(into_color(color))
                }
            },
            anti_alias: true,
            ..tiny_skia::Paint::default()
        };

        // A shadow is often carried by a quad with nothing to fill, and blending a
        // transparent fill over the whole shape changes no pixel.
        let invisible = matches!(background, Background::Color(color) if color.a == 0.0);

        // A rounded clip layer's mask spans the whole layer, so only a rect mask
        // can stand in for the damage the path would otherwise be filled across.
        let part = (!invisible && !force_clip && !under_border && !elliptical && is_cut)
            .then(|| {
                let edges = match damage {
                    Some(_) => drawn_edges(&path, transform),
                    None => edges(quad.bounds),
                };
                damaged_part(
                    quad.bounds,
                    fill_border_radius,
                    edges,
                    transformation,
                    clip_bounds,
                )
            })
            .flatten();
        // The widest part of the sides that the corners and the border take.
        let corner = corner_radii
            .iter()
            .fold(border_width, |most, (x, y)| most.max(*x).max(*y));
        let part = part.or_else(|| {
            // Inside a border wider than half the box, the corners can be all of the shape.
            if damage.is_none() || invisible || border_widths.iter().any(|w| *w > border_width) {
                return None;
            }
            middle_part(
                quad.bounds,
                corner,
                drawn_edges(background_path.as_ref().unwrap_or(&path), transform),
                transformation,
                clip_bounds,
            )
        });

        if !invisible {
            let path = part.as_ref().or(background_path.as_ref()).unwrap_or(&path);
            let fill = |pixels: &mut tiny_skia::PixmapMut<'_>| {
                pixels.fill_path(
                    &crate::curve::fine(path, transform),
                    &paint,
                    tiny_skia::FillRule::EvenOdd,
                    transform,
                    clip_mask,
                );
            };
            match damage {
                Some(damage) => {
                    let area = path.bounds();
                    let area = Rectangle {
                        x: area.x(),
                        y: area.y(),
                        width: area.width(),
                        height: area.height(),
                    };
                    damage.cut(&mut self.saved, pixels, &[area * transformation], fill);
                }
                None => fill(pixels),
            }
        }

        if quad.shadow.inset {
            shadow(pixels, mask);
        }

        let border = |pixels: &mut tiny_skia::PixmapMut<'_>| {
            let border_paint = tiny_skia::Paint {
                shader: tiny_skia::Shader::SolidColor(into_color(quad.border.color)),
                anti_alias: true,
                ..tiny_skia::Paint::default()
            };

            let all_equal = border_widths[0] == border_widths[1]
                && border_widths[1] == border_widths[2]
                && border_widths[2] == border_widths[3];

            // Border path is offset by half the border width
            let border_bounds = Rectangle {
                x: quad.bounds.x + border_width / 2.0,
                y: quad.bounds.y + border_width / 2.0,
                width: quad.bounds.width - border_width,
                height: quad.bounds.height - border_width,
            };

            // A stroke along that path follows the outline exactly when every
            // corner is square or rounder than half the width, and it is wider
            // than the pixel tiny-skia draws a hairline across instead.
            let mut border_radius = fill_border_radius;
            let mut strokes_exactly = all_equal
                && !elliptical
                && !crate::curve::hairline(
                    &border_paint,
                    &tiny_skia::Stroke {
                        width: border_width,
                        ..tiny_skia::Stroke::default()
                    },
                    transform,
                );

            for radius in &mut border_radius {
                *radius = if *radius == 0.0 {
                    0.0
                } else if *radius > border_width / 2.0 {
                    *radius - border_width / 2.0
                } else {
                    strokes_exactly = false;
                    0.0
                }
                .min(border_bounds.width / 2.0)
                .min(border_bounds.height / 2.0);
            }

            if strokes_exactly {
                let border_path = rounded_rectangle(border_bounds, border_radius);

                crate::curve::stroke(
                    pixels,
                    &border_path,
                    &border_paint,
                    &tiny_skia::Stroke {
                        width: border_width,
                        dash: stroke_dash(&quad.border, quad.bounds.size(), border_width),
                        ..tiny_skia::Stroke::default()
                    },
                    transform,
                    clip_mask,
                );
            } else if all_equal
                && let Some(dash) = stroke_dash(&quad.border, quad.bounds.size(), border_width)
            {
                // A dash has to follow a stroke: square its tight corners and
                // trim them to the rounded outline.
                let outline = match clip_mask {
                    Some(clip_mask) => {
                        let mut mask = clip_mask.clone();
                        mask.intersect_path(
                            &crate::curve::fine(&path, transform),
                            tiny_skia::FillRule::EvenOdd,
                            true,
                            transform,
                        );
                        mask
                    }
                    None => {
                        let mut mask = tiny_skia::Mask::new(pixels.width(), pixels.height())
                            .expect("Create border mask");
                        mask.fill_path(
                            &crate::curve::fine(&path, transform),
                            tiny_skia::FillRule::EvenOdd,
                            true,
                            transform,
                        );
                        mask
                    }
                };

                crate::curve::stroke(
                    pixels,
                    &rounded_rectangle(border_bounds, border_radius),
                    &border_paint,
                    &tiny_skia::Stroke {
                        width: border_width,
                        dash: Some(dash),
                        ..tiny_skia::Stroke::default()
                    },
                    transform,
                    Some(&outline),
                );
            } else {
                // What CSS paints: the outline minus the padding edge, whose
                // corners shrink by the width of the side they meet on each axis.
                pixels.fill_path(
                    &crate::curve::fine(
                        &elliptical_ring(quad.bounds, corner_radii, border_widths),
                        transform,
                    ),
                    &border_paint,
                    tiny_skia::FillRule::EvenOdd,
                    transform,
                    clip_mask,
                );
            }
        };
        if border_width > 0.0 {
            match damage {
                Some(damage) => {
                    let sides = sides(physical_bounds, corner * transformation.scale_factor());
                    damage.cut(&mut self.saved, pixels, &sides, border);
                }
                None => border(pixels),
            }
        }
    }

    /// Draws `text`, whose glyphs cover `ink`.
    pub fn draw_text(
        &mut self,
        text: &Text,
        transformation: Transformation,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip: &mut Clip<'_>,
        layer: &LayerClip,
        ink: Rectangle,
    ) {
        let Some(visible) = layer.visible().filter(|area| area.intersects(&ink)) else {
            return;
        };

        match text {
            Text::Paragraph {
                paragraph,
                position,
                color,
                clip_bounds: local_clip_bounds,
                transformation: local_transformation,
            } => {
                let transformation = transformation * *local_transformation;
                let Some(clip_bounds) = visible.intersection(&crate::graphics::text::opened(
                    *local_clip_bounds * transformation,
                    ink,
                )) else {
                    return;
                };

                let clip_mask = (!ink.is_within(&clip_bounds)).then(|| clip.rectangle(clip_bounds));

                self.text_pipeline.draw_paragraph(
                    paragraph,
                    *position,
                    *color,
                    pixels,
                    clip_mask,
                    transformation,
                );
            }
            Text::Editor {
                editor,
                position,
                color,
                clip_bounds: local_clip_bounds,
                transformation: local_transformation,
            } => {
                let transformation = transformation * *local_transformation;

                let Some(clip_bounds) = visible.intersection(&crate::graphics::text::opened(
                    *local_clip_bounds * transformation,
                    ink,
                )) else {
                    return;
                };

                let clip_mask = (!ink.is_within(&clip_bounds)).then(|| clip.rectangle(clip_bounds));

                self.text_pipeline.draw_editor(
                    editor,
                    *position,
                    *color,
                    pixels,
                    clip_mask,
                    transformation,
                );
            }
            Text::Cached {
                content,
                bounds,
                color,
                size,
                line_height,
                font,
                align_x,
                align_y,
                shaping,
                wrapping,
                ellipsis,
                letter_spacing,
                clip_bounds: local_clip_bounds,
            } => {
                let Some(clip_bounds) = visible.intersection(&crate::graphics::text::opened(
                    *local_clip_bounds * transformation,
                    ink,
                )) else {
                    return;
                };

                let clip_mask = (!ink.is_within(&clip_bounds)).then(|| clip.rectangle(clip_bounds));

                self.text_pipeline.draw_cached(
                    content,
                    *bounds,
                    *color,
                    *size,
                    *line_height,
                    *font,
                    *align_x,
                    *align_y,
                    *shaping,
                    *wrapping,
                    *ellipsis,
                    *letter_spacing,
                    pixels,
                    clip_mask,
                    transformation,
                );
            }
            Text::Raw {
                raw,
                transformation: local_transformation,
            } => {
                let Some(buffer) = raw.buffer.upgrade() else {
                    return;
                };

                let transformation = transformation * *local_transformation;
                let clip_mask = if let Some(radius) = layer.radius {
                    let Some(within) = layer.part.intersection(&(raw.clip_bounds * transformation))
                    else {
                        return;
                    };
                    clip.rounded(layer.bounds, radius, within)
                } else if let Some(clip_bounds) =
                    visible.intersection(&(raw.clip_bounds * transformation))
                {
                    clip.rectangle(clip_bounds)
                } else {
                    return;
                };

                self.text_pipeline.draw_raw(
                    &buffer,
                    raw.position,
                    raw.color,
                    pixels,
                    Some(clip_mask),
                    transformation,
                );
            }
        }
    }

    /// Draws `primitive` inside `clip_bounds`, what a redraw of `part` of the frame shows of
    /// `whole_bounds`: where it may draw in a whole frame.
    pub fn draw_primitive(
        &mut self,
        primitive: &Primitive,
        transformation: Transformation,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip: &mut Clip<'_>,
        clip_bounds: Rectangle,
        whole_bounds: Rectangle,
        part: Rectangle,
    ) {
        let ink = primitive.ink_bounds(transformation);

        if !clip_bounds.intersects(&ink) {
            return;
        }

        // What a whole frame draws without a mask is cut by the part alone, and only if it leaves
        // it: at an edge between two pixels, the layer's mask would also drop the half that the
        // shape covers outside, and any mask rounds a hairline's shades apart.
        let frame = Rectangle::with_size(Size::new(pixels.width() as f32, pixels.height() as f32));
        let stays_in = |bounds: &Rectangle| match primitive {
            // What leaves the picture needs no mask to stay out of it. An opaque fill blends its
            // edges a shade apart without one, so it goes without only when it has none.
            Primitive::Fill { path, paint, .. } => {
                ink.is_within(bounds)
                    || (!paint.shader.is_opaque()
                        || crate::cover::fills_whole_pixels(path, transformation, frame))
                        && ink
                            .intersection(&frame)
                            .is_none_or(|ink| ink.is_within(bounds))
            }
            Primitive::Stroke { .. } => primitive.is_drawn_within(bounds, transformation),
        };
        let clip_mask = if !stays_in(&whole_bounds) {
            Some(clip.rectangle(clip_bounds))
        } else if clip_bounds == whole_bounds || stays_in(&part) {
            None
        } else {
            Some(clip.rectangle(part))
        };

        match primitive {
            Primitive::Fill { path, paint, rule } => {
                let Some(clip_mask) = clip_mask else {
                    self.covers.fill(pixels, path, paint, *rule, transformation);
                    return;
                };
                if self
                    .covers
                    .fill_part(pixels, path, paint, *rule, transformation, clip_bounds)
                {
                    return;
                }

                pixels.fill_path(
                    &crate::curve::fine(path, into_transform(transformation)),
                    paint,
                    *rule,
                    into_transform(transformation),
                    Some(clip_mask),
                );
            }
            Primitive::Stroke {
                path,
                paint,
                stroke,
            } => {
                crate::curve::stroke(
                    pixels,
                    path,
                    paint,
                    stroke,
                    into_transform(transformation),
                    clip_mask,
                );
            }
        }
    }

    pub fn draw_image(
        &mut self,
        image: &Image,
        _transformation: Transformation,
        _pixels: &mut tiny_skia::PixmapMut<'_>,
        _clip: &mut Clip<'_>,
        _layer: &LayerClip,
    ) {
        match image {
            #[cfg(feature = "image")]
            Image::Raster {
                image,
                bounds,
                clip_bounds: local_clip_bounds,
            } => {
                // Whole device pixels and a device-sized radius on the widget's
                // bounds, as the wgpu image pipeline draws it.
                let physical_bounds = on_pixels(*local_clip_bounds * _transformation);
                let drawn = on_pixels(*bounds * _transformation);

                let Some(clip_bounds) = _layer
                    .visible()
                    .and_then(|visible| visible.intersection(&physical_bounds))
                else {
                    return;
                };

                let _ = _clip.rectangle(clip_bounds);

                let largest = physical_bounds.width.min(physical_bounds.height) / 2.0;
                let radius = <[f32; 4]>::from(image.border_radius * _transformation.scale_factor())
                    .map(|r| r.min(largest));
                if radius.iter().any(|r| *r > 0.0) {
                    _clip.edit().intersect_path(
                        &rounded_rectangle(physical_bounds, radius),
                        tiny_skia::FillRule::EvenOdd,
                        true,
                        tiny_skia::Transform::identity(),
                    );
                }

                // Turned on its own centre, as wgpu turns it; the clip bounds
                // can be a whole canvas or a card around it.
                let center = drawn.center();
                let radians = f32::from(image.rotation);

                let transform = tiny_skia::Transform::identity().post_rotate_at(
                    radians.to_degrees(),
                    center.x,
                    center.y,
                );

                self.raster_pipeline.draw(
                    &image.handle,
                    image.filter_method,
                    drawn,
                    image.opacity,
                    _pixels,
                    transform,
                    Some(_clip.mask()),
                );
            }
            #[cfg(feature = "svg")]
            Image::Vector { svg, bounds, .. } => {
                let transform = into_transform(_transformation);
                let radians = f32::from(svg.rotation);
                // It lands on whole pixels, which may not be those its bounds cover.
                let drawn = crate::vector::drawn(*bounds, svg.rasterize_size, transform)
                    .rotate(svg.rotation);

                let Some(visible) = _layer.visible().filter(|area| area.intersects(&drawn)) else {
                    return;
                };

                let clip_mask = if !_layer.shows((*bounds * _transformation).rotate(svg.rotation)) {
                    Some(match _layer.radius {
                        Some(radius) => _clip.rounded(_layer.bounds, radius, _layer.part),
                        None => _clip.rectangle(visible),
                    })
                } else {
                    let Some(shown) = _layer.pixels() else {
                        return;
                    };

                    (!drawn.is_within(&shown)).then(|| _clip.rectangle(shown))
                };

                self.vector_pipeline.draw(
                    &svg.handle,
                    svg.color,
                    *bounds,
                    svg.rasterize_size,
                    radians,
                    svg.opacity,
                    _pixels,
                    transform,
                    clip_mask,
                );
            }
            #[cfg(not(feature = "image"))]
            Image::Raster { .. } => {
                log::warn!("Unsupported primitive in `iced_tiny_skia`: {image:?}",);
            }
            #[cfg(not(feature = "svg"))]
            Image::Vector { .. } => {
                log::warn!("Unsupported primitive in `iced_tiny_skia`: {image:?}",);
            }
        }
    }

    pub fn trim(&mut self) {
        self.text_pipeline.trim_cache();
        self.covers.trim();
        self.saved.trim();
        self.gradients.trim();

        #[cfg(feature = "image")]
        self.raster_pipeline.trim_cache();

        #[cfg(feature = "svg")]
        self.vector_pipeline.trim_cache();
    }
}

pub fn into_color(color: Color) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba(color.b, color.g, color.r, color.a)
        .expect("Convert color from iced to tiny_skia")
}

/// A radial gradient over the ellipse with `radii` around `center`, as CSS's
/// `radial-gradient(ellipse …)` draws it: a unit circle's gradient stretched
/// onto the ellipse, since tiny-skia only draws circles. A flat ellipse paints
/// its last stop.
pub(crate) fn elliptical_gradient(
    center: Point,
    radii: Vector,
    stops: impl IntoIterator<Item = (f32, Color)>,
) -> tiny_skia::Shader<'static> {
    let stops: Vec<(f32, Color)> = stops.into_iter().collect();

    let Some(&(_, last)) = stops.last() else {
        return tiny_skia::Shader::SolidColor(tiny_skia::Color::BLACK);
    };

    if !(radii.x > 0.0 && radii.y > 0.0) {
        return tiny_skia::Shader::SolidColor(into_color(last));
    }

    tiny_skia::RadialGradient::new(
        tiny_skia::Point::from_xy(0.0, 0.0),
        0.0,
        tiny_skia::Point::from_xy(0.0, 0.0),
        1.0,
        stops
            .iter()
            .map(|(offset, color)| tiny_skia::GradientStop::new(*offset, into_color(*color)))
            .collect(),
        tiny_skia::SpreadMode::Pad,
        tiny_skia::Transform::from_row(radii.x, 0.0, 0.0, radii.y, center.x, center.y),
    )
    .unwrap_or(tiny_skia::Shader::SolidColor(into_color(last)))
}

/// The box around where `bounds` lands through `warp`.
pub(crate) fn warped_bounds(bounds: Rectangle, warp: tiny_skia::Transform) -> Option<Rectangle> {
    let rect = tiny_skia::Rect::from_xywh(bounds.x, bounds.y, bounds.width, bounds.height)?;
    let landed = tiny_skia::PathBuilder::from_rect(rect)
        .transform(warp)?
        .bounds();
    Some(Rectangle {
        x: landed.x(),
        y: landed.y(),
        width: landed.width(),
        height: landed.height(),
    })
}

pub(crate) fn into_transform(transformation: Transformation) -> tiny_skia::Transform {
    let translation = transformation.translation();

    tiny_skia::Transform {
        sx: transformation.scale_factor(),
        kx: 0.0,
        ky: 0.0,
        sy: transformation.scale_factor(),
        tx: translation.x,
        ty: translation.y,
    }
}

/// The whole pixels that `bounds` reaches.
pub(crate) fn whole_pixels(bounds: Rectangle) -> Rectangle {
    let (left, top) = (bounds.x.floor(), bounds.y.floor());

    Rectangle {
        x: left,
        y: top,
        width: (bounds.x + bounds.width).ceil() - left,
        height: (bounds.y + bounds.height).ceil() - top,
    }
}

/// `bounds` with each edge moved to the nearest device pixel, as the wgpu quad
/// shader snaps a [`Quad`] that asks for it.
fn snap(bounds: Rectangle, transformation: Transformation) -> Rectangle {
    let physical = on_pixels(bounds * transformation);
    let scale = transformation.scale_factor();
    let translation = transformation.translation();

    Rectangle {
        x: (physical.x - translation.x) / scale,
        y: (physical.y - translation.y) / scale,
        width: physical.width / scale,
        height: physical.height / scale,
    }
}

/// Farther than any window reaches. A path has to hold the width of a box as a number.
const FAR: f32 = 8_388_608.0;

/// `bounds`, with the edges past [`FAR`] on it. None is a box without a place, or one less than
/// empty.
fn within_reach(bounds: Rectangle) -> Option<Rectangle> {
    let side = |from: f32, length: f32| {
        let to = from + length;
        if to.is_nan() || length < 0.0 {
            None
        } else if from.abs() <= FAR && to.abs() <= FAR {
            Some((from, length))
        } else {
            let from = from.clamp(-FAR, FAR);
            Some((from, to.clamp(-FAR, FAR) - from))
        }
    };
    let (x, width) = side(bounds.x, bounds.width)?;
    let (y, height) = side(bounds.y, bounds.height)?;

    Some(Rectangle {
        x,
        y,
        width,
        height,
    })
}

/// `bounds` in physical pixels with each edge on a whole pixel, for quads and images alike.
fn on_pixels(bounds: Rectangle) -> Rectangle {
    let edge = |v: f32| (v + 0.001).round();
    let (x, y) = (edge(bounds.x), edge(bounds.y));

    Rectangle {
        x,
        y,
        width: edge(bounds.x + bounds.width) - x,
        height: edge(bounds.y + bounds.height) - y,
    }
}

/// A border `width` snapped as CSS snaps a border width to device pixels at
/// `scale`: down to a whole pixel, but a border thinner than a pixel is one
/// pixel wide rather than a faint anti-aliased line.
pub(crate) fn snap_border_width(width: f32, scale: f32) -> f32 {
    let physical = width * scale;

    if physical > 0.0 && physical < 1.0 {
        1.0 / scale
    } else {
        (physical + 1.0e-5).floor() / scale
    }
}

/// The border's dash pattern as a stroke dash, when it has one, fitted round
/// the centre line of a `width` border on a box of `size`.
fn stroke_dash(
    border: &crate::core::Border,
    size: Size,
    width: f32,
) -> Option<tiny_skia::StrokeDash> {
    let dash = border.dash?.around(size, border.radius.into(), width);
    tiny_skia::StrokeDash::new(vec![dash.on, dash.off], 0.0)
}

pub(crate) fn rounded_rectangle(bounds: Rectangle, border_radius: [f32; 4]) -> tiny_skia::Path {
    let [top_left, top_right, bottom_right, bottom_left] = border_radius;

    if top_left == 0.0 && top_right == 0.0 && bottom_right == 0.0 && bottom_left == 0.0 {
        return tiny_skia::PathBuilder::from_rect(
            tiny_skia::Rect::from_xywh(bounds.x, bounds.y, bounds.width, bounds.height)
                .expect("Build quad rectangle"),
        );
    }

    let mut builder = tiny_skia::PathBuilder::new();

    builder.move_to(bounds.x + top_left, bounds.y);
    builder.line_to(bounds.x + bounds.width - top_right, bounds.y);

    if top_right > 0.0 {
        arc_to(
            &mut builder,
            bounds.x + bounds.width - top_right,
            bounds.y,
            bounds.x + bounds.width,
            bounds.y + top_right,
            top_right,
        );
    }

    maybe_line_to(
        &mut builder,
        bounds.x + bounds.width,
        bounds.y + bounds.height - bottom_right,
    );

    if bottom_right > 0.0 {
        arc_to(
            &mut builder,
            bounds.x + bounds.width,
            bounds.y + bounds.height - bottom_right,
            bounds.x + bounds.width - bottom_right,
            bounds.y + bounds.height,
            bottom_right,
        );
    }

    maybe_line_to(
        &mut builder,
        bounds.x + bottom_left,
        bounds.y + bounds.height,
    );

    if bottom_left > 0.0 {
        arc_to(
            &mut builder,
            bounds.x + bottom_left,
            bounds.y + bounds.height,
            bounds.x,
            bounds.y + bounds.height - bottom_left,
            bottom_left,
        );
    }

    maybe_line_to(&mut builder, bounds.x, bounds.y + top_left);

    if top_left > 0.0 {
        arc_to(
            &mut builder,
            bounds.x,
            bounds.y + top_left,
            bounds.x + top_left,
            bounds.y,
            top_left,
        );
    }

    builder.finish().expect("Build rounded rectangle path")
}

/// The area CSS paints a border in: the rounded outline minus the padding edge,
/// to fill with [`tiny_skia::FillRule::EvenOdd`].
///
/// The padding edge is inset by each side's width, and each of its corners
/// shrinks by the width of the side it meets on that axis, so a corner between
/// sides of different widths is a quarter ellipse.
#[cfg(feature = "css")]
pub(crate) fn border_ring(bounds: Rectangle, radii: [f32; 4], widths: [f32; 4]) -> tiny_skia::Path {
    elliptical_ring(bounds, radii.map(|radius| (radius, radius)), widths)
}

/// The outline with quarter-ellipse corners, given as (horizontal, vertical)
/// radii, minus the padding edge.
fn elliptical_ring(bounds: Rectangle, radii: [(f32, f32); 4], widths: [f32; 4]) -> tiny_skia::Path {
    let [top, right, bottom, left] = widths.map(|width| width.max(0.0));
    let [top_left, top_right, bottom_right, bottom_left] = radii;

    let mut builder = tiny_skia::PathBuilder::new();
    if radii.iter().all(|(h, v)| h == v) {
        builder.push_path(&rounded_rectangle(bounds, radii.map(|(h, _)| h)));
    } else {
        builder.push_path(&elliptical_rectangle(bounds, radii));
    }

    let inner = Rectangle {
        x: bounds.x + left,
        y: bounds.y + top,
        width: bounds.width - left - right,
        height: bounds.height - top - bottom,
    };

    if inner.width > 0.0 && inner.height > 0.0 {
        let corner = |(h, v): (f32, f32), horizontal: f32, vertical: f32| {
            let corner = ((h - horizontal).max(0.0), (v - vertical).max(0.0));

            if corner.0 > 0.0 && corner.1 > 0.0 {
                corner
            } else {
                (0.0, 0.0)
            }
        };

        builder.push_path(&elliptical_rectangle(
            inner,
            [
                corner(top_left, left, top),
                corner(top_right, right, top),
                corner(bottom_right, right, bottom),
                corner(bottom_left, left, bottom),
            ],
        ));
    }

    builder.finish().expect("Build border path")
}

/// The padding box grown by one device `pixel` into each border side, with
/// the outline's corners shrunk to match, as Firefox clips a background under
/// an opaque border.
///
/// It stays half a pixel inside the outline, so a border a pixel wide or less
/// still covers the outline's soft edge alone.
fn almost_padding(
    bounds: Rectangle,
    radii: [(f32, f32); 4],
    widths: [f32; 4],
    pixel: f32,
) -> Option<tiny_skia::Path> {
    let [top, right, bottom, left] =
        widths.map(|width| width - (width - pixel / 2.0).clamp(0.0, pixel));
    let [top_left, top_right, bottom_right, bottom_left] = radii;
    let inner = Rectangle {
        x: bounds.x + left,
        y: bounds.y + top,
        width: (bounds.width - left - right).max(0.0),
        height: (bounds.height - top - bottom).max(0.0),
    };
    if inner.width <= 0.0 || inner.height <= 0.0 {
        return None;
    }
    let corner = |(h, v): (f32, f32), horizontal: f32, vertical: f32| {
        ((h - horizontal).max(0.0), (v - vertical).max(0.0))
    };

    Some(elliptical_rectangle(
        inner,
        [
            corner(top_left, left, top),
            corner(top_right, right, top),
            corner(bottom_right, right, bottom),
            corner(bottom_left, left, bottom),
        ],
    ))
}

/// A rectangle with quarter-ellipse corners, given as (horizontal, vertical)
/// radii from the top-left corner clockwise.
fn elliptical_rectangle(bounds: Rectangle, radii: [(f32, f32); 4]) -> tiny_skia::Path {
    let [top_left, top_right, bottom_right, bottom_left] = radii;
    let (left, top) = (bounds.x, bounds.y);
    let (right, bottom) = (bounds.x + bounds.width, bounds.y + bounds.height);

    let mut builder = tiny_skia::PathBuilder::new();

    builder.move_to(left + top_left.0, top);
    maybe_line_to(&mut builder, right - top_right.0, top);
    elliptical_arc_to(&mut builder, right, top + top_right.1, top_right);
    maybe_line_to(&mut builder, right, bottom - bottom_right.1);
    elliptical_arc_to(&mut builder, right - bottom_right.0, bottom, bottom_right);
    maybe_line_to(&mut builder, left + bottom_left.0, bottom);
    elliptical_arc_to(&mut builder, left, bottom - bottom_left.1, bottom_left);
    maybe_line_to(&mut builder, left, top + top_left.1);
    elliptical_arc_to(&mut builder, left + top_left.0, top, top_left);
    builder.close();

    builder.finish().expect("Build elliptical rectangle path")
}

/// A clockwise quarter ellipse from the builder's last point to (`x`, `y`).
fn elliptical_arc_to(builder: &mut tiny_skia::PathBuilder, x: f32, y: f32, radii: (f32, f32)) {
    let Some(from) = builder.last_point() else {
        return;
    };

    if radii.0 <= 0.0 || radii.1 <= 0.0 {
        maybe_line_to(builder, x, y);
        return;
    }

    let arc = kurbo::SvgArc {
        from: kurbo::Point::new(f64::from(from.x), f64::from(from.y)),
        to: kurbo::Point::new(f64::from(x), f64::from(y)),
        radii: kurbo::Vec2::new(f64::from(radii.0), f64::from(radii.1)),
        x_rotation: 0.0,
        large_arc: false,
        sweep: true,
    };

    match kurbo::Arc::from_svg_arc(&arc) {
        Some(arc) => {
            arc.to_cubic_beziers(0.1, |p1, p2, p| {
                builder.cubic_to(
                    p1.x as f32,
                    p1.y as f32,
                    p2.x as f32,
                    p2.y as f32,
                    p.x as f32,
                    p.y as f32,
                );
            });
        }
        None => builder.line_to(x, y),
    }
}

fn maybe_line_to(path: &mut tiny_skia::PathBuilder, x: f32, y: f32) {
    if path.last_point() != Some(tiny_skia::Point { x, y }) {
        path.line_to(x, y);
    }
}

fn arc_to(
    path: &mut tiny_skia::PathBuilder,
    x_from: f32,
    y_from: f32,
    x_to: f32,
    y_to: f32,
    radius: f32,
) {
    let svg_arc = kurbo::SvgArc {
        from: kurbo::Point::new(f64::from(x_from), f64::from(y_from)),
        to: kurbo::Point::new(f64::from(x_to), f64::from(y_to)),
        radii: kurbo::Vec2::new(f64::from(radius), f64::from(radius)),
        x_rotation: 0.0,
        large_arc: false,
        sweep: true,
    };

    match kurbo::Arc::from_svg_arc(&svg_arc) {
        Some(arc) => {
            arc.to_cubic_beziers(0.1, |p1, p2, p| {
                path.cubic_to(
                    p1.x as f32,
                    p1.y as f32,
                    p2.x as f32,
                    p2.y as f32,
                    p.x as f32,
                    p.y as f32,
                );
            });
        }
        None => {
            path.line_to(x_to, y_to);
        }
    }
}

/// The four sides of `bounds`, as wide as `width`: everywhere a border can draw.
fn sides(bounds: Rectangle, width: f32) -> [Rectangle; 4] {
    let across = width.min(bounds.width / 2.0);
    let down = width.min(bounds.height / 2.0);
    let row = Rectangle {
        height: down,
        ..bounds
    };
    let column = Rectangle {
        y: bounds.y + down,
        width: across,
        height: bounds.height - 2.0 * down,
        ..bounds
    };
    [
        row,
        Rectangle {
            y: bounds.y + bounds.height - down,
            ..row
        },
        column,
        Rectangle {
            x: bounds.x + bounds.width - across,
            ..column
        },
    ]
}

/// The left, top, right and bottom of `bounds`.
fn edges(bounds: Rectangle) -> [f32; 4] {
    [
        bounds.x,
        bounds.y,
        bounds.x + bounds.width,
        bounds.y + bounds.height,
    ]
}

/// The edges `path` is drawn with. Flattening its curves can move them by the last bit,
/// which at a tie between two pixels' shares is a quarter of a pixel.
fn drawn_edges(path: &tiny_skia::Path, transform: tiny_skia::Transform) -> [f32; 4] {
    let bounds = crate::curve::fine(path, transform).bounds();
    [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()]
}

/// The part that `clip_bounds` sees of a shape inside `bounds`, when it is away from the
/// corners of `bounds`: the shape is a plain rectangle with these `edges` there.
fn middle_part(
    bounds: Rectangle,
    corner: f32,
    edges: [f32; 4],
    transformation: Transformation,
    clip_bounds: Rectangle,
) -> Option<tiny_skia::Path> {
    let outer = (bounds * transformation).expand(1.0);
    let corner = corner * transformation.scale_factor() + 2.0;
    let near = |x: f32, y: f32| {
        clip_bounds.intersects(&Rectangle {
            x,
            y,
            width: corner,
            height: corner,
        })
    };
    let (right, bottom) = (
        outer.x + outer.width - corner,
        outer.y + outer.height - corner,
    );
    if near(outer.x, outer.y)
        || near(right, outer.y)
        || near(outer.x, bottom)
        || near(right, bottom)
    {
        return None;
    }

    let [left, top, right, bottom] = edges;
    let shape = Rectangle {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    };
    damaged_part(shape, [0.0; 4], edges, transformation, clip_bounds)
}

/// The part of a rounded rectangle's fill that `clip_bounds` sees, as a smaller
/// path that rasterises identically there, or `None` to fill the whole shape.
///
/// Filling the whole shape costs its whole area however small the damage. The
/// part is cut a whole pixel outside the damage, where the clip mask discards it,
/// and keeps the shape's own straight edges and arcs, built from the same values
/// as `rounded_rectangle`, so every pixel the mask lets through is unchanged.
/// Away from the corners it is a rectangle with the shape's `edges`.
fn damaged_part(
    bounds: Rectangle,
    radii: [f32; 4],
    edges: [f32; 4],
    transformation: Transformation,
    clip_bounds: Rectangle,
) -> Option<tiny_skia::Path> {
    let [top_left, top_right, bottom_right, bottom_left] = radii;
    let scale = transformation.scale_factor();
    let physical = bounds * transformation;
    let visible = physical.intersection(&clip_bounds)?;
    let (physical_right, physical_bottom) =
        (physical.x + physical.width, physical.y + physical.height);

    // Each corner's arc, and a pixel around it, in physical pixels.
    let corner = |radius: f32, x: f32, y: f32| {
        let radius = radius * scale;
        radius > 0.0
            && visible.intersects(&Rectangle {
                x,
                y,
                width: radius + 1.0,
                height: radius + 1.0,
            })
    };
    let top = corner(top_left, physical.x, physical.y)
        || corner(
            top_right,
            physical_right - top_right * scale - 1.0,
            physical.y,
        );
    let bottom = corner(
        bottom_right,
        physical_right - bottom_right * scale - 1.0,
        physical_bottom - bottom_right * scale - 1.0,
    ) || corner(
        bottom_left,
        physical.x,
        physical_bottom - bottom_left * scale - 1.0,
    );

    // A cut a whole pixel beyond the damage, so its own edge is never let through.
    let clip_left = clip_bounds.x.floor() - 1.0;
    let clip_top = clip_bounds.y.floor() - 1.0;
    let clip_right = (clip_bounds.x + clip_bounds.width).ceil() + 1.0;
    let clip_bottom = (clip_bounds.y + clip_bounds.height).ceil() + 1.0;
    let (right, bottom_edge) = (bounds.x + bounds.width, bounds.y + bounds.height);
    let mut path = tiny_skia::PathBuilder::new();

    match (top, bottom) {
        (false, false) => {
            // Nearer than a pixel inside the shape, a cut would cover its edge.
            let left = if clip_left > physical.x {
                clip_left / scale
            } else {
                edges[0]
            };
            let top = if clip_top > physical.y {
                clip_top / scale
            } else {
                edges[1]
            };
            let right = if clip_right < physical_right {
                clip_right / scale
            } else {
                edges[2]
            };
            let bottom = if clip_bottom < physical_bottom {
                clip_bottom / scale
            } else {
                edges[3]
            };
            return Some(tiny_skia::PathBuilder::from_rect(
                tiny_skia::Rect::from_ltrb(left, top, right, bottom)?,
            ));
        }
        (false, true) => {
            // From no lower than where the bottom arcs start, so the path never
            // doubles back; it must stay below the top corners.
            let cut =
                clip_top.min((physical_bottom - bottom_left.max(bottom_right) * scale).floor());
            if cut < physical.y + top_left.max(top_right) * scale + 1.0 {
                return None;
            }
            let cut = cut / scale;

            path.move_to(bounds.x, cut);
            path.line_to(right, cut);
            maybe_line_to(&mut path, right, bottom_edge - bottom_right);
            if bottom_right > 0.0 {
                arc_to(
                    &mut path,
                    right,
                    bottom_edge - bottom_right,
                    right - bottom_right,
                    bottom_edge,
                    bottom_right,
                );
            }
            maybe_line_to(&mut path, bounds.x + bottom_left, bottom_edge);
            if bottom_left > 0.0 {
                arc_to(
                    &mut path,
                    bounds.x + bottom_left,
                    bottom_edge,
                    bounds.x,
                    bottom_edge - bottom_left,
                    bottom_left,
                );
            }
        }
        (true, false) => {
            // Down to no higher than where the top arcs end, and above the
            // bottom corners.
            let cut = clip_bottom.max((physical.y + top_left.max(top_right) * scale).ceil());
            if cut > physical_bottom - bottom_left.max(bottom_right) * scale - 1.0 {
                return None;
            }
            let cut = cut / scale;

            path.move_to(bounds.x + top_left, bounds.y);
            path.line_to(right - top_right, bounds.y);
            if top_right > 0.0 {
                arc_to(
                    &mut path,
                    right - top_right,
                    bounds.y,
                    right,
                    bounds.y + top_right,
                    top_right,
                );
            }
            path.line_to(right, cut);
            path.line_to(bounds.x, cut);
            maybe_line_to(&mut path, bounds.x, bounds.y + top_left);
            if top_left > 0.0 {
                arc_to(
                    &mut path,
                    bounds.x,
                    bounds.y + top_left,
                    bounds.x + top_left,
                    bounds.y,
                    top_left,
                );
            }
        }
        (true, true) => return None,
    }

    path.close();
    path.finish()
}

/// `pixmap` drawn over `pixels` at (`x`, `y`) through `mask`, exactly as
/// `draw_pixmap` draws it.
///
/// `draw_pixmap` samples through a pattern shader in tiny-skia's float pipeline,
/// most of a shadow's cost. A translated copy needs no sampling, only that
/// pipeline's blend, repeated here operation for operation.
fn draw_translated(
    pixels: &mut tiny_skia::PixmapMut<'_>,
    x: i32,
    y: i32,
    pixmap: &tiny_skia::Pixmap,
    mask: &tiny_skia::Mask,
) {
    let (width, height) = (pixels.width() as i32, pixels.height() as i32);
    // `draw_pixmap` paints an extra row and column of edge pixels past a pixmap
    // hanging off the top or left; a shadow never does, so leave that to it.
    if x < 0 || y < 0 || (mask.width() as i32, mask.height() as i32) != (width, height) {
        pixels.draw_pixmap(
            x,
            y,
            pixmap.as_ref(),
            &tiny_skia::PixmapPaint::default(),
            tiny_skia::Transform::default(),
            Some(mask),
        );
        return;
    }

    let source_width = pixmap.width() as i32;
    let (left, top) = (x.max(0), y.max(0));
    let right = (x + source_width).min(width);
    let bottom = (y + pixmap.height() as i32).min(height);
    let source = pixmap.pixels();
    let mask = mask.data();
    let target = pixels.pixels_mut();

    for row in top..bottom {
        for column in left..right {
            let at = (row * width + column) as usize;
            let coverage = mask[at];
            let from = source[((row - y) * source_width + column - x) as usize];
            // Either way the pipeline would store the pixel it loaded.
            if coverage == 0 || from.alpha() == 0 {
                continue;
            }
            // Damage is cleared before it is drawn, and fully covering nothing
            // stores the source unchanged.
            if coverage == u8::MAX && bytemuck::cast::<_, u32>(target[at]) == 0 {
                target[at] = from;
                continue;
            }
            target[at] = source_over(from, target[at], coverage);
        }
    }
}

/// tiny-skia's float source-over of `source` onto `target` under `coverage`: load
/// as `n × (1/255)`, scale the source by `coverage / 255`, `target × (1 − alpha)
/// + source`, clamp, and round half to even as its SIMD conversion does.
fn source_over(
    source: tiny_skia::PremultipliedColorU8,
    target: tiny_skia::PremultipliedColorU8,
    coverage: u8,
) -> tiny_skia::PremultipliedColorU8 {
    const FACTOR: f32 = 1.0 / 255.0;
    let coverage = f32::from(coverage) / 255.0;
    let inverse = 1.0 - f32::from(source.alpha()) * FACTOR * coverage;
    let channel = |source: u8, target: u8| {
        let value = f32::from(target) * FACTOR * inverse + f32::from(source) * FACTOR * coverage;
        // Adding 2^23 leaves no fraction bits, so the default rounding mode (half to
        // even) does the rounding; `round_ties_even` is a libm call without SSE4.1.
        const ROUND: f32 = 8_388_608.0;
        ((value.clamp(0.0, 1.0) * 255.0 + ROUND) - ROUND) as u8
    };

    // Stored unchecked, as the pipeline stores it.
    bytemuck::cast([
        channel(source.red(), target.red()),
        channel(source.green(), target.green()),
        channel(source.blue(), target.blue()),
        channel(source.alpha(), target.alpha()),
    ])
}

/// Clips `clip_mask` to `bounds`, as a layer does.
#[cfg(test)]
pub fn adjust_clip_mask(clip_mask: &mut tiny_skia::Mask, bounds: Rectangle) {
    let _ = Clip::new(clip_mask, &mut crate::clip::Held::default()).rectangle(bounds);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Border, Shadow, Vector};

    fn card() -> Quad {
        Quad {
            bounds: Rectangle {
                x: 20.0,
                y: 16.0,
                width: 120.0,
                height: 80.0,
            },
            border: Border {
                radius: 12.0.into(),
                ..Border::default()
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.4),
                offset: Vector::new(0.0, 6.0),
                blur_radius: 18.0,
                spread_radius: 2.0,
                ..Shadow::default()
            },
            ..Quad::default()
        }
    }

    const EVERYTHING: Rectangle = Rectangle {
        x: 0.0,
        y: 0.0,
        width: 1000.0,
        height: 1000.0,
    };

    /// Damage shades only its strip, and that strip is the whole shadow's.
    #[test]
    fn a_damaged_strip_is_that_strip_of_the_whole_shadow() {
        let quad = card();
        let transformation = Transformation::scale(2.0);
        let bounds = shadow::bounds(&quad) * transformation;
        let radii = <[f32; 4]>::from(quad.border.radius);
        let (wx, wy, whole) =
            shadow::pixmap(&quad, bounds, radii, transformation, EVERYTHING).unwrap();
        let strip = Rectangle {
            x: 60.5,
            y: 90.0,
            width: 170.0,
            height: 13.2,
        };
        let (sx, sy, part) = shadow::pixmap(&quad, bounds, radii, transformation, strip).unwrap();

        assert_eq!((part.width(), part.height()), (171, 14));
        for y in 0..part.height() {
            for x in 0..part.width() {
                let at = whole.pixel(x + (sx - wx) as u32, y + (sy - wy) as u32);
                assert_eq!(part.pixel(x, y), at, "({x}, {y})");
            }
        }
        let outside = Rectangle { x: 900.0, ..strip };
        assert!(shadow::pixmap(&quad, bounds, radii, transformation, outside).is_none());
    }

    /// A box of any size and place draws what of it is in the window, or nothing.
    #[test]
    fn a_box_of_any_size_is_drawn() {
        let mask = {
            let mut mask = tiny_skia::Mask::new(100, 100).unwrap();
            mask.invert();
            mask
        };
        let window = Rectangle::with_size(Size::new(100.0, 100.0));
        let draw = |quad: &Quad, background: &Background, warp| {
            let mut pixmap = tiny_skia::Pixmap::new(100, 100).unwrap();
            Engine::new().draw_quad(
                quad,
                background,
                Transformation::scale(2.0),
                &mut pixmap.as_mut(),
                &mask,
                window,
                false,
                warp,
                crate::core::css::Only::new(true),
                None,
            );
            pixmap
        };
        let sizes = [
            0.0,
            -1.0,
            1.0e-30,
            0.2,
            30.0,
            1.0e9,
            f32::MAX,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
        ];
        let red = Background::Color(Color::from_rgb(1.0, 0.0, 0.0));
        let fade = Background::Gradient(Gradient::Linear(
            crate::core::gradient::Linear::new(0.0)
                .add_stop(0.0, Color::WHITE)
                .add_stop(1.0, Color::BLACK),
        ));
        let turned = crate::core::css::ENABLED.then(|| tiny_skia::Transform::from_rotate(30.0));
        for x in [10.0, f32::NEG_INFINITY, f32::NAN] {
            for (width, height) in sizes
                .iter()
                .flat_map(|width| sizes.iter().map(move |height| (*width, *height)))
            {
                for (radius, sides, inset) in [
                    (0.0, None, false),
                    (6.0, Some([2.0; 4]), false),
                    (1.0e9, Some([3.0, 1.0, 2.0, 0.0]), true),
                ] {
                    let quad = Quad {
                        bounds: Rectangle {
                            x,
                            y: 10.0,
                            width,
                            height,
                        },
                        border: Border {
                            radius: radius.into(),
                            color: Color::BLACK,
                            width: 2.0,
                            sides,
                            ..Border::default()
                        },
                        shadow: Shadow {
                            color: Color::BLACK,
                            blur_radius: 9.0,
                            inset,
                            ..Shadow::default()
                        },
                        ..Quad::default()
                    };
                    let _ = draw(&quad, &red, None);
                    let _ = draw(&Quad { snap: true, ..quad }, &fade, None);
                    let _ = draw(
                        &Quad {
                            snap: false,
                            ..quad
                        },
                        &red,
                        turned,
                    );
                }
            }
        }

        let endless = Quad {
            bounds: Rectangle {
                x: 10.0,
                y: 10.0,
                width: 20.0,
                height: f32::INFINITY,
            },
            ..Quad::default()
        };
        let drawn = draw(&endless, &red, None);
        let is_drawn = |x, y| drawn.pixel(x, y).unwrap().alpha() == 255;
        assert!(is_drawn(30, 20) && is_drawn(30, 99), "it goes on below");
        assert!(!is_drawn(30, 19) && !is_drawn(19, 50) && !is_drawn(60, 50));

        // What is far larger than the window before it is made small takes no picture that large.
        let vast = Quad {
            bounds: Rectangle {
                x: 0.0,
                y: 0.0,
                width: 1.0e7,
                height: 1.0e7,
            },
            shadow: Shadow {
                color: Color::BLACK,
                spread_radius: 1.0e6,
                ..Shadow::default()
            },
            ..Quad::default()
        };
        if crate::core::css::ENABLED {
            let small = tiny_skia::Transform::from_scale(2.0e-6, 2.0e-6);
            let nothing = Background::Color(Color::TRANSPARENT);
            let drawn = draw(&vast, &nothing, Some(small.post_translate(20.0, 20.0)));
            let alpha = |x, y| drawn.pixel(x, y).unwrap().alpha();
            assert!(alpha(40, 18) > 200 && alpha(18, 40) > 200, "around the box");
            assert!(alpha(40, 40) == 0 && alpha(40, 10) == 0, "and only there");
        }

        // An empty box still has a shadow, as in a browser.
        let empty = Quad {
            bounds: Rectangle {
                x: 25.0,
                y: 25.0,
                width: 0.0,
                height: 0.0,
            },
            shadow: Shadow {
                color: Color::BLACK,
                spread_radius: 5.0,
                ..Shadow::default()
            },
            ..Quad::default()
        };
        let drawn = draw(&empty, &red, None);
        assert_eq!(drawn.pixel(45, 45).unwrap().alpha(), 255);
        assert_eq!(drawn.pixel(70, 45).unwrap().alpha(), 0);
    }

    /// Filling only what the damage sees must paint exactly what filling the whole
    /// shape under the mask did, including anti-aliased edges and gradients.
    #[test]
    fn a_damaged_part_of_a_fill_matches_the_whole_fill_under_the_mask() {
        let gradient = Background::Gradient(Gradient::Linear(
            crate::core::gradient::Linear::new(0.7)
                .add_stop(0.0, Color::from_rgba(0.9, 0.2, 0.1, 0.8))
                .add_stop(1.0, Color::from_rgba(0.1, 0.3, 0.9, 0.6)),
        ));
        let solid = Background::Color(Color::from_rgba(0.3, 0.6, 0.2, 0.7));
        let quad = Quad {
            bounds: Rectangle {
                x: 20.3,
                y: 15.6,
                width: 180.4,
                height: 120.7,
            },
            border: Border {
                radius: crate::core::border::Radius {
                    top_left: 0.0,
                    top_right: 10.0,
                    bottom_right: 24.0,
                    bottom_left: 6.0,
                },
                ..Border::default()
            },
            ..Quad::default()
        };
        let bordered = Quad {
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.5),
                width: 1.5,
                ..quad.border
            },
            ..card()
        };

        let mut cut = 0;
        for (quad, background) in [(quad, gradient), (quad, solid), (bordered, solid)] {
            for scale in [1.0, 1.5, 2.0] {
                let transformation = Transformation::scale(scale);
                let physical = quad.bounds * transformation;
                for clip in [
                    // Inside, clear of every corner.
                    Rectangle::new(
                        crate::core::Point::new(physical.x + 40.0, physical.y + 50.0),
                        Size::new(90.0, 13.0),
                    ),
                    // Across the left edge.
                    Rectangle::new(
                        crate::core::Point::new(physical.x - 7.0, physical.y + 60.0),
                        Size::new(60.0, 20.5),
                    ),
                    // Along the top, between the corners.
                    Rectangle::new(
                        crate::core::Point::new(physical.x + 60.0, physical.y - 3.0),
                        Size::new(70.0, 9.0),
                    ),
                    // Half a pixel inside the right edge.
                    Rectangle::new(
                        crate::core::Point::new(physical.x + 50.0, physical.y + 55.0),
                        Size::new(physical.width - 50.5, 11.0),
                    ),
                    // The bottom rows, full width, through both bottom corners.
                    Rectangle::new(
                        crate::core::Point::new(
                            physical.x - 10.0,
                            physical.y + physical.height - 18.0,
                        ),
                        Size::new(physical.width + 20.0, 25.0),
                    ),
                    // Across the top-left corner.
                    Rectangle::new(
                        crate::core::Point::new(physical.x - 5.0, physical.y - 5.0),
                        Size::new(60.0, 20.0),
                    ),
                    // Down the whole height, which the whole shape must fill.
                    Rectangle::new(
                        crate::core::Point::new(physical.x + 40.0, physical.y - 5.0),
                        Size::new(30.0, physical.height + 10.0),
                    ),
                    // Over the bottom-right corner.
                    Rectangle::new(
                        crate::core::Point::new(
                            physical.x + physical.width - 20.0,
                            physical.y + physical.height - 20.0,
                        ),
                        Size::new(30.0, 30.0),
                    ),
                ] {
                    let radii = <[f32; 4]>::from(quad.border.radius);
                    cut += usize::from(
                        damaged_part(quad.bounds, radii, edges(quad.bounds), transformation, clip)
                            .is_some(),
                    );

                    let draw = |force_clip| {
                        let mut pixmap = tiny_skia::Pixmap::new(480, 360).unwrap();
                        let mut mask = tiny_skia::Mask::new(480, 360).unwrap();
                        adjust_clip_mask(&mut mask, clip);
                        Engine::new().draw_quad(
                            &quad,
                            &background,
                            transformation,
                            &mut pixmap.as_mut(),
                            &mask,
                            clip,
                            force_clip,
                            None,
                            crate::core::css::Only::default(),
                            None,
                        );
                        pixmap
                    };

                    assert!(
                        draw(false).data() == draw(true).data(),
                        "scale {scale}, clip {clip:?}"
                    );
                }
            }
        }
        assert!(cut >= 20, "a smaller part was filled only {cut} times");
    }

    /// Damage reaching one edge's corners is filled as a band with only those
    /// corners; reaching both edges, or a circle, still fills the whole shape.
    #[test]
    fn a_damaged_part_is_as_small_as_its_corners_allow() {
        let bounds = Rectangle {
            x: 10.0,
            y: 10.0,
            width: 200.0,
            height: 120.0,
        };
        let part = |radii, clip: (f32, f32, f32, f32)| {
            let clip = Rectangle {
                x: clip.0,
                y: clip.1,
                width: clip.2,
                height: clip.3,
            };
            damaged_part(
                bounds,
                radii,
                edges(bounds),
                Transformation::scale(2.0),
                clip,
            )
            .map(|path| (path.bounds().height() * 2.0).round())
        };
        let rounded = [16.0; 4];

        // The middle rows are a rectangle.
        assert_eq!(part(rounded, (0.0, 100.0, 500.0, 20.0)), Some(22.0));
        // The bottom rows keep the bottom arcs, from where they start.
        assert_eq!(part(rounded, (0.0, 240.0, 500.0, 40.0)), Some(32.0));
        // Above the arcs, the cut follows the damage.
        assert_eq!(part(rounded, (0.0, 200.0, 500.0, 80.0)), Some(61.0));
        // The top rows likewise.
        assert_eq!(part(rounded, (0.0, 0.0, 500.0, 40.0)), Some(32.0));
        // Top and bottom corners at once: the whole shape.
        assert_eq!(part(rounded, (0.0, 0.0, 500.0, 300.0)), None);
        // A circle is built differently, so it is never cut.
        let circle = Rectangle {
            width: 120.0,
            ..bounds
        };
        assert!(
            damaged_part(
                circle,
                [60.0; 4],
                edges(circle),
                Transformation::scale(2.0),
                Rectangle {
                    x: 0.0,
                    y: 100.0,
                    width: 500.0,
                    height: 20.0,
                },
            )
            .is_none()
        );
    }

    /// Blending a shadow directly must store exactly what `draw_pixmap` stores.
    #[test]
    fn a_translated_draw_matches_draw_pixmap() {
        let mut seed = 0x2545_f491_u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed >> 8) as u8
        };
        let mut color = || {
            let alpha = match next() % 4 {
                0 => 0,
                1 => 255,
                _ => next(),
            };
            tiny_skia::ColorU8::from_rgba(next(), next(), next(), alpha).premultiply()
        };

        let mut target = tiny_skia::Pixmap::new(64, 56).unwrap();
        for pixel in target.pixels_mut() {
            *pixel = color();
        }
        let mut shadow = tiny_skia::Pixmap::new(20, 15).unwrap();
        for pixel in shadow.pixels_mut() {
            *pixel = color();
        }
        let mut mask = tiny_skia::Mask::new(64, 56).unwrap();
        for (at, coverage) in mask.data_mut().iter_mut().enumerate() {
            *coverage = match at % 5 {
                0 => 0,
                1 | 2 => 255,
                _ => (at * 37 % 256) as u8,
            };
        }

        for (x, y) in [(0, 0), (5, 7), (50, 45), (70, 20), (-3, -4)] {
            let mut expected = target.clone();
            expected.draw_pixmap(
                x,
                y,
                shadow.as_ref(),
                &tiny_skia::PixmapPaint::default(),
                tiny_skia::Transform::default(),
                Some(&mask),
            );
            let mut drawn = target.clone();
            draw_translated(&mut drawn.as_mut(), x, y, &shadow, &mask);

            assert!(drawn.data() == expected.data(), "at ({x}, {y})");
        }
    }

    /// A radial gradient reaches the same stop at the same fraction of each
    /// radius of its ellipse, not of a circle.
    #[test]
    fn a_radial_gradient_follows_its_ellipse() {
        let shader = elliptical_gradient(
            Point::new(100.0, 60.0),
            Vector::new(80.0, 20.0),
            [(0.0, Color::WHITE), (1.0, Color::BLACK)],
        );
        let mut pixmap = tiny_skia::Pixmap::new(200, 120).unwrap();
        pixmap.fill_rect(
            tiny_skia::Rect::from_xywh(0.0, 0.0, 200.0, 120.0).unwrap(),
            &tiny_skia::Paint {
                shader,
                ..tiny_skia::Paint::default()
            },
            tiny_skia::Transform::identity(),
            None,
        );

        for (x, y) in [
            (139, 60),
            (60, 60),
            (100, 69),
            (100, 50),
            (130, 72),
            (185, 60),
        ] {
            let t = ((x as f32 + 0.5 - 100.0) / 80.0).hypot((y as f32 + 0.5 - 60.0) / 20.0);
            let expected = (255.0 * (1.0 - t.min(1.0))).round();
            let shade = f32::from(pixmap.pixel(x, y).unwrap().red());

            assert!(
                (shade - expected).abs() <= 2.0,
                "({x}, {y}): {shade}, not {expected}"
            );
        }
    }

    /// A gradient drawn again from the cache, whole or in part, between pixels
    /// and at odd places, is the same bytes as one worked out afresh.
    #[cfg(feature = "css")]
    #[test]
    fn a_gradient_from_the_cache_draws_the_same_pixels() {
        let quad = Quad {
            bounds: Rectangle {
                x: 13.37,
                y: 7.21,
                width: 151.3,
                height: 97.7,
            },
            border: Border {
                radius: 9.5.into(),
                ..Border::default()
            },
            ..Quad::default()
        };
        let red = Color::from_rgba(0.9, 0.2, 0.1, 0.8);
        let background = Background::Gradient(Gradient::Conic(
            crate::core::gradient::Conic::new(Point::new(0.3, 0.7), 0.4)
                .add_stop(0.0, red)
                .add_stop(0.6, Color::from_rgba(0.1, 0.3, 0.9, 0.6))
                .add_stop(1.0, red),
        ));
        let transformation = Transformation::translate(3.3, 5.7) * Transformation::scale(1.37);
        let whole = Rectangle::new(Point::ORIGIN, Size::new(320.0, 240.0));
        let draw = |engine: &mut Engine, clip: Rectangle| {
            let mut pixmap = tiny_skia::Pixmap::new(320, 240).unwrap();
            let mut mask = tiny_skia::Mask::new(320, 240).unwrap();
            adjust_clip_mask(&mut mask, clip);
            engine.draw_quad(
                &quad,
                &background,
                transformation,
                &mut pixmap.as_mut(),
                &mask,
                clip,
                false,
                None,
                crate::core::css::Only::new(true),
                None,
            );
            engine.trim();
            pixmap
        };

        let mut kept = Engine::new();
        let first = draw(&mut kept, whole);
        assert!(first.pixels().iter().any(|pixel| pixel.alpha() > 0));
        for clip in [
            whole,
            Rectangle::new(Point::new(37.0, 21.0), Size::new(61.0, 43.0)),
            Rectangle::new(Point::new(101.5, 66.25), Size::new(47.0, 31.0)),
            Rectangle::new(Point::new(0.0, 90.0), Size::new(320.0, 17.0)),
        ] {
            let again = draw(&mut kept, clip);
            assert!(
                again.data() == draw(&mut Engine::new(), clip).data(),
                "{clip:?}"
            );
        }
        assert_eq!(kept.gradients.sampled, 1);
    }

    /// Border widths snap to device pixels as Chrome snaps them: a hairline is
    /// one pixel, anything wider is floored to whole pixels.
    #[test]
    fn border_widths_snap_to_device_pixels() {
        for (width, scale, pixels) in [
            (0.5, 1.0, 1.0),
            (0.25, 2.0, 1.0),
            (0.5, 1.5, 1.0),
            (1.0, 1.5, 1.0),
            (1.5, 1.0, 1.0),
            (1.5, 1.5, 2.0),
            (1.5, 2.0, 3.0),
            (1.3333, 1.5, 1.0),
            (2.5, 1.0, 2.0),
            (0.0, 2.0, 0.0),
        ] {
            let snapped = snap_border_width(width, scale) * scale;

            assert!(
                (snapped - pixels).abs() < 1e-4,
                "{width}px at {scale}x is {snapped} device pixels, not {pixels}"
            );
        }
    }

    /// Borders a single stroke cannot follow land on the quad's edges at any
    /// scale, not just at 1x.
    #[test]
    fn a_border_off_the_stroke_path_lands_on_the_edges_at_2x() {
        let bounds = Rectangle {
            x: 20.0,
            y: 16.0,
            width: 100.0,
            height: 60.0,
        };
        let divider = Border::default().bottom(1.0).rounded(0.0);
        let tight = Border::default().width(6.0).rounded(2.0);
        let dashed = tight.dashed(8.0, 4.0);

        for border in [divider, tight, dashed] {
            let mut pixmap = tiny_skia::Pixmap::new(300, 200).unwrap();
            let mask = tiny_skia::Mask::new(300, 200).unwrap();
            Engine::new().draw_quad(
                &Quad {
                    bounds,
                    border: border.color(Color::WHITE),
                    ..Quad::default()
                },
                &Background::Color(Color::TRANSPARENT),
                Transformation::scale(2.0),
                &mut pixmap.as_mut(),
                &mask,
                EVERYTHING,
                false,
                None,
                crate::core::css::Only::default(),
                None,
            );
            let opaque = |x: u32, y: u32| pixmap.pixel(x, y).unwrap().alpha() == 255;
            let blank = |x: u32, y: u32| pixmap.pixel(x, y).unwrap().alpha() == 0;
            let (right, bottom) = (120 * 2, 76 * 2);

            // Its last row and column are painted...
            assert!((40..right).any(|x| opaque(x, bottom - 1)), "{border:?}");
            assert!((32..bottom).any(|y| opaque(right - 1, y)), "{border:?}");
            // ...and nothing past them.
            assert!((0..300).all(|x| blank(x, bottom + 1)), "{border:?}");
            assert!((0..200).all(|y| blank(right + 1, y)), "{border:?}");
        }
    }

    /// The fill of any quad, not only a CSS box, stays out of an opaque
    /// border's soft outer edge, as wgpu draws it.
    #[test]
    fn a_fill_does_not_show_through_an_opaque_borders_edge() {
        let mut pixmap = tiny_skia::Pixmap::new(80, 60).unwrap();
        let mask = tiny_skia::Mask::new(80, 60).unwrap();
        Engine::new().draw_quad(
            &Quad {
                bounds: Rectangle {
                    x: 10.0,
                    y: 10.0,
                    width: 60.0,
                    height: 40.0,
                },
                border: Border::default()
                    .width(2.0)
                    .rounded(12.0)
                    .color(Color::from_rgb(0.0, 0.0, 1.0)),
                ..Quad::default()
            },
            &Background::Color(Color::from_rgb(0.0, 1.0, 0.0)),
            Transformation::IDENTITY,
            &mut pixmap.as_mut(),
            &mask,
            EVERYTHING,
            false,
            None,
            crate::core::css::Only::default(),
            None,
        );

        // Along the rounded corner, the outline's part-covered pixels are
        // border, give or take rounding (the old way left up to a quarter of
        // the fill there).
        let worst = (10..22)
            .flat_map(|y| (10..22).map(move |x| (x, y)))
            .map(|(x, y)| pixmap.pixel(x, y).unwrap())
            .filter(|pixel| pixel.alpha() < 255)
            .map(tiny_skia::PremultipliedColorU8::green)
            .max()
            .unwrap_or(0);
        assert!(worst <= 2, "fill shows on the outline's edge: {worst}");
        // Inside the border, the fill is still there.
        assert_eq!(pixmap.pixel(40, 30).unwrap().green(), 255);
    }

    /// A border one pixel wide is filled as the ring it covers, not drawn as
    /// a hairline, and the fill stays out of its soft outer edge, as wgpu
    /// draws it: its rounded corner covers what the outline covers.
    #[test]
    fn a_one_pixel_border_covers_its_rounded_corner_exactly() {
        let mut pixmap = tiny_skia::Pixmap::new(80, 60).unwrap();
        let mask = tiny_skia::Mask::new(80, 60).unwrap();
        Engine::new().draw_quad(
            &Quad {
                bounds: Rectangle {
                    x: 2.0,
                    y: 2.0,
                    width: 60.0,
                    height: 45.0,
                },
                border: Border::default()
                    .width(1.0)
                    .rounded(7.0)
                    .color(Color::from_rgb(0.0, 0.0, 1.0)),
                ..Quad::default()
            },
            &Background::Color(Color::from_rgb(0.0, 1.0, 0.0)),
            Transformation::IDENTITY,
            &mut pixmap.as_mut(),
            &mask,
            EVERYTHING,
            false,
            None,
            crate::core::css::Only::default(),
            None,
        );

        // The part of a pixel inside the outline's top-left corner.
        let outline = |x: u32, y: u32| {
            const STEPS: u32 = 64;
            let inside = (0..STEPS * STEPS)
                .filter(|i| {
                    let px = x as f32 + (i % STEPS) as f32 / STEPS as f32 + 0.5 / STEPS as f32;
                    let py = y as f32 + (i / STEPS) as f32 / STEPS as f32 + 0.5 / STEPS as f32;
                    let (dx, dy) = ((9.0 - px).max(0.0), (9.0 - py).max(0.0));
                    px >= 2.0 && py >= 2.0 && dx * dx + dy * dy <= 49.0
                })
                .count();
            inside as f32 / (STEPS * STEPS) as f32 * 255.0
        };
        for y in 0..10 {
            for x in 0..10 {
                let pixel = pixmap.pixel(x, y).unwrap();
                let off = (f32::from(pixel.alpha()) - outline(x, y)).abs();
                assert!(
                    off <= 12.0,
                    "({x}, {y}) covers {} of {}",
                    pixel.alpha(),
                    outline(x, y)
                );
                // The fill stops half a pixel inside the outline, so a sixteenth
                // at most shows there (the old way left up to a third).
                if outline(x, y) < 250.0 {
                    assert!(
                        pixel.green() <= 16,
                        "fill shows on the outline's edge at ({x}, {y}): {}",
                        pixel.green()
                    );
                }
            }
        }
    }

    /// A quad that asks to be snapped fills whole device pixels, as the wgpu
    /// renderer draws it; one that does not keeps its anti-aliased edges.
    #[test]
    fn a_snapped_quad_fills_whole_pixels() {
        let bounds = Rectangle {
            x: 10.3,
            y: 8.25,
            width: 20.4,
            height: 10.5,
        };
        let coverage = |snap: bool| {
            let mut pixmap = tiny_skia::Pixmap::new(80, 60).unwrap();
            let mask = tiny_skia::Mask::new(80, 60).unwrap();
            Engine::new().draw_quad(
                &Quad {
                    bounds,
                    snap,
                    ..Quad::default()
                },
                &Background::Color(Color::WHITE),
                Transformation::scale(2.0),
                &mut pixmap.as_mut(),
                &mask,
                EVERYTHING,
                false,
                None,
                crate::core::css::Only::default(),
                None,
            );
            let row = |y: u32| {
                (0..80)
                    .map(|x| pixmap.pixel(x, y).unwrap().alpha())
                    .collect::<Vec<_>>()
            };
            let column = |x: u32| {
                (0..60)
                    .map(|y| pixmap.pixel(x, y).unwrap().alpha())
                    .collect::<Vec<_>>()
            };
            (row(30), column(40))
        };

        // 20.6..61.4 by 16.5..37.5 device pixels rounds to 21..61 by 17..38.
        let (row, column) = coverage(true);
        assert!(
            row.iter()
                .enumerate()
                .all(|(x, &a)| a == if (21..61).contains(&x) { 255 } else { 0 }),
            "{row:?}"
        );
        assert!(
            column
                .iter()
                .enumerate()
                .all(|(y, &a)| a == if (17..38).contains(&y) { 255 } else { 0 }),
            "{column:?}"
        );

        let (row, _) = coverage(false);
        assert!(
            row[20] > 0 && row[20] < 255,
            "an unsnapped edge is anti-aliased: {row:?}"
        );
    }

    /// The picture a fill reaches out of cuts it as a mask of all the picture does.
    #[test]
    fn a_fill_out_of_the_picture_needs_no_mask() {
        let stops = || {
            [
                (0.0, [250, 220, 90, 255]),
                (0.4, [40, 160, 250, 120]),
                (1.0, [9, 80, 20, 0]),
            ]
            .map(|(at, [r, g, b, a])| {
                tiny_skia::GradientStop::new(at, tiny_skia::Color::from_rgba8(r, g, b, a))
            })
            .to_vec()
        };
        let pad = tiny_skia::SpreadMode::Pad;
        let identity = tiny_skia::Transform::identity();
        let point = |x: f32, y: f32| tiny_skia::Point { x, y };
        let shaders = [
            tiny_skia::Shader::SolidColor(tiny_skia::Color::from_rgba8(200, 90, 30, 140)),
            tiny_skia::LinearGradient::new(
                point(-20.0, 4.0),
                point(90.0, 70.0),
                stops(),
                pad,
                identity,
            )
            .expect("a gradient"),
            tiny_skia::RadialGradient::new(
                point(60.0, 10.0),
                0.0,
                point(60.0, 10.0),
                55.0,
                stops(),
                pad,
                identity,
            )
            .expect("a gradient"),
            tiny_skia::Shader::SolidColor(tiny_skia::Color::from_rgba8(200, 90, 30, 255)),
            tiny_skia::LinearGradient::new(
                point(-20.0, 4.0),
                point(90.0, 70.0),
                stops()[..1]
                    .iter()
                    .cloned()
                    .chain([tiny_skia::GradientStop::new(
                        1.0,
                        tiny_skia::Color::from_rgba8(9, 80, 20, 255),
                    )])
                    .collect(),
                pad,
                identity,
            )
            .expect("a gradient"),
        ];
        let rectangle = |left, top, right, bottom| {
            tiny_skia::PathBuilder::from_rect(
                tiny_skia::Rect::from_ltrb(left, top, right, bottom).expect("a rectangle"),
            )
        };
        let paths = [
            tiny_skia::PathBuilder::from_circle(66.3, 8.6, 41.7).expect("a circle"),
            rectangle(-4.5, 12.0, 90.5, 41.0),
            rectangle(-4.5, 12.3, 60.7, 70.0),
            rectangle(-1.0, -1.0, 81.0, 61.0),
        ];
        for (shader, path) in shaders
            .iter()
            .flat_map(|shader| paths.iter().map(move |path| (shader.clone(), path.clone())))
        {
            let paint = tiny_skia::Paint {
                shader,
                anti_alias: true,
                ..tiny_skia::Paint::default()
            };
            let ground = || {
                let mut pixmap = tiny_skia::Pixmap::new(80, 60).expect("a picture");
                pixmap.fill(tiny_skia::Color::from_rgba8(20, 50, 90, 255));
                pixmap
            };
            let frame = Rectangle::with_size(Size::new(80.0, 60.0));
            let mut mask = tiny_skia::Mask::new(80, 60).expect("a mask");
            adjust_clip_mask(&mut mask, frame);

            let mut expected = ground();
            expected.fill_path(
                &crate::curve::fine(&path, identity),
                &paint,
                tiny_skia::FillRule::Winding,
                identity,
                Some(&mask),
            );

            let mut drawn = ground();
            Engine::new().draw_primitive(
                &Primitive::Fill {
                    path,
                    paint,
                    rule: tiny_skia::FillRule::Winding,
                },
                Transformation::IDENTITY,
                &mut drawn.as_mut(),
                &mut Clip::new(&mut mask, &mut crate::clip::Held::default()),
                frame,
                frame,
                frame,
            );
            assert!(drawn.data() == expected.data());
        }
    }

    /// The damaged area is cleared first, so a strip of shadow the quad does not
    /// reach must still be shaded back in.
    #[test]
    fn damage_on_the_shadow_alone_repaints_it() {
        let quad = card();
        let mut pixmap = tiny_skia::Pixmap::new(200, 160).unwrap();
        let mut mask = tiny_skia::Mask::new(200, 160).unwrap();
        // Just below the card, inside its shadow.
        let strip = Rectangle {
            x: 30.0,
            y: 100.0,
            width: 100.0,
            height: 8.0,
        };
        adjust_clip_mask(&mut mask, strip);

        Engine::new().draw_quad(
            &quad,
            &Background::Color(Color::WHITE),
            Transformation::IDENTITY,
            &mut pixmap.as_mut(),
            &mask,
            strip,
            false,
            None,
            crate::core::css::Only::default(),
            None,
        );

        assert!(pixmap.pixel(80, 101).unwrap().alpha() > 0);
        // Nothing outside the damage.
        assert_eq!(pixmap.pixel(80, 98).unwrap().alpha(), 0);
    }

    /// An opaque white `bounds`-sized image with `radius` corners, drawn at
    /// `scale` into a 100×100 pixmap.
    #[cfg(feature = "image")]
    fn draw_rounded_image(bounds: Rectangle, radius: f32, scale: f32) -> tiny_skia::Pixmap {
        use crate::core::image;

        let (width, height) = (bounds.width as u32, bounds.height as u32);
        let handle =
            image::Handle::from_rgba(width, height, vec![255; (width * height * 4) as usize]);
        let mut pixmap = tiny_skia::Pixmap::new(100, 100).unwrap();
        let mut mask = tiny_skia::Mask::new(100, 100).unwrap();
        Engine::new().draw_image(
            &Image::Raster {
                image: image::Image {
                    border_radius: radius.into(),
                    ..image::Image::new(handle)
                },
                bounds,
                clip_bounds: bounds,
            },
            Transformation::scale(scale),
            &mut pixmap.as_mut(),
            &mut Clip::new(&mut mask, &mut crate::clip::Held::default()),
            &LayerClip {
                bounds: EVERYTHING,
                radius: None,
                part: EVERYTHING,
            },
        );
        pixmap
    }

    /// The corner is as round on the device as wgpu draws it: 8 logical
    /// pixels are 16 at 2x, so the pixel 3 in from each edge is outside it.
    #[cfg(feature = "image")]
    #[test]
    fn a_rounded_image_scales_its_corner_to_the_device() {
        let bounds = Rectangle::new(Point::new(5.0, 5.0), Size::new(30.0, 20.0));
        let pixmap = draw_rounded_image(bounds, 8.0, 2.0);

        assert_eq!(pixmap.pixel(13, 13).unwrap().alpha(), 0);
        assert_eq!(pixmap.pixel(30, 30).unwrap().alpha(), 255);
    }

    /// An image between device pixels lands on whole ones, as wgpu rounds it:
    /// 10.5..40.5 at 1x covers 11..41, with no half-covered column.
    #[cfg(feature = "image")]
    #[test]
    fn an_image_between_pixels_lands_on_whole_pixels() {
        let bounds = Rectangle::new(Point::new(10.5, 10.5), Size::new(30.0, 20.0));
        let pixmap = draw_rounded_image(bounds, 0.0, 1.0);
        let row: Vec<u8> = (0..60)
            .map(|x| pixmap.pixel(x, 20).unwrap().alpha())
            .collect();

        assert!(
            row.iter()
                .enumerate()
                .all(|(x, &a)| a == if (11..41).contains(&x) { 255 } else { 0 }),
            "{row:?}"
        );
    }
}
