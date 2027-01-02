use super::audio;
use super::reserved;
use crate::engine::KEEP_ALIVE;
use crate::engine::media::connections::packet::{KEEP_ALIVE_TAG, prepare_packet};
use crate::engine::media::connections::{
    ConstConnection, DynamicConnection, SharedConnections, TelepathyConnection, audio_input,
};
use crate::engine::tests::iroh_pair;
use bytes::Bytes;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Records what `audio_input` sends.
struct Uplink(kanal::Sender<Bytes>);

impl TelepathyConnection for Uplink {
    fn send(&mut self, packet: Bytes) -> usize {
        self.0.send(packet).unwrap();
        1
    }
}

#[test]
fn datagrams_keep_their_layout() {
    let sequence_number = 0x0102_0304;

    let frame = reserved(b"seq");
    let allocation = frame.as_ptr();
    let audio = prepare_packet(frame, sequence_number, false);
    assert_eq!(audio.as_ptr(), allocation);
    assert_eq!(&audio[..], [1, 2, 3, 4, b's', b'e', b'q']);

    let keep_alive = prepare_packet(Bytes::from_static(&[KEEP_ALIVE_TAG]), sequence_number, true);
    assert_eq!(&keep_alive[..], [KEEP_ALIVE_TAG, 1, 2, 3, 4]);
}

fn drain(sent: &kanal::Receiver<Bytes>) -> Vec<Bytes> {
    std::iter::from_fn(|| sent.try_recv().ok().flatten()).collect()
}

#[tokio::test(start_paused = true)]
async fn silence_is_bridged_with_keepalives_until_the_input_closes() {
    let (frames, input) = kanal::unbounded_async();
    let (uplink, sent) = kanal::unbounded();
    let (route, changes) = tokio::sync::watch::channel(input);
    let input = crate::engine::media::devices::InputRoute::new(changes);
    let worker = tokio::spawn(audio_input(input, Uplink(uplink), CancellationToken::new()));

    frames.send(audio(1)).await.unwrap();
    tokio::time::sleep(KEEP_ALIVE - Duration::from_millis(1)).await;
    assert_eq!(drain(&sent), [audio(1)]);
    tokio::time::sleep(KEEP_ALIVE).await;
    assert_eq!(drain(&sent), [Bytes::from_static(&[KEEP_ALIVE_TAG])]);

    frames.send(audio(2)).await.unwrap();
    drop(frames);
    assert_eq!(sent.as_async().recv().await.unwrap(), audio(2));
    let (new_frames, replacement) = kanal::unbounded_async();
    route.send_replace(replacement);
    new_frames.send(audio(3)).await.unwrap();
    assert_eq!(sent.as_async().recv().await.unwrap(), audio(3));
    drop(route);
    worker.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_keepalive_announces_the_next_sequence_number_and_uses_none() {
    let (_client, _server, connection, peer) = iroh_pair().await;
    let sequence = Arc::new(AtomicU32::new(u32::MAX));
    let mut uplink = ConstConnection::new(connection, sequence);

    for packet in [
        reserved(b"one"),
        Bytes::from_static(&[KEEP_ALIVE_TAG]),
        reserved(b"two"),
    ] {
        assert_eq!(uplink.send(packet), 1);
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
    let frame = reserved(b"frame");

    assert_eq!(uplink.send(frame.clone()), 0);
    assert_eq!(sequence.load(Relaxed), 7, "nobody was sent this frame");

    members.push(to_a.clone());
    members.push(to_b.clone());
    assert_eq!(uplink.send(frame.clone()), 2);
    let packet = prepare_packet(frame.clone(), 7, false);
    assert_eq!(at_a.read_datagram().await.unwrap(), packet);
    assert_eq!(at_b.read_datagram().await.unwrap(), packet);

    // A left and came back on the same connection, and B left.
    members.remove(&to_a);
    members.push(to_a.clone());
    members.remove(&to_b);
    assert_eq!(uplink.send(Bytes::from_static(&[KEEP_ALIVE_TAG])), 1);
    assert_eq!(sequence.load(Relaxed), 8, "a keepalive uses no number");
    assert_eq!(uplink.send(frame.clone()), 1);
    assert_eq!(
        at_a.read_datagram().await.unwrap(),
        prepare_packet(Bytes::from_static(&[KEEP_ALIVE_TAG]), 8, true)
    );
    assert_eq!(
        at_a.read_datagram().await.unwrap(),
        prepare_packet(frame.clone(), 8, false)
    );

    // B joins and A leaves before the next frame. A's removal must not undo B's join.
    members.push(to_b.clone());
    members.remove(&to_a);
    assert_eq!(uplink.send(frame.clone()), 1);
    assert_eq!(
        at_b.read_datagram().await.unwrap(),
        prepare_packet(frame.clone(), 9, false)
    );
    members.push(to_a.clone());
    members.remove(&to_b);

    // A connection that fails is dropped without a removal.
    members.push(to_b.clone());
    to_a.close(0_u32.into(), b"");
    assert_eq!(uplink.send(frame.clone()), 1);
    assert_eq!(
        at_b.read_datagram().await.unwrap(),
        prepare_packet(frame.clone(), 10, false)
    );

    to_b.close(0_u32.into(), b"");
    assert_eq!(uplink.send(frame.clone()), 0);
    assert_eq!(sequence.load(Relaxed), 11, "nobody was sent this frame");
}
