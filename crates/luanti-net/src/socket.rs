// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
// Rust port of upstream `src/network/socket.{h,cpp}` and `src/network/address.{h,cpp}`.
//
// The upstream code is built around a blocking `UDPSocket` with a receive
// timeout. This port keeps the same surface (`send` / `receive`), but is
// transport-agnostic so the in-memory `LoopbackWire` (and a real UDP socket)
// can drive it. All errors are returned as `Result`.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::net::UdpSocket;
use std::rc::Rc;

/// Errors that the socket layer can produce. Mirrors `SendFailedException`
/// and the -1 return value of `UDPSocket::Receive`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SocketError {
    /// `SendFailedException`: the packet could not be handed to the OS /
    /// wire.
    SendFailed,
    /// `receive` was called on a closed endpoint.
    Closed,
}

impl std::fmt::Display for SocketError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SocketError::SendFailed => write!(f, "send failed"),
            SocketError::Closed => write!(f, "socket closed"),
        }
    }
}

impl std::error::Error for SocketError {}

/// Port of upstream `Address` (network/address.{h,cpp}).
///
/// Supports IPv4 and IPv6 endpoint addresses. Binary serialization follows
/// `Address::serializeString()`: 1 family byte (0 = v4, 1 = v6), then the
/// address bytes and the port as big endian.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Address {
    Ipv4 {
        address: [u8; 4],
        port: u16,
    },
    Ipv6 {
        address: [u16; 8],
        port: u16,
    },
}

impl Address {
    pub const fn empty() -> Self {
        Address::Ipv4 {
            address: [0, 0, 0, 0],
            port: 0,
        }
    }

    pub fn localhost(port: u16) -> Self {
        Address::Ipv4 {
            address: [127, 0, 0, 1],
            port,
        }
    }

    pub fn is_ipv6(&self) -> bool {
        matches!(self, Address::Ipv6 { .. })
    }

    pub fn is_local_address(&self) -> bool {
        match self {
            Address::Ipv4 { address, .. } => address[0] == 127 || address[..2] == [169, 254],
            Address::Ipv6 { address, .. } => {
                let first: u16 = (address[0] << 8) | address[1];
                first & 0xffc0 == 0xfe80
            }
        }
    }

    pub fn get_port(&self) -> u16 {
        match self {
            Address::Ipv4 { port, .. } | Address::Ipv6 { port, .. } => *port,
        }
    }

    pub fn set_port(&mut self, port: u16) {
        match self {
            Address::Ipv4 { port: p, .. } | Address::Ipv6 { port: p, .. } => *p = port,
        }
    }

    /// `Address::serializeString()`
    pub fn serialize_string(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(19);
        match self {
            Address::Ipv4 { address, port } => {
                out.push(0); // family: IPv4
                out.extend_from_slice(address);
                out.extend_from_slice(&port.to_be_bytes());
            }
            Address::Ipv6 { address, port } => {
                out.push(1); // family: IPv6
                for group in address {
                    out.extend_from_slice(&group.to_be_bytes());
                }
                out.extend_from_slice(&port.to_be_bytes());
            }
        }
        out
    }

    /// `Address::parseString()` (binary form). Textual parsing of hostnames
    /// requires a resolver and is intentionally not provided here.
    pub fn parse_string(data: &[u8]) -> Option<Self> {
        match data.first()? {
            0 => {
                if data.len() < 7 {
                    return None;
                }
                Some(Address::Ipv4 {
                    address: [data[1], data[2], data[3], data[4]],
                    port: u16::from_be_bytes([data[5], data[6]]),
                })
            }
            1 => {
                if data.len() < 19 {
                    return None;
                }
                let mut address = [0u16; 8];
                for (i, group) in address.iter_mut().enumerate() {
                    *group = u16::from_be_bytes([data[1 + i * 2], data[2 + i * 2]]);
                }
                Some(Address::Ipv6 {
                    address,
                    port: u16::from_be_bytes([data[17], data[18]]),
                })
            }
            _ => None,
        }
    }
}

impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Address::Ipv4 { address, port } => write!(
                f,
                "{}.{}.{}.{}:{}",
                address[0], address[1], address[2], address[3], port
            ),
            Address::Ipv6 { address, port } => {
                let groups: Vec<String> = address.iter().map(|g| format!("{g:x}")).collect();
                write!(f, "[{}]:{}", groups.join(":"), port)
            }
        }
    }
}

/// Port of upstream `UDPSocket` (`socket.h`): sends and receives datagrams,
/// decoupled from the OS by the [`Transport`] trait.
pub trait Transport {
    /// `UDPSocket::Send` — hand a datagram to `destination`.
    fn send(&mut self, destination: &Address, data: &[u8]) -> Result<(), SocketError>;

    /// `UDPSocket::Receive` — poll for one datagram. Returns `Ok(None)` when
    /// there is no data (upstream returns -1).
    fn receive(&mut self) -> Result<Option<(Address, Vec<u8>)>, SocketError>;
}

/// Real UDP transport backed by a `std::net::UdpSocket` (the `UDPSocket::Bind`
/// path). Receive is non-blocking; callers drive polling.
pub struct UdpTransport {
    socket: UdpSocket,
}

fn to_std(addr: &Address) -> std::net::SocketAddr {
    match addr {
        Address::Ipv4 { address, port } => std::net::SocketAddr::V4(std::net::SocketAddrV4::new(
            std::net::Ipv4Addr::new(address[0], address[1], address[2], address[3]),
            *port,
        )),
        Address::Ipv6 { address, port } => std::net::SocketAddr::V6(std::net::SocketAddrV6::new(
            std::net::Ipv6Addr::new(
                address[0], address[1], address[2], address[3], address[4], address[5],
                address[6], address[7],
            ),
            *port,
            0,
            0,
        )),
    }
}

impl UdpTransport {
    /// `UDPSocket::Create` / `UDPSocket::Bind`
    pub fn bind(addr: Address) -> Result<Self, SocketError> {
        let socket = UdpSocket::bind(to_std(&addr)).map_err(|_| SocketError::SendFailed)?;
        socket.set_nonblocking(true).map_err(|_| SocketError::SendFailed)?;
        Ok(UdpTransport { socket })
    }
}

impl Transport for UdpTransport {
    fn send(&mut self, destination: &Address, data: &[u8]) -> Result<(), SocketError> {
        self.socket
            .send_to(data, to_std(destination))
            .map(|_| ())
            .map_err(|_| SocketError::SendFailed)
    }

    fn receive(&mut self) -> Result<Option<(Address, Vec<u8>)>, SocketError> {
        let mut buf = [0u8; 1500];
        match self.socket.recv_from(&mut buf) {
            Ok((size, sender)) => {
                let address = match sender {
                    std::net::SocketAddr::V4(v4) => Address::Ipv4 {
                        address: v4.ip().octets(),
                        port: v4.port(),
                    },
                    std::net::SocketAddr::V6(v6) => Address::Ipv6 {
                        address: v6.ip().segments(),
                        port: v6.port(),
                    },
                };
                Ok(Some((address, buf[..size].to_vec())))
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(_) => Err(SocketError::SendFailed),
        }
    }
}

struct WireInner {
    endpoints: Vec<(Address, EndpointQueue)>,
    /// Addresses whose incoming packets are silently dropped (loss simulation).
    dropping: Vec<Address>,
    /// Recorded frames when recording is enabled: `(from, to, bytes)`.
    recorder: Vec<(Address, Address, Vec<u8>)>,
}

/// In-memory datagram wire for tests. All endpoints of one wire share a
/// switchboard; `send` delivers immediately to the destination inbox.
/// Shared per-endpoint inbox: sender address -> queued frames.
type EndpointQueue = Rc<RefCell<VecDeque<(Address, Vec<u8>)>>>;

pub struct LoopbackWire {
    inner: Rc<RefCell<WireInner>>,
}

/// One end of a [`LoopbackWire`], implementing [`Transport`].
#[derive(Clone)]
pub struct LoopbackEndpoint {
    wire: Rc<RefCell<WireInner>>,
    pub address: Address,
}

impl LoopbackWire {
    pub fn new() -> Self {
        LoopbackWire {
            inner: Rc::new(RefCell::new(WireInner {
                endpoints: Vec::new(),
                dropping: Vec::new(),
                recorder: Vec::new(),
            })),
        }
    }

    /// Register a new endpoint address on this wire.
    pub fn endpoint(&self, address: Address) -> LoopbackEndpoint {
        let inbox = Rc::new(RefCell::new(VecDeque::new()));
        self.inner
            .borrow_mut()
            .endpoints
            .push((address, inbox.clone()));
        LoopbackEndpoint {
            wire: self.inner.clone(),
            address,
        }
    }

    /// Drop every packet sent *to* `address` (simulated loss).
    pub fn set_drop(&self, address: Address, drop: bool) {
        let mut inner = self.inner.borrow_mut();
        if drop {
            if !inner.dropping.contains(&address) {
                inner.dropping.push(address);
            }
        } else {
            inner.dropping.retain(|a| a != &address);
        }
    }

    /// Recorded frames since last clear: `(from, to, bytes)`.
    pub fn recorded(&self) -> Vec<(Address, Address, Vec<u8>)> {
        self.inner.borrow().recorder.clone()
    }

    /// Clear the frame recording.
    pub fn clear_recorded(&self) {
        self.inner.borrow_mut().recorder.clear();
    }
}

impl Default for LoopbackWire {
    fn default() -> Self {
        Self::new()
    }
}

impl Transport for LoopbackEndpoint {
    fn send(&mut self, destination: &Address, data: &[u8]) -> Result<(), SocketError> {
        let mut inner = self.wire.borrow_mut();
        inner.recorder.push((self.address, *destination, data.to_vec()));
        if inner.dropping.contains(destination) {
            return Ok(()); // silently lost
        }
        let inbox = inner
            .endpoints
            .iter()
            .find(|(a, _)| a == destination)
            .map(|(_, q)| q.clone())
            .ok_or(SocketError::SendFailed)?;
        inbox.borrow_mut().push_back((self.address, data.to_vec()));
        Ok(())
    }

    fn receive(&mut self) -> Result<Option<(Address, Vec<u8>)>, SocketError> {
        let inner = self.wire.borrow();
        let inbox = inner
            .endpoints
            .iter()
            .find(|(a, _)| a == &self.address)
            .map(|(_, q)| q.clone())
            .ok_or(SocketError::Closed)?;
        drop(inner);
        let mut inbox_ref = inbox.borrow_mut();
        Ok(inbox_ref.pop_front())
    }
}
