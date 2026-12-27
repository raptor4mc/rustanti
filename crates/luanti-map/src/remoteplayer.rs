//! Port of upstream remoteplayer.{h,cpp}.
//!
//! Ownership note: upstream `RemotePlayer` derives from `Player` and holds a
//! `PlayerSAO*`; the full Player/PlayerSAO server stack is not ported yet, so
//! this module ports the *persistent vs ephemeral field split* that the player
//! persistence layer (player_db.rs) serializes, plus the chat rate limiter and
//! day-night / hotbar ephemeral state. The `PlayerSAO` fields the database
//! layer touches (hp, breath, base position, look pitch, yaw, extended
//! attribute metadata) live in [`PlayerSao`], the persistent-field subset of
//! upstream server/player_sao.h, pending that file's port.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2016 celeron55, Perttu Ahola <celeron55@gmail.com>
// Copyright (C) 2014-2016 nerzhul, Loic Blot <loic.blot@unix-experience.fr>

use crate::inventory::Inventory;
use crate::irr_math::V3f;
use crate::metadata::SimpleMetadata;

/// `PEER_ID_INEXISTENT` (upstream constants.h)
pub const PEER_ID_INEXISTENT: u16 = 0;

/// `PLAYER_MAX_HP_DEFAULT` (upstream constants.h)
pub const PLAYER_MAX_HP_DEFAULT: u16 = 20;

/// `PLAYER_FILE_ALTERNATE_TRIES` (upstream constants.h)
pub const PLAYER_FILE_ALTERNATE_TRIES: u32 = 1000;

/// `RemotePlayerChatResult`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemotePlayerChatResult {
    Ok,
    Flooding,
    Kick,
}

/// Persistent-field subset of upstream `PlayerSAO` (server/player_sao.h) —
/// exactly the accessors the player persistence layer uses:
/// get/setHP(raw), get/setBasePosition, get/setLookPitch, get/setPlayerYaw,
/// get/setBreath, getMeta() (the extended-attributes StringMap).
#[derive(Debug, Clone, Default)]
pub struct PlayerSao {
    /// `m_hp`
    pub hp: u16,
    /// `m_breath`
    pub breath: u16,
    /// `m_base_position`
    pub base_position: V3f,
    /// `m_look_pitch`
    pub look_pitch: f32,
    /// `m_rotation.Y` (yaw; the port models the yaw component only)
    pub yaw: f32,
    /// PlayerSAO's extended-attribute metadata (`m_stor` via getMeta())
    pub meta: SimpleMetadata,
}

impl PlayerSao {
    /// `PlayerSAO::setHPRaw`
    pub fn set_hp_raw(&mut self, hp: u16) {
        self.hp = hp;
    }

    /// `PlayerSAO::getHP`
    pub fn get_hp(&self) -> u16 {
        self.hp
    }

    /// `PlayerSAO::setBasePosition`
    pub fn set_base_position(&mut self, pos: V3f) {
        self.base_position = pos;
    }

    /// `PlayerSAO::getBasePosition`
    pub fn get_base_position(&self) -> V3f {
        self.base_position
    }

    /// `PlayerSAO::setLookPitch`
    pub fn set_look_pitch(&mut self, pitch: f32) {
        self.look_pitch = pitch;
    }

    /// `PlayerSAO::getLookPitch`
    pub fn get_look_pitch(&self) -> f32 {
        self.look_pitch
    }

    /// `PlayerSAO::setPlayerYaw`
    pub fn set_player_yaw(&mut self, yaw: f32) {
        self.yaw = yaw;
    }

    /// `PlayerSAO::getRotation().Y`
    pub fn get_yaw(&self) -> f32 {
        self.yaw
    }

    /// `PlayerSAO::setBreath(value, false)`
    pub fn set_breath(&mut self, breath: u16) {
        self.breath = breath;
    }

    /// `PlayerSAO::getBreath`
    pub fn get_breath(&self) -> u16 {
        self.breath
    }

    /// `PlayerSAO::getMeta()`
    pub fn get_meta(&mut self) -> &mut SimpleMetadata {
        &mut self.meta
    }
}

/// `RemotePlayer` — the player on the server. Persistent fields (name,
/// inventory, dirty flag) and the ephemeral session fields are kept in one
/// struct like upstream; the save/load path only touches the persistent ones.
pub struct RemotePlayer {
    /// `m_name` (from Player)
    pub name: String,
    /// `inventory` (from Player)
    pub inventory: Inventory,

    /// `m_sao`
    pub sao: Option<PlayerSao>,

    // --- ephemeral session state (upstream remoteplayer.h) ---
    /// `protocol_version`
    pub protocol_version: u16,
    /// `formspec_version`
    pub formspec_version: u16,
    /// `inventory_formspec_overridden`
    pub inventory_formspec_overridden: bool,
    /// `m_peer_id` — returns PEER_ID_INEXISTENT when no PlayerSAO is present
    pub m_peer_id: u16,
    /// `m_dirty`
    pub m_dirty: bool,

    // chat rate limiting (m_last_chat_message_sent is u32 seconds upstream;
    // this port stores the instant the same way)
    /// `m_last_chat_message_sent` (unix seconds)
    pub m_last_chat_message_sent: u32,
    /// `m_chat_message_allowance`
    pub m_chat_message_allowance: f32,
    /// `m_message_rate_overhead`
    pub m_message_rate_overhead: u16,

    /// `m_day_night_ratio_do_override`
    pub m_day_night_ratio_do_override: bool,
    /// `m_day_night_ratio`
    pub m_day_night_ratio: f32,

    /// `hud_hotbar_image`
    pub hud_hotbar_image: String,
    /// `hud_hotbar_selected_image`
    pub hud_hotbar_selected_image: String,
    /// `hud_hotbar_itemcount` (public upstream)
    pub hud_hotbar_itemcount: i32,

    // Upstream reads these two from g_settings into a static cache on first
    // construction; this port injects them (tests and the future server port
    // supply the same settings keys).
    /// `m_setting_chat_message_limit_per_10sec`
    pub chat_message_limit_per_10sec: f32,
    /// `m_setting_chat_message_limit_trigger_kick`
    pub chat_message_limit_trigger_kick: u16,
}

impl RemotePlayer {
    /// `RemotePlayer::RemotePlayer(name, idef)` — idef is consumed later by
    /// inventory deserialization, not stored here.
    pub fn new(name: &str) -> Self {
        RemotePlayer {
            name: name.to_string(),
            inventory: Inventory::new(),
            sao: None,
            protocol_version: 0,
            formspec_version: 0,
            inventory_formspec_overridden: false,
            m_peer_id: PEER_ID_INEXISTENT,
            m_dirty: false,
            m_last_chat_message_sent: now_unix(),
            m_chat_message_allowance: 5.0,
            m_message_rate_overhead: 0,
            m_day_night_ratio_do_override: false,
            m_day_night_ratio: 0.0,
            hud_hotbar_image: String::new(),
            hud_hotbar_selected_image: String::new(),
            hud_hotbar_itemcount: 0,
            chat_message_limit_per_10sec: 0.0,
            chat_message_limit_trigger_kick: 0,
        }
    }

    /// `RemotePlayer::getName`
    pub fn get_name(&self) -> &str {
        &self.name
    }

    /// `RemotePlayer::getPlayerSAO`
    pub fn get_player_sao(&self) -> Option<&PlayerSao> {
        self.sao.as_ref()
    }

    /// `RemotePlayer::getPlayerSAO` — mutable access for in-place SAO
    /// updates (upstream mutates the attached SAO directly).
    pub fn get_player_sao_mut(&mut self) -> Option<&mut PlayerSao> {
        self.sao.as_mut()
    }

    /// `RemotePlayer::setPlayerSAO` (asserts no SAO is attached yet upstream;
    /// this port panics on the same condition).
    pub fn set_player_sao(&mut self, sao: PlayerSao) {
        assert!(self.sao.is_none(), "RemotePlayer::setPlayerSAO: already set");
        self.sao = Some(sao);
    }

    /// `RemotePlayer::getPeerId` — returns PEER_ID_INEXISTENT when PlayerSAO
    /// is either not yet present or about to be removed (e.g. leave).
    pub fn get_peer_id(&self) -> u16 {
        self.m_peer_id
    }

    /// `RemotePlayer::setPeerId`
    pub fn set_peer_id(&mut self, peer_id: u16) {
        self.m_peer_id = peer_id;
    }

    /// `RemotePlayer::checkModified`
    pub fn check_modified(&self) -> bool {
        self.m_dirty || self.inventory.check_modified()
    }

    /// `RemotePlayer::setModified`
    pub fn set_modified(&mut self, x: bool) {
        self.m_dirty = x;
    }

    /// `RemotePlayer::setDirty(bool)` — upstream ignores the argument and
    /// always sets true; quirk preserved.
    pub fn set_dirty(&mut self, _dirty: bool) {
        self.m_dirty = true;
    }

    /// `RemotePlayer::overrideDayNightRatio`
    pub fn override_day_night_ratio(&mut self, do_override: bool, ratio: f32) {
        self.m_day_night_ratio_do_override = do_override;
        self.m_day_night_ratio = ratio;
    }

    /// `RemotePlayer::getDayNightRatio`
    pub fn get_day_night_ratio(&self) -> (bool, f32) {
        (self.m_day_night_ratio_do_override, self.m_day_night_ratio)
    }

    /// `RemotePlayer::setHotbarImage` / `getHotbarImage`
    pub fn set_hotbar_image(&mut self, name: &str) {
        self.hud_hotbar_image = name.to_string();
    }

    pub fn get_hotbar_image(&self) -> &str {
        &self.hud_hotbar_image
    }

    /// `RemotePlayer::setHotbarSelectedImage` / `getHotbarSelectedImage`
    pub fn set_hotbar_selected_image(&mut self, name: &str) {
        self.hud_hotbar_selected_image = name.to_string();
    }

    pub fn get_hotbar_selected_image(&self) -> &str {
        &self.hud_hotbar_selected_image
    }

    /// `RemotePlayer::setHotbarItemcount` / `getHotbarItemcount`
    pub fn set_hotbar_itemcount(&mut self, count: i32) {
        self.hud_hotbar_itemcount = count;
    }

    pub fn get_hotbar_itemcount(&self) -> i32 {
        self.hud_hotbar_itemcount
    }

    /// `RemotePlayer::onSuccessfulSave`
    pub fn on_successful_save(&mut self) {
        self.set_modified(false);
        if let Some(sao) = &mut self.sao {
            sao.meta.set_modified(false);
        }
    }

    /// `RemotePlayer::canSendChatMessage` — token-bucket rate limit. The
    /// settings cache is injected at construction (see struct docs).
    pub fn can_send_chat_message(&mut self) -> RemotePlayerChatResult {
        // Rate limit messages
        let now = now_unix();
        let time_passed = now.saturating_sub(self.m_last_chat_message_sent) as f32;
        self.m_last_chat_message_sent = now;

        // If this feature is disabled
        if self.chat_message_limit_per_10sec <= 0.0 {
            return RemotePlayerChatResult::Ok;
        }

        self.m_chat_message_allowance +=
            time_passed * (self.chat_message_limit_per_10sec / 8.0);
        if self.m_chat_message_allowance > self.chat_message_limit_per_10sec {
            self.m_chat_message_allowance = self.chat_message_limit_per_10sec;
        }

        if self.m_chat_message_allowance < 1.0 {
            // (upstream logs "chat limited due to excessive message amount")

            // Kick player if flooding is too intensive
            self.m_message_rate_overhead += 1;
            if self.m_message_rate_overhead > self.chat_message_limit_trigger_kick {
                return RemotePlayerChatResult::Kick;
            }

            return RemotePlayerChatResult::Flooding;
        }

        // Reinit message overhead
        if self.m_message_rate_overhead > 0 {
            self.m_message_rate_overhead = 0;
        }

        self.m_chat_message_allowance -= 1.0;
        RemotePlayerChatResult::Ok
    }
}

/// `time(NULL)` (u32 unix seconds, as upstream uses)
pub fn now_unix() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as u32)
        .unwrap_or(0)
}
