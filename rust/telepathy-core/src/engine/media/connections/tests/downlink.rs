use super::{audio, reserved};
use crate::engine::media::connections::audio_output;
use crate::engine::media::connections::packet::{HEADER_SIZE, KEEP_ALIVE_TAG, prepare_packet};
use crate::engine::tests::iroh_pair;
use bytes::Bytes;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use telepathy_audio::FRAME_SIZE;
use tokio_util::sync::CancellationToken;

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
    let (_route, sender) = tokio::sync::watch::channel(sender);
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
        send(&prepare_packet(reserved(&audio(seq)), seq, false));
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
    send(&prepare_packet(
        Bytes::from_static(&[KEEP_ALIVE_TAG]),
        20,
        true,
    ));
    for seq in [19, 20] {
        send_audio(seq);
    }
    assert_eq!(played.recv().await.unwrap(), audio(20));

    // An empty packet keeps its turn. The output processor refuses it and counts it.
    send(&prepare_packet(reserved(&[]), 21, false));
    send_audio(22);
    assert_eq!(played.recv().await.unwrap(), Bytes::new());
    assert_eq!(played.recv().await.unwrap(), audio(22));
    assert_eq!(loss.load(Relaxed), FRAME_SIZE);

    cancel.cancel();
    output.await.unwrap().unwrap();
}
