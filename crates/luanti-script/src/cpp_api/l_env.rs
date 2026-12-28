// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! Mirrors `src/script/lua_api/l_env.cpp` (ModApiEnv, node functions this
//! wave) plus the node-facing part of `l_vmanip.cpp` (the VoxelManip object
//! returned by `core.get_voxel_manip`) and the `daynightratio.h` mapping
//! used by `core.get_node_light`.
//!
//! Environment access goes through the [`EnvScriptIface`] trait (upstream:
//! the engine's `GET_ENV_PTR` / `env->getMap()`); the engine never depends
//! on a concrete map. Tests inject a recording implementation backed by a
//! real `luanti_map::voxel::VoxelManipulator` where upstream uses a real
//! `Map`.
//!
//! ## Wave omissions (documented, not stubs)
//!
//! * `get_natural_light`, `place_node`, `dig_node`, `punch_node`,
//!   `get_node_boxes`, `get_meta`, `get_node_timer`, `find_nodes_with_meta`,
//!   `find_node_near`, `find_nodes_in_area(_under_air)`, `spawn_tree`,
//!   `line_of_sight`, `find_path`, `load_area`, `emerge_area`, `delete_area`,
//!   `clear_objects`, `forceload_*`, block-status APIs, player/object APIs,
//!   noise APIs, `get_translated_string`, `transforming_liquid_add` —
//!   later waves (SAOs, metadata, pathfinder, emerge).
//! * `VoxelManip:calc_lighting/set_lighting/update_liquids/get_light_data/
//!   set_light_data/get_param2_data/set_param2_data` — lighting engine wave.
//! * `VoxelManip:was_modified` — upstream reads `MMVManip::m_is_dirty`,
//!   which is only ever set by the mapgen emerge path; there is no
//!   reachable setter for a Lua-created vmanip, so the method is omitted.
//! * `core.spawn_entity` — does not exist upstream or in builtin (only
//!   `core.add_entity`; `core.spawn_item` is builtin Lua
//!   `builtin/game/item_entity.lua`).
//! * The ObjectRef returned by `core.add_entity` is a minimal shim table
//!   (`get_luaentity().set_item`) sufficient for the builtin
//!   `core.spawn_item` chain; the real ObjectRef class is a later wave.

use std::cell::RefCell;
use std::rc::Rc;

use luanti_map::irr_math::{V3f, V3s16};
use luanti_map::mapnode::{ContentLightingFlags, ContentT, MapNode, CONTENT_IGNORE};
use luanti_map::nodedef::BS;
use luanti_map::voxel::{VoxelArea, VoxelManipulator, VOXELFLAG_NO_DATA};
use mlua::{Lua, MultiValue, Table, Value};

use crate::ScriptError;
use crate::ScriptResult;
use crate::common::helper::lua_type_name;

pub const MAP_BLOCKSIZE: i16 = 16;

/// Env-node access hooks (upstream: `IGameDef` + `ServerEnvironment` +
/// `env->getMap()` as reached by the `l_env.cpp` node functions).
/// Implemented by the engine host; defaults are inert so tests only
/// override what they exercise (mirrors the `ServerEnvironmentScript`
/// default-trait style).
#[allow(unused_variables)]
pub trait EnvScriptIface {
    /// `env->setNode(pos, n)`.
    fn set_node(&mut self, pos: V3s16, n: MapNode) -> bool {
        false
    }
    /// `env->swapNode(pos, n)`.
    fn swap_node(&mut self, pos: V3s16, n: MapNode) -> bool {
        false
    }
    /// `env->removeNode(pos)`.
    fn remove_node(&mut self, pos: V3s16) -> bool {
        false
    }
    /// `env->getMap().getNode(pos, &pos_ok)`.
    fn get_node(&mut self, pos: V3s16) -> (MapNode, bool) {
        (MapNode::from_content(CONTENT_IGNORE), false)
    }
    /// `env->getTimeOfDay()`.
    fn get_time_of_day(&self) -> u32 {
        6000
    }
    /// `ndef->getLightingFlags(n)`.
    fn lighting_flags(&self, n: &MapNode) -> ContentLightingFlags {
        ContentLightingFlags::default()
    }
    /// `n.getMaxLevel(ndef)`.
    fn get_max_level(&self, n: &MapNode) -> u8 {
        0
    }
    /// `n.getLevel(ndef)`.
    fn get_level(&self, n: &MapNode) -> u8 {
        0
    }
    /// `n.setLevel(ndef, level)`.
    fn set_level(&mut self, n: &mut MapNode, level: i16) -> i8 {
        0
    }
    /// `n.addLevel(ndef, add)`.
    fn add_level(&mut self, n: &mut MapNode, add: i16) -> i8 {
        0
    }
    /// `env->addActiveObject(LuaEntitySAO(...))` — returns the object id,
    /// or None when it could not be added (upstream `objectid == 0`).
    fn add_entity(&mut self, pos: V3f, name: &str, staticdata: &str) -> Option<u16> {
        None
    }
    /// Lua-side `luaentity:set_item` proxy so the builtin
    /// `core.spawn_item` chain is test-visible (replaced by the ObjectRef
    /// / LuaEntitySAO wave).
    fn luaentity_set_item(&mut self, id: u16, itemstring: &str) {}
    /// `map.repairBlockLight` over the given block range.
    fn fix_light(&mut self, blockpos1: V3s16, blockpos2: V3s16) -> bool {
        false
    }
    /// `MMVManip::initialEmerge(bp1, bp2)` — fills the vmanip from the map.
    /// Returns `Some((min_edge, max_edge))` of the emerged area, or None
    /// when the vmanip is orphaned (upstream: `return 0` with no values).
    fn read_from_map(
        &mut self,
        vm: &mut VoxelManipulator,
        bp1: V3s16,
        bp2: V3s16,
    ) -> Option<(V3s16, V3s16)> {
        None
    }
    /// `vm->blitBackAll(...)` (+ light update when requested). Returns
    /// false when orphaned.
    fn write_to_map(&mut self, vm: &mut VoxelManipulator, update_light: bool) -> bool {
        false
    }
    /// `bdef->getRaw(biome_id).name` (`core.get_biome_name`), or None.
    fn get_biome_name(&mut self, biome_id: u32) -> Option<String> {
        None
    }
    /// `ItemStack.deSerialize(itemstring, idef)` + canonical
    /// `getItemString()`; None when the itemstring is not parseable
    /// (upstream logs a warning and treats it as an empty stack).
    fn item_from_string(&mut self, itemstring: &str) -> Option<String> {
        None
    }
    /// `ItemStack(name, count, wear, idef).getItemString()`; None when the
    /// item name is unknown (upstream `!item.isKnown(idef)`).
    fn item_string(&mut self, name: &str, count: u16, wear: u16) -> Option<String> {
        None
    }
}

/// The default, inert environment (upstream: no env attached — every
/// mutating call fails, every read returns `CONTENT_IGNORE` / nil-ish).
#[derive(Default)]
pub struct NullEnv;

impl EnvScriptIface for NullEnv {}

/// A concrete env hook implementation (`Rc<RefCell<dyn EnvScriptIface>>`).
pub type EnvScriptIfaceImpl = Rc<RefCell<dyn EnvScriptIface>>;

/// Shared env hook handle injected into the engine.
pub type EnvScriptIfaceHandle = EnvScriptIfaceImpl;

/// The swappable env slot held by the engine: the active implementation
/// can be replaced after the Lua closures are installed (the closures
/// clone the current handle on every call).
pub struct EnvIfaceCell(pub RefCell<EnvScriptIfaceHandle>);

impl EnvIfaceCell {
    pub fn new(iface: EnvScriptIfaceHandle) -> Rc<Self> {
        Rc::new(EnvIfaceCell(RefCell::new(iface)))
    }
    /// Clone the active handle (cheap `Rc` clone).
    pub fn current(&self) -> EnvScriptIfaceHandle {
        self.0.borrow().clone()
    }
}

/// Read/push-node conversion slots (upstream: the Lua functions stored at
/// `CUSTOM_RIDX_READ_NODE` / `CUSTOM_RIDX_PUSH_NODE`, installed by
/// builtin `common/item_s.lua` through `core.set_read_node` /
/// `core.set_push_node`).
pub type NodeConversionSlot = Rc<RefCell<Option<mlua::Function>>>;

// ---------------------------------------------------------------------------
// Day-night ratio (upstream `src/daynightratio.h`, bit-exact)
// ---------------------------------------------------------------------------

/// `time_to_daynight_ratio(time_of_day, smooth)` — only `smooth = true` is
/// reachable from this wave's surface, but the full function is ported.
pub fn time_to_daynight_ratio(time_of_day: f32, smooth: bool) -> u32 {
    let mut t = time_of_day;
    if t < 0.0 {
        t += (((-t) as i32) / 24000) as f32 * 24000.0;
    }
    if t >= 24000.0 {
        t -= ((t as i32) / 24000) as f32 * 24000.0;
    }
    if t > 12000.0 {
        t = 24000.0 - t;
    }

    const VALUES: [[f32; 2]; 9] = [
        [4250.0 + 125.0, 175.0],
        [4500.0 + 125.0, 175.0],
        [4750.0 + 125.0, 250.0],
        [5000.0 + 125.0, 350.0],
        [5250.0 + 125.0, 500.0],
        [5500.0 + 125.0, 675.0],
        [5750.0 + 125.0, 875.0],
        [6000.0 + 125.0, 1000.0],
        [6250.0 + 125.0, 1000.0],
    ];

    if !smooth {
        let mut lastt = VALUES[0][0];
        for i in 1..9 {
            let t0 = VALUES[i][0];
            let switch_t = (t0 + lastt) / 2.0;
            lastt = t0;
            if switch_t <= t {
                continue;
            }
            return VALUES[i][1] as u32;
        }
        return 1000;
    }

    if t <= 4625.0 {
        // 4500 + 125
        return VALUES[0][1] as u32;
    } else if t >= 6125.0 {
        // 6000 + 125
        return 1000;
    }

    for i in 0..9 {
        if VALUES[i][0] <= t {
            continue;
        }
        let td0 = VALUES[i][0] - VALUES[i - 1][0];
        let f = (t - VALUES[i - 1][0]) / td0;
        return (f * VALUES[i][1] + (1.0 - f) * VALUES[i - 1][1]) as u32;
    }
    1000
}

// ---------------------------------------------------------------------------
// Position / node conversion (upstream `c_converter.cpp` / `c_content.cpp`)
// ---------------------------------------------------------------------------

/// Upstream `doubleToInt(v, 1.0)`: round half away from zero, truncating
/// the C cast.
fn double_to_int(v: f64) -> i16 {
    let shifted = v + if v > 0.0 { 0.5 } else { -0.5 };
    shifted as i16
}

fn coord_value(table: &Table, name: &str) -> ScriptResult<f64> {
    let v: Value = table.raw_get(name).map_err(ScriptError::from)?;
    if let Value::Nil = v {
        return Err(ScriptError::new(format!(
            "Invalid vector coordinate {name} (value is nil)."
        )));
    }
    // Upstream: `lua_tonumber` after CHECK_NOT_NIL — loose conversion
    // (strings coerce, other types read as 0).
    Ok(match v {
        Value::Integer(i) => i as f64,
        Value::Number(n) => n,
        Value::String(s) => s.to_str()?.parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    })
}

/// Upstream `read_v3d` + `doubleToInt(v3d, 1.0)` = `read_v3s16`.
pub fn read_v3s16(value: &Value) -> ScriptResult<V3s16> {
    let table = match value {
        Value::Table(t) => t,
        other => {
            return Err(ScriptError::new(format!(
                "Invalid vector (expected table got {}).",
                lua_type_name(other)
            )))
        }
    };
    Ok(V3s16::new(
        double_to_int(coord_value(table, "x")?),
        double_to_int(coord_value(table, "y")?),
        double_to_int(coord_value(table, "z")?),
    ))
}

/// Upstream `read_v3f` (loose, like `lua_tonumber` after the nil checks).
pub fn read_v3f(value: &Value) -> ScriptResult<V3f> {
    let table = match value {
        Value::Table(t) => t,
        other => {
            return Err(ScriptError::new(format!(
                "Invalid vector (expected table got {}).",
                lua_type_name(other)
            )))
        }
    };
    Ok(V3f::new(
        coord_value(table, "x")? as f32,
        coord_value(table, "y")? as f32,
        coord_value(table, "z")? as f32,
    ))
}

/// Upstream `push_v3s16`: falls back to a plain `{x, y, z}` table because
/// the vector userdata class (via `core.set_push_vector`) is a later wave.
pub fn push_v3s16(lua: &Lua, p: V3s16) -> ScriptResult<Value> {
    let t = lua.create_table()?;
    t.raw_set("x", p.x as i64)?;
    t.raw_set("y", p.y as i64)?;
    t.raw_set("z", p.z as i64)?;
    Ok(Value::Table(t))
}

/// Lua integer coercion matching `lua_tointeger` (strings coerce,
/// everything else reads as 0).
fn lua_tointeger(v: &Value) -> i64 {
    match v {
        Value::Integer(i) => *i,
        Value::Number(n) => *n as i64,
        Value::String(s) => s
            .to_str()
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0),
        _ => 0,
    }
}

/// Upstream `readnode` (`c_content.cpp`): converts through the Lua
/// `read_node` function installed by builtin (`core.set_read_node`).
fn readnode(_lua: &Lua, slot: &NodeConversionSlot, value: &Value) -> ScriptResult<MapNode> {
    let func = {
        let s = slot.borrow();
        match s.as_ref() {
            Some(f) => f.clone(),
            None => {
                return Err(ScriptError::new(
                    "readnode: no read_node function registered (builtin common/item_s.lua not loaded)",
                ))
            }
        }
    };
    let ret: MultiValue = func.call(value.clone())?;
    let it: Vec<Value> = ret.into_iter().collect();
    let content = lua_tointeger(it.first().unwrap_or(&Value::Nil)) as ContentT;
    let param1 = lua_tointeger(it.get(1).unwrap_or(&Value::Nil)) as u8;
    let param2 = lua_tointeger(it.get(2).unwrap_or(&Value::Nil)) as u8;
    Ok(MapNode::new(content, param1, param2))
}

/// Upstream `pushnode` (`c_content.cpp`): converts through the Lua
/// `push_node` function installed by builtin (`core.set_push_node`).
fn pushnode(_lua: &Lua, slot: &NodeConversionSlot, n: MapNode) -> ScriptResult<Value> {
    let func = {
        let s = slot.borrow();
        match s.as_ref() {
            Some(f) => f.clone(),
            None => {
                return Err(ScriptError::new(
                    "pushnode: no push_node function registered (builtin common/item_s.lua not loaded)",
                ))
            }
        }
    };
    let v: Value = func.call((n.get_content() as i64, n.get_param1() as i64, n.get_param2() as i64))?;
    Ok(v)
}

/// Upstream `getContainerPos(p, MAP_BLOCKSIZE)` (floor division).
fn get_container_pos(p: V3s16) -> V3s16 {
    let d = MAP_BLOCKSIZE;
    V3s16::new(
        (((p.x as i32) - if p.x < 0 { d as i32 - 1 } else { 0 }) / d as i32) as i16,
        (((p.y as i32) - if p.y < 0 { d as i32 - 1 } else { 0 }) / d as i32) as i16,
        (((p.z as i32) - if p.z < 0 { d as i32 - 1 } else { 0 }) / d as i32) as i16,
    )
}

/// Upstream `getNodeBlockPos(p)`.
fn get_node_block_pos(p: V3s16) -> V3s16 {
    get_container_pos(p)
}

/// Upstream `sortBoxVerticies`.
fn sort_box_verticies(minp: &mut V3s16, maxp: &mut V3s16) {
    macro_rules! sort_one {
        ($a:expr, $b:expr) => {
            if *$a > *$b {
                std::mem::swap($a, $b)
            }
        };
    }
    sort_one!(&mut minp.x, &mut maxp.x);
    sort_one!(&mut minp.y, &mut maxp.y);
    sort_one!(&mut minp.z, &mut maxp.z);
}

// ---------------------------------------------------------------------------
// ModApiEnv::install
// ---------------------------------------------------------------------------

/// Install the `l_env.cpp` node surface into `core`.
#[allow(clippy::too_many_arguments)]
pub fn install(
    lua: &Lua,
    core: &Table,
    env_cell: &Rc<EnvIfaceCell>,
    _content: &crate::cpp_api::l_item::ContentRegistriesHandle,
    objects: &crate::cpp_api::l_object::ObjectStore,
    read_node_slot: &NodeConversionSlot,
    push_node_slot: &NodeConversionSlot,
) -> ScriptResult<()> {
    let objects = objects.clone();
    // -- set_node(pos, node) / add_node(pos, node) ------------------------
    {
        let env_cell = env_cell.clone();
        let read_node_slot = read_node_slot.clone();
        let set_node_fn = lua.create_function(
            move |lua, (pos, node): (Value, Value)| {
                let env = env_cell.current();
                let pos = read_v3s16(&pos)?;
                let n = readnode(lua, &read_node_slot, &node)?;
                let succeeded = env.borrow_mut().set_node(pos, n);
                Ok(succeeded)
            },
        )?;
        core.set("set_node", set_node_fn.clone())?;
        core.set("add_node", set_node_fn)?;
    }

    // -- remove_node(pos) --------------------------------------------------
    {
        let env_cell = env_cell.clone();
        core.set(
            "remove_node",
            lua.create_function(move |_, pos: Value| {
                let env = env_cell.current();
                let pos = read_v3s16(&pos)?;
                let out = env.borrow_mut().remove_node(pos);
                Ok(out)
            })?,
        )?;
    }

    // -- swap_node(pos, node) ----------------------------------------------
    {
        let env_cell = env_cell.clone();
        let read_node_slot = read_node_slot.clone();
        core.set(
            "swap_node",
            lua.create_function(move |lua, (pos, node): (Value, Value)| {
                let env = env_cell.current();
                let pos = read_v3s16(&pos)?;
                let n = readnode(lua, &read_node_slot, &node)?;
                let out = env.borrow_mut().swap_node(pos, n);
                Ok(out)
            })?,
        )?;
    }

    // -- bulk_set_node(pos_list, node) -------------------------------------
    // Upstream quirk: a non-table first argument makes the function return
    // *nothing* (an empty return), not false.
    {
        let env_cell = env_cell.clone();
        let read_node_slot = read_node_slot.clone();
        core.set(
            "bulk_set_node",
            lua.create_function(move |lua, args: MultiValue| {
                let args: Vec<Value> = args.into_iter().collect();
                let node = args[args.len() - 1].clone();
                let list = match args.first() {
                    Some(Value::Table(t)) => t.clone(),
                    // upstream: `return 0` (no values at all) before
                    // touching argument 2.
                    _ => return Ok(MultiValue::new()),
                };
                let env = env_cell.current();
                let len = list.raw_len();
                let n = readnode(lua, &read_node_slot, &node)?;
                let mut succeeded = true;
                for i in 1..=len {
                    let pv: Value = list.raw_get(i)?;
                    let pos = read_v3s16(&pv)?;
                    let ok = env.borrow_mut().set_node(pos, n);
                    if !ok {
                        succeeded = false;
                    }
                }
                { let mut mv = MultiValue::new(); mv.push_back(Value::Boolean(succeeded)); Ok(mv) }
            })?,
        )?;
    }

    // -- bulk_swap_node(pos_list, node) ------------------------------------
    // Upstream: `luaL_checktype(L, 1, LUA_TTABLE)` — this one *errors* on a
    // non-table first argument (unlike bulk_set_node).
    {
        let env_cell = env_cell.clone();
        let read_node_slot = read_node_slot.clone();
        core.set(
            "bulk_swap_node",
            lua.create_function(move |lua, (list, node): (Value, Value)| {
                let env = env_cell.current();
                let list = match list {
                    Value::Table(t) => t,
                    other => {
                        return Err(mlua::Error::runtime(format!(
                            "bad argument #1 to 'bulk_swap_node' (table expected, got {})",
                            lua_type_name(&other)
                        )))
                    }
                };
                let len = list.raw_len();
                let n = readnode(lua, &read_node_slot, &node)?;
                let mut succeeded = true;
                for i in 1..=len {
                    let pv: Value = list.raw_get(i)?;
                    let pos = read_v3s16(&pv)?;
                    if !env.borrow_mut().swap_node(pos, n) {
                        succeeded = false;
                    }
                }
                Ok(Value::Boolean(succeeded))
            })?,
        )?;
    }

    // -- get_node_raw(x, y, z) ----------------------------------------------
    // Returns content, param1, param2, pos_ok. Builtin `game/item.lua`
    // wraps this into `core.get_node` / `core.get_node_or_nil`.
    {
        let env_cell = env_cell.clone();
        core.set(
            "get_node_raw",
            lua.create_function(move |_, (x, y, z): (Value, Value, Value)| {
                let env = env_cell.current();
                // Mirrors the implementation of read_v3s16 with the exact
                // same rounding and the exact same nil messages.
                let num = |v: &Value, axis: &str| -> ScriptResult<f64> {
                    if matches!(v, Value::Nil) {
                        return Err(ScriptError::new(format!("{axis} position is nil")));
                    }
                    Ok(match v {
                        Value::Integer(i) => *i as f64,
                        Value::Number(n) => *n,
                        Value::String(s) => s.to_str()?.parse::<f64>().unwrap_or(0.0),
                        _ => 0.0,
                    })
                };
                let pos = V3s16::new(
                    double_to_int(num(&x, "X")?),
                    double_to_int(num(&y, "Y")?),
                    double_to_int(num(&z, "Z")?),
                );
                let (n, pos_ok) = env.borrow_mut().get_node(pos);
                Ok((
                    n.get_content() as i64,
                    n.get_param1() as i64,
                    n.get_param2() as i64,
                    pos_ok,
                ))
            })?,
        )?;
    }

    // -- get_node_light(pos, time_of_day?) ----------------------------------
    {
        let env_cell = env_cell.clone();
        core.set(
            "get_node_light",
            lua.create_function(move |_, (pos, tod): (Value, Option<Value>)| {
                let env = env_cell.current();
                let pos = read_v3s16(&pos)?;
                let mut time_of_day = env.borrow().get_time_of_day();
                if let Some(v) = &tod {
                    if let Value::Number(n) = v {
                        time_of_day = (24000.0 * n) as u32;
                    } else if let Value::Integer(i) = v {
                        time_of_day = (24000.0 * (*i as f64)) as u32;
                    }
                }
                time_of_day %= 24000;
                let dnr = time_to_daynight_ratio(time_of_day as f32, true);
                let (n, is_position_ok) = env.borrow_mut().get_node(pos);
                if is_position_ok {
                    let flags = env.borrow().lighting_flags(&n);
                    Ok(Value::Integer(n.get_light_blend(dnr, flags) as i64))
                } else {
                    Ok(Value::Nil)
                }
            })?,
        )?;
    }

    // -- get_node_max_level(pos) / get_node_level(pos) ----------------------
    {
        let env_cell = env_cell.clone();
        core.set(
            "get_node_max_level",
            lua.create_function(move |_, pos: Value| {
                let env = env_cell.current();
                let pos = read_v3s16(&pos)?;
                let (n, _pos_ok) = env.borrow_mut().get_node(pos);
                let out = env.borrow().get_max_level(&n) as i64;
                Ok(out)
            })?,
        )?;
    }
    {
        let env_cell = env_cell.clone();
        core.set(
            "get_node_level",
            lua.create_function(move |_, pos: Value| {
                let env = env_cell.current();
                let pos = read_v3s16(&pos)?;
                let (n, _pos_ok) = env.borrow_mut().get_node(pos);
                let out = env.borrow().get_level(&n) as i64;
                Ok(out)
            })?,
        )?;
    }

    // -- set_node_level(pos, level?) / add_node_level(pos, level?) ----------
    {
        let env_cell = env_cell.clone();
        core.set(
            "set_node_level",
            lua.create_function(move |_, (pos, level_arg): (Value, Option<Value>)| {
                let env = env_cell.current();
                let pos = read_v3s16(&pos)?;
                let mut level: u8 = 1;
                if let Some(v) = &level_arg {
                    if matches!(v, Value::Number(_) | Value::Integer(_)) {
                        level = lua_tointeger(v) as u8;
                    }
                }
                let (mut n, _pos_ok) = env.borrow_mut().get_node(pos);
                let ret = env.borrow_mut().set_level(&mut n, level as i16);
                env.borrow_mut().swap_node(pos, n);
                Ok(ret as i64)
            })?,
        )?;
    }
    {
        let env_cell = env_cell.clone();
        core.set(
            "add_node_level",
            lua.create_function(move |_, (pos, level_arg): (Value, Option<Value>)| {
                let env = env_cell.current();
                let pos = read_v3s16(&pos)?;
                let mut level: i16 = 1;
                if let Some(v) = &level_arg {
                    if matches!(v, Value::Number(_) | Value::Integer(_)) {
                        level = lua_tointeger(v) as i16;
                    }
                }
                let (mut n, _pos_ok) = env.borrow_mut().get_node(pos);
                let ret = env.borrow_mut().add_level(&mut n, level);
                env.borrow_mut().swap_node(pos, n);
                Ok(ret as i64)
            })?,
        )?;
    }

    // -- fix_light(p1, p2) ---------------------------------------------------
    {
        let env_cell = env_cell.clone();
        core.set(
            "fix_light",
            lua.create_function(move |_, (p1, p2): (Value, Value)| {
                let env = env_cell.current();
                let mut blockpos1 = get_container_pos(read_v3s16(&p1)?);
                let mut blockpos2 = get_container_pos(read_v3s16(&p2)?);
                sort_box_verticies(&mut blockpos1, &mut blockpos2);
                let out = env.borrow_mut().fix_light(blockpos1, blockpos2);
                Ok(out)
            })?,
        )?;
    }

    // -- get_biome_name(biome_id) -------------------------------------------
    // Upstream lives in l_mapgen.cpp; exposed here through the env hook so
    // biomegen reachability stays host-side.
    {
        let env_cell = env_cell.clone();
        core.set(
            "get_biome_name",
            lua.create_function(move |lua, id: Value| {
                let env = env_cell.current();
                let id = lua_tointeger(&id);
                if id < 0 {
                    // upstream: lua_tointeger of the argument, then unsigned
                    // lookup — negative ids read as huge numbers and miss.
                    return Ok(Value::Nil);
                }
                let name = env.borrow_mut().get_biome_name(id as u32);
                Ok(match name {
                    Some(n) => Value::String(lua.create_string(&n)?),
                    None => Value::Nil,
                })
            })?,
        )?;
    }

    // -- add_entity(pos, name, staticdata?) ----------------------------------
    {
        let env_cell = env_cell.clone();
        core.set(
            "add_entity",
            lua.create_function(
                move |lua, (pos, name, staticdata): (Value, String, Option<String>)| {
                    let env = env_cell.current();
                    // checkFloatPos: node-coordinates * BS.
                    let pos = read_v3f(&pos)? * BS;
                    let staticdata = staticdata.unwrap_or_default();
                    let out = env.borrow_mut().add_entity(pos, &name, &staticdata);
                    let id = match out {
                        Some(id) if id != 0 => id,
                        // If failed to add, return nothing (reads as nil).
                        _ => return Ok(MultiValue::new()),
                    };
                    // Real ObjectRef over the created LuaEntitySAO (see
                    // `l_object.rs`); the backing was inserted by the
                    // script host's `luaentity_Add`. The item-entity
                    // `set_item` sugar stays attached (builtin
                    // `core.spawn_item` chain).
                    let obj = crate::cpp_api::l_object::make_ref(lua, &objects, id)?;
                    let env_cell2 = env_cell.clone();
                    {
                        // Attach set_item on the per-object luaentity table
                        // (or a shim table when the entity is unregistered).
                        let setup: mlua::Function = lua.load(
                            r#"
                            local obj, id = ...
                            local instances = rawget(_G, '__luanti_entity_instances')
                            local entity
                            if type(instances) == 'table' then
                                entity = instances[id]
                            end
                            if type(entity) ~= 'table' then
                                entity = {}
                                if type(instances) ~= 'table' then
                                    instances = {}
                                    rawset(_G, '__luanti_entity_instances', instances)
                                end
                                instances[id] = entity
                            end
                            return entity
                            "#,
                        )
                        .set_name("=entity_instance_setup")
                        .into_function()?;
                        let entity: mlua::Table = setup.call((obj.clone(), id as i64))?;
                        entity.set(
                            "set_item",
                            lua.create_function(
                                move |_, args: MultiValue|
                                      -> mlua::Result<()> {
                                    // Method-call sugar passes `self` first;
                                    // the item is the last argument.
                                    let item = args
                                        .into_iter()
                                        .last()
                                        .unwrap_or(Value::Nil);
                                    // Accept itemstring or an ItemStack
                                    // table (never break the chain).
                                    let itemstring = match &item {
                                        Value::String(st) => st.to_str()?.to_string(),
                                        Value::Table(t) => {
                                            let to_string: Option<mlua::Function> =
                                                t.get("to_string").ok();
                                            match to_string {
                                                Some(f) => f.call(t.clone())?,
                                                None => String::new(),
                                            }
                                        }
                                        Value::Integer(i) => format!("{i}"),
                                        Value::Number(n) => format!("{n}"),
                                        _ => String::new(),
                                    };
                                    let env = env_cell2.current();
                                    env.borrow_mut()
                                        .luaentity_set_item(id, &itemstring);
                                    Ok(())
                                },
                            )?,
                        )?;
                    }
                    { let mut mv = MultiValue::new(); mv.push_back(Value::Table(obj)); Ok(mv) }
                },
            )?,
        )?;
    }

    // -- add_item(pos, item) -------------------------------------------------
    // Upstream: reads an ItemStack, rejects empty/unknown with *no return*,
    // then calls the Lua `core.spawn_item(pos, itemstring)`.
    {
        let env_cell = env_cell.clone();
        core.set(
            "add_item",
            lua.create_function(move |lua, (pos, item): (Value, Value)| {
                let env = env_cell.current();
                // Upstream read_item + `item.empty() || !item.isKnown()`.
                let itemstring: Option<String> = match &item {
                    Value::Nil => None,
                    Value::String(s) => {
                            let env = env_cell.current();
                            let out = env.borrow_mut().item_from_string(&s.to_str()?);
                            out
                        }
                    Value::Table(t) => {
                        let name: String =
                            t.get::<Option<String>>("name")?.unwrap_or_default();
                        if name.is_empty() {
                            None
                        } else {
                            let count: i64 = t.get::<Option<i64>>("count")?.unwrap_or(1);
                            let wear: i64 = t.get::<Option<i64>>("wear")?.unwrap_or(0);
                            env.borrow_mut().item_string(
                                &name,
                                if count < 0 { 0 } else { count as u16 },
                                if wear < 0 { 0 } else { wear as u16 },
                            )
                        }
                    }
                    _ => {
                        return Err(ScriptError::new(
                            "Expecting itemstack, itemstring, table or nil",
                        )
                        .into())
                    }
                };
                let Some(itemstring) = itemstring else {
                    // empty or unknown: return nothing (reads as nil)
                    return Ok(MultiValue::new());
                };
                let spawn: mlua::Function = {
                    let core_t: Table = lua.globals().get("core")?;
                    core_t.get("spawn_item")?
                };
                let ret: Value = spawn.call((pos.clone(), itemstring))?;
                { let mut mv = MultiValue::new(); mv.push_back(ret); Ok(mv) }
            })?,
        )?;
    }

    // -- get_voxel_manip(p1?, p2?) -------------------------------------------
    {
        let env_cell = env_cell.clone();
        let read_node_slot = read_node_slot.clone();
        let push_node_slot = push_node_slot.clone();
        core.set(
            "get_voxel_manip",
            lua.create_function(
                move |lua, (p1, p2): (Option<Table>, Option<Table>)| {
                    let env = env_cell.current();
                    let vm = Rc::new(RefCell::new(VoxelManipulator::new()));
                    // Upstream create_object: when both corners are given,
                    // immediately call read_from_map on the new object.
                    if let (Some(p1), Some(p2)) = (&p1, &p2) {
                        let mut bp1 = get_node_block_pos(read_v3s16(&Value::Table(p1.clone()))?);
                        let mut bp2 = get_node_block_pos(read_v3s16(&Value::Table(p2.clone()))?);
                        sort_box_verticies(&mut bp1, &mut bp2);
                        env.borrow_mut().read_from_map(&mut vm.borrow_mut(), bp1, bp2);
                    }
                    install_vmanip_methods(lua, &env_cell, &vm, &read_node_slot, &push_node_slot)
                        .map_err(mlua::Error::external)
                },
            )?,
        )?;
    }

    Ok(())
}

/// Build the VoxelManip object (upstream `LuaVoxelManip`): a table with the
/// upstream method names over a real `VoxelManipulator` (see module docs
/// for why this is a table and not userdata). Every method accepts both
/// `vm:method(args)` (upstream colon syntax, self prepended) and
/// `vm.method(args)`: arguments are taken from the tail.
fn install_vmanip_methods(
    lua: &Lua,
    env_cell: &Rc<EnvIfaceCell>,
    vm: &Rc<RefCell<VoxelManipulator>>,
    read_node_slot: &NodeConversionSlot,
    push_node_slot: &NodeConversionSlot,
) -> ScriptResult<Value> {
    let obj = lua.create_table()?;

    // read_from_map(p1, p2) -> (min, max) | nothing when orphaned
    {
        let env_cell = env_cell.clone();
        let vm = vm.clone();
        obj.set(
            "read_from_map",
            lua.create_function(move |lua, args: MultiValue| {
                let args: Vec<Value> = args.into_iter().collect();
                let (p1, p2) = (args[args.len() - 2].clone(), args[args.len() - 1].clone());
                let env = env_cell.current();
                let mut bp1 = get_node_block_pos(read_v3s16(&p1)?);
                let mut bp2 = get_node_block_pos(read_v3s16(&p2)?);
                sort_box_verticies(&mut bp1, &mut bp2);
                // Upstream returns two values on success and nothing at all
                // when the vmanip is orphaned — so the closure must be able
                // to produce both arities (MultiValue).
                let mut ret = MultiValue::new();
                let emerged = {
                    let mut vmref = vm.borrow_mut();
                    let out = env.borrow_mut().read_from_map(&mut vmref, bp1, bp2);
                    out
                };
                if let Some((min_edge, max_edge)) = emerged {
                    ret.push_back(push_v3s16(lua, min_edge)?);
                    ret.push_back(push_v3s16(lua, max_edge)?);
                }
                Ok(ret)
            })?,
        )?;
    }

    // initialize(p1, p2, node?) -> (min, max)
    {
        let vm = vm.clone();
        let read_node_slot = read_node_slot.clone();
        obj.set(
            "initialize",
            lua.create_function(move |lua, args: MultiValue| {
                let args: Vec<Value> = args.into_iter().collect();
                // Colon call: args = [self, p1, p2, node?]; dot call:
                // [p1, p2, node?].
                let node = if args.len() >= 3 {
                    Some(args[args.len() - 1].clone())
                } else {
                    None
                };
                let (p1, p2) = if args.len() >= 4 {
                    (args[args.len() - 3].clone(), args[args.len() - 2].clone())
                } else {
                    (args[args.len() - 2].clone(), args[args.len() - 1].clone())
                };
                let mut bp1 = get_node_block_pos(read_v3s16(&p1)?);
                let mut bp2 = get_node_block_pos(read_v3s16(&p2)?);
                sort_box_verticies(&mut bp1, &mut bp2);
                let area = VoxelArea::new(
                    V3s16::new(
                        bp1.x * MAP_BLOCKSIZE,
                        bp1.y * MAP_BLOCKSIZE,
                        bp1.z * MAP_BLOCKSIZE,
                    ),
                    V3s16::new(
                        (bp2.x + 1) * MAP_BLOCKSIZE - 1,
                        (bp2.y + 1) * MAP_BLOCKSIZE - 1,
                        (bp2.z + 1) * MAP_BLOCKSIZE - 1,
                    ),
                );
                let mut vmref = vm.borrow_mut();
                vmref.clear();
                vmref.add_area(area);
                if let Some(node) = &node {
                    let n = readnode(lua, &read_node_slot, node)?;
                    let volume = vmref.m_area.get_volume();
                    for i in 0..volume {
                        vmref.m_data[i as usize] = n;
                    }
                    let a = vmref.m_area;
                    vmref.clear_flags(a, VOXELFLAG_NO_DATA);
                }
                let (min_edge, max_edge) = (vmref.m_area.min_edge, vmref.m_area.max_edge);
                Ok((push_v3s16(lua, min_edge)?, push_v3s16(lua, max_edge)?))
            })?,
        )?;
    }

    // get_data(buffer?) -> data table (NO_DATA voxels read as CONTENT_IGNORE)
    {
        let vm = vm.clone();
        obj.set(
            "get_data",
            lua.create_function(move |lua, args: MultiValue| {
                let args: Vec<Value> = args.into_iter().collect();
                // Upstream reads the optional buffer from stack index 2
                // (first argument after self).
                let buffer: Option<Table> = match args.into_iter().nth(1) {
                    Some(Value::Table(t)) => Some(t),
                    _ => None,
                };
                let vmref = vm.borrow();
                let volume = vmref.m_area.get_volume();
                let out = match buffer {
                    Some(t) => t,
                    None => lua.create_table()?,
                };
                for i in 0..volume {
                    // Do not push uninitialized data to Lua.
                    let cid: i64 = if vmref.m_flags[i as usize] & VOXELFLAG_NO_DATA != 0 {
                        CONTENT_IGNORE as i64
                    } else {
                        vmref.m_data[i as usize].get_content() as i64
                    };
                    out.raw_set((i + 1) as i64, cid)?;
                }
                Ok(out)
            })?,
        )?;
    }

    // set_data(data)
    {
        let vm = vm.clone();
        obj.set(
            "set_data",
            lua.create_function(move |_, args: MultiValue| {
                let args: Vec<Value> = args.into_iter().collect();
                // Upstream checks `lua_istable(L, 2)` — the first argument
                // after self. A self-only colon call therefore errors too.
                let data = match args.into_iter().nth(1) {
                    Some(Value::Table(t)) => t,
                    // upstream: a plain (non-table) last argument — or no
                    // argument at all (self-only colon call) — carries the
                    // same "missing parameter" error.
                    _ => {
                        return Err(ScriptError::new(
                            "VoxelManip:set_data called with missing parameter",
                        )
                        .into())
                    }
                };
                let mut vmref = vm.borrow_mut();
                let volume = vmref.m_area.get_volume();
                for i in 0..volume {
                    let v: Value = data.raw_get((i + 1) as i64)?;
                    // upstream `lua_tointeger`: missing entries read as 0.
                    let c = lua_tointeger(&v) as ContentT;
                    vmref.m_data[i as usize].set_content(c);
                }
                // Mark all data as present, since we just got it from Lua.
                let area = vmref.m_area;
                vmref.clear_flags(area, VOXELFLAG_NO_DATA);
                Ok(())
            })?,
        )?;
    }

    // get_node_at(pos) -> node table
    {
        let vm = vm.clone();
        let push_node_slot = push_node_slot.clone();
        obj.set(
            "get_node_at",
            lua.create_function(move |lua, args: MultiValue| {
                let args: Vec<Value> = args.into_iter().collect();
                let pos = args[args.len() - 1].clone();
                let pos = read_v3s16(&pos)?;
                let n = vm.borrow().get_node_no_ex_no_emerge(pos);
                Ok(pushnode(lua, &push_node_slot, n)?)
            })?,
        )?;
    }

    // set_node_at(pos, node) -> bool
    {
        let vm = vm.clone();
        let read_node_slot = read_node_slot.clone();
        obj.set(
            "set_node_at",
            lua.create_function(move |lua, args: MultiValue| {
                let args: Vec<Value> = args.into_iter().collect();
                let (pos, node) = (args[args.len() - 2].clone(), args[args.len() - 1].clone());
                let pos = read_v3s16(&pos)?;
                let n = readnode(lua, &read_node_slot, &node)?;
                Ok(vm.borrow_mut().set_node_no_emerge(pos, n))
            })?,
        )?;
    }

    // write_to_map(update_light?) — no return value
    {
        let vm = vm.clone();
        let env_cell = env_cell.clone();
        obj.set(
            "write_to_map",
            lua.create_function(move |_, args: MultiValue| {
                let args: Vec<Value> = args.into_iter().collect();
                // `vm:write_to_map()` passes only self → default true.
                let update_light = match args.last() {
                    Some(Value::Boolean(b)) if args.len() >= 2 => *b,
                    Some(Value::Nil) if args.len() >= 2 => true,
                    _ => true,
                };
                let env = env_cell.current();
                env.borrow_mut()
                    .write_to_map(&mut vm.borrow_mut(), update_light);
                Ok(())
            })?,
        )?;
    }

    // update_map() — upstream is a no-op (`return 0;`)
    obj.set("update_map", lua.create_function(|_, ()| Ok(()))?)?;

    // get_emerged_area() -> (min, max)
    {
        let vm = vm.clone();
        obj.set(
            "get_emerged_area",
            lua.create_function(move |lua, args: MultiValue| {
                let _ = args;
                let vmref = vm.borrow();
                let (min_edge, max_edge) = (vmref.m_area.min_edge, vmref.m_area.max_edge);
                Ok((push_v3s16(lua, min_edge)?, push_v3s16(lua, max_edge)?))
            })?,
        )?;
    }

    // close()
    {
        let vm = vm.clone();
        obj.set(
            "close",
            lua.create_function(move |_, args: MultiValue| {
                let _ = args;
                vm.borrow_mut().clear();
                Ok(())
            })?,
        )?;
    }

    Ok(Value::Table(obj))
}
