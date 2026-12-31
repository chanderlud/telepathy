//! Playback of WAV and SEA files, and conversion between them.
//!
//! WAV files can have 8, 16 or 32-bit integer samples, or 32 or 64-bit float samples.
//! Native builds need a Tokio runtime.
//!
//! ```rust,no_run
//! use telepathy_audio::player::AudioPlayer;
//!
//! # async fn play_sound() -> Result<(), Box<dyn std::error::Error>> {
//! let player = AudioPlayer::new(-6.0);
//! let sound = player.play(std::fs::read("sound.wav")?).await?;
//!
//! // The sound plays to its end unless you cancel it.
//! sound.cancel();
//! # Ok(())
//! # }
//! ```

mod playback;
mod processor;
mod sea;
mod source;
mod task;
mod wav;

pub use sea::{check_sea_file, wav_to_sea};

use crate::devices::{CpalAudioHost, DeviceDirection, DeviceError};
use crate::dsp::finite_gain;
use crate::error::{Error, TaskError};
use atomic_float::AtomicF32;
use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{DeviceId, Host};
use playback::play_sound_with_device;
use source::open_frame_source;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use task::spawn_cpu_task;
use tokio::sync::oneshot;
use tokio::sync::{Mutex, Notify};
use tracing::{debug, warn};
#[cfg(target_family = "wasm")]
use wasm_bindgen_futures::spawn_local;

/// Plays WAV and SEA files. Several sounds can play at once.
pub struct AudioPlayer {
    output_volume: Arc<AtomicF32>,
    output_device: Arc<Mutex<Option<DeviceId>>>,
    host: CpalAudioHost,
}

impl AudioPlayer {
    /// The volume is in decibels, and 0 leaves the samples unchanged. So does a volume that
    /// is not finite.
    pub fn new(output_volume_db: f32) -> Self {
        Self::with_host(output_volume_db, CpalAudioHost::new())
    }

    /// Like [`Self::new`], with the devices of `host`.
    pub fn with_host(output_volume_db: f32, host: CpalAudioHost) -> Self {
        Self {
            output_volume: Arc::new(AtomicF32::new(finite_gain(output_volume_db).unwrap_or(1.0))),
            output_device: Default::default(),
            host,
        }
    }

    /// Plays a WAV or SEA file with up to 8 channels at 8 to 192 kHz.
    ///
    /// Returns once playback has started, or an error if the file or the output
    /// device cannot be used.
    pub async fn play(&self, bytes: Vec<u8>) -> Result<SoundHandle, Error> {
        // Parse the whole file first, so a file that cannot be played is
        // reported here instead of after the output stream has started.
        let source = spawn_cpu_task(move || open_frame_source(bytes)).await?;

        let output_device = get_output_device(&self.output_device, self.host.inner()).await?;
        let output_config = output_device.default_output_config().map_err(|source| {
            Error::Device(DeviceError::DefaultConfig {
                direction: DeviceDirection::Output,
                source,
            })
        })?;

        let cancel = Arc::new(Notify::new());
        let cancel_clone = cancel.clone();
        let output_volume = self.output_volume.clone();

        let (init_tx, init_rx) = oneshot::channel::<Result<(), Error>>();

        #[cfg(not(target_family = "wasm"))]
        tokio::spawn(async move {
            if let Err(e) = play_sound_with_device(
                source,
                cancel_clone,
                output_device,
                output_config,
                output_volume,
                init_tx,
            )
            .await
            {
                // The caller already got any initialization error through
                // `init_tx`.
                debug!("Playback error (after init): {:?}", e);
            }
        });

        #[cfg(target_family = "wasm")]
        spawn_local(async move {
            if let Err(e) = play_sound_with_device(
                source,
                cancel_clone,
                output_device,
                output_config,
                output_volume,
                init_tx,
            )
            .await
            {
                debug!("Playback error (after init): {:?}", e);
            }
        });

        match init_rx.await {
            Ok(Ok(())) => Ok(SoundHandle { cancel }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(Error::Task(TaskError::PlaybackInitChannelClosed)),
        }
    }

    /// Sets the volume in decibels for sounds that start later. A volume that is not finite
    /// changes nothing.
    pub fn set_volume(&self, volume_db: f32) {
        match finite_gain(volume_db) {
            Some(gain) => self.output_volume.store(gain, Relaxed),
            None => warn!(volume_db, "player_volume_refused"),
        }
    }

    /// Selects the device for sounds that start later. `None` selects the default device,
    /// which also plays when the selected one is gone.
    pub async fn set_output_device(&self, device_id: Option<DeviceId>) {
        *self.output_device.lock().await = device_id;
    }

    /// Returns the cpal host, for example to look up a `DeviceId`.
    pub fn host(&self) -> Arc<Host> {
        self.host.clone_inner()
    }
}

/// Controls a playing sound, which goes on when the handle is dropped.
pub struct SoundHandle {
    cancel: Arc<Notify>,
}

impl SoundHandle {
    /// Fades the sound out and ends it.
    pub fn cancel(&self) {
        self.cancel.notify_one();
    }
}

/// Falls back to the default device when the configured one is gone.
async fn get_output_device(
    output_device: &Arc<Mutex<Option<DeviceId>>>,
    host: &Host,
) -> Result<cpal::Device, Error> {
    if let Some(ref id) = *output_device.lock().await
        && let Some(device) = host.device_by_id(id)
    {
        return Ok(device);
    }

    host.default_output_device()
        .ok_or(Error::Device(DeviceError::NoOutputDevice))
}

#[cfg(test)]
mod tests;
