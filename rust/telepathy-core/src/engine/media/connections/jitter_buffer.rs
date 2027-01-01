use bytes::Bytes;
use std::collections::BTreeMap;
use std::time::Duration;
use telepathy_audio::FRAME_SIZE;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

const JITTER_LATENCY_FRAMES: u32 = 5;

pub(super) const MAX_BUFFERED_FRAMES: u32 = 32;

#[derive(Default)]
pub(super) struct AudioJitterBuffer {
    pub(super) packets: BTreeMap<u32, Bytes>,

    /// Next audio sequence number we want to play.
    next_seq: Option<u32>,

    /// Sequence number used to map packet sequence to wall-clock playout time.
    anchor_seq: u32,

    /// Wall-clock time when `anchor_seq` should be played.
    anchor_deadline: Option<Instant>,

    /// Anything before this has been made obsolete by playback or keepalive.
    min_seq: Option<u32>,

    /// The sample rate of the audio source used to calculate frame durations
    sample_rate: u32,
}

impl AudioJitterBuffer {
    pub(super) fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            ..Default::default()
        }
    }

    fn advance_min_seq(&mut self, candidate: u32) {
        if self
            .min_seq
            .is_none_or(|min_seq| seq_before(min_seq, candidate))
        {
            self.min_seq = Some(candidate);
        }
    }

    pub(super) fn reset_after_keepalive(&mut self, sequence_floor: u32) {
        // Ignore stale keepalives from a previous talkspurt.
        if let Some(next_seq) = self.next_seq
            && !seq_before(next_seq, sequence_floor)
        {
            return;
        }
        self.packets.clear();
        self.next_seq = None;
        self.anchor_deadline = None;

        // The keepalive carries the next audio sequence number, not its own sequence.
        self.advance_min_seq(sequence_floor);
    }

    pub(super) fn insert_audio(&mut self, seq: u32, payload: Bytes, now: Instant) -> bool {
        if let Some(min_seq) = self.min_seq
            && seq_before(seq, min_seq)
        {
            return false;
        }

        // First packet in a talkspurt. Start playout after the jitter delay.
        if self.next_seq.is_none() {
            self.next_seq = Some(seq);
            self.anchor_seq = seq;
            self.anchor_deadline = Some(now + self.frame_duration(JITTER_LATENCY_FRAMES));
        }

        let next_seq = self.next_seq.unwrap();

        // Already played or skipped.
        if seq_before(seq, next_seq) {
            return false;
        }

        let ahead = seq.wrapping_sub(next_seq);

        // Huge jump usually means a silence gap, old talkspurt, or major loss.
        // Restart instead of letting one packet force hundreds of fake losses.
        if ahead > MAX_BUFFERED_FRAMES {
            self.packets.clear();
            self.next_seq = Some(seq);
            self.anchor_seq = seq;
            self.anchor_deadline = Some(now + self.frame_duration(JITTER_LATENCY_FRAMES));
        }

        self.packets.insert(seq, payload).is_none()
    }

    fn deadline_for(&self, seq: u32) -> Option<Instant> {
        let anchor_deadline = self.anchor_deadline?;
        let offset_frames = seq.wrapping_sub(self.anchor_seq);
        Some(anchor_deadline + self.frame_duration(offset_frames))
    }

    pub(super) fn next_deadline(&self) -> Option<Instant> {
        // Important: do not keep advancing forever when the sender is silent.
        // Only run playout while we have something buffered ahead.
        if self.packets.is_empty() {
            return None;
        }

        let next_seq = self.next_seq?;
        self.deadline_for(next_seq)
    }

    /// `None` means that nothing is due yet, and `Some(None)` that the due packet is
    /// missing.
    pub(super) fn pop_due(&mut self, now: Instant) -> Option<Option<Bytes>> {
        let next_seq = self.next_seq?;
        let deadline = self.deadline_for(next_seq)?;

        if now < deadline {
            return None;
        }

        let payload = self.packets.remove(&next_seq);
        let following = next_seq.wrapping_add(1);

        self.next_seq = Some(following);
        self.advance_min_seq(following);

        // If the buffer is empty after a miss or the last emitted packet,
        // go idle. This avoids counting silence as infinite packet loss.
        if self.packets.is_empty() {
            self.next_seq = None;
            self.anchor_deadline = None;
        }

        Some(payload)
    }

    fn frame_duration(&self, frames: u32) -> Duration {
        let samples = frames as u128 * FRAME_SIZE as u128;
        let nanos = samples * 1_000_000_000u128 / self.sample_rate.max(1) as u128;
        Duration::from_nanos(nanos.min(u64::MAX as u128) as u64)
    }
}

/// True when `a` is older than `b` under u32 sequence-number wraparound.
pub(super) fn seq_before(a: u32, b: u32) -> bool {
    a != b && a.wrapping_sub(b) > 0x8000_0000
}
