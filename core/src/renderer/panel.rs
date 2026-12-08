use crate::{Color, Point, Rectangle, Size, Transformation};

/// A rectangle with elliptical corners and a border of its own on each side, as
/// a CSS box has.
///
/// A [`Quad`](super::Quad) is cheaper and does for even borders and round
/// corners.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Panel {
    /// The outer bounds, which land on whole pixels.
    pub bounds: Rectangle,
    /// The horizontal and vertical radius of the top-left, top-right,
    /// bottom-right and bottom-left corner.
    pub radii: [Size; 4],
    /// The top, right, bottom and left border.
    pub sides: [Side; 4],
    /// The color under the border and inside of it.
    pub color: Color,
    /// Whether the radii stay as they are, fitted to the bounds on whole
    /// pixels, as a browser clips to a `clip-path` shape.
    ///
    /// Otherwise they are floored to whole pixels, as a browser draws a
    /// border.
    pub exact: bool,
}

/// One side of the border of a [`Panel`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Side {
    /// The width.
    pub width: f32,
    /// What it looks like.
    pub style: Style,
    /// The color.
    pub color: Color,
}

/// What a [`Side`] looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Style {
    /// Nothing, so a corner looks like its other side.
    #[default]
    None,
    /// One line.
    Solid,
    /// Two lines, with a third of the width between them.
    Double,
    /// Dashes about three times as long as they are wide, which fit the side.
    Dashed,
    /// Round dots, which fit the side.
    Dotted,
    /// A line carved in.
    Groove,
    /// A line standing out.
    Ridge,
    /// The whole box looks carved in.
    Inset,
    /// The whole box looks standing out.
    Outset,
    /// Dashes of one length from the left, for a line under text.
    LineDashed,
    /// Dots from the left, for a line under text.
    LineDotted,
    /// A wave as high as the panel, drawn with a line as wide as the side, for a
    /// line under text.
    Wavy,
}

impl Panel {
    /// Sets the same border on every side.
    pub fn border(mut self, side: impl Into<Side>) -> Self {
        self.sides = [side.into(); 4];
        self
    }

    /// Sets the same radius on every corner.
    pub fn rounded(mut self, radius: impl Into<Size>) -> Self {
        self.radii = [radius.into(); 4];
        self
    }

    /// Keeps the radii as they are, as a browser clips to a `clip-path`
    /// shape.
    pub fn exact(mut self) -> Self {
        self.exact = true;
        self
    }

    /// Shrinks the radii that do not fit, as CSS does.
    pub fn fitted(mut self) -> Self {
        let [tl, tr, br, bl] = self.radii;
        let fit = [
            (self.bounds.width, tl.width + tr.width),
            (self.bounds.width, bl.width + br.width),
            (self.bounds.height, tl.height + bl.height),
            (self.bounds.height, tr.height + br.height),
        ]
        .into_iter()
        .filter(|(_, radii)| *radii > 0.0)
        .fold(1.0, |fit: f32, (length, radii)| fit.min(length / radii));

        self.radii = self.radii.map(|radius| radius * fit);
        self
    }

    /// The colors of the outer and the inner half of each side.
    pub fn shades(&self) -> [[Color; 2]; 4] {
        [0, 1, 2, 3].map(|index| {
            let Side { style, color, .. } = self.sides[index];
            let [light, dark] = if color.r + color.g + color.b == 0.0 {
                [0.7, 0.3].map(|gray| Color::from_rgba(gray, gray, gray, color.a))
            } else {
                let dim = |value| value * 2.0 / 3.0;
                let dark = Color::from_rgba(dim(color.r), dim(color.g), dim(color.b), color.a);
                [color, dark]
            };
            let lit = matches!(index, 0 | 3);
            match style {
                Style::Groove if lit => [dark, light],
                Style::Groove => [light, dark],
                Style::Ridge if lit => [light, dark],
                Style::Ridge => [dark, light],
                Style::Inset if lit => [dark; 2],
                Style::Outset if !lit => [dark; 2],
                Style::Inset | Style::Outset => [light; 2],
                _ => [color; 2],
            }
        })
    }
}

/// A line under, over or through text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    /// Where its top left corner is.
    pub position: Point,
    /// How long it is.
    pub length: f32,
    /// How thick it is, which lands on whole pixels.
    pub thickness: f32,
    /// What it looks like.
    pub style: LineStyle,
    /// The color.
    pub color: Color,
}

/// What a [`Line`] looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineStyle {
    /// One line.
    #[default]
    Solid,
    /// Two lines.
    Double,
    /// Dashes.
    Dashed,
    /// Round dots.
    Dotted,
    /// A wave.
    Wavy,
}

impl Line {
    /// The [`Panel`] that draws it at some scale factor.
    pub fn panel(self, scale_factor: f32) -> Panel {
        let thickness = (self.thickness * scale_factor + 1.0e-3).floor().max(1.0);
        let (style, height) = match self.style {
            LineStyle::Solid => (Style::Solid, thickness),
            LineStyle::Double => (
                Style::Solid,
                2.0 * thickness + (thickness * 0.5).round().max(1.0),
            ),
            LineStyle::Dashed => (Style::LineDashed, thickness),
            LineStyle::Dotted => (Style::LineDotted, thickness),
            LineStyle::Wavy if thickness > 2.0 => (Style::Wavy, 4.0 * thickness),
            LineStyle::Wavy => (Style::Wavy, 3.0 * thickness),
        };
        let side = Side::from((thickness / scale_factor, style, self.color));
        let mut panel = Panel {
            bounds: Rectangle::new(self.position, Size::new(self.length, height / scale_factor)),
            ..Panel::default()
        };
        panel.sides[0] = side;
        if self.style == LineStyle::Double {
            panel.sides[2] = side;
        }
        panel
    }
}

impl std::ops::Mul<Transformation> for Panel {
    type Output = Self;

    fn mul(mut self, transformation: Transformation) -> Self {
        let scale = transformation.scale_factor();
        self.bounds = self.bounds * transformation;
        self.radii = self.radii.map(|radius| radius * scale);
        for side in &mut self.sides {
            side.width *= scale;
        }
        self
    }
}

impl From<(f32, Style, Color)> for Side {
    fn from((width, style, color): (f32, Style, Color)) -> Self {
        Self {
            width,
            style,
            color,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radii_shrink_together_to_fit() {
        let panel = Panel {
            bounds: Rectangle::with_size(Size::new(100.0, 50.0)),
            ..Panel::default()
        }
        .rounded(Size::new(20.0, 50.0))
        .fitted();
        assert_eq!(panel.radii[0], Size::new(10.0, 25.0));
    }

    #[test]
    fn a_groove_is_the_other_way_round_below() {
        let blue = Color::from_rgb(0.0, 0.0, 0.9);
        let [top, _, bottom, _] = Panel::default().border((2.0, Style::Groove, blue)).shades();
        assert_eq!(top, [bottom[1], bottom[0]]);
        assert_eq!(bottom[0], blue);
    }
}
