//! Port of `src/modchannels.{h,cpp}`: server-side mod channel management.
//!
//! `session_t` is `u16` ([`crate::SessionT`]).

use std::collections::HashMap;

use crate::SessionT;

/// `ModChannelState`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ModChannelState {
    Init = 0,
    ReadWrite = 1,
    ReadOnly = 2,
}

pub const MODCHANNEL_STATE_MAX: u8 = 3;

/// `ModChannel`
#[derive(Debug, Clone)]
pub struct ModChannel {
    name: String,
    state: ModChannelState,
    client_consumers: Vec<SessionT>,
}

impl ModChannel {
    /// `ModChannel(name)`
    pub fn new(name: String) -> Self {
        ModChannel { name, state: ModChannelState::Init, client_consumers: Vec::new() }
    }

    pub fn get_name(&self) -> &str {
        &self.name
    }

    /// `registerConsumer(peer_id)`: false if the peer already joined.
    pub fn register_consumer(&mut self, peer_id: SessionT) -> bool {
        // ignore if peer_id already joined
        if self.client_consumers.contains(&peer_id) {
            return false;
        }
        self.client_consumers.push(peer_id);
        true
    }

    /// `removeConsumer(peer_id)`: true if the peer was a consumer.
    pub fn remove_consumer(&mut self, peer_id: SessionT) -> bool {
        let before = self.client_consumers.len();
        self.client_consumers.retain(|&p| p != peer_id);
        self.client_consumers.len() != before
    }

    /// `getChannelPeers()`
    pub fn get_channel_peers(&self) -> &[SessionT] {
        &self.client_consumers
    }

    /// `canWrite()`
    pub fn can_write(&self) -> bool {
        self.state == ModChannelState::ReadWrite
    }

    /// `setState(state)` (asserts state != INIT)
    pub fn set_state(&mut self, state: ModChannelState) {
        debug_assert!(state != ModChannelState::Init);
        self.state = state;
    }

    pub fn get_state(&self) -> ModChannelState {
        self.state
    }
}

/// `ModChannelSignal`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ModChannelSignal {
    JoinOk = 0,
    JoinFailure = 1,
    LeaveOk = 2,
    LeaveFailure = 3,
    ChannelNotRegistered = 4,
    SetState = 5,
}

/// `ModChannelMgr`
#[derive(Debug, Default)]
pub struct ModChannelMgr {
    registered_channels: HashMap<String, ModChannel>,
    consumer_channel_counts: HashMap<SessionT, usize>,
}

impl ModChannelMgr {
    /// `channelRegistered(channel)`
    pub fn channel_registered(&self, channel: &str) -> bool {
        self.registered_channels.contains_key(channel)
    }

    /// `getModChannel(channel)`
    pub fn get_mod_channel(&mut self, channel: &str) -> Option<&mut ModChannel> {
        self.registered_channels.get_mut(channel)
    }

    /// `canWriteOnChannel(channel)`
    pub fn can_write_on_channel(&self, channel: &str) -> bool {
        self.registered_channels
            .get(channel)
            .is_some_and(|c| c.can_write())
    }

    /// `registerChannel(channel)`
    pub fn register_channel(&mut self, channel: &str) {
        self.registered_channels
            .insert(channel.to_string(), ModChannel::new(channel.to_string()));
    }

    /// `setChannelState(channel, state)`
    pub fn set_channel_state(&mut self, channel: &str, state: ModChannelState) -> bool {
        match self.registered_channels.get_mut(channel) {
            Some(c) => {
                c.set_state(state);
                true
            }
            None => false,
        }
    }

    /// `removeChannel(channel)`
    fn remove_channel(&mut self, channel: &str) -> bool {
        self.registered_channels.remove(channel).is_some()
    }

    /// `joinChannel(channel, peer_id, max_channels)`: `max_channels == 0`
    /// means unlimited (upstream default).
    pub fn join_channel(
        &mut self,
        channel: &str,
        peer_id: SessionT,
        max_channels: usize,
    ) -> bool {
        if max_channels != 0
            && self
                .consumer_channel_counts
                .get(&peer_id)
                .is_some_and(|&n| n >= max_channels)
        {
            return false;
        }

        if !self.channel_registered(channel) {
            self.register_channel(channel);
        }

        let Some(chan) = self.registered_channels.get_mut(channel) else {
            return false;
        };
        if !chan.register_consumer(peer_id) {
            return false;
        }

        *self.consumer_channel_counts.entry(peer_id).or_insert(0) += 1;
        true
    }

    /// `leaveChannel(channel, peer_id)`: removes the consumer, and the
    /// channel itself when it becomes empty.
    pub fn leave_channel(&mut self, channel: &str, peer_id: SessionT) -> bool {
        if !self.channel_registered(channel) {
            return false;
        }

        // Remove consumer from channel
        let consumer_removed = self
            .registered_channels
            .get_mut(channel)
            .is_some_and(|c| c.remove_consumer(peer_id));
        if consumer_removed {
            if let Some(count) = self.consumer_channel_counts.get_mut(&peer_id) {
                *count -= 1;
                if *count == 0 {
                    self.consumer_channel_counts.remove(&peer_id);
                }
            }
        }

        // If channel is empty, remove it
        let empty = self
            .registered_channels
            .get(channel)
            .is_some_and(|c| c.get_channel_peers().is_empty());
        if empty {
            self.remove_channel(channel);
        }
        consumer_removed
    }

    /// `leaveAllChannels(peer_id)`
    pub fn leave_all_channels(&mut self, peer_id: SessionT) {
        self.consumer_channel_counts.remove(&peer_id);

        self.registered_channels.retain(|_, chan| {
            chan.remove_consumer(peer_id);
            !chan.get_channel_peers().is_empty()
        });
    }

    /// `getChannelPeers(channel)`: empty for unregistered channels.
    pub fn get_channel_peers(&self, channel: &str) -> &[SessionT] {
        self.registered_channels
            .get(channel)
            .map(|c| c.get_channel_peers())
            .unwrap_or(&[])
    }
}
