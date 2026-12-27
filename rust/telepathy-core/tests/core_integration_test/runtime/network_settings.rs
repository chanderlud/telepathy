//! Network settings are applied whole, or not at all.

use crate::common::{
    CallbackSpec, ClientHarness, DEFAULT_SAMPLE_RATE, ManagerLifecycle, build_client_with,
    init_test_tracing, shared_relay_map,
};
use iroh::SecretKey;
use std::sync::Arc;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CodecConfig, NetworkSettings, NetworkSettingsField};

type Client = ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>;

async fn client(lifecycle: ManagerLifecycle) -> Client {
    init_test_tracing();
    let host = MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    );
    build_client_with(
        shared_relay_map(),
        SecretKey::generate(),
        Vec::new(),
        &CodecConfig::new(true, true, 5.0),
        host,
        Arc::default(),
        CallbackSpec {
            lifecycle,
            ..Default::default()
        },
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn valid_network_settings_are_applied_by_a_restart() {
    let client = client(ManagerLifecycle::RevisionCycles(2)).await;
    let wanted = NetworkSettings {
        bind_addresses: vec!["127.0.0.1".into()],
        ..client.telepathy.network_settings()
    };

    let applied = client
        .telepathy
        .apply_network_settings(wanted.clone())
        .await
        .expect("idle clients accept new settings");

    assert_eq!(applied.settings, wanted);
    assert_eq!(applied.connection_error, None);
    assert_eq!(client.telepathy.network_settings(), wanted);
    client.telepathy.shutdown().await;
}

/// The manager is held to one lifetime, so a restart would fail these two tests.
#[tokio::test(flavor = "multi_thread")]
async fn network_settings_are_refused_during_a_call_and_change_nothing() {
    let client = client(ManagerLifecycle::Single).await;
    let before = client.telepathy.network_settings();
    client.telepathy.join_room(Vec::new()).await.unwrap();

    let refused = client
        .telepathy
        .apply_network_settings(NetworkSettings {
            listen_port: 40_142,
            ..before.clone()
        })
        .await
        .expect_err("a restart would end the room");

    assert_eq!(refused.field, None, "no setting is at fault");
    assert_eq!(client.telepathy.network_settings(), before);
    client.telepathy.end_call().await;
    client.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn network_settings_that_cannot_be_read_change_nothing() {
    let client = client(ManagerLifecycle::Single).await;
    let before = client.telepathy.network_settings();

    let refused = client
        .telepathy
        .apply_network_settings(NetworkSettings {
            listen_port: 40_142,
            pkarr_relay: Some("pkarr.iroh.example".into()),
            ..before.clone()
        })
        .await
        .expect_err("the URL has no scheme");

    assert_eq!(refused.field, Some(NetworkSettingsField::PkarrRelay));
    assert_eq!(client.telepathy.network_settings(), before);
    client.telepathy.shutdown().await;
}

/// A user can enter the right relay while offline, so the settings are kept.
#[tokio::test(flavor = "multi_thread")]
async fn network_settings_that_cannot_connect_are_kept_and_say_why() {
    let client = client(ManagerLifecycle::Restartable).await;
    let wanted = NetworkSettings {
        relays: Some(vec!["https://127.0.0.1:9/".into()]),
        ..client.telepathy.network_settings()
    };

    let applied = client
        .telepathy
        .apply_network_settings(wanted.clone())
        .await
        .expect("the settings themselves are valid");

    assert!(applied.connection_error.is_some());
    assert_eq!(applied.settings, wanted);
    assert_eq!(client.telepathy.network_settings(), wanted);
    client.telepathy.shutdown().await;
}
