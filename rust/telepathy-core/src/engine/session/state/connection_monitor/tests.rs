use super::*;
use crate::engine::session::state::tests::session;
use crate::engine::video::call::tests::iroh_pair;
use iroh::RelayUrl;

/// The handshake has gone over the only path of a loopback connection.
#[tokio::test(flavor = "multi_thread")]
async fn the_primary_path_of_a_direct_connection_is_its_address() {
    let (_client, _server, connection, _inbound) = iroh_pair().await;
    let state = session();

    let path = state.sample_primary_path(&connection);

    assert_eq!(
        path,
        Some(PrimaryPath {
            relayed: false,
            remote_address: "127.0.0.1".to_string(),
        })
    );
}

#[test]
fn relay_identifier_uses_short_distinct_part_of_domain() {
    let production: RelayUrl = "https://use1-1.relay.n0.iroh.link."
        .parse()
        .expect("valid production relay URL");
    let custom: RelayUrl = "https://relay.example.com"
        .parse()
        .expect("valid custom relay URL");

    assert_eq!(relay_identifier(&production), "use1-1");
    assert_eq!(relay_identifier(&custom), "relay.example");
}

#[test]
fn relay_identifier_keeps_ip_and_port_for_local_relays() {
    let local: RelayUrl = "https://127.0.0.1:3340"
        .parse()
        .expect("valid local relay URL");

    assert_eq!(relay_identifier(&local), "127.0.0.1:3340");
}

#[test]
fn relay_identifier_puts_an_ipv6_address_in_brackets_only_before_a_port() {
    let with_port: RelayUrl = "https://[2001:db8::7]:3340"
        .parse()
        .expect("valid relay URL with a port");
    let without_port: RelayUrl = "https://[2001:db8::7]"
        .parse()
        .expect("valid relay URL without a port");

    assert_eq!(relay_identifier(&with_port), "[2001:db8::7]:3340");
    assert_eq!(relay_identifier(&without_port), "2001:db8::7");
}

#[test]
fn relay_identifier_of_a_url_without_a_host_is_unknown() {
    let hostless: RelayUrl = "mailto:relay@example.com"
        .parse()
        .expect("a URL that names no host");

    assert_eq!(relay_identifier(&hostless), "unknown");
}
