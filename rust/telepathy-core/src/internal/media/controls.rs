use super::statistics::StatisticsPosts;
use crate::internal::error::ErrorKind;
use crate::internal::{MAX_RINGTONE_LENGTH, Result};
use crate::types::{CodecConfig, Contact};
use atomic_float::AtomicF32;
use iroh::{PublicKey, SecretKey};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex as StdMutex};
use telepathy_audio::RnnModel;
use telepathy_audio::error::AudioFileError;
use telepathy_audio::internal::utils::db_to_multiplier;
use telepathy_audio::player::check_sea_file;
use tokio::sync::{Mutex, Notify, RwLock};
use tracing::error;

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

    /// The output volume in decibels
    output_volume: AtomicF32,

    /// Output samples are multiplied by this number, per-peer
    peer_output_volumes: StdMutex<HashMap<PublicKey, PeerVolume>>,

    /// serializes access to shared volume state
    output_lock: StdMutex<()>,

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
        self.input_multiplier
            .store(db_to_multiplier(decibel), Relaxed);
    }

    pub(crate) fn get_input_volume(&self) -> &Arc<AtomicF32> {
        &self.input_multiplier
    }

    pub(crate) fn set_rms_threshold(&self, decibel: f32) {
        self.rms_threshold.store(db_to_multiplier(decibel), Relaxed);
    }

    pub(crate) fn get_rms_threshold(&self) -> &Arc<AtomicF32> {
        &self.rms_threshold
    }

    pub(crate) fn output_volume_for_peer(&self, peer: PublicKey) -> Result<Arc<AtomicF32>> {
        Ok(self.get_peer_volume(peer)?.multiplier)
    }

    /// updates the base output volume in decibels
    /// all peer output volumes are updated with the new base
    pub(crate) fn set_output_volume(&self, decibel: f32) -> Result<()> {
        let lock = self
            .output_lock
            .lock()
            .map_err(|_| ErrorKind::Poison("output lock mutex poisoned"))?;
        let peer_volume_lock = self
            .peer_output_volumes
            .lock()
            .map_err(|_| ErrorKind::Poison("peer output volume mutex poisoned"))?;
        let old_decibel = self.output_volume.swap(decibel, Relaxed);
        let offset = decibel - old_decibel;
        for peer in peer_volume_lock.values() {
            let new_volume = peer.volume.fetch_add(offset, Relaxed) + offset;
            peer.multiplier.store(db_to_multiplier(new_volume), Relaxed);
        }
        drop(lock);
        Ok(())
    }

    pub(crate) fn set_peer_output_volume(&self, contact: &Contact) -> Result<()> {
        let lock = self
            .output_lock
            .lock()
            .map_err(|_| ErrorKind::Poison("output lock mutex poisoned"))?;
        let global_volume = self.output_volume.load(Relaxed);
        let peer_volume = self.get_peer_volume(contact.peer_id)?;
        let new_volume = global_volume + contact.output_volume;
        peer_volume.volume.store(new_volume, Relaxed);
        peer_volume
            .multiplier
            .store(db_to_multiplier(new_volume), Relaxed);
        drop(lock);
        Ok(())
    }

    pub(crate) fn reset_peer_output_volumes(&self) -> Result<()> {
        self.peer_output_volumes
            .lock()
            .map_err(|_| ErrorKind::Poison("peer output volume mutex poisoned"))?
            .clear();
        Ok(())
    }

    pub(crate) fn reset_peer_output_volume(&self, peer: &PublicKey) -> Result<()> {
        self.peer_output_volumes
            .lock()
            .map_err(|_| ErrorKind::Poison("peer output volume mutex poisoned"))?
            .remove(peer);
        Ok(())
    }

    fn get_peer_volume(&self, peer: PublicKey) -> Result<PeerVolume> {
        Ok(self
            .peer_output_volumes
            .lock()
            .map_err(|_| ErrorKind::Poison("peer output volume mutex poisoned"))?
            .entry(peer)
            // peers from rooms will not have a cached output volume
            .or_insert_with(|| PeerVolume::new(self.output_volume.load(Relaxed)))
            .clone())
    }
}

#[derive(Clone, Default)]
struct PeerVolume {
    /// the volume is stored for updating the multiplier
    volume: Arc<AtomicF32>,

    /// multiplier is shared with the output processor thread
    multiplier: Arc<AtomicF32>,
}

impl PeerVolume {
    fn new(decibel: f32) -> Self {
        Self {
            volume: Arc::new(AtomicF32::new(decibel)),
            multiplier: Arc::new(AtomicF32::new(db_to_multiplier(decibel))),
        }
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

fn lock_audio_test(
    registered: &StdMutex<Option<Arc<Notify>>>,
) -> std::sync::MutexGuard<'_, Option<Arc<Notify>>> {
    registered
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::{AudioControls, check_ringtone};
    use crate::internal::MAX_RINGTONE_LENGTH;
    use crate::types::CodecConfig;
    use std::sync::atomic::Ordering::Relaxed;
    use telepathy_audio::sea::encoder::MAX_VBR_EFFORT;

    #[test]
    fn new_initializes_input_multiplier_at_unity_gain() {
        let state = AudioControls::new(&CodecConfig::default());

        assert_eq!(state.get_input_volume().load(Relaxed), 1.0);
    }

    #[test]
    fn an_audio_test_leaves_no_volume_behind() {
        let audio = std::sync::Arc::new(AudioControls::new(&CodecConfig::default()));
        for _ in 0..3 {
            let test = audio.register_audio_test().expect("no test is running");
            audio.output_volume_for_peer(test.peer()).unwrap();
        }

        assert!(audio.peer_output_volumes.lock().unwrap().is_empty());
    }

    #[test]
    fn a_vbr_effort_past_the_highest_is_limited() {
        let past_the_highest = CodecConfig {
            vbr_effort: u8::MAX,
            ..CodecConfig::default()
        };

        let started_with = AudioControls::new(&past_the_highest);
        assert_eq!(started_with.codec_config().vbr_effort, MAX_VBR_EFFORT);

        let changed_later = AudioControls::new(&CodecConfig::default());
        changed_later.set_codec_config(past_the_highest);
        assert_eq!(changed_later.codec_config().vbr_effort, MAX_VBR_EFFORT);
    }

    #[test]
    fn open_streams_follow_global_and_per_peer_volume_until_reset() {
        use crate::types::Contact;
        use iroh::SecretKey;
        use telepathy_audio::internal::utils::db_to_multiplier;

        let audio = AudioControls::new(&CodecConfig::default());
        let peer = SecretKey::generate().public();
        let other = SecretKey::generate().public();
        let contact = Contact::from_parts(
            uuid::Uuid::new_v4().to_string(),
            "Björk".into(),
            peer.to_string(),
            -3.0,
        )
        .unwrap();
        let stream = audio.output_volume_for_peer(peer).unwrap();
        let room_stream = audio.output_volume_for_peer(other).unwrap();
        audio.set_peer_output_volume(&contact).unwrap();
        assert_eq!(stream.load(Relaxed), db_to_multiplier(-3.0));
        audio.set_output_volume(-6.0).unwrap();
        assert_eq!(stream.load(Relaxed), db_to_multiplier(-9.0));
        assert_eq!(room_stream.load(Relaxed), db_to_multiplier(-6.0));

        audio.reset_peer_output_volume(&peer).unwrap();
        let replacement = audio.output_volume_for_peer(peer).unwrap();
        audio.set_output_volume(-4.0).unwrap();
        assert_eq!(replacement.load(Relaxed), db_to_multiplier(-4.0));
        assert_eq!(room_stream.load(Relaxed), db_to_multiplier(-4.0));
        assert_eq!(stream.load(Relaxed), db_to_multiplier(-9.0));
    }
    #[test]
    fn volumes_and_the_threshold_are_given_in_decibels() {
        let audio = AudioControls::new(&CodecConfig::default());

        audio.set_input_volume(20.0);
        audio.set_rms_threshold(-20.0);

        assert_eq!(audio.get_input_volume().load(Relaxed), 10.0);
        assert!((audio.get_rms_threshold().load(Relaxed) - 0.1).abs() < 1e-6);
    }

    #[test]
    fn only_one_audio_test_is_registered_and_it_can_be_ended() {
        use futures_util::FutureExt;

        let audio = std::sync::Arc::new(AudioControls::default());
        assert!(!audio.end_audio_test());

        let test = audio.register_audio_test().expect("no test is running");
        assert!(audio.register_audio_test().is_none());
        assert!(test.end().notified().now_or_never().is_none());
        assert!(audio.end_audio_test());
        assert!(test.end().notified().now_or_never().is_some());

        drop(test);
        assert!(!audio.end_audio_test());
        assert!(audio.register_audio_test().is_some());
    }

    /// A SEA file with `chunks` silent chunks, padded to `len` bytes per chunk.
    fn ringtone(chunks: usize, len: usize) -> Vec<u8> {
        let mut chunk = vec![0; len];
        // CBR, 4 bits per scale factor, 3 per sample, and 20 frames per scale factor.
        chunk[..4].copy_from_slice(&[1, 0x43, 20, 0x5A]);
        let mut file = b"seac\x01\x01".to_vec();
        file.extend_from_slice(&(len as u16).to_le_bytes());
        file.extend_from_slice(&480_u16.to_le_bytes());
        file.extend_from_slice(&48_000_u32.to_le_bytes());
        file.extend(chunk.repeat(chunks));
        file
    }

    #[test]
    fn a_ringtone_no_contact_could_play_is_refused_and_the_old_one_stays() {
        const MINUTE: usize = 6_000;
        let audio = AudioControls::default();
        let longest = ringtone(MINUTE, 212);
        audio.set_custom_ringtone(Some(longest.clone())).unwrap();

        // Just inside and just outside the size limit, with audio that would be fine.
        let chunk_len = (MAX_RINGTONE_LENGTH - 14) / 100;
        assert!(chunk_len <= u16::MAX as usize);
        let mut largest = ringtone(100, chunk_len);
        largest.resize(MAX_RINGTONE_LENGTH, 0);
        largest.truncate(14 + 100 * chunk_len);
        assert!(check_ringtone(&largest).is_ok());

        for (name, refused, message) in [
            ("empty", Vec::new(), "invalid SEA file"),
            ("without audio", longest[..14].to_vec(), "no audio"),
            ("too long", ringtone(MINUTE + 1, 212), "too long"),
            ("too large", vec![0; MAX_RINGTONE_LENGTH + 1], "too large"),
        ] {
            let error = audio
                .set_custom_ringtone(Some(refused))
                .unwrap_err()
                .to_string();
            assert!(error.contains(message), "{name}: {error}");
            assert_eq!(audio.custom_ringtone(), Some(longest.clone()), "{name}");
        }

        audio.set_custom_ringtone(None).unwrap();
        assert_eq!(audio.custom_ringtone(), None);
    }
}
