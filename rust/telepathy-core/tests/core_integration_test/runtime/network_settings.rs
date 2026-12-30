//! Network settings are applied whole, or not at all.

use crate::harness::{
    CallbackSpec, ClientHarness, DEFAULT_SAMPLE_RATE, ManagerLifecycle, SessionStatusProbe,
    build_client_with, in_process_network_config, init_test_tracing, loopback, shared_relay_map,
    unstarted_handle,
};
use iroh::SecretKey;
use std::sync::{Arc, Barrier};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CodecConfig, Contact, NetworkSettings, NetworkSettingsField};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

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

/// A discovery server that answers no lookup, and the paths it was asked for.
async fn silent_discovery_server() -> (String, UnboundedReceiver<String>) {
    let listener = TcpListener::bind((loopback(), 0)).await.unwrap();
    let url = format!("http://{}/pkarr", listener.local_addr().unwrap());
    let (asked, lookups) = unbounded_channel();
    tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            let mut socket = BufReader::new(socket);
            let mut request = String::new();
            socket.read_line(&mut request).await.unwrap();
            if let Some(path) = request.strip_prefix("GET ") {
                asked.send(path.to_owned()).unwrap();
            }
            open.push(socket);
        }
    });
    (url, lookups)
}

/// The user looks for a better server exactly when the current one does not answer.
#[tokio::test(flavor = "multi_thread")]
async fn contacts_are_looked_up_on_a_new_server_while_the_old_one_does_not_answer() {
    init_test_tracing();
    let (old, mut asked_old) = silent_discovery_server().await;
    let (new, mut asked_new) = silent_discovery_server().await;
    let config = in_process_network_config(0, shared_relay_map());
    config.set_address_lookup(None);
    let contact = SecretKey::generate().public();
    let telepathy = unstarted_handle(
        &config,
        CallbackSpec {
            lifecycle: ManagerLifecycle::Restartable,
            ..Default::default()
        },
        SessionStatusProbe::default(),
    );
    let key = SecretKey::generate().to_bytes();
    telepathy
        .set_identity(&key, Vec::new(), Vec::new())
        .await
        .unwrap();
    telepathy.start_manager_and_wait().await.unwrap();
    let on = |server: String| NetworkSettings {
        pkarr_relay: Some(server),
        ..telepathy.network_settings()
    };
    let settings = |server| telepathy.apply_network_settings(on(server));
    settings(old).await.unwrap();
    let contact_entry = Contact::new("Anaïs".into(), contact.to_string()).unwrap();
    telepathy.start_session(&contact_entry).await;
    let name = contact.to_z32();
    let asked = async |lookups: &mut UnboundedReceiver<String>| {
        let next = tokio::time::timeout(Duration::from_secs(5), lookups.recv()).await;
        next.map(|path| path.unwrap().contains(&name))
    };
    assert_eq!(asked(&mut asked_old).await, Ok(true));

    let applied = tokio::time::timeout(Duration::from_secs(5), settings(new)).await;

    let applied = applied.expect("the change waits for the old server");
    assert_eq!(applied.unwrap().connection_error, None);
    assert_eq!(asked(&mut asked_new).await, Ok(true));
    tokio::time::timeout(Duration::from_secs(5), telepathy.shutdown())
        .await
        .expect("the shutdown waits for a lookup");
}

/// The relay takes the connection and says nothing, so the app goes on waiting for it.
#[tokio::test(flavor = "multi_thread")]
async fn settings_saved_while_the_relay_is_silent_are_applied_at_once() {
    let client = client(ManagerLifecycle::Restartable).await;
    let working = client.telepathy.network_settings();
    let silent = TcpListener::bind((loopback(), 0)).await.unwrap();
    let broken = NetworkSettings {
        relays: Some(vec![format!("https://{}", silent.local_addr().unwrap())]),
        ..working.clone()
    };
    let mut first = std::pin::pin!(client.telepathy.apply_network_settings(broken));
    let connection = tokio::select! {
        connection = silent.accept() => connection.unwrap(),
        ended = &mut first => panic!("nothing says why the relay is silent: {ended:?}"),
    };

    let second = client.telepathy.apply_network_settings(working.clone());
    let (first, second) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(first, second)
    })
    .await
    .expect("the change waits for the silent relay");

    assert_eq!(second.unwrap().connection_error, None);
    assert_eq!(first.unwrap().settings, working);
    drop(connection);
    client.telepathy.shutdown().await;
}
