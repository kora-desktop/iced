use crate::{Point, Radians, Rectangle, Size, Transformation, Vector};

use glam::{Mat3, Mat4, Vec3, Vec4};
use std::ops::Mul;

/// A transform of a [group](crate::renderer::Group): any of the CSS transform
/// functions, in two or three dimensions.
///
/// `a * b` applies `b` first, so a CSS transform list reads the same way:
/// `transform: rotate(..) skew(..)` is `Matrix::rotate(..) * Matrix::skew(..)`.
///
/// What is transformed is flat: it starts in the plane of the screen, and is
/// projected back onto it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Matrix(Mat4);

/// How close to the eye a point may come before it counts as behind it.
const NEAR: f32 = 1.0e-4;

impl Matrix {
    /// A [`Matrix`] that leaves everything where it is.
    pub const IDENTITY: Self = Self(Mat4::IDENTITY);

    /// Moves by `x` and `y`.
    pub fn translate(x: f32, y: f32) -> Self {
        Self::translate_3d(x, y, 0.0)
    }

    /// Moves by `x` and `y`, and by `z` towards the eye.
    pub fn translate_3d(x: f32, y: f32, z: f32) -> Self {
        Self(Mat4::from_translation(Vec3::new(x, y, z)))
    }

    /// Scales each axis on its own. A negative scale mirrors.
    pub fn scale(x: f32, y: f32) -> Self {
        Self::scale_3d(x, y, 1.0)
    }

    /// Scales each of the three axes on its own.
    pub fn scale_3d(x: f32, y: f32, z: f32) -> Self {
        Self(Mat4::from_cols(
            Vec4::new(x, 0.0, 0.0, 0.0),
            Vec4::new(0.0, y, 0.0, 0.0),
            Vec4::new(0.0, 0.0, z, 0.0),
            Vec4::W,
        ))
    }

    /// Turns clockwise around the origin.
    pub fn rotate(angle: impl Into<Radians>) -> Self {
        Self(Mat4::from_rotation_z(angle.into().0))
    }

    /// Turns around the axis pointing at (`x`, `y`, `z`), as CSS `rotate3d()`.
    pub fn rotate_3d(x: f32, y: f32, z: f32, angle: impl Into<Radians>) -> Self {
        Vec3::new(x, y, z)
            .try_normalize()
            .map_or(Self::IDENTITY, |axis| {
                Self(Mat4::from_axis_angle(axis, angle.into().0))
            })
    }

    /// Slants each axis by an angle.
    pub fn skew(x: impl Into<Radians>, y: impl Into<Radians>) -> Self {
        Self::affine([1.0, y.into().0.tan(), x.into().0.tan(), 1.0, 0.0, 0.0])
    }

    /// Puts the eye `distance` in front of the screen, so that what is nearer
    /// looks larger. A `distance` of zero or less has no perspective.
    pub fn perspective(distance: f32) -> Self {
        let mut matrix = Mat4::IDENTITY;
        if distance > 0.0 {
            matrix.z_axis.w = -1.0 / distance;
        }
        Self(matrix)
    }

    /// A two-dimensional transform, in the order of CSS `matrix()`.
    pub fn affine([a, b, c, d, e, f]: [f32; 6]) -> Self {
        Self(Mat4::from_cols(
            Vec4::new(a, b, 0.0, 0.0),
            Vec4::new(c, d, 0.0, 0.0),
            Vec4::Z,
            Vec4::new(e, f, 0.0, 1.0),
        ))
    }

    /// A three-dimensional transform, in the order of CSS `matrix3d()`.
    pub fn from_columns(columns: [f32; 16]) -> Self {
        Self(Mat4::from_cols_array(&columns))
    }

    /// The numbers of the [`Matrix`], in the order of CSS `matrix3d()`.
    pub fn to_columns(self) -> [f32; 16] {
        self.0.to_cols_array()
    }

    /// The same transform with `origin` as its fixed point, as CSS
    /// `transform-origin` does.
    pub fn around(self, origin: Point) -> Self {
        Self::translate(origin.x, origin.y) * self * Self::translate(-origin.x, -origin.y)
    }

    /// The same transform as seen from coordinates changed by `transformation`.
    pub fn within(self, transformation: Transformation) -> Self {
        let scale = transformation.scale_factor();
        let Vector { x, y } = transformation.translation();
        if scale == 0.0 {
            return self;
        }

        Self::translate(x, y)
            * Self::scale_3d(scale, scale, scale)
            * self
            * Self::scale_3d(1.0 / scale, 1.0 / scale, 1.0 / scale)
            * Self::translate(-x, -y)
    }

    /// Where the point lands, or `None` if that is behind the eye.
    pub fn project(&self, point: Point) -> Option<Point> {
        let v = self.0 * Vec4::new(point.x, point.y, 0.0, 1.0);

        (v.w > NEAR).then(|| Point::new(v.x / v.w, v.y / v.w))
    }

    /// Which point lands on the given one: what is under the pointer. `None`
    /// if nothing does.
    pub fn unproject(&self, point: Point) -> Option<Point> {
        self.inverse()?.project(point)
    }

    /// The [`Matrix`] that undoes this one for what is drawn with it, or
    /// `None` if everything lands on a single line.
    pub fn inverse(&self) -> Option<Self> {
        let plane = self.plane();
        let determinant = plane.determinant();
        if !determinant.is_finite() || determinant.abs() < 1.0e-12 {
            return None;
        }

        Some(Self::from_plane(plane.inverse()))
    }

    /// The smallest rectangle around everywhere `bounds` lands, or `None` if
    /// part of it is behind the eye.
    pub fn bounds(&self, bounds: Rectangle) -> Option<Rectangle> {
        let mut low = Point::new(f32::INFINITY, f32::INFINITY);
        let mut high = Point::new(f32::NEG_INFINITY, f32::NEG_INFINITY);

        for (x, y) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
            let corner = self.project(Point::new(
                bounds.x + bounds.width * x,
                bounds.y + bounds.height * y,
            ))?;
            low = Point::new(low.x.min(corner.x), low.y.min(corner.y));
            high = Point::new(high.x.max(corner.x), high.y.max(corner.y));
        }

        Some(Rectangle::new(
            low,
            Size::new(high.x - low.x, high.y - low.y),
        ))
    }

    /// How far the x axis is stretched, and the area's stretch over that, as
    /// a browser measures a flat transform; `None` with perspective.
    pub fn scale_factors(&self) -> Option<(f32, f32)> {
        let plane = self.plane();
        if plane.x_axis.z != 0.0 || plane.y_axis.z != 0.0 || plane.z_axis.z != 1.0 {
            return None;
        }
        let major = plane.x_axis.x.hypot(plane.x_axis.y);
        let area = (plane.x_axis.x * plane.y_axis.y - plane.x_axis.y * plane.y_axis.x).abs();
        Some((major, if major > 0.0 { area / major } else { 0.0 }))
    }

    /// The most the neighbourhood of `point` is enlarged in any direction.
    pub fn scale_at(&self, point: Point) -> f32 {
        let plane = self.plane();
        let at = plane * Vec3::new(point.x, point.y, 1.0);
        if at.z <= NEAR {
            return 1.0;
        }
        let (x, y) = (at.x / at.z, at.y / at.z);
        let a = (plane.x_axis.x - x * plane.x_axis.z) / at.z;
        let b = (plane.x_axis.y - y * plane.x_axis.z) / at.z;
        let c = (plane.y_axis.x - x * plane.y_axis.z) / at.z;
        let d = (plane.y_axis.y - y * plane.y_axis.z) / at.z;

        let sum = a * a + b * b + c * c + d * d;
        let area = a * d - b * c;
        ((sum + (sum * sum - 4.0 * area * area).max(0.0).sqrt()) / 2.0).sqrt()
    }

    /// Whether the back of what is drawn faces the eye, for CSS
    /// `backface-visibility`.
    pub fn faces_away(&self) -> bool {
        self.plane().determinant() * self.0.determinant() < 0.0
    }

    /// The [`Transformation`] that does the same, if this only moves and
    /// scales both axes alike.
    pub fn as_transformation(&self) -> Option<Transformation> {
        let plane = self.plane();
        let scale = plane.x_axis.x;
        let [x, y] = [plane.z_axis.x, plane.z_axis.y];

        (scale > 0.0
            && plane
                == Mat3::from_cols(
                    Vec3::new(scale, 0.0, 0.0),
                    Vec3::new(0.0, scale, 0.0),
                    Vec3::new(x, y, 1.0),
                ))
        .then(|| Transformation::translate(x, y) * Transformation::scale(scale))
    }

    /// What the matrix does to points of the screen, without their depth.
    fn plane(&self) -> Mat3 {
        let row = |v: Vec4| Vec3::new(v.x, v.y, v.w);
        Mat3::from_cols(row(self.0.x_axis), row(self.0.y_axis), row(self.0.w_axis))
    }

    fn from_plane(plane: Mat3) -> Self {
        let row = |v: Vec3| Vec4::new(v.x, v.y, 0.0, v.z);
        Self(Mat4::from_cols(
            row(plane.x_axis),
            row(plane.y_axis),
            Vec4::Z,
            row(plane.z_axis),
        ))
    }
}

impl Default for Matrix {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Mul for Matrix {
    type Output = Self;

    fn mul(self, rhs: Self) -> Self {
        Self(self.0 * rhs.0)
    }
}

impl From<Transformation> for Matrix {
    fn from(transformation: Transformation) -> Self {
        Self(transformation.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Degrees;

    fn close(a: Point, b: Point) -> bool {
        a.distance(b) < 1.0e-3
    }

    #[test]
    fn a_turn_is_clockwise_around_its_origin() {
        let matrix = Matrix::rotate(Degrees(90.0)).around(Point::new(10.0, 10.0));
        let at = matrix.project(Point::new(20.0, 10.0)).unwrap();
        assert!(close(at, Point::new(10.0, 20.0)), "{at:?}");
    }

    #[test]
    fn a_list_applies_its_last_transform_first() {
        let matrix = Matrix::translate(100.0, 0.0) * Matrix::scale(2.0, 3.0);
        let at = matrix.project(Point::new(1.0, 1.0)).unwrap();
        assert!(close(at, Point::new(102.0, 3.0)), "{at:?}");
    }

    #[test]
    fn the_point_under_the_pointer_is_found_again() {
        let origin = Point::new(50.0, 40.0);
        for matrix in [
            Matrix::rotate(Degrees(33.0)),
            Matrix::skew(Degrees(20.0), Degrees(-10.0)),
            Matrix::scale(-2.0, 0.5),
            Matrix::perspective(300.0) * Matrix::rotate_3d(0.0, 1.0, 0.0, Degrees(50.0)),
        ] {
            let matrix = matrix.around(origin);
            let point = Point::new(12.0, 70.0);
            let there = matrix.project(point).unwrap();
            let back = matrix.unproject(there).unwrap();
            assert!(close(point, back), "{matrix:?}: {back:?}");
        }
        assert_eq!(Matrix::scale(0.0, 1.0).unproject(origin), None);
    }

    #[test]
    fn perspective_enlarges_what_is_near() {
        let matrix = Matrix::perspective(100.0) * Matrix::translate_3d(0.0, 0.0, 50.0);
        let at = matrix.project(Point::new(10.0, 0.0)).unwrap();
        assert!(close(at, Point::new(20.0, 0.0)), "{at:?}");
        assert!((matrix.scale_at(Point::ORIGIN) - 2.0).abs() < 1.0e-3);
        let behind = Matrix::perspective(100.0) * Matrix::translate_3d(0.0, 0.0, 150.0);
        assert_eq!(behind.project(Point::ORIGIN), None);
    }

    #[test]
    fn only_moving_and_even_scaling_is_a_transformation() {
        let moved = Matrix::translate(3.0, 4.0) * Matrix::scale(2.0, 2.0);
        let transformation = moved.as_transformation().unwrap();
        assert_eq!(transformation.scale_factor(), 2.0);
        assert_eq!(transformation.translation(), Vector::new(3.0, 4.0));
        assert!(Matrix::scale(2.0, 1.0).as_transformation().is_none());
        assert!(Matrix::scale(-1.0, -1.0).as_transformation().is_none());
        assert!(Matrix::rotate(Degrees(5.0)).as_transformation().is_none());
    }

    #[test]
    fn the_back_shows_after_half_a_turn() {
        let turn = |degrees| Matrix::rotate_3d(0.0, 1.0, 0.0, Degrees(degrees));
        assert!(!turn(80.0).faces_away());
        assert!(turn(100.0).faces_away());
        assert!(!Matrix::scale(-1.0, 1.0).faces_away());
    }
}
