//! Byte layout on the wire. Pure functions: every decoder returns `Err` on bad input, never panics.
//!
//! - Datagram: `[mode u8][channel u8]([seq u16 LE] if UnreliableOrdered)[payload]`.
//! - Uni stream: `[channel u8]` once, then frames `[len u32 LE][mode u8][payload; len]`.
//!   Channel [`CONTROL`] is the handshake stream: client sends `[VERSION][id i32 LE]`, server answers `[VERSION]`.

use bytes::{BufMut, Bytes, BytesMut};

use crate::Mode;

/// Highest data channel; 255 is the control stream.
pub const MAX_CHANNEL: u8 = 254;
pub const CONTROL: u8 = 255;
pub const VERSION: u8 = 1;
/// Largest packet accepted on a stream (Godot's ENet peer allows the same).
pub const MAX_FRAME: usize = 1 << 24;
pub const FRAME_HEADER: usize = 5;

#[derive(Debug, PartialEq, Eq)]
pub enum WireError {
    Truncated,
    BadMode(u8),
    BadChannel(u8),
    TooLarge(usize),
    BadVersion(u8),
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Truncated => write!(f, "truncated"),
            Self::BadMode(m) => write!(f, "bad transfer mode {m}"),
            Self::BadChannel(c) => write!(f, "bad channel {c}"),
            Self::TooLarge(n) => write!(f, "frame of {n} bytes exceeds {MAX_FRAME}"),
            Self::BadVersion(v) => write!(f, "protocol version {v}, expected {VERSION}"),
        }
    }
}

impl std::error::Error for WireError {}

pub fn mode_from_u8(m: u8) -> Result<Mode, WireError> {
    match m {
        0 => Ok(Mode::Unreliable),
        1 => Ok(Mode::UnreliableOrdered),
        2 => Ok(Mode::Reliable),
        _ => Err(WireError::BadMode(m)),
    }
}

pub fn datagram_header_len(mode: Mode) -> usize {
    if mode == Mode::UnreliableOrdered {
        4
    } else {
        2
    }
}

pub fn encode_datagram(mode: Mode, channel: u8, seq: u16, payload: &[u8]) -> Bytes {
    let mut b = BytesMut::with_capacity(datagram_header_len(mode) + payload.len());
    b.put_u8(mode as u8);
    b.put_u8(channel);
    if mode == Mode::UnreliableOrdered {
        b.put_u16_le(seq);
    }
    b.put_slice(payload);
    b.freeze()
}

/// Returns (mode, channel, seq, payload). `seq` is 0 for plain unreliable datagrams.
pub fn decode_datagram(d: Bytes) -> Result<(Mode, u8, u16, Bytes), WireError> {
    let [m, channel, ..] = d[..] else {
        return Err(WireError::Truncated);
    };
    let mode = mode_from_u8(m)?;
    if mode == Mode::Reliable {
        return Err(WireError::BadMode(m));
    }
    if channel > MAX_CHANNEL {
        return Err(WireError::BadChannel(channel));
    }
    let header = datagram_header_len(mode);
    if d.len() < header {
        return Err(WireError::Truncated);
    }
    let seq = if mode == Mode::UnreliableOrdered {
        u16::from_le_bytes([d[2], d[3]])
    } else {
        0
    };
    Ok((mode, channel, seq, d.slice(header..)))
}

pub fn frame_header(mode: Mode, len: usize) -> [u8; FRAME_HEADER] {
    let l = u32::try_from(len).unwrap_or(u32::MAX).to_le_bytes();
    [l[0], l[1], l[2], l[3], mode as u8]
}

pub fn decode_frame_header(h: [u8; FRAME_HEADER]) -> Result<(Mode, usize), WireError> {
    let len = u32::from_le_bytes([h[0], h[1], h[2], h[3]]) as usize;
    if len > MAX_FRAME {
        return Err(WireError::TooLarge(len));
    }
    Ok((mode_from_u8(h[4])?, len))
}

pub fn encode_hello(id: i32) -> [u8; 6] {
    let i = id.to_le_bytes();
    [CONTROL, VERSION, i[0], i[1], i[2], i[3]]
}

/// Client id carried by a hello (after the stream's channel byte).
pub fn decode_hello(b: [u8; 5]) -> Result<i32, WireError> {
    if b[0] != VERSION {
        return Err(WireError::BadVersion(b[0]));
    }
    Ok(i32::from_le_bytes([b[1], b[2], b[3], b[4]]))
}

/// True if `a` is newer than `b` in wrapping u16 sequence space.
pub fn seq_newer(a: u16, b: u16) -> bool {
    a != b && a.wrapping_sub(b) < 0x8000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datagram_round_trip() {
        for (mode, seq) in [(Mode::Unreliable, 0), (Mode::UnreliableOrdered, 65535)] {
            let d = encode_datagram(mode, 7, seq, b"hi");
            assert_eq!(
                decode_datagram(d).unwrap(),
                (mode, 7, seq, Bytes::from_static(b"hi"))
            );
        }
    }

    #[test]
    fn garbage_datagrams_are_errors() {
        assert_eq!(decode_datagram(Bytes::new()), Err(WireError::Truncated));
        assert_eq!(
            decode_datagram(Bytes::from_static(&[9, 0])),
            Err(WireError::BadMode(9))
        );
        assert_eq!(
            decode_datagram(Bytes::from_static(&[2, 0])),
            Err(WireError::BadMode(2))
        );
        assert_eq!(
            decode_datagram(Bytes::from_static(&[0, 255])),
            Err(WireError::BadChannel(255))
        );
        assert_eq!(
            decode_datagram(Bytes::from_static(&[1, 0, 1])),
            Err(WireError::Truncated)
        );
        // Every 0..4 byte input decodes or errors, never panics.
        for a in 0..=255u8 {
            for n in 0..4 {
                let _ = decode_datagram(Bytes::from(vec![a; n]));
            }
        }
    }

    #[test]
    fn frame_header_round_trip_and_limits() {
        assert_eq!(
            decode_frame_header(frame_header(Mode::Reliable, 42)),
            Ok((Mode::Reliable, 42))
        );
        assert_eq!(
            decode_frame_header(frame_header(Mode::Reliable, MAX_FRAME + 1)),
            Err(WireError::TooLarge(MAX_FRAME + 1))
        );
        assert_eq!(
            decode_frame_header([0, 0, 0, 0, 3]),
            Err(WireError::BadMode(3))
        );
    }

    #[test]
    fn hello_round_trip() {
        let h = encode_hello(-5);
        assert_eq!(h[0], CONTROL);
        assert_eq!(decode_hello([h[1], h[2], h[3], h[4], h[5]]), Ok(-5));
        assert_eq!(decode_hello([0, 0, 0, 0, 0]), Err(WireError::BadVersion(0)));
    }

    #[test]
    fn sequence_wraps() {
        assert!(seq_newer(1, 0));
        assert!(seq_newer(0, 65535));
        assert!(!seq_newer(5, 5));
        assert!(!seq_newer(0, 1));
        assert!(!seq_newer(40000, 7000)); // more than half the space behind: treated as old
    }
}
