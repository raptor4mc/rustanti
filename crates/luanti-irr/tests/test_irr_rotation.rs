// SPDX-License-Identifier: LGPL-2.1-or-later
// 1:1 port of upstream `src/test/test_irr_rotation.cpp` (Catch2 -> Rust).
//
// The upstream test draws random numbers with
// `Catch::Generators::RandomFloatingGenerator<f32>` seeded by
// `Catch::getSeed()`. Here we use a fixed-seed xorshift PRNG and repeat the
// whole random draw over several seeds.

use luanti_irr::irr_math::PI;
use luanti_irr::matrix4::Matrix4;
use luanti_irr::quaternion::Quaternion;
use luanti_irr::vector2d::Vector2d;
use luanti_irr::vector3d::Vector3d;

// Despite the internal usage of doubles, matrix4::setRotationRadians
// simply incurs component-wise errors of the order 1e-3.
const TOLERANCE: f32 = 1e-2;

fn matrix_equals(mat: &Matrix4, mat2: &Matrix4) -> bool {
    mat.equals(mat2, TOLERANCE)
}

fn euler_angles_equiv(rad: Vector3d<f32>, rad2: Vector3d<f32>) -> bool {
    let mut mat = Matrix4::default();
    let mut mat2 = Matrix4::default();
    mat.set_rotation_radians(&rad);
    mat2.set_rotation_radians(&rad2);
    matrix_equals(&mat, &mat2)
}

/// Fixed-seed xorshift64* PRNG; uniform f32 in [lo, hi) like
/// `Catch::Generators::RandomFloatingGenerator<f32>`.
struct RandomFloatingGenerator {
    state: u64,
    lo: f32,
    hi: f32,
    ready: bool,
    current: f32,
}

impl RandomFloatingGenerator {
    fn new(lo: f32, hi: f32, seed: u64) -> Self {
        let mut g = RandomFloatingGenerator {
            state: seed | 1,
            lo,
            hi,
            ready: false,
            current: 0.0,
        };
        g.fill();
        g
    }
    fn fill(&mut self) {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        let frac = ((x.wrapping_mul(0x2545_F491_4F6C_DD1D)) >> 40) as f32 / (1u64 << 24) as f32;
        self.current = self.lo + (self.hi - self.lo) * frac;
        self.ready = true;
    }
    fn get(&mut self) -> f32 {
        if !self.ready {
            self.fill();
        }
        self.current
    }
    fn next(&mut self) {
        self.ready = false;
    }
}

fn random_angle(gen: &mut RandomFloatingGenerator) -> f32 {
    let f = gen.get();
    gen.next();
    f
}

fn test_euler_angles_rad(seed: u64, test_euler_radians: &mut dyn FnMut(Vector3d<f32>)) {
    let mut gen = RandomFloatingGenerator::new(0.0, 2.0 * PI, seed);
    for _ in 0..1000 {
        test_euler_radians(Vector3d::new(
            random_angle(&mut gen),
            random_angle(&mut gen),
            random_angle(&mut gen),
        ));
    }
    for i in 0..4i32 {
        for j in 0..4i32 {
            for k in 0..4i32 {
                let rad = Vector3d::new(i as f32, j as f32, k as f32).mul_scalar(PI / 4.0);
                test_euler_radians(rad);
                // Test very slightly nudged, "almost-perfect" rotations to make sure
                // that the conversions are relatively stable at extremal points
                for _ in 0..10 {
                    let jitter = Vector3d::new(
                        random_angle(&mut gen),
                        random_angle(&mut gen),
                        random_angle(&mut gen),
                    )
                    .mul_scalar(0.001);
                    test_euler_radians(rad.add(&jitter));
                }
            }
        }
    }
}

/// One pass of the whole test body for a given PRNG seed.
fn rotations_test_body(seed: u64) {
    // SECTION("euler-to-quaternion conversion")
    test_euler_angles_rad(seed, &mut |rad| {
        let mut rot = Matrix4::default();
        rot.set_rotation_radians(&rad);
        let q = Quaternion::euler_xyz_v3(&rad);
        let rot_quat = q.get_matrix();
        // Check equivalence of the rotations via matrices
        assert!(
            matrix_equals(&rot, &rot_quat),
            "euler-to-quaternion rad={:?}",
            rad
        );
    });

    // Now that we've already tested the conversion to quaternions,
    // this essentially primarily tests the quaternion to euler conversion
    // SECTION("quaternion-euler roundtrip")
    test_euler_angles_rad(seed, &mut |rad| {
        let q = Quaternion::euler_xyz_v3(&rad);
        let rad2 = q.to_euler_xyz();
        assert!(
            euler_angles_equiv(rad, rad2),
            "quaternion-euler roundtrip rad={:?} rad2={:?}",
            rad,
            rad2
        );
    });

    // SECTION("matrix-quaternion roundtrip")
    test_euler_angles_rad(seed, &mut |rad| {
        let mut mat = Matrix4::default();
        mat.set_rotation_radians(&rad);
        let q = Quaternion::from_matrix(&mat);
        let mut mat2 = Matrix4::default();
        q.get_matrix_into(&mut mat2, &Vector3d::new(0.0, 0.0, 0.0));
        assert!(
            matrix_equals(&mat, &mat2),
            "matrix-quaternion roundtrip rad={:?}",
            rad
        );
    });

    // SECTION("matrix-euler roundtrip")
    test_euler_angles_rad(seed, &mut |rad| {
        let mut mat = Matrix4::default();
        let mut mat2 = Matrix4::default();
        mat.set_rotation_radians(&rad);
        let rad2 = mat.get_rotation_radians();
        mat2.set_rotation_radians(&rad2);
        assert!(
            matrix_equals(&mat, &mat2),
            "matrix-euler roundtrip rad={:?} rad2={:?}",
            rad,
            rad2
        );
    });

    // These euler angles all produce rotations close to 180 degrees, whose matrix
    // trace is near -1. Converting such a matrix back to a quaternion used to take a
    // numerically unstable branch (dividing by a scale close to zero) that,
    // depending on rounding, could return a badly wrong rotation.
    // SECTION("matrix-quaternion roundtrip near 180 degrees")
    let near_half_turn = [
        Vector3d::new(PI, 0.0, 0.0), // exactly 180 degrees about X
        Vector3d::new(2.82365, 1.59297, 5.97210),
        Vector3d::new(2.50468, 3.80537, 0.22627),
        Vector3d::new(6.12445, 3.48952, 3.99157),
        Vector3d::new(3.63448, 4.57395, 5.85211),
        Vector3d::new(3.28258, 4.72149, 6.14091),
    ];
    for rad in near_half_turn.iter() {
        let mut mat = Matrix4::default();
        mat.set_rotation_radians(rad);
        let q = Quaternion::from_matrix(&mat);
        let mat2 = q.get_matrix();
        assert!(
            matrix_equals(&mat, &mat2),
            "near 180 degrees rad={:?}",
            rad
        );
    }
}

/// Fixed seeds: the upstream test repeats with whatever seed `Catch::getSeed()`
/// returns; we run the full body over several fixed seeds instead.
const SEEDS: [u64; 5] = [1, 42, 12345, 0xC0FFEE, 987_654_321];

#[test]
fn test_rotations() {
    for &seed in SEEDS.iter() {
        rotations_test_body(seed);
    }
}

// TEST_CASE("integer vectors are rotated with rounding instead of truncation", "[irr]")
#[test]
fn test_integer_vectors_rotated_with_rounding() {
    // Rotating integer vectors must not rely on sin()/cos() returning exactly
    // 1 or 0 at multiples of 90 degrees: a result just below 1 would truncate
    // to 0. Use 45 degrees, where truncation and rounding differ for sure.
    // SECTION("vector3d")
    {
        let origin = Vector3d::new(0, 0, 0);
        let mut v = Vector3d::new(1i16, 0, 0);
        v.rotate_xz_by(45.0, &origin);
        assert_eq!(v, Vector3d::new(1i16, 0, 1));
        v = Vector3d::new(-1i16, 0, 0);
        v.rotate_xz_by(45.0, &origin);
        assert_eq!(v, Vector3d::new(-1i16, 0, -1));

        v = Vector3d::new(1i16, 0, 0);
        v.rotate_xy_by(45.0, &origin);
        assert_eq!(v, Vector3d::new(1i16, 1, 0));

        v = Vector3d::new(0i16, 1, 0);
        v.rotate_yz_by(45.0, &origin);
        assert_eq!(v, Vector3d::new(0i16, 1, 1));

        let mut deg = -360i32;
        while deg <= 360 {
            v = Vector3d::new(3i16, 5, 7);
            v.rotate_yz_by(deg as f64, &origin);
            assert_eq!(v.get_length_sq(), 9 + 25 + 49);
            assert_eq!(v.x, 3);

            v = Vector3d::new(3i16, 5, 7);
            v.rotate_xz_by(deg as f64, &origin);
            assert_eq!(v.get_length_sq(), 9 + 25 + 49);
            assert_eq!(v.y, 5);

            v = Vector3d::new(3i16, 5, 7);
            v.rotate_xy_by(deg as f64, &origin);
            assert_eq!(v.get_length_sq(), 9 + 25 + 49);
            assert_eq!(v.z, 7);

            deg += 90;
        }
    }

    // SECTION("vector2d")
    {
        let origin = Vector2d::new(0i32, 0);
        let mut v = Vector2d::new(1i32, 0);
        v.rotate_by(45.0, &origin);
        assert_eq!(v, Vector2d::new(1i32, 1));
        v = Vector2d::new(-1i32, 0);
        v.rotate_by(45.0, &origin);
        assert_eq!(v, Vector2d::new(-1i32, -1));
    }
}
