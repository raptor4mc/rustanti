// SPDX-License-Identifier: LGPL-2.1-or-later
// Port of upstream `irr/include/plane3d.h`.
//
// Kept quirk: `setPlane(point1, point2, point3)` normalizes the normal (the
// class docs say it won't, but the three-point setter does — and
// matrix4::transformPlane relies on it).

use crate::irr_math::{Scalar, ROUNDING_ERROR_F32, ROUNDING_ERROR_F64, RADTODEG64};
use crate::vector3d::Vector3d;

/// Enumeration for intersection relations of 3d objects
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(non_camel_case_types)]
pub enum EIntersectionRelation3D {
    ISREL3D_FRONT = 0,
    ISREL3D_BACK,
    ISREL3D_PLANAR,
    ISREL3D_SPANNING,
    ISREL3D_CLIPPED,
}

/// Template plane class with some intersection testing methods.
/// It has to be ensured, that the normal is always normalized. The
/// constructors and setters of this class will not ensure this automatically
/// (with the exception of the three-point setter, see above).
#[derive(Debug, Clone, Copy)]
pub struct Plane3d<T> {
    /// Normal vector of the plane.
    pub normal: Vector3d<T>,
    /// Distance from origin.
    pub d: T,
}

impl<T: Scalar + std::ops::Neg<Output = T>> Default for Plane3d<T> {
    fn default() -> Self {
        // plane3d(): Normal(0, 1, 0), recalculateD((0,0,0))
        let mut p = Plane3d {
            normal: Vector3d::new(T::zero(), T::one(), T::zero()),
            d: T::zero(),
        };
        p.recalculate_d(&Vector3d::new(T::zero(), T::zero(), T::zero()));
        p
    }
}

impl<T: Scalar> PartialEq for Plane3d<T> {
    /// `operator==`: `equals(D, other.D) && Normal == other.Normal`
    fn eq(&self, other: &Self) -> bool {
        let is_f32 = std::mem::size_of::<T>() == 4 && T::IS_FLOAT;
        let tol = if is_f32 {
            ROUNDING_ERROR_F32 as f64
        } else {
            ROUNDING_ERROR_F64
        };
        (self.d.to_f64() - other.d.to_f64()).abs() <= tol && self.normal == other.normal
    }
}

impl<T: Scalar + std::ops::Neg<Output = T>> Plane3d<T> {
    /// plane3d(MPoint, Normal)
    pub fn new(mpoint: &Vector3d<T>, normal: Vector3d<T>) -> Self {
        let mut p = Plane3d {
            normal,
            d: T::zero(),
        };
        p.recalculate_d(mpoint);
        p
    }

    /// plane3d(px, py, pz, nx, ny, nz)
    pub fn from_values(px: T, py: T, pz: T, nx: T, ny: T, nz: T) -> Self {
        Self::new(
            &Vector3d::new(px, py, pz),
            Vector3d::new(nx, ny, nz),
        )
    }

    /// plane3d(point1, point2, point3) — calls setPlane(point1, point2, point3)
    pub fn from_points(point1: &Vector3d<T>, point2: &Vector3d<T>, point3: &Vector3d<T>) -> Self {
        let mut p = Plane3d {
            normal: Vector3d::new(T::zero(), T::zero(), T::zero()),
            d: T::zero(),
        };
        p.set_plane_three_points(point1, point2, point3);
        p
    }

    /// plane3d(normal, d)
    pub fn from_normal_d(normal: Vector3d<T>, d: T) -> Self {
        Plane3d { normal, d }
    }

    /// setPlane(point, nvector)
    pub fn set_plane(&mut self, point: &Vector3d<T>, nvector: &Vector3d<T>) {
        self.normal = *nvector;
        self.recalculate_d(point);
    }

    /// setPlane(nvect, d)
    pub fn set_plane_nd(&mut self, nvect: &Vector3d<T>, d: T) {
        self.normal = *nvect;
        self.d = d;
    }

    /// setPlane(point1, point2, point3)
    /// creates the plane from 3 memberpoints
    /// note: this normalizes the normal (upstream quirk).
    pub fn set_plane_three_points(
        &mut self,
        point1: &Vector3d<T>,
        point2: &Vector3d<T>,
        point3: &Vector3d<T>,
    ) {
        let p2p1 = point2.sub(point1);
        let p3p1 = point3.sub(point1);
        self.normal = p2p1.cross_product(&p3p1);
        self.normal.normalize();

        self.recalculate_d(point1);
    }

    /// Get an intersection with a 3d line.
    /// Returns Some(intersection point) if there was one, None if not.
    pub fn get_intersection_with_line(
        &self,
        line_point: &Vector3d<T>,
        line_vect: &Vector3d<T>,
    ) -> Option<Vector3d<T>> {
        let t2 = self.normal.dot_product(line_vect);

        if t2 == T::zero() {
            return None;
        }

        let t = -(self.normal.dot_product(line_point).to_f64() + self.d.to_f64())
            / t2.to_f64();
        let scaled = line_vect.mul_scalar(T::from_f64(t));
        let out = line_point.add(&scaled);
        Some(out)
    }

    /// Get percentage of line between two points where an intersection with
    /// this plane happens. Only useful if known that there is an intersection.
    pub fn get_known_intersection_with_line(
        &self,
        line_point1: &Vector3d<T>,
        line_point2: &Vector3d<T>,
    ) -> f32 {
        let vect = line_point2.sub(line_point1);
        let t2 = self.normal.dot_product(&vect).to_f64() as f32;
        -((self.normal.dot_product(line_point1).to_f64() + self.d.to_f64()) / t2 as f64) as f32
    }

    /// Get an intersection with a 3d line, limited between two 3d points.
    pub fn get_intersection_with_limited_line(
        &self,
        line_point1: &Vector3d<T>,
        line_point2: &Vector3d<T>,
    ) -> Option<Vector3d<T>> {
        let vect = line_point2.sub(line_point1);
        self.get_intersection_with_line(line_point1, &vect)
            .filter(|out| out.is_between_points(line_point1, line_point2))
    }

    /// Classifies the relation of a point to this plane.
    pub fn classify_point_relation(&self, point: &Vector3d<T>) -> EIntersectionRelation3D {
        let d = self.normal.dot_product(point).to_f64() + self.d.to_f64();

        if d < -(ROUNDING_ERROR_F32 as f64) {
            return EIntersectionRelation3D::ISREL3D_BACK;
        }

        if d > ROUNDING_ERROR_F32 as f64 {
            return EIntersectionRelation3D::ISREL3D_FRONT;
        }

        EIntersectionRelation3D::ISREL3D_PLANAR
    }

    /// Recalculates the distance from origin by applying a new member point
    /// to the plane.
    pub fn recalculate_d(&mut self, mpoint: &Vector3d<T>) {
        self.d = -mpoint.dot_product(&self.normal);
    }

    /// Gets a member point of the plane.
    pub fn get_member_point(&self) -> Vector3d<T> {
        self.normal.mul_scalar(-self.d)
    }

    /// Tests if there is an intersection with the other plane
    pub fn exists_intersection(&self, other: &Self) -> bool {
        let cross = other.normal.cross_product(&self.normal);
        cross.get_length().to_f64() > ROUNDING_ERROR_F32 as f64
    }

    /// Intersects this plane with another.
    /// Returns Some((outLinePoint, outLineVect)) if there is an intersection,
    /// None if not.
    pub fn get_intersection_with_plane(&self, other: &Self) -> Option<(Vector3d<T>, Vector3d<T>)> {
        let fn00 = self.normal.get_length().to_f64();
        let fn01 = self.normal.dot_product(&other.normal).to_f64();
        let fn11 = other.normal.get_length().to_f64();
        let det = fn00 * fn11 - fn01 * fn01;

        if det.abs() < ROUNDING_ERROR_F64 {
            return None;
        }

        let invdet = 1.0 / det;
        let fc0 = (fn11 * -self.d.to_f64() + fn01 * other.d.to_f64()) * invdet;
        let fc1 = (fn00 * -other.d.to_f64() + fn01 * self.d.to_f64()) * invdet;

        let out_line_vect = self.normal.cross_product(&other.normal);
        let a = self.normal.mul_scalar(T::from_f64(fc0));
        let b = other.normal.mul_scalar(T::from_f64(fc1));
        let out_line_point = a.add(&b);
        Some((out_line_point, out_line_vect))
    }

    /// Get the intersection point with two other planes if there is one.
    pub fn get_intersection_with_planes(
        &self,
        o1: &Self,
        o2: &Self,
    ) -> Option<Vector3d<T>> {
        if let Some((line_point, line_vect)) = self.get_intersection_with_plane(o1) {
            return o2.get_intersection_with_line(&line_point, &line_vect);
        }
        None
    }

    /// Test if the triangle would be front or backfacing from any point.
    /// Note that this only works if the normal is Normalized.
    pub fn is_front_facing(&self, look_direction: &Vector3d<T>) -> bool {
        // upstream: F32_LOWER_EQUAL_0(d)
        self.normal.dot_product(look_direction).to_f64() as f32 <= 0.0
    }

    /// Get the distance to a point.
    /// Note that this only works if the normal is normalized.
    pub fn get_distance_to(&self, point: &Vector3d<T>) -> T {
        point.dot_product(&self.normal) + self.d
    }
}

// Silence unused-import lint for RADTODEG64 (kept for parity with the header
// include set); upstream plane3d.h pulls in irrMath.h wholesale.
#[allow(unused)]
fn _unused(_: f64) -> f64 {
    RADTODEG64
}

/// Typedef for a f32 3d plane.
pub type Plane3df = Plane3d<f32>;
/// Typedef for an integer 3d plane.
pub type Plane3di = Plane3d<i32>;
