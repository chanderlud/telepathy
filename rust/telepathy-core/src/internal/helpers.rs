use crate::internal::Result;
use crate::internal::call::slot::{CallSlot, OutgoingSlotDecision, PendingDirectCallSlot};
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::core::{RoomControllerCleanup, RoomControllerOutcome, TelepathyCore};
use crate::internal::error::Error;
use crate::internal::messages::RoomMessage;
use crate::internal::utils::JoinHandle;
#[cfg(target_os = "ios")]
use crate::internal::utils::deactivate_audio_session;
use crate::types::SessionStatus;
use iroh::PublicKey;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use tokio::sync::Notify;
use tokio::sync::mpsc::Sender;
#[cfg(not(target_family = "wasm"))]
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::timeout;

const ROOM_TASK_JOIN_TIMEOUT: Duration = Duration::from_secs(5);

impl<C, H> TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Returns the generation of the currently installed `RoomState`, or
    /// `None` if no room is active.
    pub async fn current_room_generation(&self) -> Option<u64> {
        self.room_state.read().await.as_ref().map(|s| s.generation)
    }

    /// helper method to check if a peer is in the current room
    pub(crate) async fn is_in_room(&self, peer_id: &PublicKey) -> bool {
        self.room_state
            .read()
            .await
            .as_ref()
            .map(|m| m.peers.contains(peer_id))
            .unwrap_or(false)
    }

    pub(crate) async fn room_hash(&self) -> Option<u64> {
        self.room_state
            .read()
            .await
            .as_ref()
            .map(|state| state.room_hash())
    }

    /// Atomic snapshot of `(local_room_hash, is_in_room_for_peer, room_generation)`
    pub(crate) async fn room_snapshot_for_peer(
        &self,
        peer_id: &PublicKey,
    ) -> RoomNegotiationSnapshot {
        let room_guard = self.room_state.read().await;
        match room_guard.as_ref() {
            Some(state) => RoomNegotiationSnapshot {
                local_room_hash: Some(state.room_hash()),
                is_in_room: state.peers.contains(peer_id),
                room_generation: state.generation,
            },
            None => RoomNegotiationSnapshot {
                local_room_hash: None,
                is_in_room: false,
                room_generation: 0,
            },
        }
    }

    /// Atomic snapshot of `(sender, cancel)` for the current `room_state`,
    /// or `None` if no room is currently active.
    pub(crate) async fn room_handshake_snapshot_for_peer(
        &self,
        peer: &PublicKey,
        expected_room_hash: u64,
    ) -> Option<(Sender<RoomMessage>, CancellationToken)> {
        self.room_state
            .read()
            .await
            .as_ref()
            .filter(|state| state.peers.contains(peer) && state.room_hash() == expected_room_hash)
            .map(|s| (s.sender.clone(), s.cancel.clone()))
    }

    pub async fn shutdown(&self) {
        self.core_state.runtime.stop_manager.cancel();
        // A room join that has not published RoomState is invisible to the manager
        // teardown and to the handle list, so cancel it directly.
        self.cancel_any_pending_room_join();
        self.reset_sessions().await;
    }

    /// Inserts a new outbound attempt
    pub(crate) async fn begin_outbound_attempt(&self, peer: PublicKey) -> u64 {
        let mut attempts = self.outbound_attempts.write().await;
        let generation = attempts.get(&peer).map(|current| current + 1).unwrap_or(1);
        attempts.insert(peer, generation);
        generation
    }

    /// Returns the current outbound generation
    pub(crate) async fn get_outbound_generation(&self, peer: PublicKey) -> u64 {
        self.outbound_attempts
            .read()
            .await
            .get(&peer)
            .copied()
            .unwrap_or(0)
    }

    /// Emits the session status for outbound connections, checks for staleness
    pub(crate) async fn emit_outbound_status(
        &self,
        peer: PublicKey,
        generation: u64,
        status: SessionStatus,
    ) {
        let is_current_outbound_attempt = self
            .outbound_attempts
            .read()
            .await
            .get(&peer)
            .is_some_and(|current| *current == generation);

        if !is_current_outbound_attempt {
            debug!(
                event = "outbound_session_status_stale",
                peer.id = %peer,
                generation,
                ?status
            );
            return;
        }

        if matches!(status, SessionStatus::Inactive)
            && self.session_states.read().await.contains_key(&peer)
        {
            debug!(
                event = "outbound_session_status_suppressed_active_session",
                peer.id = %peer,
                generation
            );
            return;
        }

        self.callbacks.session_status(status, peer).await;
    }

    /// Emits the inactive session status, checking for newer sessions and staleness
    pub(crate) async fn emit_inactive(&self, peer: PublicKey, session_generation: u64) {
        let has_newer_outbound_attempt = self
            .outbound_attempts
            .read()
            .await
            .get(&peer)
            .copied()
            .unwrap_or(0)
            > session_generation;

        if has_newer_outbound_attempt {
            debug!(
                event = "session_inactive_stale_outbound_attempt",
                peer.id = %peer,
                session_generation
            );
            return;
        }

        if self.session_states.read().await.contains_key(&peer) {
            debug!(
                event = "session_inactive_suppressed_active_session",
                peer.id = %peer,
                session_generation
            );
            return;
        }

        self.callbacks
            .session_status(SessionStatus::Inactive, peer)
            .await;
    }

    /// Ends all sessions & restores session_states to default
    pub(crate) async fn reset_sessions(&self) {
        // Drain `session_states` under the write lock so no session task can
        // re-acquire a pending direct-call slot for a peer whose session is no
        // longer the current map entry.
        let sessions: Vec<_> = {
            let mut states = self.session_states.write().await;
            states.drain().map(|(_, session)| session).collect()
        };

        self.cancel_pending_session_candidates();

        for session in &sessions {
            session.teardown().await;
        }

        // Terminal barrier: re-acquire the write lock so any session task that
        // raced past the drain observed an empty map and abandoned its acquisition.
        // Only then can the pending slot be cleared atomically — `Idle`/`ActiveDirect`/
        // `RoomCall`/`AudioTest` are left untouched. The barrier is a secondary
        // defense; the primary one is the `stop_session.is_cancelled()` check at the
        // entry of `negotiate_outgoing_call` and `negotiate_incoming_call`.
        {
            let _states = self.session_states.write().await;
            if let Err(error) = self.core_state.call_slot.clear_pending_direct() {
                warn!(
                    event = "reset_sessions_pending_clear_failed",
                    error = %error
                );
            }
        }

        self.outbound_attempts.write().await.clear();
        self.clear_session_availability();
    }

    pub(crate) async fn cleanup_room_controller(
        &self,
        stop_io: &CancellationToken,
        cleanup: RoomControllerCleanup<H::OutputStream>,
    ) -> RoomControllerOutcome {
        let RoomControllerCleanup {
            end_sessions,
            room_owner,
            room_generation,
            input_handle,
            connections,
            statistics_handle,
            terminal_error,
            outcome,
        } = cleanup;

        debug!(event = "room_processing_teardown_start");
        end_sessions.cancel();
        #[cfg(target_os = "ios")]
        deactivate_audio_session();
        #[cfg(target_family = "wasm")]
        {
            *self.web_input.lock().await = None;
        }
        stop_io.cancel();
        let mut terminal_error = terminal_error;
        if let Some(error) =
            join_room_io_tasks_bounded(input_handle, "room_input", "teardown").await
        {
            record_room_terminal_error(&mut terminal_error, error);
        }
        if let Some(error) = join_room_io_tasks_bounded(
            connections
                .into_values()
                .map(|connection| connection.handle),
            "room_output",
            "teardown",
        )
        .await
        {
            record_room_terminal_error(&mut terminal_error, error);
        }
        debug!(event = "room_processing_teardown_done");
        // Clear `room_state` only if it's still the currently installed generation.
        {
            let mut room_guard = self.room_state.write().await;
            if room_guard
                .as_ref()
                .is_some_and(|state| state.generation == room_generation)
            {
                let _ = room_guard.take();
            } else {
                info!(
                    event = "room_state_take_skipped_stale_generation",
                    room.generation = room_generation
                );
            }
        }
        self.request_room_reconcile();
        // Release the slot only against the exact `room_owner` snapshot.
        if let Err(error) = self.core_state.call_slot.release_if_match(room_owner) {
            warn!(event = "room_call_slot_release_failed_on_teardown", ?error);
            record_room_terminal_error(&mut terminal_error, error);
        }
        if let Some(mut statistics_handle) = statistics_handle {
            match timeout(ROOM_TASK_JOIN_TIMEOUT, &mut statistics_handle).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    warn!(event = "room_statistics_join_failed_on_teardown", ?error);
                    record_room_terminal_error(&mut terminal_error, error.into());
                }
                Err(error) => {
                    abort_room_task(&statistics_handle);
                    warn!(event = "room_statistics_join_timed_out", ?error);
                    record_room_terminal_error(&mut terminal_error, error.into());
                }
            }
        }
        if let Some(error) = terminal_error {
            error!(event = "room_controller_terminated_with_error", ?error);
        }
        outcome
    }

    /// Races delivery of a frontend observation callback against any teardown
    /// signal so a stalled frontend delivery cannot block teardown paths that
    /// depend on the controller exiting.
    ///
    /// `stop_signals` carries every cancellation token the controller must
    /// honor in addition to `end_call`: direct calls pass `[&state.stop_session]`,
    /// room calls pass `[&end_sessions, &operation]`.
    ///
    /// Returns `true` when the callback completed normally. Returns `false`
    /// when any teardown signal won; callers must then skip further observation
    /// work and proceed straight to authoritative teardown.
    pub(crate) async fn deliver_callback_against_teardown<F>(
        &self,
        end_call: &Notify,
        stop_signals: &[&CancellationToken],
        callback: F,
    ) -> bool
    where
        F: Future<Output = ()> + Send,
    {
        self.deliver_callback_against_teardown_with(end_call.notified(), stop_signals, callback)
            .await
    }

    /// [`Self::deliver_callback_against_teardown`] with the hang-up signal given as a
    /// future, for callers that filter `end_call` permits (direct calls ignore permits
    /// raised for an earlier call on the same session).
    pub(crate) async fn deliver_callback_against_teardown_with<E, F>(
        &self,
        end_call: E,
        stop_signals: &[&CancellationToken],
        callback: F,
    ) -> bool
    where
        E: Future<Output = ()> + Send,
        F: Future<Output = ()> + Send,
    {
        use std::future::Future;
        use std::pin::Pin;
        use std::task::{Context, Poll};

        // Box so a runtime-sized slice can be raced uniformly. The boxed future
        // borrows each token for the lifetime of this call.
        let mut cancelled_futures: Vec<Pin<Box<dyn Future<Output = ()> + Send + '_>>> =
            stop_signals
                .iter()
                .map(|signal| {
                    Box::pin(signal.cancelled()) as Pin<Box<dyn Future<Output = ()> + Send + '_>>
                })
                .collect();

        // Do not switch back to `std::pin::pin!`: under edition 2024 it
        // expands to `super let`, which `flutter_rust_bridge_codegen`'s
        // bundled `syn` cannot parse, blocking all pub-API codegen cycles.
        let mut end_call_future = Box::pin(end_call);
        let mut callback = Box::pin(callback);

        // Biased: end_call -> each token -> callback. Teardown always wins over
        // a stalled callback; wakers from any branch re-arm this poll_fn.
        std::future::poll_fn(move |cx: &mut Context<'_>| -> Poll<bool> {
            if end_call_future.as_mut().poll(cx).is_ready() {
                return Poll::Ready(false);
            }
            for cancelled in &mut cancelled_futures {
                if cancelled.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(false);
                }
            }
            if callback.as_mut().poll(cx).is_ready() {
                return Poll::Ready(true);
            }
            Poll::Pending
        })
        .await
    }

    /// Atomically validates a direct-call session and acquires its outgoing slot.
    pub(crate) async fn acquire_outgoing_call_slot<'a>(
        &self,
        call_slot: &'a CallSlot,
        peer: PublicKey,
        session_id: Uuid,
        stop_session: &CancellationToken,
    ) -> Result<OutgoingSlotDecision<'a>> {
        // Keep session-map read lock through synchronous slot acquisition.
        // `reset_sessions` needs map write lock before terminal slot clearing, so
        // it drains this session before validation or clears after acquisition.
        // No await occurs while either lock is held.
        let states = self.session_states.read().await;
        if stop_session.is_cancelled() {
            return Ok(OutgoingSlotDecision::SessionStopped);
        }
        if states.get(&peer).is_none_or(|state| state.id != session_id) {
            return Ok(OutgoingSlotDecision::StaleSession);
        }

        match PendingDirectCallSlot::try_acquire_outgoing(call_slot, peer)? {
            Some(slot) => Ok(OutgoingSlotDecision::Acquired(slot)),
            None => Ok(OutgoingSlotDecision::Busy),
        }
    }
}

/// Bounded join classification for room tasks.
///
/// `PeerLocal` covers expected connection closure: the task completed cleanly,
/// returned an `Err` from a peer-side condition (e.g. socket close), or was
/// aborted after exceeding [`ROOM_TASK_JOIN_TIMEOUT`]. The owning connection
/// is already removed by the caller and the task itself is aborted before
/// this verdict is returned, so a slow peer-output shutdown stays scoped to
/// that peer and never tears down the rest of the room.
///
/// `Terminal` covers genuinely unexpected failures: a panic or `JoinError`
/// observed while awaiting the handle. These can indicate corrupted shared
/// state and propagate as terminal room errors with user-visible notification.
pub(crate) enum RoomTaskOutcome {
    PeerLocal,
    Terminal(Error),
}

fn record_room_terminal_error(slot: &mut Option<Error>, error: Error) {
    if slot.is_none() {
        *slot = Some(error);
    }
}

async fn join_room_io_tasks_bounded(
    handles: impl IntoIterator<Item = JoinHandle<Result<()>>>,
    task_kind: &'static str,
    event_kind: &'static str,
) -> Option<Error> {
    let mut terminal_error = None;
    for mut handle in handles {
        if let RoomTaskOutcome::Terminal(error) =
            join_room_task_bounded(&mut handle, task_kind, event_kind).await
        {
            record_room_terminal_error(&mut terminal_error, error);
        }
    }
    terminal_error
}

fn abort_room_task<T>(handle: &JoinHandle<T>) {
    #[cfg(all(feature = "native", not(feature = "flutter")))]
    handle.abort();

    #[cfg(not(all(feature = "native", not(feature = "flutter"))))]
    let _ = handle;
}

/// Joins a room task with a bounded timeout and classifies the outcome.
pub(crate) async fn join_room_task_bounded(
    handle: &mut JoinHandle<Result<()>>,
    task_kind: &'static str,
    event_kind: &'static str,
) -> RoomTaskOutcome {
    match timeout(ROOM_TASK_JOIN_TIMEOUT, &mut *handle).await {
        Ok(Ok(Ok(()))) => RoomTaskOutcome::PeerLocal,
        Ok(Ok(Err(error))) => {
            warn!(event = %format!("{task_kind}_closed_on_{event_kind}"), ?error);
            RoomTaskOutcome::PeerLocal
        }
        Ok(Err(error)) => {
            abort_room_task(handle);
            warn!(event = %format!("{task_kind}_join_failed_on_{event_kind}"), ?error);
            RoomTaskOutcome::Terminal(error.into())
        }
        Err(error) => {
            abort_room_task(handle);
            warn!(event = %format!("{task_kind}_timed_out_on_{event_kind}"), ?error);
            RoomTaskOutcome::PeerLocal
        }
    }
}

/// Atomic snapshot of room-related values
pub(crate) struct RoomNegotiationSnapshot {
    pub(crate) local_room_hash: Option<u64>,
    pub(crate) is_in_room: bool,
    pub(crate) room_generation: u64,
}
