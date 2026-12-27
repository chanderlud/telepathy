pub mod logging;
pub mod utils;

use crate::AudioDevice;
use crate::internal::TelepathyHandle;
use crate::internal::callbacks::EventHandler;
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
    /// `on_event` receives every event for the frontend, in emission order.
    /// A handler that throws costs the event it was called for; a prompt it
    /// could not show is declined. Network settings that cannot be read are replaced by
    /// the default ones. [`Self::network_settings`] returns those in use.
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

    /// Non-blocking: spawns the manager task and returns. The Dart side observes
    /// the eventual `Active` transition through `on_event`. The
    /// non-blocking contract is validated by the CLI system test
    /// `test_start_manager_ack_precedes_active_event`; the `()` return type
    /// prevents silent reintroduction of blocking semantics.
    pub async fn start_manager(&self) {
        self.handle.start_manager().await;
    }

    /// Tries to start a session for a contact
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

    /// The only entry point into participating in a room. Returns the id of the room call, or
    /// nothing when `operation` was cancelled first.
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

    /// Restarts the session manager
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
    ) -> Result<PreparedIdentitySwitch, DartError> {
        let target_key: [u8; 32] = target_key
            .try_into()
            .map_err(|_| DartError::from(IDENTITY_KEY_LENGTH_MESSAGE.to_string()))?;
        self.handle
            .prepare_identity_switch(target_key, target_contacts)
            .await
            .map(|prepared| PreparedIdentitySwitch {
                prepared: Some(prepared),
            })
            .map_err(DartError::from)
    }

    /// shuts down the entire rust backend
    pub async fn shutdown(&self) {
        self.handle.shutdown().await;
    }

    /// Sets the signing key and the contacts that belong to it. The manager dials
    /// all of them when it starts.
    pub async fn set_identity(
        &self,
        key: Vec<u8>,
        contacts: Vec<Contact>,
    ) -> Result<(), DartError> {
        self.handle
            .set_identity(
                &(key
                    .try_into()
                    .map_err(|_| DartError::from(IDENTITY_KEY_LENGTH_MESSAGE.to_string()))?),
                contacts,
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

    /// Retires one contact (called when it is deleted): its session, dial and
    /// pending call end. Other sessions, including a call with another contact,
    /// keep running.
    pub async fn stop_session(&self, contact: &Contact) {
        self.handle.stop_session(contact).await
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

    /// Sends a chat message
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

    /// Denoise is set on the processor; the current call is not reconfigured.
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

    /// Lists the input and output devices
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
