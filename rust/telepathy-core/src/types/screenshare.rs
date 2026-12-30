use super::{DartError, VideoCapabilities, VideoSource, VideoUnavailable};
use crate::internal::error::{Error, ErrorKind};
use crate::internal::video::platform::{self, Decoder, Device, Encoder};
use crate::internal::video::{MAX_VIDEO_DIMENSION, VideoMediaDescriptor};
use speedy::{Readable, Writable};
use std::ops::RangeInclusive;
use std::str::FromStr;
use std::sync::Arc;
use tokio::sync::RwLock;

/// The bits per second a screen share can use. The slider in the settings has the same ends.
const VIDEO_BITRATES: RangeInclusive<u32> = 500_000..=10_000_000;

/// The frames per second a screen share can use.
const VIDEO_FRAMERATES: RangeInclusive<u32> = 1..=240;

const VIDEO_DIMENSIONS: RangeInclusive<u32> = 1..=MAX_VIDEO_DIMENSION;

/// The playback window's size when none is stored.
const DEFAULT_PLAYBACK_SIZE: (u32, u32) = (1280, 720);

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
