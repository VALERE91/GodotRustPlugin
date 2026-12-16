//! QUIC transport GDExtension: `QuicPeer`, a `MultiplayerPeer` over `quic_transport_core`.

use std::collections::VecDeque;
use std::net::{SocketAddr, ToSocketAddrs};
use std::time::Duration;

use godot::classes::multiplayer_peer::{ConnectionStatus, TransferMode};
use godot::classes::{IMultiplayerPeerExtension, MultiplayerPeerExtension, ProjectSettings};
use godot::global::Error;
use godot::prelude::*;
use quic_transport_core::{
    self as q, Bytes, ClientVerify, Event, Host, Mode, SendError, ServerTls, Settings, Status,
};

struct QuicPeerExtension;

#[gdextension]
unsafe impl ExtensionLibrary for QuicPeerExtension {}

/// A [MultiplayerPeer] over QUIC (quinn), tuned for games. Use it like [ENetMultiplayerPeer]: assign it
/// to [member MultiplayerAPI.multiplayer_peer] after [method create_server] or [method create_client].
///
/// [constant MultiplayerPeer.TRANSFER_MODE_UNRELIABLE] packets travel as QUIC datagrams;
/// [constant MultiplayerPeer.TRANSFER_MODE_UNRELIABLE_ORDERED] ones too, with older packets dropped;
/// reliable packets use one QUIC stream per channel (0 to 254), so a lost packet only delays its own
/// channel. Network I/O runs on one background thread. All traffic is encrypted (TLS 1.3).
///
/// Certificates: a server without [code]cert_path[/code]/[code]key_path[/code] generates a self-signed
/// certificate for [member self_signed_names]; clients then pin it with
/// [member pinned_certificate_sha256] (see [method get_certificate_sha256]). Otherwise clients check the
/// server against the system's trusted CAs, or [member trusted_ca_path].
#[derive(GodotClass)]
#[class(tool, init, base = MultiplayerPeerExtension)]
pub struct QuicPeer {
    base: Base<MultiplayerPeerExtension>,
    host: Option<Host>,
    incoming: VecDeque<q::Packet>,
    target: i32,
    channel: i32,
    #[init(val = TransferMode::RELIABLE)]
    mode: TransferMode,
    /// A silent connection is closed after this many milliseconds.
    #[export]
    #[init(val = 10_000)]
    idle_timeout_ms: i64,
    /// Interval of keep-alive pings, in milliseconds. Keep it below [member idle_timeout_ms].
    #[export]
    #[init(val = 1_000)]
    keep_alive_ms: i64,
    /// Reliable bytes allowed to queue for one peer. Past it, sending fails with
    /// [constant ERR_OUT_OF_MEMORY] instead of queueing more: the peer is not keeping up.
    #[export]
    #[init(val = 2 << 20)]
    max_reliable_backlog: i64,
    /// Server: host names and IP addresses written in the self-signed certificate.
    #[export]
    #[init(val = PackedStringArray::from(["localhost", "127.0.0.1"].map(GString::from)))]
    self_signed_names: PackedStringArray,
    /// Client: PEM file of the CA that signed the server certificate, instead of the system's CAs.
    #[export(file = "*.pem,*.crt")]
    trusted_ca_path: GString,
    /// Client: accept only a server certificate with this SHA-256 (hex, colons allowed), whatever its
    /// name or issuer. Fits a self-signed server.
    #[export]
    pinned_certificate_sha256: GString,
    /// Client: accept any server certificate. [b]Development only[/b]: anyone on the path can read
    /// and change the traffic.
    #[export]
    insecure_skip_verify: bool,
    refuse_new_connections: bool,
}

#[godot_api]
impl QuicPeer {
    /// Listens on [param port]. [param bind_address] [code]"*"[/code] means every IPv4 interface.
    /// Without [param cert_path] and [param key_path] (PEM), a self-signed certificate is generated.
    #[func]
    fn create_server(
        &mut self,
        port: i32,
        #[opt(default = "*")] bind_address: GString,
        #[opt(default = "")] cert_path: GString,
        #[opt(default = "")] key_path: GString,
    ) -> Error {
        if self.host.is_some() {
            godot_error!("QuicPeer: already active, call close() first");
            return Error::ERR_ALREADY_IN_USE;
        }
        let Ok(port) = u16::try_from(port) else {
            godot_error!("QuicPeer: invalid port {port}");
            return Error::ERR_INVALID_PARAMETER;
        };
        let bind = bind_address.to_string();
        let ip = if bind == "*" { "0.0.0.0" } else { &bind };
        let Ok(ip) = ip.parse::<std::net::IpAddr>() else {
            godot_error!("QuicPeer: bind_address must be \"*\" or an IP address, got \"{bind}\"");
            return Error::ERR_INVALID_PARAMETER;
        };
        let path = |p: &GString| {
            (!p.is_empty()).then(|| {
                ProjectSettings::singleton()
                    .globalize_path(p)
                    .to_string()
                    .into()
            })
        };
        let tls = ServerTls {
            cert_pem: path(&cert_path),
            key_pem: path(&key_path),
            self_signed_names: self
                .self_signed_names
                .as_slice()
                .iter()
                .map(GString::to_string)
                .collect(),
        };
        self.start(
            Host::server(SocketAddr::new(ip, port), &tls, &self.settings()),
            Error::ERR_CANT_CREATE,
        )
    }

    /// Connects to the server at [param address] (host name or IP) and [param port].
    #[func]
    fn create_client(&mut self, address: GString, port: i32) -> Error {
        if self.host.is_some() {
            godot_error!("QuicPeer: already active, call close() first");
            return Error::ERR_ALREADY_IN_USE;
        }
        let Ok(port) = u16::try_from(port) else {
            godot_error!("QuicPeer: invalid port {port}");
            return Error::ERR_INVALID_PARAMETER;
        };
        let name = address.to_string();
        // shortcut: prefers IPv4 because create_server("*") binds IPv4 only; add dual-stack for IPv6-only networks.
        let addrs: Vec<SocketAddr> = match (name.as_str(), port).to_socket_addrs() {
            Ok(a) => a.collect(),
            Err(e) => {
                godot_error!("QuicPeer: cannot resolve \"{name}\": {e}");
                return Error::ERR_CANT_RESOLVE;
            }
        };
        let Some(addr) = addrs
            .iter()
            .find(|a| a.is_ipv4())
            .or(addrs.first())
            .copied()
        else {
            godot_error!("QuicPeer: \"{name}\" has no address");
            return Error::ERR_CANT_RESOLVE;
        };
        let verify = match self.verify() {
            Ok(v) => v,
            Err(e) => {
                godot_error!("QuicPeer: {e}");
                return Error::ERR_INVALID_PARAMETER;
            }
        };
        self.start(
            Host::client(addr, &name, &verify, &self.settings()),
            Error::ERR_CANT_CONNECT,
        )
    }

    /// Server: SHA-256 of its certificate as hex, for clients' [member pinned_certificate_sha256].
    /// Empty on a client or before [method create_server].
    #[func]
    fn get_certificate_sha256(&self) -> GString {
        self.host
            .as_ref()
            .and_then(Host::certificate_sha256)
            .map_or_else(GString::new, |d| GString::from(&q::to_hex(&d)))
    }

    /// Smoothed round-trip time to [param peer] in milliseconds, or -1 for an unknown peer.
    #[func]
    fn get_peer_rtt(&self, peer: i32) -> f64 {
        self.host
            .as_ref()
            .and_then(|h| h.stats(peer))
            .map_or(-1.0, |s| s.rtt.as_secs_f64() * 1000.0)
    }

    /// Transport statistics for [param peer]: [code]rtt_ms[/code], [code]cwnd[/code],
    /// [code]sent_packets[/code], [code]lost_packets[/code], [code]congestion_events[/code],
    /// [code]mtu[/code] and [code]reliable_backlog[/code] (bytes). Empty for an unknown peer.
    #[func]
    fn get_peer_stats(&self, peer: i32) -> VarDictionary {
        let Some(s) = self.host.as_ref().and_then(|h| h.stats(peer)) else {
            return VarDictionary::new();
        };
        vdict! {
            "rtt_ms" => s.rtt.as_secs_f64() * 1000.0,
            "cwnd" => s.cwnd as i64,
            "sent_packets" => s.sent_packets as i64,
            "lost_packets" => s.lost_packets as i64,
            "congestion_events" => s.congestion_events as i64,
            "mtu" => s.mtu as i64,
            "reliable_backlog" => s.reliable_backlog as i64,
        }
    }
}

impl QuicPeer {
    fn settings(&self) -> Settings {
        let ms = |v: i64| Duration::from_millis(v.max(1).unsigned_abs());
        Settings {
            idle_timeout: ms(self.idle_timeout_ms),
            keep_alive: ms(self.keep_alive_ms),
            max_reliable_backlog: usize::try_from(self.max_reliable_backlog).unwrap_or(0),
            ..Settings::default()
        }
    }

    fn verify(&self) -> Result<ClientVerify, String> {
        if self.insecure_skip_verify {
            godot_warn!("QuicPeer: insecure_skip_verify is on, the server is not authenticated");
            return Ok(ClientVerify::Insecure);
        }
        if !self.pinned_certificate_sha256.is_empty() {
            let pin = self.pinned_certificate_sha256.to_string();
            return q::parse_sha256_hex(&pin)
                .map(ClientVerify::Pinned)
                .ok_or_else(|| {
                    format!("pinned_certificate_sha256 is not 64 hex digits: \"{pin}\"")
                });
        }
        if !self.trusted_ca_path.is_empty() {
            let path = ProjectSettings::singleton()
                .globalize_path(&self.trusted_ca_path)
                .to_string();
            return Ok(ClientVerify::Ca(path.into()));
        }
        Ok(ClientVerify::System)
    }

    fn start(&mut self, host: Result<Host, q::Error>, error: Error) -> Error {
        match host {
            Ok(host) => {
                host.set_refuse_new_connections(self.refuse_new_connections);
                self.host = Some(host);
                Error::OK
            }
            Err(e) => {
                godot_error!("QuicPeer: {e}");
                error
            }
        }
    }

    fn front(&self) -> Option<&q::Packet> {
        self.incoming.front()
    }
}

fn to_mode(m: TransferMode) -> Mode {
    match m {
        TransferMode::UNRELIABLE => Mode::Unreliable,
        TransferMode::UNRELIABLE_ORDERED => Mode::UnreliableOrdered,
        _ => Mode::Reliable,
    }
}

fn from_mode(m: Mode) -> TransferMode {
    match m {
        Mode::Unreliable => TransferMode::UNRELIABLE,
        Mode::UnreliableOrdered => TransferMode::UNRELIABLE_ORDERED,
        Mode::Reliable => TransferMode::RELIABLE,
    }
}

#[godot_api]
impl IMultiplayerPeerExtension for QuicPeer {
    fn get_available_packet_count(&self) -> i32 {
        i32::try_from(self.incoming.len()).unwrap_or(i32::MAX)
    }

    fn get_max_packet_size(&self) -> i32 {
        q::wire::MAX_FRAME as i32
    }

    fn get_packet_script(&mut self) -> PackedByteArray {
        self.incoming
            .pop_front()
            .map(|p| PackedByteArray::from(&p.data[..]))
            .unwrap_or_default()
    }

    fn put_packet_script(&mut self, buffer: PackedByteArray) -> Error {
        let Some(host) = self.host.as_mut() else {
            return Error::ERR_UNCONFIGURED;
        };
        let Ok(channel) = u8::try_from(self.channel) else {
            return Error::ERR_INVALID_PARAMETER;
        };
        match host.send(
            self.target,
            channel,
            to_mode(self.mode),
            Bytes::copy_from_slice(buffer.as_slice()),
        ) {
            Ok(()) => Error::OK,
            Err(SendError::NotConnected) => Error::ERR_CONNECTION_ERROR,
            Err(SendError::Overflow) => Error::ERR_OUT_OF_MEMORY,
            Err(SendError::UnknownPeer | SendError::BadChannel | SendError::TooLarge) => {
                Error::ERR_INVALID_PARAMETER
            }
        }
    }

    fn get_packet_channel(&self) -> i32 {
        self.front().map_or(0, |p| i32::from(p.channel))
    }

    fn get_packet_mode(&self) -> TransferMode {
        self.front()
            .map_or(TransferMode::RELIABLE, |p| from_mode(p.mode))
    }

    fn set_transfer_channel(&mut self, channel: i32) {
        self.channel = channel;
    }

    fn get_transfer_channel(&self) -> i32 {
        self.channel
    }

    fn set_transfer_mode(&mut self, mode: TransferMode) {
        self.mode = mode;
    }

    fn get_transfer_mode(&self) -> TransferMode {
        self.mode
    }

    fn set_target_peer(&mut self, peer: i32) {
        self.target = peer;
    }

    fn get_packet_peer(&self) -> i32 {
        self.front().map_or(0, |p| p.from)
    }

    fn is_server(&self) -> bool {
        self.host.as_ref().is_some_and(Host::is_server)
    }

    fn poll(&mut self) {
        let Some(host) = self.host.as_mut() else {
            return;
        };
        let mut signals = Vec::new();
        while let Some(event) = host.next_event() {
            match event {
                Event::Packet(p) => self.incoming.push_back(p),
                Event::Connected(id) => signals.push(("peer_connected", id)),
                Event::Disconnected(id) => signals.push(("peer_disconnected", id)),
                Event::ConnectionFailed(reason) => {
                    godot_warn!("QuicPeer: connection failed: {reason}")
                }
            }
        }
        for (signal, id) in signals {
            // base_mut() releases our bind, so handlers may call back into this peer.
            self.base_mut().emit_signal(signal, &[id.to_variant()]);
        }
    }

    fn close(&mut self) {
        self.host = None;
        self.incoming.clear();
    }

    fn disconnect_peer(&mut self, peer: i32, force: bool) {
        if let Some(host) = self.host.as_mut() {
            host.disconnect(peer, force);
        }
    }

    fn get_unique_id(&self) -> i32 {
        self.host.as_ref().map_or(0, Host::local_id)
    }

    fn set_refuse_new_connections(&mut self, enable: bool) {
        self.refuse_new_connections = enable;
        if let Some(host) = &self.host {
            host.set_refuse_new_connections(enable);
        }
    }

    fn is_refusing_new_connections(&self) -> bool {
        self.refuse_new_connections
    }

    fn is_server_relay_supported(&self) -> bool {
        true
    }

    fn get_connection_status(&self) -> ConnectionStatus {
        match self.host.as_ref().map(Host::status) {
            Some(Status::Connected) => ConnectionStatus::CONNECTED,
            Some(Status::Connecting) => ConnectionStatus::CONNECTING,
            Some(Status::Disconnected) | None => ConnectionStatus::DISCONNECTED,
        }
    }
}
