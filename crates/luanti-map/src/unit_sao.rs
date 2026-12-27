//! UnitSAO (upstream: `src/server/unit_sao.{h,cpp}`).

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>
// Copyright (C) 2013-2020 Luanti core developers & community

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::cell::RefCell;

use luanti_irr::quaternion::Quaternion;
use luanti_irr::numeric::set_pitch_yaw_roll;
use luanti_irr::CMatrix4;

use crate::activeobject::{
    ActiveObject, ActiveObjectType, AttachmentData, BoneOverride, BoneOverrideMap, ObjectT,
    ao_cmd, DEGTORAD, RADTODEG,
};
use crate::irr_math::V3f;
use crate::itemgroup::{itemgroup_get, ItemGroupList};
use crate::serialization::Writer;
use crate::serveractiveobject::{
    SaoCommon, SaoEnvApi, ServerActiveObject, TrackAnimSpec, TrackId,
};

/// `UnitSAO::TrackAnimation::State`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrackAnimationState {
    /// animation has been started, emit AO_CMD_SET_ANIMATION
    #[default]
    NeedsResend,
    /// animation state on clients is up to date, nothing to do
    Sent,
    /// speed has been changed, emit AO_CMD_SET_ANIMATION_SPEED
    NeedsSpeedResend,
    /// animation has been stopped (not paused), emit AO_CMD_STOP_ANIMATION
    Stopped,
}

/// `UnitSAO::TrackAnimation`
#[derive(Debug, Clone, Default)]
pub struct TrackAnimation {
    pub spec: TrackAnimSpec,
    pub state: TrackAnimationState,
}

/// `UnitSAO::Animation`
#[derive(Debug, Clone, Default)]
pub struct Animation {
    pub tracks: HashMap<TrackId, TrackAnimation>,
}

/// `UnitSAO`
pub struct UnitSao {
    pub common: SaoCommon,

    /// `m_hp`
    pub m_hp: u16,
    /// `m_rotation`
    pub m_rotation: V3f,
    pub m_rotation_add_yaw: f32,
    /// per-update flag for rotation interpolation
    pub m_rotation_interpolate: bool,

    pub m_armor_groups: ItemGroupList,

    // Object properties
    pub m_properties_sent: bool,
    pub m_prop: crate::object_properties::ObjectProperties,

    /// Stores position and rotation for each bone name
    pub m_bone_override: BoneOverrideMap,

    pub m_attachment: AttachmentData,

    /// Used to detect nested calls to setAttachment(), which can happen due
    /// to Lua callbacks (upstream: counter is never decremented).
    m_attachment_call_counter: u8,

    // Armor groups
    pub m_armor_groups_sent: bool,

    // Animation
    pub m_animation: Animation,

    // Bone positions
    pub m_bone_override_sent: bool,

    // Attachments
    pub m_attachment_child_ids: HashSet<ObjectT>,
    pub m_attachment_sent: bool,
}

impl UnitSao {
    /// `UnitSAO::UnitSAO`
    pub fn new(pos: V3f) -> Self {
        let mut sao = UnitSao {
            common: SaoCommon::new(0, pos),
            m_hp: 1,
            m_rotation: V3f::default(),
            m_rotation_add_yaw: 0.0,
            m_rotation_interpolate: true,
            m_armor_groups: ItemGroupList::new(),
            m_properties_sent: true,
            m_prop: crate::object_properties::ObjectProperties::default(),
            m_bone_override: BoneOverrideMap::new(),
            m_attachment: AttachmentData::default(),
            m_attachment_call_counter: 0,
            m_armor_groups_sent: false,
            m_animation: Animation::default(),
            m_bone_override_sent: false,
            m_attachment_child_ids: HashSet::new(),
            m_attachment_sent: false,
        };
        // Initialize something to armor groups
        sao.m_armor_groups.insert("fleshy".to_string(), 100);
        sao
    }

    /// `isDead` — use a function, if isDead can be defined by other conditions
    pub fn is_dead(&self) -> bool {
        self.m_hp == 0
    }

    /// `setRotation`
    pub fn set_rotation(&mut self, rotation: V3f) {
        self.m_rotation = rotation;
    }

    /// `setRotation(rotation, interpolate)`
    pub fn set_rotation_interpolate(&mut self, rotation: V3f, interpolate: bool) {
        self.m_rotation = rotation;
        self.m_rotation_interpolate = interpolate;
    }

    /// `getRotation`
    pub fn get_rotation(&self) -> V3f {
        self.m_rotation
    }

    /// `getTotalRotation`
    pub fn get_total_rotation(&self) -> Quaternion {
        // This replicates what happens clientside serverside, except for
        // attachments
        let mut rot = CMatrix4::default();
        set_pitch_yaw_roll(
            &mut rot,
            &luanti_irr::Vector3d::new(self.m_rotation.x, self.m_rotation.y, self.m_rotation.z),
        );
        // First rotate by m_rotation, then rotate by the automatic rotate yaw
        Quaternion::euler_xyz(0.0, -self.m_rotation_add_yaw * DEGTORAD, 0.0)
            .mul(&Quaternion::euler_xyz_v3(&rot.get_rotation_radians()))
    }

    /// `getRadRotation`
    pub fn get_rad_rotation(&self) -> V3f {
        V3f::new(
            self.m_rotation.x * DEGTORAD,
            self.m_rotation.y * DEGTORAD,
            self.m_rotation.z * DEGTORAD,
        )
    }

    /// `getRadYawDep` (deprecated)
    pub fn get_rad_yaw_dep(&self) -> f32 {
        (self.m_rotation.y as f64 + 90.0) as f32 * DEGTORAD
    }

    /// `isImmortal`
    pub fn is_immortal(&self) -> bool {
        itemgroup_get(&self.get_armor_groups(), "immortal") != 0
    }

    /// `sendOutdatedData`
    pub fn send_outdated_data(&mut self) {
        let mut out: Vec<crate::activeobject::ActiveObjectMessage> = Vec::new();

        if !self.m_armor_groups_sent {
            self.m_armor_groups_sent = true;
            out.push(crate::activeobject::ActiveObjectMessage::new(
                self.common.m_id,
                true,
                self.generate_update_armor_groups_command(),
            ));
        }

        let track_ids: Vec<TrackId> = self.m_animation.tracks.keys().cloned().collect();
        for track in track_ids {
            let state = match self.m_animation.tracks.get(&track) {
                Some(info) => info.state,
                None => continue,
            };
            match state {
                TrackAnimationState::Sent => {}
                TrackAnimationState::NeedsResend => {
                    out.push(crate::activeobject::ActiveObjectMessage::new(
                        self.common.m_id,
                        true,
                        self.generate_update_animation_command(&track),
                    ));
                }
                TrackAnimationState::NeedsSpeedResend => {
                    out.push(crate::activeobject::ActiveObjectMessage::new(
                        self.common.m_id,
                        true,
                        self.generate_update_animation_speed_command(&track),
                    ));
                }
                TrackAnimationState::Stopped => {
                    out.push(crate::activeobject::ActiveObjectMessage::new(
                        self.common.m_id,
                        true,
                        self.generate_stop_animation_command(&track),
                    ));
                }
            }
            if let Some(track_info) = self.m_animation.tracks.get_mut(&track) {
                track_info.state = TrackAnimationState::Sent;
            }
        }

        if !self.m_bone_override_sent {
            self.m_bone_override_sent = true;
            for (bone, props) in &self.m_bone_override {
                out.push(crate::activeobject::ActiveObjectMessage::new(
                    self.common.m_id,
                    true,
                    Self::generate_update_bone_override_command(bone, props),
                ));
            }
        }

        if !self.m_attachment_sent {
            self.m_attachment_sent = true;
            out.push(crate::activeobject::ActiveObjectMessage::new(
                self.common.m_id,
                true,
                // >= 5.19.0-dev protocol
                self.generate_update_attachment_command(LATEST_PROTOCOL_VERSION),
            ));
        }

        for msg in out {
            self.common.m_messages_out.push_back(msg);
        }
    }

    /// `setAttachment`
    pub fn set_attachment(&mut self, attachment: &AttachmentData, env: &mut dyn SaoEnvApi) {
        self.m_attachment_call_counter += 1;
        let call_count = self.m_attachment_call_counter;

        macro_rules! check_nesting {
            ($descr:expr) => {{
                // The counter is never incremented, so if it differs that
                // means a nested call to setAttachment() has happened.
                if self.m_attachment_call_counter == call_count {
                    false
                } else {
                    eprintln!(
                        "UnitSAO::setAttachment() id={} nested call detected ({}).",
                        self.common.m_id,
                        $descr
                    );
                    true
                }
            }};
        }

        // Do checks to avoid circular references
        // See similar check in `GenericCAO::setAttachment` (but with different types).
        {
            let obj = env.get_active_object_rc(attachment.parent_id);
            let is_self = obj
                .as_ref()
                .map(|rc| {
                    std::ptr::eq(
                        crate::serveractiveobject::ao_rc_obj_ptr(rc),
                        self as *const UnitSao as *const u8,
                    )
                })
                .unwrap_or(false);
            if is_self {
                debug_assert!(false);
                return;
            }
            let mut problem = false;
            if let Some(mut o) = obj {
                // The chain of wanted parent must not refer or contain "this"
                loop {
                    let next = o.borrow().get_parent_rc(env);
                    match next {
                        Some(p) => {
                            let same = std::ptr::eq(
                                crate::serveractiveobject::ao_rc_obj_ptr(&p),
                                self as *const UnitSao as *const u8,
                            );
                            if same {
                                problem = true;
                                break;
                            }
                            o = p;
                        }
                        None => break,
                    }
                }
            }
            if problem {
                eprintln!(
                    "Mod bug: Attempted to attach object {} to parent {} but former is an (in)direct parent of latter.",
                    self.common.m_id, attachment.parent_id
                );
                return;
            }
        }

        // Detach first
        // Note: make sure to apply data changes before running callbacks.
        let old_parent = self.m_attachment.parent_id;
        self.m_attachment.parent_id = 0;
        self.m_attachment_sent = false;

        if old_parent != 0 && old_parent != attachment.parent_id {
            if let Some(parent) = env.get_active_object_rc(old_parent) {
                self.on_detach(&parent, env);
            } else {
                eprintln!(
                    "UnitSAO::setAttachment() id={} is attached to nonexistent parent. This is a bug.",
                    self.common.m_id
                );
                // we can pretend it never happened
            }
        }

        if check_nesting!("onDetach") {
            // Don't touch anything after the other call has completed.
            return;
        }

        if self.common.is_gone() {
            return;
        }

        // Now attach to new parent
        self.m_attachment = attachment.clone();

        if attachment.parent_id != 0 && old_parent != attachment.parent_id {
            if let Some(parent) = env.get_active_object_rc(attachment.parent_id) {
                self.on_attach(&parent, env);
            } else {
                eprintln!(
                    "UnitSAO::setAttachment() id={} tried to attach to nonexistent parent. This is a bug.",
                    self.common.m_id
                );
                self.m_attachment.parent_id = 0; // detach
            }
        }

        let _ = check_nesting!("onAttach");
    }

    /// `getAttachment`
    pub fn get_attachment(&self) -> AttachmentData {
        self.m_attachment.clone()
    }

    /// `clearAnyAttachments`
    pub fn clear_any_attachments(&mut self, env: &mut dyn SaoEnvApi) {
        // This is called before this SAO is marked for removal/deletion and
        // unlinks any parent or child relationships.
        self.clear_parent_attachment(env);
        self.clear_child_attachments(env);
    }

    /// `clearChildAttachments`
    pub fn clear_child_attachments(&mut self, env: &mut dyn SaoEnvApi) {
        // Cannot use for-loop here: setAttachment() modifies
        // 'm_attachment_child_ids'!
        while !self.m_attachment_child_ids.is_empty() {
            let Some(child_id) = self.m_attachment_child_ids.iter().next().copied() else {
                return;
            };

            if let Some(child) = env.get_active_object_rc(child_id) {
                child.borrow_mut().clear_parent_attachment(env);
            } else {
                // should not happen but we need to handle it to prevent an
                // infinite loop
                self.remove_attachment_child(child_id);
            }
        }
    }

    /// `addAttachmentChild`
    pub fn add_attachment_child(&mut self, child_id: ObjectT) {
        self.m_attachment_child_ids.insert(child_id);
    }

    /// `removeAttachmentChild`
    pub fn remove_attachment_child(&mut self, child_id: ObjectT) {
        self.m_attachment_child_ids.remove(&child_id);
    }

    /// `onAttach`
    fn on_attach(&mut self, parent: &Rc<RefCell<dyn ServerActiveObject>>, env: &mut dyn SaoEnvApi) {
        debug_assert!(Rc::strong_count(parent) > 0);

        parent.borrow_mut().add_attachment_child(self.common.m_id);

        // Do not try to notify soon gone parent
        let (gone, ptype, pid) = {
            let b = parent.borrow();
            (b.common().is_gone(), b.get_type(), b.get_id())
        };
        if !gone && ptype == ActiveObjectType::LuaEntity {
            env.script()
                .luaentity_on_attach_child(pid, self.common.m_id);
        }
    }

    /// `onDetach`
    fn on_detach(&mut self, parent: &Rc<RefCell<dyn ServerActiveObject>>, env: &mut dyn SaoEnvApi) {
        debug_assert!(Rc::strong_count(parent) > 0);

        parent.borrow_mut().remove_attachment_child(self.common.m_id);

        if self.get_type() == ActiveObjectType::LuaEntity {
            let pid = parent.borrow().get_id();
            env.script().luaentity_on_detach(self.common.m_id, Some(pid));
        }

        // callback could affect the parent
        let (gone, ptype, pid) = {
            let b = parent.borrow();
            (b.common().is_gone(), b.get_type(), b.get_id())
        };
        if gone {
            return;
        }

        if ptype == ActiveObjectType::LuaEntity {
            env.script().luaentity_on_detach_child(pid, self.common.m_id);
        }
    }

    /// `generateUpdateAttachmentCommand`
    pub fn generate_update_attachment_command(&self, protocol_version: u16) -> String {
        let mut os = Writer::new();
        self.m_attachment.serialize(&mut os, protocol_version);
        bytes_to_string(&os.into_bytes())
    }

    /// `generateUpdateBoneOverrideCommand`
    pub fn generate_update_bone_override_command(bone: &str, props: &BoneOverride) -> String {
        let mut os = Writer::new();
        // command
        os.write_u8(ao_cmd::SET_BONE_POSITION);
        // parameters
        os.write_string16(bone);
        os.write_v3f32(props.position.vector);
        let euler_rot = props.rotation.next.to_euler_xyz();
        os.write_v3f32(V3f::new(
            euler_rot.x * RADTODEG,
            euler_rot.y * RADTODEG,
            euler_rot.z * RADTODEG,
        ));
        os.write_v3f32(props.scale.vector);
        os.write_f32(props.position.interp_duration);
        os.write_f32(props.rotation.interp_duration);
        os.write_f32(props.scale.interp_duration);
        os.write_u8(
            (props.position.absolute as u8)
                | ((props.rotation.absolute as u8) << 1)
                | ((props.scale.absolute as u8) << 2),
        );
        bytes_to_string(&os.into_bytes())
    }

    /// `writeTrackIdentifier` (c.f. readTrackIdentifier)
    fn write_track_identifier(os: &mut Writer, track: &TrackId) {
        match track {
            TrackId::Name(s) => {
                os.write_u16(0);
                os.write_string16(s);
            }
            TrackId::Numeric(n) => {
                os.write_u16(*n + 1);
            }
        }
    }

    /// `generateUpdateAnimationSpeedCommand`
    pub fn generate_update_animation_speed_command(&self, track: &TrackId) -> String {
        let mut os = Writer::new();
        // command
        os.write_u8(ao_cmd::SET_ANIMATION_SPEED);
        // parameters
        os.write_f32(self.m_animation.tracks[track].spec.fps);
        // >= 5.17.0-dev
        Self::write_track_identifier(&mut os, track);
        bytes_to_string(&os.into_bytes())
    }

    /// `generateUpdateAnimationCommand`
    pub fn generate_update_animation_command(&self, track: &TrackId) -> String {
        let mut os = Writer::new();
        // command
        os.write_u8(ao_cmd::SET_ANIMATION);
        // parameters
        let anim = &self.m_animation.tracks[track].spec;
        os.write_f32(anim.min_frame);
        os.write_f32(anim.max_frame);
        os.write_f32(anim.fps);
        os.write_f32(anim.blend_duration);
        // sent inverted so we get true when the server sends nothing
        os.write_u8(!anim.loop_ as u8);

        // >= 5.17.0-dev
        Self::write_track_identifier(&mut os, track);
        os.write_s32(anim.priority);
        os.write_f32(anim.cur_frame);

        bytes_to_string(&os.into_bytes())
    }

    /// `generateStopAnimationCommand`
    pub fn generate_stop_animation_command(&self, track: &TrackId) -> String {
        let mut os = Writer::new();
        // command
        os.write_u8(ao_cmd::STOP_ANIMATION);
        // parameters
        Self::write_track_identifier(&mut os, track);
        bytes_to_string(&os.into_bytes())
    }

    /// `generateUpdateArmorGroupsCommand`
    pub fn generate_update_armor_groups_command(&self) -> String {
        let mut os = Writer::new();
        os.write_u8(ao_cmd::UPDATE_ARMOR_GROUPS);
        os.write_u16(self.m_armor_groups.len() as u16);
        for (name, value) in &self.m_armor_groups {
            os.write_string16(name);
            os.write_s16(*value as i16);
        }
        bytes_to_string(&os.into_bytes())
    }

    /// `generateUpdatePositionCommand`
    #[allow(clippy::too_many_arguments)]
    pub fn generate_update_position_command(
        position: V3f,
        velocity: V3f,
        acceleration: V3f,
        rotation: V3f,
        do_interpolate: bool,
        is_movement_end: bool,
        update_interval: f32,
        do_interpolate_rotation: bool,
    ) -> String {
        let mut os = Writer::new();
        // command
        os.write_u8(ao_cmd::UPDATE_POSITION);
        // pos
        os.write_v3f32(position);
        // velocity
        os.write_v3f32(velocity);
        // acceleration
        os.write_v3f32(acceleration);
        // rotation
        os.write_v3f32(rotation);
        // do_interpolate
        os.write_u8(do_interpolate as u8);
        // is_end_position (for interpolation)
        os.write_u8(is_movement_end as u8);
        // update_interval (for interpolation)
        os.write_f32(update_interval);
        // do_interpolate_rotation
        os.write_u8(do_interpolate_rotation as u8);
        bytes_to_string(&os.into_bytes())
    }

    /// `generateSetPropertiesCommand`
    pub fn generate_set_properties_command(&self, prop: &crate::object_properties::ObjectProperties) -> String {
        let mut os = Writer::new();
        os.write_u8(ao_cmd::SET_PROPERTIES);
        prop.serialize(&mut os);
        bytes_to_string(&os.into_bytes())
    }

    /// `generatePunchCommand`
    pub fn generate_punch_command(&self, result_hp: u16) -> String {
        let mut os = Writer::new();
        // command
        os.write_u8(ao_cmd::PUNCHED);
        // result_hp
        os.write_u16(result_hp);
        bytes_to_string(&os.into_bytes())
    }

    /// `sendPunchCommand`
    pub fn send_punch_command(&mut self) {
        let cmd = self.generate_punch_command(self.m_hp);
        self.common.m_messages_out.push_back(crate::activeobject::ActiveObjectMessage::new(
            self.common.m_id,
            true,
            cmd,
        ));
    }

}

/// Upstream `LATEST_PROTOCOL_VERSION` (src/network/networkprotocol.cpp).
pub const LATEST_PROTOCOL_VERSION: u16 = 55;

/// Convert raw bytes into an `String` (upstream `std::ostringstream` bytes).
fn bytes_to_string(b: &[u8]) -> String {
    b.iter().map(|&c| c as char).collect()
}

/// Parse a String produced by [`bytes_to_string`] back into bytes.
pub fn string_to_bytes(s: &str) -> Vec<u8> {
    s.chars().map(|c| c as u8).collect()
}

impl Animation {
    /// `UnitSAO::setAnimation`
    pub fn set_animation(&mut self, track: TrackId, anim_spec: TrackAnimSpec) {
        // Note: Always resend (even if parameters are unchanged) to restart
        // animations.
        let track_info = self.tracks.entry(track).or_default();
        track_info.spec = anim_spec;
        track_info.state = TrackAnimationState::NeedsResend;
    }

    /// `UnitSAO::stopAnimation`
    pub fn stop_animation(&mut self, track: &TrackId) {
        if let Some(info) = self.tracks.get_mut(track) {
            info.spec = TrackAnimSpec::default();
            info.state = TrackAnimationState::Stopped;
        }
    }

    /// `UnitSAO::getAnimation`
    pub fn get_animation(&self, track: &TrackId) -> Option<TrackAnimSpec> {
        let info = self.tracks.get(track)?;
        if info.state == TrackAnimationState::Stopped {
            return None;
        }
        Some(info.spec.clone())
    }

    /// `UnitSAO::getAllAnimations`
    pub fn get_all_animations(&self) -> Vec<(TrackId, TrackAnimSpec)> {
        self.tracks
            .iter()
            .filter(|(_, info)| info.state != TrackAnimationState::Stopped)
            .map(|(t, info)| (t.clone(), info.spec.clone()))
            .collect()
    }

    /// `UnitSAO::setAnimationSpeed`
    pub fn set_animation_speed(&mut self, track: &TrackId, frame_speed: f32) {
        let Some(info) = self.tracks.get_mut(track) else {
            return;
        };
        info.spec.fps = frame_speed;
        match info.state {
            TrackAnimationState::NeedsSpeedResend
            | TrackAnimationState::NeedsResend
            | TrackAnimationState::Stopped => {}
            TrackAnimationState::Sent => {
                info.state = TrackAnimationState::NeedsSpeedResend;
            }
        }
    }
}

impl ActiveObject for UnitSao {
    fn get_id(&self) -> u16 {
        self.common.m_id
    }
    fn set_id(&mut self, id: u16) {
        self.common.m_id = id;
    }
    fn get_type(&self) -> ActiveObjectType {
        // UnitSAO itself is abstract upstream; test subclasses use
        // ACTIVEOBJECT_TYPE_TEST / LuaEntity etc.
        ActiveObjectType::Test
    }
    fn get_collision_box(&self, _toset: &mut crate::irr_math::Aabb3f) -> bool {
        false
    }
    fn get_selection_box(&self, _toset: &mut crate::irr_math::Aabb3f) -> bool {
        false
    }
    fn collide_with_objects(&self) -> bool {
        true
    }
    fn set_attachment(&mut self, attachment: &AttachmentData, env: &mut dyn SaoEnvApi) {
        self.set_attachment(attachment, env);
    }
    fn get_attachment(&self, attachment: &mut AttachmentData) {
        *attachment = self.get_attachment();
    }
    fn clear_child_attachments(&mut self, env: &mut dyn SaoEnvApi) {
        self.clear_child_attachments(env);
    }
    fn add_attachment_child(&mut self, child_id: ObjectT) {
        self.add_attachment_child(child_id);
    }
    fn remove_attachment_child(&mut self, child_id: ObjectT) {
        self.remove_attachment_child(child_id);
    }
}

impl ServerActiveObject for UnitSao {
    fn common(&self) -> &SaoCommon {
        &self.common
    }

    /// `getGUID` — UnitSAO is abstract upstream (pure virtual); only
    /// concrete subclasses return a real GUID.
    fn get_guid(&self) -> String {
        String::new()
    }
    fn common_mut(&mut self) -> &mut SaoCommon {
        &mut self.common
    }

    fn get_hp(&self) -> u16 {
        self.m_hp
    }

    fn set_armor_groups(&mut self, armor_groups: &ItemGroupList) {
        if self.m_armor_groups == *armor_groups {
            return;
        }
        self.m_armor_groups = armor_groups.clone();
        self.m_armor_groups_sent = false;
    }

    fn get_armor_groups(&self) -> ItemGroupList {
        self.m_armor_groups.clone()
    }

    fn set_animation(&mut self, track: &TrackId, anim_spec: &TrackAnimSpec) {
        self.m_animation.set_animation(track.clone(), anim_spec.clone());
    }

    fn stop_animation(&mut self, track: &TrackId) {
        self.m_animation.stop_animation(track);
    }

    fn get_animation(&self, track: &TrackId) -> Option<TrackAnimSpec> {
        self.m_animation.get_animation(track)
    }

    fn get_all_animations(&self) -> Vec<(TrackId, TrackAnimSpec)> {
        self.m_animation.get_all_animations()
    }

    fn set_animation_speed(&mut self, track: &TrackId, fps: f32) {
        self.m_animation.set_animation_speed(track, fps);
    }

    fn set_bone_override(&mut self, bone: &str, props: &BoneOverride) {
        // store these so they can be updated to clients
        self.m_bone_override.insert(bone.to_string(), props.clone());
        self.m_bone_override_sent = false;
    }

    fn get_bone_override(&self, bone: &str) -> BoneOverride {
        self.m_bone_override
            .get(bone)
            .cloned()
            .unwrap_or_default()
    }

    fn get_bone_overrides(&self) -> BoneOverrideMap {
        self.m_bone_override.clone()
    }

    fn get_parent_rc(&self, env: &mut dyn SaoEnvApi) -> Option<Rc<RefCell<dyn ServerActiveObject>>> {
        if self.m_attachment.parent_id == 0 {
            return None;
        }
        // Check if the parent still exists
        env.get_active_object_rc(self.m_attachment.parent_id)
    }

    fn get_attachment_child_ids(&self) -> HashSet<ObjectT> {
        self.m_attachment_child_ids.clone()
    }

    fn access_object_properties(&mut self) -> Option<&mut crate::object_properties::ObjectProperties> {
        Some(&mut self.m_prop)
    }

    fn notify_object_properties_modified(&mut self) {
        self.m_properties_sent = false;
    }

    fn on_marked_for_deactivation(&mut self, env: &mut dyn SaoEnvApi) {
        self.clear_any_attachments(env);
    }

    fn on_marked_for_removal(&mut self, env: &mut dyn SaoEnvApi) {
        self.clear_any_attachments(env);
    }
}
