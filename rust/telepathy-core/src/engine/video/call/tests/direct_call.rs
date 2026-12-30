use crate::engine::call::slot::CallSlotState;
use crate::engine::directory::Admission;
use crate::engine::frontend_events::{EventAnswer, EventHandler};
use crate::engine::session::SessionState;
use crate::engine::video::call::{prepare_video_start, session_video};
use crate::overlay::Overlay;
use crate::types::{CodecConfig, NetworkConfig};
use crate::types::{ScreenshareConfig, VideoSource, VideoStartOutcome};
use std::sync::Arc;
use tokio::sync::oneshot;

#[tokio::test]
async fn video_start_requires_a_live_controller_for_the_active_generation() {
    use iroh::SecretKey;
    use telepathy_audio::devices::CpalAudioHost;

    let handle = crate::engine::TelepathyHandle::new(
        CpalAudioHost::new(),
        &NetworkConfig::default(),
        &ScreenshareConfig::default(),
        &Overlay::default(),
        &CodecConfig::default(),
        Arc::new(|_| Box::pin(async { Ok(()) }) as EventAnswer) as EventHandler,
    );
    let peer = SecretKey::generate().public();
    let state = Arc::new(SessionState::new(session_video(&handle.events, peer)));
    let (directory, task) = crate::engine::directory::DirectoryHandle::new(
        handle.call_slot.clone(),
        Arc::clone(&handle.audio),
    );
    tokio::spawn(task.run());
    handle
        .directories
        .install(&directory, iroh::SecretKey::generate().public());
    assert!(matches!(
        directory
            .admit(peer, Arc::clone(&state), true, Default::default())
            .await,
        Admission::Published { predecessor: None }
    ));
    assert!(
        handle
            .call_slot
            .try_acquire(CallSlotState::ActiveDirect, Some(peer))
    );

    // The audio controller has exited, but call teardown still owns the call slot.
    assert_eq!(
        handle
            .call_ports
            .request_video_source(&handle.screenshare_config, peer, VideoSource::Display)
            .await,
        VideoStartOutcome::NoSession
    );

    // Poll an actual start until preparation yields, then hang up and redial the same peer.
    let slot = &handle.call_slot;
    let first = slot.snapshot().id();
    let first_call = state.open_call_port(first);
    let commands = handle.call_ports.direct_video_commands(peer).await.unwrap();
    let (_prepared, preparing) = oneshot::channel();
    let starting = prepare_video_start(commands, async { preparing.await.unwrap() });
    tokio::pin!(starting);
    assert!(futures_util::poll!(&mut starting).is_pending());
    drop(first_call);
    assert!(slot.end(first, None));
    assert!(slot.try_acquire(CallSlotState::ActiveDirect, Some(peer)));
    let mut replacement = state.open_call_port(slot.snapshot().id());
    assert_eq!(starting.await, VideoStartOutcome::NoSession);
    assert!(matches!(
        replacement.video.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
}
