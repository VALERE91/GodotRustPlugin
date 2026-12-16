//! Server and clients in one process over 127.0.0.1.

use std::time::{Duration, Instant};

use quic_transport_core::{
    Bytes, ClientVerify, Event, Host, Mode, Packet, SERVER_ID, SendError, ServerTls, Settings,
    Status,
};

fn server(settings: &Settings) -> Host {
    let tls = ServerTls {
        self_signed_names: vec!["localhost".into()],
        ..Default::default()
    };
    Host::server("127.0.0.1:0".parse().unwrap(), &tls, settings).unwrap()
}

fn client_with(server: &Host, verify: &ClientVerify, settings: &Settings) -> Host {
    Host::client(server.local_addr().unwrap(), "localhost", verify, settings).unwrap()
}

fn client(server: &Host) -> Host {
    client_with(
        server,
        &ClientVerify::Pinned(server.certificate_sha256().unwrap()),
        &Settings::default(),
    )
}

/// Polls every host until `done` holds on the events gathered so far (per host), or panics after 5 s.
fn pump(hosts: &mut [&mut Host], mut done: impl FnMut(&[Vec<Event>]) -> bool) -> Vec<Vec<Event>> {
    let mut seen = vec![Vec::new(); hosts.len()];
    let start = Instant::now();
    while !done(&seen) {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "timed out; events so far: {seen:?}"
        );
        for (h, events) in hosts.iter_mut().zip(seen.iter_mut()) {
            events.extend(std::iter::from_fn(|| h.next_event()));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    seen
}

fn connect(server: &mut Host, client: &mut Host) {
    let id = client.local_id();
    pump(&mut [server, client], |e| {
        e[0].contains(&Event::Connected(id)) && e[1].contains(&Event::Connected(SERVER_ID))
    });
    assert_eq!(client.status(), Status::Connected);
}

fn packets(events: &[Event]) -> Vec<&Packet> {
    events
        .iter()
        .filter_map(|e| {
            if let Event::Packet(p) = e {
                Some(p)
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn every_mode_round_trips_and_reliable_keeps_channel_order() {
    let mut s = server(&Settings::default());
    let mut c = client(&s);
    assert!(c.local_id() > SERVER_ID);
    connect(&mut s, &mut c);
    let id = c.local_id();

    c.send(0, 0, Mode::Unreliable, Bytes::from_static(b"u"))
        .unwrap();
    c.send(0, 1, Mode::UnreliableOrdered, Bytes::from_static(b"o"))
        .unwrap();
    for i in 0..100u8 {
        c.send(SERVER_ID, 3, Mode::Reliable, Bytes::from(vec![i]))
            .unwrap();
    }
    let big = Bytes::from(vec![7u8; 1 << 20]);
    c.send(SERVER_ID, 4, Mode::Reliable, big.clone()).unwrap();
    // Larger than any datagram: goes on channel 5's stream, still reported as unreliable.
    let oversize = Bytes::from(vec![9u8; 5000]);
    c.send(SERVER_ID, 5, Mode::Unreliable, oversize.clone())
        .unwrap();

    let seen = pump(&mut [&mut s], |e| packets(&e[0]).len() == 104);
    let got = packets(&seen[0]);
    assert!(got.iter().all(|p| p.from == id));
    assert!(
        got.iter()
            .any(|p| p.mode == Mode::Unreliable && p.channel == 0 && p.data == "u")
    );
    assert!(
        got.iter()
            .any(|p| p.mode == Mode::UnreliableOrdered && p.channel == 1 && p.data == "o")
    );
    let order: Vec<u8> = got
        .iter()
        .filter(|p| p.channel == 3)
        .map(|p| p.data[0])
        .collect();
    assert_eq!(order, (0..100).collect::<Vec<_>>());
    assert!(
        got.iter()
            .any(|p| p.channel == 4 && p.mode == Mode::Reliable && p.data == big)
    );
    assert!(
        got.iter()
            .any(|p| p.channel == 5 && p.mode == Mode::Unreliable && p.data == oversize)
    );

    // And back from the server.
    s.send(id, 2, Mode::Reliable, Bytes::from_static(b"back"))
        .unwrap();
    let seen = pump(&mut [&mut c], |e| !packets(&e[0]).is_empty());
    assert_eq!(
        packets(&seen[0])[0],
        &Packet {
            from: SERVER_ID,
            channel: 2,
            mode: Mode::Reliable,
            data: Bytes::from_static(b"back")
        }
    );
    let stats = s.stats(id).unwrap();
    assert!(stats.rtt > Duration::ZERO && stats.sent_packets > 0);
}

#[test]
fn broadcast_excludes_negative_target() {
    let mut s = server(&Settings::default());
    let mut a = client(&s);
    connect(&mut s, &mut a);
    let mut b = client(&s);
    connect(&mut s, &mut b);
    s.send(
        -a.local_id(),
        0,
        Mode::Reliable,
        Bytes::from_static(b"not a"),
    )
    .unwrap();
    s.send(0, 0, Mode::Reliable, Bytes::from_static(b"all"))
        .unwrap();
    let seen = pump(&mut [&mut a, &mut b], |e| {
        !packets(&e[0]).is_empty() && packets(&e[1]).len() == 2
    });
    assert_eq!(
        packets(&seen[0])
            .iter()
            .map(|p| &p.data[..])
            .collect::<Vec<_>>(),
        [b"all"]
    );
    assert_eq!(
        packets(&seen[1])
            .iter()
            .map(|p| &p.data[..])
            .collect::<Vec<_>>(),
        [&b"not a"[..], b"all"]
    );
    assert_eq!(s.peer_ids().count(), 2);
}

#[test]
fn send_errors_never_block() {
    let settings = Settings {
        max_reliable_backlog: 1000,
        ..Default::default()
    };
    let mut s = server(&settings);
    let mut c = client_with(
        &s,
        &ClientVerify::Pinned(s.certificate_sha256().unwrap()),
        &settings,
    );
    assert_eq!(
        c.send(0, 0, Mode::Reliable, Bytes::new()),
        Err(SendError::NotConnected)
    );
    connect(&mut s, &mut c);
    assert_eq!(
        c.send(0, 255, Mode::Reliable, Bytes::new()),
        Err(SendError::BadChannel)
    );
    assert_eq!(
        c.send(0, 0, Mode::Reliable, Bytes::from(vec![0; 2000])),
        Err(SendError::Overflow)
    );
    assert_eq!(
        s.send(12345, 0, Mode::Reliable, Bytes::new()),
        Err(SendError::UnknownPeer)
    );
    c.send(0, 0, Mode::Reliable, Bytes::from(vec![0; 500]))
        .unwrap();
}

#[test]
fn disconnect_is_seen_by_both_sides() {
    let mut s = server(&Settings::default());
    let mut c = client(&s);
    connect(&mut s, &mut c);
    let id = c.local_id();
    s.disconnect(id, false);
    pump(&mut [&mut s, &mut c], |e| {
        e[0].contains(&Event::Disconnected(id)) && e[1].contains(&Event::Disconnected(SERVER_ID))
    });
    assert_eq!(c.status(), Status::Disconnected);
    assert_eq!(s.peer_ids().count(), 0);
}

#[test]
fn wrong_pin_and_refused_server_fail_to_connect() {
    let mut s = server(&Settings::default());
    let mut wrong = client_with(&s, &ClientVerify::Pinned([0; 32]), &Settings::default());
    let seen = pump(&mut [&mut wrong], |e| !e[0].is_empty());
    assert!(
        matches!(&seen[0][0], Event::ConnectionFailed(_)),
        "{seen:?}"
    );
    assert_eq!(wrong.status(), Status::Disconnected);

    s.set_refuse_new_connections(true);
    let mut refused = client(&s);
    let seen = pump(&mut [&mut s, &mut refused], |e| !e[1].is_empty());
    assert!(
        matches!(&seen[1][0], Event::ConnectionFailed(_)),
        "{seen:?}"
    );
    assert!(seen[0].is_empty());
}
