// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2018 celeron55, Perttu Ahola <celeron55@gmail.com>,
// Copyright (C) 2012-2018 RealBadAngel, Maciej Kasatkin
// Copyright (C) 2015-2018 paramat
//
// Port of src/mapgen/treegen.{h,cpp}.
// TreeDef's NodeResolver name backlog is omitted (the NodeResolver
// infrastructure is not part of this wave); callers resolve node names to
// content ids themselves.

use std::collections::BTreeSet;

use luanti_util::noise::PseudoRandom;
use luanti_util::numeric::{myrand, myround, MAP_BLOCKSIZE};
use luanti_util::vector::V3f;

use crate::irr_math::V3s16;

use crate::mapgen_base::{dispatch_meet_other, MmVManip};
use crate::mapnode::{MapNode, CONTENT_AIR, CONTENT_IGNORE};
use crate::nodedef::NodeDefManager;
use crate::voxel::VoxelArea;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreegenError {
    Success,
    UnbalancedBrackets,
}

pub fn error_to_string(e: TreegenError) -> &'static str {
    match e {
        TreegenError::Success => "success",
        TreegenError::UnbalancedBrackets => "closing ']' has no matching opening bracket",
    }
}

/// `treegen::TreeDef` (node-name resolution omitted, see module docs)
#[derive(Debug, Clone)]
pub struct TreeDef {
    pub initial_axiom: String,
    pub rules_a: String,
    pub rules_b: String,
    pub rules_c: String,
    pub rules_d: String,

    pub trunknode: MapNode,
    pub leavesnode: MapNode,
    pub leaves2node: MapNode,

    pub leaves2_chance: i32,
    pub angle: i32,
    pub iterations: i32,
    pub iterations_random_level: i32,
    pub trunk_type: String,
    pub thin_branches: bool,
    pub fruitnode: MapNode,
    pub fruit_chance: i32,
    pub seed: i32,
    pub explicit_seed: bool,
}

impl Default for TreeDef {
    fn default() -> Self {
        TreeDef {
            initial_axiom: String::new(),
            rules_a: String::new(),
            rules_b: String::new(),
            rules_c: String::new(),
            rules_d: String::new(),
            trunknode: MapNode::from_content(CONTENT_IGNORE),
            leavesnode: MapNode::from_content(CONTENT_IGNORE),
            leaves2node: MapNode::from_content(CONTENT_IGNORE),
            leaves2_chance: 0,
            angle: 0,
            iterations: 0,
            iterations_random_level: 0,
            trunk_type: String::new(),
            thin_branches: false,
            fruitnode: MapNode::from_content(CONTENT_IGNORE),
            fruit_chance: 0,
            seed: 0,
            explicit_seed: false,
        }
    }
}

/// Minimal 4x4 matrix matching the irrlicht `core::matrix4` memory layout
/// used by upstream's tree helpers (row-major linear indexing M[16]).
#[derive(Debug, Clone, Copy)]
pub struct TreeMatrix4 {
    pub m: [f32; 16],
}

impl TreeMatrix4 {
    pub fn identity() -> Self {
        let mut m = [0.0f32; 16];
        m[0] = 1.0;
        m[5] = 1.0;
        m[10] = 1.0;
        m[15] = 1.0;
        TreeMatrix4 { m }
    }

    pub fn multiply(&self, other: &TreeMatrix4) -> TreeMatrix4 {
        // irrlicht matrix4 multiplication: this * other, row-major
        let mut r = [0.0f32; 16];
        for row in 0..4 {
            for col in 0..4 {
                let mut sum = 0.0f32;
                for k in 0..4 {
                    sum += self.m[row * 4 + k] * other.m[k * 4 + col];
                }
                r[row * 4 + col] = sum;
            }
        }
        TreeMatrix4 { m: r }
    }
}

/// `setRotationAxisRadians`
pub fn set_rotation_axis_radians(m: &mut TreeMatrix4, angle: f32, axis: V3f) {
    let c = angle.cos();
    let s = angle.sin();
    let t = 1.0 - c;

    let tx = t * axis.x;
    let ty = t * axis.y;
    let tz = t * axis.z;
    let sx = s * axis.x;
    let sy = s * axis.y;
    let sz = s * axis.z;

    let mut out = [0.0f32; 16];
    out[0] = tx * axis.x + c;
    out[1] = tx * axis.y + sz;
    out[2] = tx * axis.z - sy;

    out[4] = ty * axis.x - sz;
    out[5] = ty * axis.y + c;
    out[6] = ty * axis.z + sx;

    out[8] = tz * axis.x + sy;
    out[9] = tz * axis.y - sx;
    out[10] = tz * axis.z + c;
    out[15] = 1.0;
    m.m = out;
}

/// `transposeMatrix`
pub fn transpose_matrix(m: &TreeMatrix4, v: V3f) -> V3f {
    V3f::new(
        m.m[0] * v.x + m.m[4] * v.y + m.m[8] * v.z + m.m[12],
        m.m[1] * v.x + m.m[5] * v.y + m.m[9] * v.z + m.m[13],
        m.m[2] * v.x + m.m[6] * v.y + m.m[10] * v.z + m.m[14],
    )
}

/*
    L-System tree gen helper functions

    NOTE: the PseudoRandom parameters here were probably accidentally used
    as by-value instead of by-reference. But don't change this now to keep
    the old behaviour. (In Rust the copies are explicit.)
*/

fn tree_trunk_placement(vmanip: &mut MmVManip, p0: V3f, def: &TreeDef) {
    let p1 = V3s16::new(
        myround(p0.x) as i16,
        myround(p0.y) as i16,
        myround(p0.z) as i16,
    );
    if !vmanip.vm.m_area.contains(p1) {
        return;
    }
    let vi = vmanip.vm.m_area.index_p(p1) as usize;
    let current_node = vmanip.vm.m_data[vi].get_content();
    if current_node != CONTENT_AIR
        && current_node != CONTENT_IGNORE
        && current_node != def.leavesnode.get_content()
        && current_node != def.leaves2node.get_content()
        && current_node != def.fruitnode.get_content()
    {
        return;
    }
    vmanip.vm.m_data[vi] = def.trunknode;
}

fn tree_leaves_placement(vmanip: &mut MmVManip, p0: V3f, mut ps: PseudoRandom, def: &TreeDef) {
    let mut leavesnode = def.leavesnode;
    if ps.range(1, 100).unwrap_or(1) > 100 - def.leaves2_chance {
        leavesnode = def.leaves2node;
    }
    let p1 = V3s16::new(
        myround(p0.x) as i16,
        myround(p0.y) as i16,
        myround(p0.z) as i16,
    );
    if !vmanip.vm.m_area.contains(p1) {
        return;
    }
    let vi = vmanip.vm.m_area.index_p(p1) as usize;
    if vmanip.vm.m_data[vi].get_content() != CONTENT_AIR
        && vmanip.vm.m_data[vi].get_content() != CONTENT_IGNORE
    {
        return;
    }
    if def.fruit_chance > 0 {
        if ps.range(1, 100).unwrap_or(1) > 100 - def.fruit_chance {
            vmanip.vm.m_data[vi] = def.fruitnode;
        } else {
            vmanip.vm.m_data[vi] = leavesnode;
        }
    } else if ps.range(1, 100).unwrap_or(1) > 20 {
        vmanip.vm.m_data[vi] = leavesnode;
    }
}

fn tree_single_leaves_placement(vmanip: &mut MmVManip, p0: V3f, mut ps: PseudoRandom, def: &TreeDef) {
    let mut leavesnode = def.leavesnode;
    if ps.range(1, 100).unwrap_or(1) > 100 - def.leaves2_chance {
        leavesnode = def.leaves2node;
    }
    let p1 = V3s16::new(
        myround(p0.x) as i16,
        myround(p0.y) as i16,
        myround(p0.z) as i16,
    );
    if !vmanip.vm.m_area.contains(p1) {
        return;
    }
    let vi = vmanip.vm.m_area.index_p(p1) as usize;
    if vmanip.vm.m_data[vi].get_content() != CONTENT_AIR
        && vmanip.vm.m_data[vi].get_content() != CONTENT_IGNORE
    {
        return;
    }
    vmanip.vm.m_data[vi] = leavesnode;
}

fn tree_fruit_placement(vmanip: &mut MmVManip, p0: V3f, def: &TreeDef) {
    let p1 = V3s16::new(
        myround(p0.x) as i16,
        myround(p0.y) as i16,
        myround(p0.z) as i16,
    );
    if !vmanip.vm.m_area.contains(p1) {
        return;
    }
    let vi = vmanip.vm.m_area.index_p(p1) as usize;
    if vmanip.vm.m_data[vi].get_content() != CONTENT_AIR
        && vmanip.vm.m_data[vi].get_content() != CONTENT_IGNORE
    {
        return;
    }
    vmanip.vm.m_data[vi] = def.fruitnode;
}

/// `treegen::make_tree`: Add default tree
pub fn make_tree(vmanip: &mut MmVManip, p0: V3s16, is_apple_tree: bool, ndef: &NodeDefManager, seed: i32) {
    /*
        NOTE: Tree-placing code is currently duplicated in the engine
        and in games that have saplings; both are deprecated but not
        replaced yet
    */
    let treenode = MapNode::from_content(ndef.get_id_or_ignore("mapgen_tree"));
    let leavesnode = MapNode::from_content(ndef.get_id_or_ignore("mapgen_leaves"));
    let applenode = MapNode::from_content(ndef.get_id_or_ignore("mapgen_apple"));
    if treenode.get_content() == CONTENT_IGNORE {
        eprintln!("Treegen: Mapgen alias 'mapgen_tree' is invalid!");
    }
    if leavesnode.get_content() == CONTENT_IGNORE {
        eprintln!("Treegen: Mapgen alias 'mapgen_leaves' is invalid!");
    }
    if applenode.get_content() == CONTENT_IGNORE {
        eprintln!("Treegen: Mapgen alias 'mapgen_apple' is invalid!");
    }

    let mut pr = PseudoRandom::new(seed);
    let trunk_h = pr.range(4, 5).unwrap_or(4);
    let mut p1 = p0;
    for _ii in 0..trunk_h {
        if vmanip.vm.m_area.contains(p1) {
            let vi = vmanip.vm.m_area.index_p(p1) as usize;
            vmanip.vm.m_data[vi] = treenode;
        }
        p1.y += 1;
    }

    // p1 is now the last piece of the trunk
    p1.y -= 1;

    let leaves_a = VoxelArea::new(V3s16::new(-2, -1, -2), V3s16::new(2, 2, 2));
    let mut leaves_d = vec![0u8; leaves_a.get_volume() as usize];

    // Force leaves at near the end of the trunk
    let d: i16 = 1;
    for z in -d..=d {
        for y in -d..=d {
            for x in -d..=d {
                leaves_d[leaves_a.index_p(V3s16::new(x, y, z)) as usize] = 1;
            }
        }
    }

    // Add leaves randomly
    for _iii in 0..7 {
        let p = V3s16::new(
            pr.range(i32::from(leaves_a.min_edge.x), i32::from(leaves_a.max_edge.x) - i32::from(d))
                .unwrap_or(0) as i16,
            pr.range(i32::from(leaves_a.min_edge.y), i32::from(leaves_a.max_edge.y) - i32::from(d))
                .unwrap_or(0) as i16,
            pr.range(i32::from(leaves_a.min_edge.z), i32::from(leaves_a.max_edge.z) - i32::from(d))
                .unwrap_or(0) as i16,
        );

        for z in 0..=d {
            for y in 0..=d {
                for x in 0..=d {
                    leaves_d[leaves_a.index_p(V3s16::new(p.x + x, p.y + y, p.z + z)) as usize] = 1;
                }
            }
        }
    }

    // Blit leaves to vmanip
    for z in leaves_a.min_edge.z..=leaves_a.max_edge.z {
        for y in leaves_a.min_edge.y..=leaves_a.max_edge.y {
            let pmin = V3s16::new(leaves_a.min_edge.x, y, z);
            let mut i = leaves_a.index_p(pmin) as usize;
            let mut vi = vmanip.vm.m_area.index(pmin.x + p1.x, pmin.y + p1.y, pmin.z + p1.z) as usize;
            for x in leaves_a.min_edge.x..=leaves_a.max_edge.x {
                let p = V3s16::new(x, y, z);
                let pp = V3s16::new(p.x + p1.x, p.y + p1.y, p.z + p1.z);
                if vmanip.vm.m_area.contains(pp)
                    && (vmanip.vm.m_data[vi].get_content() == CONTENT_AIR
                        || vmanip.vm.m_data[vi].get_content() == CONTENT_IGNORE)
                {
                    if leaves_d[i] == 1 {
                        // Quirk: the apple PRNG call is only made for placed
                        // leaves, so the call order depends on the leaves mask.
                        let is_apple = pr.range(0, 99).unwrap_or(0) < 10;
                        if is_apple_tree && is_apple {
                            vmanip.vm.m_data[vi] = applenode;
                        } else {
                            vmanip.vm.m_data[vi] = leavesnode;
                        }
                    }
                }
                vi += 1;
                i += 1;
            }
        }
    }
}

/// `treegen::make_jungletree`: Add jungle tree
pub fn make_jungletree(vmanip: &mut MmVManip, p0: V3s16, ndef: &NodeDefManager, seed: i32) {
    /*
        NOTE: Tree-placing code is currently duplicated in the engine
        and in games that have saplings; both are deprecated but not
        replaced yet
    */
    let mut c_tree = ndef.get_id_or_ignore("mapgen_jungletree");
    let mut c_leaves = ndef.get_id_or_ignore("mapgen_jungleleaves");
    if c_tree == CONTENT_IGNORE {
        c_tree = ndef.get_id_or_ignore("mapgen_tree");
    }
    if c_leaves == CONTENT_IGNORE {
        c_leaves = ndef.get_id_or_ignore("mapgen_leaves");
    }
    if c_tree == CONTENT_IGNORE {
        eprintln!("Treegen: Mapgen alias 'mapgen_jungletree' is invalid!");
    }
    if c_leaves == CONTENT_IGNORE {
        eprintln!("Treegen: Mapgen alias 'mapgen_jungleleaves' is invalid!");
    }

    let treenode = MapNode::from_content(c_tree);
    let leavesnode = MapNode::from_content(c_leaves);

    let mut pr = PseudoRandom::new(seed);
    for x in -1..=1 {
        for z in -1..=1 {
            if pr.range(0, 2).unwrap_or(0) == 0 {
                continue;
            }
            let p1 = V3s16::new(p0.x + x, p0.y, p0.z + z);
            let p2 = V3s16::new(p0.x + x, p0.y - 1, p0.z + z);
            let vi1 = vmanip.vm.m_area.index_p(p1) as usize;
            let vi2 = vmanip.vm.m_area.index_p(p2) as usize;

            if vmanip.vm.m_area.contains(p2)
                && vmanip.vm.m_data[vi2].get_content() == CONTENT_AIR
            {
                vmanip.vm.m_data[vi2] = treenode;
            } else if vmanip.vm.m_area.contains(p1)
                && vmanip.vm.m_data[vi1].get_content() == CONTENT_AIR
            {
                vmanip.vm.m_data[vi1] = treenode;
            }
        }
    }
    vmanip.vm.m_data[vmanip.vm.m_area.index_p(p0) as usize] = treenode;

    let trunk_h = pr.range(8, 12).unwrap_or(8);
    let mut p1 = p0;
    for _ii in 0..trunk_h {
        if vmanip.vm.m_area.contains(p1) {
            let vi = vmanip.vm.m_area.index_p(p1) as usize;
            vmanip.vm.m_data[vi] = treenode;
        }
        p1.y += 1;
    }

    // p1 is now the last piece of the trunk
    p1.y -= 1;

    let leaves_a = VoxelArea::new(V3s16::new(-3, -2, -3), V3s16::new(3, 2, 3));
    let mut leaves_d = vec![0u8; leaves_a.get_volume() as usize];

    // Force leaves at near the end of the trunk
    let d: i16 = 1;
    for z in -d..=d {
        for y in -d..=d {
            for x in -d..=d {
                leaves_d[leaves_a.index_p(V3s16::new(x, y, z)) as usize] = 1;
            }
        }
    }

    // Add leaves randomly
    for _iii in 0..30 {
        let p = V3s16::new(
            pr.range(i32::from(leaves_a.min_edge.x), i32::from(leaves_a.max_edge.x) - i32::from(d))
                .unwrap_or(0) as i16,
            pr.range(i32::from(leaves_a.min_edge.y), i32::from(leaves_a.max_edge.y) - i32::from(d))
                .unwrap_or(0) as i16,
            pr.range(i32::from(leaves_a.min_edge.z), i32::from(leaves_a.max_edge.z) - i32::from(d))
                .unwrap_or(0) as i16,
        );

        for z in 0..=d {
            for y in 0..=d {
                for x in 0..=d {
                    leaves_d[leaves_a.index_p(V3s16::new(p.x + x, p.y + y, p.z + z)) as usize] = 1;
                }
            }
        }
    }

    // Blit leaves to vmanip
    for z in leaves_a.min_edge.z..=leaves_a.max_edge.z {
        for y in leaves_a.min_edge.y..=leaves_a.max_edge.y {
            let pmin = V3s16::new(leaves_a.min_edge.x, y, z);
            let mut i = leaves_a.index_p(pmin) as usize;
            let mut vi = vmanip.vm.m_area.index(pmin.x + p1.x, pmin.y + p1.y, pmin.z + p1.z) as usize;
            for x in leaves_a.min_edge.x..=leaves_a.max_edge.x {
                let p = V3s16::new(x, y, z);
                let pp = V3s16::new(p.x + p1.x, p.y + p1.y, p.z + p1.z);
                if vmanip.vm.m_area.contains(pp)
                    && (vmanip.vm.m_data[vi].get_content() == CONTENT_AIR
                        || vmanip.vm.m_data[vi].get_content() == CONTENT_IGNORE)
                {
                    if leaves_d[i] == 1 {
                        vmanip.vm.m_data[vi] = leavesnode;
                    }
                }
                vi += 1;
                i += 1;
            }
        }
    }
}

/// `treegen::make_pine_tree`: Add pine tree
pub fn make_pine_tree(vmanip: &mut MmVManip, p0: V3s16, ndef: &NodeDefManager, seed: i32) {
    /*
        NOTE: Tree-placing code is currently duplicated in the engine
        and in games that have saplings; both are deprecated but not
        replaced yet
    */
    let mut c_tree = ndef.get_id_or_ignore("mapgen_pine_tree");
    let mut c_leaves = ndef.get_id_or_ignore("mapgen_pine_needles");
    let mut c_snow = ndef.get_id_or_ignore("mapgen_snow");
    if c_tree == CONTENT_IGNORE {
        c_tree = ndef.get_id_or_ignore("mapgen_tree");
    }
    if c_leaves == CONTENT_IGNORE {
        c_leaves = ndef.get_id_or_ignore("mapgen_leaves");
    }
    if c_snow == CONTENT_IGNORE {
        c_snow = CONTENT_AIR;
    }
    if c_tree == CONTENT_IGNORE {
        eprintln!("Treegen: Mapgen alias 'mapgen_pine_tree' is invalid!");
    }
    if c_leaves == CONTENT_IGNORE {
        eprintln!("Treegen: Mapgen alias 'mapgen_pine_needles' is invalid!");
    }

    let treenode = MapNode::from_content(c_tree);
    let leavesnode = MapNode::from_content(c_leaves);
    let snownode = MapNode::from_content(c_snow);

    let mut pr = PseudoRandom::new(seed);
    let trunk_h = pr.range(9, 13).unwrap_or(9) as u16;
    let mut p1 = p0;
    for _ii in 0..trunk_h {
        if vmanip.vm.m_area.contains(p1) {
            let vi = vmanip.vm.m_area.index_p(p1) as usize;
            vmanip.vm.m_data[vi] = treenode;
        }
        p1.y += 1;
    }

    // Make p1 the top node of the trunk
    p1.y -= 1;

    let leaves_a = VoxelArea::new(V3s16::new(-3, -6, -3), V3s16::new(3, 3, 3));
    let mut leaves_d = vec![0u8; leaves_a.get_volume() as usize];

    // Upper branches
    let mut dev: i16 = 3;
    for yy in -1..=1 {
        for zz in -dev..=dev {
            let mut i = leaves_a.index_p(V3s16::new(-dev, yy, zz)) as usize;
            let mut ia = leaves_a.index_p(V3s16::new(-dev, yy + 1, zz)) as usize;
            for _xx in -dev..=dev {
                if pr.range(0, 20).unwrap_or(0) <= 19 - i32::from(dev) {
                    leaves_d[i] = 1;
                    leaves_d[ia] = 2;
                }
                i += 1;
                ia += 1;
            }
        }
        dev -= 1;
    }

    // Center top nodes
    leaves_d[leaves_a.index_p(V3s16::new(0, 1, 0)) as usize] = 1;
    leaves_d[leaves_a.index_p(V3s16::new(0, 2, 0)) as usize] = 1;
    leaves_d[leaves_a.index_p(V3s16::new(0, 3, 0)) as usize] = 2;

    // Lower branches
    let mut my: i16 = -6;
    for _iii in 0..20 {
        let xi = pr.range(-3, 2).unwrap_or(-3) as i16;
        let yy = pr.range(-6, -5).unwrap_or(-6) as i16;
        let zi = pr.range(-3, 2).unwrap_or(-3) as i16;
        if yy > my {
            my = yy;
        }
        for zz in zi..=(zi + 1) {
            let mut i = leaves_a.index_p(V3s16::new(xi, yy, zz)) as usize;
            let mut ia = leaves_a.index_p(V3s16::new(xi, yy + 1, zz)) as usize;
            for _xx in xi..=(xi + 1) {
                leaves_d[i] = 1;
                if leaves_d[ia] == 0 {
                    leaves_d[ia] = 2;
                }
                i += 1;
                ia += 1;
            }
        }
    }

    dev = 2;
    for yy in (my + 1)..=(my + 2) {
        for zz in -dev..=dev {
            let mut i = leaves_a.index_p(V3s16::new(-dev, yy, zz)) as usize;
            let mut ia = leaves_a.index_p(V3s16::new(-dev, yy + 1, zz)) as usize;
            for _xx in -dev..=dev {
                if pr.range(0, 20).unwrap_or(0) <= 19 - i32::from(dev) {
                    leaves_d[i] = 1;
                    leaves_d[ia] = 2;
                }
                i += 1;
                ia += 1;
            }
        }
        dev -= 1;
    }

    // Blit leaves to vmanip
    for z in leaves_a.min_edge.z..=leaves_a.max_edge.z {
        for y in leaves_a.min_edge.y..=leaves_a.max_edge.y {
            let pmin = V3s16::new(leaves_a.min_edge.x, y, z);
            let mut i = leaves_a.index_p(pmin) as usize;
            let mut vi = vmanip.vm.m_area.index(pmin.x + p1.x, pmin.y + p1.y, pmin.z + p1.z) as usize;
            for x in leaves_a.min_edge.x..=leaves_a.max_edge.x {
                let p = V3s16::new(x, y, z);
                let pp = V3s16::new(p.x + p1.x, p.y + p1.y, p.z + p1.z);
                if vmanip.vm.m_area.contains(pp)
                    && (vmanip.vm.m_data[vi].get_content() == CONTENT_AIR
                        || vmanip.vm.m_data[vi].get_content() == CONTENT_IGNORE
                        || vmanip.vm.m_data[vi] == snownode)
                {
                    if leaves_d[i] == 1 {
                        vmanip.vm.m_data[vi] = leavesnode;
                    } else if leaves_d[i] == 2 {
                        vmanip.vm.m_data[vi] = snownode;
                    }
                }
                vi += 1;
                i += 1;
            }
        }
    }
}

/// `treegen::make_ltree`: build an L-System tree on the vmanip.
pub fn make_ltree(vmanip: &mut MmVManip, p0: V3s16, tree_definition: &TreeDef) -> TreegenError {
    let seed: i32;
    if tree_definition.explicit_seed {
        seed = tree_definition.seed + 14002;
    } else {
        // use the tree position to seed PRNG
        seed = i32::from(p0.x) * 2 + i32::from(p0.y) * 4 + i32::from(p0.z);
    }
    let mut ps = PseudoRandom::new(seed);

    // chance of inserting abcd rules
    const PROP_A: i32 = 9;
    const PROP_B: i32 = 8;
    const PROP_C: i32 = 7;
    const PROP_D: i32 = 6;

    // randomize tree growth level, minimum=2
    let mut iterations = tree_definition.iterations;
    if tree_definition.iterations_random_level > 0 {
        iterations -= ps
            .range(0, tree_definition.iterations_random_level)
            .unwrap_or(0);
    }
    if iterations < 2 {
        iterations = 2;
    }

    const MAX_ANGLE_OFFSET: i16 = 5;
    let angle_in_radians = tree_definition.angle as f32 * core::f32::consts::PI / 180.0;
    let angle_offset_in_radians =
        ((ps.range(0, 1).unwrap_or(0) as i16) % MAX_ANGLE_OFFSET) as f32 * core::f32::consts::PI
            / 180.0;

    // initialize rotation matrix, position and stacks for branches
    let mut rotation = TreeMatrix4::identity();
    set_rotation_axis_radians(&mut rotation, core::f32::consts::PI / 2.0, V3f::new(0.0, 0.0, 1.0));
    let mut position = V3f::new(p0.x as f32, p0.y as f32, p0.z as f32);
    let mut stack_orientation: Vec<TreeMatrix4> = Vec::new();
    let mut stack_position: Vec<V3f> = Vec::new();

    // generate axiom
    let mut axiom = tree_definition.initial_axiom.clone();
    for _i in 0..iterations {
        let mut temp = String::new();
        for axiom_char in axiom.chars() {
            match axiom_char {
                'A' => temp.push_str(&tree_definition.rules_a),
                'B' => temp.push_str(&tree_definition.rules_b),
                'C' => temp.push_str(&tree_definition.rules_c),
                'D' => temp.push_str(&tree_definition.rules_d),
                'a' => {
                    if PROP_A >= ps.range(1, 10).unwrap_or(1) {
                        temp.push_str(&tree_definition.rules_a);
                    }
                }
                'b' => {
                    if PROP_B >= ps.range(1, 10).unwrap_or(1) {
                        temp.push_str(&tree_definition.rules_b);
                    }
                }
                'c' => {
                    if PROP_C >= ps.range(1, 10).unwrap_or(1) {
                        temp.push_str(&tree_definition.rules_c);
                    }
                }
                'd' => {
                    if PROP_D >= ps.range(1, 10).unwrap_or(1) {
                        temp.push_str(&tree_definition.rules_d);
                    }
                }
                _ => temp.push(axiom_char),
            }
        }
        axiom = temp;
    }

    // Add trunk nodes below a wide trunk to avoid gaps when tree is on sloping ground
    if tree_definition.trunk_type == "double" {
        tree_trunk_placement(
            vmanip,
            V3f::new(position.x + 1.0, position.y - 1.0, position.z),
            tree_definition,
        );
        tree_trunk_placement(
            vmanip,
            V3f::new(position.x, position.y - 1.0, position.z + 1.0),
            tree_definition,
        );
        tree_trunk_placement(
            vmanip,
            V3f::new(position.x + 1.0, position.y - 1.0, position.z + 1.0),
            tree_definition,
        );
    } else if tree_definition.trunk_type == "crossed" {
        tree_trunk_placement(
            vmanip,
            V3f::new(position.x + 1.0, position.y - 1.0, position.z),
            tree_definition,
        );
        tree_trunk_placement(
            vmanip,
            V3f::new(position.x - 1.0, position.y - 1.0, position.z),
            tree_definition,
        );
        tree_trunk_placement(
            vmanip,
            V3f::new(position.x, position.y - 1.0, position.z + 1.0),
            tree_definition,
        );
        tree_trunk_placement(
            vmanip,
            V3f::new(position.x, position.y - 1.0, position.z - 1.0),
            tree_definition,
        );
    }

    /*
        build tree out of generated axiom

        Key for Special L-System Symbols used in Axioms

          G  - move forward one unit with the pen up
          F  - move forward one unit with the pen down drawing trunks and branches
          f  - move forward one unit with the pen down drawing leaves (100% chance)
          T  - move forward one unit with the pen down drawing trunks only
          R  - move forward one unit with the pen down placing fruit
          A/B/C/D    - replace with rules set A/B/C/D
          a/b/c/d    - replace with rules set A/B/C/D, chance 90/80/70/60%
          +/- - yaw the turtle right/left by angle degrees
          &/^ - pitch the turtle down/up by angle degrees
          // * - roll the turtle right/left by angle degrees
          [ ] - save in stack / recover from stack current state info
    */

    for axiom_char in axiom.chars() {
        let mut temp_rotation = TreeMatrix4::identity();
        let dir;
        match axiom_char {
            'G' => {
                dir = transpose_matrix(&rotation, V3f::new(1.0, 0.0, 0.0));
                position = V3f::new(position.x + dir.x, position.y + dir.y, position.z + dir.z);
                continue;
            }
            'T' => {
                tree_trunk_placement(
                    vmanip,
                    V3f::new(position.x, position.y, position.z),
                    tree_definition,
                );
                if tree_definition.trunk_type == "double" && !tree_definition.thin_branches {
                    tree_trunk_placement(
                        vmanip,
                        V3f::new(position.x + 1.0, position.y, position.z),
                        tree_definition,
                    );
                    tree_trunk_placement(
                        vmanip,
                        V3f::new(position.x, position.y, position.z + 1.0),
                        tree_definition,
                    );
                    tree_trunk_placement(
                        vmanip,
                        V3f::new(position.x + 1.0, position.y, position.z + 1.0),
                        tree_definition,
                    );
                } else if tree_definition.trunk_type == "crossed" && !tree_definition.thin_branches {
                    tree_trunk_placement(
                        vmanip,
                        V3f::new(position.x + 1.0, position.y, position.z),
                        tree_definition,
                    );
                    tree_trunk_placement(
                        vmanip,
                        V3f::new(position.x - 1.0, position.y, position.z),
                        tree_definition,
                    );
                    tree_trunk_placement(
                        vmanip,
                        V3f::new(position.x, position.y, position.z + 1.0),
                        tree_definition,
                    );
                    tree_trunk_placement(
                        vmanip,
                        V3f::new(position.x, position.y, position.z - 1.0),
                        tree_definition,
                    );
                }
                dir = transpose_matrix(&rotation, V3f::new(1.0, 0.0, 0.0));
                position = V3f::new(position.x + dir.x, position.y + dir.y, position.z + dir.z);
                continue;
            }
            'F' => {
                tree_trunk_placement(
                    vmanip,
                    V3f::new(position.x, position.y, position.z),
                    tree_definition,
                );
                if (stack_orientation.is_empty()
                    && tree_definition.trunk_type == "double")
                    || (!stack_orientation.is_empty()
                        && tree_definition.trunk_type == "double"
                        && !tree_definition.thin_branches)
                {
                    tree_trunk_placement(
                        vmanip,
                        V3f::new(position.x + 1.0, position.y, position.z),
                        tree_definition,
                    );
                    tree_trunk_placement(
                        vmanip,
                        V3f::new(position.x, position.y, position.z + 1.0),
                        tree_definition,
                    );
                    tree_trunk_placement(
                        vmanip,
                        V3f::new(position.x + 1.0, position.y, position.z + 1.0),
                        tree_definition,
                    );
                } else if (stack_orientation.is_empty()
                    && tree_definition.trunk_type == "crossed")
                    || (!stack_orientation.is_empty()
                        && tree_definition.trunk_type == "crossed"
                        && !tree_definition.thin_branches)
                {
                    tree_trunk_placement(
                        vmanip,
                        V3f::new(position.x + 1.0, position.y, position.z),
                        tree_definition,
                    );
                    tree_trunk_placement(
                        vmanip,
                        V3f::new(position.x - 1.0, position.y, position.z),
                        tree_definition,
                    );
                    tree_trunk_placement(
                        vmanip,
                        V3f::new(position.x, position.y, position.z + 1.0),
                        tree_definition,
                    );
                    tree_trunk_placement(
                        vmanip,
                        V3f::new(position.x, position.y, position.z - 1.0),
                        tree_definition,
                    );
                }
                if !stack_orientation.is_empty() {
                    let size: i16 = 1;
                    for x in -size..=size {
                        for y in -size..=size {
                            for z in -size..=size {
                                if x.abs() == size && y.abs() == size && z.abs() == size {
                                    tree_leaves_placement(
                                        vmanip,
                                        V3f::new(
                                            position.x + x as f32 + 1.0,
                                            position.y + y as f32,
                                            position.z + z as f32,
                                        ),
                                        PseudoRandom::new(ps.next() as i32),
                                        tree_definition,
                                    );
                                    tree_leaves_placement(
                                        vmanip,
                                        V3f::new(
                                            position.x + x as f32 - 1.0,
                                            position.y + y as f32,
                                            position.z + z as f32,
                                        ),
                                        PseudoRandom::new(ps.next() as i32),
                                        tree_definition,
                                    );
                                    tree_leaves_placement(
                                        vmanip,
                                        V3f::new(
                                            position.x + x as f32,
                                            position.y + y as f32,
                                            position.z + z as f32 + 1.0,
                                        ),
                                        PseudoRandom::new(ps.next() as i32),
                                        tree_definition,
                                    );
                                    tree_leaves_placement(
                                        vmanip,
                                        V3f::new(
                                            position.x + x as f32,
                                            position.y + y as f32,
                                            position.z + z as f32 - 1.0,
                                        ),
                                        PseudoRandom::new(ps.next() as i32),
                                        tree_definition,
                                    );
                                }
                            }
                        }
                    }
                }
                dir = transpose_matrix(&rotation, V3f::new(1.0, 0.0, 0.0));
                position = V3f::new(position.x + dir.x, position.y + dir.y, position.z + dir.z);
                continue;
            }
            'f' => {
                tree_single_leaves_placement(
                    vmanip,
                    V3f::new(position.x, position.y, position.z),
                    PseudoRandom::new(ps.next() as i32),
                    tree_definition,
                );
                dir = transpose_matrix(&rotation, V3f::new(1.0, 0.0, 0.0));
                position = V3f::new(position.x + dir.x, position.y + dir.y, position.z + dir.z);
                continue;
            }
            'R' => {
                tree_fruit_placement(
                    vmanip,
                    V3f::new(position.x, position.y, position.z),
                    tree_definition,
                );
                dir = transpose_matrix(&rotation, V3f::new(1.0, 0.0, 0.0));
                position = V3f::new(position.x + dir.x, position.y + dir.y, position.z + dir.z);
                continue;
            }

            // turtle orientation commands
            '[' => {
                stack_orientation.push(rotation);
                stack_position.push(position);
                continue;
            }
            ']' => {
                if stack_orientation.is_empty() {
                    return TreegenError::UnbalancedBrackets;
                }
                rotation = stack_orientation.pop().unwrap_or_else(|| panic!("empty stack"));
                position = stack_position.pop().unwrap_or_else(|| panic!("empty stack"));
                continue;
            }
            '+' => {
                set_rotation_axis_radians(
                    &mut temp_rotation,
                    angle_in_radians + angle_offset_in_radians,
                    V3f::new(0.0, 0.0, 1.0),
                );
                rotation = rotation.multiply(&temp_rotation);
            }
            '-' => {
                set_rotation_axis_radians(
                    &mut temp_rotation,
                    angle_in_radians + angle_offset_in_radians,
                    V3f::new(0.0, 0.0, -1.0),
                );
                rotation = rotation.multiply(&temp_rotation);
            }
            '&' => {
                set_rotation_axis_radians(
                    &mut temp_rotation,
                    angle_in_radians + angle_offset_in_radians,
                    V3f::new(0.0, 1.0, 0.0),
                );
                rotation = rotation.multiply(&temp_rotation);
            }
            '^' => {
                set_rotation_axis_radians(
                    &mut temp_rotation,
                    angle_in_radians + angle_offset_in_radians,
                    V3f::new(0.0, -1.0, 0.0),
                );
                rotation = rotation.multiply(&temp_rotation);
            }
            '*' => {
                set_rotation_axis_radians(
                    &mut temp_rotation,
                    angle_in_radians,
                    V3f::new(1.0, 0.0, 0.0),
                );
                rotation = rotation.multiply(&temp_rotation);
            }
            '/' => {
                set_rotation_axis_radians(
                    &mut temp_rotation,
                    angle_in_radians,
                    V3f::new(-1.0, 0.0, 0.0),
                );
                rotation = rotation.multiply(&temp_rotation);
            }
            _ => continue,
        }
    }

    TreegenError::Success
}

/// `treegen::spawn_ltree`: Spawn L-System tree on the map via a VManip.
pub fn spawn_ltree(
    map_rc: &std::rc::Rc<std::cell::RefCell<crate::map::Map>>,
    p0: V3s16,
    tree_definition: &TreeDef,
) -> TreegenError {
    let mut vmanip = MmVManip::with_map(std::rc::Rc::clone(map_rc));
    let tree_blockp = crate::mapgen_base::get_node_block_pos(p0);

    vmanip.initial_emerge(
        V3s16::new(tree_blockp.x - 1, tree_blockp.y - 1, tree_blockp.z - 1),
        V3s16::new(tree_blockp.x + 1, tree_blockp.y + 3, tree_blockp.z + 1),
        true,
    );
    let e = make_ltree(&mut vmanip, p0, tree_definition);
    if e != TreegenError::Success {
        return e;
    }

    let modified = vmanip.blit_back_all(true);

    // Send a MEET_OTHER event
    let set: BTreeSet<V3s16> = modified.into_iter().collect();
    dispatch_meet_other(&mut map_rc.borrow_mut(), &set);
    TreegenError::Success
}

/// Global PRNG use by V6 tree placement (`myrand()`).
pub fn random_seed_for_tree() -> i32 {
    myrand() as i32
}

/// MAP_BLOCKSIZE re-export used in tests
pub const TREEGEN_MAP_BLOCKSIZE: i16 = MAP_BLOCKSIZE;
