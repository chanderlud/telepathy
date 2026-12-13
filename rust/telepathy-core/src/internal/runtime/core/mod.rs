//! Temporary home for the shared core while stages 3–5 move each lifecycle to its owner.
//!
//! `TelepathyCore` lifecycle: session manager spawns per-peer sessions, each session
//! negotiates incoming or outgoing calls, then transitions into direct [`call_handshake`]
//! or room [`room_handshake`] handling.

#[cfg(all(test, feature = "native"))]
mod video_tests;

use super::{RuntimeIntent, room_dials::RoomDialLaunch, spawn_task};
use crate::internal::call::slot::{
    CallSlot, CallSlotSnapshot, CallSlotState, IncomingSlotDecision, OutgoingSlotDecision,
    PendingDirectCallSlot,
};
use crate::internal::callbacks::{CoreCallbacks, deliver_callback_against_teardown_with};
use crate::internal::directory::collision::should_keep_new_session;
use crate::internal::directory::{
    AcceptPromptGuard, Admission, CurrentDirectory, DirectoryHandle, InFlightDial,
    IncomingCandidateLease, IncomingReservation, Rearm, ReplacementProgress, Retirement,
    SessionErrorEnd, SessionRelation,
};
use crate::internal::error::{
    AudioStreamError, CALL_END_ALREADY_ACTIVE, CallEndMessage, ErrorKind, peer_busy_message,
    peer_goodbye_reason_message, peer_no_response_message, peer_not_accepted_message,
    peer_unexpected_message,
};
use crate::internal::media::audio::{AudioDevices, loopback};
#[cfg(target_os = "ios")]
use crate::internal::media::audio::{configure_audio_session, deactivate_audio_session};
use crate::internal::media::connections::{ConstConnection, audio_input, audio_output};
use crate::internal::media::{
    AudioControls, EarlyCallState, StatisticsCollectorState, statistics::statistics_collector,
};
use crate::internal::messages::{
    AudioHeader, GoodbyeReason, ProtocolMessage, RoomControl, RoomJoinAdmission, RoomMessage,
};
use crate::internal::room::{RoomIdentity, RoomRegistry};
use crate::internal::session::{SessionState, read_message, write_message};
use crate::internal::video::call::CallVideo;
use crate::internal::{
    ALPN, HELLO_TIMEOUT, KEEP_ALIVE, MAX_RINGTONE_LENGTH, Result, SESSION_MAX_FRAME_LENGTH,
};
use crate::overlay::CONNECTED;
use crate::overlay::Overlay;
use crate::types::{
    CallState, ChatMessage, CodecConfig, Contact, NetworkConfig, ScreenshareConfig, SessionStatus,
    VideoTerminalReason,
};
use chrono::Local;
use iroh::endpoint::{
    Accepting, ConnectError, ConnectingError, Connection, ConnectionError, RecvStream, SendStream,
    VarInt,
};
use iroh::{Endpoint, PublicKey};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::mpsc::{Receiver, Sender, UnboundedReceiver, channel, unbounded_channel};
use tokio::sync::{Notify, oneshot};
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, Interval, interval, sleep, sleep_until, timeout};
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};
use tokio_util::sync::CancellationToken;
use tracing::{Span, debug, error, field, info, instrument, warn};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::{Interval, interval, sleep, sleep_until, timeout};

#[derive(Clone, Default)]
pub struct CoreState {
    pub(crate) runtime: Arc<RuntimeIntent>,
    pub(crate) audio: Arc<AudioControls>,

    /// Authoritative global call-slot guard covering negotiation and active calls.
    pub call_slot: CallSlot,

    /// Configuration for the screenshare functionality
    #[allow(dead_code)]
    pub(crate) screenshare_config: ScreenshareConfig,
}

impl CoreState {
    pub(crate) fn new(
        network_config: &NetworkConfig,
        screenshare_config: &ScreenshareConfig,
        codec_config: &CodecConfig,
    ) -> Self {
        Self {
            runtime: Arc::new(RuntimeIntent::new(network_config)),
            audio: Arc::new(AudioControls::new(codec_config)),
            screenshare_config: screenshare_config.clone(),
            ..Self::default()
        }
    }
}

pub struct TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(crate) devices: AudioDevices<H>,

    /// Core state for telepathy
    pub core_state: CoreState,

    pub(crate) rooms: Arc<RoomRegistry>,

    /// The live iteration's directory, for public operations. Session work
    /// carries its own iteration's handle instead.
    pub(crate) directories: Arc<CurrentDirectory>,

    /// A reference to the object that controls the call overlay
    pub(crate) overlay: Overlay,

    /// callback methods provided by the flutter frontend
    pub(crate) callbacks: Arc<C>,
}

impl<C, H> TelepathyCore<C, H>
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
    ) -> TelepathyCore<C, H> {
        let core_state = CoreState::new(network_config, screenshare_config, codec_config);
        Self {
            devices: AudioDevices::new(host, Arc::clone(&core_state.audio)),
            rooms: Arc::new(RoomRegistry::new(&core_state.call_slot)),
            directories: Default::default(),
            core_state,
            overlay: overlay.clone(),
            callbacks: Arc::new(callbacks),
        }
    }

    /// Completes one incoming handshake and starts its session. `iteration_cancellation`
    /// is the manager iteration's scope; `initialize_session` re-checks it before
    /// publishing, because the contact lookup below can outlast the iteration.
    pub(super) async fn accept_incoming_session(
        &self,
        accepting: Accepting,
        iteration_cancellation: CancellationToken,
        directory: DirectoryHandle,
    ) {
        let connection = select! {
            biased;
            _ = self.core_state.runtime.stop_manager.cancelled() => return,
            _ = iteration_cancellation.cancelled() => return,
            result = accepting => match result {
                Ok(connection) => connection,
                Err(error) => {
                    warn!(event = "incoming_connection_failed", error = %error);
                    return;
                }
            },
        };

        let peer_id = connection.remote_id();
        let contact = self.callbacks.get_contact(peer_id.to_vec()).await;
        if iteration_cancellation.is_cancelled()
            || self.core_state.runtime.stop_manager.is_cancelled()
        {
            connection.close(VarInt::from_u32(0), b"manager stopped");
            return;
        }
        if contact.is_none() {
            match self.rooms.admits(&peer_id).await {
                Ok(true) => {}
                Ok(false) => {
                    warn!(event = "unknown_peer_connected", peer.id = %peer_id);
                    connection.close(VarInt::from_u32(1), b"unknown peer");
                    return;
                }
                Err(error) => {
                    error!(event = "incoming_admission_check_failed", peer.id = %peer_id, error = %error);
                    connection.close(VarInt::from_u32(1), b"admission check failed");
                    return;
                }
            }
        }

        let candidate_attempt = directory.hand_off_incoming_candidate(peer_id).await;
        if let Err(error) = self
            .initialize_session(
                peer_id,
                connection,
                None,
                candidate_attempt,
                None,
                &iteration_cancellation,
                &directory,
            )
            .await
        {
            error!(event = "session_init_failed", error = %error);
        }
    }

    pub(super) async fn open_room_session(
        &self,
        launch: RoomDialLaunch,
        outbound_generation: u64,
        endpoint: Endpoint,
        iteration_scope: CancellationToken,
        directory: DirectoryHandle,
    ) {
        let peer = launch.peer;
        self.emit_outbound_status(
            &directory,
            peer,
            outbound_generation,
            SessionStatus::Connecting,
        )
        .await;

        select! {
            biased;
            _ = launch.cancel.cancelled() => {
                debug!(event = "room_outbound_connection_canceled", peer.id = %peer);
            }
            _ = iteration_scope.cancelled() => {
                debug!(event = "room_outbound_connection_manager_canceled", peer.id = %peer);
            }
            result = endpoint.connect(peer, ALPN) => {
                match result {
                    Ok(connection) => {
                        info!(event = "room_connect_succeeded", peer.id = %peer);
                        if launch.cancel.is_cancelled()
                            || !self.rooms.is_current_dial(&peer, launch.room_generation).await
                        {
                            connection.close(VarInt::from_u32(0), b"room dial canceled");
                        } else if let Err(error) = self
                            .initialize_session(
                                peer,
                                connection,
                                Some(outbound_generation),
                                None,
                                None,
                                &iteration_scope,
                            &directory,
                        )
                            .await
                        {
                            error!(event = "room_session_init_failed", error = %error);
                        }
                    }
                    Err(error) => {
                        warn!(event = "room_connect_failed", peer.id = %peer, error = %error);
                        self.emit_outbound_status(&directory, peer, outbound_generation, SessionStatus::Inactive)
                            .await;
                    }
                }
            }
        }
    }

    /// Called by the dialer to open a connection and initialize a session
    #[instrument(
        name = "session.open",
        skip_all,
        fields(peer.id = %peer)
    )]
    pub(super) async fn open_session(
        &self,
        peer: PublicKey,
        endpoint: Endpoint,
        iteration_scope: CancellationToken,
        directory: DirectoryHandle,
    ) {
        // Held until the dial fails or its session has resolved any collision.
        let in_flight = directory.dials().begin(peer);
        let generation = directory.begin_outbound_attempt(peer).await;
        self.emit_outbound_status(&directory, peer, generation, SessionStatus::Connecting)
            .await;

        let connect_future = async {
            let mut retries = 0;
            loop {
                match endpoint.connect(peer, ALPN).await {
                    Ok(connection) => {
                        break Some(connection);
                    }
                    Err(error) => {
                        if let ConnectError::Connecting {
                            source:
                                ConnectingError::LocallyRejected { .. }
                                | ConnectingError::ConnectionError {
                                    source: ConnectionError::TimedOut,
                                    ..
                                },
                            ..
                        } = error
                        {
                            break None;
                        }

                        if retries > 3 {
                            break None;
                        } else {
                            retries += 1;
                            warn!(event = "connect_failed", peer.id = %peer, error = %error, retries = retries);
                        }
                    }
                }
            }
        };

        select! {
            biased;
            // A token, unlike `notify_waiters()`, is still observed by a dial that
            // was inside its Connecting callback when the teardown started.
            _ = iteration_scope.cancelled() => {
                warn!(event = "outbound_connection_canceled", peer = %peer);
            }
            result = connect_future => {
                if let Some(connection) = result {
                    info!(event = "connect_succeeded", peer.id = %peer);
                    if let Err(error) = self
                        .initialize_session(
                            peer,
                            connection,
                            Some(generation),
                            None,
                            Some(in_flight),
                            &iteration_scope,
                        &directory,
                    )
                        .await
                    {
                        error!(event = "session_init_failed", error = %error);
                    }
                } else {
                    warn!(event = "connect_abandoned", peer.id = %peer);
                    self.emit_outbound_status(
                        &directory, peer,
                        generation,
                        SessionStatus::Inactive,
                    )
                    .await;
                }
            }
        }
    }

    /// Entry point to a session that sets up state and spawns session outer
    #[instrument(name = "session.init", skip_all, fields(peer.id = %peer, session.id = field::Empty))]
    #[allow(clippy::too_many_arguments)]
    async fn initialize_session(
        &self,
        peer: PublicKey,
        connection: Connection,
        outbound_generation: Option<u64>,
        incoming_candidate: Option<IncomingCandidateLease>,
        mut dial_landing: Option<InFlightDial>,
        iteration_scope: &CancellationToken,
        directory: &DirectoryHandle,
    ) -> Result<()> {
        let session_generation = match outbound_generation {
            Some(generation) => generation,
            None => directory.outbound_generation(peer).await,
        };

        let contact_option = self.callbacks.get_contact(peer.to_vec()).await;
        if iteration_scope.is_cancelled() || self.core_state.runtime.stop_manager.is_cancelled() {
            connection.close(VarInt::from_u32(0), b"manager stopped");
            return Ok(());
        }
        let contact = contact_option.unwrap_or_else(|| {
            // there may be no contact for members of a group
            debug!(event = "group_contact_created", peer.id = %peer);
            Contact {
                id: Uuid::new_v4().to_string(),
                nickname: String::from("GroupContact"),
                peer_id: peer,
                output_volume: 0_f32,
                is_room_only: true,
            }
        });

        self.core_state.audio.set_peer_output_volume(&contact)?;

        // sends messages to the session from elsewhere in the program
        let message_channel = channel::<ProtocolMessage>(8);
        // create the state and a clone of it for the session
        let state = Arc::new(SessionState::new(
            &message_channel.0,
            self.session_video(peer),
        ));
        Span::current().record("session.id", state.id.to_string());
        let local_peer = self.core_state.runtime.peer_id().await;
        let is_room = self.rooms.contains(&peer).await;
        let keep_new_session =
            should_keep_new_session(&local_peer, &peer, connection.side().is_client());
        let admission = directory
            .admit(
                peer,
                Arc::clone(&state),
                keep_new_session,
                [
                    iteration_scope.clone(),
                    self.core_state.runtime.stop_manager.clone(),
                ],
            )
            .await;
        let mut retained_transport = None;
        match admission {
            // Decided in the same turn `reset_sessions()` drains in: the session either
            // lands before the drain and is torn down with the rest, or sees the
            // cancelled iteration here and is never published.
            Admission::Stopped => {
                info!(event = "session_init_manager_stopped", peer.id = %peer);
                connection.close(VarInt::from_u32(0), b"manager stopped");
                return Ok(());
            }
            Admission::Published { predecessor: None } => drop(incoming_candidate),
            Admission::Published {
                predecessor: Some(old_state),
            } => {
                warn!(
                    event = "session_collision_kept_new",
                    peer.id = %peer,
                    peer.local = %local_peer,
                    session.id = %state.id,
                    old_session.id = %old_state.id,
                    connection.side.client = connection.side().is_client()
                );
                if is_room {
                    state.defer_room_predecessor(old_state).await;
                } else {
                    // our own dial won the glare against a live session: a pending
                    // accept prompt on the loser parks for adoption rather than
                    // being cancelled
                    if connection.side().is_client() {
                        old_state.mark_replaced_by_outbound();
                    }
                    old_state.teardown().await;
                }
                // the dial has landed and replaced its predecessor
                drop(dial_landing.take());
            }
            Admission::Deferred {
                predecessor: old_state,
                candidate,
            } => {
                drop(dial_landing.take());
                drop(incoming_candidate);
                warn!(
                    event = "session_collision_deferred_candidate",
                    peer.id = %peer,
                    peer.local = %local_peer,
                    session.id = %state.id,
                    old_session.id = %old_state.id,
                    connection.side.client = connection.side().is_client()
                );

                let is_client = connection.side().is_client();
                let stream_result = if is_client {
                    Span::current().record("session.role", "dialer");
                    select! {
                        _ = candidate.cancelled() => {
                            connection.close(VarInt::from_u32(0), b"session candidate canceled");
                            return Ok(());
                        }
                        _ = connection.closed() => return Ok(()),
                        result = connection.open_bi() => result,
                    }
                } else {
                    Span::current().record("session.role", "listener");
                    select! {
                        _ = candidate.cancelled() => {
                            connection.close(VarInt::from_u32(0), b"session candidate canceled");
                            return Ok(());
                        }
                        _ = connection.closed() => return Ok(()),
                        result = connection.accept_bi() => result,
                    }
                };
                let mut transport = match stream_result {
                    Ok(streams) => SessionTransport::new(streams),
                    Err(error) => {
                        error!(event = "session_candidate_stream_failure", error = ?error, peer.id = %peer);
                        return Ok(());
                    }
                };
                if is_client {
                    select! {
                        _ = candidate.cancelled() => {
                            connection.close(VarInt::from_u32(0), b"session candidate canceled");
                            return Ok(());
                        }
                        _ = connection.closed() => return Ok(()),
                        result = write_message(&mut transport.send, &ProtocolMessage::KeepAlive) => {
                            if let Err(error) = result {
                                warn!(event = "session_candidate_bootstrap_write_failure", error = ?error, peer.id = %peer);
                                return Ok(());
                            }
                        }
                    }
                }

                loop {
                    let slot_before_read = self.core_state.call_slot.snapshot()?;
                    select! {
                        _ = candidate.cancelled() => {
                            connection.close(VarInt::from_u32(0), b"session candidate canceled");
                            return Ok(());
                        }
                        _ = connection.closed() => return Ok(()),
                        _ = old_state.finished() => break,
                        result = read_message(&mut transport.recv) => {
                            let message = match result {
                                Ok(message) => message,
                                Err(error) => {
                                    warn!(event = "session_candidate_stream_read_failure", error = ?error, peer.id = %peer);
                                    return Ok(());
                                }
                            };
                            let can_reply_busy = if matches!(
                                &message,
                                ProtocolMessage::Hello {
                                    ringtone,
                                    audio_header,
                                    room_hash: None,
                                    ..
                                } if audio_header.is_valid() && ringtone_is_within_limit(ringtone)
                            ) {
                                let slot_after_read = self.core_state.call_slot.snapshot()?;
                                let predecessor_current =
                                    directory.is_current(peer, old_state.id).await;
                                !candidate.is_cancelled()
                                    && !old_state.is_finished()
                                    && predecessor_current
                                    && slot_before_read == slot_after_read
                                    && slot_after_read.state == CallSlotState::ActiveDirect
                                    && slot_after_read.direct_peer == Some(peer)
                            } else {
                                false
                            };

                            match &message {
                                ProtocolMessage::KeepAlive => {
                                    info!(event = "session_candidate_keepalive_received", peer.id = %peer);
                                    continue;
                                }
                                ProtocolMessage::Busy => continue,
                                _ if can_reply_busy => {
                                    if let Err(error) = write_message(&mut transport.send, &ProtocolMessage::Busy).await {
                                        warn!(event = "session_candidate_busy_write_failure", error = ?error, peer.id = %peer);
                                        return Ok(());
                                    }
                                }
                                _ => {
                                    transport.buffered_message = Some(message);
                                    info!(
                                        event = "session_candidate_message_buffered",
                                        peer.id = %peer,
                                        session.id = %state.id,
                                        old_session.id = %old_state.id
                                    );
                                    break;
                                }
                            }
                        }
                    }
                }

                select! {
                    _ = candidate.cancelled() => {
                        connection.close(VarInt::from_u32(0), b"session candidate canceled");
                        return Ok(());
                    }
                    _ = connection.closed() => return Ok(()),
                    _ = old_state.finished() => {}
                }

                if !directory
                    .promote(peer, Arc::clone(&state), old_state.id, candidate.id())
                    .await
                {
                    connection.close(VarInt::from_u32(0), b"session predecessor replaced");
                    return Ok(());
                }
                retained_transport = Some(transport);
                info!(
                    event = "session_collision_candidate_promoted",
                    peer.id = %peer,
                    session.id = %state.id,
                    old_session.id = %old_state.id
                );
            }
            Admission::KeptExisting {
                predecessor: old_state,
            } => {
                drop(dial_landing.take());
                drop(incoming_candidate);
                warn!(
                    event = "session_collision_kept_existing",
                    peer.id = %peer,
                    peer.local = %local_peer,
                    session.id = %state.id,
                    old_session.id = %old_state.id,
                    connection.side.client = connection.side().is_client()
                );
                state.teardown().await;
                connection.close(VarInt::from_u32(0), &[]);
                return Ok(());
            }
        }
        drop(dial_landing);

        self.rooms.request_reconcile();

        // connection monitor sends SessionStatus::Connected to the frontend
        let state_clone = state.clone();
        let callbacks_clone = self.callbacks.clone();
        let connection_clone = connection.clone();
        spawn_task(async move {
            state_clone
                .connection_monitor(connection_clone, callbacks_clone, peer)
                .await;
        });

        let _ = self
            .session_outer(
                peer,
                &connection,
                &state,
                &contact,
                message_channel,
                retained_transport,
                directory,
            )
            .await;
        state.mark_finished();

        let restored_room_predecessor =
            if let Some(predecessor) = state.take_deferred_room_predecessor().await {
                if directory
                    .restore_room_predecessor(peer, state.id, Arc::clone(&predecessor))
                    .await
                {
                    true
                } else {
                    predecessor.teardown().await;
                    false
                }
            } else {
                false
            };
        if restored_room_predecessor {
            connection.close(VarInt::from_u32(0), b"replacement aborted");
        }

        // A session that is no longer the current entry for `peer` (collision-loser
        // cleanup, a reset drain, or contact removal) does not own the connection,
        // the call slot, the output volume or the Inactive status; its replacement
        // or the drain does. Otherwise the directory closes the connection, releases
        // pending ownership and removes the entry in one turn, after any deferred
        // candidate behind this session has resolved.
        let mut awaited = None;
        let (still_current, pending_call_ended) = loop {
            match directory.retire(peer, state.id, awaited).await? {
                Retirement::WaitForCandidate(resolution) => {
                    if awaited.is_none() {
                        info!(
                            event = "session_candidate_resolution_wait",
                            peer.id = %peer,
                            session.id = %state.id
                        );
                    }
                    resolution.completed().await;
                    awaited = Some(resolution.id());
                }
                Retirement::Done {
                    still_current,
                    pending_call_ended,
                } => break (still_current, pending_call_ended),
            }
        };
        if still_current {
            // this session still owned the connection
            connection.close(VarInt::from_u32(0), &[]);
        } else {
            debug!(
                event = "session_cleanup_skipped_replaced",
                peer.id = %peer,
                session.id = %state.id
            );
        }

        if pending_call_ended {
            warn!(event = "session_error_while_call_pending_candidate_aborted");
            let message = CallEndMessage::from_text(peer_goodbye_reason_message(
                &contact.nickname,
                GoodbyeReason::SessionStopped,
            ));
            self.callbacks
                .call_state(CallState::CallEnded(message.into_string(), true))
                .await;
        }

        // avoid sending session statuses for dummy contacts
        if still_current && !contact.is_room_only {
            self.emit_inactive(directory, peer, session_generation)
                .await;
        }
        if still_current {
            self.rooms.request_reconcile();
        }

        info!(event = "session_cleaned_up", session.id = %state.id);
        Ok(())
    }

    /// Runs session_inner as many times as needed, performs cleanup if needed
    #[instrument(
        name = "session.run",
        skip_all,
        fields(
            peer.id = %peer,
            session.id = %state.id,
            peer.nickname = %contact.nickname,
            session.role = field::Empty
        )
    )]
    #[allow(clippy::too_many_arguments)]
    async fn session_outer(
        &self,
        peer: PublicKey,
        connection: &Connection,
        state: &Arc<SessionState>,
        contact: &Contact,
        mut message_channel: (Sender<ProtocolMessage>, Receiver<ProtocolMessage>),
        retained_transport: Option<SessionTransport>,
        directory: &DirectoryHandle,
    ) -> Result<()> {
        let uses_retained_transport = retained_transport.is_some();
        let transport = match retained_transport {
            Some(transport) => transport,
            None => {
                let stream_result = if connection.side().is_client() {
                    Span::current().record("session.role", "dialer");
                    connection.open_bi().await
                } else {
                    Span::current().record("session.role", "listener");
                    connection.accept_bi().await
                };

                match stream_result {
                    Ok(streams) => SessionTransport::new(streams),
                    Err(error) => {
                        error!(event = "session_stream_failure", error = ?error, peer.id = %peer);
                        return Ok(());
                    }
                }
            }
        };

        // controls keep alive messages
        let mut keep_alive = interval(KEEP_ALIVE);
        if uses_retained_transport {
            keep_alive.reset();
        }
        let SessionTransport {
            mut send,
            mut recv,
            buffered_message,
        } = transport;

        // The user hung up on an offer to this peer while a collision was replacing the
        // session that carried it, so the hang-up may never have reached the peer, whose
        // prompt is then parked waiting for a re-drive. Withdraw the offer first thing.
        if directory.withdrawn().take(peer) {
            info!(event = "withdrawn_offer_goodbye_sent", peer.id = %peer, session.id = %state.id);
            if let Err(error) = write_message(&mut send, &ProtocolMessage::goodbye()).await {
                warn!(event = "withdrawn_offer_goodbye_failed", ?error, peer.id = %peer);
            }
        }

        // the dialer for room sessions always starts a call
        if connection.side().is_client()
            && let Some(room) = self.rooms.active_for(&peer).await
        {
            state.notify_room_reconcile(room.generation);
        } else {
            // Re-arm a pending outgoing call intent that may have been notified to a stale
            // session for this peer. Without this, a session-collision replacement loses the
            // user's start_call intent
            if directory.rearm_pending_outgoing(peer, state.id).await? != Rearm::NotPending {
                info!(
                    event = "session_rearmed_pending_outgoing",
                    peer.id = %peer,
                    session.id = %state.id
                );
            }
        }

        let mut io = SessionIo {
            send: &mut send,
            recv: &mut recv,
            connection,
            state,
            message_channel: &mut message_channel,
            keep_alive: &mut keep_alive,
            buffered_message,
            directory,
        };

        loop {
            let result = self.session_inner(contact, &mut io).await;

            match (result, contact.is_room_only) {
                // the session was stopped
                (Ok(false), _) => break,
                // room only sessions never continue
                (Ok(true), true) => {
                    info!(event = "session_room_only_completed", peer.id = %contact.peer_id);
                    break;
                }
                // normal session continue
                (Ok(true), false) => {
                    debug!(event = "session_continuing_after_call");
                }
                (Err(error), room_only) => {
                    let peer = contact.peer_id;
                    let call_slot = &self.core_state.call_slot;
                    let in_room = self.rooms.contains(&peer).await;
                    // A critical transport error with a pending outgoing call is usually a
                    // dial glare: the peer's collision winner tore down this session's
                    // connection, and the replacement session is already on its way. Give it
                    // a brief window to arrive — the still-current check below then skips
                    // terminalization and the replacement re-drives the call — instead of
                    // ending the call just before the replacement installs. When a deferred
                    // candidate is already parked on this session, the existing candidate
                    // resolution owns preservation and must not be delayed.
                    if matches!(call_slot.current(), CallSlotState::PendingOutgoing)
                        && error.is_session_critical()
                        && !directory.has_candidate(peer, state.id).await
                    {
                        self.wait_for_pending_outgoing_replacement(
                            directory,
                            peer,
                            state.id,
                            Instant::now() + PENDING_OUTGOING_REPLACEMENT_GRACE,
                        )
                        .await;
                    }
                    // The directory reads the slot owner and the current session in one
                    // turn; a split read could observe a newer call's slot between the two
                    // checks and release it.
                    let call_ended = match directory
                        .end_call_on_session_error(
                            peer,
                            state.id,
                            error.is_session_critical(),
                            room_only || in_room,
                        )
                        .await?
                    {
                        Some(SessionErrorEnd::Active) => Some((
                            CallEndMessage::from_error(&error),
                            false,
                            "session_error_while_call_active",
                        )),
                        Some(SessionErrorEnd::PendingOutgoing) => Some((
                            CallEndMessage::from_text(peer_goodbye_reason_message(
                                &contact.nickname,
                                GoodbyeReason::SessionStopped,
                            )),
                            true,
                            "session_error_while_call_pending",
                        )),
                        None => None,
                    };
                    if let Some((message, remote, event)) = call_ended {
                        warn!(event, ?error);
                        self.callbacks
                            .call_state(CallState::CallEnded(message.into_string(), remote))
                            .await;
                    }

                    if room_only || error.is_session_critical() {
                        // session cannot recover from these errors
                        error!(event = "session_error_critical", ?error);
                        break;
                    } else {
                        warn!(event = "session_error_recoverable", ?error);
                    }
                }
            }
        }
        Ok(())
    }

    /// Routes a negotiated call into [`room_handshake`] or [`call_handshake`] depending on call kind.
    ///
    /// On [`HandshakeDispatch::Completed`] the caller must call [`finalize_handshake_success`].
    async fn perform_call_handshake_dispatch(
        &self,
        io: &mut SessionIo<'_>,
        pending_slot: &mut Option<PendingDirectCallSlot>,
        call_state: EarlyCallState,
        expected_room: Option<RoomIdentity>,
    ) -> Result<HandshakeDispatch> {
        if let Some(expected_room) = expected_room {
            self.room_handshake(
                io.send,
                io.recv,
                io.connection,
                call_state,
                io.state,
                expected_room,
            )
            .await?;
            Ok(HandshakeDispatch::Completed)
        } else if let Some(_slot) = pending_slot.take() {
            match self.call_handshake(io, call_state).await {
                Ok(()) => Ok(HandshakeDispatch::Completed),
                Err(error) if error.is_session_stopped() => Ok(HandshakeDispatch::SessionStopped),
                Err(error) => Err(error),
            }
        } else {
            Ok(HandshakeDispatch::Completed)
        }
    }

    /// Decides how to claim the call slot for an incoming `Hello` before accept/reject negotiation.
    async fn acquire_incoming_call_slot(
        &self,
        io: &mut SessionIo<'_>,
        peer: PublicKey,
        room: IncomingRoomDecision,
    ) -> Result<IncomingSlotDecision> {
        let directory = io.directory;
        let send = &mut *io.send;
        let connection = io.connection;
        let session_id = io.state.id;
        let call_slot = &self.core_state.call_slot;
        // Three cases: matching room call (peer already in our room) -> room handshake;
        // mismatched room call -> reject; direct call -> try to acquire the direct call slot.
        if room
            .local
            .is_some_and(|local| Some(local.hash) == room.peer_room_hash)
        {
            Ok(IncomingSlotDecision::RoomMatch)
        } else if room.peer_room_hash.is_some() {
            info!(event = "room_call_rejected_not_in_room");
            write_message(send, &ProtocolMessage::Reject).await?;
            Ok(IncomingSlotDecision::RejectedNotInRoom)
        } else {
            // The directory validates this session and acquires the slot in one turn, so
            // a replacement cannot become current between validation and taking over a
            // matching pending generation.
            let owner = match directory.reserve_incoming(peer, session_id).await? {
                IncomingReservation::Acquired(slot) => {
                    return Ok(IncomingSlotDecision::Acquired(slot));
                }
                IncomingReservation::Stale { absent } => {
                    // see IncomingSlotDecision::StaleSession
                    info!(event = "incoming_call_skipped_stale_session", peer.id = %peer);
                    if absent {
                        connection.close(VarInt::from_u32(0), &[]);
                    }
                    return Ok(IncomingSlotDecision::StaleSession);
                }
                IncomingReservation::Busy(owner) => owner,
            };
            // A direct call with this same peer can only hold the slot from a session this
            // one replaced, since this session is here negotiating. That call is ending
            // with its session, so wait for it rather than answering the caller's
            // re-driven offer with Busy.
            if owner.state == CallSlotState::ActiveDirect && owner.direct_peer == Some(peer) {
                info!(event = "incoming_call_waiting_for_superseded_call", peer.id = %peer);
                _ = timeout(
                    SUPERSEDED_CALL_RELEASE_TIMEOUT,
                    call_slot.wait_for_release(owner),
                )
                .await;
                match directory.reserve_incoming(peer, session_id).await? {
                    IncomingReservation::Acquired(slot) => {
                        return Ok(IncomingSlotDecision::Acquired(slot));
                    }
                    IncomingReservation::Stale { .. } => {
                        info!(event = "incoming_call_skipped_stale_session", peer.id = %peer);
                        return Ok(IncomingSlotDecision::StaleSession);
                    }
                    IncomingReservation::Busy(_) => {}
                }
            }
            info!(event = "call_busy_sent_call_already_active");
            write_message(send, &ProtocolMessage::Busy).await?;
            Ok(IncomingSlotDecision::Busy)
        }
    }

    /// Handles one protocol message received while awaiting `HelloAck` on an outgoing call.
    async fn handle_outgoing_hello_response(
        &self,
        io: &mut SessionIo<'_>,
        args: &OutgoingCallArgs<'_>,
        call_state: &mut EarlyCallState,
        pending_slot: &mut Option<PendingDirectCallSlot>,
        message: ProtocolMessage,
        hello_deadline: Instant,
    ) -> Result<HelloResponse> {
        let is_in_room = args.room.is_some();
        match message {
            ProtocolMessage::HelloAck { audio_header } => {
                if !audio_header.is_valid() {
                    warn!(event = "invalid_audio_header_rejected");
                    write_message(io.send, &ProtocolMessage::Reject).await?;
                    return Ok(HelloResponse::EndedSilently);
                };

                // Our own dial is about to replace this session through the collision
                // tiebreaker. Starting the call here would end it with the session, so
                // hold the answer until the dial lands (the offer is then re-driven on
                // the replacement, where the callee's answer carries over) or fails.
                if !is_in_room
                    && self
                        .winning_dial_in_flight(io.directory, args.contact.peer_id)
                        .await
                {
                    let peer = args.contact.peer_id;
                    info!(event = "hello_ack_held_for_winning_dial", peer.id = %peer);
                    let hung_up = select! {
                        _ = self.wait_for_winning_dial(io.directory, peer) => false,
                        _ = io.state.stop_session.cancelled() => false,
                        _ = io.state.end_call_requested(&self.core_state.call_slot) => true,
                    };
                    let replaced = io.state.stop_session.is_cancelled()
                        || !io.directory.is_current(peer, io.state.id).await;
                    if replaced {
                        send_session_stopped_goodbye(io.send, io.state).await;
                        io.directory
                            .release_pending(peer, io.state.id, pending_slot)
                            .await?;
                        return Ok(HelloResponse::SessionStopped);
                    }
                    if hung_up {
                        _ = write_message(io.send, &ProtocolMessage::goodbye()).await;
                        return Ok(HelloResponse::EndedSilently);
                    }
                }

                call_state.remote_configuration = audio_header;
                match self
                    .perform_call_handshake_dispatch(
                        io,
                        pending_slot,
                        call_state.clone(),
                        args.room,
                    )
                    .await?
                {
                    HandshakeDispatch::Completed => {
                        io.keep_alive.reset();
                        Ok(HelloResponse::Completed)
                    }
                    HandshakeDispatch::SessionStopped => Ok(HelloResponse::SessionStopped),
                }
            }
            ProtocolMessage::Goodbye { reason } => {
                // A session-stopped goodbye means the peer's session was torn down
                // mid-negotiation; in a dial glare its replacement session is already
                // on its way and re-drives the call, so give it the same brief window
                // the transport-error path gets before treating this as terminal.
                // A replaced peer has already established its replacement dial, which
                // can take far longer than that window to finish on this side over a
                // relay, so the offer waits for it until its own deadline.
                let replacement_deadline = match reason {
                    GoodbyeReason::SessionReplaced => Some(hello_deadline),
                    GoodbyeReason::SessionStopped => {
                        Some(Instant::now() + PENDING_OUTGOING_REPLACEMENT_GRACE)
                    }
                    _ => None,
                };
                if let Some(deadline) = replacement_deadline {
                    let wait = select! {
                                            wait = self.wait_for_pending_outgoing_replacement(
                    io.directory, args.contact.peer_id,
                                                io.state.id,
                                                deadline,
                                            ) => wait,
                                            _ = io.state.end_call_requested(&self.core_state.call_slot) => {
                                                info!(event = "end_call_notified_waiting_replacement");
                                                return Ok(HelloResponse::EndedSilently);
                                            }
                                            _ = io.state.stop_session.cancelled() => {
                                                info!(event = "session_stopped_waiting_replacement");
                                                io.directory.release_pending(args.contact.peer_id,
                                                    io.state.id,
                                                    pending_slot,
                                                )
                                                .await?;
                                                return Ok(HelloResponse::SessionStopped);
                                            }
                                        };
                    match wait {
                        PendingOutgoingWait::Replaced => {
                            info!(event = "goodbye_superseded_by_replacement", peer.id = %args.contact.peer_id);
                            return Ok(HelloResponse::EndedSilently);
                        }
                        PendingOutgoingWait::CandidateRegistered => {
                            info!(event = "goodbye_preserved_for_candidate", peer.id = %args.contact.peer_id);
                            io.directory
                                .claim_terminal_resolution(args.contact.peer_id, io.state.id)
                                .await;
                            return Ok(HelloResponse::SessionStopped);
                        }
                        PendingOutgoingWait::Elapsed => {}
                    }
                }
                Ok(HelloResponse::EndedWith(peer_goodbye_reason_message(
                    &args.contact.nickname,
                    reason,
                )))
            }
            // Peer-level rejection ends only this room negotiation; other peers remain connected.
            ProtocolMessage::Reject | ProtocolMessage::Busy if is_in_room => {
                info!(event = "room_peer_rejected_or_busy_during_negotiation");
                Ok(HelloResponse::EndedSilently)
            }
            ProtocolMessage::Reject => {
                info!(event = "call_not_accepted");
                Ok(HelloResponse::EndedWith(peer_not_accepted_message(
                    &args.contact.nickname,
                )))
            }
            ProtocolMessage::Busy => {
                info!(event = "call_peer_busy");
                Ok(HelloResponse::EndedWith(peer_busy_message(
                    &args.contact.nickname,
                )))
            }
            ProtocolMessage::KeepAlive => Ok(HelloResponse::Continue),
            // Simultaneous dial: both sides sent Hello before receiving the other's. The lower peer-id
            // yields and accepts the incoming Hello as if it were the callee.
            ProtocolMessage::Hello { audio_header, .. } => {
                // We are the lower peer -> we lose the tiebreaker -> accept their Hello here
                // (mirrors negotiate_incoming_call's HelloAck path). Otherwise, we win and keep
                // waiting for their HelloAck.
                if self.core_state.runtime.peer_id().await < args.contact.peer_id {
                    info!(event = "simultaneous_dial_detected_yielding");
                    if !audio_header.is_valid() {
                        warn!(event = "invalid_audio_header_rejected");
                        write_message(io.send, &ProtocolMessage::Reject).await?;
                        Ok(HelloResponse::EndedSilently)
                    } else {
                        call_state.remote_configuration = audio_header;
                        write_message(
                            io.send,
                            &ProtocolMessage::HelloAck {
                                audio_header: call_state.local_configuration.clone(),
                            },
                        )
                        .await?;

                        match self
                            .perform_call_handshake_dispatch(
                                io,
                                pending_slot,
                                call_state.clone(),
                                args.room,
                            )
                            .await?
                        {
                            HandshakeDispatch::Completed => {
                                io.keep_alive.reset();
                                Ok(HelloResponse::Completed)
                            }
                            HandshakeDispatch::SessionStopped => Ok(HelloResponse::SessionStopped),
                        }
                    }
                } else {
                    info!(event = "simultaneous_dial_detected_winning");
                    Ok(HelloResponse::Continue)
                }
            }
            message if is_in_room => {
                warn!(event = "room_hello_ack_flow_unexpected_message", ?message);
                Ok(HelloResponse::EndedSilently)
            }
            message => {
                warn!(event = "hello_ack_flow_unexpected_message", ?message);
                Ok(HelloResponse::EndedWith(peer_unexpected_message(
                    &args.contact.nickname,
                )))
            }
        }
    }

    /// Negotiates an incoming call after `session_inner` has parsed and validated a peer `Hello`.
    ///
    /// Handles room vs direct routing, the accept prompt for direct calls, accept/reject/busy
    /// responses, and on success transitions into [`room_handshake`] or [`call_handshake`].
    ///
    /// Pre-condition: the peer `Hello` is already validated by the caller.
    /// Post-condition: on all returns except [`IncomingNegotiationOutcome::HandshakeComplete`],
    /// the global call slot is idle or in [`CallSlotState::RoomCall`].
    async fn negotiate_incoming_call(
        &self,
        io: &mut SessionIo<'_>,
        args: IncomingCallArgs<'_>,
    ) -> Result<IncomingNegotiationOutcome> {
        let peer = args.contact.peer_id;
        let call_slot = &self.core_state.call_slot;
        let mut pending_slot = None;
        let mut cancel_prompt = None;
        let mut accept_handle = None;
        let mut prompt_generation = None;
        let mut answer_transferred = false;

        // Honor cancellation before acquiring any pending direct-call slot
        if io.state.stop_session.is_cancelled() {
            info!(event = "incoming_call_cancelled_before_acquire");
            return Ok(IncomingNegotiationOutcome::SessionStopped);
        }

        match self
            .acquire_incoming_call_slot(
                io,
                peer,
                IncomingRoomDecision {
                    local: args.room,
                    peer_room_hash: args.peer_room_hash,
                },
            )
            .await?
        {
            IncomingSlotDecision::RoomMatch => {}
            IncomingSlotDecision::RejectedNotInRoom | IncomingSlotDecision::Busy => {
                return Ok(IncomingNegotiationOutcome::ContinueSession);
            }
            // `StaleSession` is terminal for the session task: this session is no longer the
            // current map entry for the peer (replaced by a collision winner or drained by
            // `reset_sessions`), so processing further messages on it is pointless and risks
            // acting on stale state. Unlike `Busy` — a transient state for a still-valid
            // session that may legitimately receive more traffic — a stale session exits
            // the session loop without writing a wire response. The dialer is informed via
            // connection teardown: if a fresh session exists for the peer it owns/closes
            // the relevant connection and serves the dialer on its own connection; if no
            // fresh session exists, `acquire_incoming_call_slot` already closed this
            // connection so the dialer sees a transport close instead of waiting the
            // full `HELLO_TIMEOUT` for a `HelloAck` that will never come.
            IncomingSlotDecision::StaleSession => {
                return Ok(IncomingNegotiationOutcome::SessionStopped);
            }
            IncomingSlotDecision::Acquired(slot) => {
                // An outbound collision winner may have displaced a prompt for this peer;
                // adopt it so the user's open prompt continues on this session. Validate
                // against the live slot snapshot: a matched generation carries no snapshot
                // on the slot guard even though the generation was preserved.
                let transferred = io
                    .directory
                    .prompts()
                    .take_valid(peer, self.core_state.call_slot.snapshot().ok());
                prompt_generation = slot.release_snapshot();
                pending_slot = Some(slot);
                if let Some(transfer) = transferred {
                    info!(event = "accept_prompt_transferred", peer.id = %peer);
                    let (handle, cancel) = transfer.into_prompt();
                    cancel_prompt = Some(cancel);
                    accept_handle = Some(handle);
                } else if io.directory.answers().take_matching(peer, args.offer_id) {
                    // The user already accepted this same offer on a session that a dial
                    // collision replaced; answer the caller's re-driven offer instead of
                    // prompting again.
                    info!(event = "accepted_answer_transferred", peer.id = %peer);
                    answer_transferred = true;
                } else {
                    // Only direct calls show an accept prompt; room calls auto-accept.
                    let cancel = Arc::new(Notify::new());
                    accept_handle = Some(self.callbacks.get_accept_handle(
                        &args.contact.id,
                        args.other_ringtone,
                        &cancel,
                    ));
                    cancel_prompt = Some(cancel);
                }
            }
        }

        let cancel_prompt_clone = cancel_prompt.clone();
        let mut prompt_guard = accept_handle.map(|handle| {
            AcceptPromptGuard::new(
                io.directory.prompts().clone(),
                self.core_state.call_slot.clone(),
                Arc::clone(io.state),
                peer,
                prompt_generation,
                handle,
                cancel_prompt_clone.clone().expect("prompt cancel missing"),
            )
        });
        let has_prompt = prompt_guard.is_some();
        let accept_future = async {
            if let Some(guard) = prompt_guard.as_mut() {
                select! {
                    accept_result = guard.handle_mut() => accept_result,
                    _ = io.state.start_call.notified() => {
                        // Local user pressed "accept" via start_call before the platform prompt resolved;
                        // cancel the prompt and proceed.
                        info!(event = "call_started_while_prompting");
                        if let Some(cancel) = cancel_prompt_clone {
                            cancel.notify_one();
                        }
                        Ok(true)
                    },
                }
            } else {
                Ok(true)
            }
        };

        select! {
                    _ = io.state.stop_session.cancelled() => {
                        info!(event = "session_stopped_during_accept_prompt");
                        // dropping `prompt_guard` parks the prompt for adoption when this session
                        // was displaced by an outbound collision winner, and cancels it otherwise.
                        // Park before telling the caller, whose offer is then re-driven on the
                        // replacement.
                        drop(prompt_guard);
                        abort_negotiation_session_stopped(
        io.directory,
                            peer,
                            io.state,
                            io.send,
                            &mut pending_slot,
                        )
                        .await?;
                        Ok(IncomingNegotiationOutcome::SessionStopped)
                    }
                    _ = io.state.end_call_requested(call_slot), if has_prompt => {
                        // The local user hung up on the ringing offer: decline it so the caller
                        // hears back at once and the pending slot is free when `end_call` returns.
                        info!(event = "accept_prompt_declined_by_end_call", peer.id = %peer);
                        if let Some(guard) = prompt_guard.as_mut() {
                            guard.disarm();
                        }
                        io.directory.release_pending(peer,
                            io.state.id,
                            &mut pending_slot,
                        )
                        .await?;
                        // A hang-up ends this offer even when our own dial replaced the session
                        // meanwhile; the release only matches this negotiation's generation.
                        if let Some(slot) = pending_slot.take() {
                            slot.release()?;
                        }
                        if let Some(cancel) = cancel_prompt.as_ref() {
                            cancel.notify_one();
                        }
                        write_message(io.send, &ProtocolMessage::Reject).await?;
                        Ok(IncomingNegotiationOutcome::ContinueSession)
                    }
                    _ = sleep(HELLO_TIMEOUT) => {
                        // An open offer cannot outlive the caller's own negotiation timeout;
                        // without this, a prompt whose caller died after a collision transfer
                        // would wait on user input forever.
                        info!(event = "accept_prompt_offer_expired", peer.id = %peer);
                        if let Some(cancel) = cancel_prompt.as_ref() {
                            cancel.notify_one();
                        }
                        if let Some(guard) = prompt_guard.as_mut() {
                            guard.disarm();
                        }
                        io.directory.release_pending(peer,
                            io.state.id,
                            &mut pending_slot,
                        )
                        .await?;
                        Ok(IncomingNegotiationOutcome::ContinueSession)
                    }
                    accept_result = accept_future => {
                        if let Some(guard) = prompt_guard.as_mut() {
                            guard.disarm();
                        }
                        let accepted = match accept_result {
                            Ok(accepted) => accepted,
                            Err(error) => {
                                // The platform prompt task died without answering. Give up the
                                // pending generation and decline before reporting the failure;
                                // nothing else owns it once this negotiation returns.
                                error!(event = "accept_prompt_task_failed", ?error);
                                io.directory.release_pending(peer,
                                    io.state.id,
                                    &mut pending_slot,
                                )
                                .await?;
                                if let Some(cancel) = cancel_prompt.as_ref() {
                                    cancel.notify_one();
                                }
                                _ = write_message(io.send, &ProtocolMessage::Reject).await;
                                return Err(error.into());
                            }
                        };
                        if !accepted {
                            if io.state.stop_session.is_cancelled() {
                                abort_negotiation_session_stopped(
        io.directory,
                                    peer,
                                    io.state,
                                    io.send,
                                    &mut pending_slot,
                                )
                                .await?;
                                return Ok(IncomingNegotiationOutcome::SessionStopped);
                            }
                            write_message(io.send, &ProtocolMessage::Reject).await?;
                            io.directory.release_pending(peer,
                                io.state.id,
                                &mut pending_slot,
                            )
                            .await?;
                            return Ok(IncomingNegotiationOutcome::ContinueSession);
                        }

                        // Keep the user's answer to this offer: if a dial collision replaces this
                        // session, the caller re-drives the same offer on the replacement, which
                        // applies this answer.
                        if prompt_guard.is_some() || answer_transferred {
                            io.directory.answers().record(peer, args.offer_id);
                        }

                        match self.setup_call(peer).await {
                            Ok(mut call_state) => {
                                call_state.remote_configuration = args.remote_audio_header;
                                // The accept prompt can span a session collision; answering on a
                                // replaced session strands the caller (its re-driven Hello lands on
                                // the replacement, which no longer owns this negotiation). Release
                                // without a goodbye: the stale session's connection teardown already
                                // informs the caller through its critical-error path, and an
                                // explicit session-stopped goodbye is re-driven as "superseded"
                                // forever while collisions keep replacing sessions.
                                if !io.directory.is_current(peer,
                                    io.state.id,
                                )
                                .await
                                {
                                    io.directory.release_pending(peer,
                                        io.state.id,
                                        &mut pending_slot,
                                    )
                                    .await?;
                                    return Ok(IncomingNegotiationOutcome::SessionStopped);
                                }
                                // Our own dial is about to replace this session through the
                                // collision tiebreaker. A HelloAck here would start the call on a
                                // session that ends with it, so hold it until the dial lands (the
                                // caller then re-drives the offer on the replacement, which applies
                                // the recorded answer) or fails.
                                if args.peer_room_hash.is_none() && self.winning_dial_in_flight(io.directory, peer).await
                                {
                                    info!(event = "hello_ack_held_for_winning_dial", peer.id = %peer);
                                    select! {
                                        _ = self.wait_for_winning_dial(io.directory, peer) => {}
                                        _ = io.state.stop_session.cancelled() => {}
                                    }
                                    if io.state.stop_session.is_cancelled()
                                        || !io.directory.is_current(peer,
                                            io.state.id,
                                        )
                                        .await
                                    {
                                        abort_negotiation_session_stopped(
        io.directory,
                                            peer,
                                            io.state,
                                            io.send,
                                            &mut pending_slot,
                                        )
                                        .await?;
                                        return Ok(IncomingNegotiationOutcome::SessionStopped);
                                    }
                                }
                                write_message(
                                    io.send,
                                    &ProtocolMessage::HelloAck {
                                        audio_header: call_state.local_configuration.clone(),
                                    },
                                )
                                .await?;

                                match self
                                    .perform_call_handshake_dispatch(
                                        io,
                                        &mut pending_slot,
                                        call_state,
                                        args.room,
                                    )
                                    .await?
                                {
                                    HandshakeDispatch::Completed => {
                                        io.keep_alive.reset();
                                        Ok(IncomingNegotiationOutcome::HandshakeComplete)
                                    }
                                    HandshakeDispatch::SessionStopped => {
                                        Ok(IncomingNegotiationOutcome::SessionStopped)
                                    }
                                }
                            }
                            Err(error) => {
                                error!(event = "setup_call_failed", ?error);
                                let message = CallEndMessage::from_error(&error);
                                // Release local ownership before the best-effort peer notification.
                                // A closed control stream must not leave the direct-call slot pending.
                                io.directory.release_pending(peer,
                                    io.state.id,
                                    &mut pending_slot,
                                )
                                .await?;
                                self.callbacks
                                    .call_state(CallState::CallEnded(message.into_string(), false))
                                    .await;
                                _ = write_message(
                                    io.send,
                                    &ProtocolMessage::Goodbye {
                                        reason: GoodbyeReason::AudioDeviceError,
                                    },
                                )
                                .await;
                                Err(error)
                            }
                        }
                    }
                    result = read_session_message(&mut io.buffered_message, io.recv) => {
                        // The caller's session was replaced by its own collision winner, which
                        // re-drives this call on the replacement. Keep the prompt and its pending
                        // generation parked for that session instead of treating it as a hang-up.
                        if matches!(
                            result,
                            Ok(ProtocolMessage::Goodbye {
                                reason: GoodbyeReason::SessionStopped | GoodbyeReason::SessionReplaced
                            })
                        ) && pending_slot.is_some()
                            && let Some(guard) = prompt_guard.as_mut()
                        {
                            info!(event = "accept_prompt_parked_for_caller_replacement", peer.id = %peer);
                            guard.park_for_replacement();
                            // Returning without `release_pending` leaves the pending generation to the
                            // parked prompt.
                            return Ok(IncomingNegotiationOutcome::ContinueSession);
                        }
                        // Receiving any message during the accept prompt means the caller hung up (Goodbye)
                        // or sent something out-of-protocol; abort negotiation but keep the session alive.
                        io.directory.release_pending(peer,
                            io.state.id,
                            &mut pending_slot,
                        )
                        .await?;
                        // A plain goodbye is the caller hanging up on this offer. When our own dial
                        // replaced this session meanwhile, `release_pending` keeps the generation for
                        // the replacement, but no re-drive is coming: drop the prompt instead of
                        // parking it, and release the generation (a newer call keeps its slot, as
                        // the release only matches this negotiation's snapshot).
                        if matches!(
                            result,
                            Ok(ProtocolMessage::Goodbye {
                                reason: GoodbyeReason::None
                            })
                        ) {
                            if let Some(guard) = prompt_guard.as_mut() {
                                guard.disarm();
                            }
                            if let Some(slot) = pending_slot.take() {
                                slot.release()?;
                            }
                        }
                        if let Some(cancel) = cancel_prompt {
                            cancel.notify_one();
                        }
                        let message = result?;
                        warn!(event = "accept_prompt_interrupted_by_message", ?message);
                        Ok(IncomingNegotiationOutcome::ContinueSession)
                    }
                }
    }

    /// Negotiates an outgoing call when the local user starts a call via [`SessionState::start_call`].
    ///
    /// Sends `Hello`, awaits `HelloAck` under a (possibly ringtone-extended) timeout, and resolves
    /// simultaneous-dial collisions using the peer-id tiebreaker in [`should_keep_new_session`].
    async fn negotiate_outgoing_call(
        &self,
        io: &mut SessionIo<'_>,
        args: OutgoingCallArgs<'_>,
    ) -> Result<OutgoingNegotiationOutcome> {
        let peer = args.contact.peer_id;
        let call_slot = &self.core_state.call_slot;
        let is_in_room = args.room.is_some();
        let mut pending_slot = None;

        // Honor cancellation before acquiring any pending direct-call slot
        if io.state.stop_session.is_cancelled() {
            info!(event = "outgoing_call_cancelled_before_acquire");
            return Ok(OutgoingNegotiationOutcome::SessionStopped);
        } else if is_in_room {
            if call_slot.current() != CallSlotState::RoomCall {
                warn!(event = "outgoing_room_call_without_room_slot");
                return Ok(OutgoingNegotiationOutcome::CallEnded);
            }
        } else {
            match io
                .directory
                .reserve_outgoing(peer, io.state.id, io.state.stop_session.clone())
                .await?
            {
                OutgoingSlotDecision::SessionStopped => {
                    info!(event = "outgoing_call_cancelled_before_acquire");
                    return Ok(OutgoingNegotiationOutcome::SessionStopped);
                }
                OutgoingSlotDecision::StaleSession => {
                    // `start_call` notified this session just before a collision replaced
                    // it. The replacement re-arms the pending outgoing call and connects it,
                    // so reporting "already active" from here would contradict that call.
                    let snapshot = call_slot.snapshot()?;
                    if snapshot.state == CallSlotState::PendingOutgoing
                        && snapshot.direct_peer == Some(peer)
                        && io.directory.relation(peer, io.state.id).await
                            == SessionRelation::Replaced
                    {
                        info!(event = "outgoing_call_left_to_replacement", peer.id = %peer);
                        return Ok(OutgoingNegotiationOutcome::CallEnded);
                    }
                    info!(event = "outgoing_call_skipped_stale_session", peer.id = %peer);
                    let message = CallEndMessage::from_text(CALL_END_ALREADY_ACTIVE);
                    self.callbacks
                        .call_state(CallState::CallEnded(message.into_string(), true))
                        .await;
                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                }
                OutgoingSlotDecision::Acquired(slot) => pending_slot = Some(slot),
                OutgoingSlotDecision::Busy => {
                    warn!(event = "call_slot_busy_outgoing", peer.id = %peer);
                    let message = CallEndMessage::from_text(CALL_END_ALREADY_ACTIVE);
                    self.callbacks
                        .call_state(CallState::CallEnded(message.into_string(), true))
                        .await;
                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                }
            }
        }

        let other_ringtone = self.core_state.audio.load_ringtone().await;
        let offer_id = io.directory.offers().offer_for(
            pending_slot
                .as_ref()
                .and_then(|slot| slot.release_snapshot())
                .map(|snapshot| snapshot.generation),
        );
        // a new offer supersedes any earlier one we withdrew from this peer
        io.directory.withdrawn().clear(peer);
        let mut call_state = match self.setup_call(peer).await {
            Ok(state) => state,
            Err(error) => {
                let message = CallEndMessage::from_error(&error);
                self.callbacks
                    .call_state(CallState::CallEnded(message.into_string(), false))
                    .await;
                io.directory
                    .release_pending(peer, io.state.id, &mut pending_slot)
                    .await?;
                return Err(error);
            }
        };
        // Extend the timeout when we're sending a custom ringtone so the callee's device has time
        // to download and play it before deciding.
        let hello_timeout = HELLO_TIMEOUT
            + if other_ringtone.is_some() {
                Duration::from_secs(10)
            } else {
                Default::default()
            };
        write_message(
            io.send,
            &ProtocolMessage::Hello {
                ringtone: other_ringtone,
                audio_header: call_state.local_configuration.clone(),
                room_hash: args.room.map(|room| room.hash),
                offer_id,
            },
        )
        .await?;
        info!(event = "outgoing_negotiation_waiting_hello_ack", peer.id = %peer);
        // Fix the deadline once: messages that keep the negotiation going (KeepAlive in
        // particular, sent on the same period as HELLO_TIMEOUT) must not restart it.
        let hello_deadline = Instant::now() + hello_timeout;

        // Set when a Goodbye arrives mid-negotiation: a room teardown goodbye from the
        // previous generation can cross with a fresh join (end_call followed by an
        // immediate rejoin), so goodbyes no longer terminate the negotiation outright.
        // The peer's affirmative response (HelloAck/Hello) gets until this deadline to
        // arrive; only an elapsed deadline ends the negotiation silently.
        let mut room_goodbye_grace_deadline: Option<Instant> = None;

        loop {
            select! {
                _ = io.state.stop_session.cancelled() => {
                    info!(event = "session_stopped_waiting_hello_ack");
                    // Send the same replacement goodbye as the end_call branch so the callee
                    // keeps its prompt.
                    if io.state.was_replaced_by_outbound() {
                        send_session_stopped_goodbye(io.send, io.state).await;
                    }
                    io.directory.release_pending(peer,
                        io.state.id,
                        &mut pending_slot,
                    )
                    .await?;
                    return Ok(OutgoingNegotiationOutcome::SessionStopped);
                }
                _ = async {
                    match room_goodbye_grace_deadline {
                        Some(deadline) => sleep_until(deadline).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    // No affirmative response followed the goodbye(s): the peer is
                    // genuinely absent from this room, so end the leg silently exactly
                    // as an immediate goodbye did before.
                    info!(event = "room_goodbye_grace_elapsed", peer.id = %peer);
                    io.directory.release_pending(peer,
                        io.state.id,
                        &mut pending_slot,
                    )
                    .await?;
                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                }
                _ = io.state.end_call_requested(call_slot) => {
                    info!(event = "end_call_notified_waiting_hello_ack");
                    // When our own collision winner replaced this session, tell the callee
                    // so it keeps its prompt for the call re-driven on the replacement.
                    if io.state.was_replaced_by_outbound() {
                        send_session_stopped_goodbye(io.send, io.state).await;
                    } else {
                        write_message(io.send, &ProtocolMessage::goodbye()).await?;
                    }
                    io.directory.release_pending(peer,
                        io.state.id,
                        &mut pending_slot,
                    )
                    .await?;
                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                }
                result = timeout(
                    hello_deadline.saturating_duration_since(Instant::now()),
                    read_session_message(&mut io.buffered_message, io.recv),
                ) => {
                    match result {
                        Err(_elapsed) => {
                            warn!(
                                event = "hello_ack_timeout",
                                hello_timeout_ms = hello_timeout.as_millis() as u64,
                                peer.id = %args.contact.peer_id
                            );
                            io.directory.release_pending(peer,
                                io.state.id,
                                &mut pending_slot,
                            )
                            .await?;
                            if !is_in_room {
                                let message = CallEndMessage::from_text(peer_no_response_message(
                                    &args.contact.nickname,
                                ));
                                self.callbacks
                                    .call_state(CallState::CallEnded(message.into_string(), true))
                                    .await;
                            }
                            return Ok(OutgoingNegotiationOutcome::CallEnded);
                        }
                        Ok(Err(error)) => {
                            // critical transport errors terminalize through the
                            // session-error path, which emits CallEnded for a still-pending
                            // call (or skips it when a collision replacement has
                            // installed); releasing here would race ahead of both
                            if !error.is_session_critical() {
                                io.directory.release_pending(peer,
                                    io.state.id,
                                    &mut pending_slot,
                                )
                                .await?;
                            }
                            return Err(error);
                        }
                        Ok(Ok(message)) => {
                            // In a double hang-up the peer's goodbye for the previous call
                            // crosses ours and can land here, ahead of the peer's answer to
                            // this Hello. A callee never answers a direct Hello with a plain
                            // goodbye, and a dialing peer withdraws its own offer only after
                            // its Hello, so a plain goodbye that comes first is that stale one.
                            let crossing_goodbye = io.state.observe_peer_message(&message);
                            if crossing_goodbye
                                && !is_in_room
                                && matches!(
                                    message,
                                    ProtocolMessage::Goodbye {
                                        reason: GoodbyeReason::None
                                    }
                                )
                            {
                                info!(event = "stale_call_goodbye_ignored", peer.id = %peer);
                                continue;
                            }
                            // Intercept room goodbyes before the handler: one may be a stale
                            // teardown goodbye from the previous room generation, so the
                            // negotiation waits out the grace deadline for an affirmative
                            // response instead of ending on the first goodbye.
                            if is_in_room
                                && matches!(message, ProtocolMessage::Goodbye { .. })
                            {
                                if room_goodbye_grace_deadline.is_none() {
                                    info!(event = "room_goodbye_during_negotiation_grace", peer.id = %peer);
                                    room_goodbye_grace_deadline = Some(
                                        Instant::now() + ROOM_GOODBYE_NEGOTIATION_GRACE,
                                    );
                                } else {
                                    info!(event = "room_goodbye_during_grace_window", peer.id = %peer);
                                }
                                continue;
                            }
                            match self
                                .handle_outgoing_hello_response(
                                    io,
                                    &args,
                                    &mut call_state,
                                    &mut pending_slot,
                                    message,
                                    hello_deadline,
                                )
                                .await?
                            {
                                HelloResponse::Completed => {
                                    return Ok(OutgoingNegotiationOutcome::HandshakeComplete);
                                }
                                HelloResponse::SessionStopped => {
                                    return Ok(OutgoingNegotiationOutcome::SessionStopped);
                                }
                                HelloResponse::EndedWith(message) => {
                                    io.directory.release_pending(peer,
                                        io.state.id,
                                        &mut pending_slot,
                                    )
                                    .await?;
                                    self.callbacks
                                        .call_state(CallState::CallEnded(message, true))
                                        .await;
                                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                                }
                                HelloResponse::EndedSilently => {
                                    io.directory.release_pending(peer,
                                        io.state.id,
                                        &mut pending_slot,
                                    )
                                    .await?;
                                    return Ok(OutgoingNegotiationOutcome::CallEnded);
                                }
                                HelloResponse::Continue => continue,
                            }
                        }
                    }
                }
            }
        }
    }

    /// The inner logic of a session that may execute many times
    /// Returns true if the session should continue
    #[instrument(
        name = "session.iter",
        skip_all,
        fields(peer.id = %contact.peer_id, room.hash = field::Empty, room.generation = field::Empty)
    )]
    async fn session_inner(&self, contact: &Contact, io: &mut SessionIo<'_>) -> Result<bool> {
        info!(event = "session_waiting_for_event");

        select! {
            _ = io.state.stop_session.cancelled() => {
                info!(event = "session_stopped");
                Ok(false)
            },
            result = read_session_message(&mut io.buffered_message, io.recv) => {
                info!(event = "session_message_received", ?result);
                let mut other_ringtone = None;
                let remote_audio_header;
                let peer_room_hash;
                let offer_id;
                let message = result?;
                io.state.observe_peer_message(&message);

                match message {
                    ProtocolMessage::Hello { ringtone, audio_header, room_hash, offer_id: offered } => {
                        if !audio_header.is_valid() {
                            warn!(event = "invalid_audio_header_rejected");
                            write_message(io.send, &ProtocolMessage::Reject).await?;
                            return Ok(false);
                        }
                        if !ringtone_is_within_limit(&ringtone) {
                            warn!(
                                event = "oversized_ringtone_rejected",
                                size = ringtone.as_ref().map_or(0, Vec::len),
                                limit = MAX_RINGTONE_LENGTH
                            );
                            write_message(io.send, &ProtocolMessage::Reject).await?;
                            return Ok(false);
                        }

                        remote_audio_header = audio_header;
                        peer_room_hash = room_hash;
                        offer_id = offered;
                        if self.core_state.audio.play_custom_ringtones.load(Relaxed) {
                            other_ringtone = ringtone;
                        }
                    },
                    ProtocolMessage::KeepAlive => return Ok(true),
                    // A goodbye outside any negotiation withdraws an offer whose hang-up
                    // was sent after a collision replaced the session carrying it.
                    ProtocolMessage::Goodbye { .. }
                        if io.directory
                            .prompts()
                            .withdraw(contact.peer_id, &self.core_state.call_slot) =>
                    {
                        info!(event = "parked_accept_transfer_withdrawn", peer.id = %contact.peer_id);
                        return Ok(true);
                    }
                    message => {
                        warn!(event = "session_message_unexpected", ?message);
                        return Ok(true);
                    }
                }

                let room = if peer_room_hash.is_some() {
                    self.rooms.incoming_for(&contact.peer_id).await?
                } else {
                    None
                };
                if let Some(room) = room {
                    Span::current().record("room.hash", room.hash);
                    Span::current().record("room.generation", room.generation);
                }
                let outcome = self
                    .negotiate_incoming_call(
                        io,
                        IncomingCallArgs {
                            contact,
                            remote_audio_header,
                            peer_room_hash,
                            other_ringtone,
                            room,
                            offer_id,
                        },
                    )
                    .await?;
                Ok(outcome.to_outcome())
            }
            _ = io.state.start_call.notified() => {
                let room = self.rooms.active_for(&contact.peer_id).await;
                if let Some(room) = room {
                    Span::current().record("room.hash", room.hash);
                    Span::current().record("room.generation", room.generation);
                }
                let outcome = self
                    .negotiate_outgoing_call(
                        io,
                        OutgoingCallArgs {
                            contact,
                            room,
                        },
                    )
                    .await?;
                Ok(outcome.to_outcome())
            }
            _ = io.state.reconcile_room_call.notified() => {
                let Some(expected_generation) = io.state.take_room_reconcile_generation() else {
                    debug!(event = "room_reconcile_call_discarded_missing_generation");
                    return Ok(true);
                };
                let Some(room) = self.rooms.active_for(&contact.peer_id).await
                    .filter(|room| room.generation == expected_generation)
                else {
                    debug!(event = "room_reconcile_call_discarded_stale_generation",
                        expected_room_generation = expected_generation);
                    return Ok(true);
                };
                Span::current().record("room.hash", room.hash);
                Span::current().record("room.generation", room.generation);
                let outcome = self
                    .negotiate_outgoing_call(
                        io,
                        OutgoingCallArgs {
                            contact,
                            room: Some(room),
                        },
                    )
                    .await?;
                Ok(outcome.to_outcome())
            }
            _ = io.keep_alive.tick() => {
                debug!(event = "session_keep_alive_sent");
                write_message(io.send, &ProtocolMessage::KeepAlive).await?;
                Ok(true)
            },
        }
    }

    /// Gets everything ready for the call
    #[instrument(
        name = "call.handshake",
        skip_all,
        fields(peer.id = %call_state.peer, call.kind = "direct")
    )]
    async fn call_handshake(
        &self,
        io: &mut SessionIo<'_>,
        call_state: EarlyCallState,
    ) -> Result<()> {
        let send = &mut *io.send;
        let recv = &mut *io.recv;
        let connection = io.connection;
        let message_receiver = &mut io.message_channel.1;
        let state = io.state;
        let directory = io.directory;
        // stop_io must always cancel, even when the call fails
        let stop_io = CancellationToken::new();
        let call_slot = &self.core_state.call_slot;
        let Some(expected_active) = call_slot.activate_direct_call(call_state.peer)? else {
            if state.stop_session.is_cancelled() {
                info!(
                    event = "call_handshake_slot_released_session_stopped",
                    peer.id = %call_state.peer
                );
                write_message(
                    send,
                    &ProtocolMessage::Goodbye {
                        reason: GoodbyeReason::SessionStopped,
                    },
                )
                .await?;
                return Err(ErrorKind::SessionStopped.into());
            }
            error!(
                event = "call_handshake_slot_transition_failed",
                peer.id = %call_state.peer
            );
            // Release only if this session is still the current map entry for the peer;
            // a collision-loser cleanup must not clobber the replacement session's slot.
            directory
                .release_pending_if_current(call_state.peer, state.id)
                .await?;
            return Err(ErrorKind::CallAlreadyActive.into());
        };
        // show the overlay
        self.overlay.show();

        let result = self
            .call(
                &stop_io,
                call_state,
                &state.end_call,
                Some(OptionalCallArgs {
                    owner: expected_active,
                    connection,
                    control_send: send,
                    control_recv: recv,
                    message_receiver,
                    state,
                    directory,
                }),
            )
            .await;

        info!(event = "call_handshake_ended");
        // ensure that all background i/o threads are stopped
        stop_io.cancel();
        // the call has ended; release only against the snapshot captured before `call()` ran.
        let slot_released = call_slot.release_if_match(expected_active)?;
        if slot_released {
            // hide the overlay
            self.overlay.hide();
        }
        // Terminal `CallEnded` delivery happens AFTER authoritative teardown: by
        // this point I/O is joined and the call slot has been released (when this
        // session still owns it), so a stalled Dart callback cannot wedge backend
        // ownership. The session-stopped path stays silent (handled upstream as
        // `HandshakeDispatch::SessionStopped`); every other error path emits the
        // user-facing copy here.
        let terminal_payload = match result.as_ref() {
            Ok(Some((message, remote))) => Some((message.clone(), *remote)),
            Ok(None) => None,
            Err(error) if !error.is_session_stopped() => {
                let message = CallEndMessage::from_error(error);
                Some((message.into_string(), false))
            }
            Err(_) => None,
        };
        if let Some((message, remote)) = terminal_payload {
            self.callbacks
                .call_state(CallState::CallEnded(message, remote))
                .await;
        }
        // send a goodbye message on errors and notify the frontend so the caller
        // exits the connecting state. Session-stopped is intentionally silent
        // (handled as `HandshakeDispatch::SessionStopped` upstream).
        if let Err(error) = result.as_ref() {
            warn!(event = "call_handshake_sending_error_goodbye", ?error);
            let message = ProtocolMessage::error_goodbye(error);
            write_message(send, &message).await?;
        }

        result.map(|_| ())
    }

    /// Normal call & self-test logic
    #[instrument(
        name = "call.run",
        skip_all,
        fields(
            peer.id = %call_state.peer,
            codec.enabled = call_state.codec_config().0,
            sample_rate = call_state.remote_configuration.sample_rate
        )
    )]
    pub(crate) async fn call(
        &self,
        stop_io: &CancellationToken,
        call_state: EarlyCallState,
        end_call: &Arc<Notify>,
        optional: Option<OptionalCallArgs<'_>>,
    ) -> Result<Option<(String, bool)>> {
        // on ios the audio session must be configured
        #[cfg(target_os = "ios")]
        configure_audio_session();

        // shared statistics values
        let statistics_state = StatisticsCollectorState::new(optional.as_ref().map(|o| o.state));
        // reference for use in networking tasks
        let loss = statistics_state.loss.clone();

        // the two clients agree on these codec options
        let codec_config = call_state.codec_config();

        let (stream_error_sender, mut stream_error_receiver) = unbounded_channel();

        // Setup input (stream is managed internally)
        let mut input_helper = self
            .devices
            .setup_input(
                codec_config,
                &statistics_state,
                end_call,
                stream_error_sender.clone(),
            )
            .await?;

        // Setup output (stream is managed internally)
        let mut output_helper = self
            .devices
            .setup_output(
                call_state.peer,
                call_state.remote_configuration.sample_rate as f64,
                codec_config.0,
                &statistics_state,
                end_call.clone(),
                stream_error_sender,
            )
            .await?;

        let statistics_handle = spawn_task(statistics_collector(
            statistics_state,
            self.callbacks.statistics_callback(),
            stop_io.clone(),
            self.core_state.audio.efficiency_mode.load(Relaxed),
            self.core_state.audio.statistics_paused.clone(),
        ));

        let call_result = if let Some(o) = optional {
            let input_handle = spawn_task(audio_input(
                input_helper.receiver(),
                ConstConnection::new(
                    o.connection.clone(),
                    self.core_state.audio.audio_sequence.clone(),
                ),
                stop_io.clone(),
            ));

            let output_handle = spawn_task(audio_output(
                output_helper.sender(),
                o.connection.clone(),
                stop_io.clone(),
                loss,
                call_state.remote_configuration.sample_rate,
            ));

            let video_state = Arc::clone(o.state);
            let controller_future =
                self.call_controller(o, call_state.peer, &mut stream_error_receiver);

            info!(event = "call_controller_starting");

            let call_ended = match controller_future.await {
                Ok(CallControllerOutcome::Notify { message, remote }) => {
                    info!(event = "call_controller_result", remote, message = %message);
                    Some((message, remote))
                }
                Err(error) => {
                    error!(event = "call_controller_error", error = %error);
                    let message = CallEndMessage::from_error(&error);
                    Some((message.into_string(), false))
                }
                _ => None,
            };

            video_state
                .video
                .stop_all(VideoTerminalReason::Teardown)
                .await;

            info!(event = "call_controller_done_notifying_stop_io");
            stop_io.cancel();

            match input_handle.await {
                Ok(Ok(())) => info!(event = "audio_input_joined"),
                Ok(Err(error)) => {
                    error!(event = "audio_input_failed", error = %error);
                }
                Err(error) => {
                    error!(event = "audio_input_join_failed", error = %error);
                }
            }

            match output_handle.await {
                Ok(Ok(())) => info!(event = "audio_output_joined"),
                Ok(Err(error)) => {
                    error!(event = "audio_output_failed", error = %error);
                }
                Err(error) => {
                    error!(event = "audio_output_join_failed", error = %error);
                }
            }

            info!(event = "call_controller_returned");
            Ok(call_ended)
        } else {
            let result = loopback(
                input_helper.receiver(),
                output_helper.sender(),
                stop_io,
                end_call,
                &mut stream_error_receiver,
            )
            .await;
            stop_io.cancel();
            result.map(|_| None)
        };

        debug!(event = "call_teardown_start");
        // on ios the audio session must be deactivated
        #[cfg(target_os = "ios")]
        deactivate_audio_session();
        // cleanup web input on WASM
        #[cfg(target_family = "wasm")]
        {
            self.devices.clear_web_input().await;
        }
        // join background tasks
        statistics_handle.await?;
        // dropping input and output handles cleans up resources
        debug!(event = "call_teardown_done");
        call_result
    }

    /// Controller for normal calls
    #[instrument(name = "call.controller", skip_all)]
    async fn call_controller(
        &self,
        o: OptionalCallArgs<'_>,
        peer: PublicKey,
        stream_errors: &mut UnboundedReceiver<AudioStreamError>,
    ) -> Result<CallControllerOutcome> {
        let identity = self.core_state.runtime.peer_id().await;
        let mut stream_errors_open = true;
        // Chat left in the session channel by an earlier call (sent just before it
        // ended) belongs to that call. Discard it before `CallVideo::new` opens this
        // call's registration, which is what admits new chat from `send_chat`.
        while o.message_receiver.try_recv().is_ok() {}
        let mut video = CallVideo::new(
            o.state,
            &self.core_state.screenshare_config,
            o.connection,
            o.owner,
        )
        .await;

        CONNECTED.store(true, Relaxed);
        // Race Connected delivery against the two authoritative teardown signals
        // so a parked frontend observation cannot keep the controller (and thus
        // `TelepathyHandle::end_call`) blocked indefinitely. If teardown wins,
        // emit the same best-effort goodbye the in-loop `end_call` branch does
        // and proceed to release the slot: a local hang-up ends silently, a
        // session teardown reports the end of the call.
        let call_slot = &self.core_state.call_slot;
        let connected_delivered = deliver_callback_against_teardown_with(
            o.state.end_call_requested(call_slot),
            &[&o.state.stop_session],
            self.callbacks.call_state(CallState::Connected),
        )
        .await;
        if !connected_delivered {
            info!(
                event = "call_controller_teardown_during_connected",
                peer.id = %peer
            );
            _ = write_message(o.control_send, &ProtocolMessage::goodbye()).await;
            o.state.expect_crossing_goodbye();
            return Ok(session_teardown_outcome(o.directory, peer, o.state).await);
        }

        loop {
            select! {
                biased;

                error = stream_errors.recv(), if stream_errors_open => {
                    if let Some(error) = error {
                        let message = CallEndMessage::from_stream_error(&error).into_string();
                        _ = write_message(
                            o.control_send,
                            &ProtocolMessage::Goodbye {
                                reason: error.remote_reason(),
                            },
                        )
                        .await;
                        o.state.expect_crossing_goodbye();
                        break Ok(CallControllerOutcome::Notify { message, remote: false });
                    }
                    stream_errors_open = false;
                }
                // ends the call
                _ = o.state.end_call_requested(call_slot) => {
                    write_message(o.control_send, &ProtocolMessage::goodbye()).await?;
                    o.state.expect_crossing_goodbye();
                    break Ok(CallControllerOutcome::Silent);
                },
                _ = o.state.stop_session.cancelled() => {
                    // The backend tore the session down under the call (`stop_session`,
                    // identity switch, manager restart or shutdown); the frontend did not
                    // ask for this, so it must still learn that the call is over.
                    info!(event = "call_controller_session_stopped", peer.id = %peer);
                    _ = write_message(o.control_send, &ProtocolMessage::goodbye()).await;
                    break Ok(session_teardown_outcome(o.directory, peer, o.state).await);
                }
                action = video.next_action() => {
                    if self.core_state.call_slot.snapshot()? == o.owner {
                        video.apply(action, peer, o.control_send).await?;
                    }
                }
                // receives and handles messages from the callee
                result = read_message(o.control_recv) => {
                    let message: ProtocolMessage = result?;

                    match message {
                        ProtocolMessage::Goodbye { reason } => {
                            debug!(event = "call_goodbye_received", ?reason);
                            let message = CallEndMessage::from_goodbye_reason(reason).into_string();
                            break Ok(CallControllerOutcome::Notify {
                                message,
                                remote: true,
                            });
                        },
                        ProtocolMessage::Chat { text, attachments } => {
                            self.callbacks.message_received(ChatMessage {
                                text,
                                receiver: identity,
                                timestamp: Local::now(),
                                attachments,
                            }).await;
                        }
                        ProtocolMessage::Video { envelope } => {
                            if let Some(reply) = video.receive(&envelope).await {
                                write_message(o.control_send, &ProtocolMessage::video(reply)).await?;
                            }
                        }
                        _ => error!(event = "call_controller_unexpected_message", ?message),
                    }
                },
                // sends messages to the callee
                result = o.message_receiver.recv() => {
                    if let Some(message) = result {
                        write_message(o.control_send, &message).await?;
                    } else {
                        // if the channel closes, the call has ended
                        info!(event = "call_message_channel_closed");
                        break Ok(CallControllerOutcome::Notify {
                            message: String::new(),
                            remote: true,
                        });
                    }
                },
            }
        }
    }

    /// Manages connection with one room peer
    #[instrument(
        name = "room.handshake",
        skip_all,
        fields(peer.id = %call_state.peer, call.kind = "room")
    )]
    async fn room_handshake(
        &self,
        send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
        recv: &mut FramedRead<RecvStream, LengthDelimitedCodec>,
        connection: &Connection,
        call_state: EarlyCallState,
        session: &Arc<SessionState>,
        expected_room: RoomIdentity,
    ) -> Result<()> {
        let peer_id = call_state.peer;
        let connection_id = connection.stable_id();
        let Some((sender, cancel)) = self
            .rooms
            .await_handshake(&session.stop_session, &peer_id, expected_room)
            .await?
        else {
            self.abandon_room_handshake(send, session, &peer_id).await;
            return Ok(());
        };
        let (terminal_sender, mut terminal_receiver) = unbounded_channel();
        let (admission_sender, admission_receiver) = oneshot::channel();
        let mut terminal_controls_open = true;

        let join_sent = select! {
            biased;
            _ = session.stop_session.cancelled() => false,
            _ = cancel.cancelled() => false,
            result = sender.send(RoomMessage::Join {
                connection: connection.clone(),
                state: call_state,
                session_id: session.id,
                terminal_sender,
                admission_sender,
            }) => result.is_ok(),
        };
        if !join_sent {
            self.abandon_room_handshake(send, session, &peer_id).await;
            return Ok(());
        }

        let admitted = select! {
            biased;
            _ = session.stop_session.cancelled() => false,
            _ = cancel.cancelled() => false,
            result = admission_receiver => matches!(result, Ok(RoomJoinAdmission::Admitted)),
        };
        if !admitted {
            self.abandon_room_handshake(send, session, &peer_id).await;
            return Ok(());
        }
        session.complete_room_replacement().await;
        if self.rooms.active_for(&peer_id).await != Some(expected_room) {
            self.abandon_room_handshake(send, session, &peer_id).await;
            return Ok(());
        }
        let room_generation = expected_room.generation;
        session.admit_to_room(room_generation);

        loop {
            select! {
                biased;

                control = terminal_receiver.recv(), if terminal_controls_open => {
                    match control {
                        Some(RoomControl::Goodbye(reason)) => {
                            info!(event = "room_control_goodbye_sending", peer.id = %peer_id, ?reason);
                            _ = write_message(send, &ProtocolMessage::Goodbye { reason }).await;
                            break;
                        }
                        None => {
                            terminal_controls_open = false;
                        }
                    }
                }
                _ = session.stop_session.cancelled() => {
                    info!(event = "room_session_stopped_sending_goodbye", peer.id = %peer_id);
                    _ = write_message(send, &ProtocolMessage::goodbye()).await;
                    break
                }
                _ = cancel.cancelled() => {
                    // try to say goodbye
                    info!(event = "room_cancelled_sending_goodbye", peer.id = %peer_id);
                    _ = write_message(send, &ProtocolMessage::goodbye()).await;
                    break
                }
                result = read_message(recv) => {
                    match result {
                        Ok(ProtocolMessage::Goodbye { reason }) => {
                            info!(event = "room_goodbye_received", peer.id = %peer_id, ?reason);
                            break;
                        }
                        Ok(ProtocolMessage::Chat { .. }) => {
                            // TODO handle chat messages
                        }
                        Err(error) => {
                            warn!(event = "room_transport_error", peer.id = %peer_id, ?error);
                            break;
                        }
                        Ok(other) => {
                            warn!(event = "room_handshake_unexpected_message", peer.id = %peer_id, ?other);
                        }
                    }
                }
            }
        }

        // Discard the start_call permit before releasing the room slot, so it
        // cannot start a direct call against the former room peer.
        discard_stale_room_start_call(session, &peer_id).await;
        // Discard any `reconcile_room_call` permit latched on this session
        // during the handshake. Without this drain, `session_inner` re-launches
        // `negotiate_outgoing_call` against a peer that has already moved on,
        // deadlocking both sessions in a hello_ack_timeout loop. Clearing the
        // generation only on an actual drain avoids dropping a fresh reconcile
        // that races between the two calls.
        if timeout(Duration::ZERO, session.reconcile_room_call.notified())
            .await
            .is_ok()
        {
            debug!(
                event = "room_handshake_discarded_stale_reconcile",
                peer.id = %peer_id
            );
            session.take_room_reconcile_generation();
        }
        session.leave_room(room_generation);
        self.rooms.request_reconcile();

        // sender may already be closed at this point
        _ = sender
            .send(RoomMessage::Leave {
                peer: peer_id,
                connection_id,
            })
            .await;
        Ok(())
    }

    /// Ends a room handshake that never reached the admitted control loop.
    ///
    /// Room notifications carry their generation. Also drain a latched
    /// unscoped start, as on an admitted exit, so the idle session cannot
    /// interpret it as a direct call after teardown. Reconciliation handles
    /// any room that still needs this peer.
    async fn abandon_room_handshake(
        &self,
        send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
        session: &SessionState,
        peer_id: &PublicKey,
    ) {
        _ = write_message(send, &ProtocolMessage::goodbye()).await;
        discard_stale_room_start_call(session, peer_id).await;
        self.rooms.request_reconcile();
    }
}

impl<C, H> Clone for TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    fn clone(&self) -> Self {
        Self {
            devices: self.devices.clone(),
            core_state: self.core_state.clone(),
            rooms: Arc::clone(&self.rooms),
            directories: Arc::clone(&self.directories),
            overlay: self.overlay.clone(),
            callbacks: Arc::clone(&self.callbacks),
        }
    }
}

enum CallControllerOutcome {
    Silent,
    Notify { message: String, remote: bool },
}

/// How a direct call ends when a teardown signal won over the controller. A call whose
/// session the backend removed (`stop_session`, `reset_sessions`) reports `CallEnded`: the
/// frontend did not ask for it. A local hang-up stays silent because the frontend
/// initiated it, and so does a session replaced by a collision winner, whose call the
/// caller re-drives on the replacement.
async fn session_teardown_outcome(
    directory: &DirectoryHandle,
    peer: PublicKey,
    state: &SessionState,
) -> CallControllerOutcome {
    if state.stop_session.is_cancelled()
        && directory.relation(peer, state.id).await != SessionRelation::Replaced
    {
        CallControllerOutcome::Notify {
            message: CallEndMessage::from_error(&ErrorKind::SessionStopped.into()).into_string(),
            remote: false,
        }
    } else {
        CallControllerOutcome::Silent
    }
}

pub(crate) struct OptionalCallArgs<'a> {
    owner: CallSlotSnapshot,
    connection: &'a Connection,
    control_send: &'a mut FramedWrite<SendStream, LengthDelimitedCodec>,
    control_recv: &'a mut FramedRead<RecvStream, LengthDelimitedCodec>,
    message_receiver: &'a mut Receiver<ProtocolMessage>,
    state: &'a Arc<SessionState>,
    directory: &'a DirectoryHandle,
}

struct SessionTransport {
    send: FramedWrite<SendStream, LengthDelimitedCodec>,
    recv: FramedRead<RecvStream, LengthDelimitedCodec>,
    buffered_message: Option<ProtocolMessage>,
}

impl SessionTransport {
    fn new((send, recv): (SendStream, RecvStream)) -> Self {
        Self {
            send: LengthDelimitedCodec::builder()
                .max_frame_length(SESSION_MAX_FRAME_LENGTH)
                .length_field_type::<u64>()
                .new_write(send),
            recv: LengthDelimitedCodec::builder()
                .max_frame_length(SESSION_MAX_FRAME_LENGTH)
                .length_field_type::<u64>()
                .new_read(recv),
            buffered_message: None,
        }
    }
}

/// Shared session transport and control handles passed through negotiation and handshake.
pub(crate) struct SessionIo<'a> {
    pub(crate) send: &'a mut FramedWrite<SendStream, LengthDelimitedCodec>,
    pub(crate) recv: &'a mut FramedRead<RecvStream, LengthDelimitedCodec>,
    pub(crate) connection: &'a Connection,
    pub(crate) state: &'a Arc<SessionState>,
    pub(crate) message_channel: &'a mut (Sender<ProtocolMessage>, Receiver<ProtocolMessage>),
    pub(crate) keep_alive: &'a mut Interval,
    buffered_message: Option<ProtocolMessage>,
    /// The directory of the iteration this session belongs to.
    pub(crate) directory: &'a DirectoryHandle,
}

/// Drains a `SessionState::start_call` permit latched while a room handshake
/// ran. `timeout(Duration::ZERO, ...)` resolves immediately when a permit is
/// stored and is a no-op otherwise.
async fn discard_stale_room_start_call(session: &SessionState, peer_id: &PublicKey) {
    if timeout(Duration::ZERO, session.start_call.notified())
        .await
        .is_ok()
    {
        debug!(
            event = "room_handshake_discarded_stale_start_call",
            peer.id = %peer_id
        );
    }
}

async fn read_session_message(
    buffered_message: &mut Option<ProtocolMessage>,
    recv: &mut FramedRead<RecvStream, LengthDelimitedCodec>,
) -> Result<ProtocolMessage> {
    if let Some(message) = buffered_message.take() {
        Ok(message)
    } else {
        read_message(recv).await
    }
}

/// Per-call inputs for [`TelepathyCore::negotiate_incoming_call`].
struct IncomingCallArgs<'a> {
    contact: &'a Contact,
    remote_audio_header: AudioHeader,
    /// Room hash advertised by the peer in their `Hello`; `Some` means they intend a room call.
    peer_room_hash: Option<u64>,
    other_ringtone: Option<Vec<u8>>,
    room: Option<RoomIdentity>,
    /// The offer id from the peer's `Hello`.
    offer_id: u64,
}

/// Room-decision inputs to [`TelepathyCore::acquire_incoming_call_slot`].
struct IncomingRoomDecision {
    local: Option<RoomIdentity>,
    peer_room_hash: Option<u64>,
}

/// Per-call inputs for [`TelepathyCore::negotiate_outgoing_call`].
struct OutgoingCallArgs<'a> {
    contact: &'a Contact,
    room: Option<RoomIdentity>,
}

/// Result of routing a negotiated call into room or direct handshake.
enum HandshakeDispatch {
    Completed,
    SessionStopped,
}

/// Result of handling one message while awaiting `HelloAck` on an outgoing call.
enum HelloResponse {
    Completed,
    SessionStopped,
    EndedWith(String),
    /// End the outgoing negotiation without notifying call ended (slot cleanup only).
    EndedSilently,
    /// Keep waiting (e.g. `KeepAlive`, ignored room reject/busy, simultaneous-dial winner).
    Continue,
}

/// Outcome of [`TelepathyCore::negotiate_incoming_call`], mapped by [`TelepathyCore::session_inner`].
enum IncomingNegotiationOutcome {
    /// Handshake finished; session loop continues (`Ok(true)`).
    HandshakeComplete,
    /// Negotiation ended without handshake; session loop continues (`Ok(true)`).
    ContinueSession,
    /// Session was stopped during negotiation; exit session loop (`Ok(false)`).
    SessionStopped,
}

impl IncomingNegotiationOutcome {
    fn to_outcome(&self) -> bool {
        !matches!(self, Self::SessionStopped)
    }
}

/// Outcome of [`TelepathyCore::negotiate_outgoing_call`], mapped by [`TelepathyCore::session_inner`].
enum OutgoingNegotiationOutcome {
    /// Handshake finished; session loop continues (`Ok(true)`).
    HandshakeComplete,
    /// Call ended before handshake; session loop continues (`Ok(true)`).
    CallEnded,
    /// Session was stopped during negotiation; exit session loop (`Ok(false)`).
    SessionStopped,
}

impl OutgoingNegotiationOutcome {
    fn to_outcome(&self) -> bool {
        !matches!(self, Self::SessionStopped)
    }
}

const PENDING_OUTGOING_REPLACEMENT_GRACE: Duration = Duration::from_millis(500);
const PENDING_OUTGOING_REPLACEMENT_POLL: Duration = Duration::from_millis(10);

/// How long a session replaced by our own dial waits for the peer to acknowledge its
/// replacement goodbye. Dropping the connection discards data the peer has not read.
const REPLACEMENT_GOODBYE_DELIVERY_TIMEOUT: Duration = Duration::from_secs(1);

/// How long a call offer waits for the active call with the same peer on a replaced
/// session to end before answering Busy.
const SUPERSEDED_CALL_RELEASE_TIMEOUT: Duration = Duration::from_secs(2);

/// How long a HelloAck is held for our own collision-winning dial to land or fail.
const WINNING_DIAL_WAIT: Duration = Duration::from_secs(5);

/// How long an outgoing room negotiation waits for an affirmative response after a
/// goodbye arrives mid-negotiation; covers teardown goodbyes from a previous room
/// generation crossing with an immediate rejoin.
const ROOM_GOODBYE_NEGOTIATION_GRACE: Duration = Duration::from_millis(500);

/// Outcome of waiting for a pending outgoing call's replacement to materialize.
enum PendingOutgoingWait {
    /// a replacement session installed for the peer
    Replaced,
    /// a deferred collision candidate registered for this session; its resolution owns
    /// the pending call (re-drive on promote, terminalize on abort)
    CandidateRegistered,
    /// neither happened within the grace window
    Elapsed,
}

impl<C, H> TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Records that the user hung up on the pending outgoing call to `peer`.
    pub(crate) fn record_withdrawn_offer(&self, peer: PublicKey) {
        if let Some(directory) = self.directory() {
            directory.withdrawn().record(peer);
        }
    }

    /// Whether our own dial to `peer` is still connecting and will replace the current
    /// session through the collision tiebreaker once it lands.
    async fn winning_dial_in_flight(&self, directory: &DirectoryHandle, peer: PublicKey) -> bool {
        directory.dials().in_flight(peer)
            && should_keep_new_session(&self.core_state.runtime.peer_id().await, &peer, true)
    }

    /// Waits, bounded, for our in-flight dials to `peer` to land or fail.
    async fn wait_for_winning_dial(&self, directory: &DirectoryHandle, peer: PublicKey) {
        _ = timeout(WINNING_DIAL_WAIT, directory.dials().wait_landed(peer)).await;
    }

    /// Briefly waits for a collision replacement for `peer` to materialize while a
    /// pending outgoing call could still be re-driven. An installed replacement
    /// (`Replaced`) and a freshly registered deferred candidate
    /// (`CandidateRegistered`) both stop the wait promptly.
    async fn wait_for_pending_outgoing_replacement(
        &self,
        directory: &DirectoryHandle,
        peer: PublicKey,
        session_id: Uuid,
        deadline: Instant,
    ) -> PendingOutgoingWait {
        let mut poll = interval(PENDING_OUTGOING_REPLACEMENT_POLL);
        loop {
            poll.tick().await;
            match directory.replacement_progress(peer, session_id).await {
                ReplacementProgress::Replaced => return PendingOutgoingWait::Replaced,
                ReplacementProgress::CandidateRegistered => {
                    return PendingOutgoingWait::CandidateRegistered;
                }
                ReplacementProgress::None => {}
            }
            if !matches!(
                self.core_state.call_slot.current(),
                CallSlotState::PendingOutgoing
            ) || Instant::now() >= deadline
            {
                return PendingOutgoingWait::Elapsed;
            }
        }
    }
}

/// The goodbye a session sends its peer when stopped mid-negotiation. A session replaced
/// by our own collision-winning dial says so: the peer's offer continues on the
/// replacement, which is already established on this side.
fn session_stopped_goodbye(state: &SessionState) -> ProtocolMessage {
    let reason = if state.was_replaced_by_outbound() {
        GoodbyeReason::SessionReplaced
    } else {
        GoodbyeReason::SessionStopped
    };
    ProtocolMessage::Goodbye { reason }
}

/// Sends the goodbye for a session stopped mid-negotiation. A session replaced by our own
/// dial drops its connection right after, and closing a connection discards stream data
/// the peer has not read, so the replacement goodbye finishes the stream and waits
/// (bounded) for the peer to acknowledge it.
async fn send_session_stopped_goodbye(
    send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
    state: &SessionState,
) {
    if write_message(send, &session_stopped_goodbye(state))
        .await
        .is_err()
        || !state.was_replaced_by_outbound()
    {
        return;
    }
    if send.get_mut().finish().is_ok() {
        _ = timeout(
            REPLACEMENT_GOODBYE_DELIVERY_TIMEOUT,
            send.get_ref().stopped(),
        )
        .await;
    }
}

/// Sends a session-stopped `Goodbye` and releases this negotiation's pending generation.
async fn abort_negotiation_session_stopped(
    directory: &DirectoryHandle,
    peer: PublicKey,
    state: &SessionState,
    send: &mut FramedWrite<SendStream, LengthDelimitedCodec>,
    pending_slot: &mut Option<PendingDirectCallSlot>,
) -> Result<()> {
    send_session_stopped_goodbye(send, state).await;
    directory
        .release_pending(peer, state.id, pending_slot)
        .await?;
    Ok(())
}

fn ringtone_is_within_limit(ringtone: &Option<Vec<u8>>) -> bool {
    ringtone
        .as_ref()
        .is_none_or(|ringtone| ringtone.len() <= MAX_RINGTONE_LENGTH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::messages::AudioHeader;
    use speedy::{Readable, Writable};

    #[test]
    fn oversized_hello_ringtone_is_rejected_before_prompting() {
        let message = ProtocolMessage::Hello {
            ringtone: Some(vec![0; MAX_RINGTONE_LENGTH + 1]),
            audio_header: AudioHeader {
                sample_rate: 48_000,
                codec_enabled: true,
                vbr: false,
                residual_bits: 4.0,
            },
            room_hash: None,
            offer_id: 0x5f3a_9c1e_d2b4_8e07,
        };
        let encoded = message.write_to_vec().unwrap();
        let ProtocolMessage::Hello { ringtone, .. } =
            ProtocolMessage::read_from_buffer(&encoded).unwrap()
        else {
            panic!("expected Hello message");
        };

        assert!(!ringtone_is_within_limit(&ringtone));
    }

    #[tokio::test]
    async fn finished_room_predecessor_cannot_be_restored_after_replacement_aborts() {
        let (messages, _receiver) = channel(1);
        let session = || {
            SessionState::new(
                &messages,
                crate::internal::video::VideoSessions::new(String::new(), unbounded_channel().0),
            )
        };
        let predecessor = Arc::new(session());
        let replacement = session();

        replacement
            .defer_room_predecessor(Arc::clone(&predecessor))
            .await;
        predecessor.mark_finished();

        let predecessor = replacement.take_deferred_room_predecessor().await.unwrap();
        assert!(!predecessor.can_restore_room_predecessor());
    }
}
