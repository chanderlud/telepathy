//! The API of the Flutter app while there is no call, and with values that the core refuses.

use std::time::Duration;
use telepathy_core::flutter::Telepathy;
use telepathy_core::flutter::peer_ids::generate_keys;
use telepathy_core::overlay::Overlay;
use telepathy_core::player::SoundPlayer;
use telepathy_core::types::{
    CodecConfig, Contact, CoreEvent, IDENTITY_KEY_LENGTH_MESSAGE, ManagerState, NetworkSettings,
    NetworkSettingsField, ScreenshareConfig, VideoSessionId, VideoSessionIdentity, VideoSource,
    VideoStartOutcome, VideoStopOutcome,
};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::timeout;

/// Settings that keep the endpoint on this machine.
fn loopback() -> NetworkSettings {
    NetworkSettings {
        bind_addresses: vec!["127.0.0.1".into()],
        relays: Some(Vec::new()),
        pkarr_relay: Some("http://127.0.0.1:1/".into()),
        ..Default::default()
    }
}

fn telepathy(settings: NetworkSettings) -> (Telepathy, UnboundedReceiver<CoreEvent>) {
    let (events, observed) = unbounded_channel();
    let telepathy = Telepathy::new(
        SoundPlayer::new(0.0).host(),
        settings,
        &ScreenshareConfig::default(),
        &Overlay::default(),
        CodecConfig::default(),
        move |event| {
            let _ = events.send(event);
            Box::pin(async { Ok(()) })
        },
    );
    (telepathy, observed)
}

fn contact() -> Contact {
    let (peer_id, _) = generate_keys();
    Contact::new("Mirela Pană".into(), peer_id).unwrap()
}

/// Everything the frontend can ask about a call while there cannot be one.
async fn no_call_answers(telepathy: &Telepathy) {
    let contact = contact();
    assert!(!telepathy.answer_call(1, true));
    assert_eq!(
        telepathy
            .request_video_source(&contact, VideoSource::Display)
            .await,
        VideoStartOutcome::NoSession
    );
    for peer_id in [contact.peer_id(), "nobody".into(), String::new()] {
        let identity = VideoSessionIdentity {
            peer_id,
            session_id: VideoSessionId([7; 16]),
        };
        assert_eq!(
            telepathy.stop_video_source(identity).await,
            VideoStopOutcome::NotFound
        );
    }
    let mut message = telepathy.build_chat(
        &contact,
        "Bună — ești acolo?".into(),
        vec![("notă.txt".into(), b"la 18:30".to_vec())],
    );
    assert_eq!(message.text, "Bună — ești acolo?");
    assert!(telepathy.send_chat(&mut message).await.is_err());
    assert_eq!(
        message.attachments(),
        [("notă.txt".into(), b"la 18:30".to_vec())],
        "a message that was not sent keeps its files"
    );
    telepathy.end_call(None).await;
    telepathy.end_call(Some(9)).await;
    telepathy.stop_session(&contact).await;

    let operation = telepathy.new_start_operation();
    operation.cancel();
    assert_eq!(
        telepathy.start_call(&contact, &operation).await.unwrap(),
        None
    );
    let members = vec![contact.peer_id()];
    assert_eq!(
        telepathy.join_room(members, &operation).await.unwrap(),
        None
    );
}

#[tokio::test]
async fn calls_before_the_start_and_after_the_shutdown_are_answered() {
    let (telepathy, mut events) = telepathy(loopback());
    timeout(Duration::from_secs(10), no_call_answers(&telepathy))
        .await
        .expect("nothing waits for a manager that was never started");
    let (_, key) = generate_keys();
    telepathy
        .set_identity(key, vec![contact()], Vec::new())
        .await
        .unwrap();
    telepathy.start_manager().await;
    let mut wait_for = async |expected: fn(&ManagerState) -> bool| {
        timeout(Duration::from_secs(20), async {
            while !matches!(events.recv().await, Some(CoreEvent::Manager(state)) if expected(&state))
            {
            }
        })
        .await
        .expect("the manager reports its state")
    };
    // Without a relay the manager never becomes active, so this shuts it down while it starts.
    wait_for(|state| matches!(state, ManagerState::Starting)).await;

    for _ in 0..2 {
        timeout(Duration::from_secs(20), telepathy.shutdown())
            .await
            .expect("a second shutdown returns too");
    }

    wait_for(|state| matches!(state, ManagerState::Stopped)).await;
    timeout(Duration::from_secs(10), async {
        no_call_answers(&telepathy).await;
        let operation = telepathy.new_start_operation();
        let contact = contact();
        assert!(telepathy.start_call(&contact, &operation).await.is_err());
        assert!(
            telepathy
                .join_room(vec![contact.peer_id()], &operation)
                .await
                .is_err()
        );
        assert!(telepathy.start_session(&contact).await.is_err());
        assert!(telepathy.audio_test().await.is_err());
        assert!(telepathy.restart_manager().await.is_err());
        telepathy.start_manager().await;
    })
    .await
    .expect("nothing waits for a manager that has stopped");
}

#[tokio::test]
async fn values_the_core_cannot_use_are_refused() {
    let (telepathy, _events) = telepathy(loopback());
    for length in [0, 31, 33] {
        let key = vec![1; length];
        let identity = telepathy
            .set_identity(key.clone(), Vec::new(), Vec::new())
            .await;
        assert_eq!(identity.unwrap_err().message, IDENTITY_KEY_LENGTH_MESSAGE);
        let switch = telepathy
            .prepare_identity_switch(key, Vec::new(), Vec::new())
            .await;
        assert_eq!(switch.err().unwrap().message, IDENTITY_KEY_LENGTH_MESSAGE);
    }
    assert!(
        telepathy
            .set_model(Some(b"not a model".to_vec()))
            .await
            .is_err()
    );
    assert!(telepathy.set_model(None).await.is_ok());
    assert!(
        telepathy
            .set_custom_ringtone(Some(b"not a ringtone".to_vec()))
            .is_err()
    );
    assert!(telepathy.set_custom_ringtone(None).is_ok());
}

#[tokio::test]
async fn stored_network_settings_that_cannot_be_read_are_replaced_by_the_defaults() {
    let (with_readable_settings, _events) = telepathy(loopback());
    assert_eq!(with_readable_settings.network_settings(), loopback());
    let (telepathy, _events) = telepathy(NetworkSettings {
        bind_addresses: vec!["localhost".into()],
        listen_port: 40_142,
        ..loopback()
    });
    assert_eq!(telepathy.network_settings(), NetworkSettings::default());

    let refused = telepathy
        .apply_network_settings(NetworkSettings {
            pkarr_relay: Some("pkarr".into()),
            ..loopback()
        })
        .await
        .unwrap_err();

    assert_eq!(refused.field, Some(NetworkSettingsField::PkarrRelay));
    assert_eq!(telepathy.network_settings(), NetworkSettings::default());
}
