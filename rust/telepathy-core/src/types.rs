use crate::internal::error::{Error, ErrorKind};
use crate::internal::messages::Attachment;
use crate::internal::video::platform::{self, Decoder, Device, Encoder};
use crate::internal::video::{MAX_VIDEO_DIMENSION, VideoMediaDescriptor};
use chrono::{DateTime, Local, SecondsFormat, Utc};
use iroh::RelayMap;
use iroh::RelayUrl;
use iroh::address_lookup::memory::MemoryLookup;
use iroh::tls::CaTlsConfig;
pub use iroh::{PublicKey, SecretKey};
use serde::{Serialize, Serializer};
use speedy::{Readable, Writable};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::ops::RangeInclusive;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use telepathy_audio::sea::encoder::MAX_VBR_EFFORT;
use tokio::sync::RwLock;
use url::{Host, Url};
use uuid::Uuid;

/// Contact output gain range in decibels; keep in sync with the contact volume slider.
const MIN_CONTACT_OUTPUT_VOLUME_DB: f32 = -15.0;
const MAX_CONTACT_OUTPUT_VOLUME_DB: f32 = 15.0;

/// The bits per second a screen share can use. The slider in the settings has the same ends.
const VIDEO_BITRATES: RangeInclusive<u32> = 500_000..=10_000_000;

/// The frames per second a screen share can use.
const VIDEO_FRAMERATES: RangeInclusive<u32> = 1..=240;

const VIDEO_DIMENSIONS: RangeInclusive<u32> = 1..=MAX_VIDEO_DIMENSION;

/// The playback window's size when none is stored.
const DEFAULT_PLAYBACK_SIZE: (u32, u32) = (1280, 720);

/// The error message returned when a caller supplies a non-32-byte identity key.
/// Shared by the Flutter binding and the CLI so the user-facing wording stays in sync.
pub const IDENTITY_KEY_LENGTH_MESSAGE: &str = "Key must be 32 bytes";

#[derive(Clone, Debug)]
#[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(opaque))]
pub struct Contact {
    pub(crate) id: String,

    pub(crate) nickname: String,

    /// flutter_rust_bridge:ignore
    pub peer_id: PublicKey,

    pub(crate) output_volume: f32,

    /// In rooms, some contacts are dummy representing unknown peers
    pub(crate) is_room_only: bool,
}

impl Contact {
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn new(nickname: String, peer_id: String) -> Result<Contact, DartError> {
        Ok(Self {
            id: Uuid::new_v4().to_string(),
            nickname,
            peer_id: PublicKey::from_str(&peer_id).map_err(|_| ErrorKind::InvalidContactFormat)?,
            output_volume: 0.0,
            is_room_only: false,
        })
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn from_parts(
        id: String,
        nickname: String,
        peer_id: String,
        output_volume: f32,
    ) -> Result<Contact, DartError> {
        Ok(Self {
            id,
            nickname,
            peer_id: PublicKey::from_str(&peer_id).map_err(|_| ErrorKind::InvalidContactFormat)?,
            output_volume: contact_output_volume_from_parts(output_volume),
            is_room_only: false,
        })
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn peer_id(&self) -> String {
        self.peer_id.to_string()
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn nickname(&self) -> String {
        self.nickname.clone()
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn id(&self) -> String {
        self.id.clone()
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn set_nickname(&mut self, nickname: String) {
        self.nickname = nickname;
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn output_volume(&self) -> f32 {
        self.output_volume
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn set_output_volume(&mut self, decibel: f32) {
        self.output_volume = clamp_contact_output_volume(decibel);
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn pub_clone(&self) -> Contact {
        self.clone()
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(ignore))]
    pub fn get_peer_id(&self) -> PublicKey {
        self.peer_id
    }
}

#[derive(Debug, Serialize, Clone)]
pub enum CallState {
    Connected,
    Waiting,
    RoomJoin(String),
    RoomLeave(String),
    CallEnded(String, bool),
}

/// An offer the user may still accept, which the frontend answers with
/// `answer_call(prompt_id, accept)`. One that ends first is reported as closed.
#[derive(Debug, Clone)]
pub struct IncomingCall {
    /// Identifies this prompt. The call has the same id once the user accepts it.
    pub prompt_id: u32,
    pub peer_id: String,
    /// The caller's custom ringtone, if it sent one.
    pub ringtone: Option<Vec<u8>>,
}

/// One event for the frontend. All of them arrive in emission order through one handler.
#[derive(Debug, Clone)]
pub enum CoreEvent {
    Manager(ManagerState),
    Session {
        peer_id: String,
        status: SessionStatus,
    },
    /// `call_id` names the call, room or audio test the state is about. A later one has a
    /// higher id.
    Call {
        call_id: u32,
        state: CallState,
    },
    IncomingCall(IncomingCall),
    /// The offer behind a prompt ended before the user answered it.
    IncomingCallClosed {
        prompt_id: u32,
    },
    Chat(ReceivedChat),
    Video(VideoLifecycleEvent),
    Statistics(Statistics),
}

#[derive(Debug, Serialize, Clone)]
pub enum SessionStatus {
    Connecting,
    Connected {
        relayed: bool,
        remote_address: String,
    },
    Inactive,
    Unknown,
}

#[derive(Serialize, Clone, Debug)]
pub struct ChatMessage {
    pub text: String,

    pub(crate) receiver: PublicKey,

    #[serde(rename = "time", serialize_with = "serialize_timestamp_rfc3339_utc")]
    pub(crate) timestamp: DateTime<Local>,

    pub(crate) attachments: Vec<Attachment>,
}

impl ChatMessage {
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn time(&self) -> String {
        self.timestamp.format("%l:%M %p").to_string()
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn attachments(&self) -> Vec<(String, Vec<u8>)> {
        self.attachments
            .iter()
            .map(|a| (a.name.clone(), a.data.clone()))
            .collect()
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn clear_attachments(&mut self) {
        for attachment in self.attachments.iter_mut() {
            // Truncating would keep the allocation for as long as the chat is shown.
            attachment.data = Vec::new();
        }
    }
}

/// A file attached to a chat message.
#[derive(Debug, Clone, Serialize)]
pub struct ChatFile {
    pub name: String,
    pub data: Vec<u8>,
}

/// A chat message received from `peer_id`. Plain data: the frontend owns its
/// copy, and the core's is released with the delivery.
#[derive(Debug, Clone)]
pub struct ReceivedChat {
    /// The call the message was sent in, which can be over by now.
    pub call_id: u32,
    pub peer_id: String,
    pub text: String,
    /// The time shown beside the message.
    pub time: String,
    pub attachments: Vec<ChatFile>,
}

/// processed statistics for the frontend
// TODO add packet loss & other connection stats
#[derive(Clone, Default, Debug, Serialize)]
pub struct Statistics {
    /// a percentage of the max input volume in the window
    pub input_level: f32,

    /// a percentage of the max output volume in the window
    pub output_level: f32,

    /// the current call latency
    pub latency: usize,

    /// the approximate upload bandwidth used by the current call
    pub upload_bandwidth: usize,

    /// the approximate download bandwidth used by the current call
    pub download_bandwidth: usize,

    /// the number of output samples that were lost in the interval
    pub loss: usize,
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct VideoSessionId(pub [u8; 16]);

impl VideoSessionId {
    pub(crate) fn new() -> Self {
        Self(Uuid::new_v4().into_bytes())
    }
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoSource {
    Display,
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoRole {
    Sender,
    Receiver,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoPhase {
    /// A local offer is waiting for the peer.
    Offering,
    /// Both sides agreed and media is starting.
    Starting,
    /// Media is flowing.
    Active,
    /// The session ended and its resources were released.
    Terminal,
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoTerminalReason {
    Stopped,
    Rejected,
    Failed,
    TransportEnded,
    Teardown,
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoCodec {
    H264,
    Hevc,
    Av1,
}

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoMediaFormat {
    MpegTs(VideoCodec),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoUnavailable {
    PlatformUnsupported,
    RuntimeUnavailable,
    SourceUnavailable(VideoSource),
    FormatUnavailable(VideoMediaFormat),
    ConfigurationUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VideoSessionIdentity {
    pub peer_id: String,
    pub session_id: VideoSessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum VideoStartOutcome {
    Requested(VideoSessionIdentity),
    Unavailable(VideoUnavailable),
    NoSession,
    AlreadyActive,
    Failed(VideoTerminalReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoStopOutcome {
    Stopped,
    NotFound,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VideoLifecycleEvent {
    pub identity: VideoSessionIdentity,
    pub role: VideoRole,
    pub source: VideoSource,
    pub phase: VideoPhase,
    pub terminal_reason: Option<VideoTerminalReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum VideoCapabilityAvailability {
    Available,
    Unavailable(VideoUnavailable),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VideoSourceCapability {
    pub source: VideoSource,
    pub formats: Vec<VideoMediaFormat>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VideoCapabilities {
    pub send: VideoCapabilityAvailability,
    pub receive: VideoCapabilityAvailability,
    pub send_sources: Vec<VideoSourceCapability>,
    pub receive_formats: Vec<VideoMediaFormat>,
}

impl VideoCapabilities {
    pub(crate) fn formats(
        &self,
        source: VideoSource,
    ) -> std::result::Result<&[VideoMediaFormat], VideoUnavailable> {
        if let VideoCapabilityAvailability::Unavailable(reason) = self.send {
            return Err(reason);
        }
        self.send_sources
            .iter()
            .find(|capability| capability.source == source)
            .map(|capability| capability.formats.as_slice())
            .ok_or(VideoUnavailable::SourceUnavailable(source))
    }
}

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

#[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(opaque))]
#[derive(Clone)]
pub struct ScreenshareConfig {
    capabilities: Arc<platform::CapabilityCache>,

    pub(crate) recording_config: Arc<RwLock<Option<RecordingConfig>>>,

    /// the default width of the playback window
    pub(crate) width: u32,

    /// the default height of the playback window
    pub(crate) height: u32,
}

impl Default for ScreenshareConfig {
    fn default() -> Self {
        let (width, height) = DEFAULT_PLAYBACK_SIZE;
        Self {
            capabilities: Default::default(),
            recording_config: Default::default(),
            width,
            height,
        }
    }
}

impl ScreenshareConfig {
    pub async fn new(buffer: Vec<u8>) -> Self {
        let config = ScreenshareConfigDisk::read_from_buffer(&buffer)
            .map(ScreenshareConfig::from)
            .unwrap_or_default();
        // Warm the probe so the first share or incoming offer does not wait for FFmpeg.
        let capabilities = Arc::clone(&config.capabilities);
        crate::internal::spawn_task(async move {
            capabilities.current().await;
        });
        config
    }

    /// Probes FFmpeg again and returns the encoders and capture devices for settings.
    pub async fn capabilities(&self) -> Capabilities {
        self.capabilities.refresh().await.compatibility().clone()
    }

    pub(crate) async fn video_capabilities(&self) -> VideoCapabilities {
        self.capabilities.current().await.video().clone()
    }

    pub(crate) async fn prepare_video_sender(
        &self,
        source: VideoSource,
    ) -> std::result::Result<(RecordingConfig, VideoMediaDescriptor), VideoUnavailable> {
        let probe = self.capabilities.current().await;
        let formats = probe.video().formats(source)?;
        let config = self
            .recording_config()
            .await
            .ok_or(VideoUnavailable::ConfigurationUnavailable)?;
        let descriptor = platform::prepare_sender(&config, probe.compatibility(), formats)?;
        Ok((config, descriptor))
    }

    pub(crate) async fn prepare_video_receiver(
        &self,
        descriptor: VideoMediaDescriptor,
    ) -> std::result::Result<platform::PlaybackConfig, VideoUnavailable> {
        self.capabilities
            .current()
            .await
            .prepare_receiver(descriptor, self)
    }

    pub async fn recording_config(&self) -> Option<RecordingConfig> {
        self.recording_config.read().await.clone()
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub async fn update_recording_config(
        &self,
        encoder: String,
        device: String,
        bitrate: u32,
        framerate: u32,
        height: Option<u32>,
    ) -> Result<(), DartError> {
        if !VIDEO_BITRATES.contains(&bitrate) {
            return Err(format!(
                "The video bitrate must be between {} and {} bits per second",
                VIDEO_BITRATES.start(),
                VIDEO_BITRATES.end()
            )
            .into());
        }
        if !VIDEO_FRAMERATES.contains(&framerate) {
            return Err(format!(
                "The video framerate must be between {} and {} frames per second",
                VIDEO_FRAMERATES.start(),
                VIDEO_FRAMERATES.end()
            )
            .into());
        }
        if height.is_some_and(|height| !VIDEO_DIMENSIONS.contains(&height)) {
            return Err(format!(
                "The video height must be between {} and {} pixels",
                VIDEO_DIMENSIONS.start(),
                VIDEO_DIMENSIONS.end()
            )
            .into());
        }
        let encoder =
            platform::encoder_from_str(&encoder).map_err(|_| ErrorKind::InvalidEncoder)?;

        let recording_config = RecordingConfig {
            encoder,
            device: Device::from_str(&device).map_err(|_| "Invalid device".to_string())?,
            bitrate,
            framerate,
            height,
        };

        if let Ok(status) = recording_config.test_config().await
            && status.success()
        {
            *self.recording_config.write().await = Some(recording_config);
            return Ok(());
        }

        Err("Invalid configuration".to_string().into())
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    pub async fn update_recording_config(
        &self,
        _encoder: String,
        _device: String,
        _bitrate: u32,
        _framerate: u32,
        _height: Option<u32>,
    ) -> Result<(), DartError> {
        Err(ErrorKind::PlatformUnavailable.into())
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn to_bytes(&self) -> Result<Vec<u8>, DartError> {
        ScreenshareConfigDisk::from(self)
            .write_to_vec()
            .map_err(|error| DartError::from(Error::from(error)))
    }
}

impl From<ScreenshareConfigDisk> for ScreenshareConfig {
    fn from(d: ScreenshareConfigDisk) -> Self {
        let recording_config = d.recording_config.map(|mut config| {
            config.bitrate = config
                .bitrate
                .clamp(*VIDEO_BITRATES.start(), *VIDEO_BITRATES.end());
            config.framerate = config
                .framerate
                .clamp(*VIDEO_FRAMERATES.start(), *VIDEO_FRAMERATES.end());
            config.height = config
                .height
                .filter(|height| VIDEO_DIMENSIONS.contains(height));
            config
        });
        let window_fits =
            VIDEO_DIMENSIONS.contains(&d.width) && VIDEO_DIMENSIONS.contains(&d.height);
        let (width, height) = if window_fits {
            (d.width, d.height)
        } else {
            DEFAULT_PLAYBACK_SIZE
        };
        Self {
            capabilities: Default::default(),
            recording_config: Arc::new(RwLock::new(recording_config)),
            width,
            height,
        }
    }
}

#[derive(Readable, Writable)]
pub(crate) struct ScreenshareConfigDisk {
    pub(crate) recording_config: Option<RecordingConfig>,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl From<&ScreenshareConfig> for ScreenshareConfigDisk {
    fn from(config: &ScreenshareConfig) -> Self {
        Self {
            recording_config: config.recording_config.blocking_read().clone(),
            width: config.width,
            height: config.height,
        }
    }
}

/// How this side encodes its audio in the next call or audio test. Plain data that
/// crosses to the frontend whole. The core limits it when it takes it over.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CodecConfig {
    pub enabled: bool,

    pub vbr: bool,

    /// the compression level
    pub residual_bits: f32,

    /// local VBR encoder effort (0 = fast encoder). Encoder-only, so it is
    /// not negotiated with the peer and applies whenever this side encodes VBR.
    pub vbr_effort: u8,
}

impl CodecConfig {
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(ignore))]
    pub fn new(enabled: bool, vbr: bool, residual_bits: f32) -> Self {
        Self {
            enabled,
            vbr,
            residual_bits,
            vbr_effort: 0,
        }
    }

    /// Clamps the effort, and the bits to what peers accept in an audio header.
    pub(crate) fn within_limits(self) -> Self {
        Self {
            // NaN passes through `clamp`, and `max` replaces it.
            residual_bits: self.residual_bits.clamp(2.0, 8.0).max(2.0),
            vbr_effort: self.vbr_effort.min(MAX_VBR_EFFORT),
            ..self
        }
    }
}

/// capabilities for ffmpeg and ffplay supported by this client
#[derive(Default, Debug, Clone)]
#[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(opaque))]
pub struct Capabilities {
    pub(crate) encoders: Vec<Encoder>,

    pub(crate) _decoders: Vec<Decoder>,

    pub(crate) devices: Vec<Device>,
}

impl Capabilities {
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn encoders(&self) -> Vec<String> {
        self.encoders.iter().map(|e| e.to_string()).collect()
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn devices(&self) -> Vec<String> {
        self.devices.iter().map(|d| d.to_string()).collect()
    }
}

#[derive(Debug, Clone, Readable, Writable)]
#[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(opaque))]
pub struct RecordingConfig {
    pub(crate) encoder: Encoder,

    pub(crate) device: Device,

    pub(crate) bitrate: u32,

    pub(crate) framerate: u32,

    pub(crate) height: Option<u32>,
}

impl RecordingConfig {
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn encoder(&self) -> String {
        let encoder_str: &str = self.encoder.into();
        encoder_str.to_string()
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn device(&self) -> String {
        self.device.to_string()
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn bitrate(&self) -> u32 {
        self.bitrate
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn framerate(&self) -> u32 {
        self.framerate
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn height(&self) -> Option<u32> {
        self.height
    }
}

#[derive(Debug)]
pub struct DartError {
    pub message: String,
}

impl From<Error> for DartError {
    fn from(err: Error) -> Self {
        Self {
            message: err.to_string(),
        }
    }
}

impl From<ErrorKind> for DartError {
    fn from(kind: ErrorKind) -> Self {
        Self {
            message: Error { kind }.to_string(),
        }
    }
}

impl From<String> for DartError {
    fn from(message: String) -> Self {
        Self { message }
    }
}

/// Lifecycle state of the session manager. Leaving `Active` ends every session.
#[derive(Debug, Clone, Serialize)]
pub enum ManagerState {
    Stopped,
    Starting,
    Active,
    Failed,
}

fn contact_output_volume_in_range(decibel: f32) -> bool {
    decibel.is_finite()
        && (MIN_CONTACT_OUTPUT_VOLUME_DB..=MAX_CONTACT_OUTPUT_VOLUME_DB).contains(&decibel)
}

fn contact_output_volume_from_parts(decibel: f32) -> f32 {
    if contact_output_volume_in_range(decibel) {
        decibel
    } else {
        0.0
    }
}

fn clamp_contact_output_volume(decibel: f32) -> f32 {
    if !decibel.is_finite() {
        0.0
    } else {
        decibel.clamp(MIN_CONTACT_OUTPUT_VOLUME_DB, MAX_CONTACT_OUTPUT_VOLUME_DB)
    }
}

fn serialize_timestamp_rfc3339_utc<S>(
    value: &DateTime<Local>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    serializer.serialize_str(
        &value
            .with_timezone(&Utc)
            .to_rfc3339_opts(SecondsFormat::Millis, true),
    )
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

#[cfg(test)]
mod tests {
    use super::{
        Contact, Device, Encoder, NetworkConfig, NetworkSettings, NetworkSettingsField,
        RecordingConfig, ScreenshareConfig, ScreenshareConfigDisk,
    };
    use speedy::{Readable, Writable};

    const VALID_RELAY_A: &str = "https://relay-us.iroh.example/";
    const VALID_RELAY_B: &str = "https://relay-eu.iroh.example/";
    const VALID_PKARR: &str = "https://pkarr.iroh.example/";

    #[test]
    fn a_contact_keeps_its_parts_and_a_volume_the_slider_can_show() {
        let peer = super::SecretKey::generate().public();
        let load = |volume| {
            let id = "0b6f0a52".to_string();
            Contact::from_parts(id, "Žofie".into(), peer.to_string(), volume).unwrap()
        };
        for (stored, loaded) in [
            (-15.0, -15.0),
            (3.5, 3.5),
            (15.0, 15.0),
            (-15.1, 0.0),
            (15.1, 0.0),
            (f32::NAN, 0.0),
            (f32::INFINITY, 0.0),
        ] {
            assert_eq!(load(stored).output_volume(), loaded, "stored as {stored}");
        }
        let mut contact = load(2.0);
        for (set, volume) in [
            (-4.25, -4.25),
            (-15.1, -15.0),
            (90.0, 15.0),
            (f32::NAN, 0.0),
            (f32::NEG_INFINITY, 0.0),
        ] {
            contact.set_output_volume(set);
            assert_eq!(contact.output_volume(), volume, "set to {set}");
        }
        contact.set_nickname("Žofie Nováková".into());
        let copy = contact.pub_clone();
        assert_eq!(copy.id(), "0b6f0a52");
        assert_eq!(copy.nickname(), "Žofie Nováková");
        assert_eq!(copy.peer_id(), peer.to_string());
        assert_eq!(copy.get_peer_id(), peer);

        let (first, second) = (
            Contact::new("A".into(), peer.to_string()).unwrap(),
            Contact::new("B".into(), peer.to_string()).unwrap(),
        );
        assert_ne!(first.id(), second.id());
        assert!(Contact::new("A".into(), "Žofie".into()).is_err());
        assert!(Contact::from_parts("1".into(), "A".into(), String::new(), 0.0).is_err());
    }

    #[test]
    fn a_chat_message_shows_local_time_and_is_exported_in_utc() {
        use chrono::TimeZone;
        let evening = chrono::Local
            .with_ymd_and_hms(2026, 3, 4, 21, 5, 0)
            .unwrap();
        let message = super::ChatMessage {
            text: "Probe um sechs".into(),
            receiver: super::SecretKey::generate().public(),
            timestamp: evening,
            attachments: vec![crate::internal::messages::Attachment {
                name: "Partitur.pdf".into(),
                data: vec![1, 2, 3],
            }],
        };

        assert_eq!(message.time(), " 9:05 PM");
        assert_eq!(
            message.attachments(),
            [("Partitur.pdf".to_string(), vec![1, 2, 3])]
        );
        let exported = serde_json::to_value(&message).unwrap();
        let time = exported["time"].as_str().unwrap();
        assert!(time.ends_with(".000Z"), "{time}");
        let parsed = chrono::DateTime::parse_from_rfc3339(time).unwrap();
        assert_eq!(parsed, evening);
    }

    #[test]
    fn capabilities_name_encoders_and_devices_for_the_settings() {
        let capabilities = super::Capabilities {
            encoders: vec![Encoder::Libx264, Encoder::HevcNvenc],
            _decoders: Vec::new(),
            devices: vec![Device::DesktopDuplication, Device::GdiGrab],
        };
        assert_eq!(capabilities.encoders(), ["libx264", "hevc_nvenc"]);
        assert_eq!(capabilities.devices(), ["Desktop Duplication", "GDI Grab"]);
    }

    /// Peers with other versions send and read these numbers.
    #[test]
    fn each_video_codec_and_reason_keeps_its_number() {
        use super::{VideoCodec, VideoTerminalReason};
        let codecs = [VideoCodec::H264, VideoCodec::Hevc, VideoCodec::Av1];
        for (number, codec) in codecs.into_iter().enumerate() {
            let bytes = (number as u32).to_le_bytes();
            assert_eq!(codec.write_to_vec().unwrap(), bytes, "{codec:?}");
            assert_eq!(VideoCodec::read_from_buffer(&bytes).unwrap(), codec);
        }
        let reasons = [
            VideoTerminalReason::Stopped,
            VideoTerminalReason::Rejected,
            VideoTerminalReason::Failed,
            VideoTerminalReason::TransportEnded,
            VideoTerminalReason::Teardown,
        ];
        for (number, reason) in reasons.into_iter().enumerate() {
            let bytes = (number as u32).to_le_bytes();
            assert_eq!(reason.write_to_vec().unwrap(), bytes, "{reason:?}");
            assert_eq!(
                VideoTerminalReason::read_from_buffer(&bytes).unwrap(),
                reason
            );
        }
        assert!(VideoCodec::read_from_buffer(&3_u32.to_le_bytes()).is_err());
        assert!(VideoTerminalReason::read_from_buffer(&5_u32.to_le_bytes()).is_err());
    }

    #[test]
    fn a_vbr_effort_above_the_maximum_is_lowered() {
        let config = super::CodecConfig {
            vbr_effort: u8::MAX,
            ..super::CodecConfig::new(true, true, 4.5)
        };
        let limited = config.within_limits();
        assert_eq!(limited.vbr_effort, super::MAX_VBR_EFFORT);
        assert_eq!(
            super::CodecConfig {
                vbr_effort: u8::MAX,
                ..limited
            },
            config
        );
    }

    #[test]
    fn clearing_attachments_frees_their_memory() {
        let mut message = super::ChatMessage {
            text: "Partitur".into(),
            receiver: super::SecretKey::generate().public(),
            timestamp: chrono::Local::now(),
            attachments: vec![crate::internal::messages::Attachment {
                name: "clip.bin".into(),
                data: vec![0xa5; 1024 * 1024],
            }],
        };

        message.clear_attachments();

        assert_eq!(message.attachments[0].name, "clip.bin");
        assert_eq!(message.attachments[0].data.capacity(), 0);
    }

    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn fresh_profile_reports_adapter_reason_before_missing_settings() {
        let config = ScreenshareConfig::default();
        let source = super::VideoSource::Display;
        let reason = config.prepare_video_sender(source).await.unwrap_err();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        assert!(matches!(
            reason,
            super::VideoUnavailable::SourceUnavailable(super::VideoSource::Display)
                | super::VideoUnavailable::RuntimeUnavailable
        ));
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        assert_eq!(reason, super::VideoUnavailable::PlatformUnsupported);
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn a_video_setting_out_of_range_is_refused_by_name_and_keeps_the_settings() {
        let config = ScreenshareConfig::default();
        let error = |bitrate, framerate, height| {
            let config = config.clone();
            async move {
                config
                    .update_recording_config(
                        "h264_nvenc".into(),
                        "X11 Grab".into(),
                        bitrate,
                        framerate,
                        height,
                    )
                    .await
                    .unwrap_err()
                    .message
            }
        };
        for bitrate in [0, 499_999, 10_000_001, u32::MAX] {
            let message = error(bitrate, 60, Some(720)).await;
            assert!(message.contains("bitrate must be"), "{bitrate}: {message}");
        }
        for framerate in [0, 241, u32::MAX] {
            let message = error(4_000_000, framerate, None).await;
            assert!(
                message.contains("framerate must be"),
                "{framerate}: {message}"
            );
        }
        for height in [0, 16_385, u32::MAX] {
            let message = error(4_000_000, 60, Some(height)).await;
            assert!(message.contains("height must be"), "{height}: {message}");
        }
        // These are in range, so the settings get as far as a device this build cannot capture.
        for (bitrate, framerate, height) in [
            (500_000, 1, None),
            (10_000_000, 240, Some(1)),
            (4_000_000, 60, Some(16_384)),
        ] {
            assert_eq!(
                error(bitrate, framerate, height).await,
                "Invalid configuration"
            );
        }
        assert!(config.recording_config().await.is_none());
    }

    #[tokio::test]
    async fn a_stored_video_bitrate_is_brought_into_range() {
        for (stored, loaded) in [
            (1, 500_000),
            (500_000, 500_000),
            (10_000_000, 10_000_000),
            (u32::MAX, 10_000_000),
        ] {
            let config = ScreenshareConfig::from(ScreenshareConfigDisk {
                recording_config: Some(RecordingConfig {
                    encoder: Encoder::H264Nvenc,
                    device: Device::X11Grab,
                    bitrate: stored,
                    framerate: 60,
                    height: None,
                }),
                width: 1_280,
                height: 720,
            });

            assert_eq!(
                config.recording_config().await.unwrap().bitrate(),
                loaded,
                "stored as {stored}"
            );
        }
    }

    /// FFmpeg and ffplay refuse these values, and the settings page cannot show or change a
    /// stored height or window size.
    #[tokio::test]
    async fn stored_screenshare_values_that_ffmpeg_refuses_are_replaced() {
        let load = |framerate, capture_height, width, height| {
            let stored = ScreenshareConfigDisk {
                recording_config: Some(RecordingConfig {
                    encoder: Encoder::H264Nvenc,
                    device: Device::GdiGrab,
                    bitrate: 4_000_000,
                    framerate,
                    height: capture_height,
                }),
                width,
                height,
            };
            let bytes = stored.write_to_vec().unwrap();
            ScreenshareConfig::from(ScreenshareConfigDisk::read_from_buffer(&bytes).unwrap())
        };
        for (stored, loaded) in [(0, 1), (1, 1), (120, 120), (240, 240), (u32::MAX, 240)] {
            let recording = load(stored, None, 1280, 720).recording_config().await;
            assert_eq!(recording.unwrap().framerate(), loaded, "stored as {stored}");
        }
        for (stored, loaded) in [
            (Some(0), None),
            (Some(1), Some(1)),
            (Some(16_384), Some(16_384)),
            (Some(16_385), None),
            (Some(u32::MAX), None),
            (None, None),
        ] {
            let recording = load(60, stored, 1280, 720).recording_config().await;
            assert_eq!(recording.unwrap().height(), loaded, "stored as {stored:?}");
        }
        for (stored, loaded) in [
            ((1, 1), (1, 1)),
            ((16_384, 16_384), (16_384, 16_384)),
            ((0, 720), (1280, 720)),
            ((1280, 0), (1280, 720)),
            ((16_385, 900), (1280, 720)),
            ((1600, u32::MAX), (1280, 720)),
        ] {
            let config = load(60, None, stored.0, stored.1);
            assert_eq!(
                (config.width, config.height),
                loaded,
                "stored as {stored:?}"
            );
        }
    }

    #[test]
    fn screenshare_disk_bytes_preserve_desktop_recording_values() {
        let disk = ScreenshareConfigDisk {
            recording_config: Some(RecordingConfig {
                encoder: Encoder::H264Nvenc,
                device: Device::X11Grab,
                bitrate: 4_000_000,
                framerate: 60,
                height: Some(720),
            }),
            width: 1_280,
            height: 720,
        };

        let bytes = disk.write_to_vec().expect("serialize legacy settings");

        assert_eq!(
            bytes,
            [
                1, 1, 0, 0, 0, 4, 0, 0, 0, 0, 9, 61, 0, 60, 0, 0, 0, 1, 208, 2, 0, 0, 0, 5, 0, 0,
                208, 2, 0, 0,
            ]
        );
    }

    #[test]
    fn old_screenshare_bytes_load_and_roundtrip_exactly() {
        let old_bytes = [
            1, 1, 0, 0, 0, 4, 0, 0, 0, 0, 9, 61, 0, 60, 0, 0, 0, 1, 208, 2, 0, 0, 0, 5, 0, 0, 208,
            2, 0, 0,
        ];

        let disk = ScreenshareConfigDisk::read_from_buffer(&old_bytes)
            .expect("load persisted screenshare settings");
        let config = ScreenshareConfig::from(disk);

        assert_eq!(
            config.to_bytes().expect("roundtrip screenshare settings"),
            old_bytes
        );
        let recording = config
            .recording_config
            .blocking_read()
            .clone()
            .expect("persisted recording config");
        assert_eq!(recording.encoder(), "h264_nvenc");
        assert_eq!(recording.device(), "X11 Grab");
        assert_eq!(recording.bitrate(), 4_000_000);
        assert_eq!(recording.framerate(), 60);
        assert_eq!(recording.height(), Some(720));
        assert_eq!(config.width, 1_280);
        assert_eq!(config.height, 720);
    }

    fn full_settings() -> NetworkSettings {
        NetworkSettings {
            listen_port: 40_142,
            bind_addresses: vec!["0.0.0.0".into(), "::1".into()],
            relays: Some(vec![VALID_RELAY_A.into(), VALID_RELAY_B.into()]),
            pkarr_relay: Some(VALID_PKARR.into()),
        }
    }

    /// The relays come back in the order of the map, so they are compared sorted.
    fn read_back(settings: NetworkSettings) -> NetworkSettings {
        let mut settings = NetworkConfig::new(settings)
            .expect("valid settings")
            .settings();
        if let Some(relays) = &mut settings.relays {
            relays.sort();
        }
        settings
    }

    #[test]
    fn network_settings_read_back_as_they_were_given() {
        let mut full = full_settings();
        full.relays.as_mut().unwrap().sort();
        for settings in [full, NetworkSettings::default()] {
            assert_eq!(read_back(settings.clone()), settings);
        }
        for listen_port in [0, 1, 65_535] {
            let settings = NetworkSettings {
                listen_port,
                ..full_settings()
            };
            assert_eq!(read_back(settings).listen_port, listen_port);
        }
    }

    #[test]
    fn refused_network_settings_change_nothing() {
        let config = NetworkConfig::new(full_settings()).unwrap();
        let before = config.settings();
        let defaults = || NetworkSettings::default().try_into().unwrap();

        assert_eq!(
            config.replace_if_admitted(defaults(), || Err::<(), _>("in a call")),
            Err("in a call")
        );
        assert_eq!(config.settings(), before);
        assert_eq!(
            config.replace_if_admitted(defaults(), || Ok::<_, ()>(7)),
            Ok(7)
        );
        assert_eq!(config.clone().settings(), NetworkSettings::default());
    }

    #[test]
    fn urls_read_back_in_the_form_the_backend_writes() {
        let settings = NetworkSettings {
            relays: Some(vec!["https://relay-us.iroh.example".into()]),
            pkarr_relay: Some("https://pkarr.iroh.example".into()),
            ..NetworkSettings::default()
        };

        let written = read_back(settings);

        assert_eq!(written.relays, Some(vec![VALID_RELAY_A.into()]));
        assert_eq!(written.pkarr_relay.as_deref(), Some(VALID_PKARR));
    }

    /// The app publishes its relay's URL in a record that anyone with its Peer ID can read.
    #[test]
    fn a_password_in_a_url_is_kept_for_discovery_and_never_for_a_relay() {
        let url = "https://amina:s3cret@iroh.example:8443/";
        let written = read_back(NetworkSettings {
            relays: Some(vec![url.into()]),
            pkarr_relay: Some(url.into()),
            ..NetworkSettings::default()
        });

        assert_eq!(written.relays.unwrap(), ["https://iroh.example:8443/"]);
        assert_eq!(written.pkarr_relay.as_deref(), Some(url));
    }

    #[test]
    fn a_slash_at_the_end_of_the_discovery_path_makes_no_difference() {
        for (url, expected) in [
            ("https://iroh.example/pkarr/", "https://iroh.example/pkarr"),
            ("https://iroh.example/pkarr", "https://iroh.example/pkarr"),
            ("https://iroh.example/", "https://iroh.example/"),
            (
                "https://iroh.example/?key=a/",
                "https://iroh.example/?key=a/",
            ),
        ] {
            let written = read_back(NetworkSettings {
                pkarr_relay: Some(url.into()),
                ..NetworkSettings::default()
            });

            assert_eq!(written.pkarr_relay.as_deref(), Some(expected));
        }
    }

    #[test]
    fn both_server_settings_allow_http_only_on_local_networks() {
        for url in [
            "https://relay.example.org",
            "http://localhost:3340",
            "http://LOCALHOST.:8080/pkarr",
            "http://127.0.0.2",
            "http://10.0.0.1",
            "http://172.31.255.254",
            "http://192.168.254.2:8080/pkarr",
            "http://[::1]",
            "http://[fd12::1]",
            "http://0x7f.1",
            "http://2130706433",
            "http://012.0.0.1",
            "http://localhost#@relay.example.org",
            "http://localhost:0",
        ] {
            assert!(super::is_allowed_server_url(url.into()), "{url}");
            let settings = NetworkSettings {
                relays: Some(vec![url.into()]),
                pkarr_relay: Some(url.into()),
                ..NetworkSettings::default()
            };
            NetworkConfig::new(settings).unwrap();
        }
        for url in [
            "http://relay.example.org",
            "http://localhost.example.org",
            "http://127.0.0.1@relay.example.org",
            "http://172.32.0.1",
            "http://192.0.2.2",
            "http://[2606:4700:4700::1111]",
            "http://[::ffff:8.8.8.8]",
            "http://[::ffff:127.0.0.1]",
            "http://010.0.0.1",
            "http://0x08080808",
            "http://0.0.0.0",
            "http://169.254.0.1",
            "http://100.64.0.1",
            "http://[fe80::1]",
            "http://192.167.255.255",
            "http://localhost..",
            "http://localhost%2eexample.org",
            "http://localhost:65536",
            " https://relay.example.org",
            "ht\ntps://relay.example.org",
            "ws://localhost",
            "file:///tmp/relay",
            "https:relay.example.org",
            "https:///missing-host",
        ] {
            assert!(!super::is_allowed_server_url(url.into()), "{url}");
            let relays = NetworkSettings {
                relays: Some(vec![VALID_RELAY_A.into(), url.into()]),
                ..full_settings()
            };
            let pkarr = NetworkSettings {
                pkarr_relay: Some(url.into()),
                ..full_settings()
            };
            for (settings, field) in [
                (relays, NetworkSettingsField::Relays),
                (pkarr, NetworkSettingsField::PkarrRelay),
            ] {
                let error = NetworkConfig::new(settings).unwrap_err();
                assert_eq!(error.field, Some(field), "{url}");
            }
        }
    }

    #[test]
    fn a_relay_map_cannot_introduce_a_public_http_server() {
        let config = NetworkConfig::default();
        let relays = iroh::RelayMap::try_from_iter([VALID_RELAY_A]).unwrap();
        config.set_relay_map(Some(relays.clone())).unwrap();
        let original = config.settings();
        let url: iroh::RelayUrl = "http://public.example.org".parse().unwrap();
        relays.insert(url.clone(), std::sync::Arc::new(url.into()));
        assert_eq!(config.settings(), original);
        let error = config.set_relay_map(Some(relays)).unwrap_err();
        assert_eq!(error.field, Some(NetworkSettingsField::Relays));
        assert_eq!(config.settings(), original);
    }

    #[test]
    fn a_setting_that_cannot_be_read_is_named() {
        let with_relays = |urls: &[&str]| NetworkSettings {
            relays: Some(urls.iter().map(ToString::to_string).collect()),
            ..full_settings()
        };
        let with_addresses = |addresses: &[&str]| NetworkSettings {
            bind_addresses: addresses.iter().map(ToString::to_string).collect(),
            ..full_settings()
        };
        let with_pkarr = |url: &str| NetworkSettings {
            pkarr_relay: Some(url.into()),
            ..full_settings()
        };
        use NetworkSettingsField::*;
        for (settings, field) in [
            (with_addresses(&["not-an-ip"]), BindAddresses),
            (with_addresses(&["127.0.0.1", "256.0.0.1"]), BindAddresses),
            (with_addresses(&[""]), BindAddresses),
            (with_relays(&["not a url"]), Relays),
            (with_relays(&["relay.example.com"]), Relays),
            (with_relays(&[VALID_RELAY_A, "http:// bad url"]), Relays),
            (with_pkarr("pkarr.example.com"), PkarrRelay),
            (with_pkarr("://no-scheme"), PkarrRelay),
        ] {
            let error = NetworkConfig::new(settings.clone()).expect_err("invalid settings");

            assert_eq!(error.field, Some(field), "{settings:?}");
            assert!(!error.message.is_empty());
        }
    }
}
