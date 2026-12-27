// SPDX-License-Identifier: LGPL-2.1-or-later
// Port of upstream `irr/include/aabbox3d.h`.
//
// Deviation: upstream `intersect()` default-constructs a `aabbox3d<T> out;`
// although the default constructor is `= delete` (this member template is
// apparently never instantiated upstream). Here the intersection bounds are
// computed directly, which matches the upstream result for intersecting
// boxes.

use crate::irr_math::{Scalar, DEGTORAD64};
use crate::line3d::Line3d;
use crate::plane3d::{EIntersectionRelation3D, Plane3d};
use crate::vector3d::Vector3d;

/// Axis aligned bounding box in 3d dimensional space.
/// Has some useful methods used with occlusion culling or clipping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Aabbox3d<T> {
    /// The near edge
    pub min_edge: Vector3d<T>,
    /// The far edge
    pub max_edge: Vector3d<T>,
}

impl<T: Scalar> Aabbox3d<T> {
    /// Constructor with min edge and max edge.
    pub fn new(min: Vector3d<T>, max: Vector3d<T>) -> Self {
        Self {
            min_edge: min,
            max_edge: max,
        }
    }

    /// Constructor with only one point.
    pub fn from_point(init: Vector3d<T>) -> Self {
        Self::new(init, init)
    }

    /// Constructor with min edge and max edge as single values, not vectors.
    #[allow(clippy::too_many_arguments)]
    pub fn from_values(minx: T, miny: T, minz: T, maxx: T, maxy: T, maxz: T) -> Self {
        Self::new(
            Vector3d::new(minx, miny, minz),
            Vector3d::new(maxx, maxy, maxz),
        )
    }

    /// Resets the bounding box to a one-point box (x, y, z).
    pub fn reset_values(&mut self, x: T, y: T, z: T) {
        self.max_edge.set(x, y, z);
        self.min_edge = self.max_edge;
    }

    /// Resets the bounding box.
    pub fn reset_box(&mut self, init_value: &Self) {
        *self = *init_value;
    }

    /// Resets the bounding box to a one-point box.
    pub fn reset_point(&mut self, init_value: &Vector3d<T>) {
        self.max_edge = *init_value;
        self.min_edge = *init_value;
    }

    /// Adds a point to the bounding box
    pub fn add_internal_point(&mut self, p: &Vector3d<T>) {
        self.add_internal_point_values(p.x, p.y, p.z);
    }

    /// Adds another bounding box
    pub fn add_internal_box(&mut self, b: &Self) {
        self.add_internal_point(&b.max_edge);
        self.add_internal_point(&b.min_edge);
    }

    /// Adds a point to the bounding box (values)
    pub fn add_internal_point_values(&mut self, x: T, y: T, z: T) {
        if x > self.max_edge.x {
            self.max_edge.x = x;
        }
        if y > self.max_edge.y {
            self.max_edge.y = y;
        }
        if z > self.max_edge.z {
            self.max_edge.z = z;
        }

        if x < self.min_edge.x {
            self.min_edge.x = x;
        }
        if y < self.min_edge.y {
            self.min_edge.y = y;
        }
        if z < self.min_edge.z {
            self.min_edge.z = z;
        }
    }

    /// Get center of the bounding box
    pub fn get_center(&self) -> Vector3d<T> {
        self.min_edge.add(&self.max_edge).div_scalar(T::one() + T::one())
    }

    /// Get extent of the box (maximal distance of two points in the box)
    pub fn get_extent(&self) -> Vector3d<T> {
        self.max_edge.sub(&self.min_edge)
    }

    /// Get radius of the bounding sphere
    pub fn get_radius(&self) -> T {
        self.get_extent().get_length() / (T::one() + T::one())
    }

    /// Check if the box is empty.
    /// This means that there is no space between the min and max edge.
    pub fn is_empty(&self) -> bool {
        self.min_edge.equals(&self.max_edge)
    }

    /// Get the volume enclosed by the box in cubed units
    pub fn get_volume(&self) -> T {
        let e = self.get_extent();
        e.x * e.y * e.z
    }

    /// Get the surface area of the box in squared units
    pub fn get_area(&self) -> T {
        let e = self.get_extent();
        (T::one() + T::one()) * (e.x * e.y + e.x * e.z + e.y * e.z)
    }

    /// Stores all 8 edges of the box into an array
    pub fn get_edges(&self) -> [Vector3d<T>; 8] {
        let middle = self.get_center();
        let diag = middle.sub(&self.max_edge);

        let set = |mx: T, my: T, mz: T| Vector3d::new(mx, my, mz);

        [
            set(middle.x + diag.x, middle.y + diag.y, middle.z + diag.z),
            set(middle.x + diag.x, middle.y - diag.y, middle.z + diag.z),
            set(middle.x + diag.x, middle.y + diag.y, middle.z - diag.z),
            set(middle.x + diag.x, middle.y - diag.y, middle.z - diag.z),
            set(middle.x - diag.x, middle.y + diag.y, middle.z + diag.z),
            set(middle.x - diag.x, middle.y - diag.y, middle.z + diag.z),
            set(middle.x - diag.x, middle.y + diag.y, middle.z - diag.z),
            set(middle.x - diag.x, middle.y - diag.y, middle.z - diag.z),
        ]
    }

    /// Repairs the box.
    /// Necessary if for example MinEdge and MaxEdge are swapped.
    pub fn repair(&mut self) {
        let mut t;

        if self.min_edge.x > self.max_edge.x {
            t = self.min_edge.x;
            self.min_edge.x = self.max_edge.x;
            self.max_edge.x = t;
        }
        if self.min_edge.y > self.max_edge.y {
            t = self.min_edge.y;
            self.min_edge.y = self.max_edge.y;
            self.max_edge.y = t;
        }
        if self.min_edge.z > self.max_edge.z {
            t = self.min_edge.z;
            self.min_edge.z = self.max_edge.z;
            self.max_edge.z = t;
        }
    }

    /// Check if MaxEdge > MinEdge
    pub fn is_valid(&self) -> bool {
        !(self.min_edge.x > self.max_edge.x
            || self.min_edge.y > self.max_edge.y
            || self.min_edge.z > self.max_edge.z)
    }

    /// Calculates a new interpolated bounding box.
    /// d=0 returns other, d=1 returns this, all other values blend between
    /// the two boxes.
    pub fn get_interpolated(&self, other: &Self, d: f32) -> Self {
        let inv = 1.0f32 - d;
        Self::new(
            other
                .min_edge
                .mul_scalar(T::from_f64(inv as f64))
                .add(&self.min_edge.mul_scalar(T::from_f64(d as f64))),
            other
                .max_edge
                .mul_scalar(T::from_f64(inv as f64))
                .add(&self.max_edge.mul_scalar(T::from_f64(d as f64))),
        )
    }

    /// Determines if a point is within this box.
    /// Border is included (IS part of the box)!
    pub fn is_point_inside(&self, p: &Vector3d<T>) -> bool {
        p.x >= self.min_edge.x
            && p.x <= self.max_edge.x
            && p.y >= self.min_edge.y
            && p.y <= self.max_edge.y
            && p.z >= self.min_edge.z
            && p.z <= self.max_edge.z
    }

    /// Determines if a point is within this box and not its borders.
    /// Border is excluded (NOT part of the box)!
    pub fn is_point_total_inside(&self, p: &Vector3d<T>) -> bool {
        p.x > self.min_edge.x
            && p.x < self.max_edge.x
            && p.y > self.min_edge.y
            && p.y < self.max_edge.y
            && p.z > self.min_edge.z
            && p.z < self.max_edge.z
    }

    /// Check if this box is completely inside the 'other' box.
    pub fn is_full_inside(&self, other: &Self) -> bool {
        self.min_edge.x >= other.min_edge.x
            && self.min_edge.y >= other.min_edge.y
            && self.min_edge.z >= other.min_edge.z
            && self.max_edge.x <= other.max_edge.x
            && self.max_edge.y <= other.max_edge.y
            && self.max_edge.z <= other.max_edge.z
    }

    /// Returns the intersection of this box with another.
    pub fn intersect(&self, other: &Self) -> Self {
        Self::new(
            Vector3d::new(
                crate::irr_math::max_(self.min_edge.x, other.min_edge.x),
                crate::irr_math::max_(self.min_edge.y, other.min_edge.y),
                crate::irr_math::max_(self.min_edge.z, other.min_edge.z),
            ),
            Vector3d::new(
                crate::irr_math::min_(self.max_edge.x, other.max_edge.x),
                crate::irr_math::min_(self.max_edge.y, other.max_edge.y),
                crate::irr_math::min_(self.max_edge.z, other.max_edge.z),
            ),
        )
    }

    /// Determines if the axis-aligned box intersects with another
    /// axis-aligned box.
    pub fn intersects_with_box(&self, other: &Self) -> bool {
        self.min_edge.x <= other.max_edge.x
            && self.min_edge.y <= other.max_edge.y
            && self.min_edge.z <= other.max_edge.z
            && self.max_edge.x >= other.min_edge.x
            && self.max_edge.y >= other.min_edge.y
            && self.max_edge.z >= other.min_edge.z
    }

    /// Tests if the box intersects with a line
    pub fn intersects_with_line(&self, line: &Line3d<T>) -> bool {
        self.intersects_with_line_middle(
            &line.get_middle(),
            &line.get_vector().normalize_owned(),
            line.get_length() * T::from_f64(0.5),
        )
    }

    /// Tests if the box intersects with a line
    /// linemiddle: Center of the line. linevect: Vector of the line.
    /// halflength: Half length of the line.
    pub fn intersects_with_line_middle(
        &self,
        linemiddle: &Vector3d<T>,
        linevect: &Vector3d<T>,
        halflength: T,
    ) -> bool {
        let e = self.get_extent().mul_scalar(T::from_f64(0.5));
        let t = self.get_center().sub(linemiddle);

        let half = halflength.to_f64();
        if (t.x.to_f64()).abs() > e.x.to_f64() + half * linevect.x.to_f64().abs()
            || (t.y.to_f64()).abs() > e.y.to_f64() + half * linevect.y.to_f64().abs()
            || (t.z.to_f64()).abs() > e.z.to_f64() + half * linevect.z.to_f64().abs()
        {
            return false;
        }

        let mut r = e.y * linevect.z.abs() + e.z * linevect.y.abs();
        if (t.y * linevect.z - t.z * linevect.y).to_f64().abs() > r.to_f64() {
            return false;
        }

        r = e.x * linevect.z.abs() + e.z * linevect.x.abs();
        if (t.z * linevect.x - t.x * linevect.z).to_f64().abs() > r.to_f64() {
            return false;
        }

        r = e.x * linevect.y.abs() + e.y * linevect.x.abs();
        if (t.x * linevect.y - t.y * linevect.x).to_f64().abs() > r.to_f64() {
            return false;
        }

        true
    }

    /// Classifies a relation with a plane.
    /// Returns ISREL3D_FRONT if the box is in front of the plane,
    /// ISREL3D_BACK if the box is behind the plane, and
    /// ISREL3D_CLIPPED if it is on both sides of the plane.
    pub fn classify_plane_relation(&self, plane: &Plane3d<T>) -> EIntersectionRelation3D {
        let mut near_point = Vector3d::new(self.max_edge.x, self.max_edge.y, self.max_edge.z);
        let mut far_point = Vector3d::new(self.min_edge.x, self.min_edge.y, self.min_edge.z);

        if plane.normal.x > T::zero() {
            near_point.x = self.min_edge.x;
            far_point.x = self.max_edge.x;
        }

        if plane.normal.y > T::zero() {
            near_point.y = self.min_edge.y;
            far_point.y = self.max_edge.y;
        }

        if plane.normal.z > T::zero() {
            near_point.z = self.min_edge.z;
            far_point.z = self.max_edge.z;
        }

        if plane.normal.dot_product(&near_point).to_f64() + plane.d.to_f64() > 0.0 {
            return EIntersectionRelation3D::ISREL3D_FRONT;
        }

        if plane.normal.dot_product(&far_point).to_f64() + plane.d.to_f64() > 0.0 {
            return EIntersectionRelation3D::ISREL3D_CLIPPED;
        }

        EIntersectionRelation3D::ISREL3D_BACK
    }
}

// DEGTORAD64 is part of the irrMath.h include surface upstream; keep an
// anchor so the include parity is visible.
#[allow(unused)]
fn _unused(_: f64) -> f64 {
    DEGTORAD64
}

/// Typedef for a f32 3d bounding box.
pub type Aabbox3df = Aabbox3d<f32>;
/// Typedef for an integer 3d bounding box.
pub type Aabbox3di = Aabbox3d<i32>;
