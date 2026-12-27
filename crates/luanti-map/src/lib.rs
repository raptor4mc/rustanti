//! 1:1 Rust port of the Luanti map-core slice
//! (upstream: luanti-master/src — mapnode, voxel, light, nodedef, etc.)
//!
//! SPDX-License-Identifier: LGPL-2.1-or-later

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used)]

pub mod activeobject;
pub mod activeobjectmgr;
pub mod content_mapnode;
pub mod content_nodemeta;
pub mod craftdef;
pub mod database;
pub mod directiontables;
pub mod dummymap;
pub mod inventory;
pub mod irr_math;
pub mod itemdef;
pub mod itemgroup;
pub mod itemstackmetadata;
pub mod light;
pub mod luaentity_sao;
pub mod map;
pub mod mapblock;
pub mod mapnode;
pub mod mapsector;
pub mod metadata;
pub mod nameidmapping;
pub mod nodedef;
pub mod nodetimer;
pub mod object_properties;
pub mod pointabilities;
pub mod serialization;
pub mod serveractiveobject;
pub mod serverenvironment;
pub mod sound_spec;
pub mod staticobject;
pub mod tileanimation;
pub mod tool;
pub mod unit_sao;
pub mod voxel;
pub mod wire;

pub use mapnode::{
    ContentLightingFlags, ContentT, LightBank, MapNode, Rotation, CONTENT_AIR, CONTENT_IGNORE,
    CONTENT_MAX, CONTENT_UNKNOWN,
};
pub use voxel::{VoxelArea, VoxelManipulator};
