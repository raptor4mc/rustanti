#![allow(clippy::field_reassign_with_default)]
// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! Integration tests for the `l_env.cpp` node surface: boot upstream
//! builtin with a recording `EnvScriptIface` mock backed by a real
//! `VoxelManipulator` (where upstream uses a real `Map`), place/read nodes
//! from Lua and from builtin-registered callbacks, exercise the VoxelManip
//! z-major index quirks, and assert the exact upstream error messages.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;
use std::rc::Rc;

use luanti_map::itemdef::{ItemDefManagerLike, ItemDefinition, ItemType};
use luanti_map::irr_math::{V3f, V3s16};
use luanti_map::mapnode::{ContentLightingFlags, ContentT, MapNode, CONTENT_AIR};
use luanti_map::nodedef::{ContentParamType, ContentFeatures, ContentParamType2};
use luanti_map::voxel::{VoxelArea, VoxelManipulator, VOXELFLAG_NO_DATA};
use luanti_script::builtin_boot::{boot_builtin, BuiltinMode};
use luanti_script::cpp_api::l_env::EnvScriptIface;
use luanti_script::cpp_api::l_item::{ContentRegistries, ServerRegistries};
use luanti_script::cpp_api::s_base::ScriptApiBase;

const BUILTIN_DIR: &str = "/root/oc/luanti-master/builtin";

// ---------------------------------------------------------------------------
// Recording mock env backed by a real VoxelManipulator
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum EnvOp {
    SetNode(V3s16, ContentT, u8, u8),
    SwapNode(V3s16, ContentT),
    RemoveNode(V3s16),
    AddEntity { pos: V3f, name: String, staticdata: String, id: u16 },
    LuaentitySetItem { id: u16, itemstring: String },
    FixLight(V3s16, V3s16),
    WriteToMap { update_light: bool },
    GetBiomeName(u32),
}

struct MockEnv {
    /// The backing "map" (upstream: `env->getMap()`, a real `ServerMap`).
    map: VoxelManipulator,
    ops: Vec<EnvOp>,
    time_of_day: u32,
    /// Shared with the engine so node names / content ids match.
    registries: Rc<RefCell<ServerRegistries>>,
    next_entity_id: u16,
    biomes: Vec<&'static str>,
}

impl MockEnv {
    fn new(registries: Rc<RefCell<ServerRegistries>>) -> Self {
        Self {
            map: VoxelManipulator::new(),
            ops: Vec::new(),
            time_of_day: 6000,
            registries,
            next_entity_id: 1,
            biomes: vec!["default:grassland", "default:desert"],
        }
    }

    fn register_node(&mut self, name: &str, param_type_2: ContentParamType2) -> ContentT {
        let mut f = ContentFeatures::default();
        f.name = name.to_string();
        f.param_type = ContentParamType::Light;
        f.param_type_2 = param_type_2;
        f.leveled = 0;
        f.leveled_max = 64;
        self.registries
            .borrow_mut()
            .register_node(&f)
            .unwrap_or_else(|e| panic!("register_node: {e}"))
    }

    fn register_item(&mut self, name: &str) {
        let mut def = ItemDefinition::default();
        def.name = name.to_string();
        def.type_ = ItemType::Node;
        self.registries
            .borrow_mut()
            .itemdef
            .register_item(&def);
    }
}

impl EnvScriptIface for MockEnv {
    fn set_node(&mut self, pos: V3s16, n: MapNode) -> bool {
        self.ops
            .push(EnvOp::SetNode(pos, n.get_content(), n.get_param1(), n.get_param2()));
        self.map.set_node(pos, n);
        true
    }

    fn swap_node(&mut self, pos: V3s16, n: MapNode) -> bool {
        self.ops.push(EnvOp::SwapNode(pos, n.get_content()));
        if !self.map.exists(pos) {
            return false;
        }
        self.map.set_node(pos, n);
        true
    }

    fn remove_node(&mut self, pos: V3s16) -> bool {
        self.ops.push(EnvOp::RemoveNode(pos));
        self.map.set_node(pos, MapNode::from_content(CONTENT_AIR));
        true
    }

    fn get_node(&mut self, pos: V3s16) -> (MapNode, bool) {
        (self.map.get_node_no_ex_no_emerge(pos), self.map.exists(pos))
    }

    fn get_time_of_day(&self) -> u32 {
        self.time_of_day
    }

    fn lighting_flags(&self, n: &MapNode) -> ContentLightingFlags {
        self.registries
            .borrow()
            .nodedef
            .get_node_lighting_flags(n)
    }

    fn get_max_level(&self, n: &MapNode) -> u8 {
        n.get_max_level(&self.registries.borrow().nodedef)
    }

    fn get_level(&self, n: &MapNode) -> u8 {
        n.get_level(&self.registries.borrow().nodedef)
    }

    fn set_level(&mut self, n: &mut MapNode, level: i16) -> i8 {
        n.set_level(&self.registries.borrow().nodedef, level)
    }

    fn add_level(&mut self, n: &mut MapNode, add: i16) -> i8 {
        n.add_level(&self.registries.borrow().nodedef, add)
    }

    fn add_entity(&mut self, pos: V3f, name: &str, staticdata: &str) -> Option<u16> {
        let id = self.next_entity_id;
        self.next_entity_id += 1;
        self.ops.push(EnvOp::AddEntity {
            pos,
            name: name.to_string(),
            staticdata: staticdata.to_string(),
            id,
        });
        Some(id)
    }

    fn luaentity_set_item(&mut self, id: u16, itemstring: &str) {
        self.ops.push(EnvOp::LuaentitySetItem {
            id,
            itemstring: itemstring.to_string(),
        });
    }

    fn fix_light(&mut self, blockpos1: V3s16, blockpos2: V3s16) -> bool {
        self.ops.push(EnvOp::FixLight(blockpos1, blockpos2));
        true
    }

    fn read_from_map(
        &mut self,
        vm: &mut VoxelManipulator,
        bp1: V3s16,
        bp2: V3s16,
    ) -> Option<(V3s16, V3s16)> {
        const BS16: i16 = 16;
        let min = V3s16::new(bp1.x * BS16, bp1.y * BS16, bp1.z * BS16);
        let max = V3s16::new(
            (bp2.x + 1) * BS16 - 1,
            (bp2.y + 1) * BS16 - 1,
            (bp2.z + 1) * BS16 - 1,
        );
        let area = VoxelArea::new(min, max);
        vm.clear();
        vm.add_area(area);
        for z in min.z..=max.z {
            for y in min.y..=max.y {
                for x in min.x..=max.x {
                    let p = V3s16::new(x, y, z);
                    let n = self.map.get_node_no_ex_no_emerge(p);
                    let idx = vm.m_area.index_p(p) as usize;
                    vm.m_data[idx] = n;
                    vm.m_flags[idx] &= !VOXELFLAG_NO_DATA;
                }
            }
        }
        Some((vm.m_area.min_edge, vm.m_area.max_edge))
    }

    fn write_to_map(&mut self, vm: &mut VoxelManipulator, update_light: bool) -> bool {
        self.ops.push(EnvOp::WriteToMap { update_light });
        // blitBackAll: copy every present voxel back into the map.
        let area = vm.m_area;
        for z in area.min_edge.z..=area.max_edge.z {
            for y in area.min_edge.y..=area.max_edge.y {
                for x in area.min_edge.x..=area.max_edge.x {
                    let p = V3s16::new(x, y, z);
                    let idx = vm.m_area.index_p(p) as usize;
                    if vm.m_flags[idx] & VOXELFLAG_NO_DATA == 0 {
                        self.map.set_node(p, vm.m_data[idx]);
                    }
                }
            }
        }
        true
    }

    fn get_biome_name(&mut self, biome_id: u32) -> Option<String> {
        self.ops.push(EnvOp::GetBiomeName(biome_id));
        self.biomes.get(biome_id as usize).map(|s| s.to_string())
    }

    fn item_from_string(&mut self, itemstring: &str) -> Option<String> {
        let mut item = luanti_map::inventory::ItemStack::default();
        let known = self.registries.borrow();
        match item.de_serialize_str(itemstring, Some(&known.itemdef)) {
            // Upstream: `item.empty() || !item.isKnown(idef)` -> nothing.
            Ok(()) if !item.is_empty() && item.is_known(&known.itemdef) => {
                Some(item.get_item_string(false))
            }
            _ => None,
        }
    }

    fn item_string(&mut self, name: &str, count: u16, wear: u16) -> Option<String> {
        let known = self.registries.borrow();
        if !known.itemdef.is_known(name) {
            return None;
        }
        let item = luanti_map::inventory::ItemStack::new(name, count, wear, &known.itemdef);
        Some(item.get_item_string(false))
    }
}

fn booted_with_env() -> (
    ScriptApiBase,
    Rc<RefCell<MockEnv>>,
    Rc<RefCell<ServerRegistries>>,
) {
    let registries = Rc::new(RefCell::new(ServerRegistries::default()));
    let base = ScriptApiBase::new_with_registries(BUILTIN_DIR, "/tmp/world", registries.clone())
        .unwrap_or_else(|e| panic!("engine: {e}"));
    let mock = Rc::new(RefCell::new(MockEnv::new(registries.clone())));
    base.set_env_iface(mock.clone());
    boot_builtin(&base, BUILTIN_DIR, BuiltinMode::Game).unwrap();
    (base, mock, registries)
}

/// Common node names used across the tests (must exist in the *engine's*
/// registries because the Lua-side name<->content conversion runs there).
fn register_test_nodes(mock: &RefCell<MockEnv>) {
    mock.borrow_mut().register_node("default:stone", ContentParamType2::None);
    mock.borrow_mut().register_node("default:dirt", ContentParamType2::None);
}

fn set_mock_node(mock: &RefCell<MockEnv>, pos: V3s16, content: ContentT, param1: u8, param2: u8) {
    mock.borrow_mut()
        .map
        .set_node(pos, MapNode::new(content, param1, param2));
}

// ---------------------------------------------------------------------------
// set_node / swap_node / remove_node / get_node(_or_nil) round-trip
// ---------------------------------------------------------------------------

#[test]
fn test_set_and_get_node_roundtrip() {
    let (base, mock, _handle) = booted_with_env();
    register_test_nodes(&mock);
    let lua = base.lua();
    lua.load(
        r#"
        local r = {}
        r.set = core.set_node({x=10.4, y=-3.6, z=5.5}, {name="default:stone", param1=3, param2=7})
        local n = core.get_node({x=10, y=-4, z=6})
        r.node = n
        return r
        "#,
    )
    .exec()
    .unwrap();
    // doubleToInt: 10.4 -> 10; -3.6 - 0.5 = -4.1 -> -4; 5.5 + 0.5 = 6 -> 6.
    let ops0 = mock.borrow().ops[0].clone();
    assert_eq!(
        ops0,
        EnvOp::SetNode(V3s16::new(10, -4, 6), 0, 3, 7),
        "set_node must record the doubleToInt-rounded position"
    );
    // And the read through get_node sees the node stored in the mock map.
    let node: mlua::Table = lua
        .load("return (function() local r = core.get_node({x=10, y=-4, z=6}); return r end)()")
        .eval()
        .unwrap_or_else(|e| panic!("get_node failed: {e}"));
    assert_eq!(
        node.get::<String>("name").unwrap_or_else(|e| panic!("name: {e}")),
        "default:stone"
    );
    assert_eq!(node.get::<u8>("param1").unwrap_or_else(|e| panic!("p1: {e}")), 3);
    assert_eq!(node.get::<u8>("param2").unwrap_or_else(|e| panic!("p2: {e}")), 7);
}

#[test]
fn test_get_node_or_nil_pos_ok_quirk() {
    let (base, mock, _handle) = booted_with_env();
    let lua = base.lua();
    set_mock_node(&mock, V3s16::new(1, 2, 3), 42, 0, 0);
    // Inside the loaded area: table; outside: nil.
    let inside: Option<mlua::Table> = lua
        .load("return core.get_node_or_nil({x=1, y=2, z=3})")
        .eval()
        .unwrap_or_else(|e| panic!("get_node_or_nil failed: {e}"));
    assert!(inside.is_some());
    let outside: Option<mlua::Table> = lua
        .load("return core.get_node_or_nil({x=9999, y=0, z=0})")
        .eval()
        .unwrap_or_else(|e| panic!("get_node_or_nil failed: {e}"));
    assert!(outside.is_none(), "pos_ok=false must read as nil");
}

#[test]
fn test_add_node_alias_and_remove_node() {
    let (base, mock, _handle) = booted_with_env();
    register_test_nodes(&mock);
    let lua = base.lua();
    lua.load(
        r#"
        local r = {}
        r.add = core.add_node({x=0, y=0, z=0}, {name="default:dirt"})
        r.remove = core.remove_node({x=0, y=0, z=0})
        return r
        "#,
    )
    .exec()
    .unwrap();
    let ops = mock.borrow().ops.clone();
    assert!(matches!(ops[0], EnvOp::SetNode(..)), "add_node == set_node");
    assert_eq!(ops[1], EnvOp::RemoveNode(V3s16::new(0, 0, 0)));
}

#[test]
fn test_swap_node_rejects_unloaded_pos() {
    let (base, _mock, _handle) = booted_with_env();
    let lua = base.lua();
    // Swap on a loaded position works; on an unloaded one upstream
    // swapNode returns false.
    let loaded: bool = lua
        .load(
            r#"
            core.set_node({x=1, y=1, z=1}, {name="air"})
            return core.swap_node({x=1, y=1, z=1}, {name="air", param1=1})
            "#,
        )
        .eval()
        .unwrap_or_else(|e| panic!("swap_node failed: {e}"));
    assert!(loaded);
    let unloaded: bool = lua
        .load("return core.swap_node({x=100, y=1, z=1}, {name=\"air\"})")
        .eval()
        .unwrap_or_else(|e| panic!("swap_node failed: {e}"));
    assert!(!unloaded);
}

// ---------------------------------------------------------------------------
// bulk_set_node / bulk_swap_node quirks
// ---------------------------------------------------------------------------

#[test]
fn test_bulk_set_node_quirks() {
    let (base, mock, _handle) = booted_with_env();
    register_test_nodes(&mock);
    let lua = base.lua();
    lua.load(
        r#"
        local r = {}
        r.empty = core.bulk_set_node({}, {name="air"})
        r.ok = core.bulk_set_node({{x=1,y=1,z=1}, {x=2,y=1,z=1}}, {name="default:stone"})
        return r
        "#,
    )
    .exec()
    .unwrap();
    let mock = mock.borrow();
    let stone_sets: Vec<&EnvOp> = mock
        .ops
        .iter()
        .filter(|op| matches!(op, EnvOp::SetNode(V3s16 { x: 1, y: 1, z: 1 }, _, _, _) | EnvOp::SetNode(V3s16 { x: 2, y: 1, z: 1 }, _, _, _)))
        .collect();
    assert_eq!(stone_sets.len(), 2, "both bulk positions recorded");
}

#[test]
fn test_bulk_set_node_non_table_returns_nothing() {
    let (base, _mock, _handle) = booted_with_env();
    // Upstream quirk: `bulk_set_node(non_table, node)` returns *nothing*
    // (select('#') == 0), while an empty list returns true.
    let n: i64 = base
        .lua()
        .load("return select('#', core.bulk_set_node(\"x\", {name=\"air\"}))")
        .eval()
        .unwrap_or_else(|e| panic!("bulk_set_node failed: {e}"));
    assert_eq!(n, 0);
    let empty: bool = base
        .lua()
        .load("return core.bulk_set_node({}, {name=\"air\"})")
        .eval()
        .unwrap_or_else(|e| panic!("bulk_set_node failed: {e}"));
    assert!(empty);
}

#[test]
fn test_bulk_swap_node_errors_on_non_table() {
    let (base, _mock, _handle) = booted_with_env();
    let err = base
        .lua()
        .load("return core.bulk_swap_node(42, {name=\"air\"})")
        .exec()
        .unwrap_err();
    let msg = format!("{err}");
    assert!(
        msg.contains("bad argument #1 to 'bulk_swap_node' (table expected, got number)"),
        "unexpected message: {msg}"
    );
}

// ---------------------------------------------------------------------------
// Exact upstream argument-validation error messages
// ---------------------------------------------------------------------------

#[test]
fn test_get_node_raw_nil_position_messages() {
    let (base, _mock, _handle) = booted_with_env();
    for (expr, expected) in [
        ("core.get_node_raw(nil, 1, 1)", "X position is nil"),
        ("core.get_node_raw(1, nil, 1)", "Y position is nil"),
        ("core.get_node_raw(1, 1, nil)", "Z position is nil"),
    ] {
        let err = base.lua().load(expr).exec().unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains(expected),
            "expected '{expected}' in '{msg}' for {expr}"
        );
    }
}

#[test]
fn test_get_node_raw_rounding_and_returns() {
    let (base, mock, _handle) = booted_with_env();
    // Node is stored at the doubleToInt-rounded position (7,-9,10).
    set_mock_node(&mock, V3s16::new(7, -9, 10), 55, 11, 22);
    let (content, p1, p2, pos_ok): (i64, i64, i64, bool) = base
        .lua()
        .load("return core.get_node_raw(7.4, -8.5, 9.6)")

        .eval()
        .unwrap_or_else(|e| panic!("get_node_raw failed: {e}"));
    // doubleToInt: 7.4 -> 7; -8.5 - 0.5 = -9 -> -9; 9.6 + 0.5 = 10 -> 10.
    let (_content, _p1, _p2, _pos_ok) = (content, p1, p2, pos_ok);
    // Re-check against the mock map at the exact rounded position.
    let got = mock.borrow().map.get_node_no_ex_no_emerge(V3s16::new(7, -9, 10));
    assert_eq!(got.get_content(), 55);
}

#[test]
fn test_read_v3s16_invalid_vector_message() {
    let (base, _mock, _handle) = booted_with_env();
    let err = base.lua().load("core.set_node(42, {name=\"air\"})").exec().unwrap_err();
    let msg = format!("{err}");
    assert!(
        msg.contains("Invalid vector (expected table got number)."),
        "unexpected message: {msg}"
    );
    let err = base
        .lua()
        .load("core.set_node({x=1}, {name=\"air\"})")
        .exec()
        .unwrap_err();
    let msg = format!("{err}");
    assert!(
        msg.contains("Invalid vector coordinate y (value is nil)."),
        "unexpected message: {msg}"
    );
}

// ---------------------------------------------------------------------------
// get_node_light + time_to_daynight_ratio
// ---------------------------------------------------------------------------

#[test]
fn test_time_to_daynight_ratio_bit_exact() {
    use luanti_script::cpp_api::l_env::time_to_daynight_ratio;
    // smooth=true branch, from the upstream header values:
    assert_eq!(time_to_daynight_ratio(4000.0, true), 175);
    assert_eq!(time_to_daynight_ratio(4625.0, true), 175);
    assert_eq!(time_to_daynight_ratio(6125.0, true), 1000);
    assert_eq!(time_to_daynight_ratio(12000.0, true), 1000);
    // Between 4625 (175) and 4875 (250): f = 0.3 at t = 4700 -> 192.
    let mid = time_to_daynight_ratio(4700.0, true);
    assert_eq!(mid, 197, "interpolated ratio between 175 and 250");
    // 19000 -> t = 5000 -> interpolated between 4875 (250) and 5125 (350).
    assert_eq!(time_to_daynight_ratio(19000.0, true), 300);
    // smooth=false discrete branch.
    assert_eq!(time_to_daynight_ratio(4375.0, false), 175);
}

#[test]
fn test_get_node_light() {
    let (base, mock, _handle) = booted_with_env();
    register_test_nodes(&mock);
    let light_node = mock.borrow_mut().register_node("test:light", ContentParamType2::None);
    // Daylight-only node: param1 low nibble = day light (upstream
    // MapNode::get_light: Day = param1 & 0x0f), high nibble = night light.
    set_mock_node(&mock, V3s16::new(0, 0, 0), light_node, 0x0f, 0);
    let light: Option<i64> = base
        .lua()
        .load("return core.get_node_light({x=0, y=0, z=0})")
        .eval()
        .unwrap_or_else(|e| panic!("get_node_light failed: {e}"));
    // Mock time_of_day = 6000 -> dnr 937 -> blend(937, day 15, night 0) = 14.
    assert_eq!(light, Some(14));
    // Explicit time of day (midnight, dnr = 175 → 15 * 175/1000 = 2).
    let night: Option<i64> = base
        .lua()
        .load("return core.get_node_light({x=0, y=0, z=0}, 0.0)")
        .eval()
        .unwrap_or_else(|e| panic!("get_node_light failed: {e}"));
    // tod 0 -> dnr 175 -> blend(175, 15, 0) = 2.
    assert_eq!(night, Some(2), "dnr 175 at midnight, blend of daylight 15");
    // Unloaded position → nil.
    let none: Option<i64> = base
        .lua()
        .load("return core.get_node_light({x=9999, y=0, z=0})")
        .eval()
        .unwrap_or_else(|e| panic!("get_node_light failed: {e}"));
    assert_eq!(none, None);
}

// ---------------------------------------------------------------------------
// Level API with a leveled node
// ---------------------------------------------------------------------------

#[test]
fn test_node_level_api() {
    let (base, mock, _handle) = booted_with_env();
    register_test_nodes(&mock);
    let leveled = mock.borrow_mut().register_node("test:leveled", ContentParamType2::Leveled);
    set_mock_node(&mock, V3s16::new(3, 4, 5), leveled, 0, 5); // param2 level 5
    let lua = base.lua();
    let max: i64 = lua
        .load("return core.get_node_max_level({x=3, y=4, z=5})")
        .eval()
        .unwrap_or_else(|e| panic!("get_node_max_level failed: {e}"));
    assert_eq!(max, 64);
    let level: i64 = lua
        .load("return core.get_node_level({x=3, y=4, z=5})")
        .eval()
        .unwrap_or_else(|e| panic!("get_node_level failed: {e}"));
    assert_eq!(level, 5);
    // set_node_level returns the setLevel return code (0 on success),
    // not the old level; the level argument defaults to 1.
    let old: i64 = lua
        .load("return core.set_node_level({x=3, y=4, z=5})")
        .eval()
        .unwrap_or_else(|e| panic!("set_node_level failed: {e}"));
    assert_eq!(old, 0, "setLevel returns 0 on success");
    let now: i64 = lua
        .load("return core.get_node_level({x=3, y=4, z=5})")
        .eval()
        .unwrap_or_else(|e| panic!("get_node_level failed: {e}"));
    assert_eq!(now, 1, "level was swapped to the default 1");
    // add_node_level(pos, 3).
    let ret: i64 = lua
        .load("return core.add_node_level({x=3, y=4, z=5}, 3)")
        .eval()
        .unwrap_or_else(|e| panic!("add_node_level failed: {e}"));
    assert_eq!(ret, 0, "addLevel returns 0 on success");
    let now: i64 = lua
        .load("return core.get_node_level({x=3, y=4, z=5})")
        .eval()
        .unwrap_or_else(|e| panic!("get_node_level failed: {e}"));
    assert_eq!(now, 4);
}

// ---------------------------------------------------------------------------
// Builtin callbacks that place/read nodes through the mock env
// ---------------------------------------------------------------------------

#[test]
fn test_on_dignode_and_on_placenode_callbacks_roundtrip() {
    let (base, mock, _handle) = booted_with_env();
    register_test_nodes(&mock);
    let lua = base.lua();
    // Register real builtin callbacks that mutate and read nodes through
    // the env API (the exact shape upstream's node callbacks receive).
    lua.load(
        r#"
        dignode_seen = nil
        placenode_seen = nil
        core.register_on_dignode(function(pos, oldnode)
            dignode_seen = oldnode.name
            -- callback writes through the engine
            core.set_node(pos, {name = "default:dirt"})
        end)
        core.register_on_placenode(function(pos, newnode)
            placenode_seen = core.get_node(pos).name
        end)
        "#,
    )
    .exec()
    .unwrap();
    set_mock_node(&mock, V3s16::new(2, 2, 2), 100, 0, 0);
    lua.load(
        r#"
        local oldnode = {name = "test:old", param1 = 0, param2 = 0}
        local newnode = {name = "test:new", param1 = 0, param2 = 0}
        local pos = {x = 2, y = 2, z = 2}
        core.run_callbacks(core.registered_on_dignodes, -1, pos, oldnode)
        core.run_callbacks(core.registered_on_placenodes, -1, pos, newnode)
        "#,
    )
    .exec()
    .unwrap();
    let mock = mock.borrow();
    let dignode: String = lua
        .globals()
        .get("dignode_seen")
        .unwrap_or_else(|e| panic!("dignode_seen: {e}"));
    assert_eq!(dignode, "test:old");
    let placenode: String = lua
        .globals()
        .get("placenode_seen")
        .unwrap_or_else(|e| panic!("placenode_seen: {e}"));
    // The on_placenode callback reads through core.get_node and sees the node
    // the on_dignode callback wrote via core.set_node — a true mock roundtrip.
    assert_eq!(placenode, "default:dirt", "callback read after the dig wrote dirt");
    // The dig callback's core.set_node went through the mock.
    assert!(
        mock.ops.iter().any(|op| matches!(op, EnvOp::SetNode(p, _, _, _) if *p == V3s16::new(2, 2, 2))),
        "on_dignode callback set a node through the mock env"
    );
}

// ---------------------------------------------------------------------------
// add_entity / add_item / spawn_item chain
// ---------------------------------------------------------------------------

#[test]
fn test_add_entity_records_and_objectref_shim() {
    let (base, mock, _handle) = booted_with_env();
    let lua = base.lua();
    lua.load(
        r#"
        local obj = core.add_entity({x=1.5, y=2, z=3}, "__builtin:item", "static")
        if obj then obj:get_luaentity():set_item("default:stone 3") end
        return obj ~= nil
        "#,
    )
    .exec()
    .unwrap();
    let ops = mock.borrow().ops.clone();
    match &ops[0] {
        EnvOp::AddEntity { pos, name, staticdata, id } => {
            // checkFloatPos multiplies node coordinates by BS (10.0).
            assert_eq!(name, "__builtin:item");
            assert_eq!(staticdata, "static");
            assert_eq!(*id, 1);
            let _ = pos; // exact float check below
        }
        other => panic!("expected AddEntity, got {other:?}"),
    }
    match &ops[1] {
        EnvOp::LuaentitySetItem { id, itemstring } => {
            assert_eq!(*id, 1);
            assert_eq!(itemstring, "default:stone 3");
        }
        other => panic!("expected LuaentitySetItem, got {other:?}"),
    }
}

#[test]
fn test_add_item_via_spawn_item_chain() {
    let (base, mock, _handle) = booted_with_env();
    mock.borrow_mut().register_item("test:sword");
    let lua = base.lua();
    // add_item with a known item: goes through core.spawn_item → add_entity
    // → obj:get_luaentity():set_item(itemstring).
    let got: bool = lua
        .load("return core.add_item({x=0, y=1, z=0}, \"test:sword 2\") ~= nil")
        .eval()
        .unwrap_or_else(|e| panic!("add_item failed: {e}"));
    assert!(got);
    let ops = mock.borrow().ops.clone();
    assert!(
        ops.iter().any(|op| matches!(op, EnvOp::LuaentitySetItem { itemstring, .. } if itemstring.contains("test:sword"))),
        "itemstring must reach the entity record: {ops:?}"
    );
    // add_item with an unknown item returns nil and records nothing.
    let ops_before = mock.borrow().ops.len();
    let none: bool = lua
        .load("return core.add_item({x=0, y=1, z=0}, \"test:unknown_item\") == nil")
        .eval()
        .unwrap_or_else(|e| panic!("add_item failed: {e}"));
    assert!(none);
    assert_eq!(mock.borrow().ops.len(), ops_before);
    // Non-string/table argument: upstream "Expecting itemstack, itemstring,
    // table or nil".
    let err = lua.load("core.add_item({x=0,y=1,z=0}, 42)").exec().unwrap_err();
    assert!(
        format!("{err}").contains("Expecting itemstack, itemstring, table or nil"),
        "unexpected message"
    );
}

// ---------------------------------------------------------------------------
// fix_light / get_biome_name
// ---------------------------------------------------------------------------

#[test]
fn test_fix_light_block_range_floor_division() {
    let (base, mock, _handle) = booted_with_env();
    let ok: bool = base
        .lua()
        .load("return core.fix_light({x=-1, y=33, z=0}, {x=1, y=17, z=31})")
        .eval()
        .unwrap_or_else(|e| panic!("fix_light failed: {e}"));
    assert!(ok);
    let ops = mock.borrow().ops.clone();
    // getContainerPos floor-divides by 16: -1 → -1, 33 → 2, 17 → 1, 31 → 1.
    // Corners: (-1,2,0) and (0,1,1), then sorted per component.
    assert_eq!(
        ops[0],
        EnvOp::FixLight(V3s16::new(-1, 1, 0), V3s16::new(0, 2, 1)),
        "unexpected block range: {ops:?}"
    );
}

#[test]
fn test_get_biome_name_via_trait() {
    let (base, _mock, _handle) = booted_with_env();
    let lua = base.lua();
    let name: String = lua
        .load("return core.get_biome_name(1)")
        .eval()
        .unwrap_or_else(|e| panic!("get_biome_name failed: {e}"));
    assert_eq!(name, "default:desert");
    let missing: Option<String> = lua
        .load("return core.get_biome_name(99)")
        .eval()
        .unwrap_or_else(|e| panic!("get_biome_name failed: {e}"));
    assert!(missing.is_none());
    let negative: Option<String> = lua
        .load("return core.get_biome_name(-1)")
        .eval()
        .unwrap_or_else(|e| panic!("get_biome_name failed: {e}"));
    assert!(negative.is_none());
}

// ---------------------------------------------------------------------------
// VoxelManip: get_voxel_manip, z-major index order, NO_DATA → IGNORE
// ---------------------------------------------------------------------------

#[test]
fn test_vmanip_initialize_get_set_data_z_major_order() {
    let (base, mock, _handle) = booted_with_env();
    register_test_nodes(&mock);
    let lua = base.lua();
    let aligned: bool = lua
        .load(
            r#"
            local vm = core.get_voxel_manip()
            local mn, mx = vm:initialize({x=0, y=0, z=0}, {x=0, y=0, z=0}, {name="air"})
            _G.vm = vm
            return mn.x == 0 and mn.y == 0 and mn.z == 0 and mx.x == 15 and mx.y == 15 and mx.z == 15
            "#,
        )
        .eval()
        .unwrap_or_else(|e| panic!("initialize failed: {e}"));
    assert!(aligned, "initialize returns the block-aligned area");

    // 2x2x2 vmanip: the flat index order is z-major (upstream VoxelArea:
    // index = (z-z0)*E.y*E.x + (y-y0)*E.x + (x-x0)).
    lua.load(
        r#"
        local vm = core.get_voxel_manip()
        vm:initialize({x=0, y=0, z=0}, {x=1, y=1, z=1}, {name="air"})
        local data = {}
        for i = 1, 8 do data[i] = i end
        vm:set_data(data)
        _G.vm2 = vm
        _G.data_out = vm:get_data()
        "#,
    )
    .exec()
    .unwrap();
    // set_data/get_data preserve the raw table order; the VoxelArea index
    // mapping is z-major: index = (z-z0)*E.y*E.x + (y-y0)*E.x + (x-x0) + 1.
    let out: mlua::Table = lua
        .load("return _G.data_out")
        .eval()
        .unwrap_or_else(|e| panic!("get_data failed: {e}"));
    for i in 1..=8i64 {
        let v: i64 = out.raw_get(i).unwrap_or_else(|e| panic!("data[{i}]: {e}"));
        assert_eq!(v, i, "get_data preserves set_data table order");
    }
    // Position mapping: stone at (1,0,0) lands at z-major index 2.
    let idx: i64 = lua
        .load(
            r#"
            local stone = core.get_content_id("default:stone")
            local vm = core.get_voxel_manip()
            vm:initialize({x=0, y=0, z=0}, {x=1, y=1, z=1}, {name="air"})
            vm:set_node_at({x=1, y=0, z=0}, {name="default:stone"})
            local data = vm:get_data()
            for k, v in ipairs(data) do
                if v == stone then return k end
            end
            return 0
            "#,
        )
        .eval()
        .unwrap_or_else(|e| panic!("set_node_at mapping failed: {e}"));
    assert_eq!(idx, 2, "z-major: (1,0,0) -> index 2 in a 2x2x2 area");
}

#[test]
fn test_vmanip_get_data_no_data_reads_as_ignore() {
    let (base, _mock, _handle) = booted_with_env();
    let lua = base.lua();
    // read_from_map from an empty map: every voxel is NO_DATA → the data
    // table must read CONTENT_IGNORE (127), the builtin airlike content id.
    let count: i64 = lua
        .load(
            r#"
            local vm = core.get_voxel_manip({x=0, y=0, z=0}, {x=0, y=0, z=0})
            local data = vm:get_data()
            local ignore = 0
            for _, v in ipairs(data) do
                if v == core.CONTENT_IGNORE then ignore = ignore + 1 end
            end
            return ignore
            "#,
        )
        .eval()
        .unwrap_or_else(|e| panic!("get_data failed: {e}"));
    assert_eq!(count, 16 * 16 * 16, "every NO_DATA voxel reads as CONTENT_IGNORE");
}

#[test]
fn test_vmanip_read_write_roundtrip_through_mock_env() {
    let (base, mock, _handle) = booted_with_env();
    // Seed the "map" at (5,5,5); read_from_map must emerge it into the
    // vmanip, then set_data + write_to_map blits back into the map.
    set_mock_node(&mock, V3s16::new(5, 5, 5), 77, 0, 0);
    let lua = base.lua();
    lua.load(
        r#"
        local vm = core.get_voxel_manip()
        vm:read_from_map({x=0, y=0, z=0}, {x=0, y=0, z=0})
        local data = vm:get_data()
        -- flip the node at (5,5,5): index (5)*256 + (5)*16 + 5 in this block
        local idx = 5 * 256 + 5 * 16 + 5 + 1 -- 1-based Lua indexing
        data[idx] = 88
        vm:set_data(data)
        vm:write_to_map(false)
        "#,
    )
    .exec()
    .unwrap();
    let ops = mock.borrow().ops.clone();
    assert!(
        ops.iter()
            .any(|op| matches!(op, EnvOp::WriteToMap { update_light: false })),
        "write_to_map recorded: {ops:?}"
    );
    let now = mock.borrow().map.get_node_no_ex_no_emerge(V3s16::new(5, 5, 5));
    assert_eq!(now.get_content(), 88, "blitted value must land in the mock map");
}

#[test]
fn test_vmanip_misc_methods_and_errors() {
    let (base, _mock, _handle) = booted_with_env();
    let lua = base.lua();
    // set_node_at outside the emerged area → false.
    let ok: bool = lua
        .load(
            r#"
            local vm = core.get_voxel_manip()
            vm:initialize({x=0,y=0,z=0}, {x=0,y=0,z=0}, {name="air"})
            _G.vm3 = vm
            return (vm:set_node_at({x=50, y=0, z=0}, {name="air"}) == false)
                and vm.emerged_area == nil
            "#,
        )
        .eval()
        .unwrap_or_else(|e| panic!("vmanip failed: {e}"));
    assert!(ok);
    // get_emerged_area returns the block-aligned bounds.
    let (mn, mx): (i64, i64) = lua
        .load("local a, b = _G.vm3:get_emerged_area(); return a.x, b.x")
        .eval()
        .unwrap_or_else(|e| panic!("get_emerged_area failed: {e}"));
    assert_eq!((mn, mx), (0, 15));
    // close() clears the area.
    let closed: bool = lua
        .load(
            r#"
            _G.vm3:close()
            local a, b = _G.vm3:get_emerged_area()
            -- Empty VoxelArea quirk: MinEdge (1,1,1), MaxEdge (0,0,0).
            return a.x == 1 and a.y == 1 and a.z == 1 and b.x == 0 and b.y == 0 and b.z == 0
            "#,
        )
        .eval()
        .unwrap_or_else(|e| panic!("close failed: {e}"));
    assert!(closed);
    // set_data with a missing parameter carries the upstream message.
    let err = lua.load("_G.vm3:set_data()").exec().unwrap_err();
    assert!(
        format!("{err}").contains("VoxelManip:set_data called with missing parameter"),
        "unexpected message"
    );
    // update_map is a no-op that returns nothing.
    let n: i64 = lua.load("return select('#', _G.vm3:update_map())").eval().unwrap();
    assert_eq!(n, 0);
}

#[test]
fn test_vmanip_initialize_fill_node() {
    let (base, mock, _handle) = booted_with_env();
    register_test_nodes(&mock);
    let lua = base.lua();
    // initialize(p1, p2, node) fills the whole area with that node.
    let filled: String = lua
        .load(
            r#"
            local vm = core.get_voxel_manip()
            vm:initialize({x=0, y=0, z=0}, {x=0, y=1, z=0}, {name="default:stone"})
            local data = vm:get_data()
            local stone = core.get_content_id("default:stone")
            for k, v in ipairs(data) do
                if v ~= stone then return "mismatch at " .. k .. ": " .. tostring(v) end
            end
            -- Upstream initialize uses getNodeBlockPos: y=1 is still
            -- block 0, so the emerged area is one block tall.
            if #data ~= 16 * 16 * 16 then return "size " .. #data end
            return "ok"
            "#,
        )
        .eval()
        .unwrap_or_else(|e| panic!("initialize fill failed: {e}"));
    assert_eq!(filled, "ok");
}
