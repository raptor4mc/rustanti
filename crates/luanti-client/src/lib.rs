// Luanti client content/mesh slice (upstream: src/client/content_mapblock.*,
// src/client/clientmap.*, src/client/tile.h, src/client/meshgen/collector.*)
// and the client shell (upstream: src/client/client.cpp, camera.*, keys.h).
//
// SPDX-License-Identifier: LGPL-2.1-or-later
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used)]
#![allow(dead_code)]
// keep upstream loop/index shapes and the 1.41421 bit-exact literal
#![allow(clippy::needless_range_loop, clippy::approx_constant, clippy::too_many_arguments, clippy::manual_checked_ops)]

pub mod camera;
pub mod client_map;
pub mod content_mapblock;
pub mod input;
pub mod lighting;
pub mod mesh_collector;
pub mod meshgen_data;
pub mod render_loop;
pub mod renderer;
pub mod session;
pub mod tile;
#[cfg(feature = "winit")]
pub mod window;

pub use camera::ClientCamera;
pub use input::{GameKeyType, InputState, KeyCode, KeybindTable};
pub use lighting::LightPair;
pub use mesh_collector::{MeshBuffer, MeshBufferKey, MeshCollector, S3DVertex};
pub use meshgen_data::{HashMapNodeSource, MeshMakeData, NodeSource};
pub use session::{ClientSession, ClientWorld, ReceivedChat, SessionError, SessionState};
pub use tile::{TileLayer, TileRotation, TileSpec};
