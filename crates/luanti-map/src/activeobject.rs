//! Active object base types (upstream: `src/activeobject.{h,cpp}`).
//!
//! Port of the parent class for `ServerActiveObject`/`ClientActiveObject`,
//! plus `BoneOverride`, `AttachmentData`, `ActiveObjectMessage` and the
//! `AO_CMD_*` command constants.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>

use std::collections::HashSet;

use luanti_irr::quaternion::Quaternion;
use luanti_irr::Vector3d;

use crate::irr_math::{V2, V3f};
use crate::serialization::{Reader, SerializationError, Writer};

pub type V2s16 = V2<i16>;

/// `v3f::getInterpolated` (upstream irr::core; not present in the local V3)
fn lerp_v3f(a: &V3f, b: &V3f, d: f32) -> V3f {
    V3f::new(
        a.x + (b.x - a.x) * d,
        a.y + (b.y - a.y) * d,
        a.z + (b.z - a.z) * d,
    )
}

/// `ActiveObjectType`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ActiveObjectType {
    Invalid = 0,
    Test = 1,
    // Obsolete stuff
    // Item = 2, Rat = 3, Oerkki1 = 4, Firefly = 5, MovV2 = 6
    LuaEntity = 7,
    /// Special type, not stored as a static object
    Player = 100,
    /// Special type, only exists as CAO
    Generic = 101,
}

/// `ActiveObjectCommand` values (`AO_CMD_*`)
pub mod ao_cmd {
    pub const SET_PROPERTIES: u8 = 0;
    pub const UPDATE_POSITION: u8 = 1;
    pub const SET_TEXTURE_MOD: u8 = 2;
    pub const SET_SPRITE: u8 = 3;
    pub const PUNCHED: u8 = 4;
    pub const UPDATE_ARMOR_GROUPS: u8 = 5;
    pub const SET_ANIMATION: u8 = 6;
    pub const SET_BONE_POSITION: u8 = 7;
    pub const ATTACH_TO: u8 = 8;
    pub const SET_PHYSICS_OVERRIDE: u8 = 9;
    pub const OBSOLETE1: u8 = 10; // UPDATE_NAMETAG_ATTRIBUTES, removed in 5.3.0
    pub const SPAWN_INFANT: u8 = 11;
    pub const SET_ANIMATION_SPEED: u8 = 12;
    // >= 5.17.0-dev
    pub const STOP_ANIMATION: u8 = 13;
}

/// `ActiveObjectMessage`
#[derive(Debug, Clone, Default)]
pub struct ActiveObjectMessage {
    pub id: u16,
    pub reliable: bool,
    pub datastring: String,
}

impl ActiveObjectMessage {
    pub fn new(id: u16, reliable: bool, datastring: String) -> Self {
        ActiveObjectMessage {
            id,
            reliable,
            datastring,
        }
    }

    /// `appendTo`
    pub fn append_to(&self, data: &mut Vec<u8>) {
        data.extend_from_slice(&self.id.to_be_bytes());
        let mut w = Writer::new();
        w.write_string16(&self.datastring);
        data.extend_from_slice(&w.into_bytes());
    }
}

/// `BoneOverride::PositionProperty`
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BonePositionProperty {
    pub previous: V3f,
    pub vector: V3f,
    pub absolute: bool,
    pub interp_duration: f32,
}

/// `BoneOverride::RotationProperty`
#[derive(Debug, Clone, Default)]
pub struct BoneRotationProperty {
    pub previous: Quaternion,
    pub next: Quaternion,
    /// Redundantly store the euler angles serverside so that we can return
    /// them in the appropriate getters.
    pub next_radians: V3f,
    pub absolute: bool,
    pub interp_duration: f32,
}

impl PartialEq for BoneRotationProperty {
    fn eq(&self, other: &Self) -> bool {
        quaternion_eq(&self.previous, &other.previous)
            && quaternion_eq(&self.next, &other.next)
            && self.next_radians == other.next_radians
            && self.absolute == other.absolute
            && self.interp_duration == other.interp_duration
    }
}

/// `BoneOverride::ScaleProperty`
#[derive(Debug, Clone, PartialEq)]
pub struct BoneScaleProperty {
    pub previous: V3f,
    pub vector: V3f,
    pub absolute: bool,
    pub interp_duration: f32,
}

impl Default for BoneScaleProperty {
    fn default() -> Self {
        BoneScaleProperty {
            previous: V3f::splat(1.0),
            vector: V3f::splat(1.0),
            absolute: false,
            interp_duration: 0.0,
        }
    }
}

/// `BoneOverride`
#[derive(Debug, Clone, Default)]
pub struct BoneOverride {
    pub position: BonePositionProperty,
    pub rotation: BoneRotationProperty,
    pub scale: BoneScaleProperty,
    pub dtime_passed: f32,
}

/// `core::RADTODEG` / `core::DEGTORAD`
pub const RADTODEG: f32 = 180.0 / std::f32::consts::PI;
pub const DEGTORAD: f32 = std::f32::consts::PI / 180.0;

/// `Quaternion` equality with exact component comparison (mirrors
/// upstream `operator==` semantics for the identity check in `isIdentity`).
pub fn quaternion_eq(a: &Quaternion, b: &Quaternion) -> bool {
    a.x == b.x && a.y == b.y && a.z == b.z && a.w == b.w
}
impl BoneOverride {
    /// `getPosition`
    pub fn get_position(&self, anim_pos: V3f) -> V3f {
        let mut progress = self.dtime_passed / self.position.interp_duration;
        if progress > 1.0 || self.position.interp_duration == 0.0 {
            progress = 1.0;
        }
        let lerped = lerp_v3f(&self.position.vector, &self.position.previous, progress);
        lerped + (if self.position.absolute {
                V3f::default()
            } else {
                anim_pos
            })
    }

    /// `getRotationEulerDeg`
    pub fn get_rotation_euler_deg(&self, anim_rot_euler: V3f) -> V3f {
        let mut rot = Quaternion::default();

        let mut progress = self.dtime_passed / self.rotation.interp_duration;
        if progress > 1.0 || self.rotation.interp_duration == 0.0 {
            progress = 1.0;
        }
        rot.slerp(self.rotation.previous, &self.rotation.next, progress, 0.05);
        if !self.rotation.absolute {
            let anim_rot = Quaternion::euler_xyz_v3(&Vector3d::new(
                anim_rot_euler.x * DEGTORAD,
                anim_rot_euler.y * DEGTORAD,
                anim_rot_euler.z * DEGTORAD,
            ));
            rot = rot.mul(&anim_rot); // first rotate by anim. bone rot., then rot.
        }

        let rot_euler = rot.to_euler_xyz();
        V3f::new(
            rot_euler.x * RADTODEG,
            rot_euler.y * RADTODEG,
            rot_euler.z * RADTODEG,
        )
    }
    /// `getScale`
    pub fn get_scale(&self, anim_scale: V3f) -> V3f {
        let mut progress = self.dtime_passed / self.scale.interp_duration;
        if progress > 1.0 || self.scale.interp_duration == 0.0 {
            progress = 1.0;
        }
        let interp = lerp_v3f(&self.scale.vector, &self.scale.previous, progress);
        let factor = if self.scale.absolute {
            V3f::splat(1.0)
        } else {
            anim_scale
        };
        V3f::new(interp.x * factor.x, interp.y * factor.y, interp.z * factor.z)
    }

    /// `finishedInterpolation`
    pub fn finished_interpolation(&self) -> bool {
        self.dtime_passed
            >= self
                .position
                .interp_duration
                .max(self.rotation.interp_duration)
                .max(self.scale.interp_duration)
    }

    /// `isIdentity`
    pub fn is_identity(&self) -> bool {
        self.finished_interpolation()
            && !self.position.absolute
            && self.position.vector == V3f::default()
            && !self.rotation.absolute
            && quaternion_eq(&self.rotation.next, &Quaternion::default())
            && !self.scale.absolute
            && self.scale.vector == V3f::splat(1.0)
    }
}

/// `BoneOverrideMap`
pub type BoneOverrideMap = std::collections::HashMap<String, BoneOverride>;

/// `object_t`
pub type ObjectT = u16;

/// `AttachmentData`
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AttachmentData {
    pub parent_id: ObjectT,
    pub bone: String,
    pub position: V3f,
    pub rotation: V3f,
    pub flags: u8,
}

/// `AttachmentData::Flags`
pub mod attachment_flags {
    pub const FORCE_VISIBLE: u8 = 0x01;
    pub const MOVE_CAMERA: u8 = 0x02;
}

impl AttachmentData {
    /// `serialize`
    pub fn serialize(&self, os: &mut Writer, protocol_version: u16) {
        // command
        os.write_u8(crate::activeobject::ao_cmd::ATTACH_TO);
        // parameters
        os.write_s16(self.parent_id as i16);
        os.write_string16(&self.bone);
        os.write_v3f32(self.position);
        os.write_v3f32(self.rotation);

        if protocol_version >= 55 {
            // 5.19.0-dev
            os.write_u8(self.flags);
        } else {
            os.write_u8(self.flags & attachment_flags::FORCE_VISIBLE);
        }
    }

    /// `deSerialize`
    pub fn de_serialize(&mut self, is: &mut Reader<'_>) -> Result<(), SerializationError> {
        self.parent_id = is.read_s16()? as u16;
        self.bone = is.read_string16()?;
        self.position = is.read_v3f32()?;
        self.rotation = is.read_v3f32()?;

        // can read if the client version >= 5.4.0-dev
        self.flags = if is.can_read() { is.read_u8()? } else { 0 };
        Ok(())
    }
}

/// `ActiveObject` — parent class for ServerActiveObject and ClientActiveObject.
///
/// Upstream virtuals that need environment access (attachment helpers are
/// overridden in `ServerActiveObject` implementations) receive a
/// `&mut dyn SaoEnvApi` context instead of holding a back-pointer.
pub trait ActiveObject {
    /// `getId`
    fn get_id(&self) -> u16;
    /// `setId`
    fn set_id(&mut self, id: u16);
    /// `getType`
    fn get_type(&self) -> ActiveObjectType;

    /// Returns the collision box of the object (world coordinates).
    /// `getCollisionBox`
    fn get_collision_box(&self, toset: &mut crate::irr_math::Aabb3f) -> bool;

    /// Returns the selection box of the object (not translated on move).
    /// `getSelectionBox`
    fn get_selection_box(&self, toset: &mut crate::irr_math::Aabb3f) -> bool;

    /// `collideWithObjects`
    fn collide_with_objects(&self) -> bool;

    /// `setAttachment`
    fn set_attachment(&mut self, _attachment: &AttachmentData, _env: &mut dyn crate::serveractiveobject::SaoEnvApi) {}
    /// `getAttachment`
    fn get_attachment(&self, _attachment: &mut AttachmentData) {}
    /// `clearChildAttachments` — detach all children
    fn clear_child_attachments(&mut self, _env: &mut dyn crate::serveractiveobject::SaoEnvApi) {}
    /// `clearParentAttachment` — detach from parent
    fn clear_parent_attachment(&mut self, env: &mut dyn crate::serveractiveobject::SaoEnvApi) {
        self.set_attachment(&AttachmentData::default(), env);
    }

    /// To be called from `setAttachment()` and descendants, but not manually!
    /// `addAttachmentChild`
    fn add_attachment_child(&mut self, _child_id: ObjectT) {}
    /// `removeAttachmentChild`
    fn remove_attachment_child(&mut self, _child_id: ObjectT) {}
}
