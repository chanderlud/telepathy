use crate::internal::error::ErrorKind;
use crate::internal::runtime::RuntimeIntent;
use crate::internal::runtime::manager_states::ManagerStates;
use crate::internal::runtime::peer_crypto;
use crate::internal::{ALPN, Result};
use crate::types::ManagerState;
use iroh::address_lookup::PkarrPublisher;
use iroh::endpoint::{default_relay_mode, presets};
use iroh::{Endpoint, RelayMode, SecretKey};
#[cfg(not(target_family = "wasm"))]
use std::net::SocketAddr;
use std::sync::Arc;
#[cfg(not(target_family = "wasm"))]
use std::sync::atomic::Ordering::Relaxed;
use tokio::select;
use tokio_util::sync::CancellationToken;
use tracing::{instrument, trace};
use url::Url;

impl RuntimeIntent {
    #[instrument(name = "manager.setup_endpoint", skip_all)]
    pub(crate) async fn setup_endpoint(
        &self,
        identity: &SecretKey,
        iteration_cancellation: &CancellationToken,
        manager_states: &ManagerStates,
    ) -> Result<Option<Endpoint>> {
        trace!(event = "endpoint_launch", config = ?self.network_config);
        let starting = manager_states.emit_and_wait(ManagerState::Starting);
        select! {
            biased;
            _ = self.stop_manager.cancelled() => return Ok(None),
            _ = iteration_cancellation.cancelled() => return Ok(None),
            _ = starting => (),
        }

        let mut endpoint_builder = Endpoint::builder(presets::Empty)
            .secret_key(identity.clone())
            .crypto_provider(Arc::new(peer_crypto::peer_crypto_provider()))
            .alpns(vec![ALPN.to_vec()])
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

        #[cfg(feature = "integration-testing")]
        {
            // Integration tests opt out of the n0 PKARR / DNS address discovery path
            // and register a shared in-process `MemoryLookup` instead.
            let lookup = self
                .network_config
                .address_lookup
                .read()
                .map_err(|_| ErrorKind::Poison("address_lookup"))?
                .clone();

            if let Some(lookup) = lookup {
                endpoint_builder = endpoint_builder
                    .clear_address_lookup()
                    .address_lookup(lookup.clone());
            }

            // Integration tests use a local relay without signed certificates
            endpoint_builder =
                endpoint_builder.ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify());
        }

        let endpoint = select! {
            biased;
            _ = self.stop_manager.cancelled() => return Ok(None),
            _ = iteration_cancellation.cancelled() => return Ok(None),
            endpoint = endpoint_builder.bind() => endpoint?,
        };

        // Register this endpoint's own `addr()` (relay URL + direct addrs) into
        // the shared `MemoryLookup` so other in-process peers can resolve it.
        #[cfg(feature = "integration-testing")]
        {
            if let Some(shared_lookup) = self
                .network_config
                .address_lookup
                .read()
                .map_err(|_| ErrorKind::Poison("address_lookup"))?
                .clone()
            {
                shared_lookup.add_endpoint_info(endpoint.addr());
            }
        }

        select! {
            biased;
            _ = self.stop_manager.cancelled() => {
                endpoint.close().await;
                return Ok(None);
            },
            _ = iteration_cancellation.cancelled() => {
                endpoint.close().await;
                return Ok(None);
            },
            _ = endpoint.online() => (),
        }

        Ok(Some(endpoint))
    }
}
