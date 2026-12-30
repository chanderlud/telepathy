//! Publishes this app's address on a PKARR server and looks up those of its contacts.
//!
//! iroh's own client waits for an answer without a limit, takes one of any size and follows a
//! redirect from HTTPS to plain HTTP. The browser build still uses it.
use crate::types::{NetworkSettingsField, check_server_url};
use futures_util::stream::{self, BoxStream};
use iroh::address_lookup::{
    AddrFilter, AddressLookup, AddressLookupBuilder, AddressLookupBuilderError, EndpointData,
    EndpointInfo, Error, Item, N0_DNS_PKARR_RELAY_PROD, N0_DNS_PKARR_RELAY_STAGING,
};
use iroh::dns::{DNS_TIMEOUT, DnsResolver};
use iroh::endpoint::force_staging_infra;
use iroh::{Endpoint, EndpointId, SecretKey, TransportAddr};
use iroh_dns::pkarr::SignedPacket;
use reqwest::{Client, Response, dns, redirect::Policy};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::select;
use tokio::sync::watch;
use tokio::time::sleep;
use tokio_util::sync::{CancellationToken, DropGuard};
use tracing::{debug, warn};
use url::Url;

/// How long the server may take for a whole answer. iroh shares one lookup among all dials to
/// a contact, so without a limit a server that never answers blocks that contact for good.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// How often the address is published again while it stays the same.
const REPUBLISH_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// How long, in seconds, others may keep the published address.
const RECORD_TTL: u32 = 30;
/// When a server's name is asked for again, in milliseconds after the first request.
const DNS_RETRIES_MS: &[u64] = &[200, 300];
const PROVENANCE: &str = "pkarr";

type RequestError = Box<dyn std::error::Error + Send + Sync>;

/// Adds the lookup on one server to an endpoint.
#[derive(Debug)]
pub(super) struct Discovery {
    server: Url,
}

impl Discovery {
    /// `None` uses n0's server.
    pub(super) fn on(server: Option<Url>) -> Self {
        let default = if force_staging_infra() {
            N0_DNS_PKARR_RELAY_STAGING
        } else {
            N0_DNS_PKARR_RELAY_PROD
        };
        Self {
            server: server.unwrap_or_else(|| default.parse().expect("iroh's URL is valid")),
        }
    }
}

impl AddressLookupBuilder for Discovery {
    fn into_address_lookup(
        self,
        endpoint: &Endpoint,
    ) -> Result<impl AddressLookup, AddressLookupBuilderError> {
        // This also refuses a redirect to HTTP. A server on the local network that is reached
        // over HTTP may not redirect at all.
        let encrypted = self.server.scheme() == "https";
        let redirects = if encrypted {
            Policy::default()
        } else {
            Policy::none()
        };
        let http = Client::builder()
            .tls_backend_preconfigured(endpoint.tls_config().clone())
            .dns_resolver(ServerNames(endpoint.dns_resolver()?.clone()))
            .https_only(encrypted)
            .redirect(redirects)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|error| AddressLookupBuilderError::from_err(PROVENANCE, error))?;
        let records = Records {
            http,
            server: self.server,
        };
        let address = watch::Sender::new(None);
        let stop = CancellationToken::new();
        let publishing = keep_published(
            records.clone(),
            endpoint.secret_key().clone(),
            address.subscribe(),
        );
        tokio::spawn(stop.clone().run_until_cancelled_owned(publishing));
        Ok(ServerLookup {
            records,
            address,
            _stop_publishing: stop.drop_guard(),
        })
    }
}

#[derive(Debug)]
struct ServerLookup {
    records: Records,
    address: watch::Sender<Option<EndpointData>>,
    _stop_publishing: DropGuard,
}

impl AddressLookup for ServerLookup {
    fn publish(&self, data: &EndpointData) {
        // Anyone who knows the Peer ID can read the record, so it names only the relay.
        let public = data.apply_filter(&AddrFilter::relay_only()).into_owned();
        self.address.send_replace(Some(public));
    }

    fn resolve(&self, peer: EndpointId) -> Option<BoxStream<'static, Result<Item, Error>>> {
        let records = self.records.clone();
        Some(Box::pin(stream::once(async move {
            match records.read(peer).await {
                Ok(info) => Ok(Item::new(info, PROVENANCE, None)),
                Err(error) => Err(Error::from_err_box(PROVENANCE, error)),
            }
        })))
    }
}

/// The signed address records on a server.
#[derive(Clone, Debug)]
struct Records {
    http: Client,
    server: Url,
}

impl Records {
    fn url(&self, peer: EndpointId) -> Url {
        let mut url = self.server.clone();
        url.path_segments_mut()
            .expect("the settings take only HTTP and HTTPS URLs, which have a path")
            .push(&peer.to_z32());
        url
    }

    async fn read(&self, peer: EndpointId) -> Result<EndpointInfo, RequestError> {
        let answer = self.http.get(self.url(peer)).send().await;
        let mut answer = accepted(answer)?;
        let mut record = Vec::new();
        while let Some(part) = answer.chunk().await.map_err(reqwest::Error::without_url)? {
            record.extend_from_slice(&part);
            if record.len() > SignedPacket::MAX_BYTES {
                return Err("the answer is longer than a record can be".into());
            }
        }
        let record = SignedPacket::from_relay_payload(&peer, &record)?;
        encrypted_or_local(EndpointInfo::from_pkarr_signed_packet(&record)?)
    }

    async fn write(&self, key: &SecretKey, data: EndpointData) -> Result<(), RequestError> {
        let record = EndpointInfo::from_parts(key.public(), data)
            .to_pkarr_signed_packet(key, RECORD_TTL)?
            .to_relay_payload();
        let answer = self.http.put(self.url(key.public())).body(record).send();
        accepted(answer.await)?;
        Ok(())
    }
}

/// Looks up the names of servers with the endpoint's resolver.
struct ServerNames(DnsResolver);

impl dns::Resolve for ServerNames {
    fn resolve(&self, name: dns::Name) -> dns::Resolving {
        let resolver = self.0.clone();
        Box::pin(async move {
            let found = resolver
                .lookup_ipv4_ipv6_staggered(name.as_str(), DNS_TIMEOUT, DNS_RETRIES_MS)
                .await?;
            let found: Vec<_> = found.map(|address| SocketAddr::new(address, 0)).collect();
            Ok(Box::new(found.into_iter()) as dns::Addrs)
        })
    }
}

/// Leaves out the relays that the user could not choose either. iroh connects to any relay a
/// contact names, and over plain HTTP that shows both Peer IDs to the network.
fn encrypted_or_local(found: EndpointInfo) -> Result<EndpointInfo, RequestError> {
    let allowed = |address: &&TransportAddr| match address {
        TransportAddr::Relay(url) => check_server_url(url, NetworkSettingsField::Relays).is_ok(),
        _ => true,
    };
    let addresses: Vec<_> = found.data.addrs().filter(allowed).cloned().collect();
    if addresses.len() < found.data.addrs().count() {
        warn!(event = "contact_relay_without_https_ignored", peer.id = %found.endpoint_id);
        if addresses.is_empty() {
            return Err("the contact names only relays without HTTPS".into());
        }
    }
    let addresses = EndpointData::new(addresses);
    Ok(EndpointInfo::from_parts(found.endpoint_id, addresses))
}

/// An answer with any other status than success is an error. Errors leave out the URL, which
/// names a Peer ID and reaches the log.
fn accepted(answer: reqwest::Result<Response>) -> Result<Response, RequestError> {
    let answer = answer.map_err(reqwest::Error::without_url)?;
    if !answer.status().is_success() {
        return Err(format!("the server answered {}", answer.status()).into());
    }
    Ok(answer)
}

/// Publishes each new address, and the current one again from time to time.
async fn keep_published(
    records: Records,
    key: SecretKey,
    mut address: watch::Receiver<Option<EndpointData>>,
) {
    let mut failures = 0;
    loop {
        let current = address.borrow_and_update().clone();
        let next = match current {
            None => REPUBLISH_INTERVAL,
            Some(data) => match records.write(&key, data).await {
                Ok(()) => {
                    debug!(event = "address_published");
                    failures = 0;
                    REPUBLISH_INTERVAL
                }
                Err(error) => {
                    failures += 1;
                    warn!(event = "address_publish_failed", %error, failures);
                    Duration::from_secs(failures).min(REPUBLISH_INTERVAL)
                }
            },
        };
        select! {
            changed = address.changed() => if changed.is_err() {
                return;
            },
            _ = sleep(next) => {}
        }
    }
}

#[cfg(test)]
mod tests;
