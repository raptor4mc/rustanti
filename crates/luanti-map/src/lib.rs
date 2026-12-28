// Upstream C++ port fidelity: these clippy lints flag patterns that
// mirror upstream structure (8-arg mapgen APIs, C-style counter loops,
// late-bound temporaries, Default-then-assign packet builders). Kept as-is
// to stay reviewable against luanti-master.
#![allow(unused_imports)]
#![allow(dead_code)]
#![allow(unused_variables)]
#![allow(unused_assignments)]
#![allow(unused_mut)]
#![allow(unused_doc_comments)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::needless_late_init)]
#![allow(clippy::field_reassign_with_default)]
#![allow(clippy::needless_range_loop)]
#![allow(clippy::explicit_counter_loop)]
#![allow(clippy::type_complexity)]
#![allow(clippy::useless_conversion)]
#![allow(clippy::collapsible_if)]
#![allow(clippy::manual_div_ceil)]
#![allow(clippy::arc_with_non_send_sync)]
#![allow(clippy::wrong_self_convention)]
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
pub mod auth_db;
pub mod ban;
pub mod database;
pub mod player_db;
pub mod remoteplayer;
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
pub mod blockmodifier;
pub mod caves_randomwalk;
pub mod emerge;
pub mod mapgen;
pub mod mapgen_fractal;
pub mod mapgen_singlenode;
pub mod mapgen_valleys;
pub mod mapgen_v5;
pub mod mapgen_base;
pub mod map_settings_manager;
pub mod mapgen_v6;
pub mod treegen;
pub mod voxelalgorithms;
pub mod wire;
pub mod shutdown_state;

pub use mapnode::{
    ContentLightingFlags, ContentT, LightBank, MapNode, Rotation, CONTENT_AIR, CONTENT_IGNORE,
    CONTENT_MAX, CONTENT_UNKNOWN,
};
pub use voxel::{VoxelArea, VoxelManipulator};
