//! The audio devices and what the user sets for them.

use super::TelepathyHandle;
use crate::AudioDevice;
use crate::engine::Result;
use crate::engine::error::{Error, ErrorKind};
use crate::types::{CodecConfig, Contact};
use iroh::PublicKey;
use std::sync::atomic::Ordering::Relaxed;
use telepathy_audio::RnnModel;
use telepathy_audio::devices::AudioHost;

impl<H> TelepathyHandle<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Takes effect when the next call or audio test starts.
    pub fn set_codec_config(&self, config: CodecConfig) {
        self.audio.set_codec_config(config);
    }

    pub fn set_rms_threshold(&self, decimal: f32) {
        self.audio.set_rms_threshold(decimal);
    }

    pub fn set_input_volume(&self, decibel: f32) {
        self.audio.set_input_volume(decibel)
    }

    pub fn set_output_volume(&self, decibel: f32) -> Result<()> {
        self.audio.set_output_volume(decibel)
    }

    pub fn set_contact_output_volume(&self, contact: &Contact) -> Result<()> {
        self.audio.set_peer_output_volume(contact)
    }

    /// Sets the volume of a room member who is not a contact. It lasts until this handle
    /// is dropped.
    pub fn set_member_output_volume(&self, peer: PublicKey, decibel: f32) -> Result<()> {
        self.audio.set_member_volume(peer, decibel)
    }

    pub fn set_deafened(&self, deafened: bool) {
        self.audio.deafened.store(deafened, Relaxed);
    }

    pub fn set_muted(&self, muted: bool) {
        self.audio.muted.store(muted, Relaxed);
    }

    /// Changing the denoise flag will not affect the current call
    pub fn set_denoise(&self, denoise: bool) {
        self.audio.denoise.store(denoise, Relaxed);
    }

    pub fn set_play_custom_ringtones(&self, play: bool) {
        self.audio.play_custom_ringtones.store(play, Relaxed);
    }

    /// Sets the SEA file sent to a contact with each call, or stops sending one.
    pub fn set_custom_ringtone(&self, ringtone: Option<Vec<u8>>) -> Result<()> {
        self.audio.set_custom_ringtone(ringtone)
    }

    pub fn set_efficiency_mode(&self, enabled: bool) {
        self.audio.efficiency_mode.store(enabled, Relaxed);
    }

    pub fn pause_statistics(&self) {
        self.audio.statistics_paused.store(true, Relaxed);
    }

    pub fn resume_statistics(&self) {
        self.audio.statistics_paused.store(false, Relaxed);
    }

    pub async fn set_input_device(&self, device_id: Option<String>) {
        *self.audio.input_device.lock().await = device_id;
    }

    pub async fn set_output_device(&self, device_id: Option<String>) {
        *self.audio.output_device.lock().await = device_id;
    }

    pub fn list_devices(&self) -> Result<(Vec<AudioDevice>, Vec<AudioDevice>)> {
        let device_list = self.devices.list()?;
        Ok((
            device_list
                .input_devices
                .into_iter()
                .map(AudioDevice::from)
                .collect(),
            device_list
                .output_devices
                .into_iter()
                .map(AudioDevice::from)
                .collect(),
        ))
    }

    pub async fn set_model(&self, model: Option<Vec<u8>>) -> Result<()> {
        let model = if let Some(mode_bytes) = model {
            RnnModel::from_bytes(&mode_bytes).ok_or_else(|| Error::from(ErrorKind::InvalidModel))?
        } else {
            RnnModel::default()
        };

        *self.audio.denoise_model.write().await = model;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::Overlay;
    use crate::types::{NetworkConfig, ScreenshareConfig};
    use atomic_float::AtomicF32;
    use iroh::SecretKey;
    use std::sync::Arc;
    use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
    use telepathy_audio::dsp::db_to_multiplier;

    /// Calls, rooms and audio tests read these controls when they start or while they run.
    #[tokio::test]
    async fn what_the_user_sets_reaches_the_audio_controls() {
        let host = MockAudioHost::new(MockAudioInput::default(), 48_000, MockAudioOutput, 48_000);
        let devices = host.list_all_devices().unwrap();
        let handle = TelepathyHandle::new(
            host,
            &NetworkConfig::default(),
            &ScreenshareConfig::default(),
            &Overlay::default(),
            &CodecConfig::new(false, false, 1.0),
            Arc::new(|_| Box::pin(async { Ok(()) })),
        );
        let audio = &handle.audio;

        for on in [true, false] {
            handle.set_deafened(on);
            handle.set_muted(on);
            handle.set_denoise(on);
            handle.set_play_custom_ringtones(on);
            handle.set_efficiency_mode(on);
            if on {
                handle.pause_statistics();
            } else {
                handle.resume_statistics();
            }
            for control in [
                &*audio.deafened,
                &*audio.muted,
                &audio.denoise,
                &audio.play_custom_ringtones,
                &audio.efficiency_mode,
                &*audio.statistics_paused,
            ] {
                assert_eq!(control.load(Relaxed), on);
            }
        }

        let codec = CodecConfig::new(true, true, 5.0);
        handle.set_codec_config(codec);
        assert_eq!(audio.codec_config().residual_bits, codec.residual_bits);
        assert!(audio.codec_config().enabled && audio.codec_config().vbr);

        let is = |control: &AtomicF32, decibel: f32| {
            (control.load(Relaxed) - db_to_multiplier(decibel)).abs() < 1e-6
        };
        handle.set_rms_threshold(-40.0);
        handle.set_input_volume(6.0);
        assert!(is(audio.get_rms_threshold(), -40.0));
        assert!(is(audio.get_input_volume(), 6.0));
        let peer = SecretKey::generate().public();
        let mut contact = Contact::new("Noor Haddad".into(), peer.to_string()).unwrap();
        contact.output_volume = 3.0;
        handle.set_output_volume(-6.0).unwrap();
        handle.set_contact_output_volume(&contact).unwrap();
        assert!(is(&audio.output_volume_for_peer(peer).unwrap(), -3.0));

        let (inputs, outputs) = handle.list_devices().unwrap();
        let ids = |devices: Vec<AudioDevice>| devices.into_iter().map(|device| device.id);
        assert!(!inputs.is_empty() && !outputs.is_empty());
        assert!(ids(inputs).eq(devices.input_devices.into_iter().map(|device| device.id)));
        assert!(ids(outputs).eq(devices.output_devices.into_iter().map(|device| device.id)));

        let refused = handle.set_model(Some(b"not a model".to_vec())).await;
        assert!(matches!(refused.unwrap_err().kind, ErrorKind::InvalidModel));
        handle.set_model(None).await.unwrap();
    }
}
