// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! ObjectRef (upstream: `src/script/lua_api/l_object.cpp`).
//!
//! Upstream refs are userdata over `ServerActiveObject*`. The ported engine
//! is a single-threaded, Rc-based host, so the refs are Lua tables sharing a
//! per-state [`ObjectStore`] (`id -> ObjectBacking`) whose entries the
//! script host syncs before each dispatch and applies after it (upstream
//! writes go straight through the SAO pointer).
//!
//! Method surface is the subset builtin/game + chatcommands + the inventory
//! callbacks actually call: `get_pos`, `set_pos`, `move_to`, `get_velocity`,
//! `set_velocity`, `add_player_velocity`, `get_hp`, `set_hp`,
//! `get_player_name`, `is_player`, `get_player_control`,
//! `set_wielded_item`, `get_wielded_item`, `punch`, `get_luaentity`,
//! `get_entity_name`, `get_yaw`, `set_yaw`, `get_look_pitch`.

use mlua::ObjectLike as _;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use luanti_util::numeric::BS;

/// What a backing object is (upstream: the concrete `PlayerSAO` /
/// `LuaEntitySAO` behind the ref).
#[derive(Debug, Clone, PartialEq)]
pub enum ObjectKind {
    /// A connected player (`PlayerSAO`); the engine uses the peer id as the
    /// active object id, so `peer_id` is the store key too.
    Player {
        peer_id: u16,
        name: String,
    },
    /// A `LuaEntitySAO` (`registered` = upstream `m_registered`, i.e.
    /// `core.registered_entities[name]` existed at activation).
    Entity {
        entity_name: String,
        registered: bool,
    },
}

/// One backing object (the fields the ref methods read/write).
#[derive(Debug, Clone)]
pub struct ObjectBacking {
    pub kind: ObjectKind,
    /// Map units (`SAO::m_base_position`), f32 like upstream v3f.
    pub pos: [f32; 3],
    /// Map units per second.
    pub velocity: [f32; 3],
    pub hp: i32,
    pub yaw: f32,
    pub pitch: f32,
    /// `set_wielded_item` target: the itemstring to apply (`None` = no
    /// pending write). The host applies it to the real inventory after the
    /// dispatch.
    pub wielded: Option<String>,
    /// Current wielded itemstring (host-synced; `get_wielded_item` reads it).
    pub wielded_now: String,
    /// Recorded calls for the host to react to (`"punch"`,
    /// `"add_player_velocity"`, ...).
    pub events: Vec<String>,
}

impl ObjectBacking {
    pub fn player(peer_id: u16, name: &str) -> Self {
        ObjectBacking {
            kind: ObjectKind::Player {
                peer_id,
                name: name.to_string(),
            },
            pos: [0.0; 3],
            velocity: [0.0; 3],
            hp: 0,
            yaw: 0.0,
            pitch: 0.0,
            wielded: None,
            wielded_now: String::new(),
            events: Vec::new(),
        }
    }

    pub fn entity(id: u16, entity_name: &str, registered: bool) -> Self {
        ObjectBacking {
            kind: ObjectKind::Entity {
                entity_name: entity_name.to_string(),
                registered,
            },
            pos: [0.0; 3],
            velocity: [0.0; 3],
            hp: 0,
            yaw: 0.0,
            pitch: 0.0,
            wielded: None,
            wielded_now: String::new(),
            events: Vec::new(),
        }
    }

    /// `ObjectRef::is_player` (also what builtin `core.is_player` checks).
    pub fn is_player(&self) -> bool {
        matches!(self.kind, ObjectKind::Player { .. })
    }

    /// `ObjectRef::get_player_name` — entities return `""` like upstream.
    pub fn player_name(&self) -> String {
        match &self.kind {
            ObjectKind::Player { name, .. } => name.clone(),
            ObjectKind::Entity { .. } => String::new(),
        }
    }
}

/// The shared backing-object map (`getServer(L)`-side object table).
pub type ObjectStore = Rc<RefCell<BTreeMap<u16, ObjectBacking>>>;

/// Missing object = a dangling ref (upstream: `SAO*` null check throwing
/// `ModError`). The ported paths pre-sync every object they hand to Lua, so
/// this only happens on engine bugs; surface it as a Lua error like
/// upstream's `ObjectRef::object` check.
fn backing(store: &ObjectStore, id: u16) -> Result<ObjectBacking, mlua::Error> {
    store
        .borrow()
        .get(&id)
        .cloned()
        .ok_or_else(|| mlua::Error::external(format!("Invalid ObjectRef (id {id})")))
}

/// Build the ref table for `id` (upstream `ObjectRef::createRef`): an empty
/// table with a shared metatable whose `__index` carries the methods. The
/// object id rides in a hidden field so the generic method functions work
/// for every ref.
pub fn make_ref(lua: &mlua::Lua, store: &ObjectStore, id: u16) -> mlua::Result<mlua::Table> {
    let obj = lua.create_table()?;
    obj.raw_set("__objectref_id", id as i64)?;

    let methods = lua.create_table()?;

    // -- identity ---------------------------------------------------------
    let st = store.clone();
    methods.raw_set(
        "is_player",
        lua.create_function(move |_, this: mlua::Table| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            Ok(backing(&st, id)?.is_player())
        })?,
    )?;

    let st = store.clone();
    methods.raw_set(
        "get_player_name",
        lua.create_function(move |_, this: mlua::Table| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            Ok(backing(&st, id)?.player_name())
        })?,
    )?;

    let st = store.clone();
    methods.raw_set(
        "get_entity_name",
        lua.create_function(move |_, this: mlua::Table| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            match backing(&st, id)?.kind {
                ObjectKind::Entity { entity_name, .. } => Ok(entity_name),
                ObjectKind::Player { .. } => Ok(String::new()),
            }
        })?,
    )?;

    // -- position / velocity ----------------------------------------------
    // l_get_pos: `sao->getBasePosition() / BS` (node coordinates).
    let st = store.clone();
    methods.raw_set(
        "get_pos",
        lua.create_function(move |lua, this: mlua::Table| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            let p = backing(&st, id)?.pos;
            let t = lua.create_table()?;
            t.raw_set("x", (p[0] / BS) as f64)?;
            t.raw_set("y", (p[1] / BS) as f64)?;
            t.raw_set("z", (p[2] / BS) as f64)?;
            Ok(t)
        })?,
    )?;

    // l_set_pos / l_move_to: `sao->setPos(checkFloatPos(pos))` — node coords
    // * BS into map units.
    let st = store.clone();
    methods.raw_set(
        "set_pos",
        lua.create_function(move |_, (this, pos): (mlua::Table, mlua::Table)| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            let x: f64 = pos.raw_get("x")?;
            let y: f64 = pos.raw_get("y")?;
            let z: f64 = pos.raw_get("z")?;
            let mut stb = st.borrow_mut();
            let b = stb
                .get_mut(&id)
                .ok_or_else(|| mlua::Error::external(format!("Invalid ObjectRef (id {id})")))?;
            b.pos = [(x * BS as f64) as f32, (y * BS as f64) as f32, (z * BS as f64) as f32];
            b.events.push("set_pos".to_string());
            Ok(())
        })?,
    )?;

    // l_move_to: upstream `moveTo(pos, continuous=false)` — for the ported
    // surface the position write is the same; the continuous flag only
    // affects client interpolation.
    let st = store.clone();
    methods.raw_set(
        "move_to",
        lua.create_function(move |_, (this, pos): (mlua::Table, mlua::Table)| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            let x: f64 = pos.raw_get("x")?;
            let y: f64 = pos.raw_get("y")?;
            let z: f64 = pos.raw_get("z")?;
            let mut stb = st.borrow_mut();
            let b = stb
                .get_mut(&id)
                .ok_or_else(|| mlua::Error::external(format!("Invalid ObjectRef (id {id})")))?;
            b.pos = [(x * BS as f64) as f32, (y * BS as f64) as f32, (z * BS as f64) as f32];
            b.events.push("move_to".to_string());
            Ok(())
        })?,
    )?;

    let st = store.clone();
    methods.raw_set(
        "get_velocity",
        lua.create_function(move |lua, this: mlua::Table| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            let v = backing(&st, id)?.velocity;
            let t = lua.create_table()?;
            t.raw_set("x", (v[0] / BS) as f64)?;
            t.raw_set("y", (v[1] / BS) as f64)?;
            t.raw_set("z", (v[2] / BS) as f64)?;
            Ok(t)
        })?,
    )?;

    let st = store.clone();
    methods.raw_set(
        "set_velocity",
        lua.create_function(move |_, (this, pos): (mlua::Table, mlua::Table)| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            let x: f64 = pos.raw_get("x")?;
            let y: f64 = pos.raw_get("y")?;
            let z: f64 = pos.raw_get("z")?;
            let mut stb = st.borrow_mut();
            let b = stb
                .get_mut(&id)
                .ok_or_else(|| mlua::Error::external(format!("Invalid ObjectRef (id {id})")))?;
            b.velocity = [(x * BS as f64) as f32, (y * BS as f64) as f32, (z * BS as f64) as f32];
            b.events.push("set_velocity".to_string());
            Ok(())
        })?,
    )?;

    // l_add_player_velocity: `Server::SendPlayerSpeed(peer_id, added_vel)`.
    // The event carries the velocity; the host sends TOCLIENT_PLAYER_SPEED.
    let st = store.clone();
    methods.raw_set(
        "add_player_velocity",
        lua.create_function(move |_, (this, vel): (mlua::Table, mlua::Table)| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            let x: f64 = vel.raw_get("x")?;
            let y: f64 = vel.raw_get("y")?;
            let z: f64 = vel.raw_get("z")?;
            let mut stb = st.borrow_mut();
            let b = stb
                .get_mut(&id)
                .ok_or_else(|| mlua::Error::external(format!("Invalid ObjectRef (id {id})")))?;
            b.events.push(format!(
                "add_player_velocity:{},{},{}",
                x * BS as f64,
                y * BS as f64,
                z * BS as f64
            ));
            Ok(())
        })?,
    )?;

    // -- health ------------------------------------------------------------
    let st = store.clone();
    methods.raw_set(
        "get_hp",
        lua.create_function(move |_, this: mlua::Table| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            Ok(backing(&st, id)?.hp)
        })?,
    )?;

    let st = store.clone();
    methods.raw_set(
        "set_hp",
        lua.create_function(move |_, (this, hp): (mlua::Table, i64)| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            let mut stb = st.borrow_mut();
            let b = stb
                .get_mut(&id)
                .ok_or_else(|| mlua::Error::external(format!("Invalid ObjectRef (id {id})")))?;
            b.hp = hp as i32;
            b.events.push(format!("set_hp:{}", hp));
            Ok(())
        })?,
    )?;

    // -- orientation -------------------------------------------------------
    let st = store.clone();
    methods.raw_set(
        "get_yaw",
        lua.create_function(move |_, this: mlua::Table| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            Ok(backing(&st, id)?.yaw as f64)
        })?,
    )?;

    let st = store.clone();
    methods.raw_set(
        "set_yaw",
        lua.create_function(move |_, (this, yaw): (mlua::Table, f64)| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            let mut stb = st.borrow_mut();
            let b = stb
                .get_mut(&id)
                .ok_or_else(|| mlua::Error::external(format!("Invalid ObjectRef (id {id})")))?;
            b.yaw = yaw as f32;
            b.events.push("set_yaw".to_string());
            Ok(())
        })?,
    )?;

    let st = store.clone();
    methods.raw_set(
        "get_look_pitch",
        lua.create_function(move |_, this: mlua::Table| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            Ok(backing(&st, id)?.pitch as f64)
        })?,
    )?;

    // -- player controls (builtin core.item_place path) --------------------
    // get_player_control returns the control table; the ported host tracks
    // no control state yet, so everything reads false like the released
    // keys of an idle client.
    let st = store.clone();
    methods.raw_set(
        "get_player_control",
        lua.create_function(move |lua, this: mlua::Table| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            let b = backing(&st, id)?;
            if !b.is_player() {
                return Err(mlua::Error::external(format!(
                    "get_player_control: not a player (id {id})"
                )));
            }
            let t = lua.create_table()?;
            for key in [
                "up", "down", "left", "right", "jump", "aux1", "sneak", "dig", "place",
            ] {
                t.raw_set(key, false)?;
            }
            Ok(t)
        })?,
    )?;

    // -- wielded item ------------------------------------------------------
    let st = store.clone();
    methods.raw_set(
        "set_wielded_item",
        lua.create_function(move |_, (this, item): (mlua::Table, mlua::Value)| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            let itemstring = match item {
                mlua::Value::String(s) => s.to_str()?.to_string(),
                // ItemStack userdata (LuaItemStack) — read its to_string().
                mlua::Value::UserData(u) => u.call_method("to_string", ())?,
                // ItemStack tables carry `to_string` (l_item_stack surface).
                mlua::Value::Table(t) => {
                    let to_string: Option<mlua::Function> = t.get("to_string").ok();
                    match to_string {
                        Some(f) => f.call::<mlua::String>(t.clone())?.to_str()?.to_string(),
                        None => String::new(),
                    }
                }
                _ => String::new(),
            };
            let mut stb = st.borrow_mut();
            let b = stb
                .get_mut(&id)
                .ok_or_else(|| mlua::Error::external(format!("Invalid ObjectRef (id {id})")))?;
            b.wielded = Some(itemstring);
            Ok(())
        })?,
    )?;

    let st = store.clone();
    methods.raw_set(
        "get_wielded_item",
        lua.create_function(move |lua, this: mlua::Table| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            let itemstring = backing(&st, id)?.wielded_now;
            // Upstream returns a real ItemStack over the current wield
            // (empty string -> empty ItemStack); `core.ItemStack` is the
            // installed LuaItemStack constructor.
            let make: mlua::Function = lua
                .load("local s = ... return ItemStack(s)")
                .set_name("=objectref_wield_itemstack")
                .into_function()?;
            let stack = make.call::<mlua::AnyUserData>(itemstring)?;
            Ok(stack)
        })?,
    )?;

    // -- interaction -------------------------------------------------------
    // l_punch: the ref punches its target; the host records the event and
    // runs the SAO punch flow.
    let st = store.clone();
    methods.raw_set(
        "punch",
        lua.create_function(move |_, (this, target): (mlua::Table, mlua::Table)| {
            let id = this.raw_get::<i64>("__objectref_id")? as u16;
            let target = target.raw_get::<i64>("__objectref_id")? as u16;
            let mut stb = st.borrow_mut();
            let b = stb
                .get_mut(&id)
                .ok_or_else(|| mlua::Error::external(format!("Invalid ObjectRef (id {id})")))?;
            b.events.push(format!("punch:{target}"));
            Ok(())
        })?,
    )?;

    // get_inventory: the player's inventory lives in the engine host's
    // player registry (not the script-side ServerInventoryMgr), so the
    // InvRef surface cannot resolve it yet — return nil like an unknown
    // location (builtin `handle_node_drops` then falls back to
    // `core.add_item`, which the host records). Documented gap.
    {
        let get: mlua::Function = lua
            .load("return nil")
            .set_name("=objectref_get_inventory")
            .into_function()?;
        methods.raw_set("get_inventory", get)?;
    }

    // get_luaentity: the per-object luaentity table installed by
    // luaentity_Add (`_G.__luanti_entity_instances[id]`); players/unknown
    // ids return nothing (reads as nil).
    {
        let get: mlua::Function = lua.load(
            r#"
            local self = ...
            local id = rawget(self, '__objectref_id')
            local instances = rawget(_G, '__luanti_entity_instances')
            if type(instances) ~= 'table' then return nil end
            return instances[id]
            "#,
        )
        .set_name("=objectref_get_luaentity")
        .into_function()?;
        methods.raw_set("get_luaentity", get)?;
    }

    let mt = lua.create_table()?;
    mt.raw_set("__index", methods)?;
    obj.set_metatable(Some(mt));
    Ok(obj)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn new_state() -> (mlua::Lua, ObjectStore) {
        let lua = mlua::Lua::new();
        let store: ObjectStore = Rc::new(RefCell::new(BTreeMap::new()));
        (lua, store)
    }

    #[test]
    fn test_player_ref_ops_from_lua() {
        let (lua, store) = new_state();
        store
            .borrow_mut()
            .insert(7, ObjectBacking::player(7, "santa"));
        {
            let mut b = store.borrow_mut();
            let p = b.get_mut(&7).unwrap();
            p.pos = [15.0, 20.0, 30.0];
            p.hp = 10;
            p.wielded_now = "default:sword 3 5".to_string();
        }
        let store2 = store.clone();
        let ref_maker = lua.create_function(move |lua, id: i64| {
            make_ref(lua, &store2, id as u16)
        })
        .unwrap();
        lua.globals().set("make_ref", ref_maker).unwrap();

        let result: i64 = lua
            .load(
                r#"
                local obj = make_ref(7)
                assert(obj:is_player())
                assert(obj:get_player_name() == "santa")
                local pos = obj:get_pos()
                assert(pos.x == 1.5 and pos.y == 2.0 and pos.z == 3.0)
                obj:set_pos({x = 0, y = 1.5, z = 0})
                local p2 = obj:get_pos()
                assert(p2.x == 0 and p2.y == 1.5 and p2.z == 0)
                obj:move_to({x = 2, y = 0, z = 0})
                assert(obj:get_pos().x == 2)
                assert(obj:get_hp() == 10)
                obj:set_hp(7)
                assert(obj:get_hp() == 7)
                obj:add_player_velocity({x = 1, y = 0, z = -1})
                obj:set_wielded_item("default:pick_steel 0 100")
                local vals = 0
                -- record one fact through the store for the host checks below
                return obj:get_hp()
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(result, 7);

        let b = store.borrow().get(&7).unwrap().clone();
        // set_pos wrote map units (node coords * BS).
        assert!((b.pos[0] - 20.0).abs() < 1e-4, "{:?}", b.pos);
        assert_eq!(b.hp, 7);
        assert!(b.events.contains(&"set_pos".to_string()));
        assert!(b.events.contains(&"move_to".to_string()));
        assert!(b
            .events
            .iter()
            .any(|e| e == "add_player_velocity:10,0,-10"), "{:?}", b.events);
        assert_eq!(b.wielded.as_deref(), Some("default:pick_steel 0 100"));
    }

    #[test]
    fn test_entity_ref_identity() {
        let (lua, store) = new_state();
        store
            .borrow_mut()
            .insert(3, ObjectBacking::entity(3, "testmod:runner", true));
        let store2 = store.clone();
        let ref_maker = lua.create_function(move |lua, id: i64| {
            make_ref(lua, &store2, id as u16)
        })
        .unwrap();
        lua.globals().set("make_ref", ref_maker).unwrap();
        lua.globals()
            .set("__luanti_entity_instances", lua.create_table().unwrap())
            .unwrap();

        lua.load(
            r#"
            local obj = make_ref(3)
            assert(not obj:is_player())
            assert(obj:get_player_name() == "")
            assert(obj:get_entity_name() == "testmod:runner")
            -- no instance installed: get_luaentity reads as nil
            assert(obj:get_luaentity() == nil)
            -- install one and get it back
            local inst = { on_punch = function() end }
            rawget(_G, '__luanti_entity_instances')[3] = inst
            assert(obj:get_luaentity() == inst)
            "#,
        )
        .exec()
        .unwrap();
    }

    #[test]
    fn test_dangling_ref_errors_like_upstream() {
        let (lua, store) = new_state();
        let store2 = store.clone();
        let ref_maker = lua.create_function(move |lua, id: i64| {
            make_ref(lua, &store2, id as u16)
        })
        .unwrap();
        lua.globals().set("make_ref", ref_maker).unwrap();
        let err = lua
            .load("local obj = make_ref(9); return obj:get_hp()")
            .eval::<i64>();
        assert!(err.is_err());
    }
}
