#![allow()]
#![allow()]
#![allow()]
#![allow()]
#![allow()]
#![allow()]
#![allow()]
#![allow()]
#![allow()]
#![allow()]
#![allow()]
#![allow()]
#![allow()]
#![allow()]
#![allow()]
//! Port of upstream unittest/test_map.cpp (1:1).
//!
//! SPDX-License-Identifier: LGPL-2.1-or-later

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::collections::BTreeSet;

use luanti_map::irr_math::{V3f, V3s16};
use luanti_map::dummymap::DummyMap;
use luanti_map::mapblock::{
    blockpos_over_max_limit, objectpos_over_limit, MAX_MAP_GENERATION_LIMIT, MAP_BLOCKSIZE, BS,
};
use luanti_map::mapnode::{MapNode, CONTENT_AIR, CONTENT_IGNORE};

use common::{make_gamedef, TestGameDef};

fn node_block_pos(p: V3s16) -> V3s16 {
    luanti_map::mapblock::get_node_block_pos(p)
}

/// TestMap::testMaxMapgenLimit
#[test]
fn test_max_mapgen_limit() {
    // limit must end on a mapblock boundary
    assert_eq!(
        MAX_MAP_GENERATION_LIMIT % MAP_BLOCKSIZE as i32,
        MAP_BLOCKSIZE as i32 - 1
    );

    // objectpos_over_limit should do exactly this except the last node
    // actually spans from LIMIT-0.5 to LIMIT+0.5
    let limit_times_bs = MAX_MAP_GENERATION_LIMIT as f32 * BS;
    let f = |v: f32| V3f::new(v, v, v);
    assert!(!objectpos_over_limit(f(limit_times_bs - BS / 2.0)));
    assert!(!objectpos_over_limit(f(limit_times_bs)));
    assert!(!objectpos_over_limit(f(limit_times_bs + BS / 2.0)));
    assert!(objectpos_over_limit(f(limit_times_bs + BS)));

    assert!(!objectpos_over_limit(f(-limit_times_bs + BS / 2.0)));
    assert!(!objectpos_over_limit(f(-limit_times_bs)));
    assert!(!objectpos_over_limit(f(-limit_times_bs - BS / 2.0)));
    assert!(objectpos_over_limit(f(-limit_times_bs - BS)));

    // blockpos_over_max_limit
    let limit_block = (MAX_MAP_GENERATION_LIMIT / MAP_BLOCKSIZE as i32) as i16;
    assert!(!blockpos_over_max_limit(V3s16::new(limit_block, limit_block, limit_block)));
    assert!(blockpos_over_max_limit(V3s16::new(
        limit_block + 1,
        limit_block + 1,
        limit_block + 1
    )));
    assert!(!blockpos_over_max_limit(V3s16::new(-limit_block, -limit_block, -limit_block)));
    assert!(blockpos_over_max_limit(V3s16::new(
        -limit_block - 1,
        -limit_block - 1,
        -limit_block - 1
    )));
}

/// TestMap::testForEachNodeInArea
#[test]
fn test_for_each_node_in_area() {
    let minp_visit = V3s16::new(-10, -10, -10);
    let maxp_visit = V3s16::new(20, 20, 10);
    let dims_visit = V3s16::new(
        maxp_visit.x - minp_visit.x + 1,
        maxp_visit.y - minp_visit.y + 1,
        maxp_visit.z - minp_visit.z + 1,
    );
    let volume_visit = (dims_visit.x as i32)
        * (dims_visit.y as i32)
        * (dims_visit.z as i32);

    let minp = V3s16::new(minp_visit.x - 1, minp_visit.y - 1, minp_visit.z - 1);
    let maxp = V3s16::new(maxp_visit.x + 1, maxp_visit.y + 1, maxp_visit.z + 1);
    let gamedef = make_gamedef();
    let mut map = DummyMap::new(
        gamedef,
        node_block_pos(minp),
        node_block_pos(maxp),
    )
    .unwrap();

    let p1 = V3s16::new(0, 10, 5);
    let ndef = &TestGameDef::new().ndef;
    let c_stone = ndef.get_id("default:stone").unwrap();
    let n1 = MapNode::from_content(c_stone);
    map.set_node(p1, n1).unwrap();

    let p2 = V3s16::new(-1, 15, 5);
    let c_torch = ndef.get_id("default:torch").unwrap();
    let n2 = MapNode::from_content(c_torch);
    map.set_node(p2, n2).unwrap();

    let p3 = minp_visit;
    let n3 = MapNode::from_content(CONTENT_AIR);
    map.set_node(p3, n3).unwrap();

    let p4 = maxp_visit;
    let c_lava = ndef.get_id("default:lava").unwrap();
    let n4 = MapNode::from_content(c_lava);
    map.set_node(p4, n4).unwrap();

    // These positions should not be visited.
    let c_water = ndef.get_id("default:water").unwrap();
    map.set_node(minp, MapNode::from_content(c_water)).unwrap();
    map.set_node(maxp, MapNode::from_content(c_water)).unwrap();

    let mut n_visited: i32 = 0;
    let mut visited: BTreeSet<V3s16> = BTreeSet::new();
    let mut minp_visited = V3s16::new(0, 0, 0);
    let mut maxp_visited = V3s16::new(0, 0, 0);
    let mut found: std::collections::BTreeMap<V3s16, MapNode> = std::collections::BTreeMap::new();
    map.for_each_node_in_area(minp_visit, maxp_visit, |p, n| {
        n_visited += 1;
        visited.insert(p);
        minp_visited.x = minp_visited.x.min(p.x);
        minp_visited.y = minp_visited.y.min(p.y);
        minp_visited.z = minp_visited.z.min(p.z);
        maxp_visited.x = maxp_visited.x.max(p.x);
        maxp_visited.y = maxp_visited.y.max(p.y);
        maxp_visited.z = maxp_visited.z.max(p.z);

        if n.get_content() != CONTENT_IGNORE {
            found.insert(p, n);
        }

        true
    });

    assert_eq!(n_visited, volume_visit);
    assert_eq!(visited.len() as i32, volume_visit);
    assert_eq!(minp_visited, minp_visit);
    assert_eq!(maxp_visited, maxp_visit);

    assert_eq!(found.len(), 4);
    assert_eq!(found.get(&p1).unwrap().get_content(), n1.get_content());
    assert_eq!(found.get(&p2).unwrap().get_content(), n2.get_content());
    assert_eq!(found.get(&p3).unwrap().get_content(), n3.get_content());
    assert_eq!(found.get(&p4).unwrap().get_content(), n4.get_content());
}

/// TestMap::testForEachNodeInAreaBlank
#[test]
fn test_for_each_node_in_area_blank() {
    let gamedef = make_gamedef();
    let mut map = DummyMap::new(
        gamedef,
        V3s16::new(0, 0, 0),
        V3s16::new(-1, -1, -1),
    )
    .unwrap();

    let invalid_p = V3s16::new(0, 0, 0);
    let (expected, is_valid_position) = map.get_node(invalid_p);
    let mut visited = false;
    map.for_each_node_in_area(invalid_p, invalid_p, |p, n| {
        assert_eq!(p, invalid_p);
        assert_eq!(n, expected);
        assert!(!is_valid_position);
        assert!(!visited);
        visited = true;
        true
    });
    assert!(visited);
}

/// TestMap::testForEachNodeInAreaEmpty
#[test]
fn test_for_each_node_in_area_empty() {
    let gamedef = make_gamedef();
    let mut map = DummyMap::new(
        gamedef,
        V3s16::new(0, 0, 0),
        V3s16::new(0, 0, 0),
    )
    .unwrap();
    map.for_each_node_in_area(
        V3s16::new(0, 0, 0),
        V3s16::new(-1, -1, -1),
        |_p, _n| {
            assert!(false); // Should be unreachable
            true
        },
    );
}
