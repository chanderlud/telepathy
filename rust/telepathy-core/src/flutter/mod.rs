pub mod logging;
pub mod peer_ids;

use crate::AudioDevice;
use crate::engine::TelepathyHandle;
use crate::engine::error::ErrorKind;
use crate::engine::frontend_events::EventHandler;
use crate::engine::runtime::PreparedIdentitySwitch as InternalPreparedIdentitySwitch;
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

    /// Updates direct calls and audio tests. Rooms use a shared codec.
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

    /// Sets the volume of a room member who is not a contact, in or before a room. It
    /// is not saved.
    #[frb(sync)]
    pub fn set_member_output_volume(&self, peer_id: String, decibel: f32) -> Result<(), DartError> {
        self.handle
            .set_member_output_volume(parse_peer_id(&peer_id)?, decibel)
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

    pub async fn set_input_device(&self, device_id: Option<String>) -> Result<(), DartError> {
        self.handle
            .set_input_device(device_id)
            .await
            .map_err(DartError::from)
    }

    pub async fn set_output_device(&self, device_id: Option<String>) -> Result<(), DartError> {
        self.handle
            .set_output_device(device_id)
            .await
            .map_err(DartError::from)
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
mod tests;
