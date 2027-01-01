use iroh::RelayMap;
use iroh::address_lookup::memory::MemoryLookup;
use iroh::tls::CaTlsConfig;
use std::net::Ipv4Addr;
use std::sync::{Once, OnceLock};
use std::time::Duration;
use telepathy_core::types::{NetworkConfig, NetworkSettings};
use tokio::time::sleep;

pub(super) static RELAY_INIT: Once = Once::new();

pub(super) static RELAY_DETAILS: OnceLock<RelayMap> = OnceLock::new();

/// `setup_endpoint` registers every client here, which is how they find each other.
pub(super) static SHARED_ADDRESS_LOOKUP: OnceLock<MemoryLookup> = OnceLock::new();

pub(crate) fn shared_relay_map() -> &'static RelayMap {
    RELAY_INIT.call_once(|| {
        SHARED_ADDRESS_LOOKUP.get_or_init(MemoryLookup::new);
        tokio::spawn(async move {
            let server = iroh::test_utils::run_relay_server().await.unwrap();
            RELAY_DETAILS.get_or_init(|| server.0);
            sleep(Duration::from_secs(u64::MAX)).await;
        });
    });

    RELAY_DETAILS.wait()
}

pub(crate) fn shared_address_lookup() -> &'static MemoryLookup {
    let _ = shared_relay_map();
    SHARED_ADDRESS_LOOKUP
        .get()
        .expect("shared_address_lookup called before shared_relay_map initialisation")
}

/// The loopback address of this test process. A dialer remembers the addresses of a peer that
/// has restarted, and follows whoever answers there first. On an address of its own no other
/// test can be given a port that this one gave up. macOS has only one loopback address.
pub(crate) fn loopback() -> Ipv4Addr {
    if cfg!(target_os = "macos") {
        return Ipv4Addr::LOCALHOST;
    }
    let [_, high, middle, low] = std::process::id().to_be_bytes();
    Ipv4Addr::new(127, 64 | (high & 63), middle, low)
}

/// Pass the relay map to preserve the relay's OS-assigned QUIC port.
///
/// Peers bind loopback alone. On the wildcard addresses they would also use the host's
/// other interfaces, which the system tests can remove in the middle of a call.
pub(crate) fn in_process_network_config(listen_port: u16, relay_map: &RelayMap) -> NetworkConfig {
    network_config_on(vec![loopback().to_string()], listen_port, relay_map)
}

/// A client with this configuration binds no address, so it reaches its peers only through
/// the relay.
pub(crate) fn relay_only_network_config(relay_map: &RelayMap) -> NetworkConfig {
    network_config_on(Vec::new(), 0, relay_map)
}

fn network_config_on(
    bind_addresses: Vec<String>,
    listen_port: u16,
    relay_map: &RelayMap,
) -> NetworkConfig {
    let config = NetworkConfig::new(NetworkSettings {
        listen_port,
        bind_addresses,
        ..NetworkSettings::default()
    })
    .expect("in-process network configuration is valid");
    config
        .set_relay_map(Some(relay_map.clone()))
        .expect("use the test relay");
    config.set_address_lookup(Some(shared_address_lookup().clone()));
    config.set_tls_config(Some(CaTlsConfig::insecure_skip_verify()));
    config
}
