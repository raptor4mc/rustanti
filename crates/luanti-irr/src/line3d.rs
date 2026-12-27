// SPDX-License-Identifier: LGPL-2.1-or-later
// Port of upstream `irr/include/line3d.h`.
//
// `getIntersectionWithSphere`'s `f64 &outdistance` out-parameter becomes an
// `Option<f64>` return value.

use crate::irr_math::Scalar;
use crate::vector3d::Vector3d;

/// 3D line between two points with intersection methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line3d<T> {
    /// Start point of line
    pub start: Vector3d<T>,
    /// End point of line
    pub end: Vector3d<T>,
}

impl<T: Scalar> Line3d<T> {
    /// Default constructor: line from (0,0,0) to (1,1,1)
    pub fn unit() -> Self {
        Self::new(
            Vector3d::new(T::zero(), T::zero(), T::zero()),
            Vector3d::new(T::one(), T::one(), T::one()),
        )
    }

    /// Constructor with two points
    pub fn new(start: Vector3d<T>, end: Vector3d<T>) -> Self {
        Self { start, end }
    }

    /// Constructor with two points as values
    pub fn from_values(xa: T, ya: T, za: T, xb: T, yb: T, zb: T) -> Self {
        Self::new(Vector3d::new(xa, ya, za), Vector3d::new(xb, yb, zb))
    }

    /// `operator+`
    pub fn add(&self, point: &Vector3d<T>) -> Self {
        Self::new(self.start.add(point), self.end.add(point))
    }

    /// `operator+=`
    pub fn add_assign(&mut self, point: &Vector3d<T>) -> &mut Self {
        self.start.add_assign(point);
        self.end.add_assign(point);
        self
    }

    /// `operator-`
    pub fn sub(&self, point: &Vector3d<T>) -> Self {
        Self::new(self.start.sub(point), self.end.sub(point))
    }

    /// `operator-=`
    pub fn sub_assign(&mut self, point: &Vector3d<T>) -> &mut Self {
        self.start.sub_assign(point);
        self.end.sub_assign(point);
        self
    }

    /// equality operator (order-insensitive, as upstream)
    pub fn eq_line(&self, other: &Self) -> bool {
        (self.start == other.start && self.end == other.end)
            || (self.end == other.start && self.start == other.end)
    }

    /// Set this line to a new line going through the two points (values).
    pub fn set_line_values(&mut self, xa: T, ya: T, za: T, xb: T, yb: T, zb: T) {
        self.start.set(xa, ya, za);
        self.end.set(xb, yb, zb);
    }

    /// Set this line to a new line going through the two points (vectors).
    pub fn set_line(&mut self, nstart: &Vector3d<T>, nend: &Vector3d<T>) {
        self.start.set_from(nstart);
        self.end.set_from(nend);
    }

    /// Set this line to new line given as parameter.
    pub fn set_line_from(&mut self, line: &Self) {
        self.start.set_from(&line.start);
        self.end.set_from(&line.end);
    }

    /// Get length of line
    pub fn get_length(&self) -> T {
        self.start.get_distance_from(&self.end)
    }

    /// Get squared length of line
    pub fn get_length_sq(&self) -> T {
        self.start.get_distance_from_sq(&self.end)
    }

    /// Get middle of line
    pub fn get_middle(&self) -> Vector3d<T> {
        self.start.add(&self.end).div_scalar(T::one() + T::one())
    }

    /// Get vector of line
    pub fn get_vector(&self) -> Vector3d<T> {
        self.end.sub(&self.start)
    }

    /// Check if the given point is between start and end of the line.
    /// Assumes that the point is already somewhere on the line.
    pub fn is_point_between_start_and_end(&self, point: &Vector3d<T>) -> bool {
        point.is_between_points(&self.start, &self.end)
    }

    /// Get the closest point on this line to a point
    pub fn get_closest_point(&self, point: &Vector3d<T>) -> Vector3d<T> {
        let c = point.sub(&self.start);
        let mut v = self.end.sub(&self.start);
        let d = v.get_length();
        v.div_scalar_assign(d);
        let t = v.dot_product(&c);

        if t < T::zero() {
            return self.start;
        }
        if t > d {
            return self.end;
        }

        v.mul_scalar_assign(t);
        self.start.add(&v)
    }

    /// Check if the line intersects with a sphere
    /// Returns Some(distance to the first intersection point) if there is an
    /// intersection, None otherwise.
    pub fn get_intersection_with_sphere(
        &self,
        sorigin: &Vector3d<T>,
        sradius: T,
    ) -> Option<f64> {
        let q = sorigin.sub(&self.start);
        let c = q.get_length();
        let v = q.dot_product(&self.get_vector().normalize_owned());
        // upstream computes `d` in T (f32 for line3df)
        let d = sradius * sradius - (c * c - v * v);

        if d.to_f64() < 0.0 {
            return None;
        }

        Some((v - d.sqrt()).to_f64())
    }
}

impl<T: Scalar> Vector3d<T> {
    /// Owned-vector convenience wrapper around [`Vector3d::normalize`]
    /// (upstream `.normalize()` chains on a temporary).
    #[inline]
    pub fn normalize_owned(mut self) -> Self {
        self.normalize();
        self
    }
}

/// Typedef for an f32 line.
pub type Line3df = Line3d<f32>;
/// Typedef for an integer line.
pub type Line3di = Line3d<i32>;
