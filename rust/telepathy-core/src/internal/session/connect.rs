//! Connection workers. Each accepts or dials one connection for the manager
//! iteration that spawned it and hands the connection to session bootstrap.

use crate::internal::ALPN;
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::directory::{DirectoryHandle, StatusDecision};
use crate::internal::frontend_events::Observation;
use crate::internal::runtime::{PeerScope, room_dials::RoomDialLaunch};
use crate::internal::session::Sessions;
use crate::types::SessionStatus;
use iroh::endpoint::{Accepting, ConnectError, ConnectingError, ConnectionError, VarInt};
use iroh::{Endpoint, PublicKey};
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::OwnedSemaphorePermit;
#[cfg(not(target_family = "wasm"))]
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, instrument, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::timeout;

/// How long an incoming connection may take to finish its handshake.
const INCOMING_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

impl<C, H> Sessions<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Completes one incoming handshake and starts its session if the peer is a
    /// contact or a room member. `handshake` is the peer's place among the
    /// connections that have not finished their handshake, and `iteration_cancellation`
    /// the manager iteration's scope.
    pub(in crate::internal) async fn accept_incoming_session(
        &self,
        accepting: Accepting,
        handshake: OwnedSemaphorePermit,
        iteration_cancellation: CancellationToken,
        directory: DirectoryHandle,
    ) {
        let connection = select! {
            biased;
            _ = self.runtime.stop_manager.cancelled() => return,
            _ = iteration_cancellation.cancelled() => return,
            result = timeout(INCOMING_HANDSHAKE_TIMEOUT, accepting) => match result {
                Ok(Ok(connection)) => connection,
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
        // Captured before the contact is looked up. Removing the contact or replacing
        // the identity from here on cancels the scope, and the directory then refuses
        // the session, so the lookup never admits a peer under another identity.
        let peer_scope = self.runtime.peer_scope(peer_id);
        if self.runtime.contact(peer_id).is_none() {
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
                &peer_scope,
                &directory,
            )
            .await
        {
            error!(event = "session_init_failed", error = %error);
        }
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
        self.emit_outbound_status(
            &directory,
            peer,
            outbound_generation,
            SessionStatus::Connecting,
            None,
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
            _ = peer_scope.cancelled() => {
                debug!(event = "room_outbound_connection_peer_retired", peer.id = %peer);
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

    /// Called by the dialer to open a connection and initialize a session
    #[instrument(
        name = "session.open",
        skip_all,
        fields(peer.id = %peer)
    )]
    pub(in crate::internal) async fn open_session(
        &self,
        peer: PublicKey,
        endpoint: Endpoint,
        iteration_scope: CancellationToken,
        peer_scope: PeerScope,
        directory: DirectoryHandle,
    ) {
        // Held until the dial fails or its session has resolved any collision.
        let in_flight = directory.dials().begin(peer);
        let generation = directory.begin_outbound_attempt(peer).await;
        // The dial waits for the frontend to see Connecting before it connects, so
        // the frontend never learns of a session before its attempt. The wait is
        // abandoned with the iteration: it can delay a dial, never a drain.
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

    /// Emits the session status for an outbound connection unless a newer
    /// attempt superseded it or a live session makes `Inactive` stale. With
    /// `answer_within`, waits for the frontend to answer until either scope ends.
    async fn emit_outbound_status(
        &self,
        directory: &DirectoryHandle,
        peer: PublicKey,
        generation: u64,
        status: SessionStatus,
        answer_within: Option<[&CancellationToken; 2]>,
    ) {
        let inactive = matches!(status, SessionStatus::Inactive);
        match directory.outbound_status(peer, generation, inactive).await {
            StatusDecision::Emit => match answer_within {
                None => self.events.session_status(status, peer),
                Some([scope, peer_scope]) => {
                    let answered = self
                        .events
                        .emit_and_wait(Observation::Session(status, peer));
                    // Dropping `answered` abandons the callback.
                    select! {
                        biased;
                        _ = self.runtime.stop_manager.cancelled() => {}
                        _ = scope.cancelled() => {}
                        _ = peer_scope.cancelled() => {}
                        _ = answered => {}
                    }
                }
            },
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
