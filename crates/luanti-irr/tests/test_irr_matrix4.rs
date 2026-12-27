// SPDX-License-Identifier: LGPL-2.1-or-later
// 1:1 port of upstream `src/test/test_irr_matrix4.cpp` (Catch2 -> Rust).
//
// The upstream test draws random numbers with
// `Catch::Generators::RandomFloatingGenerator<f32>` seeded by
// `Catch::getSeed()`. Here we use a fixed-seed xorshift PRNG and repeat the
// whole random draw over several seeds, as Catch would if run on different
// machines/days.

use luanti_irr::irr_math::PI;
use luanti_irr::matrix4::{CMatrix4, Matrix4};
use luanti_irr::numeric::set_pitch_yaw_roll_rad;
use luanti_irr::vector3d::Vector3d;

fn matrix_equals(a: &Matrix4, b: &Matrix4, tolerance: f32) -> bool {
    a.equals(b, tolerance)
}

fn x() -> Vector3d<f32> {
    Vector3d::new(1.0, 0.0, 0.0)
}
fn y() -> Vector3d<f32> {
    Vector3d::new(0.0, 1.0, 0.0)
}
fn z() -> Vector3d<f32> {
    Vector3d::new(0.0, 0.0, 1.0)
}

const QUARTER_TURN: f32 = PI / 2.0;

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
        // xorshift64*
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

fn draw(gen: &mut RandomFloatingGenerator) -> f32 {
    let f = gen.get();
    gen.next();
    f
}

fn draw_v3f(gen: &mut RandomFloatingGenerator) -> Vector3d<f32> {
    Vector3d::new(draw(gen), draw(gen), draw(gen))
}

fn left_handed(f: &mut dyn FnMut(&mut Matrix4, &Vector3d<f32>)) {
    // SECTION("rotation is left-handed")
    // around the X-axis
    let mut m = Matrix4::default();
    f(&mut m, &Vector3d::new(QUARTER_TURN, 0.0, 0.0));
    assert!(m.transform_vect(&x()).equals(&x()));
    assert!(m.transform_vect(&y()).equals(&z()));
    assert!(m.transform_vect(&z()).equals(&y().neg()));

    // around the Y-axis
    let mut m = Matrix4::default();
    f(&mut m, &Vector3d::new(0.0, QUARTER_TURN, 0.0));
    assert!(m.transform_vect(&y()).equals(&y()));
    assert!(m.transform_vect(&x()).equals(&z().neg()));
    assert!(m.transform_vect(&z()).equals(&x()));

    // around the Z-axis
    let mut m = Matrix4::default();
    f(&mut m, &Vector3d::new(0.0, 0.0, QUARTER_TURN));
    assert!(m.transform_vect(&z()).equals(&z()));
    assert!(m.transform_vect(&x()).equals(&y()));
    assert!(m.transform_vect(&y()).equals(&x().neg()));
}

/// One pass of the whole test body for a given PRNG seed.
fn matrix4_test_body(seed: u64) {
    // SECTION("setPitchYawRollRad")
    // SECTION("rotation order is Y*X*Z (matrix notation)")
    {
        let rot = Vector3d::new(1.0, 2.0, 3.0);
        let mut mx = Matrix4::default();
        let mut my = Matrix4::default();
        let mut mz = Matrix4::default();
        let mut yxz = Matrix4::default();
        set_pitch_yaw_roll_rad(&mut mx, &Vector3d::new(rot.x, 0.0, 0.0));
        set_pitch_yaw_roll_rad(&mut my, &Vector3d::new(0.0, rot.y, 0.0));
        set_pitch_yaw_roll_rad(&mut mz, &Vector3d::new(0.0, 0.0, rot.z));
        set_pitch_yaw_roll_rad(&mut yxz, &rot);
        assert!(!matrix_equals(&mx.mul(&my).mul(&mz), &yxz, 0.00001));
        assert!(!matrix_equals(&mx.mul(&mz).mul(&my), &yxz, 0.00001));
        assert!(matrix_equals(&my.mul(&mx).mul(&mz), &yxz, 0.00001));
        assert!(!matrix_equals(&my.mul(&mz).mul(&mx), &yxz, 0.00001));
        assert!(!matrix_equals(&mz.mul(&mx).mul(&my), &yxz, 0.00001));
        assert!(!matrix_equals(&mz.mul(&my).mul(&mx), &yxz, 0.00001));
    }

    left_handed(&mut |m: &mut Matrix4, rot_rad: &Vector3d<f32>| {
        set_pitch_yaw_roll_rad(m, rot_rad);
    });

    // SECTION("setRotationRadians")
    // SECTION("rotation order is Z*Y*X (matrix notation)")
    {
        let rot = Vector3d::new(1.0, 2.0, 3.0);
        let mut mx = Matrix4::default();
        let mut my = Matrix4::default();
        let mut mz = Matrix4::default();
        let mut zyx = Matrix4::default();
        mx.set_rotation_radians(&Vector3d::new(rot.x, 0.0, 0.0));
        my.set_rotation_radians(&Vector3d::new(0.0, rot.y, 0.0));
        mz.set_rotation_radians(&Vector3d::new(0.0, 0.0, rot.z));
        zyx.set_rotation_radians(&rot);
        assert!(!matrix_equals(&mx.mul(&my).mul(&mz), &zyx, 0.00001));
        assert!(!matrix_equals(&mx.mul(&mz).mul(&my), &zyx, 0.00001));
        assert!(!matrix_equals(&my.mul(&mx).mul(&mz), &zyx, 0.00001));
        assert!(!matrix_equals(&my.mul(&mz).mul(&mx), &zyx, 0.00001));
        assert!(!matrix_equals(&mz.mul(&mx).mul(&my), &zyx, 0.00001));
        assert!(matrix_equals(&mz.mul(&my).mul(&mx), &zyx, 0.00001));
    }

    left_handed(&mut |m: &mut Matrix4, rot_rad: &Vector3d<f32>| {
        m.set_rotation_radians(rot_rad);
    });

    // SECTION("getScale")
    // SECTION("correctly gets the length of each row of the 3x3 submatrix")
    {
        let a = CMatrix4::from_values(
            1.0, 2.0, 3.0, 0.0, 4.0, 5.0, 6.0, 0.0, 7.0, 8.0, 9.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        );
        let scale = a.get_scale();
        let expected = Vector3d::new(
            Vector3d::new(1.0, 2.0, 3.0).get_length(),
            Vector3d::new(4.0, 5.0, 6.0).get_length(),
            Vector3d::new(7.0, 8.0, 9.0).get_length(),
        );
        assert!(scale.equals(&expected));
    }

    // SECTION("getRotationRadians")
    let test_rotation_radians = |rad: Vector3d<f32>, scale: Vector3d<f32>| {
        let mut s = Matrix4::default();
        s.set_scale(&scale);
        let mut r = Matrix4::default();
        r.set_rotation_radians(&rad);
        let rot = r.mul(&s).get_rotation_radians();
        let mut b = Matrix4::default();
        b.set_rotation_radians(&rot);
        // Decrease the precision when the angles are close to gimbal lock, as
        // that breaks the expectations of precision with Tait-Bryan angles.
        // Gimbal lock happens when pitch (the angle applied second) is 90 deg
        if ((rot.y.abs() - QUARTER_TURN).abs() < 0.01) {
            let tol = 0.001;
            assert!(matrix_equals(&r, &b, tol), "rot={:?}", rot);
        } else {
            assert!(matrix_equals(&r, &b, 0.00001), "rot={:?}", rot);
        }
    };

    // SECTION("returns a rotation equivalent to the original rotation")
    test_rotation_radians(Vector3d::new(1.0, 2.0, 3.0), Vector3d::splat(1.0));
    // Test cases at or near gimbal lock. These cases fail when using a
    // smaller tolerance.
    test_rotation_radians(Vector3d::new(1.0, QUARTER_TURN, 3.0), Vector3d::splat(10.0));
    test_rotation_radians(
        Vector3d::new(1.0, QUARTER_TURN + 0.01001, 3.0),
        Vector3d::splat(10.0),
    );
    test_rotation_radians(
        Vector3d::new(1.0, QUARTER_TURN + 0.00999, 3.0),
        Vector3d::splat(10.0),
    );
    let mut gen_angle = RandomFloatingGenerator::new(0.0, 2.0 * PI, seed);
    let mut gen_scale = RandomFloatingGenerator::new(0.1, 10.0, seed);
    for _ in 0..1000 {
        test_rotation_radians(draw_v3f(&mut gen_angle), draw_v3f(&mut gen_scale));
    }
    for i in 0..4i32 {
        for j in 0..4i32 {
            for k in 0..4i32 {
                let rad = Vector3d::new(i as f32, j as f32, k as f32).mul_scalar(PI / 4.0);
                for _ in 0..100 {
                    test_rotation_radians(rad, draw_v3f(&mut gen_scale));
                }
            }
        }
    }
}

/// Fixed seeds: the upstream test repeats with whatever seed `Catch::getSeed()`
/// returns; we run the full body over several fixed seeds instead.
const SEEDS: [u64; 5] = [1, 42, 12345, 0xC0FFEE, 987_654_321];

#[test]
fn test_matrix4() {
    for &seed in SEEDS.iter() {
        matrix4_test_body(seed);
    }
}
