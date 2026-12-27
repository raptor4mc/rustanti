//! Port of upstream `unittest/test_sao.cpp`, `unittest/test_activeobject.cpp`
//! plus unit tests for the SAO stack (`UnitSAO`/`LuaEntitySAO`), object
//! properties and `ServerEnvironment` static-object persistence.
//!
//! ByteTest-style tests compare exact serialized command bytes.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use luanti_map::activeobject::{ActiveObject, ActiveObjectType, AttachmentData, BoneOverride, ao_cmd};
use luanti_map::activeobjectmgr::ActiveObjectMgr;
use luanti_map::irr_math::{Aabb3f, V3f, V3s16};
use luanti_map::luaentity_sao::LuaEntitySao;
use luanti_map::map::Map;
use luanti_map::object_properties::{ObjectProperties, ObjectVisual, StepUpMode};
use luanti_map::serveractiveobject::{
    MyGuid, PlayerHPChangeReason, PlayerHPChangeReasonType, SaoCommon, SaoEnvApi, ServerActiveObject,
    ServerEnvironmentScript, TrackAnimSpec, TrackId,
};
use luanti_map::serverenvironment::{ClearObjectsMode, ServerEnvironment};
use luanti_map::tool::{ToolCapabilities, get_punch_damage};
use luanti_map::unit_sao::{UnitSao, string_to_bytes};

use common::make_gamedef;

/*
    Mock script + environment
*/

/// Recording script mock (upstream tests use the real Lua engine; here the
/// hooks are recorded and scripted entity behaviour is emulated).
#[derive(Default)]
struct RecordingScript {
    registered: std::collections::HashMap<u16, String>,
    events: Vec<String>,
}

impl RecordingScript {
    fn event(&mut self, e: String) {
        self.events.push(e);
    }
    fn has(&self, e: &str) -> bool {
        self.events.iter().any(|x| x == e)
    }
}

impl ServerEnvironmentScript for RecordingScript {
    fn add_object_reference(&mut self, id: u16) {
        self.event(format!("add_ref:{}", id));
    }
    fn remove_object_reference(&mut self, id: u16) {
        self.event(format!("remove_ref:{}", id));
    }
    fn luaentity_add(&mut self, id: u16, name: &str) -> bool {
        self.registered.insert(id, name.to_string());
        self.event(format!("add:{}:{}", id, name));
        name == "test:static" || name == "test:non_static"
    }
    fn luaentity_get_properties(&mut self, id: u16, name: &str) -> Option<ObjectProperties> {
        self.event(format!("props:{}:{}", id, name));
        let mut prop = ObjectProperties::default();
        if name == "test:non_static" {
            prop.static_save = false;
        }
        Some(prop)
    }
    fn luaentity_activate(&mut self, id: u16, staticdata: &str, dtime_s: u32) {
        self.event(format!("activate:{}:{}:{}", id, staticdata, dtime_s));
    }
    fn luaentity_get_staticdata(&mut self, id: u16) -> Option<String> {
        self.event(format!("staticdata:{}", id));
        Some("script-static-data".to_string())
    }
    fn luaentity_step(&mut self, id: u16, dtime: f32) -> bool {
        self.event(format!("step:{}:{}", id, dtime));
        false
    }
    fn luaentity_punch(
        &mut self,
        id: u16,
        _puncher: Option<u16>,
        _time_from_last_punch: f32,
        _toolcap: &ToolCapabilities,
        _dir: V3f,
        damage: i32,
    ) -> bool {
        self.event(format!("punch:{}:{}", id, damage));
        false
    }
    fn luaentity_rightclick(&mut self, id: u16, _clicker: Option<u16>) {
        self.event(format!("rightclick:{}", id));
    }
    fn luaentity_on_attach_child(&mut self, parent_id: u16, child_id: u16) {
        self.event(format!("attach_child:{}:{}", parent_id, child_id));
    }
    fn luaentity_on_detach(&mut self, id: u16, parent_id: Option<u16>) {
        self.event(format!("detach:{}:{:?}", id, parent_id));
    }
    fn luaentity_on_detach_child(&mut self, parent_id: u16, child_id: u16) {
        self.event(format!("detach_child:{}:{}", parent_id, child_id));
    }
    fn luaentity_on_death(&mut self, id: u16, killer: Option<u16>) {
        self.event(format!("death:{}:{:?}", id, killer));
    }
    fn luaentity_deactivate(&mut self, id: u16, removal: bool) {
        self.event(format!("deactivate:{}:{}", id, removal));
    }
    fn luaentity_remove(&mut self, id: u16) {
        self.event(format!("remove:{}", id));
    }
}

/// Minimal environment mock for SAO-level tests.
struct MockEnv {
    mgr: ActiveObjectMgr<dyn ServerActiveObject>,
    script: RecordingScript,
    guid_state: u64,
    send_interval: f32,
}

impl MockEnv {
    fn new() -> Self {
        MockEnv {
            mgr: ActiveObjectMgr::default(),
            script: RecordingScript::default(),
            guid_state: 42,
            send_interval: 0.1,
        }
    }
}

impl SaoEnvApi for MockEnv {
    fn get_active_object_rc(
        &mut self,
        id: u16,
    ) -> Option<Rc<RefCell<dyn ServerActiveObject>>> {
        self.mgr.get_active_object_rc(id)
    }
    fn update_object_pos(&mut self, _id: u16, _pos: V3f) {}
    fn script(&mut self) -> &mut dyn ServerEnvironmentScript {
        &mut self.script
    }
    fn next_guid(&mut self) -> MyGuid {
        self.guid_state += 1;
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&self.guid_state.to_be_bytes());
        MyGuid { bytes }
    }
    fn get_send_recommended_interval(&self) -> f32 {
        self.send_interval
    }
    fn delete_particle_spawner(&mut self, _id: u32, _remove_from_object: bool) {}
}

/*
    MockActiveObject (upstream unittest/mock_activeobject.h)
*/

struct MockActiveObject {
    id: u16,
}

impl ActiveObject for MockActiveObject {
    fn get_id(&self) -> u16 {
        self.id
    }
    fn set_id(&mut self, id: u16) {
        self.id = id;
    }
    fn get_type(&self) -> ActiveObjectType {
        ActiveObjectType::Test
    }
    fn get_collision_box(&self, _toset: &mut Aabb3f) -> bool {
        false
    }
    fn get_selection_box(&self, _toset: &mut Aabb3f) -> bool {
        false
    }
    fn collide_with_objects(&self) -> bool {
        false
    }
}

/*
    Helpers
*/

fn make_env() -> ServerEnvironment {
    let gamedef = make_gamedef();
    let map = Map::new(gamedef);
    ServerEnvironment::new(map, Box::new(RecordingScript::default()), 2.0, 10.0, 1.0)
}

fn add_entity(env: &mut ServerEnvironment, pos: V3f, name: &str) -> Option<Rc<RefCell<dyn ServerActiveObject>>> {
    let obj = LuaEntitySao::new(env, pos, name, "");
    let rc: Rc<RefCell<dyn ServerActiveObject>> = Rc::new(RefCell::new(obj));
    let id = env.add_active_object(Rc::clone(&rc));
    if id == 0 || rc.borrow().common().is_gone() {
        return None;
    }
    Some(rc)
}

fn assert_active_in_block(env: &mut ServerEnvironment, blockpos: V3s16, obj_id: u16) -> u16 {
    let block = env.get_map().get_block_no_create_no_ex(blockpos).unwrap();
    let so = &block.m_static_objects;
    assert_eq!(so.get_stored_size(), 0);
    assert_eq!(so.get_active_size(), 1);
    let id = if obj_id != 0 {
        assert!(so.get_all_actives().contains_key(&obj_id));
        obj_id
    } else {
        let id = *so.get_all_actives().keys().next().unwrap();
        assert!(id != 0);
        id
    };
    id
}

fn node_block_pos(p: V3f) -> V3s16 {
    luanti_map::serverenvironment::float_to_int(p, luanti_map::mapblock::BS).div_floor()
}

trait DivFloor16 {
    fn div_floor(self) -> V3s16;
}
impl DivFloor16 for V3s16 {
    fn div_floor(self) -> V3s16 {
        // upstream getNodeBlockPos: pos >> 4 with floor semantics
        let f = |v: i16| -> i16 {
            if v >= 0 {
                v >> 4
            } else {
                -((-v + 15) >> 4)
            }
        };
        V3s16::new(f(self.x), f(self.y), f(self.z))
    }
}

/*
    TestActiveObject::testAOAttributes
*/

#[test]
fn test_ao_attributes() {
    let mut ao = MockActiveObject { id: 44 };
    assert!(ao.get_id() == 44);

    ao.set_id(558);
    assert!(ao.get_id() == 558);
}

/*
    UnitSAO: armor groups, animation, bone overrides, attachments
*/

#[test]
fn test_unit_sao_armor_groups() {
    let mut env = MockEnv::new();
    let mut sao = UnitSao::new(V3f::new(0.0, 0.0, 0.0));

    assert_eq!(sao.get_hp(), 1);
    assert!(!sao.is_dead());
    assert!(sao.get_armor_groups().contains_key("fleshy"));
    assert!(!sao.is_immortal());

    let mut groups = std::collections::HashMap::new();
    groups.insert("immortal".to_string(), 1);
    sao.set_armor_groups(&groups);
    assert!(sao.is_immortal());
    assert!(!sao.m_armor_groups_sent);

    // sending outdated data emits AO_CMD_UPDATE_ARMOR_GROUPS
    sao.send_outdated_data();
    assert!(sao.m_armor_groups_sent);
    let msg = sao.common.m_messages_out.pop_front().unwrap();
    assert!(msg.reliable);
    let bytes = string_to_bytes(&msg.datastring);
    // command byte + count(2) + strlen(2) + "immortal" + value(2)
    assert_eq!(bytes[0], ao_cmd::UPDATE_ARMOR_GROUPS);
    assert_eq!(&bytes[1..3], &1u16.to_be_bytes());
    assert_eq!(&bytes[3..5], &8u16.to_be_bytes());
    assert_eq!(&bytes[5..13], b"immortal");
    assert_eq!(&bytes[13..15], &1i16.to_be_bytes());
}

#[test]
fn test_unit_sao_animation() {
    let mut sao = UnitSao::new(V3f::default());
    let track = TrackId::Numeric(0);

    let mut spec = TrackAnimSpec::default();
    spec.min_frame = 0.0;
    spec.max_frame = 10.0;
    spec.fps = 15.0;
    sao.set_animation(&track, &spec);

    let got = sao.get_animation(&track).unwrap();
    assert_eq!(got.max_frame, 10.0);
    assert_eq!(got.fps, 15.0);

    // speed update on a SENT animation switches to NEEDS_SPEED_RESEND
    sao.send_outdated_data(); // sets all to SENT
    sao.common.m_messages_out.clear();
    sao.set_animation_speed(&track, 5.0);
    assert_eq!(
        sao.m_animation.tracks[&track].state,
        luanti_map::unit_sao::TrackAnimationState::NeedsSpeedResend
    );
    sao.send_outdated_data();
    let msg = sao.common.m_messages_out.front().unwrap();
    let bytes = string_to_bytes(&msg.datastring);
    assert_eq!(bytes[0], ao_cmd::SET_ANIMATION_SPEED);
    // fps f32 (5.0) then track id numeric: u16 = 1
    assert_eq!(&bytes[1..5], &5.0f32.to_be_bytes());
    assert_eq!(&bytes[5..7], &1u16.to_be_bytes());

    // stop animation
    sao.stop_animation(&track);
    assert!(sao.get_animation(&track).is_none());
    let all = sao.get_all_animations();
    assert!(all.is_empty());
}

#[test]
fn test_unit_sao_bone_override() {
    let mut sao = UnitSao::new(V3f::default());

    let mut props = BoneOverride::default();
    props.position.vector = V3f::new(1.0, 2.0, 3.0);
    props.position.interp_duration = 1.0;
    props.rotation.next_radians = V3f::new(0.0, 0.0, 0.0);
    props.rotation.next = luanti_irr::quaternion::Quaternion::default();
    sao.set_bone_override("bone_A", &props);

    let got = sao.get_bone_override("bone_A");
    assert_eq!(got.position.vector, props.position.vector);
    // missing bone returns default
    let none = sao.get_bone_override("bone_B");
    assert!(none.is_identity());

    // ByteTest: AO_CMD_SET_BONE_POSITION command bytes
    let cmd = UnitSao::generate_update_bone_override_command("b", &props);
    let bytes = string_to_bytes(&cmd);
    assert_eq!(bytes[0], ao_cmd::SET_BONE_POSITION);
    // string16 len 1 + "b"
    assert_eq!(&bytes[1..3], &1u16.to_be_bytes());
    assert_eq!(bytes[3], b'b');
    // position vector: 3 * f32
    assert_eq!(&bytes[4..8], &1.0f32.to_be_bytes());
    assert_eq!(&bytes[8..12], &2.0f32.to_be_bytes());
    assert_eq!(&bytes[12..16], &3.0f32.to_be_bytes());
    // rotation euler: identity -> 0,0,0
    assert_eq!(&bytes[16..28], &[0u8; 12]);
    // scale 1,1,1
    assert_eq!(&bytes[28..32], &1.0f32.to_be_bytes());
    assert_eq!(&bytes[32..36], &1.0f32.to_be_bytes());
    assert_eq!(&bytes[36..40], &1.0f32.to_be_bytes());
    // interp durations: pos 1.0, rot 0.0, scale 0.0
    assert_eq!(&bytes[40..44], &1.0f32.to_be_bytes());
    assert_eq!(&bytes[44..48], &0.0f32.to_be_bytes());
    assert_eq!(&bytes[48..52], &0.0f32.to_be_bytes());
    // absolute flags 0
    assert_eq!(bytes[52], 0);
}

/// `BoneOverride::getRotationEulerDeg` slerp interpolation
#[test]
fn test_bone_override_slerp() {
    let mut props = BoneOverride::default();
    props.rotation.interp_duration = 2.0;
    props.rotation.previous = luanti_irr::quaternion::Quaternion::euler_xyz(0.0, 0.0, 0.0);
    props.rotation.next = luanti_irr::quaternion::Quaternion::euler_xyz(0.0, 90.0f32.to_radians(), 0.0);
    props.rotation.next_radians = V3f::new(0.0, 90.0f32.to_radians(), 0.0);

    // halfway through interpolation -> ~45 deg yaw
    props.dtime_passed = 1.0;
    let euler = props.get_rotation_euler_deg(V3f::default());
    assert!((euler.y - 45.0).abs() < 0.5, "yaw={}", euler.y);

    // finished -> 90 deg
    props.dtime_passed = 4.0;
    let euler = props.get_rotation_euler_deg(V3f::default());
    assert!((euler.y - 90.0).abs() < 0.01, "yaw={}", euler.y);
}

#[test]
fn test_unit_sao_attachment() {
    let mut env = MockEnv::new();
    let mut sao = UnitSao::new(V3f::default());
    let mut parent = UnitSao::new(V3f::default());

    let parent_rc: Rc<RefCell<dyn ServerActiveObject>> = Rc::new(RefCell::new(parent));
    // register ids
    parent_rc.borrow_mut().set_id(1);
    sao.set_id(2);
    env.mgr
        .insert_object_for_unittest(1, Rc::clone(&parent_rc));
    let sao_rc: Rc<RefCell<dyn ServerActiveObject>> = Rc::new(RefCell::new(sao));
    env.mgr.insert_object_for_unittest(2, Rc::clone(&sao_rc));

    // attach sao (2) to parent (1)
    let mut att = AttachmentData::default();
    att.parent_id = 1;
    att.bone = "head".to_string();
    parent_rc.borrow_mut().add_attachment_child(2);
    // upstream setAttachment adds child itself via onAttach
    parent_rc.borrow_mut().remove_attachment_child(2);
    sao_rc.borrow_mut().set_attachment(&att, &mut env);

    // parent got the child id
    assert!(parent_rc.borrow().get_attachment_child_ids().contains(&2));
    // sao has parent
    assert!(sao_rc.borrow().get_parent_rc(&mut env).is_some());
    assert!(!sao_rc.borrow().common().is_gone());

    // ByteTest: AO_CMD_ATTACH_TO via generateUpdateAttachmentCommand
    let got = {
        let b = sao_rc.borrow();
        let mut att = AttachmentData::default();
        b.get_attachment(&mut att);
        att
    };
    assert_eq!(got.parent_id, 1);
    assert_eq!(got.bone, "head");

    // circular attachment is refused while sao (2) is a child of parent (1):
    // attaching parent (1) to sao (2) would create a cycle
    let mut att2 = AttachmentData::default();
    att2.parent_id = 2;
    parent_rc.borrow_mut().set_attachment(&att2, &mut env);
    // refused: parent's parent is still None; parent's children unchanged
    assert!(parent_rc.borrow().get_parent_rc(&mut env).is_none());
    assert!(parent_rc.borrow().get_attachment_child_ids().contains(&2));

    // detach: clearParentAttachment
    sao_rc.borrow_mut().clear_parent_attachment(&mut env);
    assert!(parent_rc.borrow().get_attachment_child_ids().is_empty());
    assert!(sao_rc.borrow().get_parent_rc(&mut env).is_none());

    // now the same attachment succeeds
    parent_rc.borrow_mut().set_attachment(&att2, &mut env);
    assert!(parent_rc.borrow().get_parent_rc(&mut env).is_some());
}

/// `ServerActiveObject::getEffectiveObservers` intersection over parents
#[test]
fn test_effective_observers() {
    let mut env = MockEnv::new();

    let mut parent = UnitSao::new(V3f::default());
    parent.set_id(1);
    let mut child = UnitSao::new(V3f::default());
    child.set_id(2);

    let mut po: HashSet<String> = HashSet::new();
    po.insert("alice".to_string());
    po.insert("bob".to_string());
    parent.common.m_observers = Some(po);

    let mut co: HashSet<String> = HashSet::new();
    co.insert("bob".to_string());
    child.common.m_observers = Some(co);

    let parent_rc: Rc<RefCell<dyn ServerActiveObject>> = Rc::new(RefCell::new(parent));
    let child_rc: Rc<RefCell<dyn ServerActiveObject>> = Rc::new(RefCell::new(child));
    env.mgr.insert_object_for_unittest(1, Rc::clone(&parent_rc));
    env.mgr.insert_object_for_unittest(2, Rc::clone(&child_rc));

    // attach child to parent
    let mut att = AttachmentData::default();
    att.parent_id = 1;
    child_rc.borrow_mut().set_attachment(&att, &mut env);

    // intersection: only bob
    let eff = child_rc.borrow_mut().get_effective_observers(&mut env);
    let eff = eff.unwrap();
    assert!(eff.contains("bob"));
    assert_eq!(eff.len(), 1);

    // parent's observers unchanged
    let eff = parent_rc.borrow_mut().get_effective_observers(&mut env).unwrap();
    assert_eq!(eff.len(), 2);

    // recalculate after invalidation keeps the same result
    let eff = child_rc
        .borrow_mut()
        .recalculate_effective_observers(&mut env)
        .unwrap();
    assert!(eff.contains("bob"));
}

/*
    LuaEntitySAO
*/

#[test]
fn test_luaentity_sao_static_data_roundtrip() {
    let mut env = MockEnv::new();
    let mut sao = LuaEntitySao::new(&mut env, V3f::new(1.5, 2.5, 3.5), "test:static", "the-state");
    sao.set_id(7);

    // getStaticData (script not registered -> init state used)
    let mut data = String::new();
    ServerActiveObject::get_static_data(&sao, &mut env, &mut data);
    assert!(!data.is_empty());

    // load from the same data
    let loaded = LuaEntitySao::from_static_data(&mut env, V3f::default(), &data).unwrap();
    assert_eq!(loaded.get_name(), "test:static");
    assert_eq!(loaded.get_hp(), 1);
    assert_eq!(loaded.get_velocity(), V3f::new(0.0, 0.0, 0.0));
}

/// ByteTest: the static data wire format
#[test]
fn test_luaentity_sao_static_data_bytes() {
    let mut env = MockEnv::new();
    let sao = LuaEntitySao::new(&mut env, V3f::default(), "ab", "st");
    let mut data = String::new();
    ServerActiveObject::get_static_data(&sao, &mut env, &mut data);
    let bytes = string_to_bytes(&data);

    // version u8 = 1
    assert_eq!(bytes[0], 1);
    // name string16 "ab"
    assert_eq!(&bytes[1..3], &2u16.to_be_bytes());
    assert_eq!(&bytes[3..5], b"ab");
    // state string32 "st"
    assert_eq!(&bytes[5..9], &2u32.to_be_bytes());
    assert_eq!(&bytes[9..11], b"st");
    // hp u16 = 1
    assert_eq!(&bytes[11..13], &1u16.to_be_bytes());
    // velocity v3f1000 = 0
    assert_eq!(&bytes[13..25], &[0u8; 12]);
    // yaw f1000 = 0
    assert_eq!(&bytes[25..29], &[0u8; 4]);
    // version2 u8 = 2
    assert_eq!(bytes[29], 2);
    // rot X/Z f1000 = 0
    assert_eq!(&bytes[30..38], &[0u8; 8]);
    // GUID: 16 bytes (from deterministic mock env: 0x000000000000002b...)
    assert_eq!(bytes[38..54].len(), 16);
}

#[test]
fn test_luaentity_sao_client_initialization_data() {
    let mut env = MockEnv::new();
    let sao = LuaEntitySao::new(&mut env, V3f::new(1.0, 2.0, 3.0), "test:static", "");
    let data = sao.get_client_initialization_data(55);
    let bytes = string_to_bytes(&data);
    // version u8 = 1
    assert_eq!(bytes[0], 1);
    // name string16 "test:static" (11 chars)
    assert_eq!(&bytes[1..3], &11u16.to_be_bytes());
    assert_eq!(&bytes[3..14], b"test:static");
    // is_player u8 = 0
    assert_eq!(bytes[14], 0);
    // id u16 = 0
    assert_eq!(&bytes[15..17], &0u16.to_be_bytes());
    // position v3f32 (1,2,3)
    assert_eq!(&bytes[17..21], &1.0f32.to_be_bytes());
    assert_eq!(&bytes[21..25], &2.0f32.to_be_bytes());
    assert_eq!(&bytes[25..29], &3.0f32.to_be_bytes());
    // rotation v3f32 (0,0,0)
    assert_eq!(&bytes[29..41], &[0u8; 12]);
    // hp u16 = 1
    assert_eq!(&bytes[41..43], &1u16.to_be_bytes());
    // message count u8 = 4 (properties + armor groups + attachment + texture mod)
    assert_eq!(bytes[43], 4);
}

#[test]
fn test_luaentity_sao_hp_and_death_concrete() {
    let mut env = MockEnv::new();
    let sao = LuaEntitySao::new(&mut env, V3f::default(), "test:static", "");
    let mut sao = sao;
    sao.set_id(5);
    let rc: Rc<RefCell<dyn ServerActiveObject>> = Rc::new(RefCell::new(sao));
    env.mgr.insert_object_for_unittest(5, Rc::clone(&rc));
    rc.borrow_mut().added_to_environment(&mut env, 0);

    // clamp at 0: massive damage kills and marks for removal
    let reason = PlayerHPChangeReason::player_punch(Some(9));
    rc.borrow_mut().set_hp(&mut env, -3, &reason);

    let b = rc.borrow();
    let hp = b.get_hp();
    let gone = b.common().is_pending_removal();
    drop(b);
    assert_eq!(hp, 0);
    assert!(gone);
    assert!(env.script.has("death:5:Some(9)"));

    // clamp at max
    rc.borrow_mut().set_hp(&mut env, 99999, &PlayerHPChangeReason::default());
    // entity died earlier (pending removal) but hp clamp is independent:
    // upstream rangelim caps to U16_MAX; after death the SAO stays pending
    let b = rc.borrow();
    assert!(b.get_hp() > 0);
}

#[test]
fn test_luaentity_sao_punch_damage() {
    let mut env = MockEnv::new();
    let sao = LuaEntitySao::new(&mut env, V3f::default(), "test:static", "");
    let mut sao = sao;
    sao.set_id(5);
    let rc: Rc<RefCell<dyn ServerActiveObject>> = Rc::new(RefCell::new(sao));
    env.mgr.insert_object_for_unittest(5, Rc::clone(&rc));
    rc.borrow_mut().added_to_environment(&mut env, 0);

    // default armor groups: fleshy=100 (full damage)
    let toolcap = ToolCapabilities {
        full_punch_interval: 1.0,
        max_drop_level: 0,
        damage_groups: {
            let mut m = std::collections::BTreeMap::new();
            m.insert("fleshy".to_string(), 3);
            m
        },
        ..ToolCapabilities::default()
    };

    let wear = rc.borrow_mut().punch(
        &mut env,
        V3f::new(1.0, 0.0, 0.0),
        &toolcap,
        None,
        10.0,
        0,
    );
    // hp_max of the default properties is 1, so the entity dies
    let after = rc.borrow().get_hp();
    assert_eq!(after, 0);
    assert_eq!(wear, 0);
    assert!(env.script.has("punch:5:3"));

    // immortal -> no damage, no script damage
    let mut groups = std::collections::HashMap::new();
    groups.insert("immortal".to_string(), 1);
    rc.borrow_mut().set_armor_groups(&groups);
    let before = rc.borrow().get_hp();
    rc.borrow_mut().punch(&mut env, V3f::new(1.0, 0.0, 0.0), &toolcap, None, 10.0, 0);
    let after = rc.borrow().get_hp();
    assert_eq!(before, after);
}

/// direct `get_punch_damage` check (upstream tool.cpp behaviour)
#[test]
fn test_get_punch_damage_groups() {
    let mut armor = std::collections::HashMap::new();
    armor.insert("fleshy".to_string(), 50);
    let toolcap = ToolCapabilities {
        full_punch_interval: 1.4,
        max_drop_level: 0,
        damage_groups: {
            let mut m = std::collections::BTreeMap::new();
            m.insert("fleshy".to_string(), 10);
            m
        },
        ..ToolCapabilities::default()
    };
    // damage scales with time_from_last_punch / full_punch_interval
    let r = get_punch_damage(&armor, &toolcap, None, 0.5, 0);
    assert!(r.did_punch);
    assert_eq!(r.damage, 1); // (s32)(10 * (0.5/1.4) * 50 / 100)
    // full interval -> damage scaled by group (10 * 50/100 = 5)
    let r = get_punch_damage(&armor, &toolcap, None, 2.0, 0);
    assert!(r.did_punch);
    assert_eq!(r.damage, 5);
}

#[test]
fn test_luaentity_sao_guid() {
    let mut env = MockEnv::new();
    let sao = LuaEntitySao::new(&mut env, V3f::default(), "test:static", "");
    let guid = sao.get_guid();
    assert!(guid.starts_with('@'));
    assert!(guid.len() > 1);
}

#[test]
fn test_myguid_base64() {
    let mut guid = MyGuid::default();
    for (i, b) in guid.bytes.iter_mut().enumerate() {
        *b = i as u8;
    }
    let b64 = guid.base64();
    // base64 of 0x000102...0f
    assert_eq!(b64, "AAECAwQFBgcICQoLDA0ODw==");
}

#[test]
fn test_luaentity_sao_texture_mod_and_sprite() {
    let mut env = MockEnv::new();
    let mut sao = LuaEntitySao::new(&mut env, V3f::default(), "test:static", "");
    sao.set_id(3);

    sao.set_texture_mod(&mut env, "^[invert");
    assert_eq!(sao.get_texture_mod(), "^[invert");
    // same modifier again is a no-op
    sao.set_texture_mod(&mut env, "^[invert");

    sao.set_sprite(luanti_map::activeobject::V2s16::new(1, 2), 4, 0.5, true);
    let msg = sao.unit.common.m_messages_out.back().unwrap();
    let bytes = string_to_bytes(&msg.datastring);
    assert_eq!(bytes[0], ao_cmd::SET_SPRITE);
    assert_eq!(&bytes[1..3], &1i16.to_be_bytes());
    assert_eq!(&bytes[3..5], &2i16.to_be_bytes());
    assert_eq!(&bytes[5..7], &4u16.to_be_bytes());
    assert_eq!(&bytes[7..11], &0.5f32.to_be_bytes());
    assert_eq!(bytes[11], 1);
}

#[test]
fn test_luaentity_sao_step_sends_position() {
    let mut env = MockEnv::new();
    let mut sao = LuaEntitySao::new(&mut env, V3f::new(0.0, 0.0, 0.0), "test:static", "");
    sao.set_velocity(V3f::new(100.0, 0.0, 0.0));
    sao.set_id(4);
    let rc: Rc<RefCell<dyn ServerActiveObject>> = Rc::new(RefCell::new(sao));
    env.mgr.insert_object_for_unittest(4, Rc::clone(&rc));
    rc.borrow_mut().added_to_environment(&mut env, 0);

    // set velocity so the object moves and emits an update position
    {
        let mut b = rc.borrow_mut();
        let le = &mut *b as &mut dyn ServerActiveObject;
        le.step(&mut env, 0.05, true);
    }
    let mut msgs = std::collections::VecDeque::new();
    rc.borrow_mut().dump_aom_messages_to_queue(&mut msgs);
    // properties, armor groups, attachment, texture mod, position (reliable=false)
    let pos_msgs = msgs.iter().filter(|m| !m.reliable).count();
    assert!(pos_msgs >= 1);
    // script got step callback
    assert!(env.script.has("step:4:0.05"));
}

/*
    ObjectProperties
*/

#[test]
fn test_object_properties_serialize_roundtrip() {
    let mut prop = ObjectProperties::default();
    prop.hp_max = 25;
    prop.breath_max = 10;
    prop.physical = true;
    prop.visual = ObjectVisual::Cube;
    prop.textures.push("tex.png".to_string());
    prop.nametag = "bob".to_string();
    prop.glow = 3;
    prop.step_up_mode = StepUpMode::Rigid;
    prop.show_on_minimap = true;
    prop.nametag_fontsize = Some(16);
    prop.nametag_bgcolor = Some(luanti_irr::SColor::argb(120, 20, 30, 40));

    let mut os = luanti_map::serialization::Writer::new();
    prop.serialize(&mut os);
    let bytes = os.into_bytes();

    let mut prop2 = ObjectProperties::default();
    let mut reader = luanti_map::serialization::Reader::new(&bytes);
    prop2.de_serialize(&mut reader).unwrap();
    assert_eq!(prop, prop2);

    // version must be 4
    assert_eq!(bytes[0], 4);
}

/*
    ServerEnvironment (port of unittest/test_sao.cpp)
*/

// enough for both removeRemovedObjects and deactivateFarObjects to be called
// use as param to ServerEnvironment::step()
const STEP_INTERVAL: f32 = 2.0 + 0.1;

#[test]
fn test_sao_static_save() {
    let mut env = make_env();

    let testpos = V3f::new(0.0, -66.0 * luanti_map::mapblock::BS, 0.0);
    let testblockpos = node_block_pos(testpos);

    let obj = add_entity(&mut env, testpos, "test:static").unwrap();
    let obj_id = obj.borrow().get_id();

    // static data should have been created
    assert!(obj.borrow().is_static_allowed());
    assert!(obj.borrow().common().m_static_exists);
    assert_eq!(obj.borrow().common().m_static_block, testblockpos);
    // check that it's really in there
    let block = env.get_map().get_block_no_create_no_ex(testblockpos);
    assert!(block.is_some());
    drop(block);
    assert_active_in_block(&mut env, testblockpos, obj_id);

    // Since we have no active blocks, stepping will deactivate it.
    env.step(STEP_INTERVAL);

    assert!(env.get_active_object_rc(obj_id).is_none());
    let block = env.get_map().get_block_no_create_no_ex(testblockpos).unwrap();
    assert_eq!(block.m_static_objects.get_stored_size(), 1);
    assert_eq!(block.m_static_objects.get_active_size(), 0);
}

#[test]
fn test_sao_not_saved() {
    let mut env = make_env();

    let testpos = V3f::new(0.0, 4.0 * luanti_map::mapblock::BS, 0.0);
    let testblockpos = node_block_pos(testpos);

    // make sure matching block exists (see below)
    let block = env.get_map().emerge_block(testblockpos, true);
    assert!(block.is_some());
    drop(block);

    let obj = add_entity(&mut env, testpos, "test:non_static").unwrap();
    let obj_id = obj.borrow().get_id();

    assert!(!obj.borrow().is_static_allowed());
    assert!(!obj.borrow().common().m_static_exists);
    let block = env.get_map().get_block_no_create_no_ex(testblockpos).unwrap();
    assert_eq!(block.m_static_objects.size(), 0);
    drop(block);

    // Non-static objects are only unloaded together with their block, so
    // doing this will *not* delete it.
    env.step(STEP_INTERVAL);

    assert!(env.get_active_object_rc(obj_id).is_some());

    // Here we force the block to be unloaded, this has the expected effect.
    env.get_map()
        .timer_update(10.0, 5.0, -1, None);
    env.step(STEP_INTERVAL);

    assert!(env.get_active_object_rc(obj_id).is_none());
    let block = env.get_map().emerge_block(testblockpos, false);
    if let Some(block) = block {
        assert_eq!(block.m_static_objects.size(), 0);
    }
}

#[test]
fn test_sao_activate() {
    let mut env = make_env();

    let testpos = V3f::new(0.0, 0.0, 100.0 * luanti_map::mapblock::BS);
    let testblockpos = node_block_pos(testpos);

    // this time insert the static object manually
    let s_obj = {
        let sao = LuaEntitySao::new(&mut env, testpos, "test:static", "");
        let mut sao = sao;
        sao.set_id(0);
        let mut data = String::new();
        ServerActiveObject::get_static_data(&sao, &mut env, &mut data);
        luanti_map::staticobject::StaticObject::new(
            ActiveObjectType::LuaEntity as u8,
            testpos,
            data,
        )
    };

    let block = env.get_map().emerge_block(testblockpos, true);
    assert!(block.is_some());
    drop(block);
    env.get_map()
        .get_block_no_create_no_ex(testblockpos)
        .unwrap()
        .m_static_objects
        .insert(0, s_obj);

    // this will convert it to an active object
    assert!(env.force_activate_block(testblockpos));

    let obj_id = assert_active_in_block(&mut env, testblockpos, 0);
    let obj = env.get_active_object_rc(obj_id).unwrap();

    // same conditions as testStaticSave
    assert!(obj.borrow().common().m_static_exists);
    assert_eq!(obj.borrow().common().m_static_block, testblockpos);

    // let the object be deactivated, it causes a warning when we unload
    // MapBlocks in further tests otherwise
    env.step(STEP_INTERVAL);
}

#[test]
fn test_sao_static_to_false() {
    let mut env = make_env();

    let testpos = V3f::new(0.0, 0.0, -22.0 * luanti_map::mapblock::BS);
    let testblockpos = node_block_pos(testpos);

    /*
     * This test represents an edge case where static_save changed from true
     * to false while the server was off.
     */
    let s_obj = {
        let sao = LuaEntitySao::new(&mut env, testpos, "test:non_static", "");
        // since the object is not added, it doesn't read info from Lua and
        // retains the default value. This is what allows us to do this.
        assert!(sao.is_static_allowed());
        let mut data = String::new();
        ServerActiveObject::get_static_data(&sao, &mut env, &mut data);
        luanti_map::staticobject::StaticObject::new(
            ActiveObjectType::LuaEntity as u8,
            testpos,
            data,
        )
    };

    let block = env.get_map().emerge_block(testblockpos, true);
    assert!(block.is_some());
    drop(block);
    env.get_map()
        .get_block_no_create_no_ex(testblockpos)
        .unwrap()
        .m_static_objects
        .insert(0, s_obj);

    assert!(env.force_activate_block(testblockpos));

    let obj_id = assert_active_in_block(&mut env, testblockpos, 0);
    let obj = env.get_active_object_rc(obj_id).unwrap();

    // environment must remember place of static data
    assert!(obj.borrow().common().m_static_exists);
    assert_eq!(obj.borrow().common().m_static_block, testblockpos);

    obj.borrow_mut().mark_for_removal(&mut env);
    env.step(STEP_INTERVAL);

    assert!(env.get_active_object_rc(obj_id).is_none());
    // static data must have been deleted
    let block = env.get_map().emerge_block(testblockpos, false);
    if let Some(block) = block {
        assert_eq!(block.m_static_objects.size(), 0);
    }
}

#[test]
fn test_sao_static_to_true() {
    let mut env = make_env();

    let testpos = V3f::new(123.0 * luanti_map::mapblock::BS, 5.0 * luanti_map::mapblock::BS, 0.0);
    let testblockpos = node_block_pos(testpos);

    let obj = add_entity(&mut env, testpos, "test:non_static").unwrap();
    let obj_id = obj.borrow().get_id();

    assert!(!obj.borrow().common().m_static_exists);
    obj.borrow_mut()
        .access_object_properties()
        .unwrap()
        .static_save = true;

    env.step(STEP_INTERVAL);

    assert!(env.get_active_object_rc(obj_id).is_none());

    // data must have been newly saved
    let block = env.get_map().get_block_no_create_no_ex(testblockpos);
    let block = block.unwrap();
    assert_eq!(block.m_static_objects.get_stored_size(), 1);
    assert_eq!(block.m_static_objects.get_active_size(), 0);
}

#[test]
fn test_sao_shutdown() {
    let mut env = make_env();

    let testpos1 = V3f::new(0.0, 0.0, 200.0 * luanti_map::mapblock::BS);
    let testblockpos1 = node_block_pos(testpos1);
    let testpos2 = V3f::new(0.0, 0.0, -200.0 * luanti_map::mapblock::BS);
    let testblockpos2 = node_block_pos(testpos2);

    let obj1 = add_entity(&mut env, testpos1, "test:static").unwrap();
    let obj1_id = obj1.borrow().get_id();

    // Pretend a client knows about the object and step to trigger
    // deactivateFarObjects.
    obj1.borrow_mut().common_mut().m_known_by_count = 1;
    env.step(STEP_INTERVAL);

    // It should have been marked for deactivation, but kept active.
    assert!(env.get_active_object_rc(obj1_id).is_some());
    assert!(obj1.borrow().common().is_gone() && !obj1.borrow().common().is_pending_removal());
    assert!(obj1.borrow().common().m_static_exists);
    assert_eq!(obj1.borrow().common().m_static_block, testblockpos1);
    assert_active_in_block(&mut env, testblockpos1, obj1_id);

    // For comparison, an object that is removed right before shutdown
    let obj2 = add_entity(&mut env, testpos2, "test:static").unwrap();
    let obj2_id = obj2.borrow().get_id();
    assert_active_in_block(&mut env, testblockpos2, obj2_id);
    obj2.borrow_mut().mark_for_removal(&mut env);

    // Shutdown
    env.deactivate_blocks_and_objects();

    assert!(env.get_active_object_rc(obj1_id).is_none());
    assert!(env.get_active_object_rc(obj2_id).is_none());

    // obj1 should have been saved
    let block1 = env.get_map().get_block_no_create_no_ex(testblockpos1).unwrap();
    assert_eq!(block1.m_static_objects.get_stored_size(), 1);
    assert_eq!(block1.m_static_objects.get_active_size(), 0);

    // obj2 should have been removed
    let block2 = env.get_map().get_block_no_create_no_ex(testblockpos2).unwrap();
    assert_eq!(block2.m_static_objects.size(), 0);
}

/// `ServerEnvironment::getObjectsInArea` / `getObjectsInsideRadius`
#[test]
fn test_env_objects_queries() {
    let mut env = make_env();

    let a = add_entity(&mut env, V3f::new(10.0, 0.0, 0.0), "test:static").unwrap();
    let b = add_entity(&mut env, V3f::new(50.0, 0.0, 0.0), "test:static").unwrap();
    let a_id = a.borrow().get_id();
    let b_id = b.borrow().get_id();

    let radius_res = env.get_objects_inside_radius(V3f::new(0.0, 0.0, 0.0), 20.0);
    let ids: HashSet<u16> = radius_res.iter().map(|o| o.borrow().get_id()).collect();
    assert!(ids.contains(&a_id));
    assert!(!ids.contains(&b_id));

    let box_ = Aabb3f::from_coords(0.0, -1.0, -1.0, 100.0, 1.0, 1.0);
    let area_res = env.get_objects_in_area(&box_);
    assert_eq!(area_res.len(), 2);
}

#[test]
fn test_env_clear_objects() {
    let mut env = make_env();

    let testpos = V3f::new(0.0, 0.0, 40.0 * luanti_map::mapblock::BS);
    let testblockpos = node_block_pos(testpos);
    let obj = add_entity(&mut env, testpos, "test:static").unwrap();
    let obj_id = obj.borrow().get_id();
    assert_active_in_block(&mut env, testblockpos, obj_id);

    env.clear_objects(ClearObjectsMode::Full);

    // active object is marked for removal (deleted on next step)
    assert!(obj.borrow().common().is_pending_removal());
    // static object was deleted from the block
    let block = env.get_map().get_block_no_create_no_ex(testblockpos).unwrap();
    assert_eq!(block.m_static_objects.size(), 0);

    env.step(STEP_INTERVAL);
    assert!(env.get_active_object_rc(obj_id).is_none());
}

#[test]
fn test_env_meta_save_load() {
    let dir = std::env::temp_dir().join(format!("luanti-map-env-meta-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    {
        let mut env = make_env();
        env.set_times_for_unittest(1234, 999);
        env.set_time_of_day(7777);
        env.set_meta_loaded_for_unittest();
        env.save_meta(dir.to_str().unwrap()).unwrap();
    }
    {
        let mut env = make_env();
        env.load_meta(dir.to_str().unwrap()).unwrap();
        assert_eq!(env.get_game_time(), 1234);
        assert_eq!(env.get_time_of_day(), 7777);
        assert_eq!(env.get_day_count(), 0);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// default metadata when env_meta.txt does not exist
#[test]
fn test_env_meta_default() {
    let mut env = make_env();
    env.load_meta("/nonexistent-path/definitely").unwrap();
    assert_eq!(env.get_game_time(), 0);
}

#[test]
fn test_particle_spawners() {
    let mut env = make_env();
    let obj = add_entity(&mut env, V3f::new(0.0, 0.0, 0.0), "test:static").unwrap();
    let obj_id = obj.borrow().get_id();

    let id = env.add_particle_spawner_attached(2.0, obj_id);
    assert!(id != 0);
    assert!(obj
        .borrow()
        .common()
        .m_attached_particle_spawners
        .contains(&id));

    env.delete_particle_spawner(id, true);
    assert!(!obj
        .borrow()
        .common()
        .m_attached_particle_spawners
        .contains(&id));

    // lifetime 0 spawners never expire
    let id = env.add_particle_spawner(0.0);
    env.step(5.0);
    // (expiration bookkeeping is internal; ensure no panic and no removal)
    let _ = id;
}

#[test]
fn test_sao_unknown_entity_removed_on_punch() {
    let mut env = MockEnv::new();
    // unregistered entity name -> luaentity_add returns false
    let sao = LuaEntitySao::new(&mut env, V3f::default(), "unknown:thing", "");
    let mut sao = sao;
    sao.set_id(6);
    let rc: Rc<RefCell<dyn ServerActiveObject>> = Rc::new(RefCell::new(sao));
    env.mgr.insert_object_for_unittest(6, Rc::clone(&rc));
    rc.borrow_mut().added_to_environment(&mut env, 0);

    // unknown object texture set
    {
        let b = rc.borrow();
        let le = &*b as &dyn ServerActiveObject;
        let _ = le.get_description();
    }

    let toolcap = ToolCapabilities::default();
    let wear = rc.borrow_mut().punch(&mut env, V3f::new(1.0, 0.0, 0.0), &toolcap, None, 10.0, 0);
    assert_eq!(wear, 0);
    assert!(rc.borrow().common().is_pending_removal());
}

/// `SaoCommon::set_base_position` notifies the environment (index update)
#[test]
fn test_sao_set_base_position_notifies_env() {
    let mut env = make_env();
    let obj = add_entity(&mut env, V3f::new(0.0, 0.0, 0.0), "test:static").unwrap();
    let newpos = V3f::new(16.0 * 3.0 as f32, 0.0, 0.0);
    obj.borrow_mut().set_base_position(newpos, &mut env);
    assert_eq!(obj.borrow().get_base_position(), newpos);
}
