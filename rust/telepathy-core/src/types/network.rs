use crate::internal::error::Error;
use iroh::RelayMap;
use iroh::RelayUrl;
use iroh::address_lookup::memory::MemoryLookup;
use iroh::tls::CaTlsConfig;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use url::{Host, Url};

/// The network settings as the user enters them. Plain data that crosses to the
/// frontend whole. It is checked when it is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkSettings {
    /// Zero lets the system choose.
    pub listen_port: u16,
    pub bind_addresses: Vec<String>,
    /// `None` uses the default relays.
    pub relays: Option<Vec<String>>,
    /// `None` uses the default Pkarr relay.
    pub pkarr_relay: Option<String>,
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            listen_port: 0,
            bind_addresses: vec![
                Ipv4Addr::UNSPECIFIED.to_string(),
                Ipv6Addr::UNSPECIFIED.to_string(),
            ],
            relays: None,
            pkarr_relay: None,
        }
    }
}

impl From<&ParsedNetworkSettings> for NetworkSettings {
    fn from(parsed: &ParsedNetworkSettings) -> Self {
        Self {
            listen_port: parsed.listen_port,
            bind_addresses: parsed
                .bind_addresses
                .iter()
                .map(ToString::to_string)
                .collect(),
            relays: parsed.relays.as_ref().map(|relays| {
                let urls: Vec<RelayUrl> = relays.urls();
                urls.iter().map(ToString::to_string).collect()
            }),
            pkarr_relay: parsed.pkarr_relay.as_ref().map(ToString::to_string),
        }
    }
}

/// Settings the session manager has taken over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedNetworkSettings {
    /// The settings as the backend writes them, for example with a trailing slash on a URL.
    pub settings: NetworkSettings,
    /// Why the manager cannot connect with them yet. It keeps them and keeps trying, because
    /// they can be right for a user who is offline.
    pub connection_error: Option<String>,
}

/// The setting a [`NetworkSettingsError`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkSettingsField {
    BindAddresses,
    Relays,
    PkarrRelay,
}

/// Why network settings were not applied. Nothing has changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkSettingsError {
    /// The setting that could not be read, or `None` when the change itself was refused, as
    /// during a call.
    pub field: Option<NetworkSettingsField>,
    pub message: String,
}

impl NetworkSettingsError {
    fn invalid(field: NetworkSettingsField, error: impl ToString) -> Self {
        Self {
            field: Some(field),
            message: error.to_string(),
        }
    }

    pub(crate) fn refused(error: Error) -> Self {
        Self {
            field: None,
            message: error.to_string(),
        }
    }
}

/// Network settings in the form an endpoint is built from.
#[derive(Debug, Clone)]
pub(crate) struct ParsedNetworkSettings {
    pub(crate) listen_port: u16,
    pub(crate) bind_addresses: Vec<IpAddr>,
    pub(crate) relays: Option<RelayMap>,
    pub(crate) pkarr_relay: Option<Url>,
}

impl TryFrom<NetworkSettings> for ParsedNetworkSettings {
    type Error = NetworkSettingsError;

    fn try_from(settings: NetworkSettings) -> Result<Self, NetworkSettingsError> {
        let bind_addresses = settings
            .bind_addresses
            .iter()
            .map(|address| IpAddr::from_str(address))
            .collect::<Result<_, _>>()
            .map_err(|error| {
                NetworkSettingsError::invalid(NetworkSettingsField::BindAddresses, error)
            })?;
        let relays = settings
            .relays
            .map(|urls| {
                urls.iter()
                    .map(|url| {
                        let mut url = parse_server_url(url, NetworkSettingsField::Relays)?;
                        // A relay never gets them, and the app publishes the URL for its contacts.
                        _ = url.set_username("");
                        _ = url.set_password(None);
                        Ok(RelayUrl::from(url))
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map(RelayMap::from_iter)
            })
            .transpose()?;
        let pkarr_relay = settings
            .pkarr_relay
            .map(|url| parse_server_url(&url, NetworkSettingsField::PkarrRelay))
            .transpose()?
            .map(|mut url| {
                // The Peer ID is added as a segment, which would leave an empty one before it.
                if let Ok(mut path) = url.path_segments_mut() {
                    path.pop_if_empty();
                }
                url
            });
        Ok(Self {
            listen_port: settings.listen_port,
            bind_addresses,
            relays,
            pkarr_relay,
        })
    }
}

/// How the endpoints of one handle are built. Clones share it.
#[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(ignore))]
#[derive(Clone, Debug)]
pub struct NetworkConfig {
    values: Arc<StdMutex<NetworkValues>>,
}

impl NetworkConfig {
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(ignore))]
    pub fn new(settings: NetworkSettings) -> Result<Self, NetworkSettingsError> {
        Ok(Self {
            values: Arc::new(StdMutex::new(NetworkValues {
                settings: settings.try_into()?,
                address_lookup: None,
                tls_config: None,
            })),
        })
    }

    fn values(&self) -> std::sync::MutexGuard<'_, NetworkValues> {
        self.values
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// What the next endpoint is built from.
    pub(crate) fn snapshot(&self) -> NetworkValues {
        self.values().clone()
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(ignore))]
    pub fn settings(&self) -> NetworkSettings {
        NetworkSettings::from(&self.values().settings)
    }

    /// Replaces the user's settings if `admit` succeeds. They stay locked meanwhile, so
    /// that no endpoint is built from refused settings, and one that `admit` sets off is
    /// built from the new ones.
    pub(crate) fn replace_if_admitted<T, E>(
        &self,
        settings: ParsedNetworkSettings,
        admit: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let mut values = self.values();
        let admitted = admit()?;
        values.settings = settings;
        Ok(admitted)
    }

    /// Replaces the relay map for every endpoint built afterwards. A map carries
    /// per-relay settings that a URL cannot, such as the QUIC address-discovery port.
    /// `None` uses the default relays.
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(ignore))]
    pub fn set_relay_map(&self, relays: Option<RelayMap>) -> Result<(), NetworkSettingsError> {
        // A cloned RelayMap shares mutable entries. Keep only the snapshot we validated.
        let relays = relays.map(|map| map.relays::<Vec<_>>());
        if let Some(entries) = &relays {
            for entry in entries {
                check_server_url(&entry.url, NetworkSettingsField::Relays)?;
            }
        }
        self.values().settings.relays = relays.map(RelayMap::from_iter);
        Ok(())
    }

    /// Replaces PKARR address discovery with `lookup`; `None` restores the
    /// production lookups. Applies to every endpoint built afterwards.
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(ignore))]
    pub fn set_address_lookup(&self, lookup: Option<MemoryLookup>) {
        self.values().address_lookup = lookup;
    }

    /// Sets the TLS configuration of relay connections for every endpoint built
    /// afterwards. `None` verifies against the platform roots.
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(ignore))]
    pub fn set_tls_config(&self, config: Option<CaTlsConfig>) {
        self.values().tls_config = config;
    }
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self::new(NetworkSettings::default()).expect("the default network settings are valid")
    }
}

#[derive(Debug, Clone)]
pub(crate) struct NetworkValues {
    pub(crate) settings: ParsedNetworkSettings,

    /// Replaces PKARR address discovery when set, so that peers in one process
    /// can resolve each other.
    pub(crate) address_lookup: Option<MemoryLookup>,

    /// How relay certificates are verified. `None` uses the platform roots.
    pub(crate) tls_config: Option<CaTlsConfig>,
}

/// Settings uses the same server policy as the endpoint.
#[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
pub fn is_allowed_server_url(url: String) -> bool {
    parse_server_url(&url, NetworkSettingsField::Relays).is_ok()
}

fn parse_server_url(input: &str, field: NetworkSettingsField) -> Result<Url, NetworkSettingsError> {
    let url = Url::parse(input).map_err(|error| NetworkSettingsError::invalid(field, error))?;
    if !input.split_once("://").is_some_and(|(scheme, rest)| {
        scheme.eq_ignore_ascii_case(url.scheme()) && !rest.starts_with(['/', '?', '#', '\\'])
    }) {
        return Err(NetworkSettingsError::invalid(
            field,
            "Enter a full server URL",
        ));
    }
    check_server_url(&url, field)?;
    Ok(url)
}

pub(crate) fn check_server_url(
    url: &Url,
    field: NetworkSettingsField,
) -> Result<(), NetworkSettingsError> {
    // Never resolve a name to decide whether it is safe to use HTTP.
    let local = match url.host() {
        Some(Host::Domain(name)) => matches!(name, "localhost" | "localhost."),
        Some(Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private(),
        Some(Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unique_local(),
        None => false,
    };
    if url.scheme() == "https" || (url.scheme() == "http" && local) {
        Ok(())
    } else {
        Err(NetworkSettingsError::invalid(
            field,
            "Use HTTPS unless the server is on localhost or a private IP address",
        ))
    }
}
