//! LuaEntitySAO (upstream: `src/server/luaentity_sao.{h,cpp}`).
//!
//! Upstream physical movement calls `collisionMoveSimple` (src/collision.h)
//! which is not part of this crate; physical entities integrate kinematically
//! here (no node collisions) and the collision result is reported to the
//! script hook as "not handled".

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>
// Copyright (C) 2013-2020 Luanti core developers & community

use std::rc::Rc;
use std::cell::RefCell;

use crate::activeobject::{
    ActiveObject, ActiveObjectMessage, ActiveObjectType, AttachmentData, ObjectT, ao_cmd,
};
use crate::irr_math::V3f;
use crate::mapblock::BS;
use crate::serialization::{Reader, SerializationError, Writer};
use crate::serveractiveobject::{
    PlayerHPChangeReason, PlayerHPChangeReasonType, SaoCommon, SaoEnvApi, ServerActiveObject,
};
use crate::tool::{get_punch_damage, ToolCapabilities};
use crate::unit_sao::UnitSao;
use crate::activeobject::{DEGTORAD};

/// `LuaEntitySAO`
pub struct LuaEntitySao {
    pub unit: UnitSao,

    m_init_name: String,
    m_init_state: String,
    m_registered: bool,

    m_guid: crate::serveractiveobject::MyGuid,

    m_velocity: V3f,
    m_acceleration: V3f,

    m_last_sent_position: V3f,
    m_last_sent_velocity: V3f,
    m_last_sent_rotation: V3f,
    m_last_sent_position_timer: f32,
    m_last_sent_move_precision: f32,

    m_texture_modifier: String,
    m_texture_modifier_sent: bool,
}

impl LuaEntitySao {
    /// `LuaEntitySAO(env, pos, data)` — used by the environment to load SAO.
    #[allow(unused_assignments)] // initial values mirror upstream declarations
    pub fn from_static_data(
        env: &mut dyn SaoEnvApi,
        pos: V3f,
        data: &str,
    ) -> Result<Self, SerializationError> {
        let mut name = String::new();
        let mut state = String::new();
        let mut hp: u16 = 1;
        let mut velocity = V3f::default();
        let mut rotation = V3f::default();
        let mut guid = crate::serveractiveobject::MyGuid::default();

        // breakable, run for one iteration
        'parse: {
            let bytes: Vec<u8> = data.bytes().collect();
            let mut is = Reader::new(&bytes);
            // Servers < 5.0.0-dev (PROTOCOL_VERSION < 37) had improper
            // compatibility code, only handling exactly 'version=0' and
            // 'version=1'. See commit 67049eba. Thus, we need another
            // variable to build on top of 'version=1'. Ugly hack but works™
            let version2: u8 = 0;
            let version = is.read_u8()?;

            name = is.read_string16()?;
            state = is.read_string32()?;

            if version < 1 {
                break 'parse;
            }

            hp = is.read_u16()?;
            velocity = is.read_v3f1000()?;
            // yaw must be yaw to be backwards-compatible
            rotation.y = is.read_f1000()?;

            let version2 = if is.can_read() { is.read_u8()? } else { version2 };

            if version2 < 1 {
                // PROTOCOL_VERSION < 37
                break 'parse;
            }

            // version2 >= 1
            rotation.x = is.read_f1000()?;
            rotation.z = is.read_f1000()?;

            if version2 < 2 {
                guid = env.next_guid();
                break 'parse;
            }

            guid.de_serialize(&mut is)?;

            // if (version2 < 3)
            //     break;
            // <read new values>
        }

        // create object
        let mut sao = LuaEntitySao {
            unit: UnitSao::new(pos),
            m_init_name: name,
            m_init_state: state,
            m_registered: false,
            m_guid: guid,
            m_velocity: velocity,
            m_acceleration: V3f::default(),
            m_last_sent_position: V3f::default(),
            m_last_sent_velocity: V3f::default(),
            m_last_sent_rotation: V3f::default(),
            m_last_sent_position_timer: 0.0,
            m_last_sent_move_precision: 0.0,
            m_texture_modifier: String::new(),
            m_texture_modifier_sent: false,
        };
        sao.unit.m_hp = hp;
        sao.unit.m_rotation = rotation;
        Ok(sao)
    }

    /// `LuaEntitySAO(env, pos, name, state)` — used by the Lua API.
    pub fn new(env: &mut dyn SaoEnvApi, pos: V3f, name: &str, state: &str) -> Self {
        let guid = env.next_guid();
        LuaEntitySao {
            unit: UnitSao::new(pos),
            m_init_name: name.to_string(),
            m_init_state: state.to_string(),
            m_registered: false,
            m_guid: guid,
            m_velocity: V3f::default(),
            m_acceleration: V3f::default(),
            m_last_sent_position: V3f::default(),
            m_last_sent_velocity: V3f::default(),
            m_last_sent_rotation: V3f::default(),
            m_last_sent_position_timer: 0.0,
            m_last_sent_move_precision: 0.0,
            m_texture_modifier: String::new(),
            m_texture_modifier_sent: false,
        }
    }

    /// `~LuaEntitySAO` — in Rust this is `on_drop`-style; the environment
    /// calls [`LuaEntitySao::destruct`] before removing the object.
    pub fn destruct(&mut self, env: &mut dyn SaoEnvApi) {
        if self.m_registered {
            // This shouldn't but can run when the script API is already gone
            env.script().luaentity_remove(self.unit.common.m_id);
        }

        for attached_particle_spawner in self.unit.common.m_attached_particle_spawners.clone() {
            env.delete_particle_spawner(attached_particle_spawner, false);
        }
    }

    /// `dispatchScriptDeactivate`
    fn dispatch_script_deactivate(&mut self, env: &mut dyn SaoEnvApi, removal: bool) {
        // Ensure that this is in fact a registered entity, and that it isn't
        // already gone. The latter also prevents this from ever being called
        // twice.
        if self.m_registered && !self.unit.common.is_gone() {
            env.script()
                .luaentity_deactivate(self.unit.common.m_id, removal);
        }
    }

    /// `getPropertyPacket`
    fn get_property_packet(&self) -> String {
        self.unit.generate_set_properties_command(&self.unit.m_prop)
    }

    /// `sendPosition`
    fn send_position(&mut self, env: &mut dyn SaoEnvApi, do_interpolate: bool, is_movement_end: bool) {
        // If the object is attached client-side, don't waste bandwidth
        // sending its position to clients
        if self.is_attached() {
            return;
        }

        // Send attachment updates instantly to the client prior updating
        // position
        self.unit.send_outdated_data();

        self.m_last_sent_move_precision = self
            .unit
            .common
            .m_base_position
            .get_distance_from(&self.m_last_sent_position);
        self.m_last_sent_position_timer = 0.0;
        self.m_last_sent_position = self.unit.common.m_base_position;
        self.m_last_sent_velocity = self.m_velocity;
        //m_last_sent_acceleration = m_acceleration;
        self.m_last_sent_rotation = self.unit.m_rotation;

        let update_interval = env.get_send_recommended_interval();

        let str = UnitSao::generate_update_position_command(
            self.unit.common.m_base_position,
            self.m_velocity,
            self.m_acceleration,
            self.unit.m_rotation,
            do_interpolate,
            is_movement_end,
            update_interval,
            self.unit.m_rotation_interpolate,
        );
        // Reset per-update rotation interpolation flag to default
        self.unit.m_rotation_interpolate = true;
        // create message and add to list
        self.unit.common.m_messages_out.push_back(ActiveObjectMessage::new(
            self.unit.common.m_id,
            false,
            str,
        ));
    }

    /// `generateSetTextureModCommand`
    fn generate_set_texture_mod_command(&self) -> String {
        let mut os = Writer::new();
        // command
        os.write_u8(ao_cmd::SET_TEXTURE_MOD);
        // parameters
        os.write_string16(&self.m_texture_modifier);
        bytes_to_string(&os.into_bytes())
    }

    /// `generateSetSpriteCommand`
    fn generate_set_sprite_command(
        p: crate::activeobject::V2s16,
        num_frames: u16,
        framelength: f32,
        select_horiz_by_yawpitch: bool,
    ) -> String {
        let mut os = Writer::new();
        // command
        os.write_u8(ao_cmd::SET_SPRITE);
        // parameters
        os.write_v2s16(p);
        os.write_u16(num_frames);
        os.write_f32(framelength);
        os.write_u8(select_horiz_by_yawpitch as u8);
        bytes_to_string(&os.into_bytes())
    }

    fn is_attached(&self) -> bool {
        self.unit.m_attachment.parent_id != 0
    }
}

/// Convert raw bytes into an `String` (upstream `std::ostringstream` bytes).
fn bytes_to_string(b: &[u8]) -> String {
    b.iter().map(|&c| c as char).collect()
}

impl LuaEntitySao {
    /// Environment-aware `getStaticData`: asks the script for staticdata of
    /// registered entities (upstream merges this into `getStaticData`).
    pub fn write_static_data(&mut self, env: &mut dyn SaoEnvApi, result: &mut String) {
        if self.m_registered {
            if let Some(state) = env.script().luaentity_get_staticdata(self.unit.common.m_id) {
                self.m_init_state = state;
            }
        }
        let mut out = String::new();
        ServerActiveObject::get_static_data(self, env, &mut out);
        *result = out;
    }

    /// `setVelocity`
    pub fn set_velocity(&mut self, velocity: V3f) {
        self.m_velocity = velocity;
    }
    /// `addVelocity`
    pub fn add_velocity(&mut self, velocity: V3f) {
        self.m_velocity = self.m_velocity + velocity;
    }
    /// `getVelocity`
    pub fn get_velocity(&self) -> V3f {
        self.m_velocity
    }
    /// `setAcceleration`
    pub fn set_acceleration(&mut self, acceleration: V3f) {
        self.m_acceleration = acceleration;
    }
    /// `getAcceleration`
    pub fn get_acceleration(&self) -> V3f {
        self.m_acceleration
    }
    /// `setTextureMod`
    pub fn set_texture_mod(&mut self, _env: &mut dyn SaoEnvApi, m: &str) {
        if self.m_texture_modifier == m {
            return;
        }
        self.m_texture_modifier = m.to_string();
        self.m_texture_modifier_sent = false;
    }
    /// `getTextureMod`
    pub fn get_texture_mod(&self) -> String {
        self.m_texture_modifier.clone()
    }
    /// `setSprite`
    pub fn set_sprite(
        &mut self,
        p: crate::activeobject::V2s16,
        num_frames: u16,
        framelength: f32,
        select_horiz_by_yawpitch: bool,
    ) {
        let str = Self::generate_set_sprite_command(p, num_frames, framelength, select_horiz_by_yawpitch);
        // create message and add to list
        self.unit.common.m_messages_out.push_back(ActiveObjectMessage::new(
            self.unit.common.m_id,
            true,
            str,
        ));
    }
    /// `getName`
    pub fn get_name(&self) -> String {
        self.m_init_name.clone()
    }

    /// `addedToEnvironment`
    pub fn added_to_environment(&mut self, env: &mut dyn SaoEnvApi, dtime_s: u32) {
        // Create entity from name
        self.m_registered = env
            .script()
            .luaentity_add(self.unit.common.m_id, &self.m_init_name.clone());

        if self.m_registered {
            // Get properties
            if let Some(prop) = env
                .script()
                .luaentity_get_properties(self.unit.common.m_id, &self.m_init_name.clone())
            {
                self.unit.m_prop = prop;
            }
            // Initialize HP from properties
            self.unit.m_hp = self.unit.m_prop.hp_max;
            // Activate entity, supplying serialized state
            env.script().luaentity_activate(
                self.unit.common.m_id,
                &self.m_init_state.clone(),
                dtime_s,
            );
        } else {
            // It's an unknown object
            // Use entitystring as infotext for debugging
            self.unit.m_prop.infotext = self.m_init_name.clone();
            // Set unknown object texture
            self.unit.m_prop.textures.clear();
            self.unit.m_prop.textures.push("unknown_object.png".to_string());
        }
    }
}

impl ActiveObject for LuaEntitySao {
    fn get_id(&self) -> u16 {
        self.unit.common.m_id
    }
    fn set_id(&mut self, id: u16) {
        self.unit.common.m_id = id;
    }
    fn get_type(&self) -> ActiveObjectType {
        ActiveObjectType::LuaEntity
    }
    fn get_collision_box(&self, toset: &mut crate::irr_math::Aabb3f) -> bool {
        // `getCollisionBox`
        if self.unit.m_prop.physical {
            toset.min_edge = self.unit.m_prop.collisionbox.min_edge * BS;
            toset.max_edge = self.unit.m_prop.collisionbox.max_edge * BS;
            toset.min_edge = toset.min_edge + self.unit.common.m_base_position;
            toset.max_edge = toset.max_edge + self.unit.common.m_base_position;
            return true;
        }
        false
    }
    fn get_selection_box(&self, toset: &mut crate::irr_math::Aabb3f) -> bool {
        // `getSelectionBox`
        if !self.unit.m_prop.is_visible {
            return false;
        }
        toset.min_edge = self.unit.m_prop.selectionbox.min_edge * BS;
        toset.max_edge = self.unit.m_prop.selectionbox.max_edge * BS;
        true
    }
    fn collide_with_objects(&self) -> bool {
        // `collideWithObjects`
        self.unit.m_prop.collide_with_objects
    }
    fn set_attachment(&mut self, attachment: &AttachmentData, env: &mut dyn SaoEnvApi) {
        self.unit.set_attachment(attachment, env);
    }
    fn get_attachment(&self, attachment: &mut AttachmentData) {
        *attachment = self.unit.get_attachment();
    }
    fn clear_child_attachments(&mut self, env: &mut dyn SaoEnvApi) {
        self.unit.clear_child_attachments(env);
    }
    fn add_attachment_child(&mut self, child_id: ObjectT) {
        self.unit.add_attachment_child(child_id);
    }
    fn remove_attachment_child(&mut self, child_id: ObjectT) {
        self.unit.remove_attachment_child(child_id);
    }
}

impl ServerActiveObject for LuaEntitySao {
    fn common(&self) -> &SaoCommon {
        &self.unit.common
    }
    fn common_mut(&mut self) -> &mut SaoCommon {
        &mut self.unit.common
    }

    /// `getSendType`
    fn get_send_type(&self) -> ActiveObjectType {
        ActiveObjectType::Generic
    }

    fn added_to_environment(&mut self, env: &mut dyn SaoEnvApi, dtime_s: u32) {
        self.added_to_environment(env, dtime_s);
    }

    /// `step`
    fn step(&mut self, env: &mut dyn SaoEnvApi, dtime: f32, send_recommended: bool) {
        if !self.unit.m_properties_sent {
            self.unit.m_properties_sent = true;
            let str = self.get_property_packet();
            // create message and add to list
            self.unit.common.m_messages_out.push_back(ActiveObjectMessage::new(
                self.unit.common.m_id,
                true,
                str,
            ));
        }

        if !self.m_texture_modifier_sent {
            self.m_texture_modifier_sent = true;
            self.unit.common.m_messages_out.push_back(ActiveObjectMessage::new(
                self.unit.common.m_id,
                true,
                self.generate_set_texture_mod_command(),
            ));
        }

        // If attached, check that our parent is still there. If it isn't,
        // detach.
        if self.unit.m_attachment.parent_id != 0 && self.unit.get_parent_rc(env).is_none() {
            // This is handled when objects are removed from the map
            eprintln!(
                "LuaEntitySAO::step() {} at ({},{},{}), id={} is attached to nonexistent parent. This is a bug.",
                self.m_init_name,
                self.m_last_sent_position.x,
                self.m_last_sent_position.y,
                self.m_last_sent_position.z,
                self.unit.common.m_id
            );
            ActiveObject::clear_parent_attachment(self, env);
            self.send_position(env, false, true);
        }

        self.m_last_sent_position_timer += dtime;

        // Each frame, parent position is copied if the object is attached,
        // otherwise it's calculated normally. If the object gets detached
        // this comes into effect automatically from the last known origin.
        if let Some(parent) = self.unit.get_parent_rc(env) {
            let ppos = parent.borrow().get_base_position();
            self.set_base_position(ppos, env);
            self.m_velocity = V3f::new(0.0, 0.0, 0.0);
            self.m_acceleration = V3f::new(0.0, 0.0, 0.0);
        } else {
            // Upstream calls `collisionMoveSimple` for physical entities;
            // this crate has no collision engine, so entities integrate
            // kinematically in both cases (see module docs).
            let half = self.m_acceleration * (0.5 * dtime);
            let delta = (self.m_velocity + half) * dtime;
            self.add_pos(delta, env);
            self.m_velocity = self.m_velocity + self.m_acceleration * dtime;

            if self.unit.m_prop.automatic_face_movement_dir
                && (self.m_velocity.z.abs() > 0.001 || self.m_velocity.x.abs() > 0.001)
            {
                let target_yaw = self.m_velocity.z.atan2(self.m_velocity.x) * 180.0
                    / std::f32::consts::PI
                    + self.unit.m_prop.automatic_face_movement_dir_offset;
                let max_rotation_per_sec =
                    self.unit.m_prop.automatic_face_movement_max_rotation_per_sec;

                if max_rotation_per_sec > 0.0 {
                    self.unit.m_rotation.y = wrap_degrees_0_360(self.unit.m_rotation.y);
                    self.unit.m_rotation.y = wrapped_approach_shortest(
                        self.unit.m_rotation.y,
                        target_yaw,
                        dtime * max_rotation_per_sec,
                        360.0,
                    );
                } else {
                    // Negative values of max_rotation_per_sec mean disabled.
                    self.unit.m_rotation.y = target_yaw;
                }
            }
        }

        if self.unit.m_prop.automatic_rotate.abs() > 0.001 {
            self.unit.m_rotation_add_yaw = modulo360f(
                self.unit.m_rotation_add_yaw
                    + dtime * DEGTORAD.recip() * self.unit.m_prop.automatic_rotate,
            );
        }

        if self.m_registered {
            env.script().luaentity_step(self.unit.common.m_id, dtime);
        }

        if !send_recommended {
            return;
        }

        if !self.is_attached() {
            // TODO: force send when acceleration changes enough?
            let mut minchange = 0.2 * BS;
            if self.m_last_sent_position_timer > 1.0 {
                minchange = 0.01 * BS;
            } else if self.m_last_sent_position_timer > 0.2 {
                minchange = 0.05 * BS;
            }
            let move_d = self
                .unit
                .common
                .m_base_position
                .get_distance_from(&self.m_last_sent_position)
                + self.m_last_sent_move_precision;
            let vel_d = self.m_velocity.get_distance_from(&self.m_last_sent_velocity);
            if move_d > minchange
                || vel_d > minchange
                || (self.unit.m_rotation.x - self.m_last_sent_rotation.x).abs() > 1.0
                || (self.unit.m_rotation.y - self.m_last_sent_rotation.y).abs() > 1.0
                || (self.unit.m_rotation.z - self.m_last_sent_rotation.z).abs() > 1.0
            {
                self.send_position(env, true, false);
            }
        }

        self.unit.send_outdated_data();
    }

    /// `getClientInitializationData`
    fn get_client_initialization_data(&self, protocol_version: u16) -> String {
        let mut os = Writer::new();

        // PROTOCOL_VERSION >= 37
        os.write_u8(1); // version
        os.write_string16(&self.m_init_name.clone()); // name
        os.write_u8(0); // is_player
        os.write_u16(self.unit.common.m_id); //id
        os.write_v3f32(self.unit.common.m_base_position);
        os.write_v3f32(self.unit.m_rotation);
        os.write_u16(self.unit.m_hp);

        let mut msg_os = Writer::new();
        let mut message_count = 0;
        macro_rules! append_message {
            ($message:expr) => {{
                let m: String = $message;
                let mut tmp = Writer::new();
                tmp.write_string32(&m);
                for b in tmp.into_bytes() {
                    msg_os.write_u8(b);
                }
                message_count += 1;
            }};
        }

        append_message!(self.get_property_packet());
        append_message!(self.unit.generate_update_armor_groups_command());
        for (track, _anim) in &self.unit.m_animation.tracks {
            if _anim.state != crate::unit_sao::TrackAnimationState::Stopped {
                append_message!(self.unit.generate_update_animation_command(track));
            }
        }
        for (bone_override, props) in &self.unit.m_bone_override {
            append_message!(UnitSao::generate_update_bone_override_command(
                bone_override,
                props
            ));
        }
        append_message!(self.unit.generate_update_attachment_command(protocol_version));

        // attachment children: requires environment, which `&self` does not
        // have; the caller (environment) appends infant commands separately
        // via `generate_update_infant_command`. Upstream includes them here.

        append_message!(self.generate_set_texture_mod_command());

        os.write_u8(message_count);
        let mut out = os.into_bytes();
        out.extend_from_slice(&msg_os.into_bytes());
        bytes_to_string(&out)
    }

    /// `getStaticData`
    fn get_static_data(&self, _env: &mut dyn SaoEnvApi, result: &mut String) {
        debug_assert!(self.is_static_allowed());

        let mut os = Writer::new();
        // version must be 1 to keep backwards-compatibility. See version2
        os.write_u8(1);
        // name
        os.write_string16(&self.m_init_name.clone());
        // state
        // (script staticdata is requested by the environment variant below)
        os.write_string32(&self.m_init_state.clone());
        os.write_u16(self.unit.m_hp);
        os.write_v3f1000(V3f::new(
            crate::serialization::clamp_to_f1000(self.m_velocity.x),
            crate::serialization::clamp_to_f1000(self.m_velocity.y),
            crate::serialization::clamp_to_f1000(self.m_velocity.z),
        ));
        // yaw
        os.write_f1000(self.unit.m_rotation.y);

        // version2. Increase this variable for new values
        os.write_u8(2);

        os.write_f1000(self.unit.m_rotation.x);
        os.write_f1000(self.unit.m_rotation.z);

        self.m_guid.serialize(&mut os);

        // <write new values>

        *result = bytes_to_string(&os.into_bytes());
    }

    /// `isStaticAllowed`
    fn is_static_allowed(&self) -> bool {
        self.unit.m_prop.static_save
    }
    /// `shouldUnload`
    fn should_unload(&self) -> bool {
        true
    }

    /// `punch`
    fn punch(
        &mut self,
        env: &mut dyn SaoEnvApi,
        dir: V3f,
        toolcap: &ToolCapabilities,
        puncher: Option<&Rc<RefCell<dyn ServerActiveObject>>>,
        time_from_last_punch: f32,
        initial_wear: u16,
    ) -> u32 {
        if !self.m_registered {
            // Delete unknown LuaEntities when punched
            self.mark_for_removal(env);
            return 0;
        }

        let _old_hp = self.get_hp();
        let mut selected_item = crate::inventory::ItemStack::default();
        let mut hand_item = crate::inventory::ItemStack::default();
        let mut tool_item: Option<crate::inventory::ItemStack> = None;
        if let Some(p) = puncher {
            let tool = p
                .borrow()
                .get_wielded_item(&mut selected_item, Some(&mut hand_item));
            tool_item = Some(tool);
        }

        let result = get_punch_damage(
            &self.unit.m_armor_groups,
            toolcap,
            tool_item.as_ref(),
            time_from_last_punch,
            initial_wear,
        );

        let damage_handled = env.script().luaentity_punch(
            self.unit.common.m_id,
            puncher.map(|p| p.borrow().get_id()),
            time_from_last_punch,
            toolcap,
            dir,
            if result.did_punch {
                result.damage
            } else {
                0
            },
        );

        if !damage_handled && result.did_punch {
            let reason = PlayerHPChangeReason::player_punch(
                puncher.map(|p| p.borrow().get_id()),
            );
            let hp = self.get_hp() as i32 - result.damage;
            self.set_hp(env, hp, &reason);
        }

        // TODO: give Lua control over wear
        result.wear as u32
    }

    /// `rightClick`
    fn right_click(&mut self, env: &mut dyn SaoEnvApi, clicker: Option<&Rc<RefCell<dyn ServerActiveObject>>>) {
        if !self.m_registered {
            return;
        }
        env.script().luaentity_rightclick(
            self.unit.common.m_id,
            clicker.map(|c| c.borrow().get_id()),
        );
    }

    /// `setPos`
    fn set_pos(&mut self, pos: V3f, env: &mut dyn SaoEnvApi) {
        if self.is_attached() {
            return;
        }
        self.set_base_position(pos, env);
        self.send_position(env, false, true);
    }

    /// `moveTo`
    fn move_to(&mut self, pos: V3f, continuous: bool, env: &mut dyn SaoEnvApi) {
        if self.is_attached() {
            return;
        }
        self.set_base_position(pos, env);
        if !continuous {
            self.send_position(env, true, true);
        }
    }

    /// `getMinimumSavedMovement`
    fn get_minimum_saved_movement(&self) -> f32 {
        0.1 * BS
    }

    /// `getDescription`
    fn get_description(&self) -> String {
        let pos = float_to_int(self.unit.common.m_base_position, BS);
        format!(
            "LuaEntitySAO \"{}\" at ({},{},{})",
            self.m_init_name, pos.x, pos.y, pos.z
        )
    }

    /// `setHP`
    fn set_hp(&mut self, env: &mut dyn SaoEnvApi, hp: i32, _reason: &PlayerHPChangeReason) {
        self.unit.m_hp = rangelim(hp, 0, u16::MAX as i32) as u16;

        self.unit.send_punch_command();

        if self.unit.m_hp == 0 && !self.unit.common.is_gone() {
            if self.m_registered {
                let killer = if _reason.type_ == PlayerHPChangeReasonType::PlayerPunch {
                    _reason.object
                } else {
                    None
                };
                env.script().luaentity_on_death(self.unit.common.m_id, killer);
            }
            self.mark_for_removal(env);
        }
    }

    /// `getHP`
    fn get_hp(&self) -> u16 {
        self.unit.m_hp
    }

    /// `getGUID`
    fn get_guid(&self) -> String {
        // The "@" ensures that entity GUIDs are easily recognizable
        // and makes it obvious that they can't collide with player names.
        format!("@{}", self.m_guid.base64())
    }

    fn access_object_properties(&mut self) -> Option<&mut crate::object_properties::ObjectProperties> {
        Some(&mut self.unit.m_prop)
    }

    fn notify_object_properties_modified(&mut self) {
        self.unit.m_properties_sent = false;
    }

    fn on_marked_for_deactivation(&mut self, env: &mut dyn SaoEnvApi) {
        self.unit.on_marked_for_deactivation(env);
        self.dispatch_script_deactivate(env, false);
    }

    fn on_marked_for_removal(&mut self, env: &mut dyn SaoEnvApi) {
        self.unit.on_marked_for_removal(env);
        self.dispatch_script_deactivate(env, true);
    }
}

/// `wrapDegrees_0_360` (upstream util/numeric.h)
pub fn wrap_degrees_0_360(angle: f32) -> f32 {
    let mut angle = modulo360f(angle);
    if angle < 0.0 {
        angle += 360.0;
    }
    angle
}

/// `modulo360f` (upstream util/numeric.h)
pub fn modulo360f(f: f32) -> f32 {
    f - 360.0 * (f / 360.0).floor()
}

/// `wrappedApproachShortest` (upstream util/numeric.h)
pub fn wrapped_approach_shortest(seen: f32, target: f32, amount: f32, step: f32) -> f32 {
    let mut d = modulo360f(target - seen);
    if d > step / 2.0 {
        d -= step;
    }
    if (d.abs() - amount) <= 0.0 {
        return modulo360f(target);
    }
    modulo360f(seen + d.signum() * amount)
}

/// `rangelim`
pub fn rangelim(v: i32, min: i32, max: i32) -> i32 {
    if v < min {
        return min;
    }
    if v > max {
        return max;
    }
    v
}

/// `floatToInt` (upstream util/numeric.h)
pub fn float_to_int(v: V3f, d: f32) -> crate::irr_math::V3s16 {
    crate::irr_math::V3s16::new((v.x / d).floor() as i16, (v.y / d).floor() as i16, (v.z / d).floor() as i16)
}
