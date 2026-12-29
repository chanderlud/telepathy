//! Endpoint setup against real relays on this machine.
use super::{ONLINE_TIMEOUT, wait_online};
use crate::internal::runtime::RuntimeIntent;
use crate::types::{NetworkConfig, NetworkSettings};
use futures_util::StreamExt;
use iroh::address_lookup::EndpointInfo;
use iroh::dns::DnsResolver;
use iroh::tls::CaTlsConfig;
use iroh::{Endpoint, RelayConfig, RelayMap, RelayUrl, SecretKey, Watcher};
use iroh_relay::server::{
    CertConfig, RelayConfig as RelayServerConfig, RelayUrls, Server, ServerConfig, TlsConfig,
    testing::self_signed_tls_certs_and_config,
};
use std::net::{Ipv4Addr, TcpListener};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UdpSocket;
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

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
    config
        .set_relay_map(Some(relays))
        .expect("use the test relay");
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
async fn default_discovery_requests_an_https_tunnel_and_stops_if_it_fails() {
    let proxy = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let dns = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let config = NetworkConfig::default();
    config.set_relay_map(Some(RelayMap::empty())).unwrap();
    let endpoint = RuntimeIntent::new(&config)
        .endpoint_builder(&SecretKey::generate())
        .unwrap()
        .proxy_url(
            format!("http://{}", proxy.local_addr().unwrap())
                .parse()
                .unwrap(),
        )
        .dns_resolver(DnsResolver::with_nameserver(dns.local_addr().unwrap()))
        .bind()
        .await
        .unwrap();
    let discovery = endpoint.address_lookup().unwrap();
    let mut results = discovery.resolve(SecretKey::generate().public());
    let mut tunnels = 0;
    let proxy_requests = async {
        loop {
            let (socket, _) = proxy.accept().await.unwrap();
            let mut request = String::new();
            BufReader::new(socket)
                .read_line(&mut request)
                .await
                .unwrap();
            assert!(
                request.starts_with("CONNECT dns.iroh.link:443 ")
                    || request.starts_with("CONNECT staging-dns.iroh.link:443 "),
                "{request}"
            );
            tunnels += 1;
        }
    };
    let failure = async {
        assert!(results.next().await.unwrap().unwrap().is_err());
        assert!(results.next().await.unwrap().is_err());
    };
    let mut query = [0; 512];
    tokio::select! {
        biased;
        result = dns.recv(&mut query) => panic!("unexpected DNS request: {result:?}"),
        _ = proxy_requests => unreachable!(),
        result = timeout(Duration::from_secs(10), failure) => result.unwrap(),
    }
    assert!(tunnels > 0);
    endpoint.close().await;
}

#[tokio::test]
async fn https_discovery_reads_existing_pkarr_records_and_never_falls_back_to_dns() {
    let peer = SecretKey::generate();
    let info = EndpointInfo::new(peer.public())
        .with_relay_url("https://relay.example.org".parse().unwrap());
    let payload = info
        .to_pkarr_signed_packet(&peer, 30)
        .unwrap()
        .to_relay_payload();
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let (certs, tls) = self_signed_tls_certs_and_config();
    let server = TlsAcceptor::from(Arc::new(tls));
    let config = NetworkConfig::new(NetworkSettings {
        bind_addresses: vec![Ipv4Addr::LOCALHOST.to_string()],
        pkarr_relay: Some(format!("https://{}/pkarr", listener.local_addr().unwrap())),
        ..NetworkSettings::default()
    })
    .unwrap();
    config.set_relay_map(Some(RelayMap::empty())).unwrap();
    config.set_tls_config(Some(CaTlsConfig::custom_roots(certs)));
    let dns = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let endpoint = RuntimeIntent::new(&config)
        .endpoint_builder(&SecretKey::generate())
        .unwrap()
        .dns_resolver(DnsResolver::with_nameserver(dns.local_addr().unwrap()))
        .bind()
        .await
        .unwrap();
    let discovery = endpoint.address_lookup().unwrap();
    let serve = async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(server.accept(socket).await.unwrap());
            let mut request = String::new();
            stream.read_line(&mut request).await.unwrap();
            if request.starts_with("PUT ") {
                continue;
            }
            assert_eq!(
                request,
                format!("GET /pkarr/{} HTTP/1.1\r\n", peer.public().to_z32())
            );
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            stream.write_all(header.as_bytes()).await.unwrap();
            stream.write_all(&payload).await.unwrap();
            stream.shutdown().await.unwrap();
            break;
        }
    };
    let resolve = async {
        let mut results = discovery.resolve(info.endpoint_id);
        let item = results.next().await.unwrap().unwrap().unwrap();
        assert_eq!(item.endpoint_info(), &info);
        assert!(results.next().await.is_none());
    };
    let exercise = async {
        tokio::join!(serve, resolve);
        // The server has closed. A fresh lookup must fail without consulting DNS.
        let mut failed = discovery.resolve(SecretKey::generate().public());
        assert!(failed.next().await.unwrap().unwrap().is_err());
        assert!(failed.next().await.unwrap().is_err());
    };
    let mut query = [0; 512];
    tokio::select! {
        biased;
        result = dns.recv(&mut query) => panic!("unexpected DNS request: {result:?}"),
        result = timeout(Duration::from_secs(10), exercise) => result.unwrap(),
    }
    endpoint.close().await;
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
