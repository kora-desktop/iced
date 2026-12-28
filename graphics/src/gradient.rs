//! A gradient that can be used as a fill for some geometry.
//!
//! For a gradient that you can use as a background variant for a widget, see [`Gradient`].
use crate::color;
use crate::core::gradient::{ColorStop, Mix, Mode};
use crate::core::{self, Color, Point, Rectangle};

use bytemuck::{Pod, Zeroable};
use half::f16;
use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq)]
/// A fill which linearly interpolates colors along a direction.
///
/// For a gradient which can be used as a fill for a background of a widget, see [`crate::core::Gradient`].
pub enum Gradient {
    /// A linear gradient interpolates colors along a direction from its `start` to its `end`
    /// point.
    Linear(Linear),
    /// A radial gradient interpolates colors in a circular pattern from a center point.
    Radial(Radial),
    /// A conic gradient interpolates colors around a center point.
    Conic(Conic),
}

impl From<Linear> for Gradient {
    fn from(gradient: Linear) -> Self {
        Self::Linear(gradient)
    }
}

impl From<Radial> for Gradient {
    fn from(gradient: Radial) -> Self {
        Self::Radial(gradient)
    }
}

impl From<Conic> for Gradient {
    fn from(gradient: Conic) -> Self {
        Self::Conic(gradient)
    }
}

impl Gradient {
    /// Packs the [`Gradient`] for use in shader code.
    pub fn pack(&self) -> Packed {
        match self {
            Gradient::Linear(linear) => linear.pack(),
            Gradient::Radial(radial) => radial.pack(),
            Gradient::Conic(conic) => conic.pack(),
        }
    }
}

/// A linear gradient.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Linear {
    /// The absolute starting position of the gradient.
    pub start: Point,

    /// The absolute ending position of the gradient.
    pub end: Point,

    /// [`ColorStop`]s along the linear gradient direction.
    pub stops: [Option<ColorStop>; 8],
}

impl Linear {
    /// Creates a new [`Linear`] builder.
    pub fn new(start: Point, end: Point) -> Self {
        Self {
            start,
            end,
            stops: [None; 8],
        }
    }

    /// Adds a new [`ColorStop`], defined by an offset and a color, to the gradient.
    ///
    /// Any `offset` that is not within `0.0..=1.0` will be silently ignored.
    ///
    /// Any stop added after the 8th will be silently ignored.
    pub fn add_stop(mut self, offset: f32, color: Color) -> Self {
        if offset.is_finite() && (0.0..=1.0).contains(&offset) {
            let (Ok(index) | Err(index)) = self.stops.binary_search_by(|stop| match stop {
                None => Ordering::Greater,
                Some(stop) => stop.offset.partial_cmp(&offset).unwrap(),
            });

            if index < 8 {
                self.stops[index] = Some(ColorStop { offset, color });
            }
        } else {
            log::warn!("Gradient: ColorStop must be within 0.0..=1.0 range.");
        };

        self
    }

    /// Adds multiple [`ColorStop`]s to the gradient.
    ///
    /// Any stop added after the 8th will be silently ignored.
    pub fn add_stops(mut self, stops: impl IntoIterator<Item = ColorStop>) -> Self {
        for stop in stops {
            self = self.add_stop(stop.offset, stop.color);
        }

        self
    }

    /// Packs the [`Gradient`] for use in shader code.
    pub fn pack(&self) -> Packed {
        let mut colors = [[0u32; 2]; 8];
        let mut offsets = [f16::from(0u8); 8];

        for (index, stop) in self.stops.iter().enumerate() {
            let [r, g, b, a] = color::pack(stop.map_or(Color::default(), |s| s.color)).components();

            colors[index] = [
                pack_f16s([f16::from_f32(r), f16::from_f32(g)]),
                pack_f16s([f16::from_f32(b), f16::from_f32(a)]),
            ];

            offsets[index] = stop.map_or(f16::from_f32(2.0), |s| f16::from_f32(s.offset));
        }

        let offsets = [
            pack_f16s([offsets[0], offsets[1]]),
            pack_f16s([offsets[2], offsets[3]]),
            pack_f16s([offsets[4], offsets[5]]),
            pack_f16s([offsets[6], offsets[7]]),
        ];

        let direction = [self.start.x, self.start.y, self.end.x, self.end.y];

        Packed {
            colors,
            offsets,
            direction,
            gradient_type: 0, // Linear
            origin: [0.0; 3],
        }
    }
}

/// A radial gradient that interpolates colors in a circular pattern.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Radial {
    /// The center point of the gradient in absolute coordinates.
    pub center: Point,

    /// The horizontal radius of the ellipse.
    pub radius_x: f32,

    /// The vertical radius of the ellipse.
    pub radius_y: f32,

    /// [`ColorStop`]s along the radial gradient path.
    pub stops: [Option<ColorStop>; 8],
}

impl Radial {
    /// Creates a new [`Radial`] gradient with the given center and radius.
    pub fn new(center: Point, radius: f32) -> Self {
        Self {
            center,
            radius_x: radius,
            radius_y: radius,
            stops: [None; 8],
        }
    }

    /// Creates a new elliptical [`Radial`] gradient.
    pub fn elliptical(center: Point, radius_x: f32, radius_y: f32) -> Self {
        Self {
            center,
            radius_x,
            radius_y,
            stops: [None; 8],
        }
    }

    /// Adds a new [`ColorStop`], defined by an offset and a color, to the gradient.
    pub fn add_stop(mut self, offset: f32, color: Color) -> Self {
        if offset.is_finite() && (0.0..=1.0).contains(&offset) {
            let (Ok(index) | Err(index)) = self.stops.binary_search_by(|stop| match stop {
                None => Ordering::Greater,
                Some(stop) => stop.offset.partial_cmp(&offset).unwrap(),
            });

            if index < 8 {
                self.stops[index] = Some(ColorStop { offset, color });
            }
        } else {
            log::warn!("Gradient: ColorStop must be within 0.0..=1.0 range.");
        };

        self
    }

    /// Adds multiple [`ColorStop`]s to the gradient.
    pub fn add_stops(mut self, stops: impl IntoIterator<Item = ColorStop>) -> Self {
        for stop in stops {
            self = self.add_stop(stop.offset, stop.color);
        }

        self
    }

    /// Packs the [`Gradient`] for use in shader code.
    pub fn pack(&self) -> Packed {
        let mut colors = [[0u32; 2]; 8];
        let mut offsets = [f16::from(0u8); 8];

        for (index, stop) in self.stops.iter().enumerate() {
            let [r, g, b, a] = color::pack(stop.map_or(Color::default(), |s| s.color)).components();

            colors[index] = [
                pack_f16s([f16::from_f32(r), f16::from_f32(g)]),
                pack_f16s([f16::from_f32(b), f16::from_f32(a)]),
            ];

            offsets[index] = stop.map_or(f16::from_f32(2.0), |s| f16::from_f32(s.offset));
        }

        let offsets = [
            pack_f16s([offsets[0], offsets[1]]),
            pack_f16s([offsets[2], offsets[3]]),
            pack_f16s([offsets[4], offsets[5]]),
            pack_f16s([offsets[6], offsets[7]]),
        ];

        Packed {
            colors,
            offsets,
            // Pack radial params into direction: center.xy, radius.xy
            direction: [self.center.x, self.center.y, self.radius_x, self.radius_y],
            gradient_type: 1, // Radial
            origin: [0.0; 3],
        }
    }
}

/// A conic (angular/sweep) gradient that interpolates colors around a center point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Conic {
    /// The center point of the gradient in absolute coordinates.
    pub center: Point,

    /// The starting angle of the gradient in radians.
    pub angle: f32,

    /// [`ColorStop`]s along the conic gradient path (0.0 = start angle, 1.0 = full rotation).
    pub stops: [Option<ColorStop>; 8],
}

impl Conic {
    /// Creates a new [`Conic`] gradient with the given center and starting angle.
    pub fn new(center: Point, angle: f32) -> Self {
        Self {
            center,
            angle,
            stops: [None; 8],
        }
    }

    /// Adds a new [`ColorStop`], defined by an offset and a color, to the gradient.
    pub fn add_stop(mut self, offset: f32, color: Color) -> Self {
        if offset.is_finite() && (0.0..=1.0).contains(&offset) {
            let (Ok(index) | Err(index)) = self.stops.binary_search_by(|stop| match stop {
                None => Ordering::Greater,
                Some(stop) => stop.offset.partial_cmp(&offset).unwrap(),
            });

            if index < 8 {
                self.stops[index] = Some(ColorStop { offset, color });
            }
        } else {
            log::warn!("Gradient: ColorStop must be within 0.0..=1.0 range.");
        };

        self
    }

    /// Adds multiple [`ColorStop`]s to the gradient.
    pub fn add_stops(mut self, stops: impl IntoIterator<Item = ColorStop>) -> Self {
        for stop in stops {
            self = self.add_stop(stop.offset, stop.color);
        }

        self
    }

    /// Packs the [`Gradient`] for use in shader code.
    pub fn pack(&self) -> Packed {
        let mut colors = [[0u32; 2]; 8];
        let mut offsets = [f16::from(0u8); 8];

        for (index, stop) in self.stops.iter().enumerate() {
            let [r, g, b, a] = color::pack(stop.map_or(Color::default(), |s| s.color)).components();

            colors[index] = [
                pack_f16s([f16::from_f32(r), f16::from_f32(g)]),
                pack_f16s([f16::from_f32(b), f16::from_f32(a)]),
            ];

            offsets[index] = stop.map_or(f16::from_f32(2.0), |s| f16::from_f32(s.offset));
        }

        let offsets = [
            pack_f16s([offsets[0], offsets[1]]),
            pack_f16s([offsets[2], offsets[3]]),
            pack_f16s([offsets[4], offsets[5]]),
            pack_f16s([offsets[6], offsets[7]]),
        ];

        Packed {
            colors,
            offsets,
            // Pack conic params into direction: center.xy, angle.z (w unused)
            direction: [self.center.x, self.center.y, self.angle, 0.0],
            gradient_type: 2, // Conic
            origin: [0.0; 3],
        }
    }
}

/// Packed [`Gradient`] data for use in shader code.
#[derive(Debug, Copy, Clone, PartialEq, Zeroable, Pod)]
#[repr(C)]
pub struct Packed {
    // 8 colors, each channel = 16 bit float, 2 colors packed into 1 u32
    colors: [[u32; 2]; 8],
    // 8 offsets, 8x 16 bit floats packed into 4 u32s
    offsets: [u32; 4],
    // For linear: start.x, start.y, end.x, end.y
    // For radial: center.x, center.y, radius.x, radius.y
    // For conic: center.x, center.y, angle, 0.0
    direction: [f32; 4],
    // Gradient type: 0 = linear, 1 = radial, 2 = conic, and the `flags` over it
    gradient_type: u32,
    // Where the picture it is laid out on starts, in physical pixels, and the length of one
    origin: [f32; 3],
}

impl Packed {
    /// Whether only the `css` feature's shader draws it.
    pub fn is_css(&self) -> bool {
        core::css::ENABLED && self.gradient_type > 3
    }

    /// Whether it blends two or more stops along one side of what it fills, laid out where it
    /// draws.
    pub fn is_straight(&self) -> bool {
        let [x, y, x_end, y_end] = self.direction;
        let (across, down) = ((x_end - x).abs(), (y_end - y).abs());
        let along = across.max(down);
        let second = f16::from_bits(self.offsets[0] as u16).to_f32();

        self.gradient_type == 0
            && self.origin == [0.0; 3]
            && second <= 1.0
            && along > 0.0
            && across.min(down) <= along * 1.0e-4
    }

    /// Whether it hides all of what is below it.
    pub fn is_opaque(&self) -> bool {
        let tiled = self.gradient_type & (1 << 7) != 0;
        let offsets = self.offsets.iter().flat_map(|pair| [pair >> 16, *pair]);

        !tiled
            && self.colors.iter().zip(offsets).all(|(color, offset)| {
                let used = f16::from_bits(offset as u16).to_f32() <= 1.0;
                !used || f16::from_bits(color[1] as u16).to_f32() >= 1.0
            })
    }

    /// Notes how many times its tile repeats (see [`copies`]), for the shader
    /// to decide whether browsers would stretch one picture of it.
    pub fn repeats(&mut self, copies: f32) {
        self.gradient_type |= u32::from(copies > 16.0) << 9 | u32::from(copies > 64.0) << 10;
    }

    /// Moves it, with what it fills, to where [`Self::shift`] draws it.
    pub fn settle(&mut self) {
        let [x, y] = self.shifted();
        self.origin = [0.0; 3];
        self.direction[0] += x;
        self.direction[1] += y;
        // A line also ends somewhere.
        if self.gradient_type & 3 == 0 {
            self.direction[2] += x;
            self.direction[3] += y;
        }
    }

    /// Draws it, with what it fills, where the picture it is laid out on starts `by` physical
    /// pixels further, each `pixel` long. It keeps the shades it has on that picture, which
    /// moving its lengths would round apart.
    pub fn shift(&mut self, by: [f32; 2], pixel: f32) {
        self.origin = [self.origin[0] + by[0], self.origin[1] + by[1], pixel];
    }

    /// How far [`Self::shift`] moved it.
    pub fn shifted(&self) -> [f32; 2] {
        let [x, y, pixel] = self.origin;
        [x * pixel, y * pixel]
    }

    /// Scales the alpha of every color stop by `factor`.
    pub fn scale_alpha(&mut self, factor: f32) {
        for color in &mut self.colors {
            let blue = f16::from_bits((color[1] >> 16) as u16);
            let alpha = f16::from_bits((color[1] & 0xFFFF) as u16);
            color[1] = pack_f16s([blue, f16::from_f32(alpha.to_f32() * factor)]);
        }
    }
}

/// How many times the tile of a rounded gradient repeats over `area`, as
/// browsers count them: from the first tile at or before the area to its far
/// edge. Zero if browsers draw every copy themselves, as they do for a linear
/// gradient along an axis.
pub fn copies(gradient: &core::Gradient, area: Rectangle) -> f32 {
    let mode = gradient.mode();
    let Some(tile) = mode.tile.filter(|_| mode.rounded) else {
        return 0.0;
    };
    if let core::Gradient::Linear(linear) = gradient {
        let (start, end) = linear.angle.to_distance(&tile.bounds);
        let line = end - start;
        let along = line.x.abs().max(line.y.abs()) * 1.0e-4;
        if line.x.abs() <= along || line.y.abs() <= along {
            return 0.0;
        }
    }
    let size = tile.bounds.size();
    let pattern = |start: f32, step: f32, from: f32, length: f32| {
        let step = step.max(f32::EPSILON);
        from + length - (start + ((from - start) / step).floor() * step)
    };
    let width = pattern(
        tile.bounds.x,
        tile.step.width.max(size.width),
        area.x,
        area.width,
    );
    let height = pattern(
        tile.bounds.y,
        tile.step.height.max(size.height),
        area.y,
        area.height,
    );
    width * height / (size.width * size.height).max(f32::EPSILON)
}

/// Whether browsers draw a tile that repeats `copies` times once, into a
/// picture of whole pixels, and stretch that picture over every copy. `size`
/// is the tile's, in pixels.
pub fn smoothed(copies: f32, size: core::Size) -> bool {
    (copies > 16.0 && size.width < 1024.0 && size.height < 1024.0)
        || (copies > 64.0 && size.width * size.height < 1024.0 * 1024.0)
}

/// Creates a new [`Packed`] gradient for use in shader code.
pub fn pack(gradient: &core::Gradient, bounds: Rectangle) -> Packed {
    let stretch = gradient.mode().stretch();
    let stretched = |point: Point| {
        let corner = bounds.position();
        Point::new(
            corner.x + (point.x - corner.x) * stretch.x,
            corner.y + (point.y - corner.y) * stretch.y,
        )
    };

    match gradient {
        core::Gradient::Linear(linear) => {
            let (period, shift) = period(gradient, &linear.stops);
            let mut colors = [[0u32; 2]; 8];
            let mut offsets = [f16::from(0u8); 8];

            for (index, stop) in linear.stops.iter().enumerate() {
                let [r, g, b, a] =
                    color::pack(stop.map_or(Color::default(), |s| s.color)).components();

                colors[index] = [
                    pack_f16s([f16::from_f32(r), f16::from_f32(g)]),
                    pack_f16s([f16::from_f32(b), f16::from_f32(a)]),
                ];

                offsets[index] = stop.map_or(f16::from_f32(2.0), |s| {
                    f16::from_f32(s.offset / period - shift)
                });
            }

            let offsets = [
                pack_f16s([offsets[0], offsets[1]]),
                pack_f16s([offsets[2], offsets[3]]),
                pack_f16s([offsets[4], offsets[5]]),
                pack_f16s([offsets[6], offsets[7]]),
            ];

            let (start, end) = linear.angle.to_distance(&bounds);
            let (start, end) = (stretched(start), stretched(end));
            let end = if period == 1.0 {
                end
            } else {
                start + (end - start) * period
            };

            let direction = [start.x, start.y, end.x, end.y];

            Packed {
                colors,
                offsets,
                direction,
                gradient_type: flags(gradient), // Linear
                origin: [0.0; 3],
            }
        }
        core::Gradient::Radial(radial) => {
            let (period, shift) = period(gradient, &radial.stops);
            let mut colors = [[0u32; 2]; 8];
            let mut offsets = [f16::from(0u8); 8];

            for (index, stop) in radial.stops.iter().enumerate() {
                let [r, g, b, a] =
                    color::pack(stop.map_or(Color::default(), |s| s.color)).components();

                colors[index] = [
                    pack_f16s([f16::from_f32(r), f16::from_f32(g)]),
                    pack_f16s([f16::from_f32(b), f16::from_f32(a)]),
                ];

                offsets[index] = stop.map_or(f16::from_f32(2.0), |s| {
                    f16::from_f32(s.offset / period - shift)
                });
            }

            let offsets = [
                pack_f16s([offsets[0], offsets[1]]),
                pack_f16s([offsets[2], offsets[3]]),
                pack_f16s([offsets[4], offsets[5]]),
                pack_f16s([offsets[6], offsets[7]]),
            ];

            // Convert relative center and radius to absolute coordinates
            let center = stretched(Point::new(
                bounds.x + radial.center.x * bounds.width,
                bounds.y + radial.center.y * bounds.height,
            ));
            let (center_x, center_y) = (center.x, center.y);
            let radius_x = radial.radius_x * bounds.width * stretch.x * period;
            let radius_y = radial.radius_y * bounds.height * stretch.y * period;

            Packed {
                colors,
                offsets,
                // Pack radial params into direction: center.xy, radius.xy
                direction: [center_x, center_y, radius_x, radius_y],
                gradient_type: 1 | flags(gradient), // Radial
                origin: [0.0; 3],
            }
        }
        core::Gradient::Conic(conic) => {
            let mut colors = [[0u32; 2]; 8];
            let mut offsets = [f16::from(0u8); 8];

            for (index, stop) in conic.stops.iter().enumerate() {
                let [r, g, b, a] =
                    color::pack(stop.map_or(Color::default(), |s| s.color)).components();

                colors[index] = [
                    pack_f16s([f16::from_f32(r), f16::from_f32(g)]),
                    pack_f16s([f16::from_f32(b), f16::from_f32(a)]),
                ];

                offsets[index] = stop.map_or(f16::from_f32(2.0), |s| f16::from_f32(s.offset));
            }

            let offsets = [
                pack_f16s([offsets[0], offsets[1]]),
                pack_f16s([offsets[2], offsets[3]]),
                pack_f16s([offsets[4], offsets[5]]),
                pack_f16s([offsets[6], offsets[7]]),
            ];

            // Convert relative center to absolute coordinates
            let center = stretched(Point::new(
                bounds.x + conic.center.x * bounds.width,
                bounds.y + conic.center.y * bounds.height,
            ));
            let (center_x, center_y) = (center.x, center.y);

            Packed {
                colors,
                offsets,
                // Pack conic params into direction: center.xy, angle.z (w unused)
                direction: [center_x, center_y, conic.angle.0, 0.0],
                gradient_type: 2 | flags(gradient), // Conic
                origin: [0.0; 3],
            }
        }
    }
}

/// How far a repeating gradient goes before it repeats, and by how many of
/// those its stops move, so that it repeats every whole unit and its last stop
/// is at most 1: half floats cannot hold a period like 0.2 exactly, and the
/// error would add up over every copy.
fn period(gradient: &core::Gradient, stops: &[Option<ColorStop>]) -> (f32, f32) {
    let mut offsets = stops.iter().flatten().map(|stop| stop.offset);
    let first = offsets.next();
    let last = offsets.next_back().or(first);
    match (first, last) {
        (Some(first), Some(last)) if gradient.mode().repeat && last > first => {
            let period = last - first;
            (period, (last / period).ceil() - 1.0)
        }
        _ => (1.0, 0.0),
    }
}

/// What a gradient does differently, in the bits over its type.
fn flags(gradient: &core::Gradient) -> u32 {
    let Mode {
        repeat,
        mix,
        clockwise,
        premultiplied,
        tile,
        ..
    } = gradient.mode();
    let mix = match mix {
        Mix::Rgb => 0,
        Mix::Oklab => 1,
        Mix::Oklch => 2,
    };
    let flags = u32::from(repeat)
        | mix << 1
        | u32::from(clockwise) << 3
        | u32::from(tile.is_some()) << 5
        | u32::from(premultiplied) << 6;
    // The shader of WebGL has none of these.
    if flags == 0 || cfg!(target_arch = "wasm32") {
        return 0;
    }

    (flags | u32::from(color::GAMMA_CORRECTION) << 4) << 2
}

/// Packs two f16s into one u32.
fn pack_f16s(f: [f16; 2]) -> u32 {
    let one = (f[0].to_bits() as u32) << 16;
    let two = f[1].to_bits() as u32;

    one | two
}

#[cfg(all(test, feature = "css"))]
mod tests {
    use super::period;
    use crate::core::gradient::Radial;
    use crate::core::{Color, Gradient, Point};

    #[test]
    fn repeating_gradient_repeats_every_whole_unit() {
        let rings: Gradient = Radial::new(Point::new(0.5, 0.5), 0.5)
            .add_stop(0.1, Color::BLACK)
            .add_stop(0.3, Color::WHITE)
            .repeating()
            .into();
        let Gradient::Radial(radial) = &rings else {
            unreachable!()
        };
        let (period, shift) = period(&rings, &radial.stops);

        assert!((period - 0.2).abs() < 1.0e-6);
        // The stops land on -0.5 and 0.5, which half floats hold exactly.
        assert!((0.1 / period - shift + 0.5).abs() < 1.0e-5);
        assert!((0.3 / period - shift - 0.5).abs() < 1.0e-5);
    }

    #[test]
    fn other_gradients_keep_their_stops() {
        let plain: Gradient = Radial::new(Point::new(0.5, 0.5), 0.5)
            .add_stop(0.1, Color::BLACK)
            .add_stop(0.3, Color::WHITE)
            .into();
        let Gradient::Radial(radial) = &plain else {
            unreachable!()
        };

        assert_eq!(period(&plain, &radial.stops), (1.0, 0.0));
    }
}
