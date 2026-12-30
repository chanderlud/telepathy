//! A hang-up and a stopping share, which each wait for something that ends slowly.

use super::scripted_call::{DirectCall, write_message};
use crate::engine::call::slot::CallSlotState;
use crate::engine::error::ErrorKind;
use crate::engine::session::messages::ProtocolMessage;
use crate::engine::session::read_message;
use crate::engine::video::call::prepare_video_start;
use crate::engine::video::call::tests::display;
use crate::engine::video::{VideoControl, VideoMediaDescriptor, VideoSessionId};
use crate::types::{RecordingConfig, VideoStartOutcome, VideoUnavailable};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;
use tokio::sync::{Notify, oneshot};
use tokio::time::timeout;

/// Who stops the running share before the call is probed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum StoppedBy {
    Nobody,
    LocalUser,
    Peer,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Probe {
    Chat,
    HangUp,
}

/// Hanging up closes the call's port before the slot is released: a video
/// start still preparing its source and any later chat see an ended call.
#[tokio::test(flavor = "multi_thread")]
async fn hang_up_answers_a_blocked_video_start_and_closes_chat() {
    let call = DirectCall::connect(None).await;
    let port = call
        .handle
        .call_ports
        .open_port(call.client.id())
        .await
        .expect("the live call has a port");
    let (_prepared, preparing) = oneshot::channel::<
        std::result::Result<(RecordingConfig, VideoMediaDescriptor), VideoUnavailable>,
    >();
    let starting = tokio::spawn(prepare_video_start(port.video(), async move {
        preparing.await.expect("preparation stays pending")
    }));

    call.handle.end_call().await;

    assert!(
        !port.is_open(),
        "the port closes before the call releases its slot"
    );
    assert_eq!(
        call.handle.call_slot.current(),
        CallSlotState::Idle,
        "end_call returns once the call released its slot"
    );
    assert_eq!(
        timeout(Duration::from_secs(5), starting)
            .await
            .expect("the blocked start is answered")
            .unwrap(),
        VideoStartOutcome::NoSession
    );
    let mut late = call.handle.build_chat(
        &call.contact,
        "Bist du noch da? 📞".to_string(),
        vec![("noten.pdf".to_string(), vec![0x25, 0x50, 0x44, 0x46])],
    );
    let refused = call.handle.send_chat(&mut late).await;
    assert!(matches!(
        refused.map_err(|error| error.kind),
        Err(ErrorKind::NoActiveCall)
    ));
    assert_eq!(
        late.attachments[0].data,
        vec![0x25, 0x50, 0x44, 0x46],
        "a refused message keeps its attachment bytes"
    );
    call.finish().await;
}

/// A gated worker stands in for an FFmpeg process that is slow to exit. Returns whether
/// the probe reached the peer before the worker was released.
async fn probe_reaches_peer_while_worker_finishes(stopped_by: StoppedBy, probe: Probe) -> bool {
    let mut call = DirectCall::connect(None).await;
    let peer = call.client.id();
    let state = call.handle.directories.session(&peer).await.unwrap();
    let session_id = VideoSessionId::new();
    let launch = state
        .video
        .admit(session_id, display(1280, 720))
        .await
        .unwrap();
    let (cancelled, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let worker = {
        let (stop, cancelled, release) = (
            launch.cancellation().clone(),
            cancelled.clone(),
            release.clone(),
        );
        async move {
            stop.cancelled().await;
            cancelled.notify_one();
            release.notified().await;
            crate::types::VideoTerminalReason::Stopped
        }
    };
    assert!(state.video.install(&launch, worker).await);
    let identity = crate::types::VideoSessionIdentity {
        peer_id: peer.to_string(),
        session_id,
    };
    let DirectCall {
        handle,
        contact,
        send,
        recv,
        ..
    } = &mut call;
    if stopped_by == StoppedBy::Peer {
        let stop = VideoControl::stop(session_id, crate::types::VideoTerminalReason::Stopped);
        write_message(send, &ProtocolMessage::video(stop))
            .await
            .unwrap();
    }
    let released = AtomicBool::new(false);
    let stopping = async {
        if stopped_by == StoppedBy::LocalUser {
            handle.stop_video_source(identity).await;
            assert!(
                released.load(Relaxed),
                "the stop was answered while the share's process still ran"
            );
        }
    };
    let probing = async {
        if stopped_by != StoppedBy::Nobody {
            timeout(Duration::from_secs(10), cancelled.notified())
                .await
                .expect("the share is stopping");
        }
        let acting = async {
            match probe {
                Probe::Chat => {
                    let mut chat = handle.build_chat(contact, "Hörst du mich? 👋".into(), vec![]);
                    handle.send_chat(&mut chat).await.unwrap();
                }
                Probe::HangUp => handle.end_call().await,
            }
        };
        let observing = async {
            let observed = timeout(Duration::from_secs(10), async {
                loop {
                    match (
                        probe,
                        read_message(recv)
                            .await
                            .expect("the control stream is open"),
                    ) {
                        (Probe::Chat, ProtocolMessage::Chat { .. })
                        | (Probe::HangUp, ProtocolMessage::Goodbye { .. }) => break,
                        _ => {}
                    }
                }
            })
            .await;
            // In the failure case, let the blocked operation unwind before
            // checking whether the peer saw it in time.
            released.store(true, Relaxed);
            release.notify_one();
            observed.is_ok()
        };
        let ((), before_release) = tokio::join!(acting, observing);
        before_release
    };
    let ((), before_release) = tokio::join!(stopping, probing);
    if probe == Probe::Chat {
        call.finish().await;
    } else {
        call.close().await;
    }
    before_release
}

/// MEDIA-01: stopping a share must not hold up the rest of the call until the share's
/// process has exited.
#[tokio::test(flavor = "multi_thread")]
async fn media_01_a_stopping_share_holds_up_neither_chat_nor_a_hang_up() {
    for stopped_by in [StoppedBy::Nobody, StoppedBy::LocalUser, StoppedBy::Peer] {
        for probe in [Probe::Chat, Probe::HangUp] {
            assert!(
                probe_reaches_peer_while_worker_finishes(stopped_by, probe).await,
                "{probe:?} waited for the worker of a share stopped by {stopped_by:?}"
            );
        }
    }
}
