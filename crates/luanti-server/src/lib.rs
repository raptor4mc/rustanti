// Upstream C++ port fidelity: keep upstream-shaped patterns without clippy
// noise; see the same note in luanti-map.
#![allow(clippy::field_reassign_with_default)]
#![allow(unused_assignments)]
#![allow(unused_mut)]
#![allow(dead_code)]
#![allow(clippy::needless_late_init)]
// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
//! Rust port of the Luanti dedicated-server assembly (`src/server.{h,cpp}`).
//!
//! One module per upstream file (snake_case):
//! - [`config`]: `settings.cpp`-backed server configuration, world
//!   arguments and the server-relevant slice of `defaultsettings.cpp`
//! - [`server`]: the `Server` struct itself: script boot + mod load,
//!   content registration into the real registries, `ServerEnvironment`
//!   over the configured map database backend, auth (`auth.txt` /
//!   `database-*`), player database, mod storage, the
//!   `ServerPacketHandlerEnv` bridge over the real MTP connection and
//!   the step-driven main loop
//!
//! The binary lives in `main.rs` (upstream `src/main.cpp` +
//! `Server::run`), with a real `std::net::UdpSocket` transport.
//!
//! See `README.md` for the documented upstream omissions of this wave.

#![deny(clippy::unwrap_used, clippy::expect_used)]

pub mod config;
pub mod server;
pub mod chatcommands;
pub mod interact;
pub mod lua_api;

// Client-session layer (upstream src/server/clientiface.{h,cpp}) and the
// player-management layer (emergePlayer / StageTwoClientInit / send /
// chat routing / media handshake) — the wave-7 `clientiface.rs` + `player.rs`
// slice, tested over the luanti-net loopback harness. `server.rs` carries a
// transport-facing subset of the same behaviour; these modules are the
// full-fidelity port for reuse and test coverage.
pub mod clientiface;
pub mod player;

/// Block streaming: per-client send bookkeeping (`GetNextBlocks` /
/// `SentBlock` / `GotBlock`) + `Server::SendBlocks` + the emerge-queue
/// bridge (`src/server/clientiface.cpp` block-send slice +
/// `src/server.cpp` SendBlock*, wave 8b).
pub mod emerge_client;

/// Inventory sync: `ServerInventoryManager` + `IMoveAction` /
/// `IDropAction` / `ICraftAction` application (`src/server/
/// serverinventorymgr.{h,cpp}`, `src/inventorymanager.cpp`, wave 8b).
pub mod player_inventory;

pub use server::{Server, ServerError};
