use super::statistics::StatisticsPosts;
use crate::engine::error::ErrorKind;
use crate::engine::{MAX_RINGTONE_LENGTH, Result};
use crate::types::contact::clamp_contact_output_volume;
use crate::types::{CodecConfig, Contact};
use atomic_float::AtomicF32;
use iroh::{PublicKey, SecretKey};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use telepathy_audio::RnnModel;
use telepathy_audio::dsp::{db_to_multiplier, finite_gain};
use telepathy_audio::error::AudioFileError;
use telepathy_audio::player::check_sea_file;
use tokio::sync::{Mutex, Notify, RwLock};
use tracing::{error, warn};

/// Shared by all streams and sessions on a handle. Open streams keep their atomic
/// controls, while new streams read the latest device preferences.
#[derive(Default)]
pub(crate) struct AudioControls {
    pub(crate) denoise: AtomicBool,

    pub(crate) denoise_model: RwLock<RnnModel>,

    pub(crate) input_device: Mutex<Option<String>>,

    pub(crate) output_device: Mutex<Option<String>>,

    /// Ends the registered audio test, from its request until it has released
    /// the call slot.
    end_audio_test: StdMutex<Option<Arc<Notify>>>,

    pub(crate) deafened: Arc<AtomicBool>,

    pub(crate) muted: Arc<AtomicBool>,

    pub(crate) play_custom_ringtones: AtomicBool,

    /// The SEA file sent to a contact with each call, if any
    custom_ringtone: StdMutex<Option<Vec<u8>>>,

    pub(crate) efficiency_mode: AtomicBool,

    /// Pauses statistics callbacks when window is minimized
    pub(crate) statistics_paused: Arc<AtomicBool>,

    /// Orders statistics across calls, so a call that ended never reports after
    /// the call that followed it.
    pub(crate) statistics_posts: StatisticsPosts,

    codec_config: StdMutex<CodecConfig>,

    rms_threshold: Arc<AtomicF32>,

    /// Every input sample is multiplied by this number
    input_multiplier: Arc<AtomicF32>,

    /// The output volume in decibels. It changes only under the lock of
    /// `peer_output_volumes`, which are derived from it.
    output_volume: AtomicF32,

    peer_output_volumes: StdMutex<HashMap<PublicKey, PeerVolume>>,

    /// The volumes in decibels of room members who are not contacts. They outlive the
    /// members' sessions, because nothing else keeps them while a member reconnects.
    member_volumes: StdMutex<HashMap<PublicKey, f32>>,

    /// global audio sequence number
    pub(crate) audio_sequence: Arc<AtomicU32>,
}

impl AudioControls {
    /// What the next call or audio test encodes with.
    pub(crate) fn codec_config(&self) -> CodecConfig {
        *self
            .codec_config
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn set_codec_config(&self, config: CodecConfig) {
        *self
            .codec_config
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config.within_limits();
    }

    pub(crate) fn new(codec_config: &CodecConfig) -> Self {
        Self {
            codec_config: StdMutex::new(codec_config.within_limits()),
            input_multiplier: Arc::new(AtomicF32::new(1.0)),
            ..Self::default()
        }
    }

    /// Registers a requested audio test, so `end_call` can stop it before it
    /// takes the call slot. Returns `None` while another test is registered.
    pub(crate) fn register_audio_test(self: &Arc<Self>) -> Option<AudioTestRegistration> {
        let mut registered = lock_audio_test(&self.end_audio_test);
        if registered.is_some() {
            return None;
        }
        let end = Arc::new(Notify::new());
        *registered = Some(Arc::clone(&end));
        Some(AudioTestRegistration {
            controls: Arc::clone(self),
            end,
            peer: SecretKey::generate().public(),
        })
    }

    /// Asks the registered audio test to end. Returns false when none is.
    pub(crate) fn end_audio_test(&self) -> bool {
        let registered = lock_audio_test(&self.end_audio_test);
        match registered.as_ref() {
            Some(end) => {
                end.notify_one();
                true
            }
            None => false,
        }
    }

    /// Contacts receive the ringtone as it is, so anything but a SEA file they can play
    /// is refused and the current ringtone stays in use.
    pub(crate) fn set_custom_ringtone(&self, ringtone: Option<Vec<u8>>) -> Result<()> {
        if let Some(ringtone) = &ringtone {
            check_ringtone(ringtone)?;
        }
        *self
            .custom_ringtone
            .lock()
            .map_err(|_| ErrorKind::Poison("custom ringtone mutex poisoned"))? = ringtone;
        Ok(())
    }

    pub(crate) fn custom_ringtone(&self) -> Option<Vec<u8>> {
        self.custom_ringtone
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(crate) fn set_input_volume(&self, decibel: f32) {
        if let Some(gain) = usable_gain("input_volume", decibel) {
            self.input_multiplier.store(gain, Relaxed);
        }
    }

    pub(crate) fn get_input_volume(&self) -> &Arc<AtomicF32> {
        &self.input_multiplier
    }

    pub(crate) fn set_rms_threshold(&self, decibel: f32) {
        if let Some(gain) = usable_gain("rms_threshold", decibel) {
            self.rms_threshold.store(gain, Relaxed);
        }
    }

    pub(crate) fn get_rms_threshold(&self) -> &Arc<AtomicF32> {
        &self.rms_threshold
    }

    /// The gain of a peer's stream, which follows later changes of either volume.
    pub(crate) fn output_volume_for_peer(&self, peer: PublicKey) -> Result<Arc<AtomicF32>> {
        let mut peers = self.lock_peer_volumes()?;
        // peers from rooms will not have a cached output volume
        let volume = peers.entry(peer).or_insert_with(|| self.new_peer_volume());
        Ok(Arc::clone(&volume.multiplier))
    }

    /// updates the base output volume in decibels
    /// all peer output volumes are updated with the new base
    pub(crate) fn set_output_volume(&self, decibel: f32) -> Result<()> {
        if usable_gain("output_volume", decibel).is_none() {
            return Ok(());
        }
        let peers = self.lock_peer_volumes()?;
        self.output_volume.store(decibel, Relaxed);
        for peer in peers.values() {
            peer.follow(decibel);
        }
        Ok(())
    }

    pub(crate) fn set_peer_output_volume(&self, contact: &Contact) -> Result<()> {
        self.adjust_peer_volume(contact.peer_id, contact.output_volume)
    }

    /// Sets the volume of a room member who is not a contact.
    pub(crate) fn set_member_volume(&self, peer: PublicKey, decibel: f32) -> Result<()> {
        let decibel = clamp_contact_output_volume(decibel);
        self.lock_member_volumes()?.insert(peer, decibel);
        self.adjust_peer_volume(peer, decibel)
    }

    pub(crate) fn member_volume(&self, peer: &PublicKey) -> Result<f32> {
        let volumes = self.lock_member_volumes()?;
        Ok(volumes.get(peer).copied().unwrap_or_default())
    }

    fn adjust_peer_volume(&self, peer: PublicKey, decibel: f32) -> Result<()> {
        let mut peers = self.lock_peer_volumes()?;
        let volume = peers.entry(peer).or_insert_with(|| self.new_peer_volume());
        volume.adjustment = decibel;
        volume.follow(self.output_volume.load(Relaxed));
        Ok(())
    }

    pub(crate) fn reset_peer_output_volumes(&self) -> Result<()> {
        self.lock_peer_volumes()?.clear();
        Ok(())
    }

    pub(crate) fn reset_peer_output_volume(&self, peer: &PublicKey) -> Result<()> {
        self.lock_peer_volumes()?.remove(peer);
        Ok(())
    }

    fn new_peer_volume(&self) -> PeerVolume {
        let volume = PeerVolume::default();
        volume.follow(self.output_volume.load(Relaxed));
        volume
    }

    fn lock_peer_volumes(&self) -> Result<MutexGuard<'_, HashMap<PublicKey, PeerVolume>>> {
        Ok(self
            .peer_output_volumes
            .lock()
            .map_err(|_| ErrorKind::Poison("peer output volume mutex poisoned"))?)
    }

    fn lock_member_volumes(&self) -> Result<MutexGuard<'_, HashMap<PublicKey, f32>>> {
        Ok(self
            .member_volumes
            .lock()
            .map_err(|_| ErrorKind::Poison("member volume mutex poisoned"))?)
    }
}

#[derive(Default)]
struct PeerVolume {
    /// The contact's own volume in decibels, which adds to the output volume.
    adjustment: f32,

    /// Shared with the output processor thread, which multiplies samples by it.
    multiplier: Arc<AtomicF32>,
}

impl PeerVolume {
    fn follow(&self, output_volume: f32) {
        self.multiplier
            .store(db_to_multiplier(output_volume + self.adjustment), Relaxed);
    }
}

/// A registered audio test. `end_call` notifies [`Self::end`]; dropping the
/// registration, on any path out of the test, clears it.
pub(crate) struct AudioTestRegistration {
    controls: Arc<AudioControls>,
    end: Arc<Notify>,
    /// Stands in for the peer that the test plays.
    peer: PublicKey,
}

impl AudioTestRegistration {
    pub(crate) fn peer(&self) -> PublicKey {
        self.peer
    }

    /// Notified when `end_call` asks the test to end.
    pub(crate) fn end(&self) -> &Arc<Notify> {
        &self.end
    }
}

impl Drop for AudioTestRegistration {
    fn drop(&mut self) {
        lock_audio_test(&self.controls.end_audio_test)
            .take_if(|registered| Arc::ptr_eq(registered, &self.end));
        if let Err(error) = self.controls.reset_peer_output_volume(&self.peer) {
            error!(event = "audio_test_volume_reset_failed", %error);
        }
    }
}

/// Checks that a ringtone is a SEA file that is small enough to send and that the
/// contact's player accepts.
pub(crate) fn check_ringtone(ringtone: &[u8]) -> Result<()> {
    if ringtone.len() > MAX_RINGTONE_LENGTH {
        return Err(ErrorKind::RingtoneTooLarge.into());
    }
    match check_sea_file(ringtone) {
        Ok(()) => Ok(()),
        Err(telepathy_audio::Error::AudioFile(AudioFileError::TooLarge { .. })) => {
            Err(ErrorKind::RingtoneTooLong.into())
        }
        Err(error) => Err(error.into()),
    }
}

/// Returns the gain of a level that can be used and logs one that cannot. The app applies
/// stored levels while it starts, so the caller keeps its last level instead of failing.
fn usable_gain(setting: &'static str, decibel: f32) -> Option<f32> {
    let gain = finite_gain(decibel);
    if gain.is_none() {
        warn!(event = "audio_level_refused", setting, decibel);
    }
    gain
}

fn lock_audio_test(
    registered: &StdMutex<Option<Arc<Notify>>>,
) -> MutexGuard<'_, Option<Arc<Notify>>> {
    registered
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests;
