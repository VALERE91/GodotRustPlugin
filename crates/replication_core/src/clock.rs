//! Round-trip time and clock offset to one peer, from ping/pong exchanges. Times are microseconds on
//! each side's own monotonic clock.
//!
//! The requester sends `t`, the responder echoes it with its time `remote`; at reception `now`:
//! `rtt = now - t` and `offset = remote + rtt / 2 - now` (remote clock minus ours, assuming symmetric
//! paths). The offset follows the lowest-RTT sample of the last [`WINDOW`]: it saw the least queueing,
//! so the least asymmetry. RTT and jitter are smoothed as TCP's SRTT and RTTVAR (RFC 6298).

use std::collections::VecDeque;

/// Samples kept for the offset.
pub const WINDOW: usize = 16;
/// Samples before the clock counts as synced; pings go every [`BURST_INTERVAL_US`] until then.
pub const SYNC_SAMPLES: usize = 5;
const BURST_INTERVAL_US: u64 = 100_000;
const INTERVAL_US: u64 = 1_000_000;
/// Pings awaiting their pong; older ones count as lost.
const OUTSTANDING: usize = 8;
/// A pong slower than this is ignored.
const MAX_RTT_US: u64 = 5_000_000;

#[derive(Debug, Default, Clone)]
pub struct Clock {
    sent: VecDeque<u64>,
    next_ping: u64,
    /// (rtt, offset) of the last samples.
    samples: VecDeque<(u64, i64)>,
    received: usize,
    srtt: f64,
    rttvar: f64,
    offset: f64,
}

impl Clock {
    /// The ping to send at `now`, if one is due.
    pub fn ping(&mut self, now: u64) -> Option<u64> {
        if now < self.next_ping {
            return None;
        }
        let interval = if self.synced() {
            INTERVAL_US
        } else {
            BURST_INTERVAL_US
        };
        self.next_ping = now + interval;
        if self.sent.len() == OUTSTANDING {
            self.sent.pop_front();
        }
        self.sent.push_back(now);
        Some(now)
    }

    /// Takes a pong. Returns false (and changes nothing) unless `t` is a ping we sent and still await:
    /// a peer cannot forge or replay samples.
    pub fn pong(&mut self, t: u64, remote: u64, now: u64) -> bool {
        let Some(i) = self.sent.iter().position(|&s| s == t) else {
            return false;
        };
        let rtt = now.saturating_sub(t);
        if rtt > MAX_RTT_US {
            return false;
        }
        self.sent.remove(i);
        let offset = remote as i64 + (rtt / 2) as i64 - now as i64;
        if self.samples.len() == WINDOW {
            self.samples.pop_front();
        }
        self.samples.push_back((rtt, offset));
        let best = self
            .samples
            .iter()
            .min_by_key(|s| s.0)
            .expect("just pushed")
            .1 as f64;
        let r = rtt as f64;
        if self.received == 0 {
            (self.srtt, self.rttvar, self.offset) = (r, r / 2.0, best);
        } else {
            self.rttvar += ((self.srtt - r).abs() - self.rttvar) / 4.0;
            self.srtt += (r - self.srtt) / 8.0;
            // Converge fast during the burst, then glide so server time does not jump.
            let gain = if self.synced() { 0.125 } else { 1.0 };
            self.offset += (best - self.offset) * gain;
        }
        self.received += 1;
        true
    }

    pub fn synced(&self) -> bool {
        self.received >= SYNC_SAMPLES
    }

    /// Smoothed round-trip time in microseconds, `None` before the first sample.
    pub fn rtt(&self) -> Option<f64> {
        (self.received > 0).then_some(self.srtt)
    }

    /// Mean deviation of the round-trip time, in microseconds.
    pub fn jitter(&self) -> Option<f64> {
        (self.received > 0).then_some(self.rttvar)
    }

    /// Remote clock minus local clock, in microseconds.
    pub fn offset(&self) -> Option<f64> {
        (self.received > 0).then_some(self.offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Remote clock = local + `skew`; each exchange takes `up` then `down` microseconds.
    fn exchange(c: &mut Clock, now: &mut u64, skew: i64, up: u64, down: u64) -> bool {
        let t = c.ping(*now).expect("ping due");
        let remote = (*now + up) as i64 + skew;
        *now += up + down;
        let ok = c.pong(t, remote as u64, *now);
        *now += INTERVAL_US;
        ok
    }

    #[test]
    fn converges_on_offset_and_rtt() {
        let mut c = Clock::default();
        let mut now = 10_000_000;
        for _ in 0..SYNC_SAMPLES {
            assert!(!c.synced());
            assert!(exchange(&mut c, &mut now, -3_000_000, 20_000, 20_000));
        }
        assert!(c.synced());
        assert_eq!(c.offset(), Some(-3_000_000.0));
        assert_eq!(c.rtt(), Some(40_000.0));
        assert_eq!(
            c.jitter(),
            Some(20_000.0 * 0.75f64.powi(SYNC_SAMPLES as i32 - 1))
        );
    }

    #[test]
    fn asymmetric_spikes_do_not_move_the_offset() {
        let mut c = Clock::default();
        let mut now = 0;
        for _ in 0..SYNC_SAMPLES {
            exchange(&mut c, &mut now, 500, 10_000, 10_000);
        }
        // Queueing on the way back only: offset samples are off by 40 ms, but their RTT is higher.
        for _ in 0..10 {
            exchange(&mut c, &mut now, 500, 10_000, 90_000);
        }
        assert_eq!(c.offset(), Some(500.0));
        assert!(c.rtt().unwrap() > 60_000.0);
        assert!(c.jitter().unwrap() > 10_000.0);
    }

    #[test]
    fn rejects_unknown_late_and_replayed_pongs() {
        let mut c = Clock::default();
        assert!(!c.pong(7, 0, 10)); // never sent
        let t = c.ping(1_000).unwrap();
        assert_eq!(c.ping(1_001), None); // not due yet
        assert!(!c.pong(t, 0, t + MAX_RTT_US + 1)); // too late
        assert!(c.pong(t, 0, t + 100));
        assert!(!c.pong(t, 0, t + 200)); // replay
        assert_eq!(c.rtt(), Some(100.0));
        // A lost ping ages out of the outstanding list.
        let mut now = 1_000_000;
        let first = c.ping(now).unwrap();
        for _ in 0..OUTSTANDING {
            now += INTERVAL_US;
            c.ping(now).unwrap();
        }
        assert!(!c.pong(first, 0, now));
    }
}
