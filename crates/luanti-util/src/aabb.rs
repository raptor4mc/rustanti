// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
//
// Port of upstream aabb3f (core::aabbox3d<f32>).

use crate::vector::V3f;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb3f {
    pub min_edge: V3f,
    pub max_edge: V3f,
}

impl Aabb3f {
    pub fn new(min_edge: V3f, max_edge: V3f) -> Self {
        Aabb3f { min_edge, max_edge }
    }

    pub fn reset(&mut self, x: f32, y: f32, z: f32) {
        self.min_edge = V3f::new(x, y, z);
        self.max_edge = V3f::new(x, y, z);
    }

    pub fn add_internal_point(&mut self, x: f32, y: f32, z: f32) {
        if x < self.min_edge.x {
            self.min_edge.x = x;
        }
        if y < self.min_edge.y {
            self.min_edge.y = y;
        }
        if z < self.min_edge.z {
            self.min_edge.z = z;
        }
        if x > self.max_edge.x {
            self.max_edge.x = x;
        }
        if y > self.max_edge.y {
            self.max_edge.y = y;
        }
        if z > self.max_edge.z {
            self.max_edge.z = z;
        }
    }

    pub fn add_point(&mut self, p: V3f) {
        self.add_internal_point(p.x, p.y, p.z);
    }
}
