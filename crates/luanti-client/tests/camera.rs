// Luanti client shell — camera math tests (view/projection/frustum).
//
// SPDX-License-Identifier: LGPL-2.1-or-later
#![allow(clippy::unwrap_used, clippy::expect_used)]

use luanti_client::camera::{
    build_projection_matrix, build_view_matrix, extract_frustum_planes, ClientCamera,
};

fn mul_row_major(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for r in 0..4 {
        for c in 0..4 {
            let mut s = 0.0;
            for k in 0..4 {
                s += a[r * 4 + k] * b[k * 4 + c];
            }
            out[r * 4 + c] = s;
        }
    }
    out
}

/// Transform a world point through a row-major view*proj in the
/// row-vector convention (`clip = p · M`): component j is the dot with
/// matrix column j.
fn clip(m: &[f32; 16], p: [f32; 3]) -> [f32; 4] {
    let mut out = [0.0f32; 4];
    for j in 0..4 {
        out[j] = p[0] * m[j] + p[1] * m[4 + j] + p[2] * m[8 + j] + m[12 + j];
    }
    out
}

/// A point in front of an identity-look camera must land inside NDC
/// (|x|,|y| <= 1, 0 <= z <= 1 after the /w divide).
#[test]
fn front_point_projects_into_ndc() {
    let mut cam = ClientCamera::new(90f32.to_radians(), 1.0, 0.1, 100.0);
    cam.set_position(0.0, 0.0, 0.0);
    let (view, proj) = cam.matrices();
    let vp = mul_row_major(&view, &proj);

    let c = clip(&vp, [0.0, 0.0, 10.0]);
    let w = c[3];
    assert!(w > 0.0, "in front of the camera: w > 0");
    let ndc = [c[0] / w, c[1] / w, c[2] / w];
    assert!(ndc[0].abs() <= 1.0, "x in NDC: {ndc:?}");
    assert!(ndc[1].abs() <= 1.0, "y in NDC: {ndc:?}");
    assert!((0.0..=1.0).contains(&ndc[2]), "z in 0..1 depth range: {ndc:?}");

    // Behind the camera: w <= 0.
    let c = clip(&vp, [0.0, 0.0, -10.0]);
    assert!(c[3] <= 0.0, "behind the camera: w <= 0");
}

/// Yaw rotates the view: a point on +X becomes centered when yaw = +90°
/// (0 yaw looks along +Z; positive yaw looks toward +X).
#[test]
fn yaw_rotates_look_direction() {
    let mut cam = ClientCamera::new(90f32.to_radians(), 1.0, 0.1, 100.0);
    let dir = cam.look_direction();
    assert!((dir[2] - 1.0).abs() < 1e-6, "yaw 0 looks along +Z: {dir:?}");

    cam.set_look(std::f32::consts::FRAC_PI_2, 0.0);
    let dir = cam.look_direction();
    assert!((dir[0] - 1.0).abs() < 1e-6, "yaw +90° looks along +X: {dir:?}");

    // The view matrix agrees: transforming the point through the view
    // (row-vector convention; the camera looks down +Z_camera) must place
    // it on the camera forward axis (positive camera-space z).
    let (view, _proj) = cam.matrices();
    let v = clip(&view, [10.0, 0.0, 0.0]);
    assert!((v[2] - 10.0).abs() < 1e-4, "point along look direction sits on +Z_camera: {v:?}");
    assert!(v[0].abs() < 1e-4 && v[1].abs() < 1e-4, "centered: {v:?}");
}

/// Frustum planes of a centered camera cull a sphere behind it and keep
/// one in front; the near plane rejects spheres closer than z_near.
#[test]
fn frustum_sphere_culling() {
    let mut cam = ClientCamera::new(90f32.to_radians(), 1.0, 1.0, 100.0);
    cam.set_position(0.0, 0.0, 0.0);

    assert!(cam.is_sphere_visible([0.0, 0.0, 50.0], 1.0));
    assert!(!cam.is_sphere_visible([0.0, 0.0, -50.0], 1.0), "behind");
    // Sphere fully beyond the far plane.
    assert!(!cam.is_sphere_visible([0.0, 0.0, 150.0], 1.0), "beyond far");
    // Fully off to the side beyond the 90° half-angle.
    assert!(
        !cam.is_sphere_visible([100.0, 0.0, 1.0], 1.0),
        "outside the side planes"
    );
    // A large sphere partially in front still intersects the frustum.
    assert!(cam.is_sphere_visible([0.0, 0.0, -10.0], 15.0), "large sphere");
}

/// AABB culling agrees with the sphere tests (an axis-aligned box straddling
/// a plane is visible; one beyond far is not).
#[test]
fn frustum_box_culling() {
    let mut cam = ClientCamera::new(90f32.to_radians(), 1.0, 1.0, 100.0);
    cam.set_position(0.0, 0.0, 0.0);

    // A mapblock-sized box centered in front of the camera.
    assert!(cam.is_box_visible([8.0, 8.0, 16.0], [24.0, 24.0, 32.0]));
    // Behind the camera.
    assert!(!cam.is_box_visible([-8.0, -8.0, -32.0], [8.0, 8.0, -16.0]));
    // Straddling the near plane (part inside).
    assert!(cam.is_box_visible([-4.0, -4.0, -8.0], [4.0, 4.0, 8.0]));
    // Beyond the far plane.
    assert!(!cam.is_box_visible([80.0, 80.0, 200.0], [96.0, 96.0, 216.0]));
}

/// The projection layout: 90° vertical FOV at aspect 1 gives h = 1
/// (tan(45°) = 1) and w = 1; the depth row maps z_near → 0 and z_far → 1.
#[test]
fn projection_matrix_layout() {
    let m = build_projection_matrix(std::f32::consts::FRAC_PI_2, 1.0, 2.0, 10.0);
    assert!((m[0] - 1.0).abs() < 1e-6, "w = 1: {}", m[0]);
    assert!((m[5] + 1.0).abs() < 1e-6, "y-down clip space: {}", m[5]);

    // z/w along the view axis: z = 2 → 0, z = 10 → 1.
    let at = |z: f32| {
        // with x=y=0: clip = row2*z + row3, w = z (m[11] = 1)
        (m[10] * z + m[14]) / z
    };
    assert!((at(2.0)).abs() < 1e-5, "near maps to 0: {}", at(2.0));
    assert!((at(10.0) - 1.0).abs() < 1e-5, "far maps to 1: {}", at(10.0));
}

/// Aspect widens the horizontal FOV: aspect 2 halves w.
#[test]
fn aspect_scales_horizontal_fov() {
    let m = build_projection_matrix(std::f32::consts::FRAC_PI_2, 2.0, 0.1, 100.0);
    assert!((m[0] - 0.5).abs() < 1e-6, "w = h/aspect: {}", m[0]);
}

/// View matrix translation: camera at (10, 20, 30) places itself at the
/// camera-space origin (row-vector convention: translation in the last
/// row, rotation transposed into columns).
#[test]
fn view_matrix_translates_eye_to_origin() {
    let yaw = 0.3f32;
    let pitch = -0.1f32;
    let view = build_view_matrix([10.0, 20.0, 30.0], yaw, pitch);
    let x = 10.0 * view[0] + 20.0 * view[4] + 30.0 * view[8] + view[12];
    let y = 10.0 * view[1] + 20.0 * view[5] + 30.0 * view[9] + view[13];
    let z = 10.0 * view[2] + 20.0 * view[6] + 30.0 * view[10] + view[14];
    assert!(x.abs() < 1e-4 && y.abs() < 1e-4 && z.abs() < 1e-4, "eye at origin: {x} {y} {z}");
}

/// Extracted planes from an identity view*proj are consistent: the near
/// plane of a pure view translation sits where the camera looks.
#[test]
fn frustum_extraction_is_consistent_with_projection() {
    let mut cam = ClientCamera::new(90f32.to_radians(), 1.0, 5.0, 50.0);
    cam.set_position(0.0, 0.0, 0.0);
    let (view, proj) = cam.matrices();
    let vp = mul_row_major(&view, &proj);
    let planes = extract_frustum_planes(&vp);
    let cam_planes = cam.frustum();
    // camera-consistent extraction == the raw extraction
    for (a, b) in planes.iter().zip(cam_planes.iter()) {
        assert!((a.normal[0] - b.normal[0]).abs() < 1e-5);
        assert!((a.d - b.d).abs() < 1e-5);
    }
    // The near plane (index 4): the camera eye sits z_near behind it.
    assert!((planes[4].distance([0.0, 0.0, 0.0]) + 5.0).abs() < 1e-4,
        "eye distance to near plane: {}", planes[4].distance([0.0, 0.0, 0.0]));
    // A point at the far plane sits on the far plane (index 5).
    assert!(planes[5].distance([0.0, 0.0, 50.0]).abs() < 1e-4,
        "far plane at z=50: {}", planes[5].distance([0.0, 0.0, 50.0]));
}

/// Camera setters invalidate caches: changing FOV changes the frustum.
#[test]
fn set_fov_updates_frustum() {
    let mut cam = ClientCamera::new(90f32.to_radians(), 1.0, 0.1, 100.0);
    assert!(cam.is_sphere_visible([10.0, 0.0, 50.0], 1.0), "wide FOV keeps the near-axis point");
    cam.set_fov(10f32.to_radians());
    assert!(!cam.is_sphere_visible([10.0, 0.0, 50.0], 1.0), "narrow FOV culls it");
}

/// Pitch clamping: looking straight up/down is limited to ±90°, and the
/// yaw normalizes into 0..2π.
#[test]
fn look_angle_normalization() {
    let mut cam = ClientCamera::new(90f32.to_radians(), 1.0, 0.1, 100.0);
    cam.set_look(10.0, 2.0);
    assert!((cam.yaw() - 10.0 % (2.0 * std::f32::consts::PI)).abs() < 1e-5);
    assert!((cam.pitch() - std::f32::consts::FRAC_PI_2).abs() < 1e-5, "pitch clamped to +90°");
    cam.set_look(-1.0, -5.0);
    assert!((cam.pitch() + std::f32::consts::FRAC_PI_2).abs() < 1e-5, "pitch clamped to -90°");
    assert!(cam.yaw() >= 0.0 && cam.yaw() < 2.0 * std::f32::consts::PI);
}

/// Movement basis: forward follows yaw, right is forward rotated -90°.
#[test]
fn movement_basis_follows_yaw() {
    let mut cam = ClientCamera::new(90f32.to_radians(), 1.0, 0.1, 100.0);
    let (fwd, right) = cam.movement_basis();
    assert!((fwd[2] - 1.0).abs() < 1e-6, "forward = +Z at yaw 0");
    assert!((right[0] - 1.0).abs() < 1e-6, "right = +X at yaw 0");

    cam.set_look(std::f32::consts::FRAC_PI_2, 0.0);
    let (fwd, right) = cam.movement_basis();
    assert!((fwd[0] - 1.0).abs() < 1e-6, "forward = +X at yaw 90°");
    assert!((right[2] + 1.0).abs() < 1e-6, "right = -Z at yaw 90°");
}
