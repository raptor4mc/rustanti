//! ServerActiveObject (upstream: `src/server/serveractiveobject.{h,cpp}`).
//!
//! Some planning (upstream comment):
//! * Server environment adds an active object, which gets the id 1
//! * The active object list is scanned for each client once in a while,
//!   and it finds out what objects have been added that are not known
//!   by the client yet.
//! * Environment converts objects to static data and static data to
//!   objects, based on how close players are to them.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>

use std::collections::HashSet;
use std::rc::Rc;
use std::cell::RefCell;
use std::collections::VecDeque;

use crate::irr_math::{V3f, V3s16};
use crate::activeobject::{BoneOverrideMap, ActiveObject, ActiveObjectMessage,
    ActiveObjectType, BoneOverride, ObjectT, ao_cmd,
};
use crate::itemgroup::ItemGroupList;
use crate::inventory::ItemStack;
use crate::mapblock::BS;
use crate::tool::ToolCapabilities;
use crate::object_properties::ObjectProperties;
use crate::serialization::Writer;

/// `InventoryLocation` (upstream: `src/inventorymanager.h`) — minimal port;
/// the full inventory manager is a later wave.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum InventoryLocation {
    #[default]
    Invalid,
    CurrentPlayer,
    Player(String),
    NodeMeta { p: V3s16 },
    Detached(String),
}

/// `scene::TrackId`
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TrackId {
    Numeric(u16),
    Name(String),
}

/// `scene::TrackAnimSpec`
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrackAnimSpec {
    pub min_frame: f32,
    pub max_frame: f32,
    /// can be negative for reversed playback
    pub fps: f32,
    pub loop_: bool,
    /// timespan in seconds over which to lerp to the new animation
    pub blend_duration: f32,
    /// higher priority tracks override lower priority tracks
    pub priority: i32,
    /// must be in [min_frame, max_frame]
    pub cur_frame: f32,
    /// how many seconds of blending have passed so far
    pub blend_progress: f32,
}

impl TrackAnimSpec {
    /// `setFrameRange`
    pub fn set_frame_range(&mut self, frame1: f32, frame2: f32) {
        self.min_frame = frame1.min(frame2).max(0.0);
        self.max_frame = frame1.max(frame2).max(0.0);
    }
}

/// `PlayerHPChangeReason` (upstream: `src/server/player_sao.h`) — minimal
/// port; the full player SAO is a later wave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerHPChangeReasonType {
    PlayerPunch,
    Fall,
    NodeDamage,
    Drowning,
    Respawn,
    Lua,
    SetHP,
}

#[derive(Debug, Clone)]
pub struct PlayerHPChangeReason {
    pub type_: PlayerHPChangeReasonType,
    /// id of the object responsible (upstream `object` pointer)
    pub object: Option<u16>,
    pub lua_message: String,
    pub from_luachain: bool,
    pub has_typed: bool,
}

impl Default for PlayerHPChangeReason {
    fn default() -> Self {
        PlayerHPChangeReason {
            type_: PlayerHPChangeReasonType::SetHP,
            object: None,
            lua_message: String::new(),
            from_luachain: false,
            has_typed: true,
        }
    }
}

impl PlayerHPChangeReason {
    pub fn player_punch(object: Option<u16>) -> Self {
        PlayerHPChangeReason {
            type_: PlayerHPChangeReasonType::PlayerPunch,
            object,
            ..Default::default()
        }
    }
}

/// `MyGUID` (upstream: `src/util/guid.h`)
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MyGuid {
    pub bytes: [u8; 16],
}

impl MyGuid {
    /// `base64`
    pub fn base64(&self) -> String {
        const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in self.bytes.chunks(3) {
            let b = [
                chunk[0],
                chunk.get(1).copied().unwrap_or(0),
                chunk.get(2).copied().unwrap_or(0),
            ];
            let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | (b[2] as u32);
            out.push(TABLE[(n >> 18) as usize & 63] as char);
            out.push(TABLE[(n >> 12) as usize & 63] as char);
            out.push(if chunk.len() > 1 {
                TABLE[(n >> 6) as usize & 63] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                TABLE[n as usize & 63] as char
            } else {
                '='
            });
        }
        out
    }

    /// `serialize`
    pub fn serialize(&self, os: &mut Writer) {
        for b in &self.bytes {
            os.write_u8(*b);
        }
    }

    /// `deSerialize`
    pub fn de_serialize(&mut self, is: &mut crate::serialization::Reader<'_>) -> Result<(), crate::serialization::SerializationError> {
        for slot in &mut self.bytes {
            *slot = is.read_u8()?;
        }
        Ok(())
    }
}

/// `GUIDGenerator`
#[derive(Debug, Default)]
pub struct GuidGenerator {
    state: u64,
}

impl GuidGenerator {
    pub fn new(seed: u64) -> Self {
        GuidGenerator { state: seed }
    }

    /// `next` — deterministic xorshift splitmix (upstream uses an OS-seeded
    /// mt19937_64; tests seed this generator explicitly).
    #[allow(clippy::should_implement_trait)] // upstream name
    pub fn next(&mut self) -> MyGuid {
        self.state = self
            .state
            .wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^= z >> 31;
        let rand1 = z;
        self.state = self.state.wrapping_add(0x9E3779B97F4A7C15);
        let mut z2 = self.state;
        z2 = (z2 ^ (z2 >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z2 = (z2 ^ (z2 >> 27)).wrapping_mul(0x94D049BB133111EB);
        z2 ^= z2 >> 31;
        let rand2 = z2;
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&rand1.to_ne_bytes());
        bytes[8..].copy_from_slice(&rand2.to_ne_bytes());
        MyGuid { bytes }
    }
}

/// Script hooks used by the SAO stack (upstream: `ServerScripting` /
/// `ScriptApiEntity` etc.). Implemented by the script engine host; the
/// default implementation is a no-op so tests can use a recording mock.
#[allow(unused_variables)]
pub trait ServerEnvironmentScript {
    /// `ScriptApiBase::addObjectReference` (object resolved by id)
    fn add_object_reference(&mut self, id: u16) {}
    /// `ScriptApiBase::removeObjectReference`
    fn remove_object_reference(&mut self, id: u16) {}
    /// `luaentity_Add`
    fn luaentity_add(&mut self, id: u16, name: &str) -> bool {
        false
    }
    /// `luaentity_GetProperties` — returns the properties set by the entity
    /// definition, or None if unregistered.
    fn luaentity_get_properties(&mut self, id: u16, name: &str) -> Option<ObjectProperties> {
        None
    }
    /// `luaentity_Activate`
    fn luaentity_activate(&mut self, id: u16, staticdata: &str, dtime_s: u32) {}
    /// `luaentity_GetStaticdata`
    fn luaentity_get_staticdata(&mut self, id: u16) -> Option<String> {
        None
    }
    /// `luaentity_Step` — returns true if a collision move result was handled.
    fn luaentity_step(&mut self, id: u16, dtime: f32) -> bool {
        false
    }
    /// `luaentity_Punch` — returns true if damage was handled by Lua.
    /// `puncher` is the punching object's id (None = no puncher).
    fn luaentity_punch(
        &mut self,
        id: u16,
        puncher: Option<u16>,
        time_from_last_punch: f32,
        toolcap: &ToolCapabilities,
        dir: V3f,
        damage: i32,
    ) -> bool {
        false
    }
    /// `luaentity_Rightclick`
    fn luaentity_rightclick(&mut self, id: u16, clicker: Option<u16>) {}
    /// `luaentity_on_attach_child`
    fn luaentity_on_attach_child(&mut self, parent_id: u16, child_id: u16) {}
    /// `luaentity_on_detach`
    fn luaentity_on_detach(&mut self, id: u16, parent_id: Option<u16>) {}
    /// `luaentity_on_detach_child`
    fn luaentity_on_detach_child(&mut self, parent_id: u16, child_id: u16) {}
    /// `luaentity_on_death`
    fn luaentity_on_death(&mut self, id: u16, killer: Option<u16>) {}
    /// `luaentity_Deactivate`
    fn luaentity_deactivate(&mut self, id: u16, removal: bool) {}
    /// `luaentity_Remove`
    fn luaentity_remove(&mut self, id: u16) {}
    /// `ScriptApiNode::node_on_timer`
    fn node_on_timer(&mut self, p: V3s16, elapsed: f32, timeout: f32) -> bool {
        false
    }
    /// `ScriptApiEnv::environment_Step`
    fn environment_step(&mut self, dtime: f32) {}
    /// `has_on_mapblocks_changed`
    fn has_on_mapblocks_changed(&self) -> bool {
        false
    }
    /// `on_mapblocks_changed`
    fn on_mapblocks_changed(&mut self, blocks: &HashSet<V3s16>) {}
}

/// Environment API surface used by SAOs (upstream: back-pointer
/// `ServerActiveObject::m_env`). Implemented by `ServerEnvironment` and by
/// test mocks.
pub trait SaoEnvApi {
    /// `ServerEnvironment::getActiveObject`
    fn get_active_object_rc(
        &mut self,
        id: u16,
    ) -> Option<Rc<RefCell<dyn ServerActiveObject>>>;
    /// `ServerEnvironment::updateObjectPos`
    fn update_object_pos(&mut self, id: u16, pos: V3f);
    /// `ServerEnvironment::getScriptIface`
    fn script(&mut self) -> &mut dyn ServerEnvironmentScript;
    /// `ServerEnvironment::getGUIDGenerator().next()`
    fn next_guid(&mut self) -> MyGuid;
    /// `ServerEnvironment::getSendRecommendedInterval`
    fn get_send_recommended_interval(&self) -> f32;
    /// `ServerEnvironment::deleteParticleSpawner`
    fn delete_particle_spawner(&mut self, id: u32, remove_from_object: bool);
}

/// Shared state of every `ServerActiveObject` (upstream member variables of
/// the C++ class; Rust traits cannot carry fields, so implementations embed
/// this struct and expose it via `common`/`common_mut`).
#[derive(Debug, Clone, Default)]
pub struct SaoCommon {
    pub m_id: ObjectT,
    /// `m_base_position` — set_base_position updates index and MUST be called
    pub m_base_position: V3f,
    /// Number of players which know about this object.
    pub m_known_by_count: u16,
    /// Whether the object's static data has been stored to a block.
    /// Note that `!is_static_allowed() && m_static_exists` is a valid state.
    pub m_static_exists: bool,
    /// The block from which the object was loaded from.
    pub m_static_block: V3s16,
    /// Names of players to whom the object is to be sent, not considering
    /// parents. `None` = unmanaged (sent to everyone).
    pub m_observers: Observers,
    /// Cached intersection of m_observers of this object and all its parents.
    m_effective_observers: Option<Observers>,
    pub m_attached_particle_spawners: HashSet<u32>,
    /// Same purpose as m_pending_removal but for deactivation.
    pub m_pending_deactivation: bool,
    /// Whether the object is to be removed when nobody knows about it
    /// anymore. Removal is delayed to preserve the id.
    pub m_pending_removal: bool,
    /// Queue of messages to be sent to the client.
    pub m_messages_out: VecDeque<ActiveObjectMessage>,
}

/// Upstream default static block position sentinel `v3s16(1337,1337,1337)`.
pub const SAO_DEFAULT_STATIC_BLOCK: V3s16 = V3s16::new(1337, 1337, 1337);

impl SaoCommon {
    /// `ServerActiveObject::ServerActiveObject`
    pub fn new(id: ObjectT, pos: V3f) -> Self {
        SaoCommon {
            m_id: id,
            m_base_position: pos,
            m_static_block: SAO_DEFAULT_STATIC_BLOCK,
            ..Default::default()
        }
    }

    /// `isGone`
    pub fn is_gone(&self) -> bool {
        self.m_pending_removal || self.m_pending_deactivation
    }

    /// `isPendingRemoval`
    pub fn is_pending_removal(&self) -> bool {
        self.m_pending_removal
    }
}

/// `ServerActiveObject::Observers`
pub type Observers = Option<HashSet<String>>;

/// `ServerActiveObject`
///
/// NOTE: `m_env` can be NULL upstream, but `step()` isn't called if it is
/// (prototypes are used that way). Here the environment is passed as `&mut
/// dyn SaoEnvApi` to the methods that need it.
/// Address of the `dyn ServerActiveObject` value stored inside an
/// `Rc<RefCell<dyn ServerActiveObject>>`.
///
/// `Rc::as_ptr` points at the `RefCell`, whose wrapped object starts after
/// the borrow flag; identity comparisons against `&self` must use this
/// helper (upstream compares raw pointers directly).
pub fn ao_rc_obj_ptr(rc: &Rc<RefCell<dyn ServerActiveObject>>) -> *const u8 {
    // `**rc` is the `RefCell`; `RefCell::as_ptr` yields a fat pointer whose
    // data component addresses the wrapped object itself.
    (**rc).as_ptr() as *const u8
}

#[allow(unused_variables)] // default methods document the upstream parameter names
pub trait ServerActiveObject: ActiveObject {
    fn common(&self) -> &SaoCommon;
    fn common_mut(&mut self) -> &mut SaoCommon;

    /// `getSendType`
    fn get_send_type(&self) -> ActiveObjectType {
        self.get_type()
    }

    /// Called after id has been set and has been inserted in environment.
    /// `addedToEnvironment`
    fn added_to_environment(&mut self, env: &mut dyn SaoEnvApi, dtime_s: u32) {}
    /// Called before removing from environment. `removingFromEnvironment`
    fn removing_from_environment(&mut self, env: &mut dyn SaoEnvApi) {}

    /// `markForRemoval` — safely mark the object for removal.
    fn mark_for_removal(&mut self, env: &mut dyn SaoEnvApi) {
        if !self.common().m_pending_removal {
            self.on_marked_for_removal(env);
            self.common_mut().m_pending_removal = true;
        }
    }

    /// `markForDeactivation` — safely mark the object for deactivation.
    fn mark_for_deactivation(&mut self, env: &mut dyn SaoEnvApi) {
        if !self.common().m_pending_deactivation {
            self.on_marked_for_deactivation(env);
            self.common_mut().m_pending_deactivation = true;
        }
    }

    /// `onMarkedForDeactivation`
    fn on_marked_for_deactivation(&mut self, env: &mut dyn SaoEnvApi) {}
    /// `onMarkedForRemoval`
    fn on_marked_for_removal(&mut self, env: &mut dyn SaoEnvApi) {}

    /// `getBasePosition`
    fn get_base_position(&self) -> V3f {
        self.common().m_base_position
    }

    /// `setBasePosition`
    fn set_base_position(&mut self, pos: V3f, env: &mut dyn SaoEnvApi) {
        let changed = self.common().m_base_position != pos;
        self.common_mut().m_base_position = pos;
        if changed {
            // getEnv() should never be null if the object is in an
            // environment. It may however be null e.g. in tests or database
            // migrations — upstream guards with `if (changed && getEnv())`.
            // Here the caller decides whether to pass a live environment.
            env.update_object_pos(self.get_id(), pos);
        }
    }

    /// `setPos`
    fn set_pos(&mut self, pos: V3f, env: &mut dyn SaoEnvApi) {
        self.set_base_position(pos, env);
    }
    /// `addPos`
    fn add_pos(&mut self, added_pos: V3f, env: &mut dyn SaoEnvApi) {
        let base = self.common().m_base_position + added_pos;
        self.set_base_position(base, env);
    }
    /// `moveTo` — continuous: if true, object does not stop immediately at pos
    fn move_to(&mut self, pos: V3f, continuous: bool, env: &mut dyn SaoEnvApi) {
        self.set_base_position(pos, env);
    }
    /// If object has moved less than this and data has not changed, saving to
    /// disk may be omitted. `getMinimumSavedMovement`
    fn get_minimum_saved_movement(&self) -> f32 {
        2.0 * BS
    }

    /// `getDescription`
    fn get_description(&self) -> String {
        "SAO".to_string()
    }

    /// `step` — send_recommended: true at around 5-10 times a second, same
    /// for all objects.
    fn step(&mut self, env: &mut dyn SaoEnvApi, dtime: f32, send_recommended: bool) {}

    /// The return value of this is passed to the client-side object when it
    /// is created. `getClientInitializationData`
    fn get_client_initialization_data(&self, protocol_version: u16) -> String {
        String::new()
    }

    /// The return value of this is passed to the server-side object when it
    /// is created (converted from static to active).
    /// `getStaticData`
    fn get_static_data(&self, env: &mut dyn SaoEnvApi, result: &mut String) {
        debug_assert!(self.is_static_allowed());
        *result = String::new();
    }

    /// Return false in here to never save and instead remove object on
    /// unload. `isStaticAllowed`
    fn is_static_allowed(&self) -> bool {
        true
    }

    /// `shouldUnload`
    fn should_unload(&self) -> bool {
        true
    }

    /// Returns added tool wear. `punch`
    fn punch(
        &mut self,
        env: &mut dyn SaoEnvApi,
        dir: V3f,
        toolcap: &ToolCapabilities,
        puncher: Option<&Rc<RefCell<dyn ServerActiveObject>>>,
        time_from_last_punch: f32,
        initial_wear: u16,
    ) -> u32 {
        0
    }

    /// `rightClick`
    fn right_click(&mut self, env: &mut dyn SaoEnvApi, clicker: Option<&Rc<RefCell<dyn ServerActiveObject>>>) {}

    /// `setHP`
    fn set_hp(&mut self, env: &mut dyn SaoEnvApi, hp: i32, reason: &PlayerHPChangeReason) {}
    /// `getHP`
    fn get_hp(&self) -> u16 {
        0
    }

    /// Returns a unique ID for this object (persistent across unload, server
    /// restarts). `getGUID`
    fn get_guid(&self) -> String;

    /// `setArmorGroups`
    fn set_armor_groups(&mut self, _armor_groups: &ItemGroupList) {}
    /// `getArmorGroups`
    fn get_armor_groups(&self) -> ItemGroupList {
        ItemGroupList::new()
    }

    // Animation

    /// `setAnimation`
    fn set_animation(&mut self, _track: &TrackId, _anim_spec: &TrackAnimSpec) {}
    /// `stopAnimation`
    fn stop_animation(&mut self, _track: &TrackId) {}
    /// `getAllAnimations`
    fn get_all_animations(&self) -> Vec<(TrackId, TrackAnimSpec)> {
        Vec::new()
    }
    /// `getAnimation`
    fn get_animation(&self, _track: &TrackId) -> Option<TrackAnimSpec> {
        None
    }
    /// `setAnimationSpeed`
    fn set_animation_speed(&mut self, _track: &TrackId, _fps: f32) {}

    /// `setBoneOverride`
    fn set_bone_override(&mut self, _bone: &str, _props: &BoneOverride) {}
    /// `getBoneOverride`
    fn get_bone_override(&self, _bone: &str) -> BoneOverride {
        BoneOverride::default()
    }
    /// `getBoneOverrides`
    fn get_bone_overrides(&self) -> BoneOverrideMap {
        BoneOverrideMap::new()
    }

    /// `getAttachmentChildIds`
    fn get_attachment_child_ids(&self) -> HashSet<ObjectT> {
        HashSet::new()
    }
    /// `getParent`
    fn get_parent_rc(&self, env: &mut dyn SaoEnvApi) -> Option<Rc<RefCell<dyn ServerActiveObject>>> {
        None
    }
    /// `accessObjectProperties`
    fn access_object_properties(&mut self) -> Option<&mut ObjectProperties> {
        None
    }
    /// `notifyObjectPropertiesModified`
    fn notify_object_properties_modified(&mut self) {}

    // Inventory and wielded item

    /// `getInventory`
    fn get_inventory(&self) -> Option<&mut crate::inventory::Inventory> {
        None
    }
    /// `getInventoryLocation`
    fn get_inventory_location(&self) -> InventoryLocation {
        InventoryLocation::default()
    }
    /// `setInventoryModified`
    fn set_inventory_modified(&mut self) {}
    /// `getWieldList`
    fn get_wield_list(&self) -> String {
        String::new()
    }
    /// `getWieldIndex`
    fn get_wield_index(&self) -> u16 {
        0
    }
    /// `getWieldedItem`
    fn get_wielded_item(
        &self,
        selected: &mut ItemStack,
        hand: Option<&mut ItemStack>,
    ) -> ItemStack {
        *selected = ItemStack::default();
        if let Some(hand) = hand {
            *hand = ItemStack::default();
        }
        ItemStack::default()
    }
    /// `setWieldedItem`
    fn set_wielded_item(&mut self, _item: &ItemStack) -> bool {
        false
    }

    /// `attachParticleSpawner`
    fn attach_particle_spawner(&mut self, id: u32) {
        self.common_mut().m_attached_particle_spawners.insert(id);
    }
    /// `detachParticleSpawner`
    fn detach_particle_spawner(&mut self, id: u32) {
        self.common_mut().m_attached_particle_spawners.remove(&id);
    }

    /// `generateUpdateInfantCommand`
    fn generate_update_infant_command(
        &self,
        infant_id: u16,
        protocol_version: u16,
    ) -> String {
        let mut os = Writer::new();
        // command
        os.write_u8(ao_cmd::SPAWN_INFANT);
        // parameters
        os.write_u16(infant_id);
        os.write_u8(self.get_send_type() as u8);
        if protocol_version < 38 {
            // Clients since 4aa9a66 so no longer need this data
            // Version 38 is the first bump after that commit.
            // See also: ClientEnvironment::addActiveObject
            let data = self.get_client_initialization_data(protocol_version);
            let mut inner = Writer::new();
            inner.write_string32(&data);
            for b in inner.into_bytes() {
                os.write_u8(b);
            }
        }
        String::from_utf8_lossy(&os.into_bytes()).into_owned()
    }

    /// `dumpAOMessagesToQueue`
    fn dump_aom_messages_to_queue(&mut self, queue: &mut VecDeque<ActiveObjectMessage>) {
        while let Some(msg) = self.common_mut().m_messages_out.pop_front() {
            queue.push_back(msg);
        }
    }

    /// `invalidateEffectiveObservers`
    fn invalidate_effective_observers(&mut self) {
        self.common_mut().invalidate_effective_observers();
    }

    /// `getEffectiveObservers` — cache `m_effective_observers` with the names
    /// of all observers, also indirect observers (object attachment chain).
    fn get_effective_observers(&mut self, env: &mut dyn SaoEnvApi) -> Observers {
        if let Some(cached) = self.common().cached_effective_observers() {
            return cached;
        }

        let own = self.common().m_observers.clone();
        match self.get_parent_rc(env) {
            None => {
                self.common_mut().set_effective_observers(own.clone());
                own
            }
            Some(parent) => {
                let parent_observers = parent.borrow_mut().get_effective_observers(env);
                let Some(parent_observers) = parent_observers else {
                    // parent is unmanaged
                    self.common_mut().set_effective_observers(own.clone());
                    return own;
                };
                let Some(m_observers) = own else {
                    // we are unmanaged
                    let po = Some(parent_observers);
                    self.common_mut().set_effective_observers(po.clone());
                    return po;
                };
                // Set intersection between parent_observers and m_observers
                let mut inter = HashSet::new();
                for observer_name in &m_observers {
                    if parent_observers.contains(observer_name) {
                        inter.insert(observer_name.clone());
                    }
                }
                let res = Some(inter);
                self.common_mut().set_effective_observers(res.clone());
                res
            }
        }
    }

    /// `recalculateEffectiveObservers` — force a recalculation of final
    /// observers (including all parents).
    fn recalculate_effective_observers(&mut self, env: &mut dyn SaoEnvApi) -> Observers {
        // Invalidate final observers for this object and all of its parents.
        self.invalidate_effective_observers();
        let mut parent = self.get_parent_rc(env);
        while let Some(rc) = parent {
            let next = {
                let mut b = rc.borrow_mut();
                b.invalidate_effective_observers();
                b.get_parent_rc(env)
            };
            parent = next;
        }
        // getEffectiveObservers will now be forced to recalculate.
        self.get_effective_observers(env)
    }

    /// `isEffectivelyObservedBy` — whether the object is sent to `player_name`
    fn is_effectively_observed_by(&mut self, player_name: &str, env: &mut dyn SaoEnvApi) -> bool {
        let effective_observers = self.get_effective_observers(env);
        match effective_observers {
            None => true,
            Some(set) => set.contains(player_name),
        }
    }
}

impl SaoCommon {
    pub fn invalidate_effective_observers(&mut self) {
        self.m_effective_observers = None;
    }

    pub fn cached_effective_observers(&self) -> Option<Observers> {
        self.m_effective_observers.clone()
    }

    pub fn set_effective_observers(&mut self, observers: Observers) {
        self.m_effective_observers = Some(observers);
    }
}

impl SaoCommon {
    /// get/set the object id (mirrors `ActiveObject::m_id`, stored here so
    /// trait implementers only need one shared struct).
    pub fn get_id(&self) -> ObjectT {
        self.m_id
    }

    pub fn set_id(&mut self, id: ObjectT) {
        self.m_id = id;
    }
}
