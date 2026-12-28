// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
// Rust port of upstream `src/network/mtp/internal.h` and the buffer/packet
// helpers of `src/network/mtp/impl.cpp`: packet framing, seqnum algebra,
// `ReliablePacketBuffer` and `IncomingSplitBuffer`.

use crate::socket::Address;
use std::collections::VecDeque;

use luanti_util::serialize::{read_u16, write_u16};

// Constant that differentiates the protocol from random data and other
// protocols
pub const PROTOCOL_ID: u32 = 0x4f45_7403;

pub const MAX_UDP_PEERS: u16 = 65535;

/*
A packet is sent through a channel to a peer with a basic header:
	Header (7 bytes):
	[0] u32 protocol_id
	[4] session_t sender_peer_id
	[6] u8 channel
*/
pub const BASE_HEADER_SIZE: usize = 7;
pub const CHANNEL_COUNT: usize = 3;

/*
PACKET_TYPE_ORIGINAL: plain packet, no control and no error checking.
	Header (1 byte):
	[0] u8 type
*/
pub const ORIGINAL_HEADER_SIZE: usize = 1;

/*
PACKET_TYPE_SPLIT: sequences of packets forming one bigger piece of data.
	Header (7 bytes):
	[0] u8 type
	[1] u16 seqnum
	[3] u16 chunk_count
	[5] u16 chunk_num
*/

/*
PACKET_TYPE_RELIABLE: delivery forced by ACKs, delivered in-order.
	Header (3 bytes):
	[0] u8 type
	[1] u16 seqnum
*/
pub const RELIABLE_HEADER_SIZE: usize = 3;
pub const SEQNUM_INITIAL: u16 = 65500;
pub const SEQNUM_MAX: u16 = 65535;

/// `con::PacketType`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PacketType {
    Control = 0,
    Original = 1,
    Split = 2,
    Reliable = 3,
}

/// `PACKET_TYPE_MAX` sentinel value used in range checks.
pub const PACKET_TYPE_MAX: u8 = 4;

impl PacketType {
    pub fn from_u8(v: u8) -> Option<PacketType> {
        match v {
            0 => Some(PacketType::Control),
            1 => Some(PacketType::Original),
            2 => Some(PacketType::Split),
            3 => Some(PacketType::Reliable),
            _ => None,
        }
    }
}

/// `con::ControlType`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ControlType {
    Ack = 0,
    SetPeerId = 1,
    Ping = 2,
    Disco = 3,
}

/// `con::seqnum_higher`
pub fn seqnum_higher(totest: u16, base: u16) -> bool {
    if totest > base {
        if (totest - base) > (SEQNUM_MAX / 2) {
            return false;
        }
        return true;
    }
    if (base - totest) > (SEQNUM_MAX / 2) {
        return true;
    }
    false
}

/// `con::seqnum_in_window`
pub fn seqnum_in_window(seqnum: u16, next: u16, window_size: u16) -> bool {
    let window_start = next;
    let window_end = ((next as u32 + window_size as u32) % (SEQNUM_MAX as u32 + 1)) as u16;

    if window_start < window_end {
        return seqnum >= window_start && seqnum < window_end;
    }
    seqnum < window_end || seqnum >= window_start
}

/// `con::CALC_DTIME`
pub fn calc_dtime(lasttime: u64, curtime: u64) -> f32 {
    let value = (curtime - lasttime) as f32 / 1000.0;
    value.clamp(0.0, 0.1)
}

// Window sizes, in packets (not bytes!).
pub const MAX_RELIABLE_WINDOW_SIZE: u16 = 0x8000;
pub const MAX_RELIABLE_WINDOW_SIZE_SEND: u16 = 2048;
/// starting value for window size
pub const START_RELIABLE_WINDOW_SIZE: u16 = 64;
pub const MIN_RELIABLE_WINDOW_SIZE: u16 = 32;

pub const MAX_SPLIT_PACKET_CHUNK_COUNT: u32 = MAX_RELIABLE_WINDOW_SIZE as u32;
/// Limits for an individual reassembled split payload (includes the command
/// field in the reassembled payload).
pub const MAX_RELIABLE_PACKET_DATA_SIZE: u32 = MAX_RELIABLE_WINDOW_SIZE as u32 * 512;
pub const MAX_SPLIT_PACKET_PAYLOAD_SIZE: u32 =
    MAX_RELIABLE_PACKET_DATA_SIZE + std::mem::size_of::<u16>() as u32;

// Resend tuning (impl.cpp)
pub const PING_INTERVAL: f32 = 5.0;
pub const RESEND_SCALE_BASE: f32 = 1.5;
pub const RESEND_TIMEOUT_MIN: f32 = 0.1;
pub const RESEND_TIMEOUT_MAX: f32 = 2.0;
pub const RESEND_TIMEOUT_FACTOR: f32 = 2.0;

/// `INIT_PHASE_MIN_TIMEOUT` (threads.cpp)
pub const INIT_PHASE_MIN_TIMEOUT: f32 = 5.0;
/// `MAX_NEW_PEERS_PER_SEC` (threads.cpp)
pub const MAX_NEW_PEERS_PER_SEC: u32 = 30;

/// Errors mirroring the `con` namespace exceptions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConError {
    /// `NotFoundException`
    NotFound(&'static str),
    /// `IncomingDataCorruption`: duplicated seqnum that does not match the
    /// buffered original.
    IncomingDataCorruption,
    /// `InvalidIncomingDataException`
    InvalidIncomingData(&'static str),
    /// `ProcessedSilentlyException`: packet consumed internally; the result
    /// is not handed to the user.
    ProcessedSilently(&'static str),
    /// `ProcessedQueued`: packet buffered for later in-order delivery.
    ProcessedQueued,
    /// `SendFailedException`
    SendFailed,
    /// `PeerNotFoundException`
    PeerNotFound,
    /// `ConnectionException`
    Connection(&'static str),
}

impl std::fmt::Display for ConError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConError::NotFound(m) => write!(f, "not found: {m}"),
            ConError::IncomingDataCorruption => {
                write!(f, "duplicated packet isn't same as original one")
            }
            ConError::InvalidIncomingData(m) => write!(f, "invalid incoming data: {m}"),
            ConError::ProcessedSilently(m) => write!(f, "processed silently: {m}"),
            ConError::ProcessedQueued => write!(f, "processed, queued"),
            ConError::SendFailed => write!(f, "send failed"),
            ConError::PeerNotFound => write!(f, "peer not found"),
            ConError::Connection(m) => write!(f, "connection error: {m}"),
        }
    }
}

impl std::error::Error for ConError {}

/// `con::BufferedPacket`: a packet with the BASE_HEADER included, plus the
/// resend bookkeeping fields.
#[derive(Debug, Clone)]
pub struct BufferedPacket {
    /// Data of the packet, including headers
    pub data: Vec<u8>,
    /// Seconds from buffering the packet or re-sending
    pub time: f32,
    /// Seconds from buffering the packet
    pub totaltime: f32,
    /// Seconds since first send, tracked by the connection (upstream uses an
    /// absolute wall clock; this port uses the logical clock).
    pub resend_count: u32,
    /// Sender or destination
    pub address: Address,
}

impl BufferedPacket {
    /// `BufferedPacket::getSeqnum()`
    pub fn get_seqnum(&self) -> u16 {
        if self.data.len() < BASE_HEADER_SIZE + 3 {
            return 0; // should never happen
        }
        read_u16(&self.data[BASE_HEADER_SIZE + 1..])
    }

    /// `BufferedPacket::setSenderPeerId()`
    pub fn set_sender_peer_id(&mut self, id: u16) {
        if self.data.len() >= BASE_HEADER_SIZE {
            write_u16(&mut self.data[4..6], id);
        }
    }

    pub fn size(&self) -> usize {
        self.data.len()
    }
}

/// `con::makePacket()`: adds the base headers to the data and makes a packet.
pub fn make_packet(
    address: &Address,
    data: &[u8],
    protocol_id: u32,
    sender_peer_id: u16,
    channel: u8,
) -> BufferedPacket {
    let mut packet = Vec::with_capacity(data.len() + BASE_HEADER_SIZE);
    packet.extend_from_slice(&protocol_id.to_be_bytes());
    packet.extend_from_slice(&sender_peer_id.to_be_bytes());
    packet.push(channel);
    packet.extend_from_slice(data);
    BufferedPacket {
        data: packet,
        time: 0.0,
        totaltime: 0.0,
        resend_count: 0,
        address: *address,
    }
}

/// `con::makeOriginalPacket()`
pub fn make_original_packet(data: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(data.len() + 1);
    b.push(PacketType::Original as u8);
    b.extend_from_slice(data);
    b
}

/// `con::makeSplitPacket()`: splits data in chunks and adds TYPE_SPLIT
/// headers to them.
pub fn make_split_packet(data: &[u8], chunksize_max: u32, seqnum: u16) -> Vec<Vec<u8>> {
    let chunk_header_size: u32 = 7;
    let maximum_data_size = chunksize_max - chunk_header_size;
    let mut chunks: Vec<Vec<u8>> = Vec::new();

    let mut start: usize = 0;
    let mut chunk_num: u16 = 0;
    loop {
        let mut end = start + maximum_data_size as usize - 1;
        if end > data.len() - 1 {
            end = data.len() - 1;
        }
        let payload_size = end - start + 1;
        let mut chunk = vec![0u8; (chunk_header_size + payload_size as u32) as usize];
        chunk[0] = PacketType::Split as u8;
        write_u16(&mut chunk[1..3], seqnum);
        // [3] u16 chunk_count is written at the next stage
        write_u16(&mut chunk[5..7], chunk_num);
        chunk[chunk_header_size as usize..(chunk_header_size + payload_size as u32) as usize]
            .copy_from_slice(&data[start..=end]);
        chunks.push(chunk);

        start = end + 1;
        chunk_num += 1;
        if end == data.len() - 1 {
            break;
        }
    }

    for chunk in &mut chunks {
        write_u16(&mut chunk[3..5], chunk_num);
    }
    chunks
}

/// `con::makeAutoSplitPacket()`: depending on size, make a TYPE_ORIGINAL or
/// TYPE_SPLIT packet. Increments split_seqnum if a split packet is made.
pub fn make_auto_split_packet(
    data: &[u8],
    chunksize_max: u32,
    split_seqnum: &mut u16,
) -> Vec<Vec<u8>> {
    let original_header_size: u32 = 1;
    if data.len() as u32 + original_header_size > chunksize_max {
        let list = make_split_packet(data, chunksize_max, *split_seqnum);
        *split_seqnum = split_seqnum.wrapping_add(1);
        list
    } else {
        vec![make_original_packet(data)]
    }
}

/// `con::makeReliablePacket()`: adds the TYPE_RELIABLE header to the data.
pub fn make_reliable_packet(data: &[u8], seqnum: u16) -> Vec<u8> {
    let mut b = Vec::with_capacity(data.len() + RELIABLE_HEADER_SIZE);
    b.push(PacketType::Reliable as u8);
    b.extend_from_slice(&seqnum.to_be_bytes());
    b.extend_from_slice(data);
    b
}

/// `con::IncomingSplitPacket`
#[derive(Debug, Default)]
pub struct IncomingSplitPacket {
    /// Seconds from adding
    pub time: f32,
    pub chunk_count: u32,
    /// If true, isn't deleted on timeout
    pub reliable: bool,
    /// Key is chunk number, value is data without headers
    chunks: std::collections::BTreeMap<u32, Vec<u8>>,
    total_size: u32,
}

impl IncomingSplitPacket {
    pub fn new(chunk_count: u32, reliable: bool) -> Self {
        IncomingSplitPacket {
            time: 0.0,
            chunk_count,
            reliable,
            chunks: std::collections::BTreeMap::new(),
            total_size: 0,
        }
    }

    pub fn all_received(&self) -> bool {
        self.chunks.len() == self.chunk_count as usize
    }

    pub fn has_chunk(&self, chunk_num: u32) -> bool {
        self.chunks.contains_key(&chunk_num)
    }

    /// `IncomingSplitPacket::insert()`: false if the chunk already existed.
    pub fn insert(&mut self, chunk_num: u32, chunkdata: Vec<u8>) -> bool {
        // If chunk already exists, ignore it. Sometimes two identical packets
        // may arrive when there is network lag and the server re-sends stuff.
        if self.has_chunk(chunk_num) {
            return false;
        }
        self.total_size += chunkdata.len() as u32;
        self.chunks.insert(chunk_num, chunkdata);
        true
    }

    /// `IncomingSplitPacket::reassemble()`
    pub fn reassemble(&self) -> Vec<u8> {
        let mut fulldata = vec![0u8; self.total_size as usize];
        let mut start = 0usize;
        for chunk_i in 0..self.chunk_count {
            let buf = &self.chunks[&chunk_i];
            fulldata[start..start + buf.len()].copy_from_slice(buf);
            start += buf.len();
        }
        fulldata
    }

    pub fn get_total_size(&self) -> u32 {
        self.total_size
    }
}

/// `con::Channel`: per-peer, per-channel sequence/buffer state.
#[derive(Debug)]
pub struct Channel {
    pub(crate) window_size: u16,
    pub(crate) next_incoming_seqnum: u16,
    pub(crate) next_outgoing_seqnum: u16,
    pub(crate) next_outgoing_split_seqnum: u16,

    // rate counters (Channel::UpdateTimers)
    pub(crate) current_packet_loss: u32,
    pub(crate) current_packet_too_late: u32,
    pub(crate) current_packet_successful: u32,
    packet_loss_counter: f32,
    pub(crate) current_bytes_transfered: u32,
    pub(crate) current_bytes_received: u32,
    pub(crate) current_bytes_lost: u32,
    bpm_counter: f32,
    pub(crate) max_kbps: f32,
    pub(crate) cur_kbps: f32,
    pub(crate) avg_kbps: f32,
    pub(crate) max_incoming_kbps: f32,
    pub(crate) cur_incoming_kbps: f32,
    pub(crate) avg_incoming_kbps: f32,
    pub(crate) max_kbps_lost: f32,
    pub(crate) cur_kbps_lost: f32,
    pub(crate) avg_kbps_lost: f32,
    rate_samples: u32,

    /// This is for buffering the incoming packets that are coming in
    /// the wrong order (`incoming_reliables`)
    pub(crate) incoming_reliables: ReliablePacketBuffer,
    /// This is for buffering the sent packets so that the sender can
    /// re-send them if no ACK is received (`outgoing_reliables_sent`)
    pub(crate) outgoing_reliables_sent: ReliablePacketBuffer,
    /// queued reliable packets (`queued_reliables`)
    pub(crate) queued_reliables: VecDeque<BufferedPacket>,
    /// queue commands prior splitting to packets (`queued_commands`)
    pub(crate) queued_commands: VecDeque<crate::connection::ConnectionCommand>,
    /// buffer for reconstructing split packets (`incoming_splits`)
    pub(crate) incoming_splits: IncomingSplitBuffer,
}

impl Default for Channel {
    fn default() -> Self {
        Channel {
            window_size: MIN_RELIABLE_WINDOW_SIZE,
            next_incoming_seqnum: SEQNUM_INITIAL,
            next_outgoing_seqnum: SEQNUM_INITIAL,
            next_outgoing_split_seqnum: SEQNUM_INITIAL,
            current_packet_loss: 0,
            current_packet_too_late: 0,
            current_packet_successful: 0,
            packet_loss_counter: 0.0,
            current_bytes_transfered: 0,
            current_bytes_received: 0,
            current_bytes_lost: 0,
            bpm_counter: 0.0,
            max_kbps: 0.0,
            cur_kbps: 0.0,
            avg_kbps: 0.0,
            max_incoming_kbps: 0.0,
            cur_incoming_kbps: 0.0,
            avg_incoming_kbps: 0.0,
            max_kbps_lost: 0.0,
            cur_kbps_lost: 0.0,
            avg_kbps_lost: 0.0,
            rate_samples: 0,
            incoming_reliables: ReliablePacketBuffer::default(),
            outgoing_reliables_sent: ReliablePacketBuffer::default(),
            queued_reliables: VecDeque::new(),
            queued_commands: VecDeque::new(),
            incoming_splits: IncomingSplitBuffer::default(),
        }
    }
}

// Rate-counter helpers ported for parity with upstream `Channel`; not all
// are read by this port's step loop yet.
#[allow(dead_code)]
impl Channel {
    /// `Channel::readOutgoingSequenceNumber()`
    pub(crate) fn read_outgoing_sequence_number(&self) -> u16 {
        self.next_outgoing_seqnum
    }

    /// `Channel::setWindowSize()`: clamped to
    /// [MIN_RELIABLE_WINDOW_SIZE, MAX_RELIABLE_WINDOW_SIZE_SEND]
    /// Upstream takes a signed `long` and clamps — the `window_size - 10`
    /// adjustments below legitimately undershoot the minimum.
    pub(crate) fn set_window_size(&mut self, size: i32) {
        self.window_size = size
            .clamp(
                MIN_RELIABLE_WINDOW_SIZE as i32,
                MAX_RELIABLE_WINDOW_SIZE_SEND as i32,
            ) as u16;
    }

    /// `Channel::UpdateBytesSent()`
    pub(crate) fn update_bytes_sent(&mut self, bytes: u32, packages: u32) {
        self.current_bytes_transfered = self.current_bytes_transfered.wrapping_add(bytes);
        self.current_packet_successful += packages;
    }

    /// `Channel::UpdateBytesReceived()`
    pub(crate) fn update_bytes_received(&mut self, bytes: u32) {
        self.current_bytes_received = self.current_bytes_received.wrapping_add(bytes);
    }

    /// `Channel::UpdateBytesLost()`
    pub(crate) fn update_bytes_lost(&mut self, bytes: u32) {
        self.current_bytes_lost = self.current_bytes_lost.wrapping_add(bytes);
    }

    /// `Channel::UpdatePacketLossCounter()`
    pub(crate) fn update_packet_loss_counter(&mut self, count: u32) {
        self.current_packet_loss += count;
    }

    /// `Channel::UpdatePacketTooLateCounter()`
    pub(crate) fn update_packet_too_late(&mut self) {
        self.current_packet_too_late += 1;
    }

    /// `Channel::UpdateTimers()`: dynamic window sizing and rate averaging.
    pub(crate) fn update_timers(&mut self, dtime: f32) {
        self.bpm_counter += dtime;
        self.packet_loss_counter += dtime;

        if self.packet_loss_counter > 1.0 {
            self.packet_loss_counter -= 1.0;

            let packet_loss = self.current_packet_loss;
            let packets_successful = self.current_packet_successful;
            let packet_too_late = self.current_packet_too_late;
            let mut reasonable_amount_of_data_transmitted = false;

            // has half the window even been used?
            if self.current_bytes_transfered
                > (self.window_size as u32 * 512 / 2)
            {
                reasonable_amount_of_data_transmitted = true;
            }
            self.current_packet_loss = 0;
            self.current_packet_too_late = 0;
            self.current_packet_successful = 0;

            // Packets too late indicate congestion, like packet loss.
            let packet_loss = packet_loss
                .saturating_add(packet_too_late)
                .min(packets_successful);

            /* dynamic window size */
            let mut successful_to_lost_ratio = 0.0f32;
            let mut done = false;

            if packets_successful > 0 {
                successful_to_lost_ratio = packet_loss as f32 / packets_successful as f32;
            } else if packet_loss > 0 {
                self.set_window_size(self.window_size as i32 - 10);
                done = true;
            }

            if !done {
                if successful_to_lost_ratio < 0.01 {
                    // don't even think about increasing if we didn't even
                    // use major parts of our window
                    if reasonable_amount_of_data_transmitted {
                        self.set_window_size(self.window_size as i32 + 100);
                    }
                } else if successful_to_lost_ratio < 0.05 {
                    if reasonable_amount_of_data_transmitted {
                        self.set_window_size(self.window_size as i32 + 50);
                    }
                } else if successful_to_lost_ratio > 0.15 {
                    self.set_window_size(self.window_size as i32 - 100);
                } else if successful_to_lost_ratio > 0.1 {
                    self.set_window_size(self.window_size as i32 - 50);
                }
            }
        }

        if self.bpm_counter > 10.0 {
            self.cur_kbps = (self.current_bytes_transfered as f32 / self.bpm_counter) / 1024.0;
            self.current_bytes_transfered = 0;
            self.cur_kbps_lost = (self.current_bytes_lost as f32 / self.bpm_counter) / 1024.0;
            self.current_bytes_lost = 0;
            self.cur_incoming_kbps = (self.current_bytes_received as f32 / self.bpm_counter) / 1024.0;
            self.current_bytes_received = 0;
            self.bpm_counter = 0.0;

            if self.cur_kbps > self.max_kbps {
                self.max_kbps = self.cur_kbps;
            }
            if self.cur_kbps_lost > self.max_kbps_lost {
                self.max_kbps_lost = self.cur_kbps_lost;
            }
            if self.cur_incoming_kbps > self.max_incoming_kbps {
                self.max_incoming_kbps = self.cur_incoming_kbps;
            }

            self.rate_samples = (self.rate_samples + 1).min(10);
            let old_fraction = (self.rate_samples - 1) as f32 / self.rate_samples as f32;
            self.avg_kbps = self.avg_kbps * old_fraction + self.cur_kbps * (1.0 - old_fraction);
            self.avg_kbps_lost =
                self.avg_kbps_lost * old_fraction + self.cur_kbps_lost * (1.0 - old_fraction);
            self.avg_incoming_kbps =
                self.avg_incoming_kbps * old_fraction + self.cur_incoming_kbps * (1.0 - old_fraction);
        }
    }
}

/// `con::ReliablePacketBuffer`: stores reliable packets, sorted internally
/// for fast access to the smallest one.
#[derive(Debug, Default)]
pub struct ReliablePacketBuffer {
    m_list: Vec<BufferedPacket>,
    m_oldest_non_answered_ack: u16,
}

impl ReliablePacketBuffer {
    pub fn empty(&self) -> bool {
        self.m_list.is_empty()
    }

    pub fn size(&self) -> u32 {
        self.m_list.len() as u32
    }

    fn find(&self, seqnum: u16) -> Option<usize> {
        self.m_list.iter().position(|p| p.get_seqnum() == seqnum)
    }

    pub fn oldest_non_answered_ack(&self) -> u16 {
        self.m_oldest_non_answered_ack
    }

    /// `ReliablePacketBuffer::getFirstSeqnum()`
    pub fn get_first_seqnum(&self) -> Option<u16> {
        self.m_list.first().map(|p| p.get_seqnum())
    }

    /// `ReliablePacketBuffer::popFirst()`
    pub fn pop_first(&mut self) -> Result<BufferedPacket, ConError> {
        if self.m_list.is_empty() {
            return Err(ConError::NotFound("Buffer is empty"));
        }
        let p = self.m_list.remove(0);
        self.update_oldest_after_pop();
        Ok(p)
    }

    /// `ReliablePacketBuffer::popSeqnum()`
    pub fn pop_seqnum(&mut self, seqnum: u16) -> Result<BufferedPacket, ConError> {
        let r = self
            .find(seqnum)
            .ok_or(ConError::NotFound("seqnum not found in buffer"))?;
        let p = self.m_list.remove(r);
        self.update_oldest_after_pop();
        Ok(p)
    }

    fn update_oldest_after_pop(&mut self) {
        self.m_oldest_non_answered_ack = self.m_list.first().map_or(0, |p| p.get_seqnum());
    }

    /// `ReliablePacketBuffer::insert()`. May throw
    /// `IncomingDataCorruption` if a duplicated seqnum does not match the
    /// buffered original (bit-exact quirk: an *identical* resent seqnum is
    /// silently ignored).
    pub fn insert(&mut self, p: BufferedPacket, next_expected: u16) -> Result<(), ConError> {
        if p.size() < BASE_HEADER_SIZE + 3 {
            // upstream: errorstream + return
            return Ok(());
        }
        let type_ = p.data[BASE_HEADER_SIZE];
        if type_ != PacketType::Reliable as u8 {
            // upstream: errorstream + return
            return Ok(());
        }
        let seqnum = p.get_seqnum();

        if !seqnum_in_window(seqnum, next_expected, MAX_RELIABLE_WINDOW_SIZE) {
            // upstream: errorstream + return
            return Ok(());
        }
        if seqnum == next_expected {
            // upstream: errorstream + return
            return Ok(());
        }

        // Find the right place for the packet and insert it there
        // If list is empty, just add it
        if self.m_list.is_empty() {
            self.m_list.push(p);
            self.m_oldest_non_answered_ack = seqnum;
            return Ok(());
        }

        // Otherwise find the first packet in the list which has a higher
        // seqnum (port of the wrap-around-aware scan).
        let mut it = 0usize;
        let mut s = self.m_list[it].get_seqnum();
        if seqnum < next_expected {
            // case seqnum is smaller then next_expected seqnum (e.g. wrap)
            while (s < seqnum || s >= next_expected) && it < self.m_list.len() {
                it += 1;
                if it < self.m_list.len() {
                    s = self.m_list[it].get_seqnum();
                }
            }
        } else {
            // non wrap around case
            while (s < seqnum && s >= next_expected) && it < self.m_list.len() {
                it += 1;
                if it < self.m_list.len() {
                    s = self.m_list[it].get_seqnum();
                }
            }
        }

        if it < self.m_list.len() && s == seqnum {
            // nothing to do, this seems to be a resent packet
            let i = &self.m_list[it];
            if i.get_seqnum() != seqnum || i.size() != p.size() || i.address != p.address {
                // if this happens your maximum transfer window may be too big
                return Err(ConError::IncomingDataCorruption);
            }
            // identical: silently ignored
        } else if it < self.m_list.len() {
            self.m_list.insert(it, p);
        } else {
            self.m_list.push(p);
        }

        // update last packet number
        self.m_oldest_non_answered_ack = self.m_list[0].get_seqnum();
        Ok(())
    }

    /// `ReliablePacketBuffer::fixPeerId()`: adjusts the sender peer ID for
    /// all packets
    pub fn fix_peer_id(&mut self, new_id: u16) {
        for packet in &mut self.m_list {
            packet.set_sender_peer_id(new_id);
        }
    }

    /// `ReliablePacketBuffer::incrementTimeouts()`
    pub fn increment_timeouts(&mut self, dtime: f32) {
        for packet in &mut self.m_list {
            packet.time += dtime;
            packet.totaltime += dtime;
        }
    }

    /// `ReliablePacketBuffer::getTimedOuts()`
    pub fn get_timed_outs(&self, timeout: f32) -> u32 {
        self.m_list
            .iter()
            .filter(|p| p.totaltime >= timeout)
            .count() as u32
    }

    /// `ReliablePacketBuffer::getResend()`: timeout relative to last resend;
    /// resets `time` and bumps `resend_count` on the returned packets.
    pub fn get_resend(&mut self, timeout: f32, max_packets: u32) -> Vec<BufferedPacket> {
        let mut timed_outs = Vec::new();
        for packet in &mut self.m_list {
            // resend time scales exponentially with each cycle
            let pkt_timeout = timeout * RESEND_SCALE_BASE.powi(packet.resend_count as i32);
            if packet.time < pkt_timeout {
                continue;
            }
            // caller will resend packet so reset time and increase counter
            packet.time = 0.0;
            packet.resend_count += 1;
            timed_outs.push(packet.clone());
            if timed_outs.len() as u32 >= max_packets {
                break;
            }
        }
        timed_outs
    }
}

/// `con::IncomingSplitBuffer`: buffer for reconstructing split packets.
#[derive(Debug, Default)]
pub struct IncomingSplitBuffer {
    /// Key is seqnum
    m_buf: std::collections::BTreeMap<u16, IncomingSplitPacket>,
}

impl IncomingSplitBuffer {
    /// `IncomingSplitBuffer::insert()`: returns the reassembled payload when
    /// all chunks of the split packet are present, else `None`.
    pub fn insert(&mut self, p: &BufferedPacket, reliable: bool) -> Result<Option<Vec<u8>>, ConError> {
        let headersize = BASE_HEADER_SIZE + 7;
        if p.size() < headersize {
            return Err(ConError::InvalidIncomingData(
                "Invalid data size for split packet",
            ));
        }
        let type_ = p.data[BASE_HEADER_SIZE];
        let seqnum = read_u16(&p.data[BASE_HEADER_SIZE + 1..]);
        let chunk_count = read_u16(&p.data[BASE_HEADER_SIZE + 3..]);
        let chunk_num = read_u16(&p.data[BASE_HEADER_SIZE + 5..]);

        if type_ != PacketType::Split as u8 {
            return Err(ConError::InvalidIncomingData("type is not split"));
        }
        if chunk_num >= chunk_count {
            return Err(ConError::InvalidIncomingData("chunk_num >= chunk_count"));
        }
        if chunk_count as u32 > MAX_SPLIT_PACKET_CHUNK_COUNT {
            return Err(ConError::InvalidIncomingData(
                "chunk_count exceeds the limit",
            ));
        }

        let sp = self
            .m_buf
            .entry(seqnum)
            .or_insert_with(|| IncomingSplitPacket::new(chunk_count as u32, reliable));

        if chunk_count as u32 != sp.chunk_count {
            return Err(ConError::InvalidIncomingData(
                "chunk_count mismatch with buffered split packet",
            ));
        }
        // upstream logs a warning when `reliable != sp->reliable` and keeps
        // buffering anyway (bit-exact quirk).

        let chunkdatasize = p.size() - headersize;
        if !sp.has_chunk(chunk_num as u32)
            && chunkdatasize as u32 > MAX_SPLIT_PACKET_PAYLOAD_SIZE - sp.get_total_size()
        {
            self.m_buf.remove(&seqnum);
            return Err(ConError::InvalidIncomingData(
                "split payload exceeds the limit",
            ));
        }

        let chunkdata = p.data[headersize..].to_vec();
        if !sp.insert(chunk_num as u32, chunkdata) {
            return Ok(None);
        }

        // If not all chunks are received, return None
        if !sp.all_received() {
            return Ok(None);
        }

        let fulldata = sp.reassemble();
        self.m_buf.remove(&seqnum);
        Ok(Some(fulldata))
    }

    /// `IncomingSplitBuffer::removeUnreliableTimedOuts()`
    pub fn remove_unreliable_timed_outs(&mut self, dtime: f32, timeout: f32) {
        let mut remove_queue = Vec::new();
        for (seqnum, sp) in self.m_buf.iter_mut() {
            // Reliable ones are not removed by timeout
            if sp.reliable {
                continue;
            }
            sp.time += dtime;
            if sp.time >= timeout {
                remove_queue.push(*seqnum);
            }
        }
        for j in remove_queue {
            self.m_buf.remove(&j);
        }
    }
}
