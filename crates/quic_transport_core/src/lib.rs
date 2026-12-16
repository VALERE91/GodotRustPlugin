//! QUIC game transport over quinn, engine-agnostic.
//!
//! A [`Host`] is a server or a client. Its I/O runs on one dedicated thread (a current-thread tokio
//! runtime); the game thread calls [`Host::send`] (never blocks) and drains [`Host::next_event`].
//!
//! Mapping, following "QUIC vs GNS: CPU and memory in an engine" (tbl-guide):
//! - `Unreliable` -> a datagram; `UnreliableOrdered` -> a datagram with a per-channel sequence, older
//!   ones dropped on receive. Datagrams that do not fit the path go on the channel's stream instead.
//! - `Reliable` on channel c -> one uni stream per direction and channel, so a loss stalls only its own
//!   channel, and a writer task per stream, so waiting for one stream's credit stalls no other.
//! - Server is peer 1. A client picks its own random id (as Godot's ENet peer does) and sends it in a
//!   hello on the control stream; the server refuses ids in use.

mod config;
mod host;
pub mod wire;

pub use bytes::Bytes;
pub use config::{
    ALPN, ClientVerify, ServerTls, Settings, parse_sha256_hex, sha256, to_hex, udp_socket,
};
pub use host::{Host, PeerStats};

pub type PeerId = i32;
pub const SERVER_ID: PeerId = 1;

/// Same values as Godot's `MultiplayerPeer.TransferMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Mode {
    Unreliable = 0,
    UnreliableOrdered = 1,
    Reliable = 2,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    pub from: PeerId,
    pub channel: u8,
    pub mode: Mode,
    pub data: Bytes,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Connected(PeerId),
    Disconnected(PeerId),
    /// Client only: the connection or its handshake failed before `Connected`.
    ConnectionFailed(String),
    Packet(Packet),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Connected,
    Disconnected,
}

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Tls(String),
    Config(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "io: {e}"),
            Self::Tls(e) => write!(f, "tls: {e}"),
            Self::Config(e) => write!(f, "config: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    NotConnected,
    UnknownPeer,
    BadChannel,
    TooLarge,
    /// The peer's reliable backlog is full: it is not draining. Nothing was queued.
    Overflow,
}
