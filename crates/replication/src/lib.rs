//! Replication GDExtension: `ReplicationApi`, a `MultiplayerAPI` over any `MultiplayerPeer`, with
//! RPCs, server relay and clock sync. Message format and estimators live in `replication_core`.

use std::collections::BTreeMap;
use std::time::Instant;

use godot::classes::multiplayer_api::RpcMode;
use godot::classes::multiplayer_peer::{ConnectionStatus, TransferMode};
use godot::classes::{
    Engine, IMultiplayerApiExtension, MultiplayerApiExtension, MultiplayerPeer, Node, SceneTree,
};
use godot::global::{Error, bytes_to_var, var_to_bytes};
use godot::prelude::*;
use replication_core::{Clock, Msg, PeerId, SERVER_ID, relay_route};

struct ReplicationExtension;

#[gdextension]
unsafe impl ExtensionLibrary for ReplicationExtension {}

/// A [MultiplayerAPI] for any [MultiplayerPeer] (ENet, [code]QuicPeer[/code], WebSocket...), with
/// clock sync. Install it with [method SceneTree.set_multiplayer], for the whole tree or one branch:
/// [codeblock]
/// var api := ReplicationApi.new()
/// get_tree().set_multiplayer(api)
/// api.multiplayer_peer = peer
/// [/codeblock]
/// RPCs work as with [SceneMultiplayer]: [code]@rpc[/code] or [method Node.rpc_config] declare them,
/// [method Node.rpc] / [method Node.rpc_id] send them. The receiver checks the declared mode:
/// an [code]"authority"[/code] RPC from any other peer is dropped. Clients only connect to the server:
/// it relays RPCs between clients (it cannot forge their sender) and tells every client who else is
/// connected, so [signal MultiplayerAPI.peer_connected] fires for other clients too.
///
/// Time sync: peers exchange pings (a burst at connection, then one per second). A client knows its
/// round-trip time to the server and the server's clock ([method get_server_time],
/// [method get_server_tick]); the server knows the round-trip time to each client. Measurements are
/// taken when packets are polled, so they include up to a frame of delay on each side.
///
/// [MultiplayerSpawner] and [MultiplayerSynchronizer] only work with [SceneMultiplayer], not with this API.
#[derive(GodotClass)]
#[class(tool, init, base = MultiplayerApiExtension)]
pub struct ReplicationApi {
    base: Base<MultiplayerApiExtension>,
    peer: Option<Gd<MultiplayerPeer>>,
    /// Absolute path of the branch this API serves, given by `SceneTree::set_multiplayer`.
    root: NodePath,
    /// Connected peers. On a client: the server and the other clients it announced.
    peers: BTreeMap<PeerId, Clock>,
    /// Peer signals received while the peer polls, handled after: (id, connected).
    pending: Vec<(PeerId, bool)>,
    remote_sender: PeerId,
    #[init(val = ConnectionStatus::DISCONNECTED)]
    last_status: ConnectionStatus,
    #[init(val = Instant::now())]
    epoch: Instant,
    synced: bool,
    /// The peer is a client; kept because a closed ENet peer cannot tell its id.
    client: bool,
    /// Ticks per second of [method get_server_tick].
    #[var]
    #[init(val = 60)]
    tick_rate: i32,
}

/// One method's `@rpc` settings, with Godot's defaults.
#[derive(Clone, Copy)]
struct RpcConfig {
    mode: RpcMode,
    call_local: bool,
    transfer: TransferMode,
    channel: i32,
}

#[godot_api]
impl ReplicationApi {
    /// Emitted on a client once its clock offset to the server is known.
    #[signal]
    fn time_synced();

    /// Seconds on the server's clock. On a client, valid once [method is_time_synced] is true.
    #[func]
    fn get_server_time(&self) -> f64 {
        self.server_time_us() / 1e6
    }

    /// [method get_server_time] in ticks of [member tick_rate].
    #[func]
    fn get_server_tick(&self) -> i64 {
        (self.server_time_us() * f64::from(self.tick_rate) / 1e6).floor() as i64
    }

    /// Smoothed round-trip time to [param peer] in milliseconds, -1 if unknown. A client only knows
    /// its time to the server.
    #[func]
    fn get_rtt(&self, #[opt(default = 1)] peer: i32) -> f64 {
        self.peers
            .get(&peer)
            .and_then(Clock::rtt)
            .map_or(-1.0, |us| us / 1e3)
    }

    /// Mean deviation of the round-trip time to [param peer] in milliseconds, -1 if unknown.
    #[func]
    fn get_jitter(&self, #[opt(default = 1)] peer: i32) -> f64 {
        self.peers
            .get(&peer)
            .and_then(Clock::jitter)
            .map_or(-1.0, |us| us / 1e3)
    }

    /// Server clock minus this peer's clock, in seconds (0 on the server).
    #[func]
    fn get_clock_offset(&self) -> f64 {
        self.offset_us() / 1e6
    }

    /// Always true on the server.
    #[func]
    fn is_time_synced(&self) -> bool {
        self.is_server() || self.peers.get(&SERVER_ID).is_some_and(Clock::synced)
    }

    #[func]
    fn _on_peer_connected(&mut self, id: i32) {
        self.pending.push((id, true));
    }

    #[func]
    fn _on_peer_disconnected(&mut self, id: i32) {
        self.pending.push((id, false));
    }
}

impl ReplicationApi {
    fn now_us(&self) -> u64 {
        self.epoch.elapsed().as_micros() as u64
    }

    fn is_server(&self) -> bool {
        self.peer
            .as_ref()
            .is_none_or(|p| p.get_unique_id() == SERVER_ID)
    }

    fn offset_us(&self) -> f64 {
        if self.is_server() {
            return 0.0;
        }
        self.peers
            .get(&SERVER_ID)
            .and_then(Clock::offset)
            .unwrap_or(0.0)
    }

    fn server_time_us(&self) -> f64 {
        self.now_us() as f64 + self.offset_us()
    }

    fn root_node(&self) -> Option<Gd<Node>> {
        if self.root.is_empty() {
            return None;
        }
        let tree = Engine::singleton()
            .get_main_loop()?
            .try_cast::<SceneTree>()
            .ok()?;
        tree.get_root().get_node_or_null(&self.root)
    }

    fn emit(&mut self, signal: &str, args: &[Variant]) {
        self.base_mut().emit_signal(signal, args);
    }

    fn send(
        &mut self,
        target: PeerId,
        transfer: TransferMode,
        channel: i32,
        bytes: &[u8],
    ) -> Error {
        let Some(peer) = self.peer.as_mut() else {
            return Error::ERR_UNCONFIGURED;
        };
        peer.set_target_peer(target);
        peer.set_transfer_mode(transfer);
        peer.set_transfer_channel(channel);
        peer.put_packet(&PackedByteArray::from(bytes))
    }

    fn add_peer(&mut self, id: PeerId) {
        if self.peers.contains_key(&id) {
            return;
        }
        if self.is_server() {
            let others: Vec<PeerId> = self.peers.keys().copied().collect();
            let joined = Msg::PeerAdd(id).encode();
            for other in others {
                self.send(other, TransferMode::RELIABLE, 0, &joined);
                self.send(id, TransferMode::RELIABLE, 0, &Msg::PeerAdd(other).encode());
            }
        }
        self.peers.insert(id, Clock::default());
        self.emit("peer_connected", &[id.to_variant()]);
    }

    fn del_peer(&mut self, id: PeerId) {
        if self.peers.remove(&id).is_none() {
            return;
        }
        if self.is_server() {
            let left = Msg::PeerDel(id).encode();
            for other in self.peers.keys().copied().collect::<Vec<_>>() {
                self.send(other, TransferMode::RELIABLE, 0, &left);
            }
        }
        self.emit("peer_disconnected", &[id.to_variant()]);
    }

    /// Client connection edges, as `SceneMultiplayer` reports them.
    fn track_status(&mut self, status: ConnectionStatus) {
        let last = std::mem::replace(&mut self.last_status, status);
        if last == status || !self.client {
            return;
        }
        match (last, status) {
            (ConnectionStatus::CONNECTING, ConnectionStatus::CONNECTED) => {
                self.emit("connected_to_server", &[]);
            }
            (ConnectionStatus::CONNECTING, ConnectionStatus::DISCONNECTED) => {
                self.emit("connection_failed", &[]);
            }
            (ConnectionStatus::CONNECTED, ConnectionStatus::DISCONNECTED) => {
                self.peers.clear();
                self.synced = false;
                self.emit("server_disconnected", &[]);
            }
            _ => {}
        }
    }

    fn receive(&mut self, from: PeerId, transfer: TransferMode, channel: i32, bytes: &[u8]) {
        let msg = match Msg::decode(bytes) {
            Ok(msg) => msg,
            Err(e) => return godot_warn!("ReplicationApi: dropped a packet from peer {from}: {e}"),
        };
        let server = self.is_server();
        match msg {
            Msg::Rpc { .. } => self.run_rpc(from, bytes),
            Msg::Relay { peer, inner } if server => {
                if !matches!(Msg::decode(inner), Ok(Msg::Rpc { .. })) {
                    return godot_warn!("ReplicationApi: dropped a bad relay from peer {from}");
                }
                let (local, forward) = relay_route(from, peer, self.peers.keys().copied());
                let relayed = Msg::Relay { peer: from, inner }.encode();
                for target in forward {
                    self.send(target, transfer, channel, &relayed);
                }
                if local {
                    self.run_rpc(from, inner);
                }
            }
            Msg::Relay { peer, inner } if from == SERVER_ID => self.run_rpc(peer, inner),
            Msg::Ping { t } => {
                let pong = Msg::Pong {
                    t,
                    remote: self.now_us(),
                }
                .encode();
                self.send(from, TransferMode::UNRELIABLE, 0, &pong);
            }
            Msg::Pong { t, remote } => {
                let now = self.now_us();
                if let Some(clock) = self.peers.get_mut(&from) {
                    clock.pong(t, remote, now);
                }
                if !self.synced && !server && self.is_time_synced() {
                    self.synced = true;
                    self.emit("time_synced", &[]);
                }
            }
            Msg::PeerAdd(id) if !server && from == SERVER_ID && id > SERVER_ID => self.add_peer(id),
            Msg::PeerDel(id) if !server && from == SERVER_ID => self.del_peer(id),
            _ => godot_warn!("ReplicationApi: unexpected message from peer {from}"),
        }
    }

    /// Runs an incoming RPC if the target node exists under the root and its config allows `from`.
    fn run_rpc(&mut self, from: PeerId, bytes: &[u8]) {
        let Ok(Msg::Rpc { path, method, args }) = Msg::decode(bytes) else {
            return godot_warn!("ReplicationApi: dropped a bad RPC from peer {from}");
        };
        let Some(root) = self.root_node() else {
            return;
        };
        let node = root.get_node_or_null(path);
        let Some(node) = node.filter(|n| *n == root || root.is_ancestor_of(n)) else {
            return godot_warn!("ReplicationApi: RPC from peer {from} to unknown node \"{path}\"");
        };
        let methods = rpc_methods(&node);
        let Some((name, config)) = methods.get(usize::from(method)) else {
            return godot_warn!(
                "ReplicationApi: RPC from peer {from} to unknown method {method} of \"{path}\""
            );
        };
        let allowed = match config.mode {
            RpcMode::ANY_PEER => true,
            RpcMode::AUTHORITY => from == node.get_multiplayer_authority(),
            _ => false,
        };
        if !allowed {
            return godot_warn!(
                "ReplicationApi: RPC \"{name}\" on \"{path}\" not allowed from peer {from}"
            );
        }
        let Ok(args) = bytes_to_var(&PackedByteArray::from(args)).try_to::<VarArray>() else {
            return godot_warn!(
                "ReplicationApi: bad arguments for RPC \"{name}\" from peer {from}"
            );
        };
        self.call(node, name, &args, from);
    }

    fn call(&mut self, mut node: Gd<Node>, method: &StringName, args: &VarArray, sender: PeerId) {
        let outer = std::mem::replace(&mut self.remote_sender, sender);
        {
            // Releases our borrow: the handler may send RPCs (re-entering `rpc`).
            let _guard = self.base_mut();
            node.callv(method, args);
        }
        self.remote_sender = outer;
    }
}

/// The node's RPC methods sorted by name (the index is what travels): script `@rpc` first, then
/// `Node.rpc_config` (gdext `#[rpc]`), which overrides it.
// shortcut: rebuilt on every RPC; cache per script/node if it shows up in profiles.
fn rpc_methods(node: &Gd<Node>) -> Vec<(StringName, RpcConfig)> {
    let script = node.get_script();
    let configs = [
        script.map(|s| s.get_rpc_config()),
        Some(node.get_node_rpc_config()),
    ];
    let mut methods = BTreeMap::new();
    for dict in configs
        .into_iter()
        .flatten()
        .filter_map(|c| c.try_to::<VarDictionary>().ok())
    {
        for (name, config) in dict.iter_shared() {
            let (Ok(name), Ok(config)) = (
                name.try_to::<StringName>(),
                config.try_to::<VarDictionary>(),
            ) else {
                continue;
            };
            let int = |key: &str, default: i32| {
                config
                    .get(key)
                    .and_then(|v| v.try_to::<i32>().ok())
                    .unwrap_or(default)
            };
            let parsed = RpcConfig {
                mode: RpcMode::try_from_ord(int("rpc_mode", RpcMode::AUTHORITY.ord()))
                    .unwrap_or(RpcMode::DISABLED),
                call_local: config.get("call_local").is_some_and(|v| v.booleanize()),
                transfer: TransferMode::try_from_ord(int(
                    "transfer_mode",
                    TransferMode::RELIABLE.ord(),
                ))
                .unwrap_or(TransferMode::RELIABLE),
                channel: int("channel", 0),
            };
            methods.insert(name.to_string(), (name, parsed));
        }
    }
    methods.into_values().collect()
}

#[godot_api]
impl IMultiplayerApiExtension for ReplicationApi {
    fn poll(&mut self) -> Error {
        let Some(mut peer) = self.peer.clone() else {
            return Error::OK;
        };
        // A closed peer is not polled (ENet errors), but its status edge is still reported.
        if peer.get_connection_status() != ConnectionStatus::DISCONNECTED {
            let _guard = self.base_mut();
            peer.poll();
        }
        for (id, connected) in std::mem::take(&mut self.pending) {
            if connected {
                self.add_peer(id)
            } else {
                self.del_peer(id)
            }
        }
        let status = peer.get_connection_status();
        if status != ConnectionStatus::DISCONNECTED {
            self.client = !self.is_server();
        }
        self.track_status(status);
        if status == ConnectionStatus::DISCONNECTED {
            return Error::OK;
        }
        // A handler may replace the peer: stop draining the old one.
        while self.peer.as_ref() == Some(&peer) && peer.get_available_packet_count() > 0 {
            let from = peer.get_packet_peer();
            let transfer = peer.get_packet_mode();
            let channel = peer.get_packet_channel();
            let bytes = peer.get_packet();
            self.receive(from, transfer, channel, bytes.as_slice());
        }
        let now = self.now_us();
        let server = self.is_server();
        let pings: Vec<(PeerId, u64)> = self
            .peers
            .iter_mut()
            .filter(|(id, _)| server || **id == SERVER_ID)
            .filter_map(|(&id, clock)| clock.ping(now).map(|t| (id, t)))
            .collect();
        for (id, t) in pings {
            self.send(id, TransferMode::UNRELIABLE, 0, &Msg::Ping { t }.encode());
        }
        Error::OK
    }

    fn set_multiplayer_peer(&mut self, peer: Option<Gd<MultiplayerPeer>>) {
        let this = self.to_gd();
        let handlers = [
            (
                "peer_connected",
                Callable::from_object_method(&this, "_on_peer_connected"),
            ),
            (
                "peer_disconnected",
                Callable::from_object_method(&this, "_on_peer_disconnected"),
            ),
        ];
        if let Some(mut old) = self.peer.take() {
            for (signal, handler) in &handlers {
                if old.is_connected(*signal, handler) {
                    old.disconnect(*signal, handler);
                }
            }
        }
        self.peers.clear();
        self.pending.clear();
        self.synced = false;
        self.last_status = ConnectionStatus::CONNECTING;
        self.client = peer.as_ref().is_some_and(|p| {
            p.get_connection_status() != ConnectionStatus::DISCONNECTED
                && p.get_unique_id() != SERVER_ID
        });
        if let Some(mut new) = peer.clone() {
            for (signal, handler) in &handlers {
                new.connect(*signal, handler);
            }
        }
        self.peer = peer;
    }

    fn get_multiplayer_peer(&mut self) -> Option<Gd<MultiplayerPeer>> {
        self.peer.clone()
    }

    /// 1 without a peer: single player runs as the server.
    fn get_unique_id(&self) -> i32 {
        self.peer.as_ref().map_or(SERVER_ID, |p| p.get_unique_id())
    }

    fn get_peer_ids(&self) -> PackedInt32Array {
        self.peers.keys().copied().collect()
    }

    fn rpc(
        &mut self,
        peer: i32,
        object: Option<Gd<Object>>,
        method: StringName,
        args: VarArray,
    ) -> Error {
        let Some(node) = object.and_then(|o| o.try_cast::<Node>().ok()) else {
            godot_error!("ReplicationApi: RPCs can only be called on nodes");
            return Error::ERR_INVALID_PARAMETER;
        };
        let methods = rpc_methods(&node);
        let Some(index) = methods.iter().position(|(name, _)| *name == method) else {
            godot_error!(
                "ReplicationApi: \"{method}\" of {} is not an RPC (add @rpc)",
                node.get_path()
            );
            return Error::ERR_UNCONFIGURED;
        };
        let config = methods[index].1;
        let me = self.get_unique_id();
        if peer == me {
            if !config.call_local {
                godot_error!("ReplicationApi: RPC \"{method}\" on yourself needs \"call_local\"");
                return Error::ERR_INVALID_PARAMETER;
            }
            self.call(node, &method, &args, me);
            return Error::OK;
        }
        // Without a peer (single player) there is nobody else: only the local call happens.
        if let Some(status) = self.peer.as_ref().map(|p| p.get_connection_status()) {
            if status != ConnectionStatus::CONNECTED {
                godot_error!("ReplicationApi: RPC \"{method}\" needs a connected multiplayer peer");
                return Error::ERR_CONNECTION_ERROR;
            }
            let root = self.root_node();
            let Some(root) = root.filter(|r| *r == node || r.is_ancestor_of(&node)) else {
                godot_error!(
                    "ReplicationApi: {} is outside this multiplayer's branch",
                    node.get_path()
                );
                return Error::ERR_INVALID_PARAMETER;
            };
            let path = root.get_path_to(&node).to_string();
            let args_bytes = var_to_bytes(&args.to_variant());
            let rpc = Msg::Rpc {
                path: &path,
                method: index as u16,
                args: args_bytes.as_slice(),
            }
            .encode();
            let err = if me == SERVER_ID || peer == SERVER_ID {
                self.send(peer, config.transfer, config.channel, &rpc)
            } else {
                // Clients reach other clients through the server.
                let relay = Msg::Relay { peer, inner: &rpc }.encode();
                self.send(SERVER_ID, config.transfer, config.channel, &relay)
            };
            if err != Error::OK {
                return err;
            }
        }
        if config.call_local && (peer == 0 || (peer < 0 && peer != -me)) {
            self.call(node, &method, &args, me);
        }
        Error::OK
    }

    fn get_remote_sender_id(&self) -> i32 {
        self.remote_sender
    }

    /// `SceneTree::set_multiplayer` passes the API's root as (null, NodePath).
    fn object_configuration_add(
        &mut self,
        object: Option<Gd<Object>>,
        configuration: Variant,
    ) -> Error {
        match configuration.try_to::<NodePath>() {
            Ok(root) if object.is_none() => {
                self.root = root;
                Error::OK
            }
            _ => Error::ERR_UNAVAILABLE,
        }
    }

    fn object_configuration_remove(
        &mut self,
        object: Option<Gd<Object>>,
        configuration: Variant,
    ) -> Error {
        match configuration.try_to::<NodePath>() {
            Ok(root) if object.is_none() && root == self.root => {
                self.root = NodePath::default();
                Error::OK
            }
            _ => Error::ERR_UNAVAILABLE,
        }
    }
}
