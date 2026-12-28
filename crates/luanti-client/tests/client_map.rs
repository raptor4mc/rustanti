// Tests for client_map.rs: mesh update queue ordering and block-mesh
// bookkeeping / dirty-flag / replenish flow.
//
// SPDX-License-Identifier: LGPL-2.1-or-later
#![allow(clippy::unwrap_used, clippy::expect_used)]

use luanti_client::client_map::{
    ClientMap, MapDrawControl, MeshUpdateFlags, MeshUpdateQueue, MapViewFov,
};
use luanti_map::irr_math::{V3f, V3s16};
use luanti_util::numeric::MAP_BLOCKSIZE;

#[test]
fn test_mesh_update_queue_fifo_by_priority() {
    let mut q = MeshUpdateQueue::new();
    q.enqueue(V3s16::new(5, 0, 0), 3, MeshUpdateFlags::default());
    q.enqueue(V3s16::new(1, 0, 0), 1, MeshUpdateFlags::default());
    q.enqueue(V3s16::new(3, 0, 0), 2, MeshUpdateFlags::default());
    assert_eq!(q.len(), 3);

    let (p, prio, _) = q.dequeue().expect("non-empty");
    assert_eq!(p, V3s16::new(1, 0, 0));
    assert_eq!(prio, 1);
    let (p, _, _) = q.dequeue().expect("second");
    assert_eq!(p, V3s16::new(3, 0, 0));
    let (p, _, _) = q.dequeue().expect("third");
    assert_eq!(p, V3s16::new(5, 0, 0));
    assert!(q.dequeue().is_none());
}

#[test]
fn test_mesh_update_queue_same_priority_ties_by_position() {
    let mut q = MeshUpdateQueue::new();
    q.enqueue(V3s16::new(0, 0, 9), 1, MeshUpdateFlags::default());
    q.enqueue(V3s16::new(0, 0, 1), 1, MeshUpdateFlags::default());
    let (p, _, _) = q.dequeue().expect("non-empty");
    assert_eq!(p, V3s16::new(0, 0, 1));
}

#[test]
fn test_mesh_update_queue_no_duplicates() {
    let mut q = MeshUpdateQueue::new();
    q.enqueue(V3s16::new(2, 2, 2), 5, MeshUpdateFlags { redraw: true });
    q.enqueue(V3s16::new(2, 2, 2), 0, MeshUpdateFlags::default());
    assert_eq!(q.len(), 1);
    assert!(q.contains(&V3s16::new(2, 2, 2)));
    let (_, prio, flags) = q.dequeue().expect("non-empty");
    assert_eq!(prio, 5, "first enqueue wins");
    assert!(flags.redraw);
    assert!(!q.contains(&V3s16::new(2, 2, 2)));
}

#[test]
fn test_mesh_update_queue_clear() {
    let mut q = MeshUpdateQueue::new();
    q.enqueue(V3s16::new(0, 0, 0), 1, MeshUpdateFlags::default());
    q.clear();
    assert!(q.is_empty());
}

#[test]
fn test_on_node_modified_marks_border_neighbors() {
    let mut map = ClientMap::new(MapDrawControl::default());
    // center of block (0,0,0): only that block
    let blocks = map.on_node_modified(V3s16::new(8, 8, 8));
    assert_eq!(blocks, vec![V3s16::new(0, 0, 0)]);

    // x border node: block and its -X neighbor
    let blocks = map.on_node_modified(V3s16::new(0, 8, 8));
    assert!(blocks.contains(&V3s16::new(0, 0, 0)));
    assert!(blocks.contains(&V3s16::new(-1, 0, 0)));
    assert_eq!(blocks.len(), 2);

    // corner node in 3D: block + 3 neighbors
    let blocks = map.on_node_modified(V3s16::new(0, 0, 0));
    assert_eq!(blocks.len(), 4);
}

#[test]
fn test_dirty_and_replenish_flow() {
    let mut map = ClientMap::new(MapDrawControl {
        wanted_range: 40.0,
        ..Default::default()
    });
    map.update_camera(MapViewFov {
        camera_position: V3f::new((8 * MAP_BLOCKSIZE) as f32 * luanti_map::nodedef::BS, 0.0, 0.0),
        ..Default::default()
    });
    let known = [V3s16::new(8, 0, 0), V3s16::new(9, 0, 0), V3s16::new(100, 0, 0)];

    let mut queue = MeshUpdateQueue::new();
    // no meshes at all: known blocks in range get enqueued, out-of-range not
    let with_meshes = map.replenish(&mut queue, &known, 5, 3);
    assert!(with_meshes.is_empty());
    assert_eq!(queue.len(), 2, "blocks 8,9 in range; 100 out of range");
    assert!(queue.contains(&V3s16::new(8, 0, 0)));
    assert!(queue.contains(&V3s16::new(9, 0, 0)));

    // simulate mesh generation completing
    let (_, prio, flags) = queue.dequeue().unwrap();
    assert_eq!(prio, 5);
    assert!(flags.redraw);
    map.set_block_mesh(V3s16::new(8, 0, 0));
    let (_, _, _) = queue.dequeue().unwrap();
    map.set_block_mesh(V3s16::new(9, 0, 0));

    let with_meshes = map.replenish(&mut queue, &known, 5, 3);
    assert_eq!(queue.len(), 0, "fresh meshes need no update");
    assert_eq!(with_meshes.len(), 2);
    // distance sorted: block 8 (at camera) first
    assert_eq!(with_meshes[0], V3s16::new(8, 0, 0));

    // node modification makes it dirty and re-enqueues with the dirty priority
    // note: node x=128 is the border of block 8, so block 7 gets dirty too
    map.on_node_modified(V3s16::new(8 * MAP_BLOCKSIZE, 0, 0));
    let with_meshes = map.replenish(&mut queue, &known, 5, 3);
    assert_eq!(with_meshes, vec![V3s16::new(9, 0, 0)]);
    assert!(queue.contains(&V3s16::new(8, 0, 0)));
    // (block 7 also marked dirty, but only known blocks get enqueued)
    let (_, prio, _) = queue.dequeue().unwrap();
    assert_eq!(prio, 3, "dirty priority used");
}

#[test]
fn test_remove_block_mesh() {
    let mut map = ClientMap::new(MapDrawControl::default());
    map.set_block_mesh(V3s16::new(0, 0, 0));
    assert!(map.get_block_mesh_state(&V3s16::new(0, 0, 0)).is_some());
    map.remove_block_mesh(&V3s16::new(0, 0, 0));
    assert!(map.get_block_mesh_state(&V3s16::new(0, 0, 0)).is_none());
}

#[test]
fn test_view_range_bounds_upstream_quirks() {
    let view = MapViewFov::default();
    let control = MapDrawControl {
        wanted_range: 30.0,
        ..Default::default()
    };
    let (min, max) = view.get_blocks_in_view_range(&control, V3s16::new(0, 0, 0), -1.0);
    // cam 0, range 30: nodes -30..30 -> /16 -3 .. +1
    assert_eq!(min, V3s16::new(-4, -4, -4));
    assert_eq!(max, V3s16::new(2, 2, 2));
    // explicit range overrides control
    let (min2, _) = view.get_blocks_in_view_range(&control, V3s16::new(0, 0, 0), 8.0);
    assert_eq!(min2, V3s16::new(-3, -3, -3));

}
