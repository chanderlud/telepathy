//! Endpoint setup against real relays on this machine.
use super::{ONLINE_TIMEOUT, wait_online};
use crate::internal::runtime::RuntimeIntent;
use crate::types::{NetworkConfig, NetworkSettings};
use iroh::tls::CaTlsConfig;
use iroh::{Endpoint, RelayConfig, RelayMap, RelayUrl, SecretKey, Watcher};
use iroh_relay::server::{
    CertConfig, RelayConfig as RelayServerConfig, RelayUrls, Server, ServerConfig, TlsConfig,
    testing::self_signed_tls_certs_and_config,
};
use std::net::{Ipv4Addr, TcpListener};
use std::time::Duration;
use tokio::time::timeout;

/// Runs a relay. One that does not know its URL offers only the older
/// handshakes, as every relay before version 1.6 does.
async fn run_relay(knows_its_url: bool) -> (Server, RelayUrl) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind the relay");
    let (_certificates, server_config) = self_signed_tls_certs_and_config();
    let tls = TlsConfig::from_https_listener(listener, CertConfig::Manual { server_config })
        .expect("read the relay address");
    let url: RelayUrl = format!("https://{}", tls.https_bind_addr)
        .parse()
        .expect("parse the relay URL");

    let mut relay = RelayServerConfig::new((Ipv4Addr::LOCALHOST, 0));
    relay.tls = Some(tls);
    relay.relay_urls =
        knows_its_url.then(|| RelayUrls::new([url.clone()]).expect("use the relay URL"));
    let mut config = ServerConfig::default();
    config.relay = Some(relay);
    let server = Server::spawn(config).await.expect("start the relay");
    (server, url)
}

/// Binds the endpoint the app would use with these relays.
async fn bind_endpoint(relays: RelayMap) -> Endpoint {
    let loopback = vec![Ipv4Addr::LOCALHOST.to_string()];
    let config = NetworkConfig::new(NetworkSettings {
        bind_addresses: loopback,
        ..NetworkSettings::default()
    })
    .expect("build the network settings");
    config.set_relay_map(Some(relays));
    // The relay's certificate is self-signed.
    config.set_tls_config(Some(CaTlsConfig::insecure_skip_verify()));
    RuntimeIntent::new(&config)
        .endpoint_builder(&SecretKey::generate())
        .expect("configure the endpoint")
        .bind()
        .await
        .expect("bind the endpoint")
}

#[tokio::test]
async fn relay_with_the_url_bound_handshake_brings_the_endpoint_online() {
    let (_server, url) = run_relay(true).await;
    let endpoint = bind_endpoint(RelayConfig::new(url, None).into()).await;

    wait_online(&endpoint).await.expect("connect to the relay");

    endpoint.close().await;
}

/// No relay has failed at the deadline, because the endpoint has not reached one yet.
#[tokio::test]
async fn relay_that_is_only_slow_brings_the_endpoint_online_after_the_deadline() {
    let (_server, url) = run_relay(true).await;
    let endpoint = bind_endpoint(RelayMap::empty()).await;
    let mut waiting = tokio::spawn({
        let endpoint = endpoint.clone();
        async move { wait_online(&endpoint).await }
    });
    tokio::task::yield_now().await;

    tokio::time::pause();
    tokio::time::advance(ONLINE_TIMEOUT * 2).await;
    tokio::time::resume();
    if let Ok(ended) = timeout(Duration::from_millis(100), &mut waiting).await {
        panic!("the wait ended without a relay failure: {ended:?}");
    }

    endpoint
        .insert_relay(url.clone(), RelayConfig::new(url, None).into())
        .await;
    timeout(ONLINE_TIMEOUT, waiting)
        .await
        .expect("the endpoint reaches the relay")
        .expect("the wait must not panic")
        .expect("connect to the relay");
    endpoint.close().await;
}

/// The older handshakes sign a challenge that does not name the relay, so a
/// malicious relay could pass one on and connect elsewhere as this endpoint.
#[tokio::test]
async fn relay_without_the_url_bound_handshake_is_refused_with_its_reason() {
    let (_server, url) = run_relay(false).await;
    let endpoint = bind_endpoint(RelayConfig::new(url.clone(), None).into()).await;

    let waiting = tokio::spawn({
        let endpoint = endpoint.clone();
        async move { wait_online(&endpoint).await }
    });
    let mut status = endpoint.home_relay_status();
    let refused = async {
        loop {
            let relays = status.updated().await.expect("the endpoint is open");
            assert!(
                !relays.iter().any(|relay| relay.is_connected()),
                "the endpoint accepted a handshake that does not name the relay"
            );
            if relays.iter().any(|relay| relay.is_protocol_incompatible()) {
                return;
            }
        }
    };
    timeout(Duration::from_secs(10), refused)
        .await
        .expect("the endpoint reports the relay as incompatible");

    // The relay has answered, so skip to the deadline. Another attempt on the
    // paused clock would time out and replace the reason.
    tokio::time::pause();
    tokio::time::advance(ONLINE_TIMEOUT).await;
    let error = timeout(ONLINE_TIMEOUT, waiting)
        .await
        .expect("the wait for a relay must end")
        .expect("the wait must not panic")
        .expect_err("the endpoint must not come online")
        .to_string();

    assert!(error.contains(url.as_str()), "{error}");
    assert!(
        error.contains("none of the offered protocol versions"),
        "{error}"
    );
    tokio::time::resume();
    endpoint.close().await;
}
