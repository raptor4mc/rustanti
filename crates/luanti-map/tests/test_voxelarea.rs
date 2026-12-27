//! Port of upstream unittest/test_voxelarea.cpp (1:1).
//!
//! SPDX-License-Identifier: LGPL-2.1-or-later

use luanti_map::irr_math::{V3s16, V3s32};
use luanti_map::voxel::VoxelArea;

#[test]
fn test_addarea() {
    let mut v1 = VoxelArea::new(V3s16::new(-1447, -9547, -875), V3s16::new(-147, 8854, 669));
    let v2 = VoxelArea::new(V3s16::new(-887, -8779, -5478), V3s16::new(447, 4445, 4778));

    v1.add_area(v2);
    assert_eq!(v1.min_edge, V3s16::new(-1447, -9547, -5478));
    assert_eq!(v1.max_edge, V3s16::new(447, 8854, 4778));
}

#[test]
fn test_pad() {
    let mut v1 = VoxelArea::new(V3s16::new(-1447, -9547, -875), V3s16::new(-147, 8854, 669));
    let old_extent = v1.get_extent();
    v1.pad(V3s16::new(100, 200, 300));

    assert_eq!(v1.min_edge, V3s16::new(-1547, -9747, -1175));
    assert_eq!(v1.max_edge, V3s16::new(-47, 9054, 969));
    assert!(v1.get_extent().x > old_extent.x);
    assert!(v1.get_extent().y > old_extent.y);
    assert!(v1.get_extent().z > old_extent.z);
}

#[test]
fn test_extent() {
    let v1 = VoxelArea::new(V3s16::new(-1337, -547, -789), V3s16::new(-147, 447, 669));
    assert_eq!(v1.get_extent(), V3s32::new(1191, 995, 1459));

    let v2 = VoxelArea::new(
        V3s16::new(32493, -32507, 32752),
        V3s16::new(32508, -32492, 32767),
    );
    assert_eq!(v2.get_extent(), V3s32::new(16, 16, 16));

    // side length bigger than S16_MAX
    let v3 = VoxelArea::new(V3s16::new(-20000, 12, 34), V3s16::new(20000, 12, 34));
    assert_eq!(v3.get_extent(), V3s32::new(40001, 1, 1));

    assert!(VoxelArea::default().has_empty_extent());
    assert!(VoxelArea::new(V3s16::new(2, 3, 4), V3s16::new(1, 2, 3)).has_empty_extent());
    assert!(VoxelArea::new(V3s16::new(2, 3, 4), V3s16::new(2, 2, 3)).has_empty_extent());
}

#[test]
fn test_volume() {
    let v1 = VoxelArea::new(V3s16::new(-1337, -547, -789), V3s16::new(-147, 447, 669));
    assert_eq!(v1.get_volume(), 1728980655u32);

    let v2 = VoxelArea::new(
        V3s16::new(32493, -32507, 32752),
        V3s16::new(32508, -32492, 32767),
    );
    assert_eq!(v2.get_volume(), 4096u32);

    // volume bigger than S32_MAX
    let v3 = VoxelArea::new(V3s16::new(1, 1, 1), V3s16::new(1337, 1337, 1337));
    assert_eq!(v3.get_volume(), 2389979753u32);

    assert_eq!(
        VoxelArea::new(V3s16::new(2, 3, 4), V3s16::new(1, 2, 3)).get_volume(),
        0u32
    );
    assert_eq!(
        VoxelArea::new(V3s16::new(2, 3, 4), V3s16::new(2, 2, 3)).get_volume(),
        0u32
    );
}

#[test]
fn test_contains_voxelarea() {
    let v1 = VoxelArea::new(V3s16::new(-1337, -9547, -789), V3s16::new(-147, 750, 669));
    assert!(v1.contains_area(VoxelArea::new(
        V3s16::new(-200, 10, 10),
        V3s16::new(-150, 10, 10)
    )));
    assert!(!v1.contains_area(VoxelArea::new(
        V3s16::new(-2550, 10, 10),
        V3s16::new(10, 10, 10)
    )));
    assert!(!v1.contains_area(VoxelArea::new(
        V3s16::new(-10, 10, 10),
        V3s16::new(3500, 10, 10)
    )));
    assert!(v1.contains_area(VoxelArea::new(
        V3s16::new(-800, -400, 669),
        V3s16::new(-500, 200, 669)
    )));
    assert!(!v1.contains_area(VoxelArea::new(
        V3s16::new(-800, -400, 670),
        V3s16::new(-500, 200, 670)
    )));
}

#[test]
fn test_contains_point() {
    let v1 = VoxelArea::new(V3s16::new(-1337, -9547, -789), V3s16::new(-147, 750, 669));
    assert!(v1.contains(V3s16::new(-200, 10, 10)));
    assert!(!v1.contains(V3s16::new(-10000, 10, 10)));
    assert!(!v1.contains(V3s16::new(-100, 10000, 10)));
    assert!(!v1.contains(V3s16::new(-100, 100, 10000)));
    assert!(!v1.contains(V3s16::new(-100, 100, -10000)));
    assert!(!v1.contains(V3s16::new(10000, 100, 10)));

    let v2 = VoxelArea::default();
    assert!(!v2.contains(V3s16::new(-200, 10, 10)));
    assert!(!v2.contains(V3s16::new(0, 0, 0)));
    assert!(!v2.contains(V3s16::new(1, 1, 1)));
    assert!(!v2.contains(V3s16::new(-1, -1, -1)));
}

#[test]
fn test_contains_i() {
    let v1 = VoxelArea::new(V3s16::new(-1337, -9547, -789), V3s16::new(-147, 750, 669));
    assert!(v1.contains_i(10));
    assert!(!v1.contains_i(v1.get_volume() as i32));
    assert!(v1.contains_i(v1.get_volume() as i32 - 1));
    assert!(!v1.contains_i(v1.get_volume() as i32 + 1));
    assert!(!v1.contains_i(-1));

    let v2 = VoxelArea::new(V3s16::new(10, 10, 10), V3s16::new(30, 30, 30));
    assert!(v2.contains_i(10));
    assert!(v2.contains_i(0));
    assert!(!v2.contains_i(-1));

    let v3 = VoxelArea::default();
    assert!(!v3.contains_i(0));
    assert!(!v3.contains_i(-1));
    assert!(!v3.contains_i(1));
    assert!(!v3.contains_i(2));
}

#[test]
fn test_equal() {
    let v1 = VoxelArea::new(V3s16::new(-1337, -9547, -789), V3s16::new(-147, 750, 669));
    assert_eq!(
        v1,
        VoxelArea::new(V3s16::new(-1337, -9547, -789), V3s16::new(-147, 750, 669))
    );
    assert_ne!(
        v1,
        VoxelArea::new(V3s16::new(-147, 0, 0), V3s16::new(0, 750, 669))
    );
    assert_ne!(v1, VoxelArea::new(V3s16::new(0, 0, 0), V3s16::new(0, 0, 0)));
}

#[test]
fn test_plus() {
    let v1 = VoxelArea::new(V3s16::new(-10, -10, -10), V3s16::new(100, 100, 100));
    assert_eq!(
        v1 + V3s16::new(10, 0, 0),
        VoxelArea::new(V3s16::new(0, -10, -10), V3s16::new(110, 100, 100))
    );
    assert_eq!(
        v1 + V3s16::new(10, -10, 0),
        VoxelArea::new(V3s16::new(0, -20, -10), V3s16::new(110, 90, 100))
    );
    assert_eq!(
        v1 + V3s16::new(0, 0, 35),
        VoxelArea::new(V3s16::new(-10, -10, 25), V3s16::new(100, 100, 135))
    );
}

#[test]
fn test_minor() {
    let v1 = VoxelArea::new(V3s16::new(-10, -10, -10), V3s16::new(100, 100, 100));
    assert_eq!(
        v1 - V3s16::new(10, 0, 0),
        VoxelArea::new(V3s16::new(-20, -10, -10), V3s16::new(90, 100, 100))
    );
    assert_eq!(
        v1 - V3s16::new(10, -10, 0),
        VoxelArea::new(V3s16::new(-20, 0, -10), V3s16::new(90, 110, 100))
    );
    assert_eq!(
        v1 - V3s16::new(0, 0, 35),
        VoxelArea::new(V3s16::new(-10, -10, -45), V3s16::new(100, 100, 65))
    );
}

#[test]
fn test_diff() {
    let v1 = VoxelArea::new(V3s16::new(-10, -10, -10), V3s16::new(100, 100, 100));
    let mut res: Vec<VoxelArea> = Vec::new();

    v1.diff(
        VoxelArea::new(V3s16::new(-10, -10, -10), V3s16::new(99, 100, 100)),
        &mut res,
    );
    assert_eq!(res.len(), 1);
    assert_eq!(res[0], VoxelArea::new(V3s16::new(100, -10, -10), V3s16::new(100, 100, 100)));
    res.clear();

    v1.diff(
        VoxelArea::new(V3s16::new(-10, -10, -10), V3s16::new(100, 50, 80)),
        &mut res,
    );
    assert_eq!(res.len(), 2);
    assert_eq!(res[0], VoxelArea::new(V3s16::new(-10, -10, 81), V3s16::new(100, 100, 100)));
    assert_eq!(res[1], VoxelArea::new(V3s16::new(-10, 51, -10), V3s16::new(100, 100, 80)));
    res.clear();

    // edge cases
    v1.diff(v1, &mut res);
    assert!(res.is_empty());
    v1.diff(VoxelArea::default(), &mut res);
    assert_eq!(res.len(), 1);
    assert_eq!(res[0], v1);
}

#[test]
fn test_intersect() {
    let v1 = VoxelArea::new(V3s16::new(-10, -10, -10), V3s16::new(10, 10, 10));
    let v2 = VoxelArea::new(V3s16::new(1, 2, 3), V3s16::new(4, 5, 6));
    let v3 = VoxelArea::new(V3s16::new(11, 11, 11), V3s16::new(11, 11, 11));
    let v4 = VoxelArea::new(V3s16::new(-11, -2, -10), V3s16::new(10, 2, 11));
    assert_eq!(v2.intersect(v1), v2);
    assert!(!v2.intersect(v1).has_empty_extent());
    assert_eq!(v1.intersect(v2), v2.intersect(v1));
    assert!(v1.intersect(v3).has_empty_extent());
    assert_eq!(v3.intersect(v1), v1.intersect(v3));
    assert_eq!(
        v1.intersect(v4),
        VoxelArea::new(V3s16::new(-10, -2, -10), V3s16::new(10, 2, 10))
    );

    // edge cases
    assert!(VoxelArea::default().intersect(v1).has_empty_extent());
    assert!(v1.intersect(VoxelArea::default()).has_empty_extent());
}

#[test]
fn test_index_xyz_all_pos() {
    let v1 = VoxelArea::default();
    assert_eq!(v1.index(156, 25, 236), 155);

    let v2 = VoxelArea::new(V3s16::new(-147, -9547, -875), V3s16::new(756, 8854, 669));
    assert_eq!(v2.index(156, 25, 236), 1310722495);
}

#[test]
fn test_index_xyz_x_neg() {
    let v1 = VoxelArea::default();
    assert_eq!(v1.index(-147, 25, 366), -148);

    let v2 = VoxelArea::new(V3s16::new(-147, -9547, -875), V3s16::new(756, 8854, 669));
    assert_eq!(v2.index(-147, 25, 366), -821642064);
}

#[test]
fn test_index_xyz_y_neg() {
    let v1 = VoxelArea::default();
    assert_eq!(v1.index(247, -269, 100), 246);

    let v2 = VoxelArea::new(V3s16::new(-147, -9547, -875), V3s16::new(756, 8854, 669));
    assert_eq!(v2.index(247, -269, 100), -951958678);
}

#[test]
fn test_index_xyz_z_neg() {
    let v1 = VoxelArea::default();
    assert_eq!(v1.index(244, 336, -887), 243);

    let v2 = VoxelArea::new(V3s16::new(-147, -9547, -875), V3s16::new(756, 8854, 669));
    assert_eq!(v2.index(244, 336, -887), -190690273);
}

#[test]
fn test_index_xyz_xy_neg() {
    let v1 = VoxelArea::default();
    assert_eq!(v1.index(-365, -47, 6978), -366);

    let v2 = VoxelArea::new(V3s16::new(-147, -9547, -875), V3s16::new(756, 8854, 669));
    assert_eq!(v2.index(-365, -47, 6978), 1797427926);
}

#[test]
fn test_index_xyz_yz_neg() {
    let v1 = VoxelArea::default();
    assert_eq!(v1.index(66, -58, -789), 65);

    let v2 = VoxelArea::new(V3s16::new(-147, -9547, -875), V3s16::new(756, 8854, 669));
    assert_eq!(v2.index(66, -58, -789), 1439223357);
}

#[test]
fn test_index_xyz_xz_neg() {
    let v1 = VoxelArea::default();
    assert_eq!(v1.index(-36, 589, -992), -37);

    let v2 = VoxelArea::new(V3s16::new(-147, -9547, -875), V3s16::new(756, 8854, 669));
    assert_eq!(v2.index(-36, 589, -992), -1937179681);
}

#[test]
fn test_index_xyz_all_neg() {
    let v1 = VoxelArea::default();
    assert_eq!(v1.index(-88, -99, -1474), -89);

    let v2 = VoxelArea::new(V3s16::new(-147, -9547, -875), V3s16::new(756, 8854, 669));
    assert_eq!(v2.index(-88, -99, -1474), -1366133749);
}

#[test]
fn test_index_v3s16_all_pos() {
    let v1 = VoxelArea::default();
    assert_eq!(v1.index_p(V3s16::new(156, 25, 236)), 155);

    let v2 = VoxelArea::new(V3s16::new(-147, -9547, -875), V3s16::new(756, 8854, 669));
    assert_eq!(v2.index_p(V3s16::new(156, 25, 236)), 1310722495);
}

#[test]
fn test_index_v3s16_x_neg() {
    let v1 = VoxelArea::default();
    assert_eq!(v1.index_p(V3s16::new(-147, 25, 366)), -148);

    let v2 = VoxelArea::new(V3s16::new(-147, -9547, -875), V3s16::new(756, 8854, 669));
    assert_eq!(v2.index_p(V3s16::new(-147, 25, 366)), -821642064);
}

#[test]
fn test_index_v3s16_y_neg() {
    let v1 = VoxelArea::default();
    assert_eq!(v1.index_p(V3s16::new(247, -269, 100)), 246);

    let v2 = VoxelArea::new(V3s16::new(-147, -9547, -875), V3s16::new(756, 8854, 669));
    assert_eq!(v2.index_p(V3s16::new(247, -269, 100)), -951958678);
}

#[test]
fn test_index_v3s16_z_neg() {
    let v1 = VoxelArea::default();
    assert_eq!(v1.index_p(V3s16::new(244, 336, -887)), 243);

    let v2 = VoxelArea::new(V3s16::new(-147, -9547, -875), V3s16::new(756, 8854, 669));
    assert_eq!(v2.index_p(V3s16::new(244, 336, -887)), -190690273);
}

#[test]
fn test_index_v3s16_xy_neg() {
    let v1 = VoxelArea::default();
    assert_eq!(v1.index_p(V3s16::new(-365, -47, 6978)), -366);

    let v2 = VoxelArea::new(V3s16::new(-147, -9547, -875), V3s16::new(756, 8854, 669));
    assert_eq!(v2.index_p(V3s16::new(-365, -47, 6978)), 1797427926);
}

#[test]
fn test_index_v3s16_yz_neg() {
    let v1 = VoxelArea::default();
    assert_eq!(v1.index_p(V3s16::new(66, -58, -789)), 65);

    let v2 = VoxelArea::new(V3s16::new(-147, -9547, -875), V3s16::new(756, 8854, 669));
    assert_eq!(v2.index_p(V3s16::new(66, -58, -789)), 1439223357);
}

#[test]
fn test_index_v3s16_xz_neg() {
    let v1 = VoxelArea::default();
    assert_eq!(v1.index_p(V3s16::new(-36, 589, -992)), -37);

    let v2 = VoxelArea::new(V3s16::new(-147, -9547, -875), V3s16::new(756, 8854, 669));
    assert_eq!(v2.index_p(V3s16::new(-36, 589, -992)), -1937179681);
}

#[test]
fn test_index_v3s16_all_neg() {
    let v1 = VoxelArea::default();
    assert_eq!(v1.index_p(V3s16::new(-88, -99, -1474)), -89);

    let v2 = VoxelArea::new(V3s16::new(-147, -9547, -875), V3s16::new(756, 8854, 669));
    assert_eq!(v2.index_p(V3s16::new(-88, -99, -1474)), -1366133749);
}

#[test]
fn test_add_x() {
    let extent = V3s32::new(0, 0, 0);
    let mut i: u32 = 4;
    VoxelArea::add_x(extent, &mut i, 8);
    assert_eq!(i, 12u32);
}

#[test]
fn test_add_y() {
    let extent = V3s32::new(740, 16, 87);
    let mut i: u32 = 8;
    VoxelArea::add_y(extent, &mut i, 88);
    assert_eq!(i, 65128u32);
}

#[test]
fn test_add_z() {
    let extent = V3s32::new(114, 80, 256);
    let mut i: u32 = 4;
    VoxelArea::add_z(extent, &mut i, 8);
    assert_eq!(i, 72964u32);
}

#[test]
fn test_add_p() {
    let extent = V3s32::new(33, 14, 742);
    let a = V3s16::new(15, 12, 369);
    let mut i: u32 = 4;
    VoxelArea::add_p(extent, &mut i, a);
    assert_eq!(i, 170893u32);
}
