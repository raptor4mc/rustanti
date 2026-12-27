// SPDX-License-Identifier: LGPL-2.1-or-later
// Port of upstream `irr/include/rect.h`.
// `position2d` is a synonym for `vector2d` (upstream position2d.h).

use crate::dimension2d::Dimension2d;
use crate::irr_math::Scalar;
use crate::vector2d::Vector2d;

/// Rectangle template.
/// Mostly used by 2D GUI elements and for 2D drawing methods.
/// It has 2 positions instead of position and dimension and a fast
/// method for collision detection with other rectangles and points.
///
/// Coordinates are (0,0) for top-left corner, and increasing to the right
/// and to the bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect<T> {
    /// Upper left corner
    pub upper_left_corner: Vector2d<T>,
    /// Lower right corner
    pub lower_right_corner: Vector2d<T>,
}

impl<T: Scalar> Rect<T> {
    /// Constructor with two corners (values)
    pub fn from_values(x: T, y: T, x2: T, y2: T) -> Self {
        Self {
            upper_left_corner: Vector2d::new(x, y),
            lower_right_corner: Vector2d::new(x2, y2),
        }
    }

    /// Constructor with two corners
    pub fn from_corners(upper_left: &Vector2d<T>, lower_right: &Vector2d<T>) -> Self {
        Self {
            upper_left_corner: *upper_left,
            lower_right_corner: *lower_right,
        }
    }

    /// Constructor with upper left corner and dimension
    pub fn from_pos_size<U: Scalar>(pos: &Vector2d<T>, size: &Dimension2d<U>) -> Self {
        Self {
            upper_left_corner: *pos,
            lower_right_corner: Vector2d::new(
                pos.x + T::from_f64(size.width.to_f64()),
                pos.y + T::from_f64(size.height.to_f64()),
            ),
        }
    }

    /// Constructor with upper left at 0,0 and lower right using dimension
    pub fn from_size<U: Scalar>(size: &Dimension2d<U>) -> Self {
        Self {
            upper_left_corner: Vector2d::new(T::zero(), T::zero()),
            lower_right_corner: Vector2d::new(
                T::from_f64(size.width.to_f64()),
                T::from_f64(size.height.to_f64()),
            ),
        }
    }

    /// move right by given numbers (`operator+` with a position)
    pub fn add(&self, pos: &Vector2d<T>) -> Self {
        let mut ret = *self;
        ret.add_assign(pos);
        ret
    }

    /// `operator+=` with a position
    pub fn add_assign(&mut self, pos: &Vector2d<T>) -> &mut Self {
        self.upper_left_corner.add_assign(pos);
        self.lower_right_corner.add_assign(pos);
        self
    }

    /// move left by given numbers (`operator-` with a position)
    pub fn sub(&self, pos: &Vector2d<T>) -> Self {
        let mut ret = *self;
        ret.sub_assign(pos);
        ret
    }

    /// `operator-=` with a position
    pub fn sub_assign(&mut self, pos: &Vector2d<T>) -> &mut Self {
        self.upper_left_corner.sub_assign(pos);
        self.lower_right_corner.sub_assign(pos);
        self
    }

    /// compares size of rectangles (`operator<`)
    pub fn lt(&self, other: &Self) -> bool {
        self.get_area() < other.get_area()
    }

    /// Returns size of rectangle
    pub fn get_area(&self) -> T {
        self.get_width() * self.get_height()
    }

    /// Returns if a 2d point is within this rectangle.
    pub fn is_point_inside(&self, pos: &Vector2d<T>) -> bool {
        self.upper_left_corner.x <= pos.x
            && self.upper_left_corner.y <= pos.y
            && self.lower_right_corner.x >= pos.x
            && self.lower_right_corner.y >= pos.y
    }

    /// Check if the rectangle collides with another rectangle.
    pub fn is_rect_collided(&self, other: &Self) -> bool {
        self.lower_right_corner.y > other.upper_left_corner.y
            && self.upper_left_corner.y < other.lower_right_corner.y
            && self.lower_right_corner.x > other.upper_left_corner.x
            && self.upper_left_corner.x < other.lower_right_corner.x
    }

    /// Clips this rectangle with another one.
    pub fn clip_against(&mut self, other: &Self) {
        if other.lower_right_corner.x < self.lower_right_corner.x {
            self.lower_right_corner.x = other.lower_right_corner.x;
        }
        if other.lower_right_corner.y < self.lower_right_corner.y {
            self.lower_right_corner.y = other.lower_right_corner.y;
        }

        if other.upper_left_corner.x > self.lower_right_corner.x {
            self.lower_right_corner.x = other.upper_left_corner.x;
        }
        if other.upper_left_corner.y > self.lower_right_corner.y {
            self.lower_right_corner.y = other.upper_left_corner.y;
        }

        if other.lower_right_corner.x < self.upper_left_corner.x {
            self.upper_left_corner.x = other.lower_right_corner.x;
        }
        if other.lower_right_corner.y < self.upper_left_corner.y {
            self.upper_left_corner.y = other.lower_right_corner.y;
        }

        if other.upper_left_corner.x > self.upper_left_corner.x {
            self.upper_left_corner.x = other.upper_left_corner.x;
        }
        if other.upper_left_corner.y > self.upper_left_corner.y {
            self.upper_left_corner.y = other.upper_left_corner.y;
        }
    }

    /// Moves this rectangle to fit inside another one.
    /// Returns true on success, false if not possible
    pub fn constrain_to(&mut self, other: &Self) -> bool {
        if other.get_width() < self.get_width() || other.get_height() < self.get_height() {
            return false;
        }

        let mut diff = other.lower_right_corner.x - self.lower_right_corner.x;
        if diff < T::zero() {
            self.lower_right_corner.x = self.lower_right_corner.x + diff;
            self.upper_left_corner.x = self.upper_left_corner.x + diff;
        }

        diff = other.lower_right_corner.y - self.lower_right_corner.y;
        if diff < T::zero() {
            self.lower_right_corner.y = self.lower_right_corner.y + diff;
            self.upper_left_corner.y = self.upper_left_corner.y + diff;
        }

        diff = self.upper_left_corner.x - other.upper_left_corner.x;
        if diff < T::zero() {
            self.upper_left_corner.x = self.upper_left_corner.x - diff;
            self.lower_right_corner.x = self.lower_right_corner.x - diff;
        }

        diff = self.upper_left_corner.y - other.upper_left_corner.y;
        if diff < T::zero() {
            self.upper_left_corner.y = self.upper_left_corner.y - diff;
            self.lower_right_corner.y = self.lower_right_corner.y - diff;
        }

        true
    }

    /// Get width of rectangle.
    pub fn get_width(&self) -> T {
        self.lower_right_corner.x - self.upper_left_corner.x
    }

    /// Get height of rectangle.
    pub fn get_height(&self) -> T {
        self.lower_right_corner.y - self.upper_left_corner.y
    }

    /// If the lower right corner of the rect is smaller then the upper left,
    /// the points are swapped.
    pub fn repair(&mut self) {
        if self.lower_right_corner.x < self.upper_left_corner.x {
            let t = self.lower_right_corner.x;
            self.lower_right_corner.x = self.upper_left_corner.x;
            self.upper_left_corner.x = t;
        }

        if self.lower_right_corner.y < self.upper_left_corner.y {
            let t = self.lower_right_corner.y;
            self.lower_right_corner.y = self.upper_left_corner.y;
            self.upper_left_corner.y = t;
        }
    }

    /// Returns if the rect is valid to draw.
    pub fn is_valid(&self) -> bool {
        self.lower_right_corner.x >= self.upper_left_corner.x
            && self.lower_right_corner.y >= self.upper_left_corner.y
    }

    /// Get the center of the rectangle
    pub fn get_center(&self) -> Vector2d<T> {
        Vector2d::new(
            (self.upper_left_corner.x + self.lower_right_corner.x)
                / (T::one() + T::one()),
            (self.upper_left_corner.y + self.lower_right_corner.y)
                / (T::one() + T::one()),
        )
    }

    /// Get the dimensions of the rectangle
    pub fn get_size(&self) -> Dimension2d<T> {
        Dimension2d::with(self.get_width(), self.get_height())
    }

    /// Adds a point to the rectangle (vector)
    pub fn add_internal_point(&mut self, p: &Vector2d<T>) {
        self.add_internal_point_values(p.x, p.y);
    }

    /// Adds a point to the bounding rectangle (values)
    pub fn add_internal_point_values(&mut self, x: T, y: T) {
        if x > self.lower_right_corner.x {
            self.lower_right_corner.x = x;
        }
        if y > self.lower_right_corner.y {
            self.lower_right_corner.y = y;
        }

        if x < self.upper_left_corner.x {
            self.upper_left_corner.x = x;
        }
        if y < self.upper_left_corner.y {
            self.upper_left_corner.y = y;
        }
    }
}

/// Rectangle with float values
pub type Rectf = Rect<f32>;
/// Rectangle with int values
pub type Recti = Rect<i32>;
