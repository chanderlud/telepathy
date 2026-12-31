//! Ownership of the current session for each peer. Each manager iteration runs one
//! directory task, which applies one synchronous turn at a time. Workers hold the handle
//! of their own iteration, so a late completion can only reach that iteration's closed
//! directory.
mod attempts;
mod availability;
mod calls;
mod current;
mod offers;
mod sessions;
mod start;
mod task;

pub(crate) use attempts::{InFlightDial, InFlightDials};
pub(crate) use availability::IncomingCandidateLease;
pub(crate) use calls::{IncomingReservation, Rearm};
pub(crate) use current::{CurrentDirectory, RoomSessions};
pub(crate) use offers::{IncomingOffers, OfferOver, REDRIVE_WINDOW, WithdrawnOffers};
pub(crate) use sessions::collision;
pub(crate) use sessions::{Admission, Replacement, Retirement, SessionRelation, StatusDecision};
pub(crate) use start::CallStart;
pub(crate) use task::DirectoryTask;

use self::sessions::candidates::PendingSessionCandidateRegistry;
use crate::engine::call::slot::CallSlot;
use crate::engine::media::AudioControls;
use crate::engine::session::SessionState;
use attempts::Completion;
use availability::Availability;
use futures_util::future::BoxFuture;
use futures_util::stream::FuturesUnordered;
use iroh::PublicKey;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;

/// Turns the mailbox holds before a sender waits. Every turn is synchronous,
/// so the queue drains as fast as the task is scheduled.
pub(crate) const DIRECTORY_QUEUE_CAPACITY: usize = 64;

type Turn = Box<dyn FnOnce(&mut DirectoryState) + Send>;

/// The directory has closed: its iteration drained or the task exited.
#[derive(Debug)]
pub(crate) struct DirectoryClosed;

/// Address of one iteration's directory. Every method is one turn; none holds
/// the directory across an await.
#[derive(Clone)]
pub(crate) struct DirectoryHandle {
    turns: mpsc::Sender<Turn>,
    exited: CancellationToken,
    call_slot: CallSlot,
    withdrawn: WithdrawnOffers,
    incoming_offers: IncomingOffers,
    dials: InFlightDials,
}

impl DirectoryHandle {
    pub(crate) fn new(call_slot: CallSlot, audio: Arc<AudioControls>) -> (Self, DirectoryTask) {
        let state = DirectoryState::new(call_slot.clone(), audio);
        let (turns, receiver) = mpsc::channel(DIRECTORY_QUEUE_CAPACITY);
        let exited = CancellationToken::new();
        let handle = Self {
            turns,
            exited: exited.clone(),
            call_slot,
            withdrawn: state.withdrawn.clone(),
            incoming_offers: state.incoming_offers.clone(),
            dials: state.dials.clone(),
        };
        let task = DirectoryTask {
            state,
            turns: receiver,
            exited,
        };
        (handle, task)
    }

    fn is_same(&self, other: &Self) -> bool {
        self.turns.same_channel(&other.turns)
    }

    async fn turn<T: Send + 'static>(
        &self,
        transition: impl FnOnce(&mut DirectoryState) -> T + Send + 'static,
    ) -> std::result::Result<T, DirectoryClosed> {
        let (reply, response) = oneshot::channel();
        self.turns
            .send(Box::new(move |state| {
                _ = reply.send(transition(state));
            }))
            .await
            .map_err(|_| DirectoryClosed)?;
        response.await.map_err(|_| DirectoryClosed)
    }

    /// Resolves once the directory task has exited.
    pub(crate) async fn exited(&self) {
        self.exited.cancelled().await;
    }

    /// Stops accepting turns and waits for the task to exit. Turns already
    /// queued run first.
    pub(crate) async fn close(&self) {
        _ = self.turn(DirectoryState::close).await;
        self.exited().await;
    }

    pub(crate) fn withdrawn(&self) -> &WithdrawnOffers {
        &self.withdrawn
    }

    pub(crate) fn incoming_offers(&self) -> &IncomingOffers {
        &self.incoming_offers
    }

    pub(crate) fn dials(&self) -> &InFlightDials {
        &self.dials
    }
}

/// The directory's private state and its synchronous transitions. A decision that reads
/// the current session for a peer and then changes ownership happens in one call here.
/// Callers run the returned effects afterwards.
pub(crate) struct DirectoryState {
    call_slot: CallSlot,
    audio: Arc<AudioControls>,
    sessions: HashMap<PublicKey, Arc<SessionState>>,
    /// Monotonic outbound dial generation per peer; stale attempts emit no status.
    outbound: HashMap<PublicKey, u64>,
    availability: Availability,
    changes: watch::Sender<u64>,
    candidates: PendingSessionCandidateRegistry,
    withdrawn: WithdrawnOffers,
    incoming_offers: IncomingOffers,
    dials: InFlightDials,
    /// Set by the drain: cleanup continues, new admissions and starts do not.
    draining: bool,
    closed: bool,
    completions: FuturesUnordered<BoxFuture<'static, Completion>>,
}

impl DirectoryState {
    pub(crate) fn new(call_slot: CallSlot, audio: Arc<AudioControls>) -> Self {
        Self {
            call_slot,
            audio,
            sessions: HashMap::new(),
            outbound: HashMap::new(),
            availability: Availability::default(),
            changes: watch::channel(0).0,
            candidates: Default::default(),
            withdrawn: Default::default(),
            incoming_offers: Default::default(),
            dials: Default::default(),
            draining: false,
            closed: false,
            completions: FuturesUnordered::new(),
        }
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed
    }

    /// Whether new admissions, starts and reservations are still accepted.
    pub(crate) fn is_accepting(&self) -> bool {
        !self.draining && !self.closed
    }

    /// Stops the task after this turn. Anything still waiting on a candidate
    /// or an attempt wakes now.
    pub(crate) fn close(&mut self) {
        self.closed = true;
        self.draining = true;
        self.candidates.cancel_all();
        let changed = self.availability.terminalize_all();
        self.changed(changed.0);
    }

    fn changed(&self, changed: bool) {
        if changed {
            self.changes
                .send_modify(|version| *version = version.wrapping_add(1));
        }
    }
}

/// A directory that goes away still holding sessions, such as when a turn panics, signals
/// them. An established session stops only on `stop_session`, so the iteration's workers
/// could otherwise never join. The call slot outlives the directory, so a call that waits
/// for a session ends here too. This runs during unwinding, so it must not panic.
impl Drop for DirectoryState {
    fn drop(&mut self) {
        for session in self.sessions.values() {
            session.stop_session.cancel();
        }
        self.candidates.cancel_all();
        self.call_slot.abandon(None);
    }
}

#[cfg(test)]
mod tests;
