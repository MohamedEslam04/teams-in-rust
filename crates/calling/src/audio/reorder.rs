//! Puts an audio track's packets back in RTP sequence order before they are decoded, and says
//! which ones never came, so the decoder can conceal them (packet-loss concealment) instead of
//! playing the next packet straight on (a click, and the playout a packet short).
//!
//! A packet that arrives ahead of a missing one is held for at most [`REORDER_WAIT`], and at most
//! [`REORDER_WINDOW`] packets are held: a late packet that comes within that is put in its place,
//! one that comes after is dropped (its place has been concealed or played past).

use std::time::{Duration, Instant};

/// The most packets held while waiting for a missing one.
pub const REORDER_WINDOW: usize = 2;
/// The longest a packet is held while waiting for a missing one before it: well inside the
/// playout's prefill (60 ms and more), so waiting costs no underrun.
pub const REORDER_WAIT: Duration = Duration::from_millis(30);
/// Further ahead than this is a source that started over, not loss: 20 s of 20 ms packets.
const MAX_GAP: u16 = 1000;
/// Gaps of up to this many packets are concealed. A longer one already ran the playout dry,
/// so concealing it after the fact would only add delay.
pub const MAX_CONCEALED_PACKETS: u16 = 3;

/// What [`Reorder`] lets through, in sequence order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Released<T> {
    Packet(T),
    /// This many packets in a row never came (or came too late).
    Lost(u16),
}

/// Sequence-number reordering of one audio track (one RTP source at a time). See the module
/// docs.
#[derive(Debug)]
pub struct Reorder<T> {
    /// The source and the sequence number it owes next.
    next: Option<(u32, u16)>,
    /// Packets ahead of `next`, in sequence order, with when each arrived.
    held: Vec<(u16, Instant, T)>,
    /// Packets that came out of order but in time to be put in their place.
    reordered: u64,
    /// Packets dropped because their place was already given up, or that came twice.
    late: u64,
}

impl<T> Default for Reorder<T> {
    fn default() -> Self {
        Self {
            next: None,
            held: Vec::new(),
            reordered: 0,
            late: 0,
        }
    }
}

impl<T> Reorder<T> {
    /// Takes packet `seq` of source `ssrc` that arrived `now`; returns what can go to the decoder.
    /// Another source (a meeting's media server switching speakers) lets out what was held of
    /// the one before and starts afresh.
    pub fn push(&mut self, ssrc: u32, seq: u16, item: T, now: Instant) -> Vec<Released<T>> {
        let mut out = Vec::new();
        let next = match self.next {
            Some((source, next)) if source == ssrc => next,
            _ => {
                self.flush(&mut out);
                self.release(ssrc, seq, item, &mut out);
                return out;
            }
        };
        match seq.wrapping_sub(next) {
            0 => {
                if !self.held.is_empty() {
                    self.reordered += 1;
                }
                self.release(ssrc, seq, item, &mut out);
            }
            // Behind: its place was given up, or it came twice.
            0x8000.. => self.late += 1,
            ahead if ahead > MAX_GAP => {
                self.flush(&mut out);
                self.release(ssrc, seq, item, &mut out);
            }
            ahead => {
                if self.held.iter().any(|(s, ..)| *s == seq) {
                    self.late += 1;
                    return out;
                }
                let at = self
                    .held
                    .iter()
                    .position(|(s, ..)| s.wrapping_sub(next) > ahead)
                    .unwrap_or(self.held.len());
                self.held.insert(at, (seq, now, item));
                while self.held.len() > REORDER_WINDOW {
                    self.skip_to_held(&mut out);
                }
            }
        }
        out
    }

    /// When the oldest held packet has waited long enough, if any is held: call
    /// [`expire`](Self::expire) then.
    pub fn deadline(&self) -> Option<Instant> {
        self.held.iter().map(|(_, at, _)| *at + REORDER_WAIT).min()
    }

    /// Gives up on the missing packets whose successors have waited [`REORDER_WAIT`] by `now`.
    pub fn expire(&mut self, now: Instant) -> Vec<Released<T>> {
        let mut out = Vec::new();
        while self.deadline().is_some_and(|d| d <= now) {
            self.skip_to_held(&mut out);
        }
        out
    }

    /// Packets put back in their place so far.
    pub fn reordered(&self) -> u64 {
        self.reordered
    }

    /// Packets dropped for coming too late (or twice) so far.
    pub fn late(&self) -> u64 {
        self.late
    }

    /// Lets `item` (packet `seq`) out, then every held packet that follows on from it.
    fn release(&mut self, ssrc: u32, seq: u16, item: T, out: &mut Vec<Released<T>>) {
        out.push(Released::Packet(item));
        let mut next = seq.wrapping_add(1);
        while self.held.first().is_some_and(|(s, ..)| *s == next) {
            let (_, _, item) = self.held.remove(0);
            out.push(Released::Packet(item));
            next = next.wrapping_add(1);
        }
        self.next = Some((ssrc, next));
    }

    /// Gives up on the packets missing before the first held one, and lets it out.
    fn skip_to_held(&mut self, out: &mut Vec<Released<T>>) {
        let Some((ssrc, next)) = self.next else {
            return;
        };
        if self.held.is_empty() {
            return;
        }
        let (seq, _, item) = self.held.remove(0);
        out.push(Released::Lost(seq.wrapping_sub(next)));
        self.release(ssrc, seq, item, out);
    }

    fn flush(&mut self, out: &mut Vec<Released<T>>) {
        while !self.held.is_empty() {
            self.skip_to_held(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packets(out: Vec<Released<u16>>) -> Vec<String> {
        out.into_iter()
            .map(|r| match r {
                Released::Packet(s) => s.to_string(),
                Released::Lost(n) => format!("lost{n}"),
            })
            .collect()
    }

    /// Pushes `seqs` of one source at `now` and returns everything let out.
    fn run(r: &mut Reorder<u16>, seqs: &[u16], now: Instant) -> Vec<String> {
        let mut all = Vec::new();
        for &s in seqs {
            all.extend(packets(r.push(7, s, s, now)));
        }
        all
    }

    #[test]
    fn packets_in_order_go_straight_through() {
        let mut r = Reorder::default();
        let now = Instant::now();
        assert_eq!(run(&mut r, &[10, 11, 12], now), ["10", "11", "12"]);
        assert_eq!(r.deadline(), None);
        assert_eq!(
            run(&mut r, &[5_000, 5_001], now),
            ["5000", "5001"],
            "far ahead: the source started over"
        );
    }

    #[test]
    fn a_packet_one_place_late_is_put_back_in_its_place() {
        let mut r = Reorder::default();
        let now = Instant::now();
        assert_eq!(run(&mut r, &[10, 12], now), ["10"]);
        assert_eq!(r.deadline(), Some(now + REORDER_WAIT));
        assert_eq!(run(&mut r, &[11, 13], now), ["11", "12", "13"]);
        assert_eq!((r.reordered(), r.late()), (1, 0));
    }

    #[test]
    fn a_packet_that_never_comes_is_given_up_after_the_window() {
        let mut r = Reorder::default();
        let now = Instant::now();
        // 11 is missing: 12 and 13 wait, 14 is one too many.
        assert_eq!(run(&mut r, &[10, 12, 13], now), ["10"]);
        assert_eq!(run(&mut r, &[14], now), ["lost1", "12", "13", "14"]);
        // 11 now is too late, and dropped.
        assert_eq!(run(&mut r, &[11, 15], now), ["15"]);
        assert_eq!(r.late(), 1);
    }

    #[test]
    fn a_packet_that_never_comes_is_given_up_after_the_wait() {
        let mut r = Reorder::default();
        let now = Instant::now();
        assert_eq!(run(&mut r, &[10, 13], now), ["10"]);
        assert!(r.expire(now + REORDER_WAIT / 2).is_empty());
        assert_eq!(packets(r.expire(now + REORDER_WAIT)), ["lost2", "13"]);
        assert_eq!(r.deadline(), None);
    }

    #[test]
    fn duplicates_are_dropped() {
        let mut r = Reorder::default();
        let now = Instant::now();
        assert_eq!(run(&mut r, &[10, 10, 12, 12, 11], now), ["10", "11", "12"]);
        assert_eq!(r.late(), 2);
    }

    #[test]
    fn another_source_or_a_jump_lets_out_what_was_held() {
        let mut r = Reorder::default();
        let now = Instant::now();
        assert_eq!(run(&mut r, &[10, 12], now), ["10"]);
        assert_eq!(packets(r.push(8, 500, 500, now)), ["lost1", "12", "500"]);
        assert_eq!(packets(r.push(8, 502, 502, now)), Vec::<String>::new());
        // Far ahead: the source started over.
        assert_eq!(
            packets(r.push(8, 9_000, 9_000, now)),
            ["lost1", "502", "9000"]
        );
        assert_eq!(packets(r.push(8, 9_001, 9_001, now)), ["9001"]);
    }

    #[test]
    fn sequence_numbers_wrap() {
        let mut r = Reorder::default();
        let now = Instant::now();
        assert_eq!(
            run(&mut r, &[65_534, 0, 65_535], now),
            ["65534", "65535", "0"]
        );
    }
}
