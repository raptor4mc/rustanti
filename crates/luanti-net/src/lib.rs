// Upstream C++ port fidelity: these clippy lints flag patterns that
// mirror upstream structure (8-arg mapgen APIs, C-style counter loops,
// late-bound temporaries, Default-then-assign packet builders). Kept as-is
// to stay reviewable against luanti-master.
#![allow(unused_mut)]
#![allow(clippy::field_reassign_with_default)]
// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
// Rust port of the Luanti networking core (`src/network/*`, `src/network/mtp/*`).
//
// - [`socket`]: `socket.{h,cpp}` + `address.{h,cpp}` (Address, transports,
//   in-memory loopback for tests)
// - [`mtp`]: `mtp/internal.h` + the buffer/packet helpers of `mtp/impl.cpp`
//   (framing, seqnum algebra, ReliablePacketBuffer, IncomingSplitBuffer)
// - [`connection`]: `connection.h` + `mtp/impl.{h,cpp}` + `mtp/threads.{h,cpp}`
//   (the `con::Connection` core, single-threaded step-driven port)
// - [`serverpackets`]: `networkpacket.{h,cpp}` + `networkprotocol.h`
//   (typed packet structs with byte-exact serialize/parse)
// - [`serverhandler`]: `serverpackethandler.cpp` + `serveropcodes.cpp`
//   (TOSERVER_* opcode table, arg parsing/validation, effect delegation
//   via [`serverhandler::ServerPacketHandlerEnv`])

#![deny(clippy::unwrap_used, clippy::expect_used)]

pub mod auth;
pub mod chat;
pub mod clientpackets;
pub mod connection;
pub mod modchannels;
pub mod mtp;
pub mod serverhandler;
pub mod serverpackets;
pub mod socket;

pub use connection::{Connection, ConnectionEvent, ConnectionEventType, SessionT};
pub use mtp::{ConError, ControlType, PacketType, BASE_HEADER_SIZE, CHANNEL_COUNT, PROTOCOL_ID};
pub use socket::Address;

/// `PEER_ID_INEXISTENT` (constants.h): reserved for making new connections.
pub const PEER_ID_INEXISTENT: SessionT = 0;
/// `PEER_ID_SERVER` (constants.h): reserved for the server.
pub const PEER_ID_SERVER: SessionT = 1;
