use super::*;
use telepathy_audio::io::StreamErrorCallback;

/// The limit of `LiveStream`, plus the stream that the call opened first.
const MOST_OPENINGS: usize = 6;

type Errors = std::sync::Mutex<Vec<StreamErrorCallback>>;

/// Reports what iOS does when a headset disconnects, from the newest stream.
fn invalidate(errors: &Errors) {
    let error = || CpalError::with_message(CpalErrorKind::StreamInvalidated, "Audio route changed");
    let mut errors = errors.lock().unwrap();
    let newest = errors.last_mut().expect("the stream is open");
    newest(error());
    newest(error());
}

#[tokio::test]
async fn the_peer_still_hears_a_microphone_that_was_invalidated() {
    let (_client, _server, connection, peer) = iroh_pair().await;
    let opening = Opening::new().await;
    let events = FrontendEvents::new(Arc::new(|_| Box::pin(async { Ok(()) })));
    let mut audio = opening
        .devices
        .start_call_audio(
            CallId(1),
            &opening.call_state,
            Some(&direct_session()),
            &opening.end_call,
            events,
        )
        .await
        .unwrap();
    audio.connect(&connection);
    peer.read_datagram().await.expect("the call sends audio");

    opening
        .devices
        .switch_input(Some("headset".into()))
        .await
        .unwrap();
    opening.host.settles_at(3, 2);
    invalidate(&opening.host.microphone_errors);
    opening.host.settles_at(4, 2);

    // The test microphone keeps real time, so the old stream left only a few frames.
    for frame in 0..50 {
        let packet = timeout(Duration::from_secs(10), peer.read_datagram())
            .await
            .unwrap_or_else(|_| panic!("the call fell silent after {frame} frames"))
            .unwrap();
        assert_eq!(packet.len(), 5 + 2 * FRAME_SIZE);
        assert_eq!(packet[4], 0, "the reopened stream still sends tagged PCM");
    }
    assert!(audio.stream_errors().try_recv().is_err());
    audio.stop().await.unwrap();
    opening.host.settles_at(4, 0);
}

#[tokio::test]
async fn a_speaker_that_was_invalidated_plays_again() {
    let opening = Opening::new().await;
    let mut audio = opening.start().await.unwrap();
    let frames = audio.output.sender().borrow().clone();

    invalidate(&opening.host.speaker_errors);
    opening.host.settles_at(3, 2);

    // The old stream takes one frame before it ends.
    for _ in 0..3 {
        frames.try_send(vec![0; 1 + 2 * FRAME_SIZE].into()).unwrap();
        let played = async {
            while !frames.is_empty() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        let played = timeout(Duration::from_secs(5), played).await;
        played.expect("nobody plays the frames");
    }
    assert!(audio.stream_errors().try_recv().is_err());
    audio.stop().await.unwrap();
    opening.host.settles_at(3, 0);
}

#[tokio::test]
async fn a_speaker_that_cannot_be_opened_again_ends_the_call() {
    let opening = Opening::new().await;
    let mut audio = opening.start().await.unwrap();

    opening.host.speaker_is_missing.store(true, Relaxed);
    invalidate(&opening.host.speaker_errors);

    let error = timeout(Duration::from_secs(10), audio.stream_errors().recv());
    let error = error.await.expect("the call goes on").unwrap();
    let message = CallEndMessage::from_stream_error(&error).into_string();
    assert_eq!(message, "Speaker error");
    audio.stop().await.unwrap();
    opening.host.settles_at(2, 0);
}

#[tokio::test]
async fn a_microphone_that_is_invalidated_each_time_ends_the_call() {
    let opening = Opening::new().await;
    let mut audio = opening.start().await.unwrap();

    for reopened in 1..MOST_OPENINGS {
        invalidate(&opening.host.microphone_errors);
        opening.host.settles_at(2 + reopened, 2);
        assert!(audio.stream_errors().try_recv().is_err());
    }
    invalidate(&opening.host.microphone_errors);

    let error = timeout(Duration::from_secs(10), audio.stream_errors().recv());
    let error = error.await.expect("the call goes on").unwrap();
    let message = CallEndMessage::from_stream_error(&error).into_string();
    assert_eq!(message, "Microphone error");
    audio.stop().await.unwrap();
}

/// The call ends while the new microphone opens, so nothing may keep it open.
#[tokio::test]
async fn a_call_that_ends_while_its_microphone_opens_again_closes_it() {
    let opening = Opening::new().await;
    let audio = opening.start().await.unwrap();
    opening.host.microphone.hold();
    invalidate(&opening.host.microphone_errors);
    opening.host.settles_at(2, 1);

    let stopping = tokio::spawn(audio.stop());
    tokio::task::yield_now().await;
    opening.host.microphone.release();

    stopping.await.unwrap().unwrap();
    opening.host.settles_at(3, 0);
    let unplugged = CpalError::with_message(CpalErrorKind::DeviceNotAvailable, "unplugged");
    let mut errors = opening.host.microphone_errors.lock().unwrap();
    errors.last_mut().unwrap()(unplugged);
    let ends_a_call = opening.end_call.notified().now_or_never();
    assert!(ends_a_call.is_none(), "the late microphone ended a call");
}

#[tokio::test]
async fn a_speaker_invalidated_during_a_switch_leaves_the_old_route_active() {
    let opening = Opening::new().await;
    let mut audio = opening.start().await.unwrap();
    let route = audio.output.sender();

    opening.host.invalidate_on_open.store(true, Relaxed);
    let result = opening.devices.switch_output(Some("headset".into())).await;
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("speaker disconnected")
    );
    opening.host.settles_at(3, 2);
    assert!(!route.has_changed().unwrap());
    assert!(audio.stream_errors().try_recv().is_err());

    opening.host.invalidate_on_open.store(false, Relaxed);
    opening
        .devices
        .switch_output(Some("headset".into()))
        .await
        .unwrap();
    opening.host.settles_at(4, 2);
    assert!(route.has_changed().unwrap());
    invalidate(&opening.host.speaker_errors);
    opening.host.settles_at(5, 2);
    assert!(audio.stream_errors().try_recv().is_err());
    audio.stop().await.unwrap();
    opening.host.settles_at(5, 0);
}

#[tokio::test]
async fn a_failed_reopen_cannot_replace_the_recovered_speaker() {
    let opening = Opening::new().await;
    let mut audio = opening.start().await.unwrap();
    opening
        .devices
        .switch_output(Some("headset".into()))
        .await
        .unwrap();
    opening.host.settles_at(3, 2);

    // The first retry reports an invalidation from inside the driver, then fails.
    opening.host.fail_next_speaker.store(true, Relaxed);
    invalidate(&opening.host.speaker_errors);
    opening.host.settles_at(4, 2);
    opening.devices.streams_closed().await;
    assert_eq!(opening.host.opened.load(Relaxed), 4);
    assert!(audio.stream_errors().try_recv().is_err());
    audio.stop().await.unwrap();
}
