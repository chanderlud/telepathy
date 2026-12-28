//! Connection workers. Each accepts or dials one connection for the manager
//! iteration that spawned it and hands the connection to session bootstrap.

use crate::internal::ALPN;
use crate::internal::directory::{DirectoryHandle, StatusDecision};
use crate::internal::runtime::PeerScope;
use crate::internal::runtime::room_dials::{ROOM_DIAL_TIMEOUT, RoomDialLaunch};
use crate::internal::session::Sessions;
use crate::types::SessionStatus;
use iroh::endpoint::{
    Accepting, AuthenticationError, ConnectError, ConnectingError, Connection, ConnectionError,
    ConnectionState, VarInt,
};
use iroh::{Endpoint, PublicKey};
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::OwnedSemaphorePermit;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, instrument, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::{sleep, timeout};

/// How long an incoming connection may take to finish its handshake.
const INCOMING_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// How often an incoming connection is checked for the end of its handshake.
const INCOMING_HANDSHAKE_POLL: Duration = Duration::from_millis(10);

impl<H> Sessions<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Completes one incoming handshake and starts its session if the peer is a contact
    /// or a room member. `handshake` is the peer's place among the connections that have
    /// not finished theirs.
    pub(in crate::internal) async fn accept_incoming_session(
        &self,
        accepting: Accepting,
        handshake: OwnedSemaphorePermit,
        iteration_cancellation: CancellationToken,
        directory: DirectoryHandle,
    ) {
        let incoming = self.admit_incoming(accepting, &iteration_cancellation);
        let (connection, peer_scope) = select! {
            biased;
            _ = self.runtime.stop_manager.cancelled() => return,
            _ = iteration_cancellation.cancelled() => return,
            result = timeout(INCOMING_HANDSHAKE_TIMEOUT, incoming) => match result {
                Ok(Ok(Some(admitted))) => admitted,
                Ok(Ok(None)) => return,
                Ok(Err(error)) => {
                    warn!(event = "incoming_connection_failed", error = %error);
                    return;
                }
                Err(_) => {
                    warn!(event = "incoming_handshake_timed_out");
                    return;
                }
            },
        };
        drop(handshake);

        let peer_id = connection.remote_id();
        // Admission can change while iroh registers the connection.
        if !self.admits_incoming(peer_id, &connection).await {
            return;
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
                &peer_scope,
                &directory,
            )
            .await
        {
            error!(event = "session_init_failed", error = %error);
        }
    }

    /// Closes a stranger's connection before iroh tells them this device's addresses.
    /// Awaiting `accepting` would send the addresses at once, before the after-handshake
    /// hook. The 0-RTT handle does not until `handshake_completed` is awaited, so the
    /// peer is checked in between. No early data is read or written.
    async fn admit_incoming(
        &self,
        accepting: Accepting,
        iteration: &CancellationToken,
    ) -> Result<Option<(Connection, PeerScope)>, ConnectingError> {
        let pending = accepting.into_0rtt();
        // The peer's ID can be readable before the peer has proved it owns the key.
        // HANDSHAKE_DONE is sent only after that proof, and iroh 1.6 offers no future for
        // it.
        while pending.stats().frame_tx.handshake_done == 0 {
            select! {
                error = pending.closed() => return Err(error.into()),
                _ = sleep(INCOMING_HANDSHAKE_POLL) => {}
            }
        }
        let peer_id = pending.remote_id().map_err(AuthenticationError::from)?;
        // Capture the scope before looking up the contact. A removal or profile
        // switch invalidates the decision even if the peer is added back.
        let peer_scope = self.runtime.peer_scope(peer_id);
        if !self.admits_incoming(peer_id, &pending).await
            || iteration.is_cancelled()
            || peer_scope.is_cancelled()
        {
            return Ok(None);
        }
        let connection = pending.handshake_completed().await?;
        Ok(Some((connection, peer_scope)))
    }

    async fn admits_incoming(
        &self,
        peer_id: PublicKey,
        connection: &Connection<impl ConnectionState>,
    ) -> bool {
        // A blocked peer gets the answer a stranger gets, also while a room lists it.
        let blocked = self.runtime.is_blocked(peer_id);
        if !blocked && self.runtime.contact(peer_id).is_some() {
            return true;
        }
        let admitted = if blocked {
            Ok(false)
        } else {
            self.rooms.admits(&peer_id).await
        };
        match admitted {
            Ok(true) => return true,
            Ok(false) => {
                warn!(event = "unknown_peer_connected", peer.id = %peer_id, blocked);
                connection.close(VarInt::from_u32(1), b"unknown peer");
            }
            Err(error) => {
                error!(event = "incoming_admission_check_failed", peer.id = %peer_id, error = %error);
                connection.close(VarInt::from_u32(1), b"admission check failed");
            }
        }
        false
    }

    pub(in crate::internal) async fn open_room_session(
        &self,
        launch: RoomDialLaunch,
        outbound_generation: u64,
        endpoint: Endpoint,
        iteration_scope: CancellationToken,
        directory: DirectoryHandle,
    ) {
        let peer = launch.peer;
        // Room dials are not keyed by the contact list: a removal before this
        // launch does not affect it, one after it ends it.
        let peer_scope = self.runtime.peer_scope(peer);
        if self.runtime.is_blocked(peer) {
            debug!(event = "room_dial_ignored_blocked_peer", peer.id = %peer);
            return;
        }
        self.emit_outbound_status(
            &directory,
            peer,
            outbound_generation,
            SessionStatus::Connecting,
            None,
        )
        .await;

        let connect = async {
            match timeout(ROOM_DIAL_TIMEOUT, endpoint.connect(peer, ALPN)).await {
                Ok(connected) => connected.map_err(|error| error.to_string()),
                Err(_) => Err("the member did not answer in time".to_string()),
            }
        };
        select! {
            biased;
            _ = launch.cancel.cancelled() => {
                debug!(event = "room_outbound_connection_canceled", peer.id = %peer);
                self.emit_outbound_status(&directory, peer, outbound_generation, SessionStatus::Inactive, None)
                    .await;
            }
            _ = iteration_scope.cancelled() => {
                debug!(event = "room_outbound_connection_manager_canceled", peer.id = %peer);
            }
            _ = peer_scope.cancelled() => {
                debug!(event = "room_outbound_connection_peer_retired", peer.id = %peer);
            }
            result = connect => {
                match result {
                    Ok(connection) => {
                        info!(event = "room_connect_succeeded", peer.id = %peer);
                        if launch.cancel.is_cancelled()
                            || !self.rooms.is_current_dial(&peer, launch.room_generation).await
                        {
                            connection.close(VarInt::from_u32(0), b"room dial canceled");
                            self.emit_outbound_status(&directory, peer, outbound_generation, SessionStatus::Inactive, None)
                                .await;
                        } else if let Err(error) = self
                            .initialize_session(
                                peer,
                                connection,
                                Some(outbound_generation),
                                None,
                                None,
                                &iteration_scope,
                                &peer_scope,
                            &directory,
                        )
                            .await
                        {
                            error!(event = "room_session_init_failed", error = %error);
                        }
                    }
                    Err(error) => {
                        warn!(event = "room_connect_failed", peer.id = %peer, error = %error);
                        self.emit_outbound_status(&directory, peer, outbound_generation, SessionStatus::Inactive, None)
                            .await;
                    }
                }
            }
        }
    }

    #[instrument(
        name = "session.open",
        skip_all,
        fields(peer.id = %peer)
    )]
    pub(in crate::internal) async fn open_session(
        &self,
        peer: PublicKey,
        attempt_id: u64,
        endpoint: Endpoint,
        iteration_scope: CancellationToken,
        peer_scope: PeerScope,
        directory: DirectoryHandle,
    ) {
        // Held until the dial fails or its session has resolved any collision.
        let in_flight = directory.begin_dial(peer, attempt_id).await;
        let generation = directory.begin_outbound_attempt(peer).await;
        // The frontend must hear Connecting before it learns of a session. The wait ends
        // with the iteration, so it can delay a dial but never a drain.
        self.emit_outbound_status(
            &directory,
            peer,
            generation,
            SessionStatus::Connecting,
            Some([&iteration_scope, &peer_scope]),
        )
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
            // Removing the contact ends its dial; the worker still completes its attempt.
            _ = peer_scope.cancelled() => {
                info!(event = "outbound_connection_peer_retired", peer.id = %peer);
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
                            &peer_scope,
                        &directory,
                    )
                        .await
                    {
                        error!(event = "session_init_failed", error = %error);
                    }
                } else {
                    warn!(event = "connect_abandoned", peer.id = %peer);
                    drop(in_flight);
                    self.emit_outbound_status(
                        &directory, peer,
                        generation,
                        SessionStatus::Inactive,
                        None,
                    )
                    .await;
                }
            }
        }
    }

    /// Emits `status` unless a newer attempt superseded it or a live session makes
    /// `Inactive` stale. With `answer_within`, waits for the frontend to answer until
    /// either scope ends.
    async fn emit_outbound_status(
        &self,
        directory: &DirectoryHandle,
        peer: PublicKey,
        generation: u64,
        status: SessionStatus,
        answer_within: Option<[&CancellationToken; 2]>,
    ) {
        let (decision, answered) = directory
            .emit_outbound_status(
                peer,
                generation,
                status.clone(),
                self.events.clone(),
                answer_within.is_some(),
            )
            .await;
        match decision {
            StatusDecision::Emit => {
                if let (Some(answered), Some([scope, peer_scope])) = (answered, answer_within) {
                    // Dropping `answered` abandons the callback.
                    select! {
                        biased;
                        _ = self.runtime.stop_manager.cancelled() => {}
                        _ = scope.cancelled() => {}
                        _ = peer_scope.cancelled() => {}
                        _ = answered => {}
                    }
                }
            }
            StatusDecision::Stale => debug!(
                event = "outbound_session_status_stale",
                peer.id = %peer,
                generation,
                ?status
            ),
            StatusDecision::SuppressedActiveSession => debug!(
                event = "outbound_session_status_suppressed_active_session",
                peer.id = %peer,
                generation
            ),
        }
    }
}
