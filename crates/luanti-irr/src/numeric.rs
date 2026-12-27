// SPDX-License-Identifier: LGPL-2.1-or-later
// Port of the matrix rotation helpers from upstream `src/util/numeric.{h,cpp}`
// (`setPitchYawRollRad`, `getPitchYawRollRad`). They live here (rather than
// in matrix4.rs) because upstream keeps them out of Irrlicht as well; the
// test `test_irr_matrix4.cpp` exercises them as "conceptually a matrix4
// method".

use crate::matrix4::Matrix4;
use crate::vector3d::Vector3d;

/// @note Uses (extrinsic) Z-X-Y rotation order, left-handed rotation
/// @note This is not consistent with matrix4::setRotationRadians
pub fn set_pitch_yaw_roll_rad(m: &mut Matrix4, rot: &Vector3d<f32>) {
    let a1 = rot.z as f64;
    let a2 = rot.x as f64;
    let a3 = rot.y as f64;
    let c1 = a1.cos();
    let s1 = a1.sin();
    let c2 = a2.cos();
    let s2 = a2.sin();
    let c3 = a3.cos();
    let s3 = a3.sin();

    let mm = m.pointer_mut();

    mm[0] = (s1 * s2 * s3 + c1 * c3) as f32;
    mm[1] = (s1 * c2) as f32;
    mm[2] = (s1 * s2 * c3 - c1 * s3) as f32;

    mm[4] = (c1 * s2 * s3 - s1 * c3) as f32;
    mm[5] = (c1 * c2) as f32;
    mm[6] = (c1 * s2 * c3 + s1 * s3) as f32;

    mm[8] = (c2 * s3) as f32;
    mm[9] = (-s2) as f32;
    mm[10] = (c2 * c3) as f32;
}

/// `setPitchYawRoll(m, rot)`: degrees variant
pub fn set_pitch_yaw_roll(m: &mut Matrix4, rot: &Vector3d<f32>) {
    set_pitch_yaw_roll_rad(
        m,
        &Vector3d::new(
            rot.x * crate::irr_math::DEGTORAD,
            rot.y * crate::irr_math::DEGTORAD,
            rot.z * crate::irr_math::DEGTORAD,
        ),
    );
}

pub fn get_pitch_yaw_roll_rad(m: &Matrix4) -> Vector3d<f32> {
    let mm = m.pointer();

    let a1 = mm[1].atan2(mm[5]);
    let c2 = ((mm[10] as f64) * (mm[10] as f64) + (mm[8] as f64) * (mm[8] as f64)).sqrt() as f32;
    let a2 = (-mm[9]).atan2(c2);
    let c1 = a1.cos();
    let s1 = a1.sin();
    let a3 = (s1 * mm[6] - c1 * mm[2]).atan2(c1 * mm[0] - s1 * mm[4]);

    Vector3d::new(a2, a3, a1)
}

/// `getPitchYawRoll(m)`: degrees variant
pub fn get_pitch_yaw_roll(m: &Matrix4) -> Vector3d<f32> {
    let r = get_pitch_yaw_roll_rad(m);
    Vector3d::new(
        r.x * crate::irr_math::RADTODEG,
        r.y * crate::irr_math::RADTODEG,
        r.z * crate::irr_math::RADTODEG,
    )
}
