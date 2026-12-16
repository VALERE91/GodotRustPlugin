//! Messages exchanged by `ReplicationApi`s, one per `MultiplayerPeer` packet. Little endian.
//! Decoders return `Err` on bad input and never panic: packets come from untrusted peers.
//!
//! - `Rpc`: `[0][path_len u16][path utf8][method u16][args]`, args being Godot's `var_to_bytes` of an Array.
//!   The path is relative to the API root; the method is an index in the node's sorted RPC names.
//! - `Relay`: `[1][peer i32][Rpc]`. Client to server: `peer` is the target. Server to client: the sender.
//! - `Ping`: `[2][t u64]`, `Pong`: `[3][t u64][remote u64]` (microseconds, each side's own clock).
//! - `PeerAdd` / `PeerDel`: `[4|5][peer i32]`, server to clients: another client joined or left.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msg<'a> {
    Rpc {
        path: &'a str,
        method: u16,
        args: &'a [u8],
    },
    Relay {
        peer: i32,
        inner: &'a [u8],
    },
    Ping {
        t: u64,
    },
    Pong {
        t: u64,
        remote: u64,
    },
    PeerAdd(i32),
    PeerDel(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireError {
    Truncated,
    TrailingBytes,
    UnknownKind(u8),
    BadPath,
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Truncated => write!(f, "truncated"),
            Self::TrailingBytes => write!(f, "trailing bytes"),
            Self::UnknownKind(k) => write!(f, "unknown message kind {k}"),
            Self::BadPath => write!(f, "node path is not relative UTF-8"),
        }
    }
}

impl std::error::Error for WireError {}

const RPC: u8 = 0;
const RELAY: u8 = 1;
const PING: u8 = 2;
const PONG: u8 = 3;
const PEER_ADD: u8 = 4;
const PEER_DEL: u8 = 5;

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], WireError> {
        if self.0.len() < n {
            return Err(WireError::Truncated);
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], WireError> {
        Ok(self.take(N)?.try_into().expect("take returned N bytes"))
    }
    fn end(self) -> Result<(), WireError> {
        self.0
            .is_empty()
            .then_some(())
            .ok_or(WireError::TrailingBytes)
    }
}

impl<'a> Msg<'a> {
    pub fn decode(bytes: &'a [u8]) -> Result<Self, WireError> {
        let (&kind, rest) = bytes.split_first().ok_or(WireError::Truncated)?;
        let mut r = Reader(rest);
        let msg = match kind {
            RPC => {
                let len = u16::from_le_bytes(r.array()?);
                let path =
                    std::str::from_utf8(r.take(len.into())?).map_err(|_| WireError::BadPath)?;
                if path.starts_with('/') {
                    return Err(WireError::BadPath);
                }
                let method = u16::from_le_bytes(r.array()?);
                return Ok(Msg::Rpc {
                    path,
                    method,
                    args: r.0,
                });
            }
            RELAY => {
                let peer = i32::from_le_bytes(r.array()?);
                return Ok(Msg::Relay { peer, inner: r.0 });
            }
            PING => Msg::Ping {
                t: u64::from_le_bytes(r.array()?),
            },
            PONG => Msg::Pong {
                t: u64::from_le_bytes(r.array()?),
                remote: u64::from_le_bytes(r.array()?),
            },
            PEER_ADD => Msg::PeerAdd(i32::from_le_bytes(r.array()?)),
            PEER_DEL => Msg::PeerDel(i32::from_le_bytes(r.array()?)),
            k => return Err(WireError::UnknownKind(k)),
        };
        r.end()?;
        Ok(msg)
    }

    /// Panics if an RPC path exceeds 65535 bytes (Godot node paths never get near it).
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match *self {
            Msg::Rpc { path, method, args } => {
                out.push(RPC);
                let len = u16::try_from(path.len()).expect("node path over 64 KiB");
                out.extend_from_slice(&len.to_le_bytes());
                out.extend_from_slice(path.as_bytes());
                out.extend_from_slice(&method.to_le_bytes());
                out.extend_from_slice(args);
            }
            Msg::Relay { peer, inner } => {
                out.push(RELAY);
                out.extend_from_slice(&peer.to_le_bytes());
                out.extend_from_slice(inner);
            }
            Msg::Ping { t } => {
                out.push(PING);
                out.extend_from_slice(&t.to_le_bytes());
            }
            Msg::Pong { t, remote } => {
                out.push(PONG);
                out.extend_from_slice(&t.to_le_bytes());
                out.extend_from_slice(&remote.to_le_bytes());
            }
            Msg::PeerAdd(p) | Msg::PeerDel(p) => {
                out.push(if matches!(self, Msg::PeerAdd(_)) {
                    PEER_ADD
                } else {
                    PEER_DEL
                });
                out.extend_from_slice(&p.to_le_bytes());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_message_round_trips() {
        let rpc = Msg::Rpc {
            path: "Players/7/Body",
            method: 3,
            args: &[1, 2, 3],
        }
        .encode();
        let all = [
            Msg::Rpc {
                path: "Players/7/Body",
                method: 3,
                args: &[1, 2, 3],
            },
            Msg::Rpc {
                path: "",
                method: 0,
                args: &[],
            },
            Msg::Relay {
                peer: -42,
                inner: &rpc,
            },
            Msg::Ping { t: u64::MAX },
            Msg::Pong { t: 1, remote: 2 },
            Msg::PeerAdd(i32::MAX),
            Msg::PeerDel(2),
        ];
        for msg in all {
            assert_eq!(Msg::decode(&msg.encode()), Ok(msg));
        }
    }

    #[test]
    fn rejects_malformed_input() {
        assert_eq!(Msg::decode(&[]), Err(WireError::Truncated));
        assert_eq!(Msg::decode(&[9]), Err(WireError::UnknownKind(9)));
        assert_eq!(Msg::decode(&[RPC, 5, 0, b'a']), Err(WireError::Truncated)); // path longer than packet
        assert_eq!(
            Msg::decode(&[RPC, 1, 0, b'a', 0]),
            Err(WireError::Truncated)
        ); // no method
        assert_eq!(
            Msg::decode(&[RPC, 1, 0, 0xFF, 0, 0]),
            Err(WireError::BadPath)
        );
        assert_eq!(
            Msg::decode(&[RPC, 2, 0, b'/', b'a', 0, 0]),
            Err(WireError::BadPath)
        );
        assert_eq!(Msg::decode(&[RELAY, 1, 0]), Err(WireError::Truncated));
        assert_eq!(
            Msg::decode(&[PING, 0, 0, 0, 0, 0, 0, 0]),
            Err(WireError::Truncated)
        );
        assert_eq!(
            Msg::decode(&[PEER_ADD, 2, 0, 0, 0, 0]),
            Err(WireError::TrailingBytes)
        );
        // Every prefix of every byte string decodes or errs without panicking.
        for len in 0..12 {
            for seed in 0..=255u8 {
                let junk: Vec<u8> = (0..len)
                    .map(|i| seed.wrapping_mul(31).wrapping_add(i as u8))
                    .collect();
                let _ = Msg::decode(&junk);
            }
        }
    }
}
