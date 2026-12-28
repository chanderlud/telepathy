pub mod logging;
pub mod utils;

use crate::AudioDevice;
use crate::internal::TelepathyHandle;
use crate::internal::callbacks::EventHandler;
use crate::internal::error::ErrorKind;
use crate::internal::runtime::PreparedIdentitySwitch as InternalPreparedIdentitySwitch;
use crate::overlay::Overlay;
pub use crate::types::*;
use flutter_rust_bridge::for_generated::anyhow;
use flutter_rust_bridge::{DartFnFuture, frb};
use std::sync::Arc;
pub use telepathy_audio::Host;
use telepathy_audio::devices::CpalAudioHost;
use tokio_util::sync::CancellationToken;
use tracing::warn;

/// The Dart function the core reports every event to.
pub type DartEventHandler =
    Arc<dyn Fn(CoreEvent) -> DartFnFuture<anyhow::Result<()>> + Send + Sync + 'static>;

#[frb(opaque)]
pub struct StartOperation {
    cancel: CancellationToken,
}

impl StartOperation {
    #[frb(sync)]
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

#[frb(opaque)]
pub struct PreparedIdentitySwitch {
    prepared: Option<InternalPreparedIdentitySwitch>,
}

impl PreparedIdentitySwitch {
    pub async fn commit(&mut self) -> Result<(), DartError> {
        if let Some(prepared) = self.prepared.take() {
            prepared.commit().await.map_err(DartError::from)?;
        }
        Ok(())
    }
}

/// Rust API for FRB frontend. Forwards to `impl TelepathyHandle`.
#[frb(opaque)]
pub struct Telepathy {
    handle: TelepathyHandle<CpalAudioHost>,
}

impl Telepathy {
    /// `on_event` receives every event in emission order. A handler that throws costs
    /// that event, and a prompt it could not show is declined. Invalid `network_settings`
    /// are replaced by the default ones, see [`Self::network_settings`].
    #[frb(sync)]
    pub fn new(
        host: Arc<Host>,
        network_settings: NetworkSettings,
        screenshare_config: &ScreenshareConfig,
        overlay: &Overlay,
        codec_config: CodecConfig,
        on_event: impl Fn(CoreEvent) -> DartFnFuture<anyhow::Result<()>> + Send + Sync + 'static,
    ) -> Telepathy {
        let network_config = NetworkConfig::new(network_settings).unwrap_or_else(|error| {
            warn!(event = "network_settings_replaced_by_defaults", field = ?error.field, error = %error.message);
            NetworkConfig::default()
        });
        Self {
            handle: TelepathyHandle::new(
                host.into(),
                &network_config,
                screenshare_config,
                overlay,
                &codec_config,
                frontend_handler(Arc::new(on_event)),
            ),
        }
    }

    /// Returns before the manager runs. `on_event` reports when it is `Active`.
    pub async fn start_manager(&self) {
        self.handle.start_manager().await;
    }

    pub async fn start_session(&self, contact: &Contact) -> Result<(), DartError> {
        self.handle
            .try_start_session(contact)
            .await
            .map_err(DartError::from)
    }

    /// The user's answer to an open accept prompt. False when its offer has
    /// already ended, in which case there is no call to show.
    #[frb(sync)]
    pub fn answer_call(&self, prompt_id: u32, accept: bool) -> bool {
        self.handle.answer_call(prompt_id, accept)
    }

    /// Creates an operation token that can cancel one pending call or room start.
    #[frb(sync)]
    pub fn new_start_operation(&self) -> StartOperation {
        StartOperation {
            cancel: tokio_util::sync::CancellationToken::new(),
        }
    }

    /// Attempts to start a call through an existing session. Returns the id of the call, or
    /// nothing when `operation` was cancelled first.
    pub async fn start_call(
        &self,
        contact: &Contact,
        operation: &StartOperation,
    ) -> Result<Option<u32>, DartError> {
        self.handle
            .start_call_with_operation(contact, &operation.cancel)
            .await
            .map_err(DartError::from)
    }

    /// Ends the call or room `call_id`, if that is still the current one. Without an id it
    /// ends the current audio test, room or call.
    pub async fn end_call(&self, call_id: Option<u32>) {
        match call_id {
            Some(call_id) => self.handle.end_call_with_id(call_id).await,
            None => self.handle.end_call().await,
        }
    }

    /// Returns the id of the room call, or nothing when `operation` was cancelled first.
    pub async fn join_room(
        &self,
        member_strings: Vec<String>,
        operation: &StartOperation,
    ) -> Result<Option<u32>, DartError> {
        self.handle
            .join_room_with_operation(member_strings, &operation.cancel)
            .await
            .map_err(DartError::from)
    }

    pub async fn restart_manager(&self) -> Result<(), DartError> {
        self.handle.restart_manager().await.map_err(DartError::from)
    }

    /// Validates `settings`, takes them over and restarts the session manager with them. An
    /// error means that nothing has changed. Settings the manager cannot connect with yet
    /// are applied, and the result says why.
    pub async fn apply_network_settings(
        &self,
        settings: NetworkSettings,
    ) -> Result<AppliedNetworkSettings, NetworkSettingsError> {
        self.handle.apply_network_settings(settings).await
    }

    /// The network settings in use.
    #[frb(sync)]
    pub fn network_settings(&self) -> NetworkSettings {
        self.handle.network_settings()
    }

    /// Takes effect when the next call or audio test starts.
    #[frb(sync)]
    pub fn set_codec_config(&self, config: CodecConfig) {
        self.handle.set_codec_config(config)
    }

    pub async fn prepare_identity_switch(
        &self,
        target_key: Vec<u8>,
        target_contacts: Vec<Contact>,
        target_blocked: Vec<String>,
    ) -> Result<PreparedIdentitySwitch, DartError> {
        let target_key: [u8; 32] = target_key
            .try_into()
            .map_err(|_| DartError::from(IDENTITY_KEY_LENGTH_MESSAGE.to_string()))?;
        self.handle
            .prepare_identity_switch(target_key, target_contacts, parse_blocked(target_blocked))
            .await
            .map(|prepared| PreparedIdentitySwitch {
                prepared: Some(prepared),
            })
            .map_err(DartError::from)
    }

    pub async fn shutdown(&self) {
        self.handle.shutdown().await;
    }

    /// Sets the signing key, and the contacts and blocked Peer IDs that belong to it. The
    /// manager dials all contacts when it starts, except the blocked ones.
    pub async fn set_identity(
        &self,
        key: Vec<u8>,
        contacts: Vec<Contact>,
        blocked: Vec<String>,
    ) -> Result<(), DartError> {
        self.handle
            .set_identity(
                &(key
                    .try_into()
                    .map_err(|_| DartError::from(IDENTITY_KEY_LENGTH_MESSAGE.to_string()))?),
                contacts,
                parse_blocked(blocked),
            )
            .await
            .map_err(DartError::from)
    }

    /// Records a contact that was added or changed, so the backend admits it when
    /// it connects and uses its current name. It does not dial the contact.
    #[frb(sync)]
    pub fn update_contact(&self, contact: &Contact) {
        self.handle.update_contact(contact)
    }

    /// Ends the session, dial and pending call of a deleted contact. Other sessions keep
    /// running.
    pub async fn stop_session(&self, contact: &Contact) {
        self.handle.stop_session(contact).await
    }

    /// Removes the contact and refuses the peer until `unblock_peer`, directly and in
    /// rooms. The call, room or join it is in ends as if the user hung up, without an
    /// event, and is over when this returns.
    pub async fn block_peer(&self, peer_id: String) -> Result<(), DartError> {
        self.handle.block_peer(parse_peer_id(&peer_id)?).await;
        Ok(())
    }

    /// Lets the peer be added again. This does not make it a contact.
    #[frb(sync)]
    pub fn unblock_peer(&self, peer_id: String) -> Result<(), DartError> {
        self.handle.unblock_peer(parse_peer_id(&peer_id)?);
        Ok(())
    }

    /// Blocks while an audio test is running
    pub async fn audio_test(&self) -> Result<(), DartError> {
        self.handle.audio_test().await.map_err(DartError::from)
    }

    #[frb(sync)]
    pub fn build_chat(
        &self,
        contact: &Contact,
        text: String,
        attachments: Vec<(String, Vec<u8>)>,
    ) -> ChatMessage {
        self.handle.build_chat(contact, text, attachments)
    }

    pub async fn send_chat(&self, message: &mut ChatMessage) -> Result<(), DartError> {
        self.handle
            .send_chat(message)
            .await
            .map_err(DartError::from)
    }

    pub async fn request_video_source(
        &self,
        contact: &Contact,
        source: VideoSource,
    ) -> VideoStartOutcome {
        self.handle.request_video_source(contact, source).await
    }

    pub async fn stop_video_source(&self, identity: VideoSessionIdentity) -> VideoStopOutcome {
        self.handle.stop_video_source(identity).await
    }

    #[frb(sync)]
    pub fn set_rms_threshold(&self, decimal: f32) {
        self.handle.set_rms_threshold(decimal)
    }

    #[frb(sync)]
    pub fn set_input_volume(&self, decibel: f32) {
        self.handle.set_input_volume(decibel)
    }

    #[frb(sync)]
    pub fn set_output_volume(&self, decibel: f32) -> Result<(), DartError> {
        self.handle
            .set_output_volume(decibel)
            .map_err(DartError::from)
    }

    #[frb(sync)]
    pub fn set_contact_output_volume(&self, contact: &Contact) -> Result<(), DartError> {
        self.handle
            .set_contact_output_volume(contact)
            .map_err(DartError::from)
    }

    #[frb(sync)]
    pub fn set_deafened(&self, deafened: bool) {
        self.handle.set_deafened(deafened)
    }

    #[frb(sync)]
    pub fn set_muted(&self, muted: bool) {
        self.handle.set_muted(muted)
    }

    /// Takes effect with the next call.
    #[frb(sync)]
    pub fn set_denoise(&self, denoise: bool) {
        self.handle.set_denoise(denoise)
    }

    #[frb(sync)]
    pub fn set_play_custom_ringtones(&self, play: bool) {
        self.handle.set_play_custom_ringtones(play)
    }

    /// Sets the SEA file sent to a contact with each call, or stops sending one.
    #[frb(sync)]
    pub fn set_custom_ringtone(&self, ringtone: Option<Vec<u8>>) -> Result<(), DartError> {
        self.handle
            .set_custom_ringtone(ringtone)
            .map_err(DartError::from)
    }

    #[frb(sync)]
    pub fn set_efficiency_mode(&self, enabled: bool) {
        self.handle.set_efficiency_mode(enabled)
    }

    #[frb(sync)]
    pub fn pause_statistics(&self) {
        self.handle.pause_statistics()
    }

    #[frb(sync)]
    pub fn resume_statistics(&self) {
        self.handle.resume_statistics()
    }

    pub async fn set_input_device(&self, device_id: Option<String>) {
        self.handle.set_input_device(device_id).await
    }

    pub async fn set_output_device(&self, device_id: Option<String>) {
        self.handle.set_output_device(device_id).await
    }

    pub fn list_devices(&self) -> Result<(Vec<AudioDevice>, Vec<AudioDevice>), DartError> {
        self.handle.list_devices().map_err(DartError::from)
    }

    pub async fn set_model(&self, model: Option<Vec<u8>>) -> Result<(), DartError> {
        self.handle.set_model(model).await.map_err(DartError::from)
    }
}

/// The core's handler for one Dart function. The bridge returns an exception
/// the function threw as an error, which costs that event alone.
#[frb(ignore)]
pub(crate) fn frontend_handler(on_event: DartEventHandler) -> EventHandler {
    Arc::new(move |event| {
        let on_event = Arc::clone(&on_event);
        Box::pin(async move { on_event(event).await.map_err(Into::into) })
    })
}

fn parse_peer_id(peer_id: &str) -> Result<PublicKey, DartError> {
    peer_id
        .parse()
        .map_err(|_| ErrorKind::InvalidContactFormat.into())
}

/// Skips entries that are not Peer IDs. No peer can connect under one of those, and an
/// error would keep the whole profile offline.
fn parse_blocked(peer_ids: Vec<String>) -> Vec<PublicKey> {
    peer_ids
        .iter()
        .filter_map(|peer_id| {
            parse_peer_id(peer_id)
                .inspect_err(|_| warn!(event = "blocked_peer_id_invalid"))
                .ok()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::utils::{generate_keys, peer_id_from_key, validate_peer_id};
    use super::*;
    use crate::internal::call::slot::{
        CallSlotState, IncomingClaim, PromptOffer, PromptOutcome, StartedCall,
    };
    use crate::player::SoundPlayer;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use std::time::Duration;
    use telepathy_audio::internal::utils::db_to_multiplier;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
    use tokio::time::{Instant, timeout};

    /// Settings that keep the endpoint on this machine.
    fn loopback() -> NetworkSettings {
        NetworkSettings {
            bind_addresses: vec!["127.0.0.1".into()],
            relays: Some(Vec::new()),
            dns: Some(DnsSettings {
                endpoint: "127.0.0.1:1".into(),
                origin_domain: "dns.iroh.example".into(),
            }),
            pkarr_relay: Some("http://127.0.0.1:1/".into()),
            ..Default::default()
        }
    }

    fn telepathy(settings: NetworkSettings) -> (Telepathy, UnboundedReceiver<CoreEvent>) {
        let (events, observed) = unbounded_channel();
        let telepathy = Telepathy::new(
            SoundPlayer::new(0.0).host(),
            settings,
            &ScreenshareConfig::default(),
            &Overlay::default(),
            CodecConfig::default(),
            move |event| {
                let _ = events.send(event);
                Box::pin(async { Ok(()) })
            },
        );
        (telepathy, observed)
    }

    fn contact() -> Contact {
        let (peer_id, _) = generate_keys();
        Contact::new("Mirela Pană".into(), peer_id).unwrap()
    }

    /// Everything the frontend can ask about a call while there cannot be one.
    async fn no_call_answers(telepathy: &Telepathy) {
        let contact = contact();
        assert!(!telepathy.answer_call(1, true));
        assert_eq!(
            telepathy
                .request_video_source(&contact, VideoSource::Display)
                .await,
            VideoStartOutcome::NoSession
        );
        for peer_id in [contact.peer_id(), "nobody".into(), String::new()] {
            let identity = VideoSessionIdentity {
                peer_id,
                session_id: VideoSessionId([7; 16]),
            };
            assert_eq!(
                telepathy.stop_video_source(identity).await,
                VideoStopOutcome::NotFound
            );
        }
        let mut message = telepathy.build_chat(
            &contact,
            "Bună — ești acolo?".into(),
            vec![("notă.txt".into(), b"la 18:30".to_vec())],
        );
        assert_eq!(message.text, "Bună — ești acolo?");
        assert!(telepathy.send_chat(&mut message).await.is_err());
        assert_eq!(
            message.attachments(),
            [("notă.txt".into(), b"la 18:30".to_vec())],
            "a message that was not sent keeps its files"
        );
        telepathy.end_call(None).await;
        telepathy.end_call(Some(9)).await;
        telepathy.stop_session(&contact).await;

        let operation = telepathy.new_start_operation();
        operation.cancel();
        assert_eq!(
            telepathy.start_call(&contact, &operation).await.unwrap(),
            None
        );
        let members = vec![contact.peer_id()];
        assert_eq!(
            telepathy.join_room(members, &operation).await.unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn calls_before_the_start_and_after_the_shutdown_are_answered() {
        let (telepathy, mut events) = telepathy(loopback());
        timeout(Duration::from_secs(10), no_call_answers(&telepathy))
            .await
            .expect("nothing waits for a manager that was never started");
        let (_, key) = generate_keys();
        telepathy
            .set_identity(key, vec![contact()], Vec::new())
            .await
            .unwrap();
        telepathy.start_manager().await;
        let mut wait_for = async |expected: fn(&ManagerState) -> bool| {
            timeout(Duration::from_secs(20), async {
                while !matches!(events.recv().await, Some(CoreEvent::Manager(state)) if expected(&state))
                {
                }
            })
            .await
            .expect("the manager reports its state")
        };
        // Without a relay the manager never becomes active, so this shuts it down while it starts.
        wait_for(|state| matches!(state, ManagerState::Starting)).await;

        for _ in 0..2 {
            timeout(Duration::from_secs(20), telepathy.shutdown())
                .await
                .expect("a second shutdown returns too");
        }

        wait_for(|state| matches!(state, ManagerState::Stopped)).await;
        timeout(Duration::from_secs(10), async {
            no_call_answers(&telepathy).await;
            let operation = telepathy.new_start_operation();
            let contact = contact();
            assert!(telepathy.start_call(&contact, &operation).await.is_err());
            assert!(
                telepathy
                    .join_room(vec![contact.peer_id()], &operation)
                    .await
                    .is_err()
            );
            assert!(telepathy.start_session(&contact).await.is_err());
            assert!(telepathy.audio_test().await.is_err());
            assert!(telepathy.restart_manager().await.is_err());
            telepathy.start_manager().await;
        })
        .await
        .expect("nothing waits for a manager that has stopped");
    }

    #[tokio::test]
    async fn values_the_core_cannot_use_are_refused() {
        let (telepathy, _events) = telepathy(loopback());
        for length in [0, 31, 33] {
            let key = vec![1; length];
            let identity = telepathy
                .set_identity(key.clone(), Vec::new(), Vec::new())
                .await;
            assert_eq!(identity.unwrap_err().message, IDENTITY_KEY_LENGTH_MESSAGE);
            let switch = telepathy
                .prepare_identity_switch(key, Vec::new(), Vec::new())
                .await;
            assert_eq!(switch.err().unwrap().message, IDENTITY_KEY_LENGTH_MESSAGE);
        }
        assert!(
            telepathy
                .set_model(Some(b"not a model".to_vec()))
                .await
                .is_err()
        );
        assert!(telepathy.set_model(None).await.is_ok());
        assert!(
            telepathy
                .set_custom_ringtone(Some(b"not a ringtone".to_vec()))
                .is_err()
        );
        assert!(telepathy.set_custom_ringtone(None).is_ok());
    }

    /// The switches have the same type, so one that is connected to another's control compiles.
    #[tokio::test]
    async fn every_audio_setting_reaches_its_own_control() {
        type Switch<'a> = (fn(&Telepathy, bool), &'a AtomicBool);
        let (telepathy, _events) = telepathy(loopback());
        let audio = &telepathy.handle.audio;
        let switches: [Switch; 6] = [
            (Telepathy::set_deafened, &audio.deafened),
            (Telepathy::set_muted, &audio.muted),
            (Telepathy::set_denoise, &audio.denoise),
            (
                Telepathy::set_play_custom_ringtones,
                &audio.play_custom_ringtones,
            ),
            (Telepathy::set_efficiency_mode, &audio.efficiency_mode),
            (
                |telepathy, paused| {
                    if paused {
                        telepathy.pause_statistics();
                    } else {
                        telepathy.resume_statistics();
                    }
                },
                &audio.statistics_paused,
            ),
        ];
        let on = || switches.map(|(_, control)| control.load(Relaxed));
        for (index, (switch, _)) in switches.iter().enumerate() {
            switch(&telepathy, true);
            assert_eq!(on(), std::array::from_fn(|other| other == index));
            switch(&telepathy, false);
            assert_eq!(on(), [false; 6]);
        }

        telepathy.set_input_device(Some("Mikrofon".into())).await;
        telepathy.set_output_device(Some("Kopfhörer".into())).await;
        assert_eq!(audio.input_device.lock().await.as_deref(), Some("Mikrofon"));
        assert_eq!(
            audio.output_device.lock().await.as_deref(),
            Some("Kopfhörer")
        );

        telepathy.set_codec_config(CodecConfig::new(true, true, 5.0));
        assert_eq!(audio.codec_config(), CodecConfig::new(true, true, 5.0));

        telepathy.set_rms_threshold(-40.0);
        telepathy.set_input_volume(6.0);
        let mut contact = contact();
        contact.set_output_volume(3.0);
        telepathy.set_output_volume(-9.0).unwrap();
        telepathy.set_contact_output_volume(&contact).unwrap();
        let contact_volume = audio.output_volume_for_peer(contact.peer_id).unwrap();
        for (control, decibel) in [
            (audio.get_rms_threshold(), -40.0),
            (audio.get_input_volume(), 6.0),
            (&contact_volume, -6.0),
        ] {
            assert_eq!(control.load(Relaxed), db_to_multiplier(decibel));
        }
    }

    /// The call slot stands in for the sessions that would ring or call.
    #[tokio::test]
    async fn an_answer_and_a_hang_up_reach_the_call_they_name() {
        let (telepathy, mut events) = telepathy(loopback());
        let slot = telepathy.handle.call_slot();
        let caller = contact().peer_id;
        let offer = PromptOffer {
            offer_id: 7,
            deadline: Instant::now() + Duration::from_secs(10),
        };
        let session = uuid::Uuid::new_v4();
        let IncomingClaim::Prompting { outcome, .. } =
            slot.claim_incoming(caller, offer, session, &Default::default(), None)
        else {
            panic!("an idle slot asks the user");
        };
        let Some(CoreEvent::IncomingCall(prompt)) = events.recv().await else {
            panic!("the user is asked");
        };

        assert!(telepathy.answer_call(prompt.prompt_id, true));
        assert!(matches!(outcome.await, Ok(PromptOutcome::Accepted)));
        assert!(!telepathy.answer_call(prompt.prompt_id, true));
        telepathy.end_call(Some(prompt.prompt_id + 1)).await;
        assert_eq!(slot.current(), CallSlotState::PendingIncoming);
        telepathy.end_call(Some(prompt.prompt_id)).await;
        assert_eq!(slot.current(), CallSlotState::Idle);

        assert!(matches!(slot.start(caller), StartedCall::Placed(_)));
        telepathy.end_call(None).await;
        assert_eq!(slot.current(), CallSlotState::Idle);
    }

    #[tokio::test]
    async fn contacts_and_identities_reach_the_runtime() {
        let (telepathy, _events) = telepathy(loopback());
        let runtime = &telepathy.handle.runtime;
        let [known, added, of_the_other_profile] = std::array::from_fn(|_| contact());
        let is_known = |contact: &Contact| runtime.contact(contact.peer_id).is_some();
        let (peer_id, key) = generate_keys();

        telepathy
            .set_identity(key, vec![known.clone()], Vec::new())
            .await
            .unwrap();
        assert_eq!(runtime.peer_id().await.to_string(), peer_id);
        telepathy.update_contact(&added);
        assert!(is_known(&known) && is_known(&added));
        telepathy.stop_session(&known).await;
        assert!(!is_known(&known) && is_known(&added));

        let (_, other_key) = generate_keys();
        let contacts = vec![of_the_other_profile.clone()];
        let mut switch = telepathy
            .prepare_identity_switch(other_key, contacts, Vec::new())
            .await
            .unwrap();
        assert!(
            switch.commit().await.is_err(),
            "the manager was never started"
        );
        assert!(is_known(&added) && !is_known(&of_the_other_profile));
    }

    #[tokio::test]
    async fn stored_network_settings_that_cannot_be_read_are_replaced_by_the_defaults() {
        let (with_readable_settings, _events) = telepathy(loopback());
        assert_eq!(with_readable_settings.network_settings(), loopback());
        let (telepathy, _events) = telepathy(NetworkSettings {
            bind_addresses: vec!["localhost".into()],
            listen_port: 40_142,
            ..loopback()
        });
        assert_eq!(telepathy.network_settings(), NetworkSettings::default());

        let refused = telepathy
            .apply_network_settings(NetworkSettings {
                pkarr_relay: Some("pkarr".into()),
                ..loopback()
            })
            .await
            .unwrap_err();

        assert_eq!(refused.field, Some(NetworkSettingsField::PkarrRelay));
        assert_eq!(telepathy.network_settings(), NetworkSettings::default());
    }

    #[test]
    fn a_generated_key_belongs_to_its_peer_id() {
        let (peer_id, key) = generate_keys();
        let (other_peer_id, other_key) = generate_keys();

        assert_eq!(peer_id_from_key(key.clone()).unwrap(), peer_id);
        assert_eq!(peer_id_from_key(other_key).unwrap(), other_peer_id);
        assert_ne!(peer_id, other_peer_id);
        for invalid in [Vec::new(), key[1..].to_vec(), [key, vec![0]].concat()] {
            let error = peer_id_from_key(invalid).unwrap_err();
            assert_eq!(error.message, IDENTITY_KEY_LENGTH_MESSAGE);
        }
    }

    #[test]
    fn only_a_public_key_is_a_peer_id() {
        let (peer_id, _) = generate_keys();
        assert!(validate_peer_id(peer_id.clone()));
        for invalid in [
            String::new(),
            "Søren".into(),
            peer_id[1..].to_string(),
            format!("{peer_id}0"),
            format!(" {peer_id}"),
        ] {
            assert!(!validate_peer_id(invalid.clone()), "{invalid:?}");
        }
    }
}
