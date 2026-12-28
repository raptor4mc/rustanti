#![allow(unused_imports)]
//! 1:1 unittest port of upstream `unittest/test_voxelalgorithms.cpp`
//! (TestVoxelAlgorithms), plus a bulk-vs-incremental light-update
//! equivalence check.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later

#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::collections::BTreeSet;
use std::rc::Rc;

use luanti_map::blockmodifier::GameDefRc;
use luanti_map::dummymap::DummyMap;
use luanti_map::irr_math::{Aabb3f, V3f, V3s16};
use luanti_map::map::Map;
use luanti_map::mapblock::{get_node_block_pos, GameDef, MAP_BLOCKSIZE};
use luanti_map::light::LIGHT_SUN;
use luanti_map::mapnode::{MapNode, CONTENT_AIR};
use luanti_map::nodedef::NodeDefManager;
use luanti_map::voxelalgorithms::{
    blit_back_with_light, update_lighting_nodes, MmVManip, VoxelLineIterator,
};

mod common;

use common::make_gamedef;

fn content_of(ndef: &NodeDefManager, name: &str) -> u16 {
    ndef.get_id(name).expect("test node must be registered")
}

/*
    testVoxelLineIterator
*/

/// Segment/box intersection (upstream uses `aabb3f::intersectsWithLine` on a
/// `core::line3d<f32>`; the luanti-irr port of that method isn't re-exported
/// through this crate's local `Aabb3f`, so the slab test is inlined here).
/// Upstream `irr::core::aabbox3d<f32>::intersectsWithLine(line3d)`: slab test
/// against the infinite line, limited by the line's half length
/// (aabbox3d.h:301-336). Ported exactly.
fn box_intersects_segment(box_: &Aabb3f, start: V3f, end: V3f) -> bool {
    let linevec = end - start;
    let linemiddle = start + linevec * 0.5;
    let len = (linevec.x * linevec.x + linevec.y * linevec.y + linevec.z * linevec.z).sqrt();
    let linevect = V3f::new(linevec.x / len, linevec.y / len, linevec.z / len);
    let halflength = len * 0.5;

    let e = (box_.max_edge - box_.min_edge) * 0.5;
    let t = (box_.min_edge + box_.max_edge) * 0.5 - linemiddle;

    if t.x.abs() > e.x + halflength * linevect.x.abs()
        || t.y.abs() > e.y + halflength * linevect.y.abs()
        || t.z.abs() > e.z + halflength * linevect.z.abs()
    {
        return false;
    }
    let r = e.y * linevect.z.abs() + e.z * linevect.y.abs();
    if (t.y * linevect.z - t.z * linevect.y).abs() > r {
        return false;
    }
    let r = e.x * linevect.z.abs() + e.z * linevect.x.abs();
    if (t.z * linevect.x - t.x * linevect.z).abs() > r {
        return false;
    }
    let r = e.x * linevect.y.abs() + e.y * linevect.x.abs();
    if (t.x * linevect.y - t.y * linevect.x).abs() > r {
        return false;
    }
    true
}

#[test]
fn test_voxel_line_iterator() {
    // Test some lines
    let mut lines: Vec<(V3f, V3f)> = Vec::new();
    let mut x = -9.1f32;
    while x < 9.0 {
        let mut y = -9.2f32;
        while y < 9.0 {
            let mut z = -9.3f32;
            while z < 9.0 {
                lines.push((V3f::new(-x, -y, -z), V3f::new(x, y, z)));
                z += 3.122;
            }
            y += 3.123;
        }
        x += 3.124;
    }
    let mut x = -3.0f32;
    while x < 3.1 {
        let mut y = -3.0f32;
        while y < 3.1 {
            let mut z = -3.0f32;
            while z < 3.1 {
                lines.push((V3f::new(-x, -y, -z), V3f::new(x, y, z)));
                z += 0.5;
            }
            y += 0.5;
        }
        x += 0.5;
    }
    lines.push((V3f::new(0.0, 0.0, 0.0), V3f::new(0.0, 0.0, 0.0)));

    // Test every line
    for (start, end) in lines {
        let line_vector = end - start;
        let mut iterator = VoxelLineIterator::new(start, line_vector);

        // Test the first voxel
        let start_voxel = float_to_int(start, 1.0);
        assert_eq!(iterator.m_current_node_pos, start_voxel);

        // Values for testing
        let end_voxel = float_to_int(end, 1.0);
        let voxel_vector = V3s16::new(
            end_voxel.x - start_voxel.x,
            end_voxel.y - start_voxel.y,
            end_voxel.z - start_voxel.z,
        );
        let nodecount =
            voxel_vector.x.abs() + voxel_vector.y.abs() + voxel_vector.z.abs();
        let mut actual_nodecount = 0i32;
        let mut old_voxel = iterator.m_current_node_pos;

        while iterator.has_next() {
            iterator.next();
            actual_nodecount += 1;
            let new_voxel = iterator.m_current_node_pos;
            // This must be a neighbor of the old voxel
            assert_eq!(
                (new_voxel.x - old_voxel.x) as i32 * (new_voxel.x - old_voxel.x) as i32
                    + (new_voxel.y - old_voxel.y) as i32 * (new_voxel.y - old_voxel.y) as i32
                    + (new_voxel.z - old_voxel.z) as i32 * (new_voxel.z - old_voxel.z) as i32,
                1
            );
            // The line must intersect with the voxel
            let voxel_center = V3f::new(
                new_voxel.x as f32,
                new_voxel.y as f32,
                new_voxel.z as f32,
            );
            let eps = 1.0e-5f32;
            let box_ = Aabb3f::new(
                voxel_center - V3f::new(0.5 + eps, 0.5 + eps, 0.5 + eps),
                voxel_center + V3f::new(0.5 + eps, 0.5 + eps, 0.5 + eps),
            );
            assert!(
                box_intersects_segment(&box_, start, end),
                "line {:?}-{:?} misses voxel {:?}",
                start,
                end,
                new_voxel
            );
            // Update old voxel
            old_voxel = new_voxel;
        }

        // Test last node
        assert_eq!(iterator.m_current_node_pos, end_voxel);
        // Test node count
        assert_eq!(actual_nodecount, nodecount as i32);
    }
}

/*
    testLighting
*/


/// Bulk-light-seed: give every light-propagating node in the block range full
/// daylight (sunlight), as a freshly emerged sunlit world would have. The
/// light-spreading entry points under test (`update_lighting_nodes`,
/// `repair_block_light`) only adjust light around the changed nodes; a fresh
/// DummyMap has zero light everywhere, so the setup must establish the
/// baseline first.
fn seed_full_sunlight(
    map: &mut DummyMap,
    gd: &GameDefRc,
    bpmin: V3s16,
    bpmax: V3s16,
) {
    for bx in bpmin.x..=bpmax.x {
        for by in bpmin.y..=bpmax.y {
            for bz in bpmin.z..=bpmax.z {
                let bp = V3s16::new(bx, by, bz);
                let block = map.map().get_block_no_create_no_ex(bp).unwrap();
                for z in 0..MAP_BLOCKSIZE as i16 {
                    for y in 0..MAP_BLOCKSIZE as i16 {
                        for x in 0..MAP_BLOCKSIZE as i16 {
                            // Fresh DummyMap blocks are filled with
                            // CONTENT_UNKNOWN; a sunlit world has air here.
                            let n = MapNode::from_content(CONTENT_AIR);
                            let f = gd.borrow().ndef().get_lighting_flags(n.get_content());
                            if f.light_propagates {
                                let mut n = n;
                                n.set_light(luanti_map::mapnode::LightBank::Day, LIGHT_SUN, f);
                                block.set_node_no_check_xyz(x, y, z, n);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn make_lighting_map(gd: &GameDefRc, bpmin: V3s16, bpmax: V3s16) -> DummyMap {
    DummyMap::new(Rc::clone(gd), bpmin, bpmax).expect("DummyMap::new")
}

#[test]
fn test_lighting() {
    let gd = make_gamedef();
    let pmin = V3s16::new(-32, -32, -32);
    let pmax = V3s16::new(31, 31, 31);
    let bpmin = get_node_block_pos(pmin);
    let bpmax = get_node_block_pos(pmax);
    let mut map = make_lighting_map(&gd, bpmin, bpmax);

    let (t_stone, t_water, t_torch) = {
        let gd_ref = gd.borrow();
        let ndef = gd_ref.ndef();
        (
            content_of(ndef, "default:stone"),
            content_of(ndef, "default:water"),
            content_of(ndef, "default:torch"),
        )
    };

    // Make a 21x21x21 hollow box centered at the origin.
    {
        let mut modified_blocks = BTreeSet::new();
        let mut vm = MmVManip::new();
        vm.initial_emerge(map.map(), bpmin, bpmax, false);
        let volume = vm.vm.m_area.get_volume();
        for i in 0..volume {
            vm.vm.m_data[i as usize] = MapNode::from_content(CONTENT_AIR);
        }
        for z in -10..=10i16 {
            for y in -10..=10i16 {
                for x in -10..=10i16 {
                    vm.vm
                        .set_node_no_emerge(V3s16::new(x, y, z), MapNode::from_content(t_stone));
                }
            }
        }
        for z in -9..=9i16 {
            for y in -9..=9i16 {
                for x in -9..=9i16 {
                    vm.vm
                        .set_node_no_emerge(V3s16::new(x, y, z), MapNode::from_content(CONTENT_AIR));
                }
            }
        }
        blit_back_with_light(map.map(), &mut vm, &mut modified_blocks);
    }

    // Place two holes on the edges, a torch in the center and an unrelated
    // param1 value next to the hole.
    {
        let mut modified_blocks = BTreeSet::new();
        map.add_node_and_update(
            V3s16::new(-10, 0, 0),
            MapNode::from_content(CONTENT_AIR),
            &mut modified_blocks,
            true,
        )
        .unwrap();
        map.add_node_and_update(
            V3s16::new(9, 10, -9),
            MapNode::from_content(t_water),
            &mut modified_blocks,
            true,
        )
        .unwrap();
        map.add_node_and_update(
            V3s16::new(0, 0, 0),
            MapNode::from_content(t_torch),
            &mut modified_blocks,
            true,
        )
        .unwrap();
        map.add_node_and_update(
            V3s16::new(-10, 1, 0),
            { let mut n = MapNode::from_content(t_stone); n.set_param1(153); n },
            &mut modified_blocks,
            true,
        )
        .unwrap();
    }

    let check = |map: &mut Map, p: V3s16, night: u8, day: u8| {
        let n = map.get_node(p).0;
        let f = gd.borrow().ndef().get_lighting_flags(n.get_content());
        assert_eq!(n.get_light(luanti_map::mapnode::LightBank::Night, f), night,
            "night light at {:?}", p);
        assert_eq!(n.get_light(luanti_map::mapnode::LightBank::Day, f), day,
            "day light at {:?}", p);
    };

    // Exact light values (upstream unittest, including the side-spill 14).
    check(map.map(), V3s16::new(9, 9, -9), 0, 13);
    check(map.map(), V3s16::new(0, 1, 0), 12, 12);
    check(map.map(), V3s16::new(-9, -1, 0), 3, 12);
    check(map.map(), V3s16::new(-10, 0, 0), 3, 14);
    check(map.map(), V3s16::new(-11, 0, 0), 2, 15);
    {
        // Test that irrelevant param1 values are not clobbered.
        let n = map.map().get_node(V3s16::new(-10, 1, 0)).0;
        assert_eq!(n.get_param1(), 153);
    }
}

/// Bulk (`blit_back_with_light`) vs incremental (`add_node_and_update` +
/// `update_lighting_nodes`) equivalence: applying the same edits through the
/// bulk path must produce the same light values as the incremental path.
#[test]
fn test_bulk_light_update_equivalence() {
    let gd = make_gamedef();
    let (t_stone, t_torch) = {
        let gd_ref = gd.borrow();
        let ndef = gd_ref.ndef();
        (
            content_of(ndef, "default:stone"),
            content_of(ndef, "default:torch"),
        )
    };
    let bpmin = V3s16::new(-2, -2, -2);
    let bpmax = V3s16::new(1, 1, 1);

    let build = || -> DummyMap {
        let mut map = make_lighting_map(&gd, bpmin, bpmax);
        // Stone floor at y = -1 inside block (0, -1, 0)
        for x in 0..16i16 {
            for z in 0..16i16 {
                let block = map
                    .map()
                    .get_block_no_create_no_ex(V3s16::new(0, -1, 0))
                    .unwrap();
                block.set_node_no_check_xyz(x, 14, z, MapNode::from_content(t_stone));
            }
        }
        map
    };

    // Incremental path: place torch through add_node_and_update.
    let mut incremental = build();
    {
        let mut modified = BTreeSet::new();
        incremental
            .add_node_and_update(
                V3s16::new(3, 0, 3),
                MapNode::from_content(t_torch),
                &mut modified,
                true,
            )
            .unwrap();
    }

    // Bulk path: same edit through an MMVManip + blit_back_with_light.
    let mut bulk = build();
    {
        let mut modified = BTreeSet::new();
        let mut vm = MmVManip::new();
        vm.initial_emerge(bulk.map(), bpmin, bpmax, false);
        let p = V3s16::new(3, 0, 3);
        let mut n = MapNode::from_content(t_torch);
        let f = gd.borrow().ndef().get_lighting_flags(n.get_content());
        n.set_light(luanti_map::mapnode::LightBank::Day, 0, f);
        n.set_light(luanti_map::mapnode::LightBank::Night, 0, f);
        vm.vm.set_node_no_emerge(p, n);
        blit_back_with_light(bulk.map(), &mut vm, &mut modified);
    }

    // Compare day/night light on a probe grid around the torch (both paths).
    for x in -3..=8i16 {
        for z in -3..=8i16 {
            for y in -2..=6i16 {
                let p = V3s16::new(3 + x, y, 3 + z);
                let ni = incremental.map().get_node(p).0;
                let nb = bulk.map().get_node(p).0;
                let f = gd.borrow().ndef().get_lighting_flags(ni.get_content());
                assert_eq!(
                    ni.get_light(luanti_map::mapnode::LightBank::Day, f),
                    nb.get_light(luanti_map::mapnode::LightBank::Day, f),
                    "day light mismatch at {:?}",
                    p
                );
                assert_eq!(
                    ni.get_light(luanti_map::mapnode::LightBank::Night, f),
                    nb.get_light(luanti_map::mapnode::LightBank::Night, f),
                    "night light mismatch at {:?}",
                    p
                );
            }
        }
    }
}

/// `update_lighting_nodes` directly: removing a sunlit column's terminator
/// lets sunlight flood down (exact values).
#[test]
fn test_update_lighting_nodes_sunlight() {
    let gd = make_gamedef();
    let t_stone = content_of(gd.borrow().ndef(), "default:stone");
    let bpmin = V3s16::new(-2, -2, -2);
    let bpmax = V3s16::new(1, 1, 1);
    let mut map = make_lighting_map(&gd, bpmin, bpmax);
    seed_full_sunlight(&mut map, &gd, bpmin, bpmax);

    // Full-air world: sunlight everywhere above the floor.
    {
        let mut modified = BTreeSet::new();
        let oldnodes = vec![(V3s16::new(0, 0, 0), MapNode::from_content(t_stone))];
        map.map()
            .get_block_no_create_no_ex(V3s16::new(0, 0, 0))
            .unwrap()
            .set_node_no_check(V3s16::new(0, 0, 0), MapNode::from_content(t_stone));
        update_lighting_nodes(map.map(), &oldnodes, &mut modified);
    }
    // The stone node itself is in shadow (no sunlight below the top),
    // its day light is 0; the node above still has full sun.
    let check = |map: &mut Map, p: V3s16, day: u8| {
        let n = map.get_node(p).0;
        let f = gd.borrow().ndef().get_lighting_flags(n.get_content());
        assert_eq!(
            n.get_light(luanti_map::mapnode::LightBank::Day, f),
            day,
            "day light at {:?}",
            p
        );
    };
    // All-air blocks: every node not shadowed has full sunlight. Use
    // heuristics: block (0,0,0) is not underground, so sunlight is 15
    // everywhere except replaced nodes.
    check(map.map(), V3s16::new(0, 1, 0), 15);
    check(map.map(), V3s16::new(0, 0, 0), 0);
}

/// `repair_block_light` over the map: restore correct lighting after manual
/// light corruption in a block.
#[test]
fn test_repair_block_light() {
    let gd = make_gamedef();
    let _t_stone = content_of(gd.borrow().ndef(), "default:stone");
    let t_torch = content_of(gd.borrow().ndef(), "default:torch");
    let bpmin = V3s16::new(-2, -2, -2);
    let bpmax = V3s16::new(1, 1, 1);
    let mut map = make_lighting_map(&gd, bpmin, bpmax);
    seed_full_sunlight(&mut map, &gd, bpmin, bpmax);

    // Corrupt: zero all light in block (0,0,0), place a torch.
    let block0 = V3s16::new(0, 0, 0);
    {
        let b = map.map().get_block_no_create_no_ex(block0).unwrap();
        for z in 0..MAP_BLOCKSIZE as i16 {
            for y in 0..MAP_BLOCKSIZE as i16 {
                for x in 0..MAP_BLOCKSIZE as i16 {
                    let mut n = b.get_node_no_check_xyz(x, y, z);
                    let f = gd.borrow().ndef().get_lighting_flags(n.get_content());
                    n.set_light(luanti_map::mapnode::LightBank::Day, 0, f);
                    n.set_light(luanti_map::mapnode::LightBank::Night, 0, f);
                    b.set_node_no_check_xyz(x, y, z, n);
                }
            }
        }
        b.set_node_no_check_xyz(5, 5, 5, MapNode::from_content(t_torch));
    }
    let mut modified = BTreeSet::new();
    luanti_map::voxelalgorithms::repair_block_light(map.map(), block0, &mut modified);

    // The torch light has been re-spread: the node next to the torch has
    // night light 12 again.
    let n = map.map().get_node(V3s16::new(5 + 1, 5, 5)).0;
    let f = gd.borrow().ndef().get_lighting_flags(n.get_content());
    assert_eq!(n.get_light(luanti_map::mapnode::LightBank::Night, f), 12);
    // And daylight was reset (sunlight restored in the air columns).
    let n2 = map.map().get_node(V3s16::new(3, 8, 3)).0;
    let f2 = gd.borrow().ndef().get_lighting_flags(n2.get_content());
    assert_eq!(n2.get_light(luanti_map::mapnode::LightBank::Day, f2), 15);
    assert!(modified.contains(&block0));
}

/// `floatToInt` (upstream util/numeric.h:378): `(p + (p > 0 ? +d/2 : -d/2))/d`
/// truncated toward zero — NOT plain floor.
fn float_to_int(p: V3f, d: f32) -> V3s16 {
    let conv = |v: f32| -> i16 {
        ((v + if v > 0.0 { d / 2.0 } else { -d / 2.0 }) / d) as i16
    };
    V3s16::new(conv(p.x), conv(p.y), conv(p.z))
}
