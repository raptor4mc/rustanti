// Luanti client content/mesh slice (upstream: src/client/content_mapblock.*,
// src/client/clientmap.*, src/client/tile.h, src/client/meshgen/collector.*)
//
// SPDX-License-Identifier: LGPL-2.1-or-later
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used)]
#![allow(dead_code)]
// keep upstream loop/index shapes and the 1.41421 bit-exact literal
#![allow(clippy::needless_range_loop, clippy::approx_constant, clippy::too_many_arguments, clippy::manual_checked_ops)]

pub mod client_map;
pub mod content_mapblock;
pub mod lighting;
pub mod mesh_collector;
pub mod meshgen_data;
pub mod tile;

pub use lighting::LightPair;
pub use mesh_collector::{MeshBuffer, MeshBufferKey, MeshCollector, S3DVertex};
pub use meshgen_data::{HashMapNodeSource, MeshMakeData, NodeSource};
pub use tile::{TileLayer, TileRotation, TileSpec};
