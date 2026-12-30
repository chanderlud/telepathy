use super::audio;
use crate::engine::media::connections::jitter_buffer::{
    AudioJitterBuffer, MAX_BUFFERED_FRAMES, seq_before,
};
use bytes::Bytes;
use std::time::Duration;
use tokio::time::Instant;

/// Ten milliseconds, the length of a frame at 48 kHz.
const FRAME: Duration = Duration::from_millis(10);

const DELAY: Duration = Duration::from_millis(50);

#[test]
fn stale_keepalive_rejects_restarted_sequence_number() {
    let mut jitter = AudioJitterBuffer::new(48_000);

    jitter.reset_after_keepalive(80);

    assert!(!jitter.insert_audio(0, Bytes::from_static(b"fresh call"), Instant::now()));
}

#[test]
fn keepalive_accepts_equal_floor_sequence_number() {
    // The keepalive carries the *next* audio sequence number, so the first
    // real frame after silence is allowed to arrive at exactly that floor.
    let mut jitter = AudioJitterBuffer::new(48_000);

    jitter.reset_after_keepalive(80);

    assert!(jitter.insert_audio(80, Bytes::from_static(b"fresh call"), Instant::now()));
}

#[test]
fn stale_keepalive_accepts_continued_sequence_number() {
    let mut jitter = AudioJitterBuffer::new(48_000);

    jitter.reset_after_keepalive(80);

    assert!(jitter.insert_audio(81, Bytes::from_static(b"fresh call"), Instant::now()));
}

/// Inserts packets at `now` that carry their own sequence number.
fn buffer(packets: &[u32], now: Instant) -> AudioJitterBuffer {
    let mut jitter = AudioJitterBuffer::new(48_000);
    for &seq in packets {
        assert!(jitter.insert_audio(seq, audio(seq), now), "packet {seq}");
    }
    jitter
}

#[test]
fn playout_starts_after_the_delay_and_follows_the_frame_length() {
    for first in [0, 100, u32::MAX] {
        let start = Instant::now();
        let second = first.wrapping_add(1);
        let mut jitter = buffer(&[first, second], start);

        assert_eq!(jitter.next_deadline(), Some(start + DELAY));
        assert_eq!(
            jitter.pop_due(start + DELAY - Duration::from_nanos(1)),
            None
        );
        assert_eq!(jitter.pop_due(start + DELAY), Some(Some(audio(first))));

        assert_eq!(jitter.next_deadline(), Some(start + DELAY + FRAME));
        assert_eq!(jitter.pop_due(start + DELAY), None);
        assert_eq!(
            jitter.pop_due(start + DELAY + FRAME),
            Some(Some(audio(second)))
        );

        // Silence is not loss.
        assert_eq!(jitter.next_deadline(), None);
        assert_eq!(jitter.pop_due(start + DELAY * 10), None);
    }
}

#[test]
fn a_gap_plays_as_one_missing_packet_each_and_late_packets_are_refused() {
    let start = Instant::now();
    let mut jitter = buffer(&[1, 4, 3], start);
    let end = start + Duration::from_secs(1);

    assert_eq!(jitter.pop_due(end), Some(Some(audio(1))));
    assert_eq!(jitter.pop_due(end), Some(None));
    for late in [1, 2] {
        assert!(
            !jitter.insert_audio(late, audio(late), end),
            "packet {late}"
        );
    }
    assert!(
        !jitter.insert_audio(4, audio(4), end),
        "packet 4 is buffered already"
    );
    assert_eq!(jitter.pop_due(end), Some(Some(audio(3))));
    assert_eq!(jitter.pop_due(end), Some(Some(audio(4))));
    assert_eq!(jitter.pop_due(end), None);

    // The buffer is idle now, and what was played stays obsolete.
    assert!(!jitter.insert_audio(4, audio(4), end));
    assert!(jitter.insert_audio(5, audio(5), end));
    assert_eq!(jitter.next_deadline(), Some(end + DELAY));
}

#[test]
fn a_jump_past_the_buffer_restarts_playout_at_the_new_packet() {
    let start = Instant::now();
    let later = start + Duration::from_millis(20);
    let end = start + Duration::from_secs(1);

    let mut buffered = buffer(&[10], start);
    assert!(buffered.insert_audio(10 + MAX_BUFFERED_FRAMES, audio(42), later));
    assert_eq!(buffered.next_deadline(), Some(start + DELAY));
    assert_eq!(buffered.pop_due(end), Some(Some(audio(10))));
    assert_eq!(buffered.pop_due(end), Some(None));

    let mut restarted = buffer(&[10], start);
    assert!(restarted.insert_audio(11 + MAX_BUFFERED_FRAMES, audio(43), later));
    assert_eq!(restarted.next_deadline(), Some(later + DELAY));
    assert_eq!(restarted.pop_due(end), Some(Some(audio(43))));
    assert_eq!(restarted.pop_due(end), None);
}

#[test]
fn a_keepalive_ends_the_talkspurt_unless_it_is_older_than_playout() {
    let start = Instant::now();
    let mut jitter = buffer(&[10, 11], start);

    for stale in [9, 10] {
        jitter.reset_after_keepalive(stale);
        assert_eq!(
            jitter.next_deadline(),
            Some(start + DELAY),
            "keepalive {stale}"
        );
    }

    jitter.reset_after_keepalive(12);
    assert_eq!(jitter.next_deadline(), None);
    assert_eq!(jitter.pop_due(start + DELAY * 10), None);
    assert!(!jitter.insert_audio(11, audio(11), start));
    // An older keepalive that arrives late does not lower the floor.
    jitter.reset_after_keepalive(5);
    assert!(!jitter.insert_audio(11, audio(11), start));
    assert!(jitter.insert_audio(12, audio(12), start));
}

/// Reordered, repeated and missing packets with keepalives in between, across the
/// wrap of the sequence number.
#[test]
fn playout_never_repeats_or_reorders_whatever_arrives() {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut below = |limit: u32| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % limit as u64) as u32
    };
    for _ in 0..300 {
        let mut jitter = AudioJitterBuffer::new(48_000);
        let mut now = Instant::now();
        let mut sent = u32::MAX - below(200);
        let mut played: Option<u32> = None;
        for _ in 0..400 {
            now += Duration::from_micros(below(12_000) as u64);
            match below(40) {
                0 => jitter.reset_after_keepalive(sent.wrapping_sub(below(6))),
                1 => sent = sent.wrapping_add(below(80)),
                _ => sent = sent.wrapping_add(1),
            }
            let seq = sent.wrapping_sub(below(8));
            jitter.insert_audio(seq, audio(seq), now);
            assert!(jitter.packets.len() <= MAX_BUFFERED_FRAMES as usize + 1);

            while let Some(due) = jitter.pop_due(now) {
                let Some(packet) = due else { continue };
                let seq = u32::from_be_bytes(packet[..].try_into().unwrap());
                assert!(
                    played.is_none_or(|played| seq_before(played, seq)),
                    "{seq} played after {played:?}"
                );
                played = Some(seq);
            }
            assert!(jitter.next_deadline().is_none_or(|deadline| deadline > now));
        }
        assert!(played.is_some());
    }
}
