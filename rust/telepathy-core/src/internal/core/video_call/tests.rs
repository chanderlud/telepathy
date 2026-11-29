use super::*;
#[cfg(feature = "native")]
use crate::{
    overlay::Overlay,
    types::{CodecConfig, NetworkConfig},
};
#[cfg(feature = "native")]
use iroh::SecretKey;
use std::time::Duration;
#[cfg(feature = "native")]
use tokio::sync::mpsc::channel;
#[cfg(feature = "native")]
#[tokio::test]
async fn video_start_requires_a_live_controller_for_the_active_generation() {
    use crate::native::NativeCallbacks;
    use crate::types::{VideoSource, VideoStartOutcome};
    use telepathy_audio::devices::CpalAudioHost;

    let core = TelepathyCore::new(
        CpalAudioHost::new(),
        &NetworkConfig::default(),
        &ScreenshareConfig::default(),
        &Overlay::default(),
        &CodecConfig::default(),
        NativeCallbacks::new(
            |_, _, _, _| {},
            |_| Box::pin(async { None }),
            |_| Box::pin(async {}),
            |_| Box::pin(async {}),
            |_| Box::pin(async { Vec::new() }),
            |_| Box::pin(async {}),
            |_| Box::pin(async {}),
            |_| Box::pin(async {}),
            |_| Box::pin(async {}),
        ),
    );
    let peer = SecretKey::generate().public();
    let (messages, _receiver) = channel(8);
    let state = Arc::new(SessionState::new(&messages, core.session_video_slot(peer)));
    core.session_states
        .write()
        .await
        .insert(peer, Arc::clone(&state));
    assert!(
        core.core_state
            .call_slot
            .try_acquire(CallSlotState::ActiveDirect, Some(peer))
            .unwrap()
    );

    // The audio controller has exited, but call teardown still owns the call slot.
    assert_eq!(
        core.request_video_source(peer, VideoSource::Display).await,
        VideoStartOutcome::NoSession
    );

    // Poll an actual start until preparation yields, then hang up and redial the same peer.
    let slot = &core.core_state.call_slot;
    let first = slot.snapshot().unwrap();
    let first_controller = state.open_video_commands(first).await;
    let commands = core.direct_video_commands(peer).await.unwrap();
    let (_prepared, preparing) = oneshot::channel();
    let starting = prepare_video_start(commands, async { preparing.await.unwrap() });
    tokio::pin!(starting);
    assert!(futures_util::poll!(&mut starting).is_pending());
    drop(first_controller);
    assert!(slot.release_if_match(first).unwrap());
    assert!(
        slot.try_acquire(CallSlotState::ActiveDirect, Some(peer))
            .unwrap()
    );
    let mut replacement = state.open_video_commands(slot.snapshot().unwrap()).await;
    assert_eq!(starting.await, VideoStartOutcome::NoSession);
    assert!(matches!(
        replacement.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
}

#[tokio::test]
async fn aborted_preparation_drops_the_probe_without_submitting_a_start() {
    let (prepared, preparing) = oneshot::channel();
    let (commands, mut receiver) = tokio::sync::mpsc::channel(1);
    let mut starting = Box::pin(prepare_video_start(commands.clone(), async {
        preparing.await.unwrap()
    }));
    assert!(futures_util::poll!(&mut starting).is_pending());
    drop(starting);
    assert!(prepared.is_closed());
    assert!(matches!(
        receiver.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
}

async fn iroh_pair() -> (iroh::Endpoint, iroh::Endpoint, Connection, Connection) {
    let server = iroh::Endpoint::builder(iroh::endpoint::presets::N0)
        .relay_mode(iroh::RelayMode::Disabled)
        .alpns(vec![crate::internal::ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let client = iroh::Endpoint::builder(iroh::endpoint::presets::N0)
        .relay_mode(iroh::RelayMode::Disabled)
        .bind()
        .await
        .unwrap();
    let (connection, inbound) = tokio::join!(
        client.connect(server.addr(), crate::internal::ALPN),
        async { server.accept().await.unwrap().await }
    );
    (client, server, connection.unwrap(), inbound.unwrap())
}

#[tokio::test]
async fn abandoned_offer_and_pre_ready_stop_cannot_launch_video() {
    use crate::internal::video::{
        VideoCodec, VideoMediaDescriptor,
        platform::{Device, Encoder},
    };
    use crate::types::VideoPhase;
    let (client, server, connection, _inbound) = iroh_pair().await;
    let peer = server.id();
    let (messages, _chat) = tokio::sync::mpsc::channel(8);
    let (events, mut lifecycle) = unbounded_channel();
    let state = SessionState::new(&messages, VideoSlot::new(peer.to_string(), events));
    let config = ScreenshareConfig::default();
    let owner = CallSlotSnapshot {
        state: CallSlotState::ActiveDirect,
        direct_peer: Some(peer),
        generation: 1,
    };
    let mut video = CallVideo::new(&state, &config, &connection, owner, false).await;
    let descriptor = VideoMediaDescriptor::display(VideoCodec::H264, 1280, 720);
    let (attempt, _) = video.slot.start_local(descriptor).await.unwrap();
    let waiting = WaitingVideoSender {
        attempt,
        config: RecordingConfig {
            encoder: Encoder::Libx264,
            device: Device::GdiGrab,
            bitrate: 2500000,
            framerate: 30,
            height: Some(720),
        },
        deadline: Instant::now() + VIDEO_NEGOTIATION_TIMEOUT,
    };
    let (result, caller) = oneshot::channel();
    drop(caller); // The offer reached the wire while the start caller was being cancelled.
    let stop = VideoControl::stop(attempt.session_id(), VideoTerminalReason::Stopped);
    assert_eq!(video.confirm_offer(peer, waiting, result).await, Some(stop));
    assert_eq!(
        video
            .receive(VideoControl::ready(attempt.session_id()))
            .await,
        None
    );
    assert_eq!(lifecycle.try_recv().unwrap().phase, VideoPhase::Offering);
    assert_eq!(lifecycle.try_recv().unwrap().phase, VideoPhase::Terminal);

    let remote = VideoSessionId::new();
    assert_eq!(
        video.receive(VideoControl::offer(remote, descriptor)).await,
        None
    );
    assert_eq!(
        video
            .receive(VideoControl::stop(remote, VideoTerminalReason::Stopped))
            .await,
        None
    );
    assert!(futures_util::poll!(Box::pin(video.next_action())).is_pending());
    assert!(lifecycle.try_recv().is_err());
    connection.close(0u32.into(), b"finished");
    client.close().await;
    server.close().await;
}

#[tokio::test]
async fn video_negotiation_deadline_survives_non_progress_messages() {
    let deadline = Some(Instant::now() + Duration::from_millis(50));
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let traffic = tokio::spawn(async move {
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(5)).await;
            sender.send(ProtocolMessage::KeepAlive).unwrap();
        }
    });
    let mut messages = 0;

    loop {
        tokio::select! {
            _ = wait_for_video_negotiation_deadline(deadline) => break,
            Some(_) = receiver.recv() => {
                messages += 1;
            },
        }
    }

    assert!(
        messages > 1,
        "non-progress traffic must arrive before expiry"
    );
    assert!(
        messages < 20,
        "non-progress traffic must not postpone expiry"
    );
    traffic.abort();
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[tokio::test]
async fn video_startup_with_preamble_but_no_media_obeys_the_attempt_deadline() {
    use crate::internal::video::{
        VideoCodec, VideoMediaDescriptor, platform::Decoder, transport::write_preamble,
    };
    use crate::types::VideoPhase;
    let (client, server, remote_connection, local_connection) = iroh_pair().await;
    let peer = client.id();
    let (messages, _chat) = tokio::sync::mpsc::channel(8);
    let (events, mut lifecycle) = unbounded_channel();
    let state = SessionState::new(&messages, VideoSlot::new(peer.to_string(), events));
    let config = ScreenshareConfig::default();
    let owner = CallSlotSnapshot {
        state: CallSlotState::ActiveDirect,
        direct_peer: Some(peer),
        generation: 1,
    };
    let mut video = CallVideo::new(&state, &config, &local_connection, owner, false).await;
    let descriptor = VideoMediaDescriptor::display(VideoCodec::H264, 1280, 720);

    for reason in [VideoTerminalReason::Failed, VideoTerminalReason::Stopped] {
        let id = VideoSessionId::new();
        let mut stream = remote_connection.open_uni().await.unwrap();
        write_preamble(&mut stream, VideoPreamble::new(id, descriptor))
            .await
            .unwrap();
        let VideoControl::Offer(offer) = VideoControl::offer(id, descriptor) else {
            unreachable!()
        };
        let reply = video
            .finish_admission(
                offer,
                Instant::now() + Duration::from_secs(1),
                Ok(PlaybackConfig::new(Decoder::H264, 800, 600)),
            )
            .await;
        assert_eq!(reply, VideoControl::ready(id));
        assert_eq!(lifecycle.recv().await.unwrap().phase, VideoPhase::Starting);
        if reason == VideoTerminalReason::Stopped {
            video.receive(VideoControl::stop(id, reason)).await;
        }
        // Keep the media stream open until the receiver finishes without receiving a first frame.
        let terminal = tokio::time::timeout(Duration::from_secs(4), lifecycle.recv())
            .await
            .expect("startup must finish within the original negotiation budget")
            .unwrap();
        assert_eq!(terminal.identity.session_id, id);
        assert_eq!(terminal.phase, VideoPhase::Terminal);
        assert_eq!(terminal.terminal_reason, Some(reason));
        drop(stream);
    }
    local_connection.close(0u32.into(), b"finished");
    client.close().await;
    server.close().await;
}
