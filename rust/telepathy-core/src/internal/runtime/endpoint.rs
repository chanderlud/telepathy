use crate::internal::error::ErrorKind;
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::runtime::RuntimeIntent;
use crate::internal::runtime::peer_crypto;
use crate::internal::{ALPN, Result};
use crate::types::ManagerState;
use iroh::address_lookup::PkarrPublisher;
use iroh::endpoint::{Builder, default_relay_mode, presets};
use iroh::{Endpoint, RelayMode, RelayProtocolVersion, SecretKey, Watcher};
use std::future::pending;
#[cfg(not(target_family = "wasm"))]
use std::net::SocketAddr;
use std::sync::Arc;
#[cfg(not(target_family = "wasm"))]
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use tokio::select;
#[cfg(not(target_family = "wasm"))]
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::{instrument, trace};
use url::Url;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::timeout;

#[cfg(test)]
mod tests;

/// How long a new endpoint may take to connect to a relay. The manager retries
/// after that. Session starts wait longer for it, so they report the failure.
const ONLINE_TIMEOUT: Duration = Duration::from_secs(20);

impl RuntimeIntent {
    #[instrument(name = "manager.setup_endpoint", skip_all)]
    pub(crate) async fn setup_endpoint(
        &self,
        identity: &SecretKey,
        iteration_cancellation: &CancellationToken,
        manager_states: &FrontendEvents,
    ) -> Result<Option<Endpoint>> {
        trace!(event = "endpoint_launch", config = ?self.network_config);
        let starting = manager_states.emit_and_wait(ManagerState::Starting);
        select! {
            biased;
            _ = self.stop_manager.cancelled() => return Ok(None),
            _ = iteration_cancellation.cancelled() => return Ok(None),
            _ = starting => (),
        }

        let endpoint = select! {
            biased;
            _ = self.stop_manager.cancelled() => return Ok(None),
            _ = iteration_cancellation.cancelled() => return Ok(None),
            endpoint = self.endpoint_builder(identity)?.bind() => endpoint?,
        };

        // Register this endpoint's own `addr()` (relay URL + direct addrs) into
        // the configured lookup so peers sharing it can resolve this endpoint.
        let shared_lookup = self
            .network_config
            .address_lookup
            .read()
            .map_err(|_| ErrorKind::Poison("address_lookup"))?
            .clone();
        if let Some(shared_lookup) = shared_lookup {
            shared_lookup.add_endpoint_info(endpoint.addr());
        }

        let online = select! {
            biased;
            _ = self.stop_manager.cancelled() => Ok(false),
            _ = iteration_cancellation.cancelled() => Ok(false),
            result = wait_online(&endpoint) => result.map(|()| true),
        };
        if !matches!(online, Ok(true)) {
            endpoint.close().await;
        }
        Ok(online?.then_some(endpoint))
    }

    /// Configures an endpoint from the network settings.
    fn endpoint_builder(&self, identity: &SecretKey) -> Result<Builder> {
        let mut endpoint_builder = Endpoint::builder(presets::Empty)
            .secret_key(identity.clone())
            .crypto_provider(Arc::new(peer_crypto::peer_crypto_provider()))
            .alpns(vec![ALPN.to_vec()])
            // Older versions let a malicious relay use this endpoint's login to
            // connect to another relay as this endpoint.
            .min_relay_protocol_version(RelayProtocolVersion::V3)
            .relay_mode(default_relay_mode());

        let pkarr_relay_value: Option<Url> = self
            .network_config
            .pkarr_relay
            .read()
            .map_err(|_| ErrorKind::Poison("pkarr_relay"))?
            .clone();

        if let Some(ref relay) = pkarr_relay_value {
            endpoint_builder =
                endpoint_builder.address_lookup(PkarrPublisher::builder(relay.clone()));
        } else {
            endpoint_builder = endpoint_builder.address_lookup(PkarrPublisher::n0_dns());
        }

        cfg_if::cfg_if! {
            if #[cfg(target_family = "wasm")] {
                use iroh::address_lookup::PkarrResolver;

                if let Some(relay) = pkarr_relay_value {
                    endpoint_builder = endpoint_builder.address_lookup(PkarrResolver::builder(relay.clone()));
                } else {
                    endpoint_builder = endpoint_builder.address_lookup(PkarrResolver::n0_dns());
                }
            } else {
                use iroh::address_lookup::DnsAddressLookup;
                use iroh::dns::DnsResolver;

                endpoint_builder = endpoint_builder
                    .hooks(peer_crypto::RequireHybridPeerKx)
                    .clear_ip_transports();

                let listen_port = self.network_config.listen_port.load(Relaxed);
                let bind_addresses = self
                    .network_config
                    .bind_addresses
                    .read()
                    .map_err(|_| ErrorKind::Poison("bind_addresses"))?
                    .clone();

                for ip in bind_addresses {
                    endpoint_builder = endpoint_builder
                        .bind_addr(SocketAddr::new(ip, listen_port))?;
                }

                let dns_endpoint = *self
                    .network_config
                    .dns_endpoint
                    .read()
                    .map_err(|_| ErrorKind::Poison("dns_endpoint"))?;

                let dns_origin_domain = self
                    .network_config
                    .dns_origin_domain
                    .read()
                    .map_err(|_| ErrorKind::Poison("dns_origin_domain"))?.clone();

                if let (Some(endpoint), Some(origin_domain)) = (dns_endpoint, dns_origin_domain) {
                    let resolver = DnsResolver::with_nameserver(endpoint);
                    endpoint_builder = endpoint_builder.address_lookup(
                        DnsAddressLookup::builder(origin_domain)
                            .dns_resolver(resolver)
                            .build()
                    );
                } else {
                    endpoint_builder = endpoint_builder.address_lookup(DnsAddressLookup::n0_dns());
                }
            }
        }

        if let Some(ref relays) = *self
            .network_config
            .relays
            .read()
            .map_err(|_| ErrorKind::Poison("relays"))?
        {
            // Keep endpoint relay identity exactly aligned with NetworkConfig so PKARR
            // advertisements use one canonical relay URL per physical relay service.
            endpoint_builder = endpoint_builder.relay_mode(RelayMode::Custom(relays.clone()));
        }

        // A configured lookup replaces the PKARR / DNS discovery path entirely.
        let lookup = self
            .network_config
            .address_lookup
            .read()
            .map_err(|_| ErrorKind::Poison("address_lookup"))?
            .clone();
        if let Some(configured) = lookup {
            endpoint_builder = endpoint_builder
                .clear_address_lookup()
                .address_lookup(configured);
        }

        let tls_config = self
            .network_config
            .tls_config
            .read()
            .map_err(|_| ErrorKind::Poison("tls_config"))?
            .clone();
        if let Some(tls_config) = tls_config {
            endpoint_builder = endpoint_builder.ca_tls_config(tls_config);
        }

        Ok(endpoint_builder)
    }
}

/// Waits until the endpoint is connected to a relay. The error names the last
/// failure to connect to one.
async fn wait_online(endpoint: &Endpoint) -> Result<()> {
    // A relay stops reporting its failure once the endpoint dials it again.
    let mut last_failure = None;
    let online = async {
        let mut status = endpoint.home_relay_status();
        let mut relays = status.get();
        while !relays.iter().any(|relay| relay.is_connected()) {
            for relay in &relays {
                if let Some(error) = relay.last_error() {
                    last_failure = Some(format!("{}: {error:#}", relay.url()));
                }
            }
            relays = match status.updated().await {
                Ok(relays) => relays,
                // Only once the endpoint is gone, and it is borrowed here.
                Err(_) => pending().await,
            };
        }
    };
    match timeout(ONLINE_TIMEOUT, online).await {
        Ok(()) => Ok(()),
        Err(_) => {
            let failure = last_failure.unwrap_or_else(|| "no relay answered".to_string());
            Err(ErrorKind::RelayUnreachable(failure).into())
        }
    }
}
