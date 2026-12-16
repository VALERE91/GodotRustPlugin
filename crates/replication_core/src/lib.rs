//! Engine-agnostic part of the replication addon: message format, server relay routing, clock sync.

mod clock;
mod wire;

pub use clock::{Clock, SYNC_SAMPLES};
pub use wire::{Msg, WireError};

pub type PeerId = i32;
pub const SERVER_ID: PeerId = 1;

/// Where the server sends an RPC that client `from` addressed to `target` (Godot's convention:
/// 0 = everyone, negative = everyone but `-target`). Returns (run it on the server, clients to forward to).
/// The sender never gets its own RPC back.
pub fn relay_route(
    from: PeerId,
    target: PeerId,
    clients: impl IntoIterator<Item = PeerId>,
) -> (bool, Vec<PeerId>) {
    let local = target == 0 || target == SERVER_ID || (target < 0 && target != -SERVER_ID);
    let forward = clients
        .into_iter()
        .filter(|&c| c != from && c != SERVER_ID)
        .filter(|&c| match target {
            0 => true,
            t if t < 0 => c != -t,
            t => c == t,
        })
        .collect();
    (local, forward)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_routes_like_godot_targets() {
        let clients = [5, 6, 7];
        assert_eq!(relay_route(5, 0, clients), (true, vec![6, 7]));
        assert_eq!(relay_route(5, 1, clients), (true, vec![]));
        assert_eq!(relay_route(5, 6, clients), (false, vec![6]));
        assert_eq!(relay_route(5, 5, clients), (false, vec![])); // no echo
        assert_eq!(relay_route(5, 9, clients), (false, vec![])); // unknown peer
        assert_eq!(relay_route(5, -6, clients), (true, vec![7]));
        assert_eq!(relay_route(5, -1, clients), (false, vec![6, 7]));
    }
}
