use super::statistics::StatisticsPosts;
use crate::internal::error::ErrorKind;
use crate::internal::{MAX_RINGTONE_LENGTH, Result};
use crate::types::{CodecConfig, Contact};
use atomic_float::AtomicF32;
use iroh::{PublicKey, SecretKey};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use telepathy_audio::RnnModel;
use telepathy_audio::error::AudioFileError;
use telepathy_audio::internal::utils::{db_to_multiplier, finite_gain};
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
        let mut peers = self.lock_peer_volumes()?;
        let volume = peers
            .entry(contact.peer_id)
            .or_insert_with(|| self.new_peer_volume());
        volume.adjustment = contact.output_volume;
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
        assert_eq!(replacement.load(Relaxed), db_to_multiplier(-6.0));
        audio.set_output_volume(-4.0).unwrap();
        assert_eq!(replacement.load(Relaxed), db_to_multiplier(-4.0));
        assert_eq!(room_stream.load(Relaxed), db_to_multiplier(-4.0));
        assert_eq!(stream.load(Relaxed), db_to_multiplier(-9.0));

        audio.set_peer_output_volume(&contact).unwrap();
        audio.reset_peer_output_volumes().unwrap();
        let after_reset = audio.output_volume_for_peer(peer).unwrap();
        assert_eq!(after_reset.load(Relaxed), db_to_multiplier(-4.0));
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

        // Exactly at the size limit. The last chunk is cut in the padding after its audio.
        let mut largest = ringtone(101, MAX_RINGTONE_LENGTH / 100 - 100);
        largest.truncate(MAX_RINGTONE_LENGTH);
        assert_eq!(largest.len(), MAX_RINGTONE_LENGTH);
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

    /// Levels reach these setters from stored settings, so a broken one must not outlive
    /// the next valid one.
    #[test]
    fn a_level_without_a_finite_gain_is_refused_and_leaves_no_trace() {
        use crate::types::Contact;
        use iroh::SecretKey;
        use telepathy_audio::internal::utils::db_to_multiplier;

        let audio = AudioControls::new(&CodecConfig::default());
        let peer = SecretKey::generate().public();
        let contact =
            Contact::from_parts(String::new(), "Björk".into(), peer.to_string(), -3.0).unwrap();
        audio.set_peer_output_volume(&contact).unwrap();
        let stream = audio.output_volume_for_peer(peer).unwrap();
        let levels = || {
            [
                audio.get_input_volume().load(Relaxed),
                audio.get_rms_threshold().load(Relaxed),
                stream.load(Relaxed),
            ]
        };
        let set = |decibel: f32| {
            audio.set_input_volume(decibel);
            audio.set_rms_threshold(decibel);
            audio.set_output_volume(decibel).unwrap();
        };
        set(-6.0);
        let before = levels();
        assert_eq!(before, [-6.0, -6.0, -9.0].map(db_to_multiplier));

        for refused in [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::MAX,
            1_000.0,
        ] {
            set(refused);
            assert_eq!(levels(), before, "after {refused}");
        }

        // The lowest level is silence, and the contact's own volume survives it.
        set(f32::MIN);
        assert_eq!(levels(), [0.0; 3]);
        set(-4.0);
        assert_eq!(levels(), [-4.0, -4.0, -7.0].map(db_to_multiplier));
    }
}
