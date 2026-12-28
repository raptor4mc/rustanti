// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013-2017 celeron55, Perttu Ahola <celeron55@gmail.com>
// Copyright (C) 2017 celeron55, Loic Blot <loic.blot@unix-experience.fr>
//
// Rust port of upstream `src/network/connection.h`, `src/network/mtp/impl.{h,cpp}`
// and `src/network/mtp/threads.{h,cpp}` (the `con` MTP core).
//
// The upstream implementation runs two OS threads (send/receive) driven by
// wall-clock time. This port folds both into the single-threaded
// [`Connection::step`], which takes an explicit `dtime` so the exact timeout
// semantics (resend back-off, peer idle deletion) stay bit-compatible while
// being fully deterministic for tests.

use std::collections::VecDeque;
use std::rc::Rc;

use luanti_util::noise::PcgRandom;
use luanti_util::serialize::{read_u16, read_u32, read_u8, write_u8, write_u16};

use crate::mtp::{
    make_auto_split_packet, make_packet, make_reliable_packet, seqnum_higher, seqnum_in_window,
    BufferedPacket, Channel, ConError, ControlType, PacketType, BASE_HEADER_SIZE, CHANNEL_COUNT,
    INIT_PHASE_MIN_TIMEOUT, MAX_NEW_PEERS_PER_SEC, MAX_RELIABLE_WINDOW_SIZE, MAX_UDP_PEERS,
    ORIGINAL_HEADER_SIZE, PACKET_TYPE_MAX, PING_INTERVAL, PROTOCOL_ID, RELIABLE_HEADER_SIZE,
    RESEND_TIMEOUT_FACTOR, RESEND_TIMEOUT_MAX, RESEND_TIMEOUT_MIN, SEQNUM_INITIAL, SEQNUM_MAX,
    START_RELIABLE_WINDOW_SIZE,
};
use crate::socket::Transport;


/// `session_t` (networkprotocol.h)
pub type SessionT = u16;

pub const PEER_ID_INEXISTENT: SessionT = 0;
pub const PEER_ID_SERVER: SessionT = 1;

/// `con::rtt_stat_type` (connection.h)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RttStatType {
    MinRtt,
    MaxRtt,
    AvgRtt,
    MinJitter,
    MaxJitter,
    AvgJitter,
}

/// `con::rate_stat_type` (connection.h)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateStatType {
    CurDlRate,
    AvgDlRate,
    CurIncRate,
    AvgIncRate,
    CurLossRate,
    AvgLossRate,
}

/// `con::ConnectionEventType`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionEventType {
    None,
    DataReceived,
    PeerAdded,
    PeerRemoved,
}

/// `con::ConnectionEvent`
#[derive(Debug, Clone)]
pub struct ConnectionEvent {
    pub type_: ConnectionEventType,
    pub peer_id: SessionT,
    pub data: Vec<u8>,
    /// Only meaningful for `PeerRemoved` (upstream `timeout` field: the peer
    /// was deleted because it timed out, `timeout=true`).
    pub timeout: bool,
    pub address: crate::socket::Address,
}

/// `con::ConnectionCommandType`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionCommandType {
    None,
    Connect,
    Disconnect,
    DisconnectPeer,
    Send,
    SendToAll,
    Ack,
    CreatePeer,
    ResendOne,
    PeerIdSet,
}

/// `con::ConnectionCommand`
#[derive(Debug, Clone)]
pub struct ConnectionCommand {
    pub type_: ConnectionCommandType,
    pub address: crate::socket::Address,
    pub peer_id: SessionT,
    pub channelnum: u8,
    pub data: Vec<u8>,
    pub reliable: bool,
    pub raw: bool,
}

impl ConnectionCommand {
    fn new(type_: ConnectionCommandType) -> Self {
        ConnectionCommand {
            type_,
            address: crate::socket::Address::empty(),
            peer_id: PEER_ID_INEXISTENT,
            channelnum: 0,
            data: Vec::new(),
            reliable: false,
            raw: false,
        }
    }

    pub fn connect(address: crate::socket::Address) -> Self {
        let mut c = Self::new(ConnectionCommandType::Connect);
        c.address = address;
        c
    }

    pub fn disconnect() -> Self {
        Self::new(ConnectionCommandType::Disconnect)
    }

    pub fn disconnect_peer(peer_id: SessionT) -> Self {
        let mut c = Self::new(ConnectionCommandType::DisconnectPeer);
        c.peer_id = peer_id;
        c
    }

    pub fn resend_one(peer_id: SessionT) -> Self {
        let mut c = Self::new(ConnectionCommandType::ResendOne);
        c.peer_id = peer_id;
        c.channelnum = 0; // must be same as createPeer
        c.reliable = true;
        c
    }

    pub fn peer_id_set(own_peer_id: SessionT) -> Self {
        let mut c = Self::new(ConnectionCommandType::PeerIdSet);
        c.peer_id = own_peer_id;
        c
    }

    pub fn send(peer_id: SessionT, channelnum: u8, data: Vec<u8>, reliable: bool) -> Self {
        let mut c = Self::new(ConnectionCommandType::Send);
        c.peer_id = peer_id;
        c.channelnum = channelnum;
        c.reliable = reliable;
        c.data = data;
        c
    }

    pub fn ack(peer_id: SessionT, channelnum: u8, data: Vec<u8>) -> Self {
        let mut c = Self::new(ConnectionCommandType::Ack);
        c.peer_id = peer_id;
        c.channelnum = channelnum;
        c.reliable = false;
        c.data = data;
        c
    }

    pub fn create_peer(peer_id: SessionT, data: Vec<u8>) -> Self {
        let mut c = Self::new(ConnectionCommandType::CreatePeer);
        c.peer_id = peer_id;
        c.channelnum = 0;
        c.reliable = true;
        c.raw = true;
        c.data = data;
        c
    }
}

/// RTT statistics of a single peer (`Peer::rttstats`)
#[derive(Debug, Default, Clone, Copy)]
struct RttStats {
    jitter_min: f32,
    jitter_max: f32,
    jitter_avg: f32,
    min_rtt: f32,
    max_rtt: f32,
    avg_rtt: f32,
}

impl RttStats {
    fn new() -> Self {
        RttStats {
            jitter_min: f32::MAX,
            jitter_max: 0.0,
            jitter_avg: -1.0,
            min_rtt: f32::MAX,
            max_rtt: 0.0,
            avg_rtt: -1.0,
        }
    }
}

/// `con::UDPPeer` merged with the `Peer` base (single concrete peer type).
#[derive(Debug)]
pub struct UdpPeer {
    pub id: SessionT,
    pub address: crate::socket::Address,
    pub channels: [Channel; CHANNEL_COUNT],
    /// changed dynamically (`resend_timeout`), starts at 0.5
    pub resend_timeout: f32,
    pub pending_disconnect: bool,

    // Peer base state
    m_pending_deletion: bool,
    m_half_open: bool,
    m_ping_timer: f32,
    rtt: RttStats,
    m_last_rtt: f32,
    m_timeout_counter: f32,
    /// logical seconds since the last timeout check
    /// (kept for parity with upstream `Connection::Receive`; not yet read)
    #[allow(dead_code)]
    m_last_timeout_check: f32,
    m_increment_packets_remaining: u32,
}

impl UdpPeer {
    fn new(id: SessionT, address: crate::socket::Address) -> Self {
        let mut channels = Vec::with_capacity(CHANNEL_COUNT);
        for _ in 0..CHANNEL_COUNT {
            channels.push(Channel::new());
        }
        UdpPeer {
            id,
            address,
            channels: channels.try_into().ok().unwrap_or_default(),
            resend_timeout: 0.5,
            pending_disconnect: false,
            m_pending_deletion: false,
            m_half_open: true,
            m_ping_timer: 0.0,
            rtt: RttStats::new(),
            m_last_rtt: -1.0,
            m_timeout_counter: 0.0,
            m_last_timeout_check: 0.0,
            m_increment_packets_remaining: 0,
        }
    }

    pub fn is_pending_deletion(&self) -> bool {
        self.m_pending_deletion
    }

    pub fn reset_timeout(&mut self) {
        self.m_timeout_counter = 0.0;
    }

    pub fn is_half_open(&self) -> bool {
        self.m_half_open
    }

    pub fn set_fully_open(&mut self) {
        self.m_half_open = false;
    }

    /// `Peer::RTTStatistics` (num_samples = 1000)
    fn rtt_statistics(&mut self, rtt: f32, num_samples: u32) {
        if self.m_last_rtt > 0.0 {
            if rtt < self.rtt.min_rtt {
                self.rtt.min_rtt = rtt;
            }
            if rtt >= self.rtt.max_rtt {
                self.rtt.max_rtt = rtt;
            }
            if self.rtt.avg_rtt < 0.0 {
                self.rtt.avg_rtt = rtt;
            } else {
                self.rtt.avg_rtt = self.rtt.avg_rtt * (num_samples as f32 / (num_samples - 1) as f32)
                    + rtt * (1.0 / num_samples as f32);
            }

            // just use some neutral value at the beginning
            let mut jitter = self.rtt.jitter_min;
            if rtt > self.m_last_rtt {
                jitter = rtt - self.m_last_rtt;
            }
            if rtt <= self.m_last_rtt {
                jitter = self.m_last_rtt - rtt;
            }
            if jitter < self.rtt.jitter_min {
                self.rtt.jitter_min = jitter;
            }
            if jitter >= self.rtt.jitter_max {
                self.rtt.jitter_max = jitter;
            }
            if self.rtt.jitter_avg < 0.0 {
                self.rtt.jitter_avg = jitter;
            } else {
                self.rtt.jitter_avg = self.rtt.jitter_avg
                    * (num_samples as f32 / (num_samples - 1) as f32)
                    + jitter * (1.0 / num_samples as f32);
            }
        }
        self.m_last_rtt = rtt;
    }

    /// `Peer::getStat()`
    pub fn get_stat(&self, type_: RttStatType) -> f32 {
        match type_ {
            RttStatType::MinRtt => self.rtt.min_rtt,
            RttStatType::MaxRtt => self.rtt.max_rtt,
            RttStatType::AvgRtt => self.rtt.avg_rtt,
            RttStatType::MinJitter => self.rtt.jitter_min,
            RttStatType::MaxJitter => self.rtt.jitter_max,
            RttStatType::AvgJitter => self.rtt.jitter_avg,
        }
    }

    /// `UDPPeer::reportRTT()`: recalculates avg_rtt and resend_timeout.
    fn report_rtt(&mut self, rtt: f32) {
        if rtt < 0.0 {
            return;
        }
        self.rtt_statistics(rtt, MAX_RELIABLE_WINDOW_SIZE as u32 * 10);

        let rtt_stat = self.get_stat(RttStatType::AvgRtt);
        if rtt_stat < 0.0 {
            return;
        }
        let timeout = rtt_stat * RESEND_TIMEOUT_FACTOR;
        self.resend_timeout = timeout.clamp(RESEND_TIMEOUT_MIN, RESEND_TIMEOUT_MAX);
    }

    /// `Peer::isTimedOut()` + the per-channel `getTimedOuts` check.
    /// Returns `Some(reason)` when timed out.
    fn is_timed_out(&mut self, timeout: f32, dtime: f32) -> Option<String> {
        self.m_timeout_counter += dtime;
        if self.m_timeout_counter > timeout {
            return Some("timeout counter".to_string());
        }
        for (i, channel) in self.channels.iter().enumerate() {
            if channel.outgoing_reliables_sent.get_timed_outs(timeout) > 0 {
                return Some(format!("outgoing reliables channel={i}"));
            }
        }
        None
    }

    /// `UDPPeer::Ping()`
    fn ping(&mut self, dtime: f32) -> Option<Vec<u8>> {
        self.m_ping_timer += dtime;
        if !self.is_half_open() && self.m_ping_timer >= PING_INTERVAL {
            self.m_ping_timer = 0.0;
            return Some(vec![PacketType::Control as u8, ControlType::Ping as u8]);
        }
        None
    }

    /// `UDPPeer::RunCommandQueues()`
    fn run_command_queues(&mut self, max_packet_size: u32, maxtransfer: u32, sender_peer_id: SessionT) {
        for chan_index in 0..CHANNEL_COUNT {
            let channel = &mut self.channels[chan_index];
            if !channel.queued_commands.is_empty()
                && channel.queued_reliables.len() < maxtransfer as usize
            {
                let c = channel.queued_commands.front().cloned();
                if let Some(c) = c {
                    if self.process_reliable_send_command(&c, max_packet_size, sender_peer_id) {
                        self.channels[chan_index].queued_commands.pop_front();
                    }
                }
            }
        }
    }

    /// `UDPPeer::processReliableSendCommand()`
    fn process_reliable_send_command(
        &mut self,
        c: &ConnectionCommand,
        max_packet_size: u32,
        sender_peer_id: SessionT,
    ) -> bool {
        if self.pending_disconnect {
            return true;
        }

        let channel_index = c.channelnum as usize;
        // Split the channel off: the rest works on one channel mutably while
        // `self` provides only the address/protocol context.
        let chunksize_max = max_packet_size - BASE_HEADER_SIZE as u32 - RELIABLE_HEADER_SIZE as u32;
        let address = self.address;

        let originals: Vec<Vec<u8>> = if c.raw {
            vec![c.data.clone()]
        } else {
            let mut split_seqnum = self.channels[channel_index].read_next_split_seqnum();
            let result = make_auto_split_packet(&c.data, chunksize_max, &mut split_seqnum);
            self.channels[channel_index].set_next_split_seqnum(split_seqnum);
            result
        };

        let mut toadd: VecDeque<BufferedPacket> = VecDeque::new();
        let mut have_sequence_number = true;
        let mut initial_sequence_number = 0u16;
        let mut have_initial_sequence_number = false;

        for original in originals {
            let (seqnum, ok) = self.channels[channel_index].get_outgoing_sequence_number();
            have_sequence_number = ok;
            if !have_sequence_number {
                break;
            }
            if !have_initial_sequence_number {
                initial_sequence_number = seqnum;
                have_initial_sequence_number = true;
            }
            let reliable = make_reliable_packet(&original, seqnum);
            let p = make_packet(&address, &reliable, PROTOCOL_ID, sender_peer_id, c.channelnum);
            toadd.push_back(p);
        }

        if have_sequence_number {
            let channel = &mut self.channels[channel_index];
            for p in toadd {
                channel.queued_reliables.push_back(p);
            }
            return true;
        }

        // we didn't get a single sequence number: no need to fill the queue
        if !have_initial_sequence_number {
            return false;
        }

        // put back the sequence numbers we consumed
        while toadd.pop_back().is_some() {
            let seqnum = ((initial_sequence_number as u32
                + toadd.len() as u32 % (SEQNUM_MAX as u32 + 1))
                % (SEQNUM_MAX as u32 + 1)) as u16;
            let _ = self.channels[channel_index].put_back_sequence_number(seqnum);
        }
        false
    }
}

/// `con::Channel` public interface lives in mtp.rs; re-exported glue used by
/// the peer above is provided through the struct defined there.
impl Channel {
    pub(crate) fn new() -> Self {
        Channel::default()
    }

    /// `Channel::getOutgoingSequenceNumber`
    pub(crate) fn get_outgoing_sequence_number(&mut self) -> (u16, bool) {
        let retval = self.next_outgoing_seqnum;

        if self.outgoing_reliables_sent.empty() {
            self.next_outgoing_seqnum = self.next_outgoing_seqnum.wrapping_add(1);
            return (retval, true);
        }

        if let Some(lowest_unacked_seqnumber) = self.outgoing_reliables_sent.get_first_seqnum() {
            if lowest_unacked_seqnumber < self.next_outgoing_seqnum {
                if self
                    .next_outgoing_seqnum
                    .wrapping_sub(lowest_unacked_seqnumber)
                    > self.window_size
                {
                    return (0, false);
                }
            } else if self
                .next_outgoing_seqnum
                .wrapping_add(SEQNUM_MAX.wrapping_sub(lowest_unacked_seqnumber))
                > self.window_size
            {
                return (0, false);
            }
        }

        self.next_outgoing_seqnum = self.next_outgoing_seqnum.wrapping_add(1);
        (retval, true)
    }

    /// `Channel::putBackSequenceNumber`
    pub(crate) fn put_back_sequence_number(&mut self, seqnum: u16) -> bool {
        if (seqnum.wrapping_add(1) as u32) % (SEQNUM_MAX as u32 + 1) == self.next_outgoing_seqnum as u32 {
            self.next_outgoing_seqnum = seqnum;
            return true;
        }
        false
    }

    pub(crate) fn read_next_split_seqnum(&self) -> u16 {
        self.next_outgoing_split_seqnum
    }

    pub(crate) fn set_next_split_seqnum(&mut self, seqnum: u16) {
        self.next_outgoing_split_seqnum = seqnum;
    }

    pub(crate) fn read_next_incoming_seqnum(&self) -> u16 {
        self.next_incoming_seqnum
    }

    pub(crate) fn inc_next_incoming_seqnum(&mut self) {
        self.next_incoming_seqnum = self.next_incoming_seqnum.wrapping_add(1);
    }

    pub(crate) fn window_size(&self) -> u16 {
        self.window_size
    }
}

/// `ConnectionSendThread::OutgoingPacket`
#[derive(Debug, Clone)]
struct OutgoingPacket {
    peer_id: SessionT,
    channelnum: u8,
    data: Vec<u8>,
    reliable: bool,
    ack: bool,
}

/// Rate-limit bookkeeping for new incoming peers
/// (`ConnectionReceiveThread::m_new_peer_ratelimit`).
#[derive(Debug, Default)]
struct NewPeerRateLimit {
    accumulator: f32,
    counter: u32,
    logged: bool,
}

impl NewPeerRateLimit {
    fn tick(&mut self, dtime: f32) {
        self.accumulator += dtime;
        if self.accumulator >= 1.0 {
            self.accumulator = 0.0;
            self.counter = 0;
            self.logged = false;
        }
    }
}

/// MTP = Minetest Protocol. Port of `con::Connection` with both worker
/// threads folded into [`Connection::step`].
pub struct Connection<T: Transport> {
    transport: T,
    /// upstream selects client/server receive paths by this flag; this port
    /// keeps both paths merged in `step`, so it is recorded but not read.
    #[allow(dead_code)]
    is_server: bool,
    /// `m_max_packet_size` (send thread)
    max_packet_size: u32,
    /// `m_timeout` (send thread)
    timeout: f32,
    m_peer_id: SessionT,
    m_protocol_id: u32,
    peers: Vec<UdpPeer>,
    /// Command queue: user -> send step
    command_queue: VecDeque<ConnectionCommand>,
    /// Event queue: receive step -> user
    event_queue: VecDeque<ConnectionEvent>,
    /// `m_max_data_packets_per_iteration` (g_settings default: 512)
    max_data_packets_per_iteration: u32,
    outgoing_queue: VecDeque<OutgoingPacket>,
    new_peer_ratelimit: NewPeerRateLimit,
    /// logical seconds accumulated through `step` calls
    logical_time: f32,
    /// Peer id random source (upstream: global `myrand`)
    rng: PcgRandom,
    /// logical seconds since the last receive step (for ratelimit dtime)
    last_receive_dtime: f32,
}

impl<T: Transport> Connection<T> {
    /// `Connection::Connection(max_packet_size, timeout, socket, is_server, peerhandler)`
    pub fn new(transport: T, max_packet_size: u32, timeout: f32, is_server: bool) -> Self {
        let mut con = Connection {
            transport,
            is_server,
            max_packet_size,
            timeout,
            m_peer_id: PEER_ID_INEXISTENT,
            m_protocol_id: PROTOCOL_ID,
            peers: Vec::new(),
            command_queue: VecDeque::new(),
            event_queue: VecDeque::new(),
            max_data_packets_per_iteration: 512,
            outgoing_queue: VecDeque::new(),
            new_peer_ratelimit: NewPeerRateLimit::default(),
            logical_time: 0.0,
            rng: PcgRandom::new(0x853c_49e6_748f_ea9b),
            last_receive_dtime: 0.0,
        };
        if is_server {
            con.set_peer_id(PEER_ID_SERVER);
        }
        con
    }

    /* Interface */

    /// `Connection::waitEvent` (non-blocking variant: `None` when no event)
    pub fn wait_event(&mut self) -> Option<ConnectionEvent> {
        self.event_queue.pop_front()
    }

    /// `Connection::putCommand`
    pub fn put_command(&mut self, c: ConnectionCommand) {
        self.command_queue.push_back(c);
    }

    /// `Connection::Connect`
    pub fn connect(&mut self, address: crate::socket::Address) {
        self.put_command(ConnectionCommand::connect(address));
    }

    /// `Connection::Connected()`
    pub fn connected(&self) -> bool {
        if self.peers.len() != 1 {
            return false;
        }
        if !self.peers.iter().any(|p| p.id == PEER_ID_SERVER) {
            return false;
        }
        self.m_peer_id != PEER_ID_INEXISTENT
    }

    /// `Connection::Disconnect`
    pub fn disconnect(&mut self) {
        self.put_command(ConnectionCommand::disconnect());
    }

    /// `Connection::DisconnectPeer`
    pub fn disconnect_peer(&mut self, peer_id: SessionT) {
        self.put_command(ConnectionCommand::disconnect_peer(peer_id));
    }

    /// `Connection::Send`
    pub fn send(&mut self, peer_id: SessionT, channelnum: u8, data: &[u8], reliable: bool) {
        assert!(channelnum < CHANNEL_COUNT as u8);
        // approximate check (upstream FATAL_ERROR on too big reliable packet)
        if reliable
            && data.len() as u32
                > crate::mtp::MAX_RELIABLE_PACKET_DATA_SIZE
        {
            return;
        }
        self.put_command(ConnectionCommand::send(
            peer_id,
            channelnum,
            data.to_vec(),
            reliable,
        ));
    }

    /// `Connection::GetPeerID()`
    pub fn get_peer_id(&self) -> SessionT {
        self.m_peer_id
    }

    /// `Connection::GetPeerAddress()`
    pub fn get_peer_address(
        &self,
        peer_id: SessionT,
    ) -> Result<crate::socket::Address, ConError> {
        self.get_peer(peer_id)
            .map(|p| p.address)
            .ok_or(ConError::PeerNotFound)
    }

    /// `Connection::getPeerStat()`
    pub fn get_peer_stat(&self, peer_id: SessionT, type_: RttStatType) -> f32 {
        match self.get_peer(peer_id) {
            Some(p) => p.get_stat(type_),
            None => -1.0,
        }
    }

    /// `Connection::getDesc()`
    pub fn get_desc(&self) -> String {
        format!("con(0/{})", self.m_peer_id)
    }

    /* Internal stuff */

    fn get_peer(&self, peer_id: SessionT) -> Option<&UdpPeer> {
        self.peers.iter().find(|p| p.id == peer_id)
    }

    fn get_peer_mut(&mut self, peer_id: SessionT) -> Option<&mut UdpPeer> {
        self.peers.iter_mut().find(|p| p.id == peer_id)
    }

    /// `Connection::lookupPeer`: find peer_id for address
    fn lookup_peer(&self, sender: &crate::socket::Address) -> SessionT {
        for peer in &self.peers {
            if peer.is_pending_deletion() {
                continue;
            }
            if peer.address == *sender {
                return peer.id;
            }
        }
        PEER_ID_INEXISTENT
    }

    fn active_count(&self) -> u32 {
        self.peers
            .iter()
            .filter(|p| !p.is_pending_deletion() && !p.is_half_open())
            .count() as u32
    }

    fn peer_ids(&self) -> Vec<SessionT> {
        self.peers.iter().map(|p| p.id).collect()
    }

    /// `Connection::deletePeer()`
    fn delete_peer(&mut self, peer_id: SessionT, timeout: bool) -> bool {
        let peer = match self.peers.iter().position(|p| p.id == peer_id) {
            Some(i) => self.peers.remove(i),
            None => return false,
        };
        self.put_event(ConnectionEvent {
            type_: ConnectionEventType::PeerRemoved,
            peer_id,
            data: Vec::new(),
            timeout,
            address: peer.address,
        });
        true
    }

    fn put_event(&mut self, e: ConnectionEvent) {
        self.event_queue.push_back(e);
    }

    /// `Connection::SetPeerID`
    fn set_peer_id(&mut self, id: SessionT) {
        self.m_peer_id = id;
        // fix peer id in existing queued reliable packets
        if id != PEER_ID_INEXISTENT {
            self.put_command(ConnectionCommand::peer_id_set(id));
        }
    }

    /// `Connection::doResendOne`
    pub fn do_resend_one(&mut self, peer_id: SessionT) {
        self.put_command(ConnectionCommand::resend_one(peer_id));
    }

    /// `Connection::sendAck`
    fn send_ack(&mut self, peer_id: SessionT, channelnum: u8, seqnum: u16) {
        assert!(channelnum < CHANNEL_COUNT as u8);
        let mut ack = vec![0u8; 4];
        write_u8(&mut ack[0..1], PacketType::Control as u8);
        write_u8(&mut ack[1..2], ControlType::Ack as u8);
        write_u16(&mut ack[2..4], seqnum);
        self.put_command(ConnectionCommand::ack(peer_id, channelnum, ack));
    }

    /// `Connection::createPeer()`: somebody wants to make a new connection;
    /// get a unique peer id (>= 2), send the SET_PEER_ID control.
    fn create_peer(&mut self, sender: &crate::socket::Address) -> SessionT {
        const MINIMUM: SessionT = 2;
        const OVERFLOW: SessionT = MAX_UDP_PEERS;

        let mut peer_id_new = PEER_ID_INEXISTENT;
        let mut tries = 0;
        while tries < 100 {
            peer_id_new = self
                .rng
                .range(MINIMUM as i32, (OVERFLOW - 1) as i32)
                .unwrap_or(MINIMUM as i32) as SessionT;
            if self.get_peer(peer_id_new).is_none() {
                break;
            }
            tries += 1;
        }
        if self.get_peer(peer_id_new).is_some() {
            // ran out of peer ids
            return PEER_ID_INEXISTENT;
        }

        let mut peer = UdpPeer::new(peer_id_new, *sender);
        for channel in &mut peer.channels {
            channel.set_window_size(START_RELIABLE_WINDOW_SIZE as i32);
        }
        self.peers.push(peer);

        // reply: PACKET_TYPE_CONTROL / CONTROLTYPE_SET_PEER_ID / u16 peer_id
        let mut reply = vec![0u8; 4];
        write_u8(&mut reply[0..1], PacketType::Control as u8);
        write_u8(&mut reply[1..2], ControlType::SetPeerId as u8);
        write_u16(&mut reply[2..4], peer_id_new);
        self.put_command(ConnectionCommand::create_peer(peer_id_new, reply));

        self.put_event(ConnectionEvent {
            type_: ConnectionEventType::PeerAdded,
            peer_id: peer_id_new,
            data: Vec::new(),
            timeout: false,
            address: *sender,
        });

        peer_id_new
    }

    /// `Connection::createServerPeer()`
    fn create_server_peer(&mut self, address: crate::socket::Address) -> Result<SessionT, ConError> {
        if self.connected_to_server() {
            return Err(ConError::Connection("Already connected to a server"));
        }
        let mut peer = UdpPeer::new(PEER_ID_SERVER, address);
        for channel in &mut peer.channels {
            channel.set_window_size(START_RELIABLE_WINDOW_SIZE as i32);
        }
        peer.set_fully_open();
        let id = peer.id;
        self.peers.push(peer);
        Ok(id)
    }

    fn connected_to_server(&self) -> bool {
        self.get_peer(PEER_ID_SERVER).is_some()
    }

    /* Send-thread port */

    /// `ConnectionSendThread::runTimeouts()`
    fn run_timeouts(&mut self, dtime: f32, peer_packet_quota: u32) {
        let mut timeouted_peers = Vec::new();
        let peer_ids = self.peer_ids();

        let mut ping_queue: Vec<(SessionT, Vec<u8>)> = Vec::new();
        let conn_timeout = self.timeout;
        let max_packet_size = self.max_packet_size;
        let sender_peer_id = self.m_peer_id;

        for peer_id in peer_ids {
            let peer = match self.get_peer_mut(peer_id) {
                Some(p) => p,
                None => continue,
            };

            // When the connection is half-open give the peer less time.
            let peer_timeout = if peer.is_half_open() {
                INIT_PHASE_MIN_TIMEOUT.max(conn_timeout / 4.0)
            } else {
                conn_timeout
            };

            if peer.is_timed_out(peer_timeout, dtime).is_some() {
                timeouted_peers.push(peer_id);
                // Don't bother going through the buffers of this one
                continue;
            }

            let resend_timeout = peer.resend_timeout;
            let half_open = peer.is_half_open();

            // Collect resends per channel, then flush them after the peer
            // borrow is released (they may trigger connection-level sends).
            let mut resends_to_flush: Vec<BufferedPacket> = Vec::new();

            for ch in 0..CHANNEL_COUNT {
                let channel = &mut peer.channels[ch];

                // Remove timed out incomplete unreliable split packets
                channel
                    .incoming_splits
                    .remove_unreliable_timed_outs(dtime, peer_timeout);

                // Increment reliable packet times
                channel
                    .outgoing_reliables_sent
                    .increment_timeouts(dtime);

                // Re-send timed out outgoing reliables
                let timed_outs = channel
                    .outgoing_reliables_sent
                    .get_resend(resend_timeout, peer_packet_quota);

                if !half_open {
                    resends_to_flush.extend(timed_outs);
                }

                channel.update_timers(dtime);
            }

            // send ping if necessary
            if let Some(data) = peer.ping(dtime) {
                ping_queue.push((peer_id, data));
            }

            peer.run_command_queues(max_packet_size, /*m_max_packets_requeued*/ 256, sender_peer_id);
            let _ = peer;

            for k in &resends_to_flush {
                self.resend_reliable(k, resend_timeout);
            }
        }

        for (peer_id, data) in ping_queue {
            self.raw_send_as_packet(peer_id, 0, &data, true);
        }

        // Remove timed out peers (timeout=true)
        for timeouted_peer in timeouted_peers {
            self.delete_peer(timeouted_peer, true);
        }
    }

    /// `ConnectionSendThread::resendReliable()`
    fn resend_reliable(&mut self, k: &BufferedPacket, _resend_timeout: f32) {
        let channelnum = k.data[6];
        let seqnum = k.get_seqnum();
        let _ = channelnum;
        let _ = seqnum;
        self.raw_send(k);
    }

    /// `ConnectionSendThread::rawSend()`
    fn raw_send(&mut self, p: &BufferedPacket) {
        let _ = self.transport.send(&p.address, &p.data);
    }

    /// `ConnectionSendThread::sendAsPacketReliable()`
    fn send_as_packet_reliable(&mut self, p: &mut BufferedPacket, peer_id: SessionT, channelnum: u8) {
        let next_expected = {
            let peer = self.get_peer_mut(peer_id).unwrap_or_else(|| {
                panic!("peer vanished while sending reliable packet");
            });
            let channel = &mut peer.channels[channelnum as usize];
            let next_expected = (channel
                .read_outgoing_sequence_number()
                .wrapping_sub(MAX_RELIABLE_WINDOW_SIZE))
                % (MAX_RELIABLE_WINDOW_SIZE + 1);
            // Buffer the packet
            let _ = channel.outgoing_reliables_sent.insert(p.clone(), next_expected);
            next_expected
        };
        let _ = next_expected;
        // Send the packet
        self.raw_send(p);
    }

    /// `ConnectionSendThread::rawSendAsPacket()`
    fn raw_send_as_packet(
        &mut self,
        peer_id: SessionT,
        channelnum: u8,
        data: &[u8],
        reliable: bool,
    ) -> bool {
        let address = match self.get_peer(peer_id) {
            Some(p) => p.address,
            None => return false,
        };

        if reliable {
            let (seqnum, have_seqnum) = self
                .get_peer_mut(peer_id)
                .map(|p| p.channels[channelnum as usize].get_outgoing_sequence_number())
                .unwrap_or((0, false));
            if !have_seqnum {
                return false;
            }
            let reliable_data = make_reliable_packet(data, seqnum);
            let mut p = make_packet(&address, &reliable_data, PROTOCOL_ID, self.m_peer_id, channelnum);

            let (window_size, sent_size) = {
                let peer = self.get_peer(peer_id).unwrap_or_else(|| {
                    panic!("peer vanished while sizing reliable window");
                });
                let channel = &peer.channels[channelnum as usize];
                (channel.window_size(), channel.outgoing_reliables_sent.size())
            };

            // first check if our send window is already maxed out
            if sent_size < window_size as u32 {
                self.send_as_packet_reliable(&mut p, peer_id, channelnum);
                return true;
            }
            let peer = self.get_peer_mut(peer_id).unwrap_or_else(|| {
                panic!("peer vanished while queueing reliable packet");
            });
            peer.channels[channelnum as usize]
                .queued_reliables
                .push_back(p);
            return false;
        }

        // Add base headers and make a packet
        let p = make_packet(&address, data, PROTOCOL_ID, self.m_peer_id, channelnum);
        // Send the packet
        self.raw_send(&p);
        true
    }

    /// `ConnectionSendThread::processReliableCommand()`
    fn process_reliable_command(&mut self, c: &ConnectionCommand) {
        match c.type_ {
            ConnectionCommandType::None => {}
            ConnectionCommandType::Send => {
                let peer_exists = self.get_peer(c.peer_id).is_some();
                if !peer_exists {
                    return;
                }
                let sender_peer_id = self.m_peer_id;
                let channelnum = c.channelnum;
                let max_packet_size = self.max_packet_size;
                if let Some(peer) = self.get_peer_mut(c.peer_id) {
                    peer.put_reliable_send_command(c, max_packet_size, sender_peer_id, channelnum);
                }
            }
            ConnectionCommandType::SendToAll => {
                let peer_ids = self.peer_ids();
                let sender_peer_id = self.m_peer_id;
                let max_packet_size = self.max_packet_size;
                for peer_id in peer_ids {
                    let channelnum = c.channelnum;
                    let peer = match self.get_peer_mut(peer_id) {
                        Some(p) => p,
                        None => continue,
                    };
                    peer.put_reliable_send_command(c, max_packet_size, sender_peer_id, channelnum);
                }
            }
            ConnectionCommandType::CreatePeer => {
                // try immediate send, else queue as reliable
                if !self.raw_send_as_packet(c.peer_id, c.channelnum, &c.data, c.reliable) {
                    self.process_reliable_command(&ConnectionCommand::send(
                        c.peer_id,
                        c.channelnum,
                        c.data.clone(),
                        true,
                    ));
                }
            }
            ConnectionCommandType::ResendOne => {
                let peer = match self.get_peer_mut(c.peer_id) {
                    Some(p) => p,
                    None => return,
                };
                let channel = &mut peer.channels[c.channelnum as usize];
                let list = channel.outgoing_reliables_sent.get_resend(0.0, 1);
                if let Some(packet) = list.into_iter().next() {
                    // init-phase flood guard (INIT_PHASE_MIN_TIMEOUT + 1)
                    const LIMIT: u32 = (INIT_PHASE_MIN_TIMEOUT as u32) + 1;
                    if packet.resend_count > LIMIT {
                        return;
                    }
                    self.resend_reliable(&packet, -1.0);
                }
            }
            _ => {
                // FATAL_ERROR upstream: shouldn't be reliable
            }
        }
    }

    /// `ConnectionSendThread::processNonReliableCommand()`
    fn process_non_reliable_command(&mut self, c: &ConnectionCommand) {
        match c.type_ {
            ConnectionCommandType::None => {}
            ConnectionCommandType::Connect => {
                self.cmd_connect(c.address);
            }
            ConnectionCommandType::Disconnect => {
                self.cmd_disconnect();
            }
            ConnectionCommandType::DisconnectPeer => {
                self.cmd_disconnect_peer(c.peer_id);
            }
            ConnectionCommandType::PeerIdSet => {
                self.fix_peer_id(c.peer_id);
            }
            ConnectionCommandType::Send => {
                self.cmd_send(c.peer_id, c.channelnum, &c.data);
            }
            ConnectionCommandType::SendToAll => {
                let peer_ids = self.peer_ids();
                for peer_id in peer_ids {
                    self.cmd_send(peer_id, c.channelnum, &c.data);
                }
            }
            ConnectionCommandType::Ack => {
                // sendAsPacket(..., ack=true): queued as non-reliable packet,
                // sent immediately ("acks are sent immediately")
                self.outgoing_queue.push_back(OutgoingPacket {
                    peer_id: c.peer_id,
                    channelnum: c.channelnum,
                    data: c.data.clone(),
                    reliable: false,
                    ack: true,
                });
            }
            _ => {
                // FATAL_ERROR upstream: shouldn't be non-reliable
            }
        }
    }

    /// `ConnectionSendThread::connect()`
    fn cmd_connect(&mut self, address: crate::socket::Address) {
        let peer_id = match self.create_server_peer(address) {
            Ok(id) => id,
            Err(_) => return,
        };

        // Create event
        self.put_event(ConnectionEvent {
            type_: ConnectionEventType::PeerAdded,
            peer_id,
            data: Vec::new(),
            timeout: false,
            address,
        });

        // Send a dummy packet to server with peer_id = PEER_ID_INEXISTENT
        self.set_peer_id(PEER_ID_INEXISTENT);
        // NetworkPacket pkt(0, 0); Send(PEER_ID_SERVER, 0, &pkt, true)
        // -> oldForgePacket of an empty packet with command 0 is [0,0] (u16 LE).
        self.send(PEER_ID_SERVER, 0, &[0, 0], true);
    }

    /// `ConnectionSendThread::disconnect()`
    fn cmd_disconnect(&mut self) {
        // Create and send DISCO packet
        let data = vec![PacketType::Control as u8, ControlType::Disco as u8];
        let peer_ids = self.peer_ids();
        for peer_id in peer_ids {
            self.cmd_send(peer_id, 0, &data);
        }
    }

    /// `ConnectionSendThread::disconnect_peer()`
    fn cmd_disconnect_peer(&mut self, peer_id: SessionT) {
        let data = vec![PacketType::Control as u8, ControlType::Disco as u8];
        self.cmd_send(peer_id, 0, &data);
        if let Some(peer) = self.get_peer_mut(peer_id) {
            peer.pending_disconnect = true;
        }
    }

    /// `ConnectionSendThread::fix_peer_id()`
    fn fix_peer_id(&mut self, own_peer_id: SessionT) {
        for peer in &mut self.peers {
            for channel in &mut peer.channels {
                channel.outgoing_reliables_sent.fix_peer_id(own_peer_id);
            }
        }
    }

    /// `ConnectionSendThread::send()`: non-reliable send with autosplit
    fn cmd_send(&mut self, peer_id: SessionT, channelnum: u8, data: &[u8]) {
        let address = match self.get_peer(peer_id) {
            Some(p) => p.address,
            None => return,
        };

        let split_sequence_number = self
            .get_peer(peer_id)
            .map(|p| p.channels[channelnum as usize].read_next_split_seqnum())
            .unwrap_or(SEQNUM_INITIAL);

        let chunksize_max = self.max_packet_size - BASE_HEADER_SIZE as u32;
        let mut split_sequence_number_mut = split_sequence_number;
        let originals = make_auto_split_packet(data, chunksize_max, &mut split_sequence_number_mut);

        if let Some(peer) = self.get_peer_mut(peer_id) {
            peer.channels[channelnum as usize].set_next_split_seqnum(split_sequence_number_mut);
        }

        for original in originals {
            // sendAsPacket(): push to m_outgoing_queue (non-reliable)
            let _ = address;
            self.outgoing_queue.push_back(OutgoingPacket {
                peer_id,
                channelnum,
                data: original,
                reliable: false,
                ack: false,
            });
        }
    }

    /// `ConnectionSendThread::sendPackets()`
    fn send_packets(&mut self, _dtime: f32, peer_packet_quota: u32) {
        let peer_ids = self.peer_ids();
        let mut pending_disconnect: Vec<SessionT> = Vec::new();
        let mut pending_unreliable: Vec<SessionT> = Vec::new();

        for peer_id in peer_ids {
            let quota = peer_packet_quota;
            let peer = match self.get_peer_mut(peer_id) {
                Some(p) => p,
                None => continue,
            };
            peer.m_increment_packets_remaining = quota;

            if peer.pending_disconnect {
                pending_disconnect.push(peer_id);
            }

            // first send queued reliable packets for all peers (if possible):
            // pop them under the peer borrow, then flush outside of it.
            let mut to_flush: Vec<(u8, BufferedPacket)> = Vec::new();
            {
                let peer = match self.get_peer_mut(peer_id) {
                    Some(p) => p,
                    None => continue,
                };
                peer.m_increment_packets_remaining = quota;

                if peer.pending_disconnect {
                    pending_disconnect.push(peer_id);
                }

                for i in 0..CHANNEL_COUNT {
                    let channel = &mut peer.channels[i];
                    while !channel.queued_reliables.is_empty()
                        && channel.outgoing_reliables_sent.size()
                            < channel.window_size() as u32
                        && peer.m_increment_packets_remaining > 0
                    {
                        let p = channel.queued_reliables.pop_front().unwrap_or_else(|| {
                            panic!("queue_reliables shrank between check and pop");
                        });
                        peer.m_increment_packets_remaining -= 1;
                        to_flush.push((i as u8, p));
                    }
                }
            }

            for (channelnum, mut p) in to_flush {
                self.send_as_packet_reliable(&mut p, peer_id, channelnum);
            }
        }

        let initial_queuesize = self.outgoing_queue.len();
        // send non reliable packets
        for _ in 0..initial_queuesize {
            let packet = match self.outgoing_queue.pop_front() {
                Some(p) => p,
                None => break,
            };
            if packet.reliable {
                // requeue (upstream: push_back, reliable handled elsewhere)
                let peer_id = packet.peer_id;
                self.outgoing_queue.push_back(packet);
                if !pending_unreliable.contains(&peer_id) {
                    pending_unreliable.push(peer_id);
                }
                continue;
            }
            let peer_exists = self.get_peer(packet.peer_id).is_some();
            if !peer_exists {
                continue;
            }
            let quota_ok = self
                .get_peer(packet.peer_id)
                .map(|p| p.m_increment_packets_remaining > 0)
                .unwrap_or(false);

            // send acks immediately
            if packet.ack || quota_ok {
                let OutgoingPacket {
                    peer_id,
                    channelnum,
                    data,
                    reliable,
                    ..
                } = packet;
                self.raw_send_as_packet(peer_id, channelnum, &data, reliable);
                if let Some(peer) = self.get_peer_mut(peer_id) {
                    if peer.m_increment_packets_remaining > 0 {
                        peer.m_increment_packets_remaining -= 1;
                    }
                }
            } else {
                let peer_id = packet.peer_id;
                self.outgoing_queue.push_back(packet);
                if !pending_unreliable.contains(&peer_id) {
                    pending_unreliable.push(peer_id);
                }
            }
        }

        for peer_id in pending_disconnect {
            // upstream: delete with timeout=false when no unreliable packets
            // are still pending for the peer
            if !pending_unreliable.contains(&peer_id) {
                self.delete_peer(peer_id, false);
            }
        }
    }

    /* Receive-thread port */

    /// `ConnectionReceiveThread::receive()` + `getFromBuffers()`.
    /// Processes datagrams from the transport and any now-complete buffered
    /// reliable packets. `dtime` feeds the new-peer rate limiter.
    fn receive_step(&mut self, dtime: f32) {
        // First, see if there are any buffered packets we can process now
        self.process_buffered();

        self.new_peer_ratelimit.tick(dtime);

        // Call Receive() to wait for incoming data
        while let Ok(Some((sender, packetdata))) = self.transport.receive() {
            if packetdata.len() < BASE_HEADER_SIZE
                || read_u32(&packetdata[0..4]) != self.m_protocol_id
            {
                // Invalid incoming packet
                continue;
            }

            let mut peer_id = read_u16(&packetdata[4..6]);
            let channelnum = read_u8(&packetdata[6..7]);

            if channelnum as usize >= CHANNEL_COUNT {
                // Invalid channel
                continue;
            }

            let knew_peer_id = peer_id != PEER_ID_INEXISTENT;

            if !self.connected_to_server() {
                // Try to identify peer by sender address
                if peer_id == PEER_ID_INEXISTENT {
                    peer_id = self.lookup_peer(&sender);
                    if peer_id != PEER_ID_INEXISTENT {
                        // During join it can happen that the
                        // CONTROLTYPE_SET_PEER_ID packet is lost. Remind the
                        // peer manually.
                        self.do_resend_one(peer_id);
                    }
                }

                // Someone new is trying to talk to us. Add them.
                if peer_id == PEER_ID_INEXISTENT {
                    if self.new_peer_ratelimit.counter + 1 > MAX_NEW_PEERS_PER_SEC {
                        self.new_peer_ratelimit.logged = true;
                        // drop the packet, the client can try again
                        continue;
                    }
                    self.new_peer_ratelimit.counter += 1;
                    peer_id = self.create_peer(&sender);
                }
            }

            if self.get_peer(peer_id).is_none() {
                // got packet from unknown peer_id: ignoring
                continue;
            }

            // Validate peer address
            if sender != self.get_peer(peer_id).map(|p| p.address).unwrap_or(crate::socket::Address::empty()) {
                continue;
            }

            if knew_peer_id {
                let peer = self.get_peer_mut(peer_id).unwrap_or_else(|| {
                    panic!("peer vanished during receive validation");
                });
                peer.set_fully_open();
                // Setup phase has a fixed timeout
                peer.reset_timeout();
            } else if self
                .get_peer(peer_id)
                .map(|p| !p.is_half_open())
                .unwrap_or(false)
            {
                // Peer talks to us without a peer id after having done so:
                // something is fishy. Ignoring.
                continue;
            }

            // Throw the received packet to channel->processPacket()
            let stripped = packetdata[BASE_HEADER_SIZE..].to_vec();
            match self.process_packet(peer_id, channelnum, &stripped, false) {
                Ok(Some(resultdata)) => {
                    self.put_event(ConnectionEvent {
                        type_: ConnectionEventType::DataReceived,
                        peer_id,
                        data: resultdata,
                        timeout: false,
                        address: sender,
                    });
                }
                Ok(None) => {}
                // ProcessedSilently / ProcessedQueued / ACK etc. stay internal
                Err(ConError::ProcessedSilently(_)) | Err(ConError::ProcessedQueued) => {}
                Err(ConError::IncomingDataCorruption) => {
                    // handlePacketType_Reliable: drop the client
                    self.put_command(ConnectionCommand::disconnect_peer(peer_id));
                }
                Err(_) => {}
            }
        }

        // Every time we receive a packet it can happen that a previously
        // buffered packet is now ready to process.
        self.process_buffered();
    }

    /// `ConnectionReceiveThread::getFromBuffers()` / `checkIncomingBuffers()`
    fn process_buffered(&mut self) {
        let peer_ids = self.peer_ids();
        let mut delivered: Vec<(SessionT, Vec<u8>)> = Vec::new();

        'outer: for peer_id in peer_ids {
            for ch in 0..CHANNEL_COUNT {
                loop {
                    let (firstseqnum, next_incoming) = {
                        let peer = match self.get_peer(peer_id) {
                            Some(p) => p,
                            None => break 'outer,
                        };
                        let channel = &peer.channels[ch];
                        (
                            channel.outgoing_reliables_sent.get_first_seqnum(),
                            channel.read_next_incoming_seqnum(),
                        )
                    };
                    let firstseqnum = match firstseqnum {
                        Some(s) => s,
                        None => break,
                    };
                    if firstseqnum != next_incoming {
                        break;
                    }

                    let p = {
                        let peer = self.get_peer_mut(peer_id).unwrap_or_else(|| {
                            panic!("peer vanished inside buffered delivery");
                        });
                        let channel = &mut peer.channels[ch];
                        match channel.incoming_reliables.pop_first() {
                            Ok(p) => p,
                            Err(_) => break,
                        }
                    };
                    let _peer_id_field = read_u16(&p.data[4..6]);
                    let channelnum = p.data[6];
                    let _seqnum = p.get_seqnum();

                    {
                        let peer = self.get_peer_mut(peer_id).unwrap_or_else(|| {
                            panic!("peer vanished inside buffered delivery increment");
                        });
                        peer.channels[ch].inc_next_incoming_seqnum();
                    }

                    let headers_size = BASE_HEADER_SIZE + RELIABLE_HEADER_SIZE;
                    let payload = p.data[headers_size..].to_vec();

                    match self.process_packet(peer_id, channelnum, &payload, true) {
                        Ok(Some(data)) => delivered.push((peer_id, data)),
                        Ok(None) => {}
                        Err(ConError::ProcessedSilently(_)) | Err(ConError::ProcessedQueued) => {}
                        Err(_) => {}
                    }
                }
            }
        }

        for (peer_id, data) in delivered {
            self.put_event(ConnectionEvent {
                type_: ConnectionEventType::DataReceived,
                peer_id,
                data,
                timeout: false,
                address: crate::socket::Address::empty(),
            });
        }
    }

    /// `ConnectionReceiveThread::processPacket()`. Returns `Ok(Some(payload))`
    /// when data should be handed to the user, `Ok(None)`/Err(Processed*)
    /// when consumed internally.
    fn process_packet(
        &mut self,
        peer_id: SessionT,
        channelnum: u8,
        packetdata: &[u8],
        reliable: bool,
    ) -> Result<Option<Vec<u8>>, ConError> {
        if self.get_peer(peer_id).is_none() {
            // Peer not found (possible timeout)
            return Err(ConError::ProcessedSilently(
                "Peer not found (possible timeout)",
            ));
        }
        if packetdata.is_empty() {
            return Err(ConError::InvalidIncomingData("packetdata empty"));
        }
        let type_ = read_u8(&packetdata[0..1]);

        if peer_id == MAX_UDP_PEERS {
            return Err(ConError::InvalidIncomingData("Invalid peer_id"));
        }
        if type_ >= PACKET_TYPE_MAX {
            return Err(ConError::InvalidIncomingData("Invalid packet type"));
        }

        match PacketType::from_u8(type_).unwrap_or(PacketType::Control) {
            PacketType::Control => self.handle_control(peer_id, channelnum, packetdata),
            PacketType::Original => Self::handle_original(packetdata),
            PacketType::Split => self.handle_split(peer_id, channelnum, packetdata, reliable),
            PacketType::Reliable => self.handle_reliable(peer_id, channelnum, packetdata),
        }
    }

    /// `ConnectionReceiveThread::handlePacketType_Control()`
    fn handle_control(
        &mut self,
        peer_id: SessionT,
        channelnum: u8,
        packetdata: &[u8],
    ) -> Result<Option<Vec<u8>>, ConError> {
        if packetdata.len() < 2 {
            return Err(ConError::InvalidIncomingData("packetdata.getSize() < 2"));
        }
        let controltype = read_u8(&packetdata[1..2]);

        if controltype == ControlType::Ack as u8 {
            if packetdata.len() < 4 {
                return Err(ConError::InvalidIncomingData(
                    "packetdata.getSize() < 4 (ACK header size)",
                ));
            }
            let seqnum = read_u16(&packetdata[2..4]);

            // pop the packet from outgoing_reliables_sent and compute RTT
            let pop_result = {
                let peer = self.get_peer_mut(peer_id).unwrap_or_else(|| {
                    panic!("control ACK without peer");
                });
                let channel = &mut peer.channels[channelnum as usize];
                channel.outgoing_reliables_sent.pop_seqnum(seqnum)
            };

            match pop_result {
                Ok(p) => {
                    // RTT: the logical-clock port uses the packet's totaltime
                    // (seconds since buffering), which matches the upstream
                    // fallback path for resent packets.
                    let rtt = p.totaltime;
                    if let Some(peer) = self.get_peer_mut(peer_id) {
                        peer.report_rtt(rtt);
                    }
                    // put bytes for max bandwidth calculation
                    let peer = self.get_peer_mut(peer_id).unwrap_or_else(|| {
                        panic!("control ACK bookkeeping without peer");
                    });
                    peer.channels[channelnum as usize]
                        .update_bytes_sent(p.size() as u32, 1);
                }
                Err(ConError::NotFound(_)) => {
                    // ACKed packet not in outgoing queue
                    let peer = self.get_peer_mut(peer_id).unwrap_or_else(|| {
                        panic!("control ACK bookkeeping without peer");
                    });
                    peer.channels[channelnum as usize].update_packet_too_late();
                }
                Err(e) => return Err(e),
            }
            Err(ConError::ProcessedSilently("Got an ACK"))
        } else if controltype == ControlType::SetPeerId as u8 {
            // Got a packet to set our peer id
            if packetdata.len() < 4 {
                return Err(ConError::InvalidIncomingData(
                    "packetdata.getSize() < 4 (SET_PEER_ID header size)",
                ));
            }
            let peer_id_new = read_u16(&packetdata[2..4]);

            if self.m_peer_id != PEER_ID_INEXISTENT {
                // Not changing existing peer id.
            } else {
                self.set_peer_id(peer_id_new);
            }
            Err(ConError::ProcessedSilently("Got a SET_PEER_ID"))
        } else if controltype == ControlType::Ping as u8 {
            Err(ConError::ProcessedSilently("Got a PING"))
        } else if controltype == ControlType::Disco as u8 {
            self.delete_peer(peer_id, false);
            Err(ConError::ProcessedSilently("Got a DISCO"))
        } else {
            Err(ConError::InvalidIncomingData("Invalid control type"))
        }
    }

    /// `ConnectionReceiveThread::handlePacketType_Original()`
    fn handle_original(packetdata: &[u8]) -> Result<Option<Vec<u8>>, ConError> {
        if packetdata.len() <= ORIGINAL_HEADER_SIZE {
            return Err(ConError::InvalidIncomingData(
                "packetdata.getSize() <= ORIGINAL_HEADER_SIZE",
            ));
        }
        Ok(Some(packetdata[ORIGINAL_HEADER_SIZE..].to_vec()))
    }

    /// `ConnectionReceiveThread::handlePacketType_Split()`
    fn handle_split(
        &mut self,
        peer_id: SessionT,
        channelnum: u8,
        packetdata: &[u8],
        reliable: bool,
    ) -> Result<Option<Vec<u8>>, ConError> {
        // We have to create a packet again for buffering
        let address = self
            .get_peer(peer_id)
            .map(|p| p.address)
            .ok_or(ConError::PeerNotFound)?;
        let packet = make_packet(&address, packetdata, PROTOCOL_ID, peer_id, channelnum);

        // Buffer the packet
        let result = {
            let peer = self.get_peer_mut(peer_id).unwrap_or_else(|| {
                panic!("split handling without peer");
            });
            let channel = &mut peer.channels[channelnum as usize];
            channel.incoming_splits.insert(&packet, reliable)
        };

        match result {
            Ok(Some(data)) => Ok(Some(data)),
            Ok(None) => Err(ConError::ProcessedSilently(
                "Buffered a split packet chunk",
            )),
            Err(e) => Err(e),
        }
    }

    /// `ConnectionReceiveThread::handlePacketType_Reliable()`
    fn handle_reliable(
        &mut self,
        peer_id: SessionT,
        channelnum: u8,
        packetdata: &[u8],
    ) -> Result<Option<Vec<u8>>, ConError> {
        // Recursive reliable packets not allowed
        // (caller enforces `reliable == false`; nested payloads can't reach
        // here because process_packet is never called with reliable=true
        // for reliable-typed data).

        if packetdata.len() < RELIABLE_HEADER_SIZE {
            return Err(ConError::InvalidIncomingData(
                "packetdata.getSize() < RELIABLE_HEADER_SIZE",
            ));
        }

        let seqnum = read_u16(&packetdata[1..3]);
        let (next_incoming, is_half_open) = {
            let peer = self.get_peer(peer_id).unwrap_or_else(|| {
                panic!("reliable handling without peer");
            });
            (
                peer.channels[channelnum as usize].read_next_incoming_seqnum(),
                peer.is_half_open(),
            )
        };
        let _ = is_half_open;

        let is_future_packet = seqnum_higher(seqnum, next_incoming);
        let is_old_packet = seqnum_higher(next_incoming, seqnum);

        /* packet is within our receive window: send ack */
        if seqnum_in_window(seqnum, next_incoming, MAX_RELIABLE_WINDOW_SIZE) {
            self.send_ack(peer_id, channelnum, seqnum);
        } else {
            /* packet is not within receive window, don't send ack.
             * if this was a valid packet it's gonna be retransmitted */
            if is_future_packet {
                return Err(ConError::ProcessedSilently(
                    "Received packet newer then expected, not sending ack",
                ));
            }

            /* seems like our ack was lost: send another one for an old packet */
            if is_old_packet {
                self.send_ack(peer_id, channelnum, seqnum);
                return Err(ConError::ProcessedSilently(
                    "Retransmitting ack for old packet",
                ));
            }
        }

        if seqnum != next_incoming {
            // This one comes later, buffer it.
            let address = self
                .get_peer(peer_id)
                .map(|p| p.address)
                .ok_or(ConError::PeerNotFound)?;
            let packet = make_packet(&address, packetdata, PROTOCOL_ID, peer_id, channelnum);
            let next_incoming = {
                let peer = self.get_peer(peer_id).unwrap_or_else(|| {
                    panic!("reliable buffering without peer");
                });
                peer.channels[channelnum as usize].read_next_incoming_seqnum()
            };
            let insert_result = {
                let peer = self.get_peer_mut(peer_id).unwrap_or_else(|| {
                    panic!("reliable buffering without peer");
                });
                let channel = &mut peer.channels[channelnum as usize];
                channel.incoming_reliables.insert(packet, next_incoming)
            };
            match insert_result {
                Ok(()) => return Err(ConError::ProcessedQueued),
                Err(ConError::IncomingDataCorruption) => {
                    // INVALID: drop the client
                    self.put_command(ConnectionCommand::disconnect_peer(peer_id));
                    return Err(ConError::ProcessedSilently(
                        "Dropped corrupt reliable packet",
                    ));
                }
                Err(e) => return Err(e),
            }
        }

        /* we got a packet to process right now */

        /* check for resend case */
        {
            let queued_seqnum = {
                let peer = self.get_peer(peer_id).unwrap_or_else(|| {
                    panic!("reliable resend check without peer");
                });
                peer.channels[channelnum as usize]
                    .incoming_reliables
                    .get_first_seqnum()
            };
            if queued_seqnum == Some(seqnum) {
                let peer = self.get_peer_mut(peer_id).unwrap_or_else(|| {
                    panic!("reliable resend pop without peer");
                });
                // pop and discard: the resent packet supersedes the buffered
                // one (upstream TODO: verify against old packet)
                let _ = peer.channels[channelnum as usize]
                    .incoming_reliables
                    .pop_first();
            }
        }

        {
            let peer = self.get_peer_mut(peer_id).unwrap_or_else(|| {
                panic!("reliable processing without peer");
            });
            peer.channels[channelnum as usize].inc_next_incoming_seqnum();
        }

        // Get out the inside packet and re-process it
        let payload = packetdata[RELIABLE_HEADER_SIZE..].to_vec();
        self.process_packet(peer_id, channelnum, &payload, true)
    }

    /// One iteration of both "threads": run timeouts, translate commands to
    /// packets, send queued packets, then receive. `dtime` is the elapsed
    /// logical time in seconds (upstream: `CALC_DTIME` of wall clock).
    pub fn step(&mut self, dtime: f32) {
        self.logical_time += dtime;
        self.last_receive_dtime = dtime;

        let numpeers = self.active_count();
        let quota = self
            .max_data_packets_per_iteration
            .checked_div(numpeers)
            .map(|q| q.max(1))
            .unwrap_or(self.max_data_packets_per_iteration);

        /* first resend timed-out packets */
        self.run_timeouts(dtime, quota);

        /* translate commands to packets */
        // (loop with mid-loop break; a while-let would hold the queue borrow)
        #[allow(clippy::while_let_loop)]
        loop {
            let c = match self.command_queue.pop_front() {
                Some(c) => c,
                None => break,
            };
            if c.type_ == ConnectionCommandType::None {
                break;
            }
            if c.reliable {
                self.process_reliable_command(&c);
            } else {
                self.process_non_reliable_command(&c);
            }
        }

        /* send queued packets */
        self.send_packets(dtime, quota);

        /* receive */
        self.receive_step(dtime);
    }
}


// Additional helpers on UdpPeer used above
impl UdpPeer {
    /// `UDPPeer::PutReliableSendCommand()`
    fn put_reliable_send_command(
        &mut self,
        c: &ConnectionCommand,
        max_packet_size: u32,
        sender_peer_id: SessionT,
        channelnum: u8,
    ) {
        if self.pending_disconnect {
            return;
        }
        let chan_index = channelnum as usize;
        let window_half = self.channels[chan_index].window_size() / 2;
        // don't queue more packets then window size
        if self.channels[chan_index].queued_commands.is_empty()
            && self.channels[chan_index].queued_reliables.len() + 1 < window_half as usize
            && self.process_reliable_send_command(c, max_packet_size, sender_peer_id)
        {
            return;
        }
        self.channels[chan_index].queued_commands.push_back(c.clone());
    }
}

// Const used through the module; mirrors threads.cpp
const _: () = {
    assert!(BASE_HEADER_SIZE == 7);
};

/// Peer id must never be handed out below 2 (`Connection::createPeer`).
pub const MIN_PEER_ID: SessionT = 2;

/// Rc alias used by tests to share the loopback wire.
pub type SharedWire = Rc<crate::socket::LoopbackWire>;
