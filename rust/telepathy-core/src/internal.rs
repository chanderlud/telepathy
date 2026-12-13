pub mod call;
/// callback traits shared by FRB and native frontends
pub mod callbacks;
mod directory;
pub mod error;
mod media;
pub(crate) mod messages;
mod room;
pub mod runtime;
pub mod session;
pub(crate) mod video;

use crate::AudioDevice;
use crate::internal::call::slot::CallSlotState;
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::directory::CallReservation;
use crate::internal::error::{Error, ErrorKind};
use crate::internal::messages::Attachment;
use crate::internal::runtime::TelepathyCore;
pub(crate) use crate::internal::runtime::{JoinHandle, spawn_task};
use crate::internal::runtime::{ManagerHandle, PreparedIdentitySwitch};
use crate::overlay::Overlay;
use crate::types::{
    ChatMessage, CodecConfig, Contact, NetworkConfig, ScreenshareConfig, VideoCapabilities,
    VideoSessionIdentity, VideoSource, VideoStartOutcome, VideoStopOutcome,
};
use chrono::Local;
use iroh::{PublicKey, SecretKey};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use telepathy_audio::RnnModel;
use telepathy_audio::devices::AudioHost;
use tokio::sync::{Mutex, Notify};
#[cfg(not(target_family = "wasm"))]
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;
use tracing::{debug, error, info, info_span, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::timeout;

type Result<T> = std::result::Result<T, Error>;

/// Upper bound on how long `TelepathyHandle::end_call` will wait for the call
/// slot to be released before returning. Long enough to absorb controller
/// teardown latency under load, short enough that a controller stuck on a
/// parked frontend callback cannot hang the public API.
const END_CALL_SLOT_RELEASE_TIMEOUT: Duration = Duration::from_secs(5);

/// A timeout used when initializing the call
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// How often to keep-alive iroh session streams
const KEEP_ALIVE: Duration = Duration::from_secs(10);
/// the protocol identifier for Telepathy sessions
/// Version 2 replaced the screenshare header with versioned video envelopes.
const ALPN: &[u8] = b"telepathy/session/2";
/// Maximum allowed size for a single length-delimited control/message frame on the session stream.
/// Attachments larger than this require a separately bounded or streamed transport.
pub(crate) const SESSION_MAX_FRAME_LENGTH: usize = 8 * 1024 * 1024;
/// Maximum encoded custom ringtone size accepted from disk or a remote peer.
pub(crate) const MAX_RINGTONE_LENGTH: usize = 4 * 1024 * 1024;

pub struct TelepathyHandle<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub inner: TelepathyCore<C, H>,

    manager: ManagerHandle,
    room_controllers: Mutex<Vec<JoinHandle<()>>>,
}

impl<C, H> TelepathyHandle<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Builds a new handle around a fresh `TelepathyCore`.
    pub fn new(
        host: H,
        network_config: &NetworkConfig,
        screenshare_config: &ScreenshareConfig,
        overlay: &Overlay,
        codec_config: &CodecConfig,
        callbacks: C,
    ) -> Self {
        Self {
            inner: TelepathyCore::new(
                host,
                network_config,
                screenshare_config,
                overlay,
                codec_config,
                callbacks,
            ),
            manager: Default::default(),
            room_controllers: Default::default(),
        }
    }

    pub async fn start_manager(&mut self) {
        self.manager.start(&self.inner);
    }

    /// Wait for endpoint and session teardown, independently of room controllers.
    pub async fn wait_for_manager_exit(&self) {
        self.manager.join().await;
    }

    /// Spawns the manager (if needed) and blocks until the runtime revision is
    /// applied. Production bindings call the non-blocking `start_manager` and
    /// observe `ManagerState::Active` via callbacks; this is retained for
    /// callers that need the synchronous readiness guarantee.
    pub async fn start_manager_and_wait(&mut self) -> Result<()> {
        self.manager.start_and_wait(&self.inner).await
    }

    /// Tries to start a session for a contact
    pub async fn start_session(&self, contact: &Contact) {
        if let Err(error) = self.try_start_session(contact).await {
            warn!(event = "start_session_identity_switch_blocked", error = %error);
        }
    }

    pub async fn try_start_session(&self, contact: &Contact) -> Result<()> {
        self.manager.start_session(&self.inner, contact).await
    }

    /// Attempts to start a call through an existing session.
    ///
    /// [operation] is scoped to this request: a cancellation observed before
    /// the session task is notified releases its pending slot without affecting
    /// a later call attempt.
    pub async fn start_call(&self, contact: &Contact) -> Result<()> {
        self.start_call_with_operation(contact, &CancellationToken::new())
            .await
    }

    /// Attempts to start a call and observes cancellation for this operation.
    pub async fn start_call_with_operation(
        &self,
        contact: &Contact,
        operation: &CancellationToken,
    ) -> Result<()> {
        if operation.is_cancelled() {
            return Ok(());
        }
        // After shutdown no session or pending attempt can still become
        // callable. A readiness wait interrupted in progress retains its
        // distinct RuntimeManagerStopped outcome.
        if self.inner.core_state.runtime.stop_manager.is_cancelled() {
            return Err(ErrorKind::NoSessionForContact.into());
        }
        let Some(directory) = self
            .manager
            .await_runtime_applied(&self.inner.core_state.runtime, operation)
            .await?
        else {
            return Ok(());
        };
        if operation.is_cancelled() {
            return Ok(());
        }

        // The directory validates the current session and acquires or matches the
        // slot in one turn, capturing the exact owner this request established. Only
        // an acquisition owns a release: a match leaves the original owner in charge.
        let owner = loop {
            match directory.reserve_call(contact.peer_id).await? {
                CallReservation::NoSession => {
                    if operation.is_cancelled() {
                        return Ok(());
                    }
                    return Err(ErrorKind::NoSessionForContact.into());
                }
                // An attempt can still publish a session. The view was subscribed in
                // the same turn as this decision, so no publication is missed.
                CallReservation::Wait(mut changes) => {
                    tokio::select! {
                        biased;
                        _ = operation.cancelled() => return Ok(()),
                        _ = changes.changed() => {}
                    }
                }
                CallReservation::Busy => return Err(ErrorKind::CallAlreadyActive.into()),
                // The session task has already consumed the original notification and is
                // negotiating this outgoing call. No additional notification is needed.
                CallReservation::InProgress => return Ok(()),
                CallReservation::Reserved { owner } => break owner,
            }
        };

        if operation.is_cancelled() {
            directory.cancel_call(owner).await?;
            return Ok(());
        }

        #[cfg(target_family = "wasm")]
        {
            if let Err(error) = self.inner.devices.init_web_audio().await {
                directory.cancel_call(owner).await?;
                return Err(error);
            }
            if operation.is_cancelled() {
                directory.cancel_call(owner).await?;
                return Ok(());
            }
        }

        // Revalidate at handoff: notify the current session, or release this
        // request's own acquisition when none remains.
        if directory.hand_off_call(contact.peer_id, owner).await? {
            Ok(())
        } else {
            Err(ErrorKind::NoSessionForContact.into())
        }
    }

    /// Ends the current audio test, room, or call in that order
    pub async fn end_call(&self) {
        let owner = match self.inner.core_state.call_slot.snapshot() {
            Ok(owner) if owner.state != CallSlotState::Idle => owner,
            Ok(_) => {
                warn!("end_call failed to end anything");
                return;
            }
            Err(error) => {
                error!("end_call could not snapshot call slot: {error}");
                return;
            }
        };

        // An offer that has not been answered yet may be parked on the callee's side by
        // a dial collision; remember the hang-up so a replacement session can deliver it.
        if owner.state == CallSlotState::PendingOutgoing
            && let Some(peer) = owner.direct_peer
        {
            self.inner.record_withdrawn_offer(peer);
        }

        if let Some(end_audio_test) = self
            .inner
            .core_state
            .audio
            .end_audio_test
            .lock()
            .await
            .as_ref()
        {
            debug!("ending audio test");
            end_audio_test.notify_one();
        } else if owner.state == CallSlotState::RoomCall && self.inner.rooms.end_call(owner).await {
            debug!("ending room");
        } else if let Some(peer) = owner.direct_peer
            && let Some(session_state) = self.inner.session(&peer).await
        {
            debug!("ending call");
            session_state.request_end_call(owner);
        } else {
            warn!("end_call failed to end anything");
            return;
        }

        // Bounded fallback: a controller parked on a stalled frontend callback
        // (or any other path that cannot observe `end_call`/`stop_session`)
        // would otherwise keep the slot non-idle forever. `wait_for_release`
        // itself is generation-safe — it returns once the slot is Idle OR a
        // newer generation replaces `owner` — so a timeout elapsed here means
        // the slot is genuinely stuck on the same owner. Return anyway so the
        // public API stays responsive; the controller will finish teardown
        // asynchronously once its callback is abandoned.
        match timeout(
            END_CALL_SLOT_RELEASE_TIMEOUT,
            self.inner.core_state.call_slot.wait_for_release(owner),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                error!("end_call could not confirm call slot release: {error}");
            }
            Err(_elapsed) => {
                let current = self.inner.core_state.call_slot.snapshot();
                error!(
                    event = "end_call_slot_release_timeout",
                    owner = ?owner,
                    current = ?current,
                    "end_call timed out waiting for call slot release; \
                     returning without confirmation",
                );
            }
        }
    }

    /// The only entry point into participating in a room.
    pub async fn join_room(&self, member_strings: Vec<String>) -> Result<()> {
        self.join_room_with_operation(member_strings, &CancellationToken::new())
            .await
    }

    /// Joins a room and observes cancellation for this operation.
    pub async fn join_room_with_operation(
        &self,
        member_strings: Vec<String>,
        operation: &CancellationToken,
    ) -> Result<()> {
        if operation.is_cancelled() {
            return Ok(());
        }
        self.manager
            .await_runtime_applied(&self.inner.core_state.runtime, operation)
            .await?;

        self.inner
            .join_room(member_strings, operation, &self.room_controllers)
            .await
    }

    /// Restarts the session manager
    pub async fn restart_manager(&self) -> Result<()> {
        self.manager.restart(&self.inner.core_state).await
    }

    pub async fn prepare_identity_switch(
        &self,
        target_key: [u8; 32],
        target_contacts: Vec<Contact>,
    ) -> Result<PreparedIdentitySwitch> {
        let target_identity = SecretKey::from_bytes(&target_key);
        validate_identity_switch_contacts(&target_contacts)?;
        let state = &self.inner.core_state;
        state
            .runtime
            .prepare_switch(&state.call_slot, target_identity, target_contacts)
            .await
    }

    /// shuts down the entire rust backend
    pub async fn shutdown(&self) {
        // Seal room registration before draining the controllers. The manager
        // owns the session drain and must signal Stopped before starting it.
        self.inner.core_state.runtime.stop_manager.cancel();
        self.inner.rooms.cancel_unpublished();
        self.wait_for_manager_exit().await;
        let handles: Vec<_> = self.room_controllers.lock().await.drain(..).collect();
        for handle in handles {
            if let Err(error) = handle.await {
                error!(event = "shutdown_task_join_failed", error = %error);
            }
        }
        info!("shutdown complete");
    }

    /// Sets the signing key (called when the profile changes)
    pub async fn set_identity(&self, key: &[u8; 32]) -> Result<()> {
        let identity = SecretKey::from_bytes(key);
        self.inner.core_state.runtime.set_identity(identity).await;
        Ok(())
    }

    /// Stops a specific session (called when a contact is deleted)
    pub async fn stop_session(&self, contact: &Contact) {
        self.inner
            .core_state
            .runtime
            .remove_desired_contact_infallible(contact.peer_id);
        // clear volume cache entry for contact
        if let Err(error) = self
            .inner
            .core_state
            .audio
            .reset_peer_output_volume(&contact.peer_id)
        {
            error!("reset_peer_output_volume failed: {}", error);
        }
        // The directory removes the entry and releases its pending call in one turn,
        // so a replacement that has already been published keeps its slot.
        if let Some(directory) = self.inner.directory()
            && let Some(state) = directory.stop_peer(contact.peer_id).await
        {
            state.teardown().await;
        }
        self.inner.rooms.request_reconcile();
    }

    /// Blocks while an audio test is running
    pub async fn audio_test(&self) -> Result<()> {
        self.manager
            .await_runtime_applied(&self.inner.core_state.runtime, &CancellationToken::new())
            .await?;
        if !self
            .inner
            .core_state
            .call_slot
            .try_acquire(CallSlotState::AudioTest, None)?
        {
            return Err(ErrorKind::CallAlreadyActive.into());
        }

        // update state right away to handle the test being ended quickly
        let end_call = Arc::new(Notify::new());
        *self.inner.core_state.audio.end_audio_test.lock().await = Some(end_call.clone());

        #[cfg(target_family = "wasm")]
        if let Err(error) = self.inner.devices.init_web_audio().await {
            // clean up state before propagating error
            self.inner
                .core_state
                .audio
                .end_audio_test
                .lock()
                .await
                .take();
            self.inner.core_state.call_slot.release()?;
            return Err(error);
        }

        let peer_id = SecretKey::generate().public();
        let result = match self.inner.setup_call(peer_id).await {
            Ok(mut audio_config) => {
                audio_config.remote_configuration = audio_config.local_configuration.clone();
                let call_span = info_span!(
                    "call.run",
                    call.kind = "audio_test",
                    peer.id = %audio_config.peer,
                    codec.enabled = audio_config.codec_config().0,
                    sample_rate = audio_config.remote_configuration.sample_rate
                );
                async {
                    let mut audio = self
                        .inner
                        .devices
                        .start_call_audio(
                            &audio_config,
                            None,
                            &end_call,
                            self.inner.callbacks.statistics_callback(),
                        )
                        .await?;
                    let result = audio.loopback(&end_call).await;
                    audio.stop().await?;
                    result
                }
                .instrument(call_span)
                .await
            }
            Err(error) => Err(error),
        };

        self.inner
            .core_state
            .audio
            .reset_peer_output_volume(&peer_id)?;
        self.inner
            .core_state
            .audio
            .end_audio_test
            .lock()
            .await
            .take();
        self.inner.core_state.call_slot.release()?;
        result
    }

    pub fn build_chat(
        &self,
        contact: &Contact,
        text: String,
        attachments: Vec<(String, Vec<u8>)>,
    ) -> ChatMessage {
        ChatMessage {
            text,
            receiver: contact.peer_id,
            timestamp: Local::now(),
            attachments: attachments
                .into_iter()
                .map(|(name, data)| Attachment { name, data })
                .collect(),
        }
    }

    /// Sends a chat message to the peer of the active direct call.
    ///
    /// Without a live call with the receiver this returns
    /// [`ErrorKind::NoActiveCall`] instead of queueing the message for a later
    /// call, and a send waiting for capacity fails the same way when the call ends.
    pub async fn send_chat(&self, message: &mut ChatMessage) -> Result<()> {
        self.inner.send_chat(message).await
    }

    pub async fn request_video_source(
        &self,
        contact: &Contact,
        source: VideoSource,
    ) -> VideoStartOutcome {
        self.inner
            .request_video_source(contact.peer_id, source)
            .await
    }

    pub async fn stop_video_source(&self, identity: VideoSessionIdentity) -> VideoStopOutcome {
        let Ok(peer) = identity.peer_id.parse::<PublicKey>() else {
            return VideoStopOutcome::NotFound;
        };
        self.inner
            .stop_video_source(peer, identity.session_id)
            .await
    }

    pub async fn video_capabilities(&self) -> VideoCapabilities {
        self.inner
            .core_state
            .screenshare_config
            .video_capabilities()
            .await
    }

    pub fn set_rms_threshold(&self, decimal: f32) {
        self.inner.core_state.audio.set_rms_threshold(decimal);
    }

    pub fn set_input_volume(&self, decibel: f32) {
        self.inner.core_state.audio.set_input_volume(decibel)
    }

    pub fn set_output_volume(&self, decibel: f32) -> Result<()> {
        self.inner.core_state.audio.set_output_volume(decibel)
    }

    pub fn set_contact_output_volume(&self, contact: &Contact) -> Result<()> {
        self.inner.core_state.audio.set_peer_output_volume(contact)
    }

    pub fn set_deafened(&self, deafened: bool) {
        self.inner
            .core_state
            .audio
            .deafened
            .store(deafened, Relaxed);
    }

    pub fn set_muted(&self, muted: bool) {
        self.inner.core_state.audio.muted.store(muted, Relaxed);
    }

    /// Changing the denoise flag will not affect the current call
    pub fn set_denoise(&self, denoise: bool) {
        self.inner.core_state.audio.denoise.store(denoise, Relaxed);
    }

    pub fn set_play_custom_ringtones(&self, play: bool) {
        self.inner
            .core_state
            .audio
            .play_custom_ringtones
            .store(play, Relaxed);
    }

    pub fn set_send_custom_ringtone(&self, send: bool) {
        self.inner
            .core_state
            .audio
            .send_custom_ringtone
            .store(send, Relaxed);
    }

    pub fn set_efficiency_mode(&self, enabled: bool) {
        self.inner
            .core_state
            .audio
            .efficiency_mode
            .store(enabled, Relaxed);
    }

    pub fn pause_statistics(&self) {
        self.inner
            .core_state
            .audio
            .statistics_paused
            .store(true, Relaxed);
    }

    pub fn resume_statistics(&self) {
        self.inner
            .core_state
            .audio
            .statistics_paused
            .store(false, Relaxed);
    }

    pub async fn set_input_device(&self, device_id: Option<String>) {
        *self.inner.core_state.audio.input_device.lock().await = device_id;
    }

    pub async fn set_output_device(&self, device_id: Option<String>) {
        *self.inner.core_state.audio.output_device.lock().await = device_id;
    }

    /// Lists the input and output devices
    pub fn list_devices(&self) -> Result<(Vec<AudioDevice>, Vec<AudioDevice>)> {
        let device_list = self.inner.devices.list()?;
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

        *self.inner.core_state.audio.denoise_model.write().await = model;
        Ok(())
    }
}

fn validate_identity_switch_contacts(contacts: &[Contact]) -> Result<()> {
    let mut peers = HashSet::with_capacity(contacts.len());
    if contacts
        .iter()
        .any(|contact| contact.is_room_only || !peers.insert(contact.peer_id))
    {
        return Err(ErrorKind::InvalidContactFormat.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::SESSION_MAX_FRAME_LENGTH;
    use bytes::BytesMut;
    use tokio_util::codec::{Decoder, LengthDelimitedCodec};

    #[test]
    fn session_codec_rejects_oversized_length_prefix_before_payload_allocation() {
        let mut codec = LengthDelimitedCodec::builder()
            .max_frame_length(SESSION_MAX_FRAME_LENGTH)
            .length_field_type::<u64>()
            .new_codec();
        let mut input = BytesMut::from(&(SESSION_MAX_FRAME_LENGTH as u64 + 1).to_be_bytes()[..]);

        assert!(codec.decode(&mut input).is_err());
    }
}
