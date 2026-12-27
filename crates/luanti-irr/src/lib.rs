// SPDX-License-Identifier: LGPL-2.1-or-later
//! 1:1 Rust port of the Irrlicht core math subset used by Luanti.
//!
//! Ported from upstream files in `luanti-master/irr/include/`:
//! `irrMath.h`, `vector2d.h`, `vector3d.h`, `dimension2d.h`, `position2d.h`,
//! `rect.h`, `line3d.h`, `plane3d.h`, `aabbox3d.h`, `matrix4.h`, `quaternion.h`,
//! `SColor.h`. One Rust module per upstream file; upstream names are kept in
//! snake_case. `position2d` is a synonym of `vector2d`, as upstream.
//!
//! Notes on deviations (kept minimal and documented per item):
//! - C++ templates become generic structs parameterized over a small
//!   [`irr_math::Scalar`] trait (f32, f64, i32, i64) instead of duplicating
//!   code with macros.
//! - Upstream out-parameters become `Option`/tuple return values where the
//!   result can be absent.
//! - `aabbox3d::intersect` upstream default-constructs a box whose default
//!   constructor is `= delete` (the template is never instantiated there);
//!   here the intersection bounds are computed directly instead.
//! - `irrand.h` does not exist in this upstream tree (only in older Irrlicht
//!   versions); it is not ported. Test randomness uses a fixed-seed PRNG in
//!   the integration tests, mirroring Catch2's `RandomFloatingGenerator`.

pub mod irr_math;
pub mod vector2d;
pub mod dimension2d;
pub mod rect;
pub mod vector3d;
pub mod line3d;
pub mod plane3d;
pub mod aabbox3d;
pub mod matrix4;
pub mod quaternion;
pub mod s_color;
pub mod numeric;

pub use dimension2d::Dimension2d;
pub use irr_math::*;
pub use matrix4::{CMatrix4, Matrix4, EM4CONST};
pub use numeric::{get_pitch_yaw_roll_rad, set_pitch_yaw_roll_rad};
pub use quaternion::Quaternion;
pub use rect::Rect;
pub use s_color::{SColor, SColorf, SColorHSL};
pub use vector2d::Vector2d;
pub use vector3d::Vector3d;
