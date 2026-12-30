mod relay_window;

use crate::internal::error::ErrorKind;
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::runtime::RuntimeIntent;
use crate::internal::runtime::peer_crypto;
use crate::internal::{ALPN, Result};
use crate::types::{ManagerState, NetworkValues};
use iroh::address_lookup::PkarrPublisher;
use iroh::endpoint::{Builder, default_relay_mode, presets};
use iroh::{Endpoint, RelayMode, RelayProtocolVersion, SecretKey, Watcher};
use relay_window::RelayWindowFactory;
pub(crate) use relay_window::{SoundBacklog, mark_relayed};
#[cfg(not(target_family = "wasm"))]
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::select;
#[cfg(not(target_family = "wasm"))]
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use tracing::{instrument, trace};
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::sleep;

/// How long a new endpoint may take to connect once a relay has failed. The manager
/// retries after that. Session starts wait longer for it, so they report the failure.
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

        let relay_window = Arc::new(RelayWindowFactory::new());
        let builder = self
            .endpoint_builder(identity)?
            .transport_config(relay_window.transport_config());
        let endpoint = select! {
            biased;
            _ = self.stop_manager.cancelled() => return Ok(None),
            _ = iteration_cancellation.cancelled() => return Ok(None),
            endpoint = builder.bind() => endpoint?,
        };
        relay_window.watch(endpoint.metrics().socket.clone());

        // Register this endpoint's own `addr()` (relay URL + direct addrs) into
        // the configured lookup so peers sharing it can resolve this endpoint. It replaces
        // the address of the endpoint before a restart, whose port anyone can have now.
        if let Some(shared_lookup) = self.network_config.snapshot().address_lookup {
            shared_lookup.set_endpoint_info(endpoint.addr());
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

    fn endpoint_builder(&self, identity: &SecretKey) -> Result<Builder> {
        let NetworkValues {
            settings,
            address_lookup,
            tls_config,
        } = self.network_config.snapshot();
        let mut endpoint_builder = Endpoint::builder(presets::Empty)
            .secret_key(identity.clone())
            .crypto_provider(Arc::new(peer_crypto::peer_crypto_provider()))
            .alpns(vec![ALPN.to_vec()])
            // Older versions let a malicious relay use this endpoint's login to
            // connect to another relay as this endpoint.
            .min_relay_protocol_version(RelayProtocolVersion::V3)
            .relay_mode(default_relay_mode());

        if let Some(relay) = &settings.pkarr_relay {
            endpoint_builder =
                endpoint_builder.address_lookup(PkarrPublisher::builder(relay.clone()));
        } else {
            endpoint_builder = endpoint_builder.address_lookup(PkarrPublisher::n0_dns());
        }

        cfg_if::cfg_if! {
            if #[cfg(target_family = "wasm")] {
                use iroh::address_lookup::PkarrResolver;

                if let Some(relay) = &settings.pkarr_relay {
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

                for ip in settings.bind_addresses {
                    endpoint_builder = endpoint_builder
                        .bind_addr(SocketAddr::new(ip, settings.listen_port))?;
                }

                if let Some((endpoint, origin_domain)) = settings.dns {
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

        if let Some(relays) = settings.relays {
            // Keep endpoint relay identity exactly aligned with NetworkConfig so PKARR
            // advertisements use one canonical relay URL per physical relay service.
            endpoint_builder = endpoint_builder.relay_mode(RelayMode::Custom(relays));
        }

        // A configured lookup replaces the PKARR / DNS discovery path entirely.
        if let Some(configured) = address_lookup {
            endpoint_builder = endpoint_builder
                .clear_address_lookup()
                .address_lookup(configured);
        }

        if let Some(tls_config) = tls_config {
            endpoint_builder = endpoint_builder.ca_tls_config(tls_config);
        }

        Ok(endpoint_builder)
    }
}

/// Waits until the endpoint is connected to a relay. After [`ONLINE_TIMEOUT`] a relay
/// failure ends the wait, and the error names it. A network that is only slow does not.
async fn wait_online(endpoint: &Endpoint) -> Result<()> {
    // A relay stops reporting its failure once the endpoint dials it again.
    let mut last_failure = None;
    let mut status = endpoint.home_relay_status();
    let mut relays = status.get();
    let deadline = sleep(ONLINE_TIMEOUT);
    tokio::pin!(deadline);
    while !relays.iter().any(|relay| relay.is_connected()) {
        for relay in &relays {
            if let Some(error) = relay.last_error() {
                last_failure = Some(format!("{}: {error:#}", relay.url()));
            }
        }
        select! {
            // This fails only once the endpoint is gone, and it is borrowed here.
            Ok(updated) = status.updated() => relays = updated,
            _ = &mut deadline, if last_failure.is_some() => {
                let failure = last_failure.unwrap_or_default();
                return Err(ErrorKind::RelayUnreachable(failure).into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
