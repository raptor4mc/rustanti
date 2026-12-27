// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2014 celeron55, Perttu Ahola <celeron55@gmail.com>
//
//! Port of upstream `src/server/clientiface.{h,cpp}`: `RemoteClient` (the
//! per-peer session state and its state machine
//! Created → HelloSent → AwaitingInit2 → InitDone → DefinitionsSent → Active,
//! plus SudoMode/Denied/Disconnecting) and `ClientInterface` (the connection
//! registry: create/delete/lookup by peer id, state events, per-1s linger
//! timeout for clients stuck before `InitDone`).
//!
//! The `ClientState`/`ClientStateEvent` enums are shared with the
//! luanti-net handler port (`serverhandler.rs`) and re-exported here; the
//! variant ordering is the upstream C++ enum ordering, which the state
//! machine and `getClientIDs(min_state)` both rely on.
//!
//! Time is injected (`now_s`) instead of read from the wall clock so that
//! peer-timeout behaviour is deterministic in tests.

use std::collections::{BTreeSet, HashMap, HashSet};

use luanti_net::serverhandler::{ClientState, ClientStateEvent, AuthMechanism,
    PLAYERNAME_SIZE};
use luanti_util::srp::SrpVerifier;

/// `SER_FMT_VER_INVALID` (upstream constants via luanti-net)
pub const SER_FMT_VER_INVALID: u8 = luanti_net::serverhandler::SER_FMT_VER_INVALID;
/// `PEER_ID_INEXISTENT` (upstream constants.h)
pub const PEER_ID_INEXISTENT: u16 = 0;
/// `ClientInterface::LINGER_TIMEOUT` — fixed timeout on the init & auth phase.
pub const LINGER_TIMEOUT: u64 = 12;

/// `ClientStateError` (upstream `network/networkexceptions.h`): an invalid
/// state transition was requested. Upstream throws; this port carries the
/// message in the error and `notify_event` reports it through the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientStateError(pub String);

impl std::fmt::Display for ClientStateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// `string_sanitize_ascii` (clientiface.cpp): keep printable ASCII up to
/// `max_length`, drop everything else.
fn string_sanitize_ascii(s: &str, max_length: usize) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if out.len() >= max_length {
            break;
        }
        // upstream compares bytes: `c > 32 && c < 127`
        if (c as u32) > 32 && (c as u32) < 127 {
            out.push(c);
        }
    }
    out
}

/// `RemoteClient` (clientiface.h) — one connected peer's session state.
///
/// The map-block send bookkeeping (`m_blocks_sent`/`m_blocks_sending`,
/// `GetNextBlocks`) belongs to the map-send wave and is not carried here;
/// everything the session/player-management layer touches is.
#[derive(Debug)]
pub struct RemoteClient {
    /// peer_id=0 (`PEER_ID_INEXISTENT`) means no associated peer.
    pub peer_id: u16,
    /// The serialization version to use with the client
    /// (valid after `confirm_serialization_version`).
    pub serialization_version: u8,
    pub net_proto_version: u16,

    /* Authentication information (RemoteClient public fields upstream) */
    pub enc_pwd: String,
    pub create_player_on_auth_success: bool,
    /// `chosen_mech` (`AUTH_MECHANISM_NONE` == 0 when idle)
    pub chosen_mech: u32,
    /// `auth_data` — the SRP-6a verifier session while a challenge is open
    /// (`SRPVerifier*` upstream); freed by `reset_chosen_mech`.
    pub auth_data: Option<SrpVerifier>,
    pub allowed_auth_mechs: u32,

    // Time from last placing or removing blocks
    pub m_time_from_building: f32,

    // List of active objects that the client knows of
    pub known_objects: BTreeSet<u16>,

    // client information
    version_major: u8,
    version_minor: u8,
    version_patch: u8,
    full_version: String,

    // Client-sent language code
    lang_code: String,
    // Cached peer address (serialized string form)
    addr: String,

    // Set of media files the client has already requested (bandwidth guard)
    media_sent: HashSet<String>,

    // Version is stored here after INIT before INIT2
    pending_serialization_version: u8,

    // current state of client
    state: ClientState,

    // name of player using this client
    name: String,

    // time this client was created (seconds; injected clock)
    connection_time: u64,
}

impl RemoteClient {
    /// `RemoteClient::RemoteClient` — starts in `CS_Created` with an invalid
    /// serialization version.
    pub fn new(peer_id: u16, connection_time: u64) -> Self {
        RemoteClient {
            peer_id,
            serialization_version: SER_FMT_VER_INVALID,
            net_proto_version: 0,
            enc_pwd: String::new(),
            create_player_on_auth_success: false,
            chosen_mech: 0,
            auth_data: None,
            allowed_auth_mechs: 0,
            m_time_from_building: 9999.0,
            known_objects: BTreeSet::new(),
            version_major: 0,
            version_minor: 0,
            version_patch: 0,
            full_version: "unknown".to_owned(),
            lang_code: String::new(),
            addr: String::new(),
            media_sent: HashSet::new(),
            pending_serialization_version: SER_FMT_VER_INVALID,
            state: ClientState::Created,
            name: String::new(),
            connection_time,
        }
    }

    /// `getState`
    pub fn get_state(&self) -> ClientState {
        self.state
    }

    /// `getName`
    pub fn get_name(&self) -> &str {
        &self.name
    }

    /// `setName`
    pub fn set_name(&mut self, name: &str) {
        self.name = name.to_owned();
    }

    /// `setPendingSerializationVersion`
    pub fn set_pending_serialization_version(&mut self, version: u8) {
        self.pending_serialization_version = version;
    }

    /// `confirmSerializationVersion`
    pub fn confirm_serialization_version(&mut self) {
        self.serialization_version = self.pending_serialization_version;
    }

    /// `uptime` — `now_s` is the injected current time (seconds).
    pub fn uptime(&self, now_s: u64) -> u64 {
        now_s.saturating_sub(self.connection_time)
    }

    /// `setVersionInfo`
    pub fn set_version_info(&mut self, major: u8, minor: u8, patch: u8, full: &str) {
        self.version_major = major;
        self.version_minor = minor;
        self.version_patch = patch;
        self.full_version = string_sanitize_ascii(full, 64);
    }

    pub fn get_major(&self) -> u8 {
        self.version_major
    }
    pub fn get_minor(&self) -> u8 {
        self.version_minor
    }
    pub fn get_patch(&self) -> u8 {
        self.version_patch
    }
    pub fn get_full_ver(&self) -> &str {
        &self.full_version
    }

    /// `setLangCode`
    pub fn set_lang_code(&mut self, code: &str) {
        self.lang_code = string_sanitize_ascii(code, 12);
    }

    pub fn get_lang_code(&self) -> &str {
        &self.lang_code
    }

    /// `setCachedAddress` — the address is carried as its serialized string.
    pub fn set_cached_address(&mut self, addr_s: &str) {
        self.addr = addr_s.to_owned();
    }

    pub fn get_address(&self) -> &str {
        &self.addr
    }

    /// `isMechAllowed`
    pub fn is_mech_allowed(&self, mech: AuthMechanism) -> bool {
        self.allowed_auth_mechs & mech.bits() != 0
    }

    /// `setEncryptedPassword` — must be an SRP verifier (`#1#…`); setting it
    /// restricts the accepted mechanisms to SRP only.
    pub fn set_encrypted_password(&mut self, pwd: &str) {
        assert!(
            pwd.starts_with("#1#"),
            "setEncryptedPassword: must be srp"
        );
        self.enc_pwd = pwd.to_owned();
        self.allowed_auth_mechs = AuthMechanism::SRP.bits();
    }

    /// `resetChosenMech` — drops any open SRP challenge and the chosen
    /// mechanism (called on AuthAccept, on deny and on SudoSuccess).
    pub fn reset_chosen_mech(&mut self) {
        // upstream frees the SRPVerifier here; the srp port has no separate
        // destructor, dropping the value is equivalent.
        self.auth_data = None;
        self.chosen_mech = 0;
    }

    /// `markMediaSent` — true iff this file was not already requested by
    /// this client (guards the same-file-twice bandwidth attack).
    pub fn mark_media_sent(&mut self, name: &str) -> bool {
        self.media_sent.insert(name.to_owned())
    }

    /// `notifyEvent` (clientiface.cpp) — the exact state machine, including
    /// the upstream throw on invalid transitions (here: `ClientStateError`
    /// with the same "State: Invalid client state transition! Event" text).
    pub fn notify_event(&mut self, event: ClientStateEvent) -> Result<(), ClientStateError> {
        let err = |state: &str, event: &ClientStateEvent| {
            ClientStateError(format!(
                "{state}: Invalid client state transition! {event:?}"
            ))
        };
        match self.state {
            ClientState::Invalid => Ok(()), // intentionally do nothing
            ClientState::Created => match event {
                ClientStateEvent::Hello => {
                    self.state = ClientState::HelloSent;
                    Ok(())
                }
                ClientStateEvent::Disconnect => {
                    self.state = ClientState::Disconnecting;
                    Ok(())
                }
                ClientStateEvent::SetDenied => {
                    self.state = ClientState::Denied;
                    Ok(())
                }
                // GotInit2 SetDefinitionsSent SetMediaSent
                _ => Err(err("Created", &event)),
            },
            ClientState::Denied => Ok(()), // don't do anything if in denied state
            ClientState::HelloSent => match event {
                ClientStateEvent::AuthAccept => {
                    self.state = ClientState::AwaitingInit2;
                    self.reset_chosen_mech();
                    Ok(())
                }
                ClientStateEvent::Disconnect => {
                    self.state = ClientState::Disconnecting;
                    Ok(())
                }
                ClientStateEvent::SetDenied => {
                    self.state = ClientState::Denied;
                    self.reset_chosen_mech();
                    Ok(())
                }
                _ => Err(err("HelloSent", &event)),
            },
            ClientState::AwaitingInit2 => match event {
                ClientStateEvent::GotInit2 => {
                    self.confirm_serialization_version();
                    self.state = ClientState::InitDone;
                    Ok(())
                }
                ClientStateEvent::Disconnect => {
                    self.state = ClientState::Disconnecting;
                    Ok(())
                }
                ClientStateEvent::SetDenied => {
                    self.state = ClientState::Denied;
                    Ok(())
                }
                _ => Err(err("InitSent", &event)),
            },
            ClientState::InitDone => match event {
                ClientStateEvent::SetDefinitionsSent => {
                    self.state = ClientState::DefinitionsSent;
                    Ok(())
                }
                ClientStateEvent::Disconnect => {
                    self.state = ClientState::Disconnecting;
                    Ok(())
                }
                ClientStateEvent::SetDenied => {
                    self.state = ClientState::Denied;
                    Ok(())
                }
                _ => Err(err("InitDone", &event)),
            },
            ClientState::DefinitionsSent => match event {
                ClientStateEvent::SetClientReady => {
                    self.state = ClientState::Active;
                    Ok(())
                }
                ClientStateEvent::Disconnect => {
                    self.state = ClientState::Disconnecting;
                    Ok(())
                }
                ClientStateEvent::SetDenied => {
                    self.state = ClientState::Denied;
                    Ok(())
                }
                _ => Err(err("DefinitionsSent", &event)),
            },
            ClientState::Active => match event {
                ClientStateEvent::SetDenied => {
                    self.state = ClientState::Denied;
                    Ok(())
                }
                ClientStateEvent::Disconnect => {
                    self.state = ClientState::Disconnecting;
                    Ok(())
                }
                ClientStateEvent::SudoSuccess => {
                    self.state = ClientState::SudoMode;
                    self.reset_chosen_mech();
                    Ok(())
                }
                _ => Err(err("Active", &event)),
            },
            ClientState::SudoMode => match event {
                ClientStateEvent::SetDenied => {
                    self.state = ClientState::Denied;
                    Ok(())
                }
                ClientStateEvent::Disconnect => {
                    self.state = ClientState::Disconnecting;
                    Ok(())
                }
                ClientStateEvent::SudoLeave => {
                    self.state = ClientState::Active;
                    Ok(())
                }
                _ => Err(err("Active", &event)),
            },
            ClientState::Disconnecting => Ok(()), // we are already disconnecting
        }
    }
}

/// The peer-facing side the interface needs from the connection layer
/// (upstream `con::IConnection::GetPeerAddress/DisconnectPeer`). The real
/// connection object plugs in via this trait; tests use a loopback fake.
pub trait PeerHandle {
    /// `m_con->GetPeerAddress(peer_id)` succeeded (peer still exists).
    fn peer_exists(&self, peer_id: u16) -> bool;
    fn peer_address_string(&self, peer_id: u16) -> Option<String>;
    /// `m_con->DisconnectPeer(peer_id)`
    fn disconnect_peer(&mut self, peer_id: u16);
}

/// `ClientInterface` (clientiface.h) — the connection registry.
///
/// Packet sending is *not* part of this port: upstream `send/sendToAll`
/// pushes through `m_con`; here the session layer emits packets through the
/// env trait in `luanti_net::serverhandler::ServerPacketHandlerEnv`.
pub struct ClientInterface {
    clients: HashMap<u16, RemoteClient>,
    /// for announcing to the server list (`getPlayerNames`)
    clients_names: Vec<String>,
    /// env hook for `UpdatePlayerList` (`m_env->getPlayer(i)` name lookup)
    env_player_name: Option<Box<dyn Fn(u16) -> Option<String> + 'static>>,
}

impl Default for ClientInterface {
    fn default() -> Self {
        Self::new()
    }
}

impl ClientInterface {
    pub fn new() -> Self {
        ClientInterface {
            clients: HashMap::new(),
            clients_names: Vec::new(),
            env_player_name: None,
        }
    }

    /// `setEnv` equivalent: install the player-name lookup used by
    /// `UpdatePlayerList` (upstream holds a `ServerEnvironment*`).
    pub fn set_env_player_name(&mut self, f: Box<dyn Fn(u16) -> Option<String> + 'static>) {
        self.env_player_name = Some(f);
    }

    /// `getClientIDs(min_state)` — sorted by peer id for determinism
    /// (upstream iterates an unordered_map, so order is unspecified there).
    pub fn get_client_ids(&self, min_state: ClientState) -> Vec<u16> {
        let mut ids: Vec<u16> = self
            .clients
            .values()
            .filter(|c| c.get_state() >= min_state)
            .map(|c| c.peer_id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// `getClientNoEx(peer_id, state_min)` — `None` if the client does not
    /// exist or is below the requested state.
    pub fn get_client_no_ex(&self, peer_id: u16, state_min: ClientState) -> Option<&RemoteClient> {
        self.clients
            .get(&peer_id)
            .filter(|c| c.get_state() >= state_min)
    }

    pub fn get_client_no_ex_mut(
        &mut self,
        peer_id: u16,
        state_min: ClientState,
    ) -> Option<&mut RemoteClient> {
        self.clients
            .get_mut(&peer_id)
            .filter(|c| c.get_state() >= state_min)
    }

    /// `getClientState(peer_id)` — `CS_Invalid` when the client is unknown.
    pub fn get_client_state(&self, peer_id: u16) -> ClientState {
        self.clients
            .get(&peer_id)
            .map(|c| c.get_state())
            .unwrap_or(ClientState::Invalid)
    }

    /// `getProtocolVersion(peer_id)` — 0 when the client is unknown.
    pub fn get_protocol_version(&self, peer_id: u16) -> u16 {
        self.clients
            .get(&peer_id)
            .map(|c| c.net_proto_version)
            .unwrap_or(0)
    }

    /// `CreateClient(peer_id)` — no-op when the peer already has a client.
    pub fn create_client(&mut self, peer_id: u16, now_s: u64) {
        if self.clients.contains_key(&peer_id) {
            return;
        }
        let mut client = RemoteClient::new(peer_id, now_s);
        client.peer_id = peer_id;
        self.clients.insert(peer_id, client);
    }

    /// `DeleteClient(peer_id)` — no-op when the client is already gone.
    /// (Upstream decrements `m_known_by_count` of the env's active objects
    /// here; the known-objects set is carried on the client for that wave.)
    pub fn delete_client(&mut self, peer_id: u16) -> Option<RemoteClient> {
        self.clients.remove(&peer_id)
    }

    /// `event(peer_id, event)` — state machine step plus the
    /// `UpdatePlayerList` refresh on ready/deny/disconnect like upstream.
    pub fn event(&mut self, peer_id: u16, event: ClientStateEvent) -> Result<(), ClientStateError> {
        if let Some(client) = self.clients.get_mut(&peer_id) {
            client.notify_event(event)?;
        }
        if matches!(
            event,
            ClientStateEvent::SetClientReady
                | ClientStateEvent::Disconnect
                | ClientStateEvent::SetDenied
        ) {
            self.update_player_list();
        }
        Ok(())
    }

    /// `getPlayerNames`
    pub fn get_player_names(&self) -> &Vec<String> {
        &self.clients_names
    }

    /// `UpdatePlayerList` — rebuild `m_clients_names` from the env's players
    /// for the fully-joined clients.
    fn update_player_list(&mut self) {
        self.clients_names.clear();
        let Some(env_player_name) = self.env_player_name.as_ref() else {
            return;
        };
        for peer_id in self.get_client_ids(ClientState::Active) {
            if let Some(name) = env_player_name(peer_id) {
                self.clients_names.push(name);
            }
        }
    }

    /// `step(dtime)` — per-second linger check: disconnect clients stuck
    /// before `CS_InitDone` for more than [`LINGER_TIMEOUT`] seconds. This
    /// puts a fixed timeout on the init & auth phase of a client.
    /// `now_s` is the injected clock (seconds).
    pub fn step(&mut self, dtime: f32, now_s: u64, con: &mut dyn PeerHandle) {
        let _ = &self.clients_names; // (print-info/player-list refresh is env-driven)
        let mut linger: Vec<u16> = Vec::new();
        for client in self.clients.values() {
            let state = client.get_state();
            if state >= ClientState::InitDone {
                continue;
            }
            if client.uptime(now_s) <= LINGER_TIMEOUT {
                continue;
            }
            // complain louder if the situation is unexpected
            if !matches!(state, ClientState::Disconnecting | ClientState::Denied) {
                // (upstream logs through warningstream here)
            }
            linger.push(client.peer_id);
        }
        let _ = dtime; // the 1 s gating lives with the caller's clock steps
        for peer_id in linger {
            if con.peer_exists(peer_id) {
                con.disconnect_peer(peer_id);
            }
        }
    }

    /// Direct access for the owner layers (upstream friend class Server).
    pub fn client_list(&mut self) -> &mut HashMap<u16, RemoteClient> {
        &mut self.clients
    }

    /// `isUserLimitReached` equivalent: counts fully-joined clients against
    /// `max_users` (the setting lives with the caller).
    pub fn count_active(&self) -> usize {
        self.get_client_ids(ClientState::Active).len()
    }
}

/// `ClientInterface::state2Name`
pub fn state2_name(state: ClientState) -> &'static str {
    match state {
        ClientState::Invalid => "Invalid",
        ClientState::Disconnecting => "Disconnecting",
        ClientState::Denied => "Denied",
        ClientState::Created => "Created",
        ClientState::HelloSent => "HelloSent",
        ClientState::AwaitingInit2 => "AwaitingInit2",
        ClientState::InitDone => "InitDone",
        ClientState::DefinitionsSent => "DefinitionsSent",
        ClientState::Active => "Active",
        ClientState::SudoMode => "SudoMode",
    }
}

/// Name validation shared with `handleCommand_Init` (player.h):
/// `is_valid_player_name` — non-empty, ≤ [`PLAYERNAME_SIZE`] bytes, only
/// `[A-Za-z0-9_-]`.
pub fn is_valid_player_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= PLAYERNAME_SIZE
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn ev(name: &str) -> ClientStateEvent {
        match name {
            "hello" => ClientStateEvent::Hello,
            "auth" => ClientStateEvent::AuthAccept,
            "init2" => ClientStateEvent::GotInit2,
            "deny" => ClientStateEvent::SetDenied,
            "defs" => ClientStateEvent::SetDefinitionsSent,
            "ready" => ClientStateEvent::SetClientReady,
            "sudo" => ClientStateEvent::SudoSuccess,
            "sudo_leave" => ClientStateEvent::SudoLeave,
            "disc" => ClientStateEvent::Disconnect,
            _ => unreachable!(),
        }
    }

    fn full_join() -> RemoteClient {
        let mut c = RemoteClient::new(5, 0);
        c.notify_event(ev("hello")).unwrap();
        c.notify_event(ev("auth")).unwrap();
        c.notify_event(ev("init2")).unwrap();
        c.notify_event(ev("defs")).unwrap();
        c.notify_event(ev("ready")).unwrap();
        c
    }

    #[test]
    fn created_to_hello_and_back_denies() {
        let mut c = RemoteClient::new(1, 0);
        assert_eq!(c.get_state(), ClientState::Created);
        c.notify_event(ev("hello")).unwrap();
        assert_eq!(c.get_state(), ClientState::HelloSent);
        // auth fail path: deny from HelloSent resets the chosen mechanism
        c.chosen_mech = 42;
        c.notify_event(ev("deny")).unwrap();
        assert_eq!(c.get_state(), ClientState::Denied);
        assert_eq!(c.chosen_mech, 0);
        // denied state swallows everything
        c.notify_event(ev("hello")).unwrap();
        assert_eq!(c.get_state(), ClientState::Denied);
    }

    #[test]
    fn invalid_transition_is_error() {
        let mut c = RemoteClient::new(1, 0);
        // Init2 without Hello
        let e = c.notify_event(ev("init2")).unwrap_err();
        assert!(e.0.contains("Created: Invalid client state transition!"));
        // DefinitionsSent before init flow
        let mut c2 = full_join();
        assert_eq!(c2.get_state(), ClientState::Active);
        assert!(c2.notify_event(ev("defs")).is_err());
    }

    #[test]
    fn sudo_mode_round_trip() {
        let mut c = full_join();
        c.notify_event(ev("sudo")).unwrap();
        assert_eq!(c.get_state(), ClientState::SudoMode);
        c.notify_event(ev("sudo_leave")).unwrap();
        assert_eq!(c.get_state(), ClientState::Active);
    }

    #[test]
    fn linger_timeout_disconnects_only_pre_init_clients() {
        let mut iface = ClientInterface::new();
        iface.create_client(1, 0); // never proceeds past Created
        let mut joined = full_join();
        joined.peer_id = 2;
        iface.client_list().insert(2, joined);

        struct Con(Vec<u16>);
        impl PeerHandle for Con {
            fn peer_exists(&self, _p: u16) -> bool {
                true
            }
            fn peer_address_string(&self, _p: u16) -> Option<String> {
                None
            }
            fn disconnect_peer(&mut self, p: u16) {
                self.0.push(p);
            }
        }

        let mut con = Con(Vec::new());
        // before the timeout nothing happens
        iface.step(0.0, LINGER_TIMEOUT, &mut con);
        assert!(con.0.is_empty());
        // one second past the timeout the pre-init client is dropped,
        // the joined one is kept
        iface.step(0.0, LINGER_TIMEOUT + 1, &mut con);
        assert_eq!(con.0, vec![1]);
        iface.step(0.0, LINGER_TIMEOUT + 2, &mut con);
        assert_eq!(con.0, vec![1, 1]);
    }

    #[test]
    fn client_ids_filter_by_state() {
        let mut iface = ClientInterface::new();
        iface.create_client(1, 0);
        let mut joined = full_join();
        joined.peer_id = 2;
        iface.client_list().insert(2, joined);
        assert_eq!(iface.get_client_ids(ClientState::Active), vec![2]);
        assert_eq!(iface.get_client_ids(ClientState::Created), vec![1, 2]);
        assert_eq!(iface.get_client_state(3), ClientState::Invalid);
    }

    #[test]
    fn registry_create_delete_lookup() {
        let mut iface = ClientInterface::new();
        iface.create_client(7, 0);
        iface.create_client(7, 100); // duplicate is a no-op
        assert_eq!(iface.get_client_no_ex(7, ClientState::Created).unwrap().peer_id, 7);
        // below the requested state → None
        assert!(iface.get_client_no_ex(7, ClientState::Active).is_none());
        assert!(iface.delete_client(7).is_some());
        assert!(iface.delete_client(7).is_none());
        assert_eq!(iface.get_protocol_version(7), 0);
    }

    #[test]
    fn name_validation() {
        assert!(is_valid_player_name("Foo_9-x"));
        assert!(!is_valid_player_name(""));
        assert!(!is_valid_player_name("bad name"));
        assert!(!is_valid_player_name("ümlaut"));
        assert!(!is_valid_player_name(&"a".repeat(PLAYERNAME_SIZE + 1)));
        assert!(is_valid_player_name(&"a".repeat(PLAYERNAME_SIZE)));
    }

    #[test]
    fn version_and_lang_sanitized() {
        let mut c = RemoteClient::new(1, 0);
        c.set_version_info(5, 7, 0, "5.7.0\x01junk");
        assert_eq!(c.get_full_ver(), "5.7.0junk");
        c.set_lang_code("de\x00DE");
        assert_eq!(c.get_lang_code(), "deDE");
    }

    #[test]
    fn set_encrypted_password_locks_to_srp() {
        let mut c = RemoteClient::new(1, 0);
        c.set_encrypted_password("#1#abcdef");
        assert!(c.is_mech_allowed(AuthMechanism::SRP));
        assert!(!c.is_mech_allowed(AuthMechanism::LEGACY_PASSWORD));
        assert!(!c.is_mech_allowed(AuthMechanism::FIRST_SRP));
    }

    #[test]
    fn media_sent_dedupes() {
        let mut c = RemoteClient::new(1, 0);
        assert!(c.mark_media_sent("a.png"));
        assert!(!c.mark_media_sent("a.png"));
        assert!(c.mark_media_sent("b.png"));
    }

    #[test]
    fn uptime_uses_connection_time() {
        let c = RemoteClient::new(1, 100);
        assert_eq!(c.uptime(160), 60);
        assert_eq!(c.uptime(50), 0); // saturating
    }
}
