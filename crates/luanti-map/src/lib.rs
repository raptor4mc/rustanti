//! 1:1 Rust port of the Luanti map-core slice
//! (upstream: luanti-master/src — mapnode, voxel, light, nodedef, etc.)
//!
//! SPDX-License-Identifier: LGPL-2.1-or-later

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used)]

pub mod compat;
pub mod content_mapnode;
pub mod craftdef;
pub mod directiontables;
pub mod inventory;
pub mod irr_math;
pub mod itemdef;
pub mod itemgroup;
pub mod itemstackmetadata;
pub mod light;
pub mod mapnode;
pub mod metadata;
pub mod nameidmapping;
pub mod nodedef;
pub mod nodetimer;
pub mod pointabilities;
pub mod serialization;
pub mod sound_spec;
pub mod staticobject;
pub mod tileanimation;
pub mod tool;
pub mod voxel;
pub mod wire;

pub use mapnode::{
    ContentLightingFlags, ContentT, LightBank, MapNode, Rotation, CONTENT_AIR, CONTENT_IGNORE,
    CONTENT_MAX, CONTENT_UNKNOWN,
};
pub use voxel::{VoxelArea, VoxelManipulator};
