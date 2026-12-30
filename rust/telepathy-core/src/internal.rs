pub mod call;
pub mod callbacks;
mod directory;
pub mod error;
mod frontend_events;
pub(crate) mod media;
pub(crate) mod messages;
pub(crate) mod room;
pub mod runtime;
pub mod session;
pub(crate) mod video;

use crate::AudioDevice;
use crate::internal::call::slot::{
    CallId, CallSlot, CallSlotLease, CallSlotSnapshot, CallSlotState, Exclusive,
};
use crate::internal::call::{CallPorts, DirectCalls};
use crate::internal::callbacks::EventHandler;
use crate::internal::directory::{CallStart, CurrentDirectory, RoomSessions};
use crate::internal::error::{Error, ErrorKind};
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::media::audio::AudioDevices;
use crate::internal::media::{AudioControls, EarlyCallState};
use crate::internal::messages::Attachment;
use crate::internal::room::{RoomJoins, RoomRegistry};
pub(crate) use crate::internal::runtime::spawn_task;
use crate::internal::runtime::{
    ManagerHandle, ManagerRestart, PreparedIdentitySwitch, ReadyRuntime, RuntimeIntent,
    RuntimeReadiness,
};
use crate::internal::session::{SessionState, Sessions};
use crate::overlay::Overlay;
use crate::types::{
    AppliedNetworkSettings, ChatMessage, CodecConfig, Contact, NetworkConfig, NetworkSettings,
    NetworkSettingsError, ParsedNetworkSettings, ScreenshareConfig, VideoCapabilities,
    VideoSessionIdentity, VideoSource, VideoStartOutcome, VideoStopOutcome,
};
use chrono::Local;
use futures_util::FutureExt;
use iroh::{PublicKey, SecretKey};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use telepathy_audio::RnnModel;
use telepathy_audio::devices::AudioHost;
use tokio::sync::Notify;
#[cfg(not(target_family = "wasm"))]
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;
use tracing::{debug, error, info, info_span, warn};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::timeout;

/// Bounds how long `TelepathyHandle::end_call` waits for the call slot, so that a stuck
/// controller cannot hang the public API.
const END_CALL_SLOT_RELEASE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a callee keeps an offer open, from when it first receives the
/// `Hello`. The callee decides expiry and tells the caller.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// How much longer than the callee a caller waits, from its first `Hello` write. It
/// covers the transit both ways, so that the callee normally decides expiry.
const OFFER_ANSWER_MARGIN: Duration = Duration::from_secs(2);

/// How often to keep-alive iroh session streams
const KEEP_ALIVE: Duration = Duration::from_secs(10);
const ALPN: &[u8] = b"telepathy/session/3";
/// Maximum allowed size for a single length-delimited control/message frame on the session stream.
/// Attachments larger than this require a separately bounded or streamed transport.
pub(crate) const SESSION_MAX_FRAME_LENGTH: usize = 8 * 1024 * 1024;
/// Maximum encoded custom ringtone size sent to or accepted from a peer.
pub(crate) const MAX_RINGTONE_LENGTH: usize = 4 * 1024 * 1024;

type Result<T> = std::result::Result<T, Error>;

/// The public facade. It composes the owners of each lifecycle and forwards
/// operations to them; none of those owners receives the facade.
pub struct TelepathyHandle<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(crate) runtime: Arc<RuntimeIntent>,
    /// Authoritative global call-slot guard covering negotiation and active calls.
    call_slot: CallSlot,
    pub(crate) audio: Arc<AudioControls>,
    devices: AudioDevices<H>,
    rooms: Arc<RoomRegistry>,
    room_joins: RoomJoins<H>,
    /// The live iteration's directory, for public operations. Session work
    /// carries its own iteration's handle instead.
    directories: Arc<CurrentDirectory>,
    call_ports: CallPorts,
    sessions: Sessions<H>,
    screenshare_config: ScreenshareConfig,
    /// Delivers every frontend event through one handler, so no resource owner
    /// awaits the frontend and every kind keeps one order.
    events: FrontendEvents,
    manager: ManagerHandle,
}

impl<H> TelepathyHandle<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Builds the handle around `on_event`, which the core calls with every
    /// event for the frontend, in emission order.
    pub fn new(
        host: H,
        network_config: &NetworkConfig,
        screenshare_config: &ScreenshareConfig,
        overlay: &Overlay,
        codec_config: &CodecConfig,
        on_event: EventHandler,
    ) -> Self {
        let runtime = Arc::new(RuntimeIntent::new(network_config));
        let events = FrontendEvents::new(on_event);
        let call_slot = CallSlot::new(events.clone());
        let audio = Arc::new(AudioControls::new(codec_config));
        let devices = AudioDevices::new(host, Arc::clone(&audio), &call_slot);
        let rooms = Arc::new(RoomRegistry::new(&call_slot));
        let directories = Arc::new(CurrentDirectory::default());
        let direct_calls = DirectCalls::new(
            call_slot.clone(),
            Arc::clone(&runtime),
            events.clone(),
            devices.clone(),
            overlay.clone(),
            screenshare_config.clone(),
        );
        Self {
            room_joins: RoomJoins::new(
                Arc::clone(&rooms),
                RoomSessions::new(Arc::clone(&directories)),
                devices.clone(),
                events.clone(),
                Arc::clone(&runtime),
            ),
            call_ports: CallPorts::new(call_slot.clone(), Arc::clone(&directories)),
            sessions: Sessions::new(
                Arc::clone(&runtime),
                call_slot.clone(),
                Arc::clone(&audio),
                Arc::clone(&rooms),
                events.clone(),
                direct_calls,
            ),
            runtime,
            call_slot,
            audio,
            devices,
            rooms,
            directories,
            screenshare_config: screenshare_config.clone(),
            events,
            manager: Default::default(),
        }
    }

    pub async fn start_manager(&self) {
        self.manager.start(&self.sessions, &self.directories).await;
    }

    /// Wait for endpoint and session teardown, independently of room controllers.
    pub async fn wait_for_manager_exit(&self) {
        self.manager.join().await;
    }

    /// The call slot, for observing which call owns it.
    pub fn call_slot(&self) -> &CallSlot {
        &self.call_slot
    }

    /// The UUID of the current session with `peer` in the live iteration.
    pub async fn session_id(&self, peer: &PublicKey) -> Option<Uuid> {
        self.session(peer).await.map(|session| session.id())
    }

    /// The current session with `peer` in the live iteration. The handle
    /// observes that session; it never authorizes a change to the directory.
    pub async fn session(&self, peer: &PublicKey) -> Option<Arc<SessionState>> {
        self.directories.session(peer).await
    }

    /// The generation of the published room, if one is live.
    pub async fn current_room_generation(&self) -> Option<u64> {
        self.rooms.current_generation().await
    }

    /// Starts the manager if needed and waits until the runtime revision is applied.
    pub async fn start_manager_and_wait(&self) -> Result<()> {
        self.manager
            .start_and_wait(&self.sessions, &self.directories)
            .await
    }

    pub async fn start_session(&self, contact: &Contact) {
        if let Err(error) = self.try_start_session(contact).await {
            warn!(event = "start_session_identity_switch_blocked", error = %error);
        }
    }

    pub async fn try_start_session(&self, contact: &Contact) -> Result<()> {
        self.manager.start_session(&self.runtime, contact).await
    }

    /// The user's answer to an open accept prompt. Returns false when the offer
    /// behind it has already ended, in which case there is no call to show.
    pub fn answer_call(&self, prompt_id: u32, accept: bool) -> bool {
        self.call_slot.answer(CallId(prompt_id), accept)
    }

    /// Starts a call through an existing session and returns its id.
    pub async fn start_call(&self, contact: &Contact) -> Result<Option<u32>> {
        self.start_call_with_operation(contact, &CancellationToken::new())
            .await
    }

    /// Starts a call unless `operation` is cancelled first, which returns `None`. Once
    /// the directory turn that starts the call has run, `operation` no longer ends it.
    pub async fn start_call_with_operation(
        &self,
        contact: &Contact,
        operation: &CancellationToken,
    ) -> Result<Option<u32>> {
        if operation.is_cancelled() {
            return Ok(None);
        }
        // After shutdown nothing can become callable. A readiness wait that shutdown
        // interrupts reports RuntimeManagerStopped instead.
        if self.runtime.stop_manager.is_cancelled() {
            return Err(ErrorKind::NoSessionForContact.into());
        }
        let RuntimeReadiness::Ready(ReadyRuntime { directory, .. }) = self
            .runtime
            .await_runtime_applied(None, Some(operation))
            .await?
        else {
            return Ok(None);
        };
        if operation.is_cancelled() {
            return Ok(None);
        }

        // The web build opens the microphone before the directory turn, so a start that
        // the slot obviously refuses must not open it.
        #[cfg(target_family = "wasm")]
        {
            let snapshot = self.call_slot.snapshot();
            let compatible = snapshot.state == CallSlotState::Idle
                || (matches!(
                    snapshot.state,
                    CallSlotState::PendingIncoming | CallSlotState::PendingOutgoing
                ) && snapshot.direct_peer == Some(contact.peer_id));
            if !compatible {
                return Err(ErrorKind::CallAlreadyActive.into());
            }
        }
        // The user can cancel while the browser still asks for the microphone.
        let input = tokio::select! {
            biased;
            _ = operation.cancelled() => return Ok(None),
            input = self.devices.stage_call_input() => input?,
        };

        loop {
            match directory
                .start_call(contact.peer_id, operation.clone(), input.clone())
                .await
            {
                CallStart::Cancelled => return Ok(None),
                CallStart::NoSession => {
                    if operation.is_cancelled() {
                        return Ok(None);
                    }
                    return Err(ErrorKind::NoSessionForContact.into());
                }
                // An attempt can still publish a session. The view was subscribed in
                // the same turn as this decision, so no publication is missed.
                CallStart::Wait(mut changes) => {
                    tokio::select! {
                        biased;
                        _ = operation.cancelled() => return Ok(None),
                        _ = changes.changed() => {}
                    }
                }
                CallStart::Busy => return Err(ErrorKind::CallAlreadyActive.into()),
                // A session already owns an outgoing call to this peer.
                CallStart::InProgress(call) | CallStart::Started(call) => {
                    return Ok(Some(call.0));
                }
            }
        }
    }

    /// Ends the call or room `call_id`. One that is over already is left alone, and so is a
    /// newer one.
    pub async fn end_call_with_id(&self, call_id: u32) {
        let owner = self.call_slot.snapshot();
        if owner.generation == call_id && owner.state != CallSlotState::Idle {
            self.end_owner(owner).await;
        } else {
            debug!(event = "end_call_skipped_not_current", call_id, current = ?owner);
        }
    }

    /// Ends the current audio test, room or call.
    pub async fn end_call(&self) {
        self.end_owner(self.call_slot.snapshot()).await;
    }

    async fn end_owner(&self, owner: CallSlotSnapshot) {
        // An audio test can be ended from its request on, including while it
        // waits for the runtime and has not taken the slot yet.
        let audio_test = matches!(owner.state, CallSlotState::Idle | CallSlotState::AudioTest)
            && self.audio.end_audio_test();
        if audio_test {
            debug!("ending audio test");
            if owner.state == CallSlotState::Idle {
                return;
            }
        } else if owner.state == CallSlotState::Idle {
            warn!("end_call failed to end anything");
            return;
        } else if owner.state == CallSlotState::RoomCall && self.rooms.end_call(owner.id()).await {
            debug!("ending room");
        } else if owner.direct_peer.is_some() {
            debug!("ending call");
            self.hang_up(owner.id());
        } else {
            warn!("end_call failed to end anything");
            return;
        }
        self.await_release(owner.id()).await;
    }

    fn hang_up(&self, call: CallId) {
        self.call_slot.hang_up(call, |peer, offer_id| {
            self.directories.record_withdrawn_offer(peer, offer_id);
        });
    }

    /// Waits until `call` has left the slot. A stuck controller would keep the slot busy
    /// forever, so this gives up after a while and lets it finish in the background.
    async fn await_release(&self, call: CallId) {
        if timeout(
            END_CALL_SLOT_RELEASE_TIMEOUT,
            self.call_slot.wait_until_over(call),
        )
        .await
        .is_err()
        {
            error!(
                event = "end_call_slot_release_timeout",
                owner = ?call,
                current = ?self.call_slot.snapshot(),
                "end_call timed out waiting for call slot release; \
                 returning without confirmation",
            );
        }
    }

    pub async fn join_room(&self, member_strings: Vec<String>) -> Result<Option<u32>> {
        self.join_room_with_operation(member_strings, &CancellationToken::new())
            .await
    }

    /// Joins a room and observes cancellation for this operation. Returns the id of the room
    /// call, or nothing when the operation was cancelled first.
    pub async fn join_room_with_operation(
        &self,
        member_strings: Vec<String>,
        operation: &CancellationToken,
    ) -> Result<Option<u32>> {
        if operation.is_cancelled() {
            return Ok(None);
        }
        if matches!(
            self.runtime
                .await_runtime_applied(None, Some(operation))
                .await?,
            RuntimeReadiness::Cancelled
        ) || operation.is_cancelled()
        {
            return Ok(None);
        }

        self.room_joins.join(member_strings, operation).await
    }

    pub async fn restart_manager(&self) -> Result<()> {
        self.begin_manager_restart()?.applied().await
    }

    /// Validates `settings`, takes them over and restarts the session manager with them. An
    /// error means that nothing has changed.
    pub async fn apply_network_settings(
        &self,
        settings: NetworkSettings,
    ) -> std::result::Result<AppliedNetworkSettings, NetworkSettingsError> {
        let settings = ParsedNetworkSettings::try_from(settings)?;
        let restart = self
            .runtime
            .network_config
            .replace_if_admitted(settings, || self.begin_manager_restart())
            .map_err(NetworkSettingsError::refused)?;
        let connection_error = match restart.applied().await {
            Ok(()) => None,
            // A later change restarts the manager again, with these settings in place. It
            // reports how that goes.
            Err(error) if matches!(error.kind, ErrorKind::RuntimeSuperseded) => None,
            Err(error) => Some(error.to_string()),
        };
        Ok(AppliedNetworkSettings {
            // Those of a later save, if one replaced this.
            settings: self.network_settings(),
            connection_error,
        })
    }

    /// The settings in use.
    pub fn network_settings(&self) -> NetworkSettings {
        self.runtime.network_config.settings()
    }

    /// Takes effect when the next call or audio test starts.
    pub fn set_codec_config(&self, config: CodecConfig) {
        self.audio.set_codec_config(config);
    }

    /// Starts a restart of the session manager. An error means that it was refused and
    /// nothing changed.
    pub fn begin_manager_restart(&self) -> Result<ManagerRestart> {
        ManagerRestart::begin(&self.runtime, &self.call_slot)
    }

    pub async fn prepare_identity_switch(
        &self,
        target_key: [u8; 32],
        target_contacts: Vec<Contact>,
        target_blocked: Vec<PublicKey>,
    ) -> Result<PreparedIdentitySwitch> {
        let target_identity = SecretKey::from_bytes(&target_key);
        validate_identity_switch_contacts(&target_contacts)?;
        self.runtime
            .prepare_switch(
                &self.call_slot,
                target_identity,
                target_contacts,
                target_blocked,
            )
            .await
    }

    pub async fn shutdown(&self) {
        // Seal room registration before draining the controllers. The manager
        // owns the session drain and must signal Stopped before starting it.
        self.runtime.stop_manager.cancel();
        self.rooms.cancel_unpublished();
        self.wait_for_manager_exit().await;
        // A room published after the last iteration drained has not been told to end.
        self.rooms.reset_active().await;
        self.room_joins.join_controllers().await;
        // Room controllers emit their terminal state after cleanup, so this runs last.
        self.events.flush_invocations().await;
        info!("shutdown complete");
    }

    /// Sets the signing key, and the contacts and blocked peers that belong to it. The
    /// manager dials all contacts when it starts, except the blocked ones.
    pub async fn set_identity(
        &self,
        key: &[u8; 32],
        contacts: Vec<Contact>,
        blocked: Vec<PublicKey>,
    ) -> Result<()> {
        let identity = SecretKey::from_bytes(key);
        self.runtime.set_identity(identity, contacts, blocked).await;
        Ok(())
    }

    /// Records an added or changed contact without dialing it. [`Self::stop_session`] is
    /// the way back.
    pub fn update_contact(&self, contact: &Contact) {
        self.runtime.update_contact(contact.clone());
    }

    /// Ends the session, dial, accept and pending call of a deleted contact. Every other
    /// session keeps running and the runtime is not replaced.
    pub async fn stop_session(&self, contact: &Contact) {
        self.runtime.retire_contact(contact.peer_id);
        self.disconnect(contact.peer_id).await;
    }

    /// Removes the contact and refuses the peer until [`Self::unblock_peer`], directly and
    /// in rooms. The call, room or join it is in ends as if the user hung up, without an
    /// event, and is over when this returns.
    pub async fn block_peer(&self, peer: PublicKey) {
        self.runtime.block_peer(peer);
        let owner = self.call_slot.snapshot();
        let ended = if owner.direct_peer == Some(peer) {
            self.hang_up(owner.id());
            Some(owner.id())
        } else {
            self.rooms.end_with_member(&peer).await
        };
        // Disconnects before the wait, so a stuck call cannot keep the peer connected.
        self.disconnect(peer).await;
        if let Some(call) = ended {
            self.await_release(call).await;
        }
    }

    /// Lets the peer be added again. This does not make it a contact.
    pub fn unblock_peer(&self, peer: PublicKey) {
        self.runtime.unblock_peer(peer);
    }

    /// Ends the peer's session and whatever waits for one. The runtime has to refuse the
    /// peer first, or it could connect again at once.
    async fn disconnect(&self, peer: PublicKey) {
        if let Err(error) = self.audio.reset_peer_output_volume(&peer) {
            error!("reset_peer_output_volume failed: {}", error);
        }
        // The directory removes the entry and releases its pending call in one turn,
        // so a replacement that has already been published keeps its slot.
        if let Some(directory) = self.directories.get()
            && let Some(session) = directory.stop_peer(peer).await
        {
            session.teardown().await;
        }
        self.directories.forget_hang_ups(peer);
        self.rooms.request_reconcile();
    }

    /// Runs an audio test until `end_call` ends it. The test is registered before the
    /// returned future first runs, so `end_call` also stops one that has not been polled.
    pub fn audio_test(&self) -> impl Future<Output = Result<()>> + use<H> {
        let registration = self.audio.register_audio_test();
        let runtime = Arc::clone(&self.runtime);
        let call_slot = self.call_slot.clone();
        let devices = self.devices.clone();
        let events = self.events.clone();
        async move {
            let Some(registration) = registration else {
                return Err(ErrorKind::CallAlreadyActive.into());
            };
            let end_call = Arc::clone(registration.end());
            let peer_id = registration.peer();
            // A test ended before it takes the slot never opens a device.
            tokio::select! {
                biased;
                _ = end_call.notified() => return Ok(()),
                ready = runtime.await_runtime_applied(None, None) => {
                    ready?;
                }
            }
            let Some(lease) = CallSlotLease::acquire(&call_slot, Exclusive::AudioTest) else {
                return Err(ErrorKind::CallAlreadyActive.into());
            };
            let call = lease.id();
            // Dropped in this order however the test ends, also when its caller drops it: a
            // test requested once the slot is free must not find this one registered.
            let _running = (registration, lease);
            if end_call.notified().now_or_never().is_some() {
                return Ok(());
            }

            Self::run_audio_test(&devices, &events, call, peer_id, &end_call).await
        }
    }

    async fn run_audio_test(
        devices: &AudioDevices<H>,
        events: &FrontendEvents,
        call: CallId,
        peer_id: PublicKey,
        end_call: &Arc<Notify>,
    ) -> Result<()> {
        // The user can end the test while a browser still asks for the microphone.
        let capture = tokio::select! {
            biased;
            _ = end_call.notified() => return Ok(()),
            capture = devices.plan_call_capture(Some(call)) => capture,
        };
        match capture {
            Ok(capture) => {
                let mut audio_config = EarlyCallState::new(peer_id, capture);
                audio_config.remote_configuration = audio_config.capture.header().clone();
                let call_span = info_span!(
                    "call.run",
                    call.kind = "audio_test",
                    peer.id = %audio_config.peer,
                    codec.enabled = audio_config.codec_config().0,
                    sample_rate = audio_config.remote_configuration.sample_rate
                );
                async {
                    let opening = devices.start_call_audio(
                        call,
                        &audio_config,
                        None,
                        end_call,
                        events.clone(),
                    );
                    // The user can end the test while a device still opens.
                    let mut audio = tokio::select! {
                        biased;
                        audio = opening => audio?,
                        _ = end_call.notified() => return Ok(()),
                    };
                    let result = audio.loopback(end_call).await;
                    audio.stop().await?;
                    result
                }
                .instrument(call_span)
                .await
            }
            Err(error) => Err(error),
        }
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

    /// Sends a chat message to the peer of the active direct call. Fails with
    /// [`ErrorKind::NoActiveCall`] without a live call with the receiver, also when the
    /// call ends while the send waits for capacity.
    pub async fn send_chat(&self, message: &mut ChatMessage) -> Result<()> {
        self.call_ports.send_chat(message).await
    }

    pub async fn request_video_source(
        &self,
        contact: &Contact,
        source: VideoSource,
    ) -> VideoStartOutcome {
        self.call_ports
            .request_video_source(&self.screenshare_config, contact.peer_id, source)
            .await
    }

    pub async fn stop_video_source(&self, identity: VideoSessionIdentity) -> VideoStopOutcome {
        let Ok(peer) = identity.peer_id.parse::<PublicKey>() else {
            return VideoStopOutcome::NotFound;
        };
        self.call_ports
            .stop_video_source(peer, identity.session_id)
            .await
    }

    pub async fn video_capabilities(&self) -> VideoCapabilities {
        self.screenshare_config.video_capabilities().await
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
    use super::*;
    use crate::internal::session::control_codec;
    use atomic_float::AtomicF32;
    use bytes::BytesMut;
    use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
    use telepathy_audio::internal::utils::db_to_multiplier;
    use tokio_util::codec::Decoder;

    /// The largest frame that released apps send.
    const LARGEST_FRAME: usize = 8_388_608;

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

    #[test]
    fn session_codec_takes_the_largest_frame_and_refuses_a_longer_one_at_its_length() {
        let frame = |length: usize| BytesMut::from(&(length as u64).to_be_bytes()[..]);
        let mut largest = frame(LARGEST_FRAME);
        largest.resize(size_of::<u64>() + LARGEST_FRAME, 7);
        let decoded = control_codec().decode(&mut largest).unwrap().unwrap();
        assert_eq!(decoded.len(), LARGEST_FRAME);

        let mut longer = frame(LARGEST_FRAME + 1);
        assert!(control_codec().decode(&mut longer).is_err());
    }
}
