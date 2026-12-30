//! Network settings are applied whole, or not at all.

use crate::common::{
    CallbackSpec, ClientHarness, DEFAULT_SAMPLE_RATE, ManagerLifecycle, build_client_with,
    init_test_tracing, loopback, shared_relay_map,
};
use iroh::SecretKey;
use std::sync::{Arc, Barrier};
use std::time::Duration;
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

/// A UDP port on loopback that nothing used a moment ago. Every client already binds
/// loopback, so a change of settings varies the port.
fn free_loopback_port() -> u16 {
    let socket = std::net::UdpSocket::bind((loopback(), 0)).expect("bind a loopback port");
    socket.local_addr().expect("the bound address").port()
}

#[tokio::test(flavor = "multi_thread")]
async fn valid_network_settings_are_applied_by_a_restart() {
    let client = client(ManagerLifecycle::RevisionCycles(2)).await;
    let initial = client.telepathy.network_settings();
    let wanted = NetworkSettings {
        listen_port: free_loopback_port(),
        ..initial.clone()
    };
    assert_ne!(wanted, initial, "precondition: the settings change");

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

/// Both saves are refused, so neither may leave its settings behind, however they overlap.
#[test]
fn overlapping_refused_network_settings_change_nothing() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = runtime.block_on(client(ManagerLifecycle::Single));
    let before = client.telepathy.network_settings();
    runtime
        .block_on(client.telepathy.join_room(Vec::new()))
        .unwrap();
    for _ in 0..300 {
        let together = Barrier::new(2);
        std::thread::scope(|scope| {
            for listen_port in [40_211, 40_212] {
                let (together, telepathy, before) = (&together, &client.telepathy, &before);
                let handle = runtime.handle();
                scope.spawn(move || {
                    let settings = NetworkSettings {
                        listen_port,
                        ..before.clone()
                    };
                    together.wait();
                    handle
                        .block_on(telepathy.apply_network_settings(settings))
                        .expect_err("a restart would end the room");
                });
            }
        });
        assert_eq!(client.telepathy.network_settings(), before);
    }
    runtime.block_on(async {
        client.telepathy.end_call().await;
        client.telepathy.shutdown().await;
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn a_save_that_a_later_one_replaces_returns_the_settings_in_use() {
    let client = client(ManagerLifecycle::Restartable).await;
    let before = client.telepathy.network_settings();
    let unreachable = NetworkSettings {
        relays: Some(vec!["https://127.0.0.1:9/".into()]),
        ..before.clone()
    };
    let later = NetworkSettings {
        listen_port: free_loopback_port(),
        ..before.clone()
    };
    assert_ne!(
        later, before,
        "precondition: the later save changes the settings"
    );

    // Joined futures are polled in order, so the first save waits when the second starts.
    let (first, second) = tokio::join!(
        client.telepathy.apply_network_settings(unreachable),
        client.telepathy.apply_network_settings(later.clone()),
    );

    for applied in [first.unwrap(), second.unwrap()] {
        assert_eq!(applied.settings, later);
        assert_eq!(applied.connection_error, None);
    }
    assert_eq!(client.telepathy.network_settings(), later);
    client.telepathy.shutdown().await;
}

/// The user switches the profile while the settings still connect. The later restart takes
/// the settings along, so the save must not call them unreachable.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_that_replaces_a_save_keeps_its_settings() {
    let client = client(ManagerLifecycle::Restartable).await;
    let wanted = NetworkSettings {
        relays: Some(vec!["https://127.0.0.1:9/".into()]),
        ..client.telepathy.network_settings()
    };
    let save = client.telepathy.apply_network_settings(wanted.clone());
    let switch_profile = async {
        let taken_over = async {
            while client.telepathy.network_settings() != wanted {
                tokio::task::yield_now().await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), taken_over)
            .await
            .expect("the save takes the settings over before it connects");
        client
            .telepathy
            .set_identity(&SecretKey::generate().to_bytes(), Vec::new(), Vec::new())
            .await
            .expect("the save does not block a profile switch");
    };

    let (applied, ()) = tokio::join!(save, switch_profile);

    let applied = applied.expect("the settings were taken over");
    assert_eq!(applied.connection_error, None);
    assert_eq!(client.telepathy.network_settings(), wanted);
    client.telepathy.shutdown().await;
}
