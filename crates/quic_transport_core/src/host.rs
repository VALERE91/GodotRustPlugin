use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use quinn::{Connection, Endpoint, RecvStream, SendDatagramError, VarInt};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot};

use crate::config::{self, ClientVerify, ServerTls, Settings};
use crate::wire::{self, CONTROL, FRAME_HEADER, MAX_CHANNEL, VERSION};
use crate::{Error, Event, Mode, Packet, PeerId, SERVER_ID, SendError, Status};

/// I/O thread -> game thread. Bounded: when the game stops polling, datagrams are dropped and stream
/// readers wait (which back-pressures the sender through QUIC flow control).
const EVENT_QUEUE: usize = 8192;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long `close` waits for CONNECTION_CLOSE frames to leave.
const CLOSE_LINGER: Duration = Duration::from_millis(100);

// Application close codes.
const CLOSE_NORMAL: u32 = 0;
const CLOSE_PROTOCOL: u32 = 1;
const CLOSE_ID_REFUSED: u32 = 2;

enum IoEvent {
    Connected {
        id: PeerId,
        conn: Connection,
    },
    Disconnected(PeerId),
    Failed(String),
    /// `seq` is set for `UnreliableOrdered` datagrams.
    Packet {
        packet: Packet,
        seq: Option<u16>,
    },
}

struct Frame {
    mode: Mode,
    data: Bytes,
}

struct Peer {
    conn: Connection,
    writers: HashMap<u8, mpsc::UnboundedSender<Frame>>,
    /// Reliable bytes queued and not yet written to quinn.
    backlog: Arc<AtomicUsize>,
    send_seq: HashMap<u8, u16>,
    recv_seq: HashMap<u8, u16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerStats {
    pub rtt: Duration,
    pub cwnd: u64,
    pub sent_packets: u64,
    pub lost_packets: u64,
    pub congestion_events: u64,
    pub mtu: u16,
    pub reliable_backlog: usize,
}

pub struct Host {
    rt: Handle,
    endpoint: Endpoint,
    events: mpsc::Receiver<IoEvent>,
    peers: BTreeMap<PeerId, Peer>,
    local_id: PeerId,
    server: bool,
    status: Status,
    max_reliable_backlog: usize,
    refuse: Arc<AtomicBool>,
    certificate_sha256: Option<[u8; 32]>,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Host {
    /// Listens on `bind`. Connections are accepted on the I/O thread; poll for `Connected` events.
    pub fn server(bind: SocketAddr, tls: &ServerTls, settings: &Settings) -> Result<Self, Error> {
        let (server_config, leaf) = config::server_config(tls, settings)?;
        let socket = config::udp_socket(bind, settings.socket_buffer)?;
        let rt = runtime()?;
        let endpoint = {
            let _guard = rt.enter();
            Endpoint::new(
                quinn::EndpointConfig::default(),
                Some(server_config),
                socket,
                Arc::new(quinn::TokioRuntime),
            )?
        };
        let (tx, rx) = mpsc::channel(EVENT_QUEUE);
        let refuse = Arc::new(AtomicBool::new(false));
        rt.spawn(accept_loop(endpoint.clone(), tx, refuse.clone()));
        let mut host = Self::start(rt, endpoint, rx, SERVER_ID, true, settings, refuse)?;
        host.status = Status::Connected;
        host.certificate_sha256 = Some(config::sha256(&leaf));
        Ok(host)
    }

    /// Connects to `addr`, checking the certificate against `server_name` as `verify` says.
    pub fn client(
        addr: SocketAddr,
        server_name: &str,
        verify: &ClientVerify,
        settings: &Settings,
    ) -> Result<Self, Error> {
        let client_config = config::client_config(verify, settings)?;
        let any: SocketAddr = if addr.is_ipv4() {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        } else {
            (Ipv6Addr::UNSPECIFIED, 0).into()
        };
        let socket = config::udp_socket(any, settings.socket_buffer)?;
        let rt = runtime()?;
        let (endpoint, connecting) = {
            let _guard = rt.enter();
            let endpoint = Endpoint::new(
                quinn::EndpointConfig::default(),
                None,
                socket,
                Arc::new(quinn::TokioRuntime),
            )?;
            let connecting = endpoint
                .connect_with(client_config, addr, server_name)
                .map_err(|e| Error::Config(e.to_string()))?;
            (endpoint, connecting)
        };
        let id = random_id();
        let (tx, rx) = mpsc::channel(EVENT_QUEUE);
        rt.spawn(client_task(connecting, id, tx));
        Self::start(rt, endpoint, rx, id, false, settings, Arc::default())
    }

    fn start(
        rt: tokio::runtime::Runtime,
        endpoint: Endpoint,
        events: mpsc::Receiver<IoEvent>,
        local_id: PeerId,
        server: bool,
        settings: &Settings,
        refuse: Arc<AtomicBool>,
    ) -> Result<Self, Error> {
        let handle = rt.handle().clone();
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let ep = endpoint.clone();
        let thread = std::thread::Builder::new()
            .name("quic-io".into())
            .spawn(move || {
                rt.block_on(async move {
                    let _ = stop_rx.await;
                    ep.close(VarInt::from_u32(CLOSE_NORMAL), b"closed");
                    let _ = tokio::time::timeout(CLOSE_LINGER, ep.wait_idle()).await;
                });
            })?;
        Ok(Self {
            rt: handle,
            endpoint,
            events,
            peers: BTreeMap::new(),
            local_id,
            server,
            status: Status::Connecting,
            max_reliable_backlog: settings.max_reliable_backlog,
            refuse,
            certificate_sha256: None,
            shutdown: Some(stop_tx),
            thread: Some(thread),
        })
    }

    pub fn is_server(&self) -> bool {
        self.server
    }

    pub fn local_id(&self) -> PeerId {
        self.local_id
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.endpoint.local_addr()
    }

    /// SHA-256 of the server's leaf certificate, for clients to pin. `None` on a client.
    pub fn certificate_sha256(&self) -> Option<[u8; 32]> {
        self.certificate_sha256
    }

    pub fn set_refuse_new_connections(&self, refuse: bool) {
        self.refuse.store(refuse, Relaxed);
    }

    pub fn is_refusing_new_connections(&self) -> bool {
        self.refuse.load(Relaxed)
    }

    pub fn peer_ids(&self) -> impl Iterator<Item = PeerId> + '_ {
        self.peers.keys().copied()
    }

    pub fn stats(&self, id: PeerId) -> Option<PeerStats> {
        let peer = self.peers.get(&id)?;
        let path = peer.conn.stats().path;
        Some(PeerStats {
            rtt: peer.conn.rtt(),
            cwnd: path.cwnd,
            sent_packets: path.sent_packets,
            lost_packets: path.lost_packets,
            congestion_events: path.congestion_events,
            mtu: path.current_mtu,
            reliable_backlog: peer.backlog.load(Relaxed),
        })
    }

    /// Closes the connection to `id`. With `force`, it is forgotten now and no `Disconnected` follows.
    pub fn disconnect(&mut self, id: PeerId, force: bool) {
        if let Some(peer) = self.peers.get(&id) {
            peer.conn
                .close(VarInt::from_u32(CLOSE_NORMAL), b"disconnected");
        }
        if force {
            self.peers.remove(&id);
        }
    }

    /// Next event, or `None` when there is nothing more for now.
    pub fn next_event(&mut self) -> Option<Event> {
        loop {
            match self.events.try_recv().ok()? {
                IoEvent::Connected { id, conn } => {
                    self.peers.insert(
                        id,
                        Peer {
                            conn,
                            writers: HashMap::new(),
                            backlog: Arc::default(),
                            send_seq: HashMap::new(),
                            recv_seq: HashMap::new(),
                        },
                    );
                    if !self.server {
                        self.status = Status::Connected;
                    }
                    return Some(Event::Connected(id));
                }
                IoEvent::Disconnected(id) => {
                    if !self.server {
                        self.status = Status::Disconnected;
                    }
                    // Already gone after a forced disconnect: nothing to report.
                    if self.peers.remove(&id).is_some() {
                        return Some(Event::Disconnected(id));
                    }
                }
                IoEvent::Failed(reason) => {
                    self.status = Status::Disconnected;
                    return Some(Event::ConnectionFailed(reason));
                }
                IoEvent::Packet { packet, seq } => {
                    let Some(peer) = self.peers.get_mut(&packet.from) else {
                        continue;
                    };
                    if let Some(seq) = seq {
                        let last = peer
                            .recv_seq
                            .entry(packet.channel)
                            .or_insert(seq.wrapping_sub(1));
                        if !wire::seq_newer(seq, *last) {
                            continue;
                        }
                        *last = seq;
                    }
                    return Some(Event::Packet(packet));
                }
            }
        }
    }

    /// Queues `data` for `target`: 0 = every peer, negative = every peer but `-target`. A client always
    /// sends to the server. Never blocks.
    pub fn send(
        &mut self,
        target: PeerId,
        channel: u8,
        mode: Mode,
        data: Bytes,
    ) -> Result<(), SendError> {
        if channel > MAX_CHANNEL {
            return Err(SendError::BadChannel);
        }
        if data.len() > wire::MAX_FRAME {
            return Err(SendError::TooLarge);
        }
        if self.status != Status::Connected {
            return Err(SendError::NotConnected);
        }
        let (rt, max) = (&self.rt, self.max_reliable_backlog);
        if !self.server || target > 0 {
            let id = if self.server { target } else { SERVER_ID };
            let peer = self.peers.get_mut(&id).ok_or(SendError::UnknownPeer)?;
            return send_to(rt, max, peer, channel, mode, data);
        }
        let mut result = Ok(());
        for (_, peer) in self
            .peers
            .iter_mut()
            .filter(|(id, _)| target == 0 || **id != -target)
        {
            if let Err(e) = send_to(rt, max, peer, channel, mode, data.clone()) {
                result = Err(e);
            }
        }
        result
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if let Some(stop) = self.shutdown.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn runtime() -> Result<tokio::runtime::Runtime, Error> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

/// Random id in 2..=i32::MAX without a rand dependency: std's per-instance random hasher keys.
fn random_id() -> PeerId {
    let h = RandomState::new().hash_one(std::time::SystemTime::now());
    i32::try_from(h >> 33).unwrap_or(i32::MAX).max(2)
}

fn send_to(
    rt: &Handle,
    max_backlog: usize,
    peer: &mut Peer,
    channel: u8,
    mode: Mode,
    data: Bytes,
) -> Result<(), SendError> {
    if mode != Mode::Reliable {
        let seq = if mode == Mode::UnreliableOrdered {
            let s = peer.send_seq.entry(channel).or_insert(0);
            *s = s.wrapping_add(1);
            *s
        } else {
            0
        };
        let fits = peer
            .conn
            .max_datagram_size()
            .is_some_and(|max| wire::datagram_header_len(mode) + data.len() <= max);
        if fits {
            match peer
                .conn
                .send_datagram(wire::encode_datagram(mode, channel, seq, &data))
            {
                Ok(()) => return Ok(()),
                Err(SendDatagramError::ConnectionLost(_)) => return Err(SendError::NotConnected),
                // Path MTU shrank, or datagrams got disabled: fall back to the stream below.
                Err(_) => {}
            }
        }
        // shortcut: an oversized unreliable packet goes on the channel's reliable stream (no fragmentation
        // of datagrams), keeping its mode; fine for rare large packets, upgrade if a game sends many.
    }
    let size = data.len() + FRAME_HEADER;
    if peer.backlog.load(Relaxed) + size > max_backlog {
        return Err(SendError::Overflow);
    }
    let writer = peer.writers.entry(channel).or_insert_with(|| {
        let (tx, rx) = mpsc::unbounded_channel();
        rt.spawn(write_stream(
            peer.conn.clone(),
            channel,
            rx,
            peer.backlog.clone(),
        ));
        tx
    });
    peer.backlog.fetch_add(size, Relaxed);
    writer
        .send(Frame { mode, data })
        .map_err(|_| SendError::NotConnected)
}

async fn write_stream(
    conn: Connection,
    channel: u8,
    mut frames: mpsc::UnboundedReceiver<Frame>,
    backlog: Arc<AtomicUsize>,
) {
    let Ok(mut stream) = conn.open_uni().await else {
        return;
    };
    if stream.write_all(&[channel]).await.is_err() {
        return;
    }
    while let Some(f) = frames.recv().await {
        let ok = stream
            .write_all(&wire::frame_header(f.mode, f.data.len()))
            .await
            .is_ok()
            && stream.write_all(&f.data).await.is_ok();
        backlog.fetch_sub(f.data.len() + FRAME_HEADER, Relaxed);
        if !ok {
            return;
        }
    }
}

async fn accept_loop(endpoint: Endpoint, tx: mpsc::Sender<IoEvent>, refuse: Arc<AtomicBool>) {
    let ids = Arc::new(Mutex::new(HashSet::new()));
    while let Some(incoming) = endpoint.accept().await {
        if refuse.load(Relaxed) {
            incoming.refuse();
            continue;
        }
        tokio::spawn(serve_client(incoming, tx.clone(), ids.clone()));
    }
}

async fn serve_client(
    incoming: quinn::Incoming,
    tx: mpsc::Sender<IoEvent>,
    ids: Arc<Mutex<HashSet<PeerId>>>,
) {
    let Ok(conn) = incoming.await else { return };
    let id = match tokio::time::timeout(HANDSHAKE_TIMEOUT, server_handshake(&conn)).await {
        Ok(Ok(id)) => id,
        _ => {
            conn.close(VarInt::from_u32(CLOSE_PROTOCOL), b"handshake failed");
            return;
        }
    };
    if id <= SERVER_ID
        || !ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id)
    {
        conn.close(VarInt::from_u32(CLOSE_ID_REFUSED), b"peer id refused");
        return;
    }
    // Answer only once the id is reserved: the client is connected when it reads this.
    let answered = async {
        let mut s = conn.open_uni().await.ok()?;
        s.write_all(&[CONTROL, VERSION]).await.ok()
    };
    if answered.await.is_some()
        && tx
            .send(IoEvent::Connected {
                id,
                conn: conn.clone(),
            })
            .await
            .is_ok()
    {
        run_peer(&conn, id, &tx).await;
        let _ = tx.send(IoEvent::Disconnected(id)).await;
    } else {
        conn.close(VarInt::from_u32(CLOSE_PROTOCOL), b"handshake failed");
    }
    ids.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&id);
}

async fn server_handshake(
    conn: &Connection,
) -> Result<PeerId, Box<dyn std::error::Error + Send + Sync>> {
    let mut hello = [0u8; 6];
    conn.accept_uni().await?.read_exact(&mut hello).await?;
    if hello[0] != CONTROL {
        return Err(wire::WireError::BadChannel(hello[0]).into());
    }
    Ok(wire::decode_hello([
        hello[1], hello[2], hello[3], hello[4], hello[5],
    ])?)
}

async fn client_task(connecting: quinn::Connecting, id: PeerId, tx: mpsc::Sender<IoEvent>) {
    let conn = match connecting.await {
        Ok(conn) => conn,
        Err(e) => {
            let _ = tx.send(IoEvent::Failed(e.to_string())).await;
            return;
        }
    };
    let handshake = async {
        let mut s = conn.open_uni().await?;
        s.write_all(&wire::encode_hello(id)).await?;
        let mut answer = [0u8; 2];
        conn.accept_uni().await?.read_exact(&mut answer).await?;
        if answer != [CONTROL, VERSION] {
            return Err(Box::<dyn std::error::Error + Send + Sync>::from(
                "bad server answer",
            ));
        }
        Ok(())
    };
    match tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake).await {
        Ok(Ok(())) => {}
        failed => {
            let reason = match (failed, conn.close_reason()) {
                (_, Some(closed)) => closed.to_string(),
                (Ok(Err(e)), None) => e.to_string(),
                (_, None) => "handshake timed out".into(),
            };
            conn.close(VarInt::from_u32(CLOSE_PROTOCOL), b"handshake failed");
            let _ = tx.send(IoEvent::Failed(reason)).await;
            return;
        }
    }
    if tx
        .send(IoEvent::Connected {
            id: SERVER_ID,
            conn: conn.clone(),
        })
        .await
        .is_ok()
    {
        run_peer(&conn, SERVER_ID, &tx).await;
        let _ = tx.send(IoEvent::Disconnected(SERVER_ID)).await;
    }
}

/// Reads datagrams and incoming streams until the connection closes.
async fn run_peer(conn: &Connection, id: PeerId, tx: &mpsc::Sender<IoEvent>) {
    let datagrams = async {
        while let Ok(d) = conn.read_datagram().await {
            // Undecodable datagrams are dropped: datagrams carry no state a later one depends on.
            if let Ok((mode, channel, seq, data)) = wire::decode_datagram(d) {
                let seq = (mode == Mode::UnreliableOrdered).then_some(seq);
                // Full queue: the game is not polling; drop rather than stall the I/O thread.
                let _ = tx.try_send(IoEvent::Packet {
                    packet: Packet {
                        from: id,
                        channel,
                        mode,
                        data,
                    },
                    seq,
                });
            }
        }
    };
    let streams = async {
        while let Ok(stream) = conn.accept_uni().await {
            tokio::spawn(read_stream(stream, conn.clone(), id, tx.clone()));
        }
    };
    tokio::join!(datagrams, streams);
}

async fn read_stream(
    mut stream: RecvStream,
    conn: Connection,
    id: PeerId,
    tx: mpsc::Sender<IoEvent>,
) {
    let protocol_error = |why: String| conn.close(VarInt::from_u32(CLOSE_PROTOCOL), why.as_bytes());
    let mut channel = [0u8];
    if stream.read_exact(&mut channel).await.is_err() {
        return;
    }
    let channel = channel[0];
    if channel > MAX_CHANNEL {
        return protocol_error(wire::WireError::BadChannel(channel).to_string());
    }
    loop {
        let mut header = [0u8; FRAME_HEADER];
        if stream.read_exact(&mut header).await.is_err() {
            return; // finished or reset
        }
        let (mode, len) = match wire::decode_frame_header(header) {
            Ok(h) => h,
            Err(e) => return protocol_error(e.to_string()),
        };
        // Grows with the bytes actually received, so a lying length header allocates nothing up front.
        let mut data = BytesMut::new();
        while data.len() < len {
            match stream.read_chunk(len - data.len(), true).await {
                Ok(Some(chunk)) => data.extend_from_slice(&chunk.bytes),
                _ => return protocol_error("stream ended inside a frame".into()),
            }
        }
        let packet = Packet {
            from: id,
            channel,
            mode,
            data: data.freeze(),
        };
        if tx
            .send(IoEvent::Packet { packet, seq: None })
            .await
            .is_err()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A raw quinn client that speaks the protocol badly: the server closes it, never panics.
    fn raw_client(server: &Host, send: Vec<Vec<u8>>) -> quinn::ConnectionError {
        let rt = runtime().unwrap();
        let addr = server.local_addr().unwrap();
        rt.block_on(async move {
            let cfg = config::client_config(&ClientVerify::Insecure, &Settings::default()).unwrap();
            let ep = Endpoint::client((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
            let conn = ep
                .connect_with(cfg, addr, "localhost")
                .unwrap()
                .await
                .unwrap();
            for bytes in send {
                let mut s = conn.open_uni().await.unwrap();
                s.write_all(&bytes).await.unwrap();
                s.finish().unwrap();
            }
            tokio::time::timeout(Duration::from_secs(5), conn.closed())
                .await
                .unwrap()
        })
    }

    fn server() -> Host {
        let tls = ServerTls {
            self_signed_names: vec!["localhost".into()],
            ..Default::default()
        };
        Host::server((Ipv4Addr::LOCALHOST, 0).into(), &tls, &Settings::default()).unwrap()
    }

    fn drain(h: &mut Host) -> Vec<Event> {
        std::thread::sleep(Duration::from_millis(50));
        std::iter::from_fn(|| h.next_event()).collect()
    }

    fn closed_with(err: &quinn::ConnectionError, code: u32) -> bool {
        matches!(err, quinn::ConnectionError::ApplicationClosed(c) if c.error_code == VarInt::from_u32(code))
    }

    #[test]
    fn bad_hello_and_reserved_ids_are_refused() {
        let mut s = server();
        let err = raw_client(&s, vec![vec![CONTROL, 99, 5, 0, 0, 0]]);
        assert!(closed_with(&err, CLOSE_PROTOCOL), "{err}");
        let err = raw_client(&s, vec![wire::encode_hello(SERVER_ID).to_vec()]);
        assert!(closed_with(&err, CLOSE_ID_REFUSED), "{err}");
        assert!(drain(&mut s).is_empty());
    }

    #[test]
    fn garbage_frames_close_only_that_connection() {
        let mut s = server();
        let too_long = [
            vec![0u8],
            wire::frame_header(Mode::Reliable, wire::MAX_FRAME + 1).to_vec(),
        ]
        .concat();
        for garbage in [
            too_long,
            vec![0, 0, 0, 0, 0, 7],
            vec![CONTROL],
            vec![0, 10, 0, 0, 0, 2, 1],
        ] {
            let err = raw_client(&s, vec![wire::encode_hello(42).to_vec(), garbage.clone()]);
            assert!(closed_with(&err, CLOSE_PROTOCOL), "{garbage:?}: {err}");
            let events = drain(&mut s);
            assert_eq!(
                events,
                [Event::Connected(42), Event::Disconnected(42)],
                "{garbage:?}"
            );
        }
    }
}
