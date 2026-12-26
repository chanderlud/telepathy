pub mod call;
/// callback traits shared by FRB and native frontends
pub mod callbacks;
mod directory;
pub mod error;
mod frontend_events;
pub(crate) mod media;
pub(crate) mod messages;
mod room;
pub mod runtime;
pub mod session;
pub(crate) mod video;

use crate::AudioDevice;
use crate::internal::call::slot::{CallSlot, CallSlotSnapshot, CallSlotState};
use crate::internal::call::{CallPorts, DirectCalls, session_stopped_notice};
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::directory::{CallStart, CurrentDirectory, RoomSessions};
use crate::internal::error::{Error, ErrorKind};
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::media::AudioControls;
use crate::internal::media::audio::AudioDevices;
use crate::internal::messages::Attachment;
use crate::internal::room::{RoomJoins, RoomRegistry};
pub(crate) use crate::internal::runtime::{JoinHandle, spawn_task};
use crate::internal::runtime::{
    ManagerHandle, ManagerRestart, PreparedIdentitySwitch, ReadyRuntime, RuntimeIntent,
    RuntimeReadiness,
};
use crate::internal::session::{SessionState, Sessions};
use crate::overlay::Overlay;
use crate::types::{
    CallState, ChatMessage, CodecConfig, Contact, NetworkConfig, ScreenshareConfig,
    VideoCapabilities, VideoSessionIdentity, VideoSource, VideoStartOutcome, VideoStopOutcome,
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

type Result<T> = std::result::Result<T, Error>;

/// Upper bound on how long `TelepathyHandle::end_call` will wait for the call
/// slot to be released before returning. Long enough to absorb controller
/// teardown latency under load, short enough that a controller stuck on a
/// parked frontend callback cannot hang the public API.
const END_CALL_SLOT_RELEASE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a callee keeps an offer open, from when it first receives the
/// `Hello`. The callee decides expiry and tells the caller.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// How much longer than the callee a caller waits for an answer, measured from
/// its first `Hello` write. It covers the `Hello`'s transit to the callee and the
/// expiry `Reject`'s way back, so expiry is normally decided by the callee.
const OFFER_ANSWER_MARGIN: Duration = Duration::from_secs(2);

/// How often to keep-alive iroh session streams
const KEEP_ALIVE: Duration = Duration::from_secs(10);
/// the protocol identifier for Telepathy sessions
/// Version 2 replaced the screenshare header with versioned video envelopes.
/// Version 3 names the offer in every answer (`HelloAck`, `Reject`, `Busy`) and
/// adds the caller's `Withdraw`.
const ALPN: &[u8] = b"telepathy/session/3";
/// Maximum allowed size for a single length-delimited control/message frame on the session stream.
/// Attachments larger than this require a separately bounded or streamed transport.
pub(crate) const SESSION_MAX_FRAME_LENGTH: usize = 8 * 1024 * 1024;
/// Maximum encoded custom ringtone size sent to or accepted from a peer.
pub(crate) const MAX_RINGTONE_LENGTH: usize = 4 * 1024 * 1024;

/// The public facade. It composes the owners of each lifecycle and forwards
/// operations to them; none of those owners receives the facade.
pub struct TelepathyHandle<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Desired identity and contacts, revision and stop signal.
    runtime: Arc<RuntimeIntent>,
    /// Authoritative global call-slot guard covering negotiation and active calls.
    call_slot: CallSlot,
    audio: Arc<AudioControls>,
    devices: AudioDevices<H>,
    rooms: Arc<RoomRegistry>,
    room_joins: RoomJoins<C, H>,
    /// The live iteration's directory, for public operations. Session work
    /// carries its own iteration's handle instead.
    directories: Arc<CurrentDirectory>,
    call_ports: CallPorts,
    sessions: Sessions<C, H>,
    screenshare_config: ScreenshareConfig,
    callbacks: Arc<C>,
    /// Delivers every frontend observation, so no resource owner awaits the frontend.
    events: FrontendEvents,
    manager: ManagerHandle,
}

impl<C, H> TelepathyHandle<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub fn new(
        host: H,
        network_config: &NetworkConfig,
        screenshare_config: &ScreenshareConfig,
        overlay: &Overlay,
        codec_config: &CodecConfig,
        callbacks: C,
    ) -> Self {
        let runtime = Arc::new(RuntimeIntent::new(network_config));
        let call_slot = CallSlot::default();
        let audio = Arc::new(AudioControls::new(codec_config));
        let devices = AudioDevices::new(host, Arc::clone(&audio), &call_slot);
        let rooms = Arc::new(RoomRegistry::new(&call_slot));
        let directories = Arc::new(CurrentDirectory::default());
        let callbacks = Arc::new(callbacks);
        let events = FrontendEvents::new(Arc::clone(&callbacks));
        let direct_calls = DirectCalls::new(
            call_slot.clone(),
            Arc::clone(&runtime),
            Arc::clone(&callbacks),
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
                Arc::clone(&callbacks),
                events.clone(),
                runtime.stop_manager.clone(),
            ),
            call_ports: CallPorts::new(call_slot.clone(), Arc::clone(&directories)),
            sessions: Sessions::new(
                Arc::clone(&runtime),
                call_slot.clone(),
                Arc::clone(&audio),
                Arc::clone(&rooms),
                Arc::clone(&callbacks),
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
            callbacks,
            events,
            manager: Default::default(),
        }
    }

    pub async fn start_manager(&mut self) {
        self.manager.start(&self.sessions, &self.directories);
    }

    /// Wait for endpoint and session teardown, independently of room controllers.
    pub async fn wait_for_manager_exit(&self) {
        self.manager.join().await;
    }

    /// The call slot, for observing which call owns it. Acquisition and release
    /// stay with the owners inside the crate.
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

    /// Spawns the manager (if needed) and blocks until the runtime revision is
    /// applied. Production bindings call the non-blocking `start_manager` and
    /// observe `ManagerState::Active` via callbacks; this is retained for
    /// callers that need the synchronous readiness guarantee.
    pub async fn start_manager_and_wait(&mut self) -> Result<()> {
        self.manager
            .start_and_wait(&self.sessions, &self.directories)
            .await
    }

    /// Tries to start a session for a contact
    pub async fn start_session(&self, contact: &Contact) {
        if let Err(error) = self.try_start_session(contact).await {
            warn!(event = "start_session_identity_switch_blocked", error = %error);
        }
    }

    pub async fn try_start_session(&self, contact: &Contact) -> Result<()> {
        self.manager.start_session(&self.runtime, contact).await
    }

    /// Attempts to start a call through an existing session.
    ///
    /// [operation] is scoped to this request: a cancellation observed before
    /// the directory turn that starts the call is a successful no-op. After
    /// that turn the session owns the call, and the user ends it with
    /// [`Self::end_call`].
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
        if self.runtime.stop_manager.is_cancelled() {
            return Err(ErrorKind::NoSessionForContact.into());
        }
        let RuntimeReadiness::Ready(ReadyRuntime { directory, .. }) = self
            .runtime
            .await_runtime_applied(None, Some(operation))
            .await?
        else {
            return Ok(());
        };
        if operation.is_cancelled() {
            return Ok(());
        }

        // The web build opens the microphone before the turn, which installs it,
        // so the session never sets up a call without it. A start the slot
        // obviously refuses never opens it.
        #[cfg(target_family = "wasm")]
        {
            let snapshot = self.call_slot.snapshot()?;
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
            _ = operation.cancelled() => return Ok(()),
            input = self.devices.stage_call_input() => input?,
        };

        // One directory turn validates the current session, acquires or matches
        // the slot and notifies the session with that slot generation.
        loop {
            match directory
                .start_call(contact.peer_id, operation.clone(), input.clone())
                .await?
            {
                CallStart::Cancelled => return Ok(()),
                CallStart::NoSession => {
                    if operation.is_cancelled() {
                        return Ok(());
                    }
                    return Err(ErrorKind::NoSessionForContact.into());
                }
                // An attempt can still publish a session. The view was subscribed in
                // the same turn as this decision, so no publication is missed.
                CallStart::Wait(mut changes) => {
                    tokio::select! {
                        biased;
                        _ = operation.cancelled() => return Ok(()),
                        _ = changes.changed() => {}
                    }
                }
                CallStart::Busy => return Err(ErrorKind::CallAlreadyActive.into()),
                // A session already owns an outgoing call to this peer.
                CallStart::InProgress | CallStart::Started => return Ok(()),
            }
        }
    }

    /// Ends the current audio test, room, or call in that order
    pub async fn end_call(&self) {
        let owner = match self.call_slot.snapshot() {
            Ok(owner) => owner,
            Err(error) => {
                error!("end_call could not snapshot call slot: {error}");
                return;
            }
        };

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
        } else if owner.state == CallSlotState::RoomCall && self.rooms.end_call(owner).await {
            debug!("ending room");
        } else if let Some(peer) = owner.direct_peer {
            // An offer that has not been answered yet may be parked on the callee's side
            // by a dial collision; remember the hang-up so a replacement session can
            // deliver it.
            if owner.state == CallSlotState::PendingOutgoing {
                self.directories
                    .record_withdrawn_offer(peer, owner.generation);
            }
            debug!("ending call");
            // The call can lose its session at any moment. A hang-up recorded first keeps
            // it from being held, and one that comes second finds it held.
            match self.call_slot.hang_up(owner) {
                Ok(Some(current)) if current.state == CallSlotState::AwaitingRedrive => {
                    self.directories.hang_up_held_call(current);
                }
                Ok(_) => {}
                Err(error) => {
                    error!("end_call could not hang up: {error}");
                    return;
                }
            }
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
            self.call_slot.wait_for_release(owner),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                error!("end_call could not confirm call slot release: {error}");
            }
            Err(_elapsed) => {
                let current = self.call_slot.snapshot();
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
        if matches!(
            self.runtime
                .await_runtime_applied(None, Some(operation))
                .await?,
            RuntimeReadiness::Cancelled
        ) || operation.is_cancelled()
        {
            return Ok(());
        }

        self.room_joins.join(member_strings, operation).await
    }

    /// Restarts the session manager
    pub async fn restart_manager(&self) -> Result<()> {
        self.begin_manager_restart()?.applied().await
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
    ) -> Result<PreparedIdentitySwitch> {
        let target_identity = SecretKey::from_bytes(&target_key);
        validate_identity_switch_contacts(&target_contacts)?;
        self.runtime
            .prepare_switch(&self.call_slot, target_identity, target_contacts)
            .await
    }

    /// shuts down the entire rust backend
    pub async fn shutdown(&self) {
        // Seal room registration before draining the controllers. The manager
        // owns the session drain and must signal Stopped before starting it.
        self.runtime.stop_manager.cancel();
        self.rooms.cancel_unpublished();
        self.wait_for_manager_exit().await;
        self.room_joins.join_controllers().await;
        // Room controllers emit their terminal state after cleanup, so this runs
        // last. It proves every observation was handed to the frontend, never that
        // the frontend answered one.
        self.events.flush_invocations().await;
        info!("shutdown complete");
    }

    /// Sets the signing key and the contacts that belong to it. The manager dials
    /// all of them when it starts.
    pub async fn set_identity(&self, key: &[u8; 32], contacts: Vec<Contact>) -> Result<()> {
        let identity = SecretKey::from_bytes(key);
        self.runtime.set_identity(identity, contacts).await;
        Ok(())
    }

    /// Records a contact that was added or changed: it is admitted when it
    /// connects, and messages use its current name. [`Self::stop_session`] is the
    /// way back.
    pub fn update_contact(&self, contact: &Contact) {
        self.runtime.update_contact(contact.clone());
    }

    /// Retires one contact (called when it is deleted). Its session, dial,
    /// accept and pending call end; every other session, including a call with
    /// another peer, keeps running, and the runtime is not replaced.
    pub async fn stop_session(&self, contact: &Contact) {
        self.runtime.retire_contact(contact.peer_id);
        // clear volume cache entry for contact
        if let Err(error) = self.audio.reset_peer_output_volume(&contact.peer_id) {
            error!("reset_peer_output_volume failed: {}", error);
        }
        // The directory removes the entry and releases its pending call in one turn,
        // so a replacement that has already been published keeps its slot.
        if let Some(directory) = self.directories.get() {
            let detached = directory.stop_peer(contact.peer_id).await;
            for session in detached.sessions {
                session.teardown().await;
            }
            if detached.call_ended {
                let (message, remote) = session_stopped_notice();
                self.events
                    .call_state(CallState::CallEnded(message, remote));
            }
        }
        self.rooms.request_reconcile();
    }

    /// Runs an audio test until `end_call` ends it.
    ///
    /// The test is registered when this is called, before the returned future
    /// first runs, so an `end_call` that follows the request stops it even
    /// while the test is still waiting for the runtime or has not been polled.
    pub fn audio_test(&self) -> impl Future<Output = Result<()>> + use<C, H> {
        let registration = self.audio.register_audio_test();
        let runtime = Arc::clone(&self.runtime);
        let call_slot = self.call_slot.clone();
        let audio = Arc::clone(&self.audio);
        let devices = self.devices.clone();
        let rooms = Arc::clone(&self.rooms);
        let callbacks = Arc::clone(&self.callbacks);
        async move {
            let Some(registration) = registration else {
                return Err(ErrorKind::CallAlreadyActive.into());
            };
            let end_call = Arc::clone(registration.end());
            // A test ended before it takes the slot never opens a device.
            tokio::select! {
                biased;
                _ = end_call.notified() => return Ok(()),
                ready = runtime.await_runtime_applied(None, None) => {
                    ready?;
                }
            }
            let Some(owner) = call_slot.try_acquire_with_snapshot(CallSlotState::AudioTest)? else {
                return Err(ErrorKind::CallAlreadyActive.into());
            };
            if end_call.notified().now_or_never().is_some() {
                drop(registration);
                call_slot.release()?;
                return Ok(());
            }

            let peer_id = SecretKey::generate().public();
            let result =
                Self::run_audio_test(&devices, &rooms, &callbacks, owner, peer_id, &end_call).await;

            let reset = audio.reset_peer_output_volume(&peer_id);
            drop(registration);
            call_slot.release()?;
            reset?;
            result
        }
    }

    async fn run_audio_test(
        devices: &AudioDevices<H>,
        rooms: &RoomRegistry,
        callbacks: &C,
        owner: CallSlotSnapshot,
        peer_id: PublicKey,
        end_call: &Arc<Notify>,
    ) -> Result<()> {
        // The user can end the test while a browser still asks for the microphone.
        let setup = tokio::select! {
            biased;
            _ = end_call.notified() => return Ok(()),
            setup = devices.setup_direct_call(rooms, peer_id, Some(owner)) => setup,
        };
        match setup {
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
                    let mut audio = devices
                        .start_call_audio(
                            owner,
                            &audio_config,
                            None,
                            end_call,
                            callbacks.statistics_callback(),
                        )
                        .await?;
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

    /// Sends a chat message to the peer of the active direct call.
    ///
    /// Without a live call with the receiver this returns
    /// [`ErrorKind::NoActiveCall`] instead of queueing the message for a later
    /// call, and a send waiting for capacity fails the same way when the call ends.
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

    /// Lists the input and output devices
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
