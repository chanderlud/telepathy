//! The app's endpoint against PKARR servers that misbehave.
use super::{Discovery, REPUBLISH_INTERVAL, REQUEST_TIMEOUT, SignedPacket};
use crate::internal::runtime::RuntimeIntent;
use crate::types::{NetworkConfig, NetworkSettings};
use futures_util::StreamExt;
use iroh::address_lookup::{AddressLookup, AddressLookupBuilder, EndpointInfo, MemoryLookup};
use iroh::dns::DnsResolver;
use iroh::tls::CaTlsConfig;
use iroh::{Endpoint, EndpointId, RelayMap, SecretKey};
use iroh_relay::server::testing::self_signed_tls_certs_and_config;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

const RELAY: &str = "https://relay.example.org/";
/// How long anything may take that does not wait for a time limit.
const PROMPTLY: Duration = Duration::from_secs(5);

type Answer = Arc<dyn Fn(&Request) -> Option<Vec<u8>> + Send + Sync>;

struct Request {
    line: String,
    body: Vec<u8>,
}

impl Request {
    fn asks_for(&self, peer: EndpointId) -> bool {
        self.line == format!("GET /pkarr/{} HTTP/1.1", peer.to_z32())
    }
}

/// A server that sends the bytes `answer` returns, or nothing at all.
struct Server {
    url: String,
    requests: UnboundedReceiver<Request>,
    /// Hears of each request that the app gave up without an answer.
    given_up: UnboundedReceiver<()>,
}

impl Server {
    async fn http(answer: impl Fn(&Request) -> Option<Vec<u8>> + Send + Sync + 'static) -> Self {
        Self::start(None, Arc::new(answer)).await
    }

    async fn https(answer: impl Fn(&Request) -> Option<Vec<u8>> + Send + Sync + 'static) -> Self {
        let tls = Arc::new(self_signed_tls_certs_and_config().1);
        Self::start(Some(TlsAcceptor::from(tls)), Arc::new(answer)).await
    }

    async fn start(tls: Option<TlsAcceptor>, answer: Answer) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let scheme = if tls.is_some() { "https" } else { "http" };
        let url = format!("{scheme}://{}/pkarr", listener.local_addr().unwrap());
        let (received, requests) = unbounded_channel();
        let (gave_up, given_up) = unbounded_channel();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let (tls, answer) = (tls.clone(), Arc::clone(&answer));
                let (received, gave_up) = (received.clone(), gave_up.clone());
                tokio::spawn(async move {
                    match tls {
                        Some(tls) => {
                            let socket = tls.accept(socket).await.unwrap();
                            serve(socket, answer, received, gave_up).await;
                        }
                        None => serve(socket, answer, received, gave_up).await,
                    }
                });
            }
        });
        Self {
            url,
            requests,
            given_up,
        }
    }

    async fn next(&mut self) -> Request {
        let next = timeout(PROMPTLY, self.requests.recv()).await;
        next.expect("the app sends no request").unwrap()
    }

    /// The next record the app publishes, with its key.
    async fn next_published(&mut self, app: EndpointId) -> EndpointInfo {
        loop {
            let request = self.next().await;
            if request.line == format!("PUT /pkarr/{} HTTP/1.1", app.to_z32()) {
                let record = SignedPacket::from_relay_payload(&app, &request.body).unwrap();
                return EndpointInfo::from_pkarr_signed_packet(&record).unwrap();
            }
        }
    }
}

async fn serve(
    mut socket: impl AsyncRead + AsyncWrite + Unpin,
    answer: Answer,
    received: UnboundedSender<Request>,
    gave_up: UnboundedSender<()>,
) {
    let mut bytes = Vec::new();
    let head = loop {
        if socket.read_buf(&mut bytes).await.unwrap_or(0) == 0 {
            return;
        }
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break String::from_utf8(bytes.drain(..end + 4).collect()).unwrap();
        }
    };
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .map_or(0, |length| length.parse().unwrap());
    while bytes.len() < length {
        socket.read_buf(&mut bytes).await.unwrap();
    }
    let request = Request {
        line: head.lines().next().unwrap().to_owned(),
        body: bytes,
    };
    let answer = answer(&request);
    _ = received.send(request);
    match answer {
        Some(answer) => {
            _ = socket.write_all(&answer).await;
            _ = socket.shutdown().await;
        }
        None => {
            _ = socket.read_u8().await;
            _ = gave_up.send(());
        }
    }
}

fn response(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let length = body.len();
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n{headers}\r\n"
    );
    [head.as_bytes(), body].concat()
}

/// The record that a contact with `key` publishes.
fn record_of(key: &SecretKey) -> Vec<u8> {
    EndpointInfo::new(key.public())
        .with_relay_url(RELAY.parse().unwrap())
        .to_pkarr_signed_packet(key, 30)
        .unwrap()
        .to_relay_payload()
}

/// The endpoint the app uses with this server, without a relay.
async fn app(server: &str) -> Endpoint {
    let config = NetworkConfig::new(NetworkSettings {
        bind_addresses: vec![Ipv4Addr::LOCALHOST.to_string()],
        pkarr_relay: Some(server.to_owned()),
        ..NetworkSettings::default()
    })
    .unwrap();
    config.set_relay_map(Some(RelayMap::empty())).unwrap();
    // The certificate of the server is self-signed.
    config.set_tls_config(Some(CaTlsConfig::insecure_skip_verify()));
    let builder = RuntimeIntent::new(&config).endpoint_builder(&SecretKey::generate());
    builder.unwrap().bind().await.unwrap()
}

/// What the app finds for `peer`, or why it finds nothing.
async fn look_up(app: &Endpoint, peer: EndpointId) -> Result<EndpointInfo, String> {
    let services = app.address_lookup().unwrap();
    let found = timeout(PROMPTLY, services.resolve(peer).next()).await;
    match found.expect("the lookup goes on").unwrap().unwrap() {
        Ok(item) => Ok(item.endpoint_info().clone()),
        Err(error) => Err(format!("{error:#}")),
    }
}

async fn skip(time: Duration) {
    tokio::time::pause();
    tokio::time::advance(time).await;
    tokio::time::resume();
}

#[tokio::test]
async fn a_contact_can_be_dialed_again_after_the_server_did_not_answer() {
    let mut server = Server::http(|_| None).await;
    let app = app(&server.url).await;
    let contact = SecretKey::generate().public();
    for _ in 0..2 {
        let dial = tokio::spawn({
            let app = app.clone();
            async move { app.connect(contact, b"test").await }
        });
        while !server.next().await.asks_for(contact) {}

        skip(REQUEST_TIMEOUT).await;

        let dialed = timeout(PROMPTLY, dial).await;
        assert!(
            dialed
                .expect("the dial waits for the server")
                .unwrap()
                .is_err()
        );
    }
    app.close().await;
}

/// The reason reaches the log of the app, which the user may share.
#[tokio::test]
async fn a_failed_lookup_does_not_name_the_contact_in_its_reason() {
    let contact = SecretKey::generate().public();
    let refusing = Server::http(|_| Some(response("403 Forbidden", "", b""))).await;
    let breaking = Server::http(|_| Some(Vec::new())).await;
    for server in [&refusing.url, &breaking.url, "http://127.0.0.1:1/pkarr"] {
        let app = app(server).await;

        let error = look_up(&app, contact).await.unwrap_err();

        assert!(!error.contains(&contact.to_z32()), "{error}");
        app.close().await;
    }
}

#[tokio::test]
async fn nothing_is_sent_over_plain_http_when_the_server_redirects_there() {
    for status in ["301", "302", "303", "307", "308"] {
        let mut plain = Server::http(|_| Some(response("200 OK", "", b""))).await;
        let target = plain.url.clone();
        let mut server = Server::https(move |request| {
            let id = request.line.split(['/', ' ']).nth(3).unwrap();
            let location = format!("Location: {target}/{id}\r\n");
            Some(response(status, &location, b""))
        })
        .await;
        let app = app(&server.url).await;
        let contact = SecretKey::generate().public();

        assert!(look_up(&app, contact).await.is_err());
        server.next_published(app.id()).await;
        // The app has read the answer to the first request once it publishes again.
        server.next_published(app.id()).await;

        assert!(plain.requests.try_recv().is_err(), "{status}");
        app.close().await;
    }
}

#[tokio::test]
async fn a_redirect_is_followed_only_from_https_to_https() {
    let contact = SecretKey::generate();
    let record = record_of(&contact);
    let target = Server::https(move |_| Some(response("200 OK", "", &record))).await;
    let location = format!("Location: {}/moved\r\n", target.url);
    let redirect = move |_: &Request| Some(response("302 Found", &location, b""));

    let encrypted = app(&Server::https(redirect.clone()).await.url).await;
    let found = look_up(&encrypted, contact.public()).await.unwrap();
    assert_eq!(found.relay_urls().next().unwrap().as_str(), RELAY);
    encrypted.close().await;

    let local = app(&Server::http(redirect).await.url).await;
    let error = look_up(&local, contact.public()).await.unwrap_err();
    assert!(error.contains("302"), "{error}");
    local.close().await;
}

#[tokio::test]
async fn an_answer_longer_than_any_record_is_not_read_to_its_end() {
    // It breaks off early, which an app that read on would report instead.
    let head = b"HTTP/1.1 200 OK\r\nContent-Length: 99999999999\r\n\r\n";
    let answer = [&head[..], &[0; 1 << 16]].concat();
    let server = Server::http(move |_| Some(answer.clone())).await;
    let app = app(&server.url).await;

    let error = look_up(&app, SecretKey::generate().public())
        .await
        .unwrap_err();

    assert!(error.contains("longer than a record"), "{error}");
    app.close().await;
}

#[tokio::test]
async fn only_a_record_that_the_contact_signed_is_used() {
    let contact = SecretKey::generate();
    let record = record_of(&contact);
    let mut forged = record.clone();
    *forged.last_mut().unwrap() ^= 1;
    let answers = [
        (response("200 OK", "", &record), true),
        (response("200 OK", "", &forged), false),
        (
            response("200 OK", "", &record_of(&SecretKey::generate())),
            false,
        ),
        (response("200 OK", "", b"<html>Sign in</html>"), false),
        (response("200 OK", "", b""), false),
        (response("404 Not Found", "", &record), false),
        (response("500 Internal Server Error", "", &record), false),
        (b"\x16\x03\x01 no HTTP\r\n\r\n".to_vec(), false),
        (
            b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\ncut".to_vec(),
            false,
        ),
    ];
    for (answer, usable) in answers {
        let shown = String::from_utf8_lossy(&answer).into_owned();
        let server = Server::http(move |_| Some(answer.clone())).await;
        let app = app(&server.url).await;

        let found = look_up(&app, contact.public()).await;

        assert_eq!(found.is_ok(), usable, "{shown}: {found:?}");
        app.close().await;
    }
}

/// The app would connect to the relay of a contact that nobody configured here.
#[tokio::test]
async fn a_contacts_relay_is_used_only_if_the_user_could_choose_it() {
    // This address is no local one for the policy, and still leads here.
    let plain = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = plain.local_addr().unwrap().port();
    let refused = format!("http://[::ffff:127.0.0.1]:{port}/");
    let contact = SecretKey::generate();
    let server = async |relays: &[&str], addresses| {
        let mut info = EndpointInfo::new(contact.public()).with_ip_addrs(addresses);
        for relay in relays {
            info = info.with_relay_url(relay.parse().unwrap());
        }
        let record = info.to_pkarr_signed_packet(&contact, 30).unwrap();
        let record = record.to_relay_payload();
        Server::http(move |_| Some(response("200 OK", "", &record))).await
    };
    let direct = (Ipv4Addr::LOCALHOST, 9).into();
    let local = "http://192.168.1.7:3340/";

    let mixed = server(&[&refused, RELAY, local], vec![direct]).await;
    let asking = app(&mixed.url).await;
    let found = look_up(&asking, contact.public()).await.unwrap();
    let mut relays: Vec<_> = found.relay_urls().map(|url| url.to_string()).collect();
    relays.sort();
    assert_eq!(relays, [local, RELAY]);
    assert_eq!(found.ip_addrs().collect::<Vec<_>>(), [&direct]);
    asking.close().await;

    let only = server(&[&refused], vec![]).await;
    let asking = app(&only.url).await;
    let reason = look_up(&asking, contact.public()).await.unwrap_err();
    assert!(reason.contains("without HTTPS"), "{reason}");
    let dialed = timeout(PROMPTLY, asking.connect(contact.public(), b"test")).await;
    assert!(dialed.expect("the dial finds an address").is_err());
    let reached = timeout(Duration::from_millis(500), plain.accept()).await;
    assert!(reached.is_err(), "the app connects over plain HTTP");
    asking.close().await;
}

#[tokio::test]
async fn the_address_is_published_again_after_a_failure_and_from_time_to_time() {
    let puts = Arc::new(AtomicUsize::new(0));
    let mut server = Server::http(move |request| {
        assert!(request.line.starts_with("PUT "));
        match puts.fetch_add(1, SeqCst) {
            0 => None,
            1 | 4 => Some(response("503 Service Unavailable", "", b"")),
            _ => Some(response("204 No Content", "", b"")),
        }
    })
    .await;
    let app = app("http://127.0.0.1:9/pkarr").await;
    let discovery = Discovery::on(Some(server.url.parse().unwrap()));
    let discovery = discovery.into_address_lookup(&app).unwrap();
    let address = EndpointInfo::new(app.id())
        .with_relay_url(RELAY.parse().unwrap())
        .with_ip_addrs(vec![(Ipv4Addr::LOCALHOST, 7).into()]);

    discovery.publish(&address.data);
    let published = server.next_published(app.id()).await;
    assert_eq!(published.relay_urls().next().unwrap().as_str(), RELAY);
    assert_eq!(published.ip_addrs().count(), 0, "anyone can read them");
    // The server does not answer the first request and refuses the second.
    skip(REQUEST_TIMEOUT).await;
    server.next_published(app.id()).await;
    let refused = Instant::now();
    server.next_published(app.id()).await;
    let pause = refused.elapsed();
    assert!(pause > Duration::from_millis(1_500), "{pause:?}");
    let early = timeout(Duration::from_millis(500), server.requests.recv()).await;
    assert!(early.is_err(), "the server has it");

    skip(REPUBLISH_INTERVAL).await;
    server.next_published(app.id()).await;
    // A new address does not wait for the interval. The server refuses it, and the pauses
    // start over.
    let relay = "https://moved.example.org".parse().unwrap();
    let moved = EndpointInfo::new(app.id()).with_relay_url(relay);
    discovery.publish(&moved.data);
    assert_eq!(server.next_published(app.id()).await, moved);
    let refused = Instant::now();
    assert_eq!(server.next_published(app.id()).await, moved);
    let pause = refused.elapsed();
    assert!(pause > Duration::from_millis(500), "{pause:?}");
    assert!(pause < Duration::from_millis(2_500), "{pause:?}");
    app.close().await;
}

#[tokio::test]
async fn a_closed_endpoint_leaves_no_request_behind() {
    let mut server = Server::http(|_| None).await;
    let app = app(&server.url).await;
    let contact = SecretKey::generate().public();
    let dial = tokio::spawn({
        let app = app.clone();
        async move { app.connect(contact, b"test").await }
    });
    let requests = [server.next().await, server.next().await];
    assert!(requests.iter().any(|request| request.asks_for(contact)));
    assert!(
        requests
            .iter()
            .any(|request| request.line.starts_with("PUT "))
    );

    timeout(PROMPTLY, app.close())
        .await
        .expect("the close waits for the server");
    assert!(timeout(PROMPTLY, dial).await.unwrap().unwrap().is_err());
    drop(app);

    for _ in requests {
        let given_up = timeout(PROMPTLY, server.given_up.recv()).await;
        given_up.expect("a request goes on after the endpoint is closed");
    }
    assert!(server.requests.try_recv().is_err());
}

/// Peers in one process share such a lookup, and must stay off the network with it.
#[tokio::test]
async fn a_configured_lookup_replaces_the_server() {
    let mut server = Server::http(|_| Some(response("404 Not Found", "", b""))).await;
    let peer = EndpointInfo::new(SecretKey::generate().public())
        .with_ip_addrs(vec![(Ipv4Addr::LOCALHOST, 9).into()]);
    let lookup = MemoryLookup::new();
    lookup.add_endpoint_info(peer.clone());
    let config = NetworkConfig::new(NetworkSettings {
        pkarr_relay: Some(server.url.clone()),
        ..NetworkSettings::default()
    })
    .unwrap();
    config.set_relay_map(Some(RelayMap::empty())).unwrap();
    config.set_address_lookup(Some(lookup));
    let builder = RuntimeIntent::new(&config).endpoint_builder(&SecretKey::generate());
    let app = builder.unwrap().bind().await.unwrap();

    assert_eq!(look_up(&app, peer.endpoint_id).await, Ok(peer));

    let asked = timeout(Duration::from_millis(500), server.requests.recv()).await;
    assert!(asked.is_err(), "the server is used too");
    app.close().await;
}

#[tokio::test]
async fn the_default_server_is_reached_over_https_and_dns_hears_only_its_name() {
    assert_eq!(Discovery::on(None).server.scheme(), "https");
    let dns = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let config = NetworkConfig::default();
    config.set_relay_map(Some(RelayMap::empty())).unwrap();
    let builder = RuntimeIntent::new(&config).endpoint_builder(&SecretKey::generate());
    let app = builder
        .unwrap()
        .dns_resolver(DnsResolver::with_nameserver(dns.local_addr().unwrap()))
        .bind()
        .await
        .unwrap();
    let services = app.address_lookup().unwrap();
    let mut lookup = services.resolve(SecretKey::generate().public());
    let mut query = [0; 512];
    let mut names = 0;

    let failed = loop {
        tokio::select! {
            failed = lookup.next() => break failed.unwrap().unwrap(),
            received = dns.recv_from(&mut query) => {
                let (length, from) = received.unwrap();
                // The name follows the header of 12 bytes, each part behind its length.
                let name = &query[12..length];
                assert!(name.starts_with(b"\x03dns\x04iroh\x04link\x00"), "{name:?}");
                names += 1;
                // The name does not exist.
                query[2..4].copy_from_slice(&[0x81, 0x83]);
                dns.send_to(&query[..length], from).await.unwrap();
            }
        }
    };

    assert!(failed.is_err());
    assert!(names > 0);
    app.close().await;
}
