use crate::internal::KEEP_ALIVE;
use crate::internal::error::Error;
use crate::internal::runtime::SoundBacklog;
use bytes::Bytes;
use iroh::endpoint::Connection;
use kanal::{AsyncReceiver, Sender};
use std::collections::BTreeMap;
use std::mem;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicU32, AtomicUsize};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::FRAME_SIZE;
use tokio::select;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, timeout};
use tokio_util::bytes::{Buf, BufMut};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::{std::Instant, tokio::timeout};

/// 4 bytes for sequence number
const HEADER_SIZE: usize = 4;
const JITTER_LATENCY_FRAMES: u32 = 5;
const MAX_BUFFERED_FRAMES: u32 = 32;
const KEEP_ALIVE_TAG: u8 = 1;
const KEEP_ALIVE_PACKET_SIZE: usize = HEADER_SIZE + 1;

pub(crate) type SharedConnections = Arc<RoomConnectionRegistry>;

/// Changes to a room's audio connections that the uplink has not applied yet. Connections
/// are told apart by [`Connection::stable_id`], a heap address that is unique only among
/// live connections. A removal therefore holds the `Connection`, which keeps a reconnect
/// from getting the same address.
#[derive(Default)]
pub(crate) struct RoomConnectionRegistry {
    /// Changes the uplink has not applied yet, oldest first. A member can leave and rejoin
    /// on one connection before the uplink sends again, so the order decides.
    changes: Mutex<Vec<LegChange>>,
}

impl RoomConnectionRegistry {
    pub(crate) fn push(&self, connection: Connection) {
        self.changes
            .lock()
            .unwrap()
            .push(LegChange::Added(connection));
    }

    pub(crate) fn remove(&self, connection: &Connection) {
        let mut changes = self.changes.lock().unwrap();
        // Only the removal matters now, so a muted room does not collect changes for a
        // member that keeps leaving and rejoining.
        changes.retain(|change| {
            let (LegChange::Added(changed) | LegChange::Removed(changed)) = change;
            changed.stable_id() != connection.stable_id()
        });
        changes.push(LegChange::Removed(connection.clone()));
    }

    fn take_changes(&self) -> Vec<LegChange> {
        mem::take(&mut *self.changes.lock().unwrap())
    }
}

enum LegChange {
    Added(Connection),
    Removed(Connection),
}

pub(crate) trait TelepathyConnection {
    fn send(&mut self, packet: &Bytes) -> usize;
}

/// A peer's connection and the sound that waits for it.
struct Leg {
    connection: Connection,
    backlog: SoundBacklog,
}

impl Leg {
    fn new(connection: Connection) -> Self {
        Self {
            connection,
            backlog: SoundBacklog::default(),
        }
    }

    /// Returns whether the connection is still usable. A frame is left out while older ones
    /// wait too long, and the listener hears that as loss.
    fn send(&mut self, packet: Bytes, is_keep_alive: bool) -> bool {
        if !is_keep_alive && self.backlog.is_full(&self.connection) {
            return self.connection.close_reason().is_none();
        }
        self.connection.send_datagram(packet).is_ok()
    }
}

pub(crate) struct ConstConnection {
    leg: Leg,

    sequence_number: Arc<AtomicU32>,
}

impl ConstConnection {
    pub(crate) fn new(connection: Connection, sequence_number: Arc<AtomicU32>) -> Self {
        Self {
            leg: Leg::new(connection),
            sequence_number,
        }
    }
}

impl TelepathyConnection for ConstConnection {
    fn send(&mut self, packet: &Bytes) -> usize {
        let is_keep_alive = is_keep_alive_payload(packet.as_ref());
        let sequence_number = if is_keep_alive {
            self.sequence_number.load(Relaxed)
        } else {
            self.sequence_number.fetch_add(1, Relaxed)
        };
        let packet = prepare_packet(packet, sequence_number, is_keep_alive);
        self.leg.send(packet, is_keep_alive) as usize
    }
}

pub(crate) struct DynamicConnection {
    new_connections: SharedConnections,

    legs: Vec<Leg>,

    /// One sequence for all room peers. A peer that joins late starts at a high number,
    /// so [`AudioJitterBuffer`] anchors playout at the first packet it sees.
    sequence_number: Arc<AtomicU32>,
}

impl TelepathyConnection for DynamicConnection {
    fn send(&mut self, packet: &Bytes) -> usize {
        for change in self.new_connections.take_changes() {
            match change {
                LegChange::Added(connection) => self.legs.push(Leg::new(connection)),
                LegChange::Removed(removed) => self
                    .legs
                    .retain(|leg| leg.connection.stable_id() != removed.stable_id()),
            }
        }
        if self.legs.is_empty() {
            return 0;
        }

        let is_keep_alive = is_keep_alive_payload(packet.as_ref());
        let sequence_number = self.sequence_number.load(Relaxed);
        // Every member gets the same packet, so it is built once and shared.
        let packet = prepare_packet(packet, sequence_number, is_keep_alive);
        self.legs.retain_mut(|leg| {
            let usable = leg.send(packet.clone(), is_keep_alive);
            if !usable {
                info!(
                    connection.id = leg.connection.stable_id(),
                    "audio_input dropping socket"
                );
            }
            usable
        });
        let successful_sends = self.legs.len();

        if successful_sends > 0 && !is_keep_alive {
            self.sequence_number.fetch_add(1, Relaxed);
        }
        successful_sends
    }
}

impl DynamicConnection {
    pub(crate) fn new(new_connections: SharedConnections, sequence_number: Arc<AtomicU32>) -> Self {
        Self {
            new_connections,
            legs: Vec::new(),
            sequence_number,
        }
    }
}

#[derive(Default)]
struct AudioJitterBuffer {
    packets: BTreeMap<u32, Bytes>,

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
    fn new(sample_rate: u32) -> Self {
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

    fn reset_after_keepalive(&mut self, sequence_floor: u32) {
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

    fn insert_audio(&mut self, seq: u32, payload: Bytes, now: Instant) -> bool {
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

    fn next_deadline(&self) -> Option<Instant> {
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
    fn pop_due(&mut self, now: Instant) -> Option<Option<Bytes>> {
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

pub(crate) async fn audio_input<S: TelepathyConnection>(
    input_receiver: AsyncReceiver<Bytes>,
    mut sockets: S,
    cancel: CancellationToken,
) -> Result<(), Error> {
    let keep_alive = Bytes::from_static(&[KEEP_ALIVE_TAG]);

    loop {
        let message = select! {
            message = timeout(KEEP_ALIVE, input_receiver.recv()) => message,
            _ = cancel.cancelled() => {
                debug!("audio_input ended with cancellation");
                break Ok(());
            }
        };

        match message {
            // send the frame to all connections, dropping any that error
            Ok(Ok(frame)) => sockets.send(&frame),
            Ok(_) => {
                debug!("audio_input ended with input shutdown");
                break Ok(());
            }
            // send keep alive during extended silence
            Err(_) => sockets.send(&keep_alive),
        };
    }
}

pub(crate) async fn audio_output(
    sender: Sender<Bytes>,
    connection: Connection,
    cancel: CancellationToken,
    loss: Arc<AtomicUsize>,
    sample_rate: u32,
) -> Result<(), Error> {
    let mut jitter = AudioJitterBuffer::new(sample_rate);
    let mut short_datagrams = 0_u64;

    let result = 'outer: loop {
        // First, emit everything whose playout deadline has arrived.
        while let Some(payload) = jitter.pop_due(Instant::now()) {
            match payload {
                Some(payload) => {
                    match sender.try_send(payload) {
                        Ok(true) => {}
                        // The output processor stalled for so long that its queue is full.
                        Ok(false) => {
                            loss.fetch_add(FRAME_SIZE, Relaxed);
                        }
                        Err(_) => {
                            info!("audio_output ended with closed channel");
                            break 'outer Ok(());
                        }
                    }
                }
                None => {
                    // We know a packet was missing because a later packet was buffered.
                    loss.fetch_add(FRAME_SIZE, Relaxed);
                }
            }
        }

        let maybe_message = if let Some(deadline) = jitter.next_deadline() {
            let wait = deadline.saturating_duration_since(Instant::now());

            select! {
                _ = cancel.cancelled() => {
                    debug!("audio_output ended with cancellation");
                    break Ok(());
                },
                result = timeout(wait, connection.read_datagram()) => {
                    result.ok()
                }
            }
        } else {
            select! {
                _ = cancel.cancelled() => {
                    debug!("audio_output ended with cancellation");
                    break Ok(());
                },
                message = connection.read_datagram() => Some(message),
            }
        };

        let Some(message) = maybe_message else {
            continue;
        };

        match message {
            Ok(mut message) => {
                let len = message.len();

                // Real audio packets always exceed the size KEEP_ALIVE_PACKET_SIZE
                if len == KEEP_ALIVE_PACKET_SIZE && message[0] == KEEP_ALIVE_TAG {
                    message.advance(1);
                    let sequence_floor = message.get_u32();
                    debug!("audio_output received keep alive");
                    jitter.reset_after_keepalive(sequence_floor);
                } else if len < HEADER_SIZE {
                    // The peer decides how many it sends, so only the first one is logged
                    // here and the total follows at the end.
                    if short_datagrams == 0 {
                        warn!(event = "audio_datagram_too_short", len);
                    }
                    short_datagrams += 1;
                } else {
                    let sequence_number = message.get_u32();
                    // A refused packet is no further loss. It was played already, or its
                    // gap was counted when its turn came.
                    jitter.insert_audio(sequence_number, message, Instant::now());
                }
            }
            Err(error) => {
                error!("audio_output error: {}", error);
                break Err(error.into());
            }
        }
    };
    if short_datagrams > 0 {
        warn!(event = "audio_datagrams_too_short", short_datagrams);
    }
    result
}

/// Builds the datagram for an audio frame or a keepalive. The buffer has the
/// exact size, because `Bytes` allocates again for a vector with spare capacity.
fn prepare_packet(payload: &[u8], sequence_number: u32, is_keep_alive: bool) -> Bytes {
    let total_size = if is_keep_alive {
        KEEP_ALIVE_PACKET_SIZE
    } else {
        HEADER_SIZE + payload.len()
    };

    let mut buf = Vec::with_capacity(total_size);
    if is_keep_alive {
        // A keepalive consumes no sequence number. It carries the next one as a floor, so
        // that the receiver drops stale packets of the previous talkspurt.
        buf.put_u8(KEEP_ALIVE_TAG);
        buf.put_u32(sequence_number);
    } else {
        // Write sequence number. bytes::BufMut::put_u32 uses big-endian/network order.
        buf.put_u32(sequence_number);
        buf.extend_from_slice(payload);
    }

    Bytes::from(buf)
}

fn is_keep_alive_payload(payload: &[u8]) -> bool {
    payload == [KEEP_ALIVE_TAG]
}

/// True when `a` is older than `b` under u32 sequence-number wraparound.
fn seq_before(a: u32, b: u32) -> bool {
    a != b && a.wrapping_sub(b) > 0x8000_0000
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::video::call::tests::iroh_pair;

    /// Ten milliseconds, the length of a frame at 48 kHz.
    const FRAME: Duration = Duration::from_millis(10);
    const DELAY: Duration = Duration::from_millis(50);

    /// Records what `audio_input` sends.
    struct Uplink(kanal::Sender<Bytes>);

    impl TelepathyConnection for Uplink {
        fn send(&mut self, packet: &Bytes) -> usize {
            self.0.send(packet.clone()).unwrap();
            1
        }
    }

    /// Older versions of the app read these bytes.
    #[test]
    fn datagrams_keep_their_layout() {
        let sequence_number = 0x0102_0304;

        let audio = prepare_packet(b"seq", sequence_number, false);
        assert_eq!(&audio[..], [1, 2, 3, 4, b's', b'e', b'q']);

        let keep_alive = prepare_packet(&[KEEP_ALIVE_TAG], sequence_number, true);
        assert_eq!(&keep_alive[..], [KEEP_ALIVE_TAG, 1, 2, 3, 4]);
    }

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
    fn audio(seq: u32) -> Bytes {
        Bytes::copy_from_slice(&seq.to_be_bytes())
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

    #[tokio::test]
    async fn packets_that_are_not_played_count_as_lost_once() {
        // At this rate a frame takes 100 ms and playout starts after 500 ms, so that the
        // packets of one burst arrive together on a busy machine.
        const SAMPLE_RATE: u32 = 4_800;
        let (_client, _server, connection, peer) = iroh_pair().await;
        let (sender, played) = kanal::unbounded();
        let played = played.to_async();
        let cancel = CancellationToken::new();
        let loss = Arc::new(AtomicUsize::new(0));
        let output = tokio::spawn(audio_output(
            sender,
            connection,
            cancel.clone(),
            loss.clone(),
            SAMPLE_RATE,
        ));
        let send = |datagram: &[u8]| {
            peer.send_datagram(Bytes::copy_from_slice(datagram))
                .unwrap()
        };
        let send_audio = |seq: u32| {
            send(&prepare_packet(&audio(seq), seq, false));
        };

        // Packet 11 is missing. Packet 12 arrives twice, and neither are the two short
        // datagrams audio.
        send(&[]);
        send(&[0; HEADER_SIZE - 1]);
        for seq in [10, 12, 12] {
            send_audio(seq);
        }
        assert_eq!(played.recv().await.unwrap(), audio(10));
        assert_eq!(played.recv().await.unwrap(), audio(12));
        assert_eq!(loss.load(Relaxed), FRAME_SIZE);

        // Packet 11 comes too late, and the others were played.
        for seq in [11, 10, 12, 13] {
            send_audio(seq);
        }
        assert_eq!(played.recv().await.unwrap(), audio(13));
        assert_eq!(loss.load(Relaxed), FRAME_SIZE);

        // A keepalive for 20 makes what came before it obsolete.
        send(&prepare_packet(&[KEEP_ALIVE_TAG], 20, true));
        for seq in [19, 20] {
            send_audio(seq);
        }
        assert_eq!(played.recv().await.unwrap(), audio(20));

        // An empty packet keeps its turn. The output processor refuses it and counts it.
        send(&prepare_packet(&[], 21, false));
        send_audio(22);
        assert_eq!(played.recv().await.unwrap(), Bytes::new());
        assert_eq!(played.recv().await.unwrap(), audio(22));
        assert_eq!(loss.load(Relaxed), FRAME_SIZE);

        cancel.cancel();
        output.await.unwrap().unwrap();
    }

    fn drain(sent: &kanal::Receiver<Bytes>) -> Vec<Bytes> {
        std::iter::from_fn(|| sent.try_recv().ok().flatten()).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn silence_is_bridged_with_keepalives_until_the_input_closes() {
        let (frames, input) = kanal::unbounded_async();
        let (uplink, sent) = kanal::unbounded();
        let worker = tokio::spawn(audio_input(input, Uplink(uplink), CancellationToken::new()));

        frames.send(audio(1)).await.unwrap();
        tokio::time::sleep(KEEP_ALIVE - Duration::from_millis(1)).await;
        assert_eq!(drain(&sent), [audio(1)]);
        tokio::time::sleep(KEEP_ALIVE).await;
        assert_eq!(drain(&sent), [Bytes::from_static(&[KEEP_ALIVE_TAG])]);

        frames.send(audio(2)).await.unwrap();
        drop(frames);
        worker.await.unwrap().unwrap();
        assert_eq!(drain(&sent), [audio(2)]);
    }

    #[tokio::test]
    async fn a_keepalive_announces_the_next_sequence_number_and_uses_none() {
        let (_client, _server, connection, peer) = iroh_pair().await;
        let sequence = Arc::new(AtomicU32::new(u32::MAX));
        let mut uplink = ConstConnection::new(connection, sequence);

        for packet in [&b"one"[..], &[KEEP_ALIVE_TAG], b"two"] {
            assert_eq!(uplink.send(&Bytes::from_static(packet)), 1);
        }

        for expected in [
            &[255, 255, 255, 255, b'o', b'n', b'e'][..],
            &[KEEP_ALIVE_TAG, 0, 0, 0, 0],
            &[0, 0, 0, 0, b't', b'w', b'o'],
        ] {
            assert_eq!(&peer.read_datagram().await.unwrap()[..], expected);
        }
    }

    /// A member's changes apply in order, and every member gets the same packet.
    #[tokio::test]
    async fn a_room_uplink_follows_its_members() {
        let (_client_a, _server_a, to_a, at_a) = iroh_pair().await;
        let (_client_b, _server_b, to_b, at_b) = iroh_pair().await;
        let members = SharedConnections::default();
        let sequence = Arc::new(AtomicU32::new(7));
        let mut uplink = DynamicConnection::new(members.clone(), sequence.clone());
        let frame = Bytes::from_static(b"frame");

        assert_eq!(uplink.send(&frame), 0);
        assert_eq!(sequence.load(Relaxed), 7, "nobody was sent this frame");

        members.push(to_a.clone());
        members.push(to_b.clone());
        assert_eq!(uplink.send(&frame), 2);
        let packet = prepare_packet(&frame, 7, false);
        assert_eq!(at_a.read_datagram().await.unwrap(), packet);
        assert_eq!(at_b.read_datagram().await.unwrap(), packet);

        // A left and came back on the same connection, and B left.
        members.remove(&to_a);
        members.push(to_a.clone());
        members.remove(&to_b);
        assert_eq!(uplink.send(&Bytes::from_static(&[KEEP_ALIVE_TAG])), 1);
        assert_eq!(sequence.load(Relaxed), 8, "a keepalive uses no number");
        assert_eq!(uplink.send(&frame), 1);
        assert_eq!(
            at_a.read_datagram().await.unwrap(),
            prepare_packet(&[KEEP_ALIVE_TAG], 8, true)
        );
        assert_eq!(
            at_a.read_datagram().await.unwrap(),
            prepare_packet(&frame, 8, false)
        );

        // B joins and A leaves before the next frame. A's removal must not undo B's join.
        members.push(to_b.clone());
        members.remove(&to_a);
        assert_eq!(uplink.send(&frame), 1);
        assert_eq!(
            at_b.read_datagram().await.unwrap(),
            prepare_packet(&frame, 9, false)
        );
        members.push(to_a.clone());
        members.remove(&to_b);

        // A connection that fails is dropped without a removal.
        members.push(to_b.clone());
        to_a.close(0_u32.into(), b"");
        assert_eq!(uplink.send(&frame), 1);
        assert_eq!(
            at_b.read_datagram().await.unwrap(),
            prepare_packet(&frame, 10, false)
        );

        to_b.close(0_u32.into(), b"");
        assert_eq!(uplink.send(&frame), 0);
        assert_eq!(sequence.load(Relaxed), 11, "nobody was sent this frame");
    }
}
