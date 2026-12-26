use crate::internal::{Result, error::ErrorKind};
use iroh::PublicKey;
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
#[cfg(target_family = "wasm")]
use telepathy_audio::WebAudioWrapper;
use tokio::sync::Notify;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
use tracing::warn;
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

/// Per-state lifecycle for the global call slot. Only one non-idle state may be held at a time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CallSlotState {
    Idle,
    PendingIncoming,
    PendingOutgoing,
    ActiveDirect,
    /// Held for an accepted call whose session went away, until the caller
    /// re-drives it on a replacement or the wait ends.
    AwaitingRedrive,
    RoomCall,
    AudioTest,
    /// Held while prepared identity switching owns the call slot.
    IdentitySwitch,
}

/// Result of [`CallSlot::try_acquire_or_match_with_snapshot`].
///
/// `Matched*` variants report which pending state the held slot was in. The caller asked for
/// `state` (the first argument to `try_acquire_or_match_with_snapshot`) and the held slot was already in a
/// compatible pending state; the variant identifies that held state so the caller can decide
/// whether the match is the same direction (idempotent retry) or the opposite direction
/// (e.g. accepting a peer's incoming prompt while asking for an outgoing slot).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CallSlotAcquireResult {
    /// The slot was idle and is now `state` for `peer`.
    Acquired,
    /// The slot was already pending incoming for `peer`.
    MatchedPendingIncoming,
    /// The slot was already pending outgoing for `peer`.
    MatchedPendingOutgoing,
    /// The slot is held by another call or peer.
    Failed,
}

/// Atomic snapshot of [`CallSlot`] state and ownership captured under a single lock acquisition.
///
/// Callers must use this type when they need to reason about both `state` and `direct_peer`
/// together; split `current()` + `direct_peer()` reads can observe ownership that has already
/// transitioned to a newer call by the time the second read is taken.
///
/// `generation` is a monotonically increasing ownership token: it is bumped every time a new
/// non-idle owner acquires the slot. It is preserved across a matched simultaneous-dial path so
/// that the matched peer observes the same generation it would have observed as the original
/// acquirer. This guarantees that release/reacquire cycles for the same `(state, peer)` pair
/// produce snapshots with different generations, so a stale snapshot cannot accidentally match
/// a newer owner that happens to share the same state and peer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CallSlotSnapshot {
    pub state: CallSlotState,
    pub direct_peer: Option<PublicKey>,
    pub generation: u64,
}

/// The user's acceptance of the peer's offer behind a direct call. It answers nothing
/// once that call no longer holds the slot, so it cannot outlive the call.
#[derive(Clone, Copy)]
struct Acceptance {
    generation: u64,
    offer_id: u64,
    /// The session that answers the offer with it now.
    session: Uuid,
    /// How long the caller may re-drive the offer on another session. Fixed when the
    /// user accepts, and gone once the caller withdraws the offer.
    until: Option<Instant>,
}

/// The peer's offer behind a pending incoming call, for as long as that call rings.
#[derive(Clone, Copy, PartialEq, Eq)]
struct RingingOffer {
    generation: u64,
    offer_id: u64,
}

struct CallSlotInner {
    state: CallSlotState,
    direct_peer: Option<PublicKey>,
    /// Monotonic ownership token; bumped on every transition from idle to a non-idle state
    /// and preserved across simultaneous-dial match.
    generation: u64,
    /// The offer the last incoming call rang for.
    ringing: Option<RingingOffer>,
    /// The last acceptance the user gave.
    acceptance: Option<Acceptance>,
    /// The generation of the last direct call the user hung up on.
    hung_up: Option<u64>,
    /// The generation of the last direct call the frontend heard was connected.
    connected: Option<u64>,
    /// The web build's microphone, from when the call opens it until its audio takes it.
    #[cfg(target_family = "wasm")]
    web_input: Option<WebAudioWrapper>,
}

impl CallSlotInner {
    fn snapshot(&self) -> CallSlotSnapshot {
        CallSlotSnapshot {
            state: self.state,
            direct_peer: self.direct_peer,
            generation: self.generation,
        }
    }

    fn is_owned_by(&self, owner: CallSlotSnapshot) -> bool {
        self.state != CallSlotState::Idle && self.generation == owner.generation
    }

    /// Whether a direct call is pending and nobody has answered its offer. The user's own
    /// call counts, also while it answers an offer of the peer that crossed it.
    fn is_unanswered(&self) -> bool {
        match self.state {
            CallSlotState::PendingOutgoing => true,
            CallSlotState::PendingIncoming => !self.is_accepted(),
            _ => false,
        }
    }

    fn is_accepted(&self) -> bool {
        self.acceptance
            .is_some_and(|acceptance| acceptance.generation == self.generation)
    }

    /// The acceptance of `offer_id`, while the call with `peer` it was given for holds the
    /// slot.
    fn acceptance_of(&mut self, peer: PublicKey, offer_id: u64) -> Option<&mut Acceptance> {
        let live = self.state != CallSlotState::Idle && self.direct_peer == Some(peer);
        let generation = self.generation;
        self.acceptance.as_mut().filter(|acceptance| {
            live && acceptance.generation == generation && acceptance.offer_id == offer_id
        })
    }
}

#[derive(Clone)]
pub struct CallSlot {
    inner: Arc<StdMutex<CallSlotInner>>,
    /// Notified on every release, transition and hang-up.
    released: Arc<Notify>,
}

impl Default for CallSlot {
    fn default() -> Self {
        Self {
            inner: Arc::new(StdMutex::new(CallSlotInner {
                state: CallSlotState::Idle,
                direct_peer: None,
                generation: 0,
                ringing: None,
                acceptance: None,
                hung_up: None,
                connected: None,
                #[cfg(target_family = "wasm")]
                web_input: None,
            })),
            released: Arc::new(Notify::new()),
        }
    }
}

impl CallSlot {
    pub fn current(&self) -> CallSlotState {
        self.inner
            .lock()
            .map(|inner| inner.state)
            .unwrap_or_else(|poisoned| poisoned.into_inner().state)
    }

    /// Returns a consistent snapshot of the slot's state, owning peer, and ownership generation
    /// from one lock acquisition.
    ///
    /// Prefer this over separate `current()` + `direct_peer()` reads whenever both fields are
    /// needed together: a snapshot cannot observe a peer mismatch where the state has been
    /// released and the slot re-acquired by a different call between the two reads. The
    /// `generation` token additionally distinguishes release/reacquire cycles that would
    /// otherwise appear identical (same state, same peer).
    pub fn snapshot(&self) -> Result<CallSlotSnapshot> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
        Ok(inner.snapshot())
    }

    /// Gives `owner` the microphone it opened. The input is closed instead when
    /// `owner` lost the slot while it was opening, or already has one.
    #[cfg(target_family = "wasm")]
    pub(crate) fn install_web_input(
        &self,
        owner: CallSlotSnapshot,
        input: WebAudioWrapper,
    ) -> Result<()> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
        if inner.snapshot() == owner && inner.web_input.is_none() {
            inner.web_input = Some(input);
            return Ok(());
        }
        // Closing the input calls into the browser, so the lock goes first.
        drop(inner);
        drop(input);
        Ok(())
    }

    /// Takes the microphone for `owner`'s audio, if `owner` still holds the slot.
    #[cfg(target_family = "wasm")]
    pub(crate) fn take_web_input(
        &self,
        owner: CallSlotSnapshot,
    ) -> Result<Option<WebAudioWrapper>> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
        if inner.snapshot() != owner {
            return Ok(None);
        }
        Ok(inner.web_input.take())
    }

    #[cfg(target_family = "wasm")]
    pub(crate) fn web_input_sample_rate(&self) -> Result<Option<u32>> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
        Ok(inner
            .web_input
            .as_ref()
            .map(|input| input.sample_rate as u32))
    }

    /// Returns the slot to idle, closes a microphone no audio took, and wakes the waiters.
    fn return_to_idle(&self, mut inner: MutexGuard<'_, CallSlotInner>) {
        inner.state = CallSlotState::Idle;
        inner.direct_peer = None;
        #[cfg(target_family = "wasm")]
        let input = inner.web_input.take();
        // Closing the input calls into the browser, so the lock goes first.
        drop(inner);
        #[cfg(target_family = "wasm")]
        drop(input);
        self.released.notify_waiters();
    }

    /// Atomically claims the slot from idle, or confirms it is already compatible for `peer`.
    ///
    /// Succeeds when:
    /// - the slot is idle and becomes `state` for `peer`, or
    /// - `state` is a pending direct-call state and the slot is already pending for
    ///   the same `peer` (including simultaneous dial).
    ///
    /// On `Acquired` the ownership generation is bumped so a stale snapshot from a prior
    /// owner can never match this new acquisition. On `Matched*` the existing generation is
    /// preserved so the matched peer observes the same ownership token the original acquirer
    /// would have used. The `Matched*` variant reports the held pending state, so callers
    /// that asked for `PendingOutgoing` can distinguish a same-peer retry
    /// (`MatchedPendingOutgoing`, idempotent) from accepting a peer's incoming prompt
    /// (`MatchedPendingIncoming`).
    ///
    /// Also returns the exact snapshot of either the newly acquired or the matched
    /// state. Callers decide whether matched state represents releasable ownership
    /// for their protocol path.
    ///
    /// The snapshot is taken under the same lock hold as the acquisition or match,
    /// so a later transition (for example a handshake moving the slot to active,
    /// which preserves the generation) cannot leak into it. A caller that releases
    /// against the snapshot it received here therefore never releases a call this
    /// call did not observe; a snapshot read later could.
    pub(crate) fn try_acquire_or_match_with_snapshot(
        &self,
        state: CallSlotState,
        peer: PublicKey,
    ) -> Result<(CallSlotAcquireResult, Option<CallSlotSnapshot>)> {
        self.acquire_or_match(state, peer, None)
    }

    /// As [`Self::try_acquire_or_match_with_snapshot`]. A newly acquired incoming call
    /// also records the `offer_id` it rings for.
    fn acquire_or_match(
        &self,
        state: CallSlotState,
        peer: PublicKey,
        offer_id: Option<u64>,
    ) -> Result<(CallSlotAcquireResult, Option<CallSlotSnapshot>)> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
        if let Some(matched) =
            Self::matched_pending_for_peer(state, inner.state, peer, inner.direct_peer)
        {
            return Ok((
                matched,
                Some(CallSlotSnapshot {
                    state: inner.state,
                    direct_peer: inner.direct_peer,
                    generation: inner.generation,
                }),
            ));
        }

        if inner.state == CallSlotState::Idle {
            inner.state = state;
            inner.direct_peer = Some(peer);
            inner.generation = inner.generation.wrapping_add(1);
            let generation = inner.generation;
            inner.ringing = offer_id.map(|offer_id| RingingOffer {
                generation,
                offer_id,
            });
            // Capture the ownership snapshot under the same lock that performed the
            // acquisition. A release keyed on this snapshot can never match a state
            // that a concurrent caller transitioned to after this method returned.
            let snapshot = CallSlotSnapshot {
                state: inner.state,
                direct_peer: inner.direct_peer,
                generation: inner.generation,
            };
            return Ok((CallSlotAcquireResult::Acquired, Some(snapshot)));
        }

        Ok((CallSlotAcquireResult::Failed, None))
    }

    /// Returns the [`CallSlotAcquireResult::Matched*`] variant for the held pending state when
    /// `state` is a pending direct-call state and the slot is already compatible for `peer`,
    /// otherwise `None`. Reports the held state so callers can distinguish a same-direction
    /// retry from a cross-direction (e.g. simultaneous-dial) match.
    fn matched_pending_for_peer(
        state: CallSlotState,
        current: CallSlotState,
        peer: PublicKey,
        direct_peer: Option<PublicKey>,
    ) -> Option<CallSlotAcquireResult> {
        if direct_peer != Some(peer) {
            return None;
        }

        match (state, current) {
            (CallSlotState::PendingOutgoing, CallSlotState::PendingOutgoing) => {
                Some(CallSlotAcquireResult::MatchedPendingOutgoing)
            }
            (CallSlotState::PendingIncoming, CallSlotState::PendingIncoming) => {
                Some(CallSlotAcquireResult::MatchedPendingIncoming)
            }
            (CallSlotState::PendingIncoming, CallSlotState::PendingOutgoing)
            | (CallSlotState::PendingOutgoing, CallSlotState::PendingIncoming) => {
                // Cross-direction match: report the held state (the slot the call will run
                // against) so the caller can decide whether to notify.
                match current {
                    CallSlotState::PendingIncoming => {
                        Some(CallSlotAcquireResult::MatchedPendingIncoming)
                    }
                    CallSlotState::PendingOutgoing => {
                        Some(CallSlotAcquireResult::MatchedPendingOutgoing)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Makes the pending call with `peer` the active one. A call the user hung up on stays
    /// pending, because only its end is left.
    pub(crate) fn activate_direct_call(&self, peer: PublicKey) -> Result<Option<CallSlotSnapshot>> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
        if matches!(
            inner.state,
            CallSlotState::PendingIncoming | CallSlotState::PendingOutgoing
        ) && inner.direct_peer == Some(peer)
            && inner.hung_up != Some(inner.generation)
        {
            inner.state = CallSlotState::ActiveDirect;
            Ok(Some(CallSlotSnapshot {
                state: inner.state,
                direct_peer: inner.direct_peer,
                generation: inner.generation,
            }))
        } else {
            Ok(None)
        }
    }

    /// Records that the user accepted `peer`'s `offer_id` on `session`, which the call
    /// `owner` answers. The frontend shows an accepted incoming call from here on, so only
    /// the negotiation that answers it may release the slot, and reports the end. Returns
    /// `false` when `owner` had already lost the slot.
    pub(crate) fn accept(
        &self,
        owner: CallSlotSnapshot,
        peer: PublicKey,
        offer_id: u64,
        session: Uuid,
        until: Option<Instant>,
    ) -> Result<bool> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
        if !inner.is_owned_by(owner) || inner.direct_peer != Some(peer) {
            return Ok(false);
        }
        inner.acceptance = Some(Acceptance {
            generation: owner.generation,
            offer_id,
            session,
            until,
        });
        Ok(true)
    }

    /// Whether the slot is pending for an offer from `peer` that the user accepted.
    pub(crate) fn is_accepted_from(&self, peer: PublicKey) -> Result<bool> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
        Ok(inner.state == CallSlotState::PendingIncoming
            && inner.direct_peer == Some(peer)
            && inner.is_accepted())
    }

    /// The session that answers `offer_id` with the user's acceptance now, and until when
    /// another one may take it over.
    pub(crate) fn acceptance(
        &self,
        peer: PublicKey,
        offer_id: u64,
    ) -> Result<Option<(Uuid, Option<Instant>)>> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
        Ok(inner
            .acceptance_of(peer, offer_id)
            .map(|acceptance| (acceptance.session, acceptance.until)))
    }

    /// Whether `session` may answer `peer`'s `offer_id` with the acceptance the user gave
    /// on another session. One session cannot use it twice, and none can after the user
    /// hung up.
    pub(crate) fn can_carry_acceptance(
        &self,
        peer: PublicKey,
        offer_id: u64,
        session: Uuid,
    ) -> Result<bool> {
        let carriable = matches!(
            self.acceptance(peer, offer_id)?,
            Some((held, Some(until))) if held != session && Instant::now() < until
        );
        Ok(carriable && !self.is_hung_up(self.snapshot()?))
    }

    /// Hands the acceptance of `offer_id` to `session`, on which the caller re-drove it.
    /// Returns whether there was one it may use.
    pub(crate) fn carry_acceptance(
        &self,
        peer: PublicKey,
        offer_id: u64,
        session: Uuid,
    ) -> Result<bool> {
        if !self.can_carry_acceptance(peer, offer_id, session)? {
            return Ok(false);
        }
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
        let Some(acceptance) = inner.acceptance_of(peer, offer_id) else {
            return Ok(false);
        };
        acceptance.session = session;
        Ok(true)
    }

    /// Keeps every other session from answering `offer_id`, or any offer of `peer` without
    /// one: the caller withdrew it, or the contact is gone.
    pub(crate) fn withdraw_acceptance(&self, peer: PublicKey, offer_id: Option<u64>) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if inner.direct_peer == Some(peer)
            && let Some(acceptance) = inner.acceptance.as_mut()
            && offer_id.is_none_or(|offer_id| offer_id == acceptance.offer_id)
        {
            acceptance.until = None;
        }
    }

    /// Records that the call `owner` connected. Returns `false` for a call that resumed on
    /// another session, which the frontend already shows as connected.
    pub(crate) fn mark_connected(&self, owner: CallSlotSnapshot) -> bool {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.connected.replace(owner.generation) != Some(owner.generation)
    }

    /// Records that the user hung up on the call `owner`, in whatever state it is now,
    /// and returns that state. The hang-up belongs to the call, so it reaches whichever
    /// session carries it. Returns `None` when the call is already over.
    pub(crate) fn hang_up(&self, owner: CallSlotSnapshot) -> Result<Option<CallSlotSnapshot>> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
        if !inner.is_owned_by(owner) {
            return Ok(None);
        }
        inner.hung_up = Some(owner.generation);
        let current = inner.snapshot();
        drop(inner);
        self.released.notify_waiters();
        Ok(Some(current))
    }

    /// Whether the user hung up on the call `owner`, which may be over by now.
    pub(crate) fn is_hung_up(&self, owner: CallSlotSnapshot) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .hung_up
            == Some(owner.generation)
    }

    /// Resolves once the user hung up on the call with `peer` that owns the slot, and
    /// returns that call.
    pub(crate) async fn hang_up_requested(&self, peer: PublicKey) -> CallSlotSnapshot {
        loop {
            let changed = self.released.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let current = {
                let inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                inner.snapshot()
            };
            if current.state != CallSlotState::Idle
                && current.direct_peer == Some(peer)
                && self.is_hung_up(current)
            {
                return current;
            }
            changed.await;
        }
    }

    /// Moves the slot to `state` under the same generation if `expected` still owns
    /// it, and returns the new snapshot. A call the user hung up on stays where it is,
    /// because only its end is left.
    pub(crate) fn transition_if_match(
        &self,
        expected: CallSlotSnapshot,
        state: CallSlotState,
    ) -> Result<Option<CallSlotSnapshot>> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
        if inner.snapshot() != expected || inner.hung_up == Some(expected.generation) {
            return Ok(None);
        }
        inner.state = state;
        drop(inner);
        self.released.notify_waiters();
        Ok(Some(CallSlotSnapshot { state, ..expected }))
    }

    /// Waits until the slot is no longer exactly `expected`, whether it was
    /// released or moved to another state.
    pub(crate) async fn wait_for_change(&self, expected: CallSlotSnapshot) -> Result<()> {
        loop {
            let changed = self.released.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.snapshot()? != expected {
                return Ok(());
            }
            changed.await;
        }
    }

    pub(crate) fn release(&self) -> Result<()> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
        self.return_to_idle(inner);
        Ok(())
    }

    /// Waits until the owner represented by [expected] has released the slot.
    /// A newer generation also proves that this owner released before replacement.
    pub async fn wait_for_release(&self, expected: CallSlotSnapshot) -> Result<()> {
        loop {
            let released = self.released.notified();
            tokio::pin!(released);
            released.as_mut().enable();
            let current = self.snapshot()?;
            if current.state == CallSlotState::Idle || current.generation != expected.generation {
                return Ok(());
            }
            released.await;
        }
    }

    /// Releases the slot only if the current state, peer, and generation still match `expected`.
    ///
    /// Use this after observing a [`CallSlotSnapshot`] for `expected` to avoid the classic
    /// "release a newer call's slot" race: between snapshotting and releasing, another path
    /// may have already released and re-acquired the slot for a different call. The
    /// generation check additionally guards against release/reacquire cycles that reuse the
    /// same `(state, peer)` pair — a stale snapshot from the prior owner will not match the
    /// post-reacquire slot.
    pub(crate) fn release_if_match(&self, expected: CallSlotSnapshot) -> Result<bool> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
        if inner.state == expected.state
            && inner.direct_peer == expected.direct_peer
            && inner.generation == expected.generation
        {
            self.return_to_idle(inner);
            Ok(true)
        } else {
            warn!(
                event = "call_slot_release_skipped_snapshot_mismatch",
                ?expected,
                actual.state = ?inner.state,
                actual.direct_peer = ?inner.direct_peer,
                actual.generation = inner.generation
            );
            Ok(false)
        }
    }

    /// Atomically claims the call slot from idle, capturing the ownership
    /// snapshot under the same lock so a release keyed on the snapshot cannot
    /// race with a state transition that happens between a separate
    /// `try_acquire` + `snapshot()` pair.
    ///
    /// Used by identity-switch begin to acquire the `IdentitySwitch` gate and
    /// capture the snapshot in one operation. Returns `Ok(Some(snapshot))`
    /// when the slot moved from idle to `state`, `Ok(None)` when the slot was
    /// not idle so begin can surface `ManagerRestartDuringCall`.
    pub(crate) fn try_acquire_with_snapshot(
        &self,
        state: CallSlotState,
    ) -> Result<Option<CallSlotSnapshot>> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
        if inner.state == CallSlotState::Idle {
            inner.state = state;
            inner.direct_peer = None;
            inner.generation = inner.generation.wrapping_add(1);
            Ok(Some(CallSlotSnapshot {
                state: inner.state,
                direct_peer: None,
                generation: inner.generation,
            }))
        } else {
            Ok(None)
        }
    }

    /// Ends the call `owner` if it still holds the slot. Returns whether the caller has to
    /// tell the frontend: whoever releases a call reports its end, so it is reported once,
    /// and a user who hung up needs no notice of it.
    pub(crate) fn end(&self, owner: CallSlotSnapshot) -> Result<bool> {
        Ok(self.release_if_match(owner)? && !self.is_hung_up(owner))
    }

    /// Ends a pending call nobody has answered, only the one with `peer` if given. An
    /// accepted call (see [`Self::accept`]), an active one and every other owner keep the
    /// slot. Returns whether the caller has to tell the frontend, as [`Self::end`] does. An
    /// unanswered prompt closes by itself, so that is only for the user's own call.
    pub(crate) fn end_unanswered(&self, peer: Option<PublicKey>) -> Result<bool> {
        let pending = {
            let inner = self
                .inner
                .lock()
                .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
            if !inner.is_unanswered() || (peer.is_some() && inner.direct_peer != peer) {
                return Ok(false);
            }
            inner.snapshot()
        };
        Ok(self.end(pending)? && pending.state == CallSlotState::PendingOutgoing)
    }

    /// Releases the incoming call `owner` if the user has still not answered it. Returns
    /// whether this did. The user never saw it as a call, so nobody has to hear of it.
    pub(crate) fn release_ringing(&self, owner: CallSlotSnapshot) -> Result<bool> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| ErrorKind::Poison("call slot mutex poisoned"))?;
        let ringing = inner.snapshot() == owner && inner.is_unanswered();
        if ringing {
            self.return_to_idle(inner);
        }
        Ok(ringing)
    }

    /// Releases the call that rings for `peer`'s `offer_id`, which the caller withdrew,
    /// whichever session still handles its prompt.
    pub(crate) fn withdraw_ringing(&self, peer: PublicKey, offer_id: u64) {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let ringing = RingingOffer {
            generation: inner.generation,
            offer_id,
        };
        if inner.state == CallSlotState::PendingIncoming
            && inner.direct_peer == Some(peer)
            && inner.ringing == Some(ringing)
            && inner.is_unanswered()
        {
            self.return_to_idle(inner);
        }
    }
}

/// Early slot-acquisition decision for an incoming `Hello`.
pub(crate) enum IncomingSlotDecision {
    /// Peer room hash matches ours; proceed without acquiring a direct-call slot.
    RoomMatch,
    /// Peer wants a room call but we are not in that room; `Reject` already sent.
    RejectedNotInRoom,
    /// Direct-call slot is busy; `Busy` already sent.
    Busy,
    /// Session is no longer the directory's current entry for the peer (collision-replacement
    /// loser or drained with its iteration); NO wire response is sent. The dialer is
    /// informed via connection teardown: a fresh replacement session (if any) owns
    /// its own connection and serves the dialer there; if no fresh session exists,
    /// the connection was closed in `acquire_incoming_call_slot` so the dialer
    /// observes a transport close rather than waiting for a `HelloAck` that will
    /// never come.
    StaleSession,
    Acquired {
        slot: PendingDirectCallSlot,
        /// The user already accepted this offer on a session this one replaced.
        accepted: bool,
    },
}

pub(crate) enum OutgoingSlotDecision {
    Acquired(PendingDirectCallSlot),
    Busy,
    StaleSession,
    SessionStopped,
}

/// Owns a direct-call pending slot from acquisition until handshake entry or explicit release.
///
/// Incoming negotiation takes over a matched incoming generation when its session is current;
/// an incoming match against pending outgoing remains owned by the simultaneous dial. Outgoing
/// negotiation may release either matched pending state through the exact captured generation.
/// The handshake path does not release the slot; it transitions the slot to active.
pub(crate) struct PendingDirectCallSlot {
    call_slot: CallSlot,
    release_snapshot: Option<CallSlotSnapshot>,
    release_if_session_absent: bool,
}

impl PendingDirectCallSlot {
    /// Acquires or matches an incoming direct-call pending slot for `peer`.
    pub(crate) fn try_acquire_incoming(
        call_slot: &CallSlot,
        peer: PublicKey,
        offer_id: u64,
    ) -> Result<Option<Self>> {
        let (result, snapshot) =
            call_slot.acquire_or_match(CallSlotState::PendingIncoming, peer, Some(offer_id))?;
        match result {
            CallSlotAcquireResult::Acquired | CallSlotAcquireResult::MatchedPendingIncoming => {
                Ok(Some(Self {
                    call_slot: call_slot.clone(),
                    release_snapshot: snapshot,
                    release_if_session_absent: true,
                }))
            }
            // In simultaneous dial, outgoing negotiation still owns the matching generation.
            CallSlotAcquireResult::MatchedPendingOutgoing => Ok(Some(Self {
                call_slot: call_slot.clone(),
                release_snapshot: None,
                release_if_session_absent: false,
            })),
            CallSlotAcquireResult::Failed => Ok(None),
        }
    }

    /// Takes over the slot of a held call that its caller re-drove.
    pub(crate) fn resumed(call_slot: &CallSlot, pending: CallSlotSnapshot) -> Self {
        Self {
            call_slot: call_slot.clone(),
            release_snapshot: Some(pending),
            release_if_session_absent: true,
        }
    }

    /// Acquires or matches an outgoing direct-call pending slot for `peer`.
    pub(crate) fn try_acquire_outgoing(
        call_slot: &CallSlot,
        peer: PublicKey,
    ) -> Result<Option<Self>> {
        let (result, snapshot) =
            call_slot.try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer)?;
        match result {
            CallSlotAcquireResult::Acquired
            | CallSlotAcquireResult::MatchedPendingIncoming
            | CallSlotAcquireResult::MatchedPendingOutgoing => Ok(Some(Self {
                call_slot: call_slot.clone(),
                release_snapshot: snapshot,
                release_if_session_absent: false,
            })),
            CallSlotAcquireResult::Failed => Ok(None),
        }
    }

    pub(crate) fn release_snapshot(&self) -> Option<CallSlotSnapshot> {
        self.release_snapshot
    }

    pub(crate) fn can_release_if_session_absent(&self) -> bool {
        self.release_if_session_absent
    }

    /// Releases the pending slot when negotiation fails before handshake. Returns whether
    /// that ended a call the frontend has to hear about (see [`CallSlot::end`]).
    pub(crate) fn release(self) -> Result<bool> {
        match self.release_snapshot {
            Some(owner) => self.call_slot.end(owner),
            None => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CallSlot, CallSlotAcquireResult, CallSlotSnapshot, CallSlotState, PendingDirectCallSlot,
    };
    use crate::internal::Result;
    use iroh::{PublicKey, SecretKey};
    use std::time::Duration;
    use tokio::time::Instant;
    use uuid::Uuid;

    const OFFER: u64 = 0x5f3a_9c1e_d2b4_8e07;
    const ACCEPTANCE_WINDOW: Duration = Duration::from_secs(10);

    impl CallSlot {
        /// Puts an idle slot straight into `state`, for tests that start from it.
        pub(crate) fn try_acquire(
            &self,
            state: CallSlotState,
            peer: Option<PublicKey>,
        ) -> Result<bool> {
            let mut inner = self.inner.lock().unwrap();
            if inner.state != CallSlotState::Idle {
                return Ok(false);
            }
            inner.state = state;
            inner.direct_peer = peer;
            inner.generation = inner.generation.wrapping_add(1);
            Ok(true)
        }

        fn try_transition(&self, from: CallSlotState, to: CallSlotState) -> bool {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if inner.state == from {
                inner.state = to;
                true
            } else {
                false
            }
        }
    }

    #[test]
    fn call_slot_acquire_and_release() {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();

        assert!(
            slot.try_acquire(CallSlotState::PendingOutgoing, Some(peer))
                .unwrap()
        );
        assert_eq!(slot.current(), CallSlotState::PendingOutgoing);
        assert_eq!(slot.snapshot().unwrap().direct_peer, Some(peer));
        assert!(
            !slot
                .try_acquire(CallSlotState::PendingIncoming, Some(peer))
                .unwrap()
        );

        slot.release().unwrap();
        assert_eq!(slot.current(), CallSlotState::Idle);
        assert_eq!(slot.snapshot().unwrap().direct_peer, None);
    }

    #[test]
    fn call_slot_transition_pending_to_active() {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();

        assert!(
            slot.try_acquire(CallSlotState::PendingIncoming, Some(peer))
                .unwrap()
        );
        assert!(slot.try_transition(CallSlotState::PendingIncoming, CallSlotState::ActiveDirect));
        assert_eq!(slot.current(), CallSlotState::ActiveDirect);
        assert_eq!(slot.snapshot().unwrap().direct_peer, Some(peer));
    }

    #[test]
    fn call_slot_end_unanswered_ends_only_the_call_with_the_peer() {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        let other = SecretKey::generate().public();

        assert!(
            slot.try_acquire(CallSlotState::PendingOutgoing, Some(peer))
                .unwrap()
        );
        assert!(!slot.end_unanswered(Some(other)).unwrap());
        assert_eq!(slot.current(), CallSlotState::PendingOutgoing);

        assert!(slot.end_unanswered(Some(peer)).unwrap());
        assert_eq!(slot.current(), CallSlotState::Idle);
    }

    #[tokio::test]
    async fn call_slot_wait_for_release_confirms_owner_release() {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        assert!(
            slot.try_acquire(CallSlotState::PendingOutgoing, Some(peer))
                .unwrap()
        );
        let owner = slot.snapshot().unwrap();
        let waiter = {
            let slot = slot.clone();
            tokio::spawn(async move { slot.wait_for_release(owner).await })
        };

        tokio::task::yield_now().await;
        slot.release().unwrap();

        waiter.await.unwrap().unwrap();
    }

    /// The frontend hears the end of the user's own call. An unanswered prompt closes by
    /// itself, and a user who hung up needs no notice.
    #[test]
    fn call_slot_end_unanswered_reports_only_the_users_own_call() {
        for (state, hung_up, reported) in [
            (CallSlotState::PendingIncoming, false, false),
            (CallSlotState::PendingOutgoing, false, true),
            (CallSlotState::PendingOutgoing, true, false),
        ] {
            let slot = CallSlot::default();
            let peer = SecretKey::generate().public();
            assert!(slot.try_acquire(state, Some(peer)).unwrap());
            if hung_up {
                slot.hang_up(slot.snapshot().unwrap()).unwrap();
            }

            assert_eq!(slot.end_unanswered(None).unwrap(), reported);
            assert_eq!(slot.current(), CallSlotState::Idle);
            assert_eq!(slot.snapshot().unwrap().direct_peer, None);
        }
    }

    #[test]
    fn call_slot_end_unanswered_leaves_active_direct_untouched() {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();

        assert!(
            slot.try_acquire(CallSlotState::ActiveDirect, Some(peer))
                .unwrap()
        );
        assert!(!slot.end_unanswered(None).unwrap());
        assert_eq!(slot.current(), CallSlotState::ActiveDirect);
        assert_eq!(slot.snapshot().unwrap().direct_peer, Some(peer));
    }

    #[test]
    fn call_slot_end_unanswered_leaves_room_call_untouched() {
        let slot = CallSlot::default();

        assert!(slot.try_acquire(CallSlotState::RoomCall, None).unwrap());
        assert!(!slot.end_unanswered(None).unwrap());
        assert_eq!(slot.current(), CallSlotState::RoomCall);
        assert_eq!(slot.snapshot().unwrap().direct_peer, None);
    }

    #[test]
    fn call_slot_end_unanswered_leaves_audio_test_untouched() {
        let slot = CallSlot::default();

        assert!(slot.try_acquire(CallSlotState::AudioTest, None).unwrap());
        assert!(!slot.end_unanswered(None).unwrap());
        assert_eq!(slot.current(), CallSlotState::AudioTest);
        assert_eq!(slot.snapshot().unwrap().direct_peer, None);
    }

    #[test]
    fn call_slot_end_unanswered_on_idle_is_noop() {
        let slot = CallSlot::default();
        assert!(!slot.end_unanswered(None).unwrap());
        assert_eq!(slot.current(), CallSlotState::Idle);
    }

    #[test]
    fn call_slot_try_acquire_or_match_from_idle() {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();

        assert_eq!(
            slot.try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer)
                .unwrap()
                .0,
            CallSlotAcquireResult::Acquired
        );
        assert_eq!(slot.current(), CallSlotState::PendingOutgoing);
    }

    #[test]
    fn call_slot_try_acquire_or_match_same_pending_state_matches() {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();

        assert!(
            slot.try_acquire(CallSlotState::PendingOutgoing, Some(peer))
                .unwrap()
        );
        assert_eq!(
            slot.try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer)
                .unwrap()
                .0,
            CallSlotAcquireResult::MatchedPendingOutgoing
        );

        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        assert!(
            slot.try_acquire(CallSlotState::PendingIncoming, Some(peer))
                .unwrap()
        );
        assert_eq!(
            slot.try_acquire_or_match_with_snapshot(CallSlotState::PendingIncoming, peer)
                .unwrap()
                .0,
            CallSlotAcquireResult::MatchedPendingIncoming
        );
    }

    #[test]
    fn call_slot_try_acquire_or_match_incoming_matches_existing_outgoing() {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();

        assert!(
            slot.try_acquire(CallSlotState::PendingOutgoing, Some(peer))
                .unwrap()
        );
        let before = slot.snapshot().unwrap();
        // held state is reported by the matched variant so the caller can decide whether to
        // notify on top of an already-pending outgoing request.
        assert_eq!(
            slot.try_acquire_or_match_with_snapshot(CallSlotState::PendingIncoming, peer)
                .unwrap()
                .0,
            CallSlotAcquireResult::MatchedPendingOutgoing
        );
        let after = slot.snapshot().unwrap();
        assert_eq!(after, before);
        assert_eq!(after.state, CallSlotState::PendingOutgoing);
        assert_eq!(after.direct_peer, Some(peer));
    }

    #[test]
    fn call_slot_try_acquire_or_match_outgoing_matches_existing_incoming() {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();

        assert!(
            slot.try_acquire(CallSlotState::PendingIncoming, Some(peer))
                .unwrap()
        );
        let before = slot.snapshot().unwrap();
        // held state is reported by the matched variant so the caller can distinguish
        // "accept the incoming prompt" (MatchedPendingIncoming) from a same-direction retry.
        assert_eq!(
            slot.try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer)
                .unwrap()
                .0,
            CallSlotAcquireResult::MatchedPendingIncoming
        );
        let after = slot.snapshot().unwrap();
        assert_eq!(after, before);
        assert_eq!(after.state, CallSlotState::PendingIncoming);
        assert_eq!(after.direct_peer, Some(peer));
    }

    #[test]
    fn call_slot_try_acquire_or_match_fails_when_busy() {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        let other = SecretKey::generate().public();

        assert!(
            slot.try_acquire(CallSlotState::PendingOutgoing, Some(peer))
                .unwrap()
        );
        assert_eq!(
            slot.try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, other)
                .unwrap()
                .0,
            CallSlotAcquireResult::Failed
        );
    }

    #[test]
    fn call_slot_try_acquire_or_match_different_peer_pending_direct_fails() {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        let other = SecretKey::generate().public();

        assert!(
            slot.try_acquire(CallSlotState::PendingIncoming, Some(peer))
                .unwrap()
        );
        let before = slot.snapshot().unwrap();
        assert_eq!(
            slot.try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, other)
                .unwrap()
                .0,
            CallSlotAcquireResult::Failed
        );
        assert_eq!(slot.snapshot().unwrap(), before);
    }

    #[test]
    fn call_slot_try_acquire_or_match_does_not_match_active_room_or_audio_test() {
        let peer = SecretKey::generate().public();

        for state in [
            CallSlotState::ActiveDirect,
            CallSlotState::RoomCall,
            CallSlotState::AudioTest,
        ] {
            let slot = CallSlot::default();
            assert!(slot.try_acquire(state, Some(peer)).unwrap());
            let before = slot.snapshot().unwrap();

            assert_eq!(
                slot.try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer)
                    .unwrap()
                    .0,
                CallSlotAcquireResult::Failed,
                "{state:?} must not match a pending outgoing request"
            );
            assert_eq!(slot.snapshot().unwrap(), before);
        }
    }

    /// A slot whose incoming call the user accepted on `session`.
    fn accepted_call(session: Uuid) -> (CallSlot, PublicKey, CallSlotSnapshot) {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        assert!(
            slot.try_acquire(CallSlotState::PendingIncoming, Some(peer))
                .unwrap()
        );
        let owner = slot.snapshot().unwrap();
        let until = Instant::now() + ACCEPTANCE_WINDOW;
        assert!(
            slot.accept(owner, peer, OFFER, session, Some(until))
                .unwrap()
        );
        (slot, peer, owner)
    }

    #[test]
    fn an_acceptance_carries_over_to_each_replacement_once() {
        let (accepted_on, replacement, next) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let (slot, peer, _) = accepted_call(accepted_on);

        assert!(
            !slot.carry_acceptance(peer, OFFER, accepted_on).unwrap(),
            "the session the user accepted on has already used the acceptance"
        );
        assert!(slot.carry_acceptance(peer, OFFER, replacement).unwrap());
        assert!(
            !slot.carry_acceptance(peer, OFFER, replacement).unwrap(),
            "a replay on the replacement must ask the user"
        );
        assert!(slot.carry_acceptance(peer, OFFER, next).unwrap());
        let another = Uuid::new_v4();
        assert!(!slot.carry_acceptance(peer, OFFER + 1, another).unwrap());
        let other = SecretKey::generate().public();
        assert!(!slot.carry_acceptance(other, OFFER, another).unwrap());
    }

    #[test]
    fn an_acceptance_ends_with_its_call_a_hang_up_or_a_withdrawal() {
        let end: [fn(&CallSlot, PublicKey, CallSlotSnapshot); 5] = [
            |slot, _, owner| assert!(slot.end(owner).unwrap()),
            |slot, peer, owner| {
                assert!(slot.end(owner).unwrap());
                assert!(
                    slot.try_acquire(CallSlotState::PendingIncoming, Some(peer))
                        .unwrap()
                );
            },
            |slot, _, owner| assert!(slot.hang_up(owner).unwrap().is_some()),
            |slot, peer, _| slot.withdraw_acceptance(peer, Some(OFFER)),
            |slot, peer, _| slot.withdraw_acceptance(peer, None),
        ];
        for end in end {
            let (slot, peer, owner) = accepted_call(Uuid::new_v4());
            assert!(
                slot.can_carry_acceptance(peer, OFFER, Uuid::new_v4())
                    .unwrap()
            );

            end(&slot, peer, owner);

            assert!(!slot.carry_acceptance(peer, OFFER, Uuid::new_v4()).unwrap());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_acceptance_expires_from_the_first_answer_however_often_it_is_carried() {
        let (slot, peer, _) = accepted_call(Uuid::new_v4());

        tokio::time::advance(ACCEPTANCE_WINDOW / 2).await;
        assert!(slot.carry_acceptance(peer, OFFER, Uuid::new_v4()).unwrap());
        tokio::time::advance(ACCEPTANCE_WINDOW / 2).await;

        assert!(!slot.carry_acceptance(peer, OFFER, Uuid::new_v4()).unwrap());
    }

    /// Every path into a call activates the slot, so none can start one the user hung up on.
    #[test]
    fn call_slot_does_not_activate_a_call_the_user_hung_up_on() {
        for state in [
            CallSlotState::PendingIncoming,
            CallSlotState::PendingOutgoing,
        ] {
            let slot = CallSlot::default();
            let peer = SecretKey::generate().public();
            assert!(slot.try_acquire(state, Some(peer)).unwrap());
            slot.hang_up(slot.snapshot().unwrap()).unwrap();

            assert_eq!(slot.activate_direct_call(peer).unwrap(), None);
            assert_eq!(slot.current(), state);

            slot.release().unwrap();
            assert!(slot.try_acquire(state, Some(peer)).unwrap());
            assert!(slot.activate_direct_call(peer).unwrap().is_some());
        }
    }

    #[test]
    fn call_slot_activates_pending_direct_call_for_peer() {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();

        assert!(
            slot.try_acquire(CallSlotState::PendingOutgoing, Some(peer))
                .unwrap()
        );
        assert!(slot.activate_direct_call(peer).unwrap().is_some());
        assert_eq!(slot.current(), CallSlotState::ActiveDirect);
    }

    #[test]
    fn call_slot_try_acquire_or_match_never_matches_after_ownership_lost() {
        use std::sync::Arc;
        use std::sync::Barrier;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc;
        use std::thread;
        use std::time::Duration;

        // The refactor this test guards against must keep `try_acquire_or_match_with_snapshot` from
        // returning `Matched*` for a peer that has already released the slot, even when
        // a competing thread is racing to release and re-acquire it for a different
        // peer.
        //
        // The observer thread waits until the releaser has *committed* peer_b as
        // the new owner — meaning the releaser's `try_acquire(peer_b)` has
        // already returned `true` — and only then evaluates
        // `try_acquire_or_match_with_snapshot` for peer_a. A `Matched*` here would mean the
        // ownership transition from peer_a to peer_b was lost — the exact
        // regression this test guards against.
        //
        // To make this a real concurrent race rather than a serial correctness
        // check, the releaser and observer both start at a barrier and the
        // releaser's start-up is jittered per iteration so the scheduler
        // exercises different timings across the 1024 iterations. The
        // observer's single post-signal call is the one that asserts the
        // invariant: a `Matched*` after peer_b has taken the slot is a bug.
        const ITERATIONS: usize = 1024;

        let slot = Arc::new(CallSlot::default());
        let peer_a = SecretKey::generate().public();
        let peer_b = SecretKey::generate().public();

        for iteration in 0..ITERATIONS {
            // Reset the slot: each iteration must start from a clean state where peer_a
            // is the only owner, otherwise we cannot attribute a `Matched*` to a lost
            // ownership transition.
            assert_eq!(slot.current(), CallSlotState::Idle);
            assert_eq!(slot.snapshot().unwrap().direct_peer, None);

            assert!(
                slot.try_acquire(CallSlotState::PendingOutgoing, Some(peer_a))
                    .unwrap()
            );

            let start_barrier = Arc::new(Barrier::new(2));
            let observer_matched = Arc::new(AtomicBool::new(false));
            let (peer_b_tx, peer_b_rx) = mpsc::channel();

            // Releaser thread: release the slot and re-acquire it for peer_b.
            // The jitter varies the timing so different iterations exercise
            // different interleavings with the observer's barrier release.
            let releaser_slot = Arc::clone(&slot);
            let releaser_barrier = Arc::clone(&start_barrier);
            let releaser = thread::spawn(move || {
                releaser_barrier.wait();
                // Vary the delay so the interleaving changes between iterations.
                // Even a tiny jitter is enough to break any fixed ordering the
                // scheduler might otherwise settle into.
                let jitter_nanos = (iteration as u64 * 37) % 200;
                if jitter_nanos > 0 {
                    thread::sleep(Duration::from_nanos(jitter_nanos));
                }
                releaser_slot.release().unwrap();
                let reacquired = releaser_slot
                    .try_acquire(CallSlotState::PendingOutgoing, Some(peer_b))
                    .unwrap();
                assert!(
                    reacquired,
                    "iteration {iteration}: releaser failed to reclaim the slot for peer_b \
                     after peer_a released; another caller must have stolen it"
                );
                // Signal the observer that peer_b now owns the slot. Any
                // subsequent `try_acquire_or_match_with_snapshot(peer_a)` call must
                // observe peer_b's ownership and return `Failed`.
                peer_b_tx.send(()).unwrap();
            });

            // Observer thread: wait until peer_b has committed, then call
            // `try_acquire_or_match_with_snapshot` for the old owner peer_a. The result must
            // be `Failed` because the slot is now owned by peer_b. A `Matched*`
            // here would mean the ownership transition from peer_a to peer_b
            // was lost — the exact regression this test guards against.
            let observer_slot = Arc::clone(&slot);
            let observer_out = Arc::clone(&observer_matched);
            let observer_barrier = Arc::clone(&start_barrier);
            let observer = thread::spawn(move || {
                observer_barrier.wait();
                // Block until the releaser has committed peer_b as the owner.
                // This is the synchronization that turns the test into a real
                // check of the named invariant: peer_a's call is evaluated
                // after peer_b has definitely taken the slot.
                peer_b_rx.recv().unwrap();
                let result = observer_slot
                    .try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer_a)
                    .unwrap()
                    .0;
                if matches!(
                    result,
                    CallSlotAcquireResult::MatchedPendingIncoming
                        | CallSlotAcquireResult::MatchedPendingOutgoing
                ) {
                    observer_out.store(true, Ordering::SeqCst);
                }
            });

            releaser.join().unwrap();
            observer.join().unwrap();

            assert!(
                !observer_matched.load(Ordering::SeqCst),
                "iteration {iteration}: try_acquire_or_match_with_snapshot returned Matched* for peer_a \
                 after peer_a had already released and peer_b had re-acquired the slot"
            );

            // The slot must end up owned by peer_b at the end of the race:
            // the releaser's reacquire succeeded and the observer's
            // `try_acquire_or_match_with_snapshot` did not change ownership.
            assert_eq!(slot.current(), CallSlotState::PendingOutgoing);
            assert_eq!(slot.snapshot().unwrap().direct_peer, Some(peer_b));

            // Clean up so the next iteration starts from a known idle state.
            slot.release().unwrap();
        }
    }

    #[test]
    fn call_slot_try_acquire_or_match_acquired_carries_the_new_ownership() {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();

        let (result, owner) = slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer)
            .unwrap();
        assert_eq!(result, CallSlotAcquireResult::Acquired);
        let owner = owner.expect("Acquired must carry the ownership it established");
        assert_eq!(
            owner,
            CallSlotSnapshot {
                state: CallSlotState::PendingOutgoing,
                direct_peer: Some(peer),
                generation: 1,
            }
        );
    }

    #[test]
    fn call_slot_try_acquire_or_match_matched_carries_the_held_generation() {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();

        let (_, acquired) = slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer)
            .unwrap();
        let acquired = acquired.expect("Acquired must carry the ownership it established");

        let (result, matched) = slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingIncoming, peer)
            .unwrap();
        assert_eq!(result, CallSlotAcquireResult::MatchedPendingOutgoing);
        assert_eq!(
            matched,
            Some(acquired),
            "a match names the held generation so the caller can tag what it issues for it"
        );

        let (result, matched) = slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer)
            .unwrap();
        assert_eq!(result, CallSlotAcquireResult::MatchedPendingOutgoing);
        assert_eq!(matched, Some(acquired));
        // Whether a match may release the slot is the caller's protocol rule:
        // an incoming match against pending outgoing owns no release.
        let incoming = PendingDirectCallSlot::try_acquire_incoming(&slot, peer, OFFER)
            .unwrap()
            .expect("the incoming match must be acquired");
        assert!(
            incoming.release_snapshot().is_none(),
            "an incoming match against pending outgoing must carry no release right"
        );
    }

    #[test]
    fn call_slot_try_acquire_or_match_failed_carries_no_ownership() {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        let other = SecretKey::generate().public();

        assert!(
            slot.try_acquire(CallSlotState::PendingOutgoing, Some(peer))
                .unwrap()
        );

        let (result, owner) = slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, other)
            .unwrap();
        assert_eq!(result, CallSlotAcquireResult::Failed);
        assert!(owner.is_none());
    }

    #[test]
    fn call_slot_acquisition_snapshot_does_not_release_post_acquisition_transition() {
        // Regression guard for the atomic ownership snapshot: a snapshot captured
        // atomically with acquisition must reflect the acquisition-time state, so
        // releasing against it after a concurrent handshake transitioned the slot
        // to ActiveDirect must NOT release the active call.
        //
        // activate_direct_call preserves the generation, so a
        // non-atomic snapshot taken after the transition would share the
        // generation but report ActiveDirect; release_if_match against it would
        // succeed and release the active call. The atomic snapshot reports the
        // acquisition-time PendingOutgoing state, so the state mismatch prevents
        // the release.
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();

        let (result, owner) = slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer)
            .unwrap();
        assert_eq!(result, CallSlotAcquireResult::Acquired);
        let acquisition_snapshot = owner.expect("Acquired must carry an ownership snapshot");
        assert_eq!(acquisition_snapshot.state, CallSlotState::PendingOutgoing);
        assert_eq!(acquisition_snapshot.direct_peer, Some(peer));
        let acquisition_generation = acquisition_snapshot.generation;

        assert!(
            slot.activate_direct_call(peer).unwrap().is_some(),
            "pending slot must transition to ActiveDirect for the acquiring peer"
        );
        let after_transition = slot.snapshot().unwrap();
        assert_eq!(after_transition.state, CallSlotState::ActiveDirect);
        assert_eq!(after_transition.direct_peer, Some(peer));
        assert_eq!(
            after_transition.generation, acquisition_generation,
            "activate_direct_call must preserve the acquisition generation"
        );

        let released = slot.release_if_match(acquisition_snapshot).unwrap();
        assert!(
            !released,
            "cancelling the original operation must not release the active slot a \
             concurrent handshake transitioned to after acquisition"
        );

        let final_snapshot = slot.snapshot().unwrap();
        assert_eq!(final_snapshot.state, CallSlotState::ActiveDirect);
        assert_eq!(final_snapshot.direct_peer, Some(peer));
        assert_eq!(final_snapshot.generation, acquisition_generation);

        slot.release().unwrap();
    }

    #[test]
    fn call_slot_acquisition_snapshot_does_not_release_replacement_generation() {
        // Companion to the transition test above: if the slot is released and
        // re-acquired (rather than transitioned) after acquisition, the new owner
        // has a different generation. The acquisition-time snapshot must not match
        // the replacement, so the cancellation release is skipped.
        let slot = CallSlot::default();
        let peer_a = SecretKey::generate().public();
        let peer_b = SecretKey::generate().public();

        let (result, owner_a) = slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer_a)
            .unwrap();
        assert_eq!(result, CallSlotAcquireResult::Acquired);
        let acquisition_snapshot = owner_a.expect("Acquired must carry an ownership snapshot");

        slot.release().unwrap();
        let (result, owner_b) = slot
            .try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer_b)
            .unwrap();
        assert_eq!(result, CallSlotAcquireResult::Acquired);
        let replacement = owner_b.expect("replacement must carry an ownership snapshot");
        assert_ne!(replacement.generation, acquisition_snapshot.generation);

        let released = slot.release_if_match(acquisition_snapshot).unwrap();
        assert!(
            !released,
            "cancelling the original operation must not release a replacement \
             acquisition's slot (different generation)"
        );

        let final_snapshot = slot.snapshot().unwrap();
        assert_eq!(final_snapshot.state, CallSlotState::PendingOutgoing);
        assert_eq!(final_snapshot.direct_peer, Some(peer_b));
        assert_eq!(final_snapshot, replacement);

        slot.release().unwrap();
    }

    #[test]
    fn call_slot_snapshot_captures_state_and_peer_atomically() {
        use super::CallSlotSnapshot;
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();

        let idle = slot.snapshot().unwrap();
        assert_eq!(idle.state, CallSlotState::Idle);
        assert_eq!(idle.direct_peer, None);

        assert!(
            slot.try_acquire(CallSlotState::PendingOutgoing, Some(peer))
                .unwrap()
        );
        let acquired = slot.snapshot().unwrap();
        assert_eq!(
            acquired,
            CallSlotSnapshot {
                state: CallSlotState::PendingOutgoing,
                direct_peer: Some(peer),
                generation: 1,
            }
        );
    }

    #[test]
    fn call_slot_release_if_match_releases_only_matching_snapshot() {
        use super::CallSlotSnapshot;
        let slot = CallSlot::default();
        let peer_a = SecretKey::generate().public();
        let peer_b = SecretKey::generate().public();

        assert!(
            slot.try_acquire(CallSlotState::PendingOutgoing, Some(peer_a))
                .unwrap()
        );
        let snapshot = slot.snapshot().unwrap();
        assert_eq!(snapshot.state, CallSlotState::PendingOutgoing);
        assert_eq!(snapshot.direct_peer, Some(peer_a));

        assert!(slot.release_if_match(snapshot).unwrap());
        assert_eq!(slot.current(), CallSlotState::Idle);

        assert!(
            slot.try_acquire(CallSlotState::ActiveDirect, Some(peer_b))
                .unwrap()
        );
        let stale = CallSlotSnapshot {
            state: CallSlotState::PendingOutgoing,
            direct_peer: Some(peer_a),
            generation: 1,
        };
        assert!(!slot.release_if_match(stale).unwrap());
        assert_eq!(slot.current(), CallSlotState::ActiveDirect);
        assert_eq!(slot.snapshot().unwrap().direct_peer, Some(peer_b));
    }

    #[test]
    fn call_slot_release_if_match_never_releases_newer_call() {
        use std::sync::Arc;
        use std::sync::mpsc;
        use std::thread;

        let slot = Arc::new(CallSlot::default());
        let peer_a = SecretKey::generate().public();
        let peer_b = SecretKey::generate().public();

        assert!(
            slot.try_acquire(CallSlotState::ActiveDirect, Some(peer_a))
                .unwrap()
        );
        let failing_snapshot = slot.snapshot().unwrap();

        let (ready, wait) = mpsc::channel();
        let releaser = {
            let slot = Arc::clone(&slot);
            thread::spawn(move || {
                slot.release().unwrap();
                assert!(
                    slot.try_acquire(CallSlotState::ActiveDirect, Some(peer_b))
                        .unwrap()
                );
                ready.send(()).unwrap();
            })
        };
        wait.recv().unwrap();

        assert!(!slot.release_if_match(failing_snapshot).unwrap());
        assert_eq!(slot.current(), CallSlotState::ActiveDirect);
        assert_eq!(slot.snapshot().unwrap().direct_peer, Some(peer_b));
        releaser.join().unwrap();
    }

    /// Regression test for the direct-call teardown race.
    ///
    /// `call_handshake` now captures an `ActiveDirect` snapshot of the slot *before* the
    /// long-running `call()` and uses that fixed expectation at teardown. This test
    /// reproduces the same shape: a stale snapshot is taken when peer_a owns the slot,
    /// the slot is then released and re-acquired by peer_b, and the teardown path must
    /// observe the mismatch and skip the release. With a freshly-read snapshot, peer_b's
    /// slot would be released incorrectly.
    #[test]
    fn call_slot_stale_teardown_does_not_release_newer_direct_call() {
        use std::sync::Arc;
        use std::sync::mpsc;
        use std::thread;

        let slot = Arc::new(CallSlot::default());
        let peer_a = SecretKey::generate().public();
        let peer_b = SecretKey::generate().public();

        // Simulate the post-handshake state: peer_a is in an active direct call.
        assert!(
            slot.try_acquire(CallSlotState::ActiveDirect, Some(peer_a))
                .unwrap()
        );

        // Snapshot the expected owner *before* the long-running call path, mirroring
        // the fixed expectation now captured in `call_handshake` immediately after
        // `activate_direct_call` succeeds.
        let expected_active = slot.snapshot().unwrap();
        assert_eq!(expected_active.state, CallSlotState::ActiveDirect);
        assert_eq!(expected_active.direct_peer, Some(peer_a));

        // While the call is running, another path releases the slot and re-acquires
        // it for a different call. This must NOT happen in the real call path because
        // a direct call holds the slot exclusively, but the regression we are guarding
        // against is exactly the case where it could happen and a stale teardown would
        // clobber the new owner.
        let (ready, wait) = mpsc::channel();
        let releaser = {
            let slot = Arc::clone(&slot);
            thread::spawn(move || {
                slot.release().unwrap();
                assert!(
                    slot.try_acquire(CallSlotState::ActiveDirect, Some(peer_b))
                        .unwrap()
                );
                ready.send(()).unwrap();
            })
        };
        wait.recv().unwrap();

        // The fixed expectation from before must NOT match the new owner, so the
        // teardown's `release_if_match` returns false and the slot is preserved.
        assert!(!slot.release_if_match(expected_active).unwrap());
        assert_eq!(slot.current(), CallSlotState::ActiveDirect);
        assert_eq!(slot.snapshot().unwrap().direct_peer, Some(peer_b));
        releaser.join().unwrap();
    }

    /// Regression test for the room teardown race.
    ///
    /// `room_controller` now captures a fixed `RoomCall` expectation at startup (the slot
    /// is acquired as `RoomCall` with no direct peer in `join_room`) and uses that
    /// expectation at teardown. This test reproduces the same shape: a stale fresh
    /// snapshot at teardown time would observe a different (newer) call's slot and
    /// release it. With the fixed `RoomCall` expectation, the release is skipped when
    /// the slot is no longer the room's.
    #[test]
    fn call_slot_stale_teardown_does_not_release_newer_room_call() {
        use super::CallSlotSnapshot;
        use std::sync::Arc;
        use std::sync::mpsc;
        use std::thread;

        let slot = Arc::new(CallSlot::default());
        let peer = SecretKey::generate().public();

        // Simulate the post-`join_room` state: the room owns the slot as `RoomCall`.
        assert!(slot.try_acquire(CallSlotState::RoomCall, None).unwrap());

        // Capture the fixed expectation up front, mirroring the snapshot now built in
        // `room_controller` before the long-running loop.
        let expected_room = CallSlotSnapshot {
            state: CallSlotState::RoomCall,
            direct_peer: None,
            generation: 1,
        };

        // While the room controller is running, another path (e.g. an audio test or
        // a newer direct call) releases the slot and acquires a new state. The
        // teardown must observe that the slot no longer matches `RoomCall`/`None`
        // and skip the release.
        let (ready, wait) = mpsc::channel();
        let releaser = {
            let slot = Arc::clone(&slot);
            thread::spawn(move || {
                slot.release().unwrap();
                assert!(
                    slot.try_acquire(CallSlotState::ActiveDirect, Some(peer))
                        .unwrap()
                );
                ready.send(()).unwrap();
            })
        };
        wait.recv().unwrap();

        assert!(!slot.release_if_match(expected_room).unwrap());
        assert_eq!(slot.current(), CallSlotState::ActiveDirect);
        assert_eq!(slot.snapshot().unwrap().direct_peer, Some(peer));
        releaser.join().unwrap();
    }

    /// Regression test for the slot-generation token.
    ///
    /// Two acquisitions of the slot by the *same* peer in the *same* state would, without
    /// a generation token, produce indistinguishable snapshots. A teardown holding the
    /// earlier snapshot could then release a slot it no longer owns. This test reproduces
    /// the failure mode the generation token guards against: a fresh acquisition bumps the
    /// generation, so the stale snapshot from the prior owner does not match and the slot
    /// is preserved for the newer owner.
    #[test]
    fn call_slot_generation_token_distinguishes_same_peer_reacquire() {
        use super::CallSlotSnapshot;
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();

        // First acquisition for peer in `ActiveDirect`.
        assert!(
            slot.try_acquire(CallSlotState::ActiveDirect, Some(peer))
                .unwrap()
        );
        let first = slot.snapshot().unwrap();
        assert_eq!(first.state, CallSlotState::ActiveDirect);
        assert_eq!(first.direct_peer, Some(peer));
        let first_generation = first.generation;
        assert!(first_generation > 0);

        // Simulate the teardown path: release the slot, then a *newer* call from the same
        // peer acquires it again in the same state. The newer acquisition MUST bump the
        // generation so a stale snapshot from the first call cannot release the new one.
        slot.release().unwrap();
        assert_eq!(slot.snapshot().unwrap().state, CallSlotState::Idle);

        assert!(
            slot.try_acquire(CallSlotState::ActiveDirect, Some(peer))
                .unwrap()
        );
        let second = slot.snapshot().unwrap();
        assert_eq!(
            second,
            CallSlotSnapshot {
                state: CallSlotState::ActiveDirect,
                direct_peer: Some(peer),
                generation: first_generation + 1,
            }
        );
        assert_ne!(first, second);

        // The stale teardown snapshot from the first call MUST NOT release the slot now
        // owned by the second call.
        assert!(!slot.release_if_match(first).unwrap());
        assert_eq!(slot.current(), CallSlotState::ActiveDirect);
        assert_eq!(slot.snapshot().unwrap().direct_peer, Some(peer));
        assert_eq!(slot.snapshot().unwrap().generation, first_generation + 1);

        // The matching snapshot from the second call MUST still release correctly.
        assert!(slot.release_if_match(second).unwrap());
        assert_eq!(slot.current(), CallSlotState::Idle);
    }

    /// Regression test for the slot-generation token across `try_acquire_or_match_with_snapshot`.
    ///
    /// A matched simultaneous-dial path must preserve the existing generation so both peers
    /// observe the same ownership token. A later reacquire of the slot (e.g. by the same
    /// outgoing call after a release) must bump the generation so a stale matched
    /// snapshot cannot release the new acquisition.
    #[test]
    fn call_slot_generation_token_distinguishes_matched_then_reacquired_direct() {
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();

        // Outgoing call acquires the slot first.
        assert_eq!(
            slot.try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer)
                .unwrap()
                .0,
            CallSlotAcquireResult::Acquired
        );
        let outgoing_snapshot = slot.snapshot().unwrap();
        let outgoing_generation = outgoing_snapshot.generation;
        assert!(outgoing_generation > 0);

        // Incoming call for the same peer matches (simultaneous dial); the generation MUST
        // be preserved so both sides observe the same ownership token. The variant reports
        // the held pending state so the caller can tell this is matching a peer's outgoing
        // request rather than a same-direction retry.
        assert_eq!(
            slot.try_acquire_or_match_with_snapshot(CallSlotState::PendingIncoming, peer)
                .unwrap()
                .0,
            CallSlotAcquireResult::MatchedPendingOutgoing
        );
        let matched = slot.snapshot().unwrap();
        assert_eq!(matched.generation, outgoing_generation);
        assert_eq!(matched.state, CallSlotState::PendingOutgoing);
        assert_eq!(matched.direct_peer, Some(peer));

        // Release the slot, then re-acquire via `try_acquire_or_match_with_snapshot` for the same peer.
        // The generation MUST bump so a stale matched snapshot from the prior owner does
        // not match the new acquisition.
        slot.release().unwrap();
        assert_eq!(
            slot.try_acquire_or_match_with_snapshot(CallSlotState::PendingOutgoing, peer)
                .unwrap()
                .0,
            CallSlotAcquireResult::Acquired
        );
        let reacquired = slot.snapshot().unwrap();
        assert_eq!(reacquired.generation, outgoing_generation + 1);
        assert_ne!(matched, reacquired);

        assert!(!slot.release_if_match(matched).unwrap());
        assert_eq!(slot.current(), CallSlotState::PendingOutgoing);
        assert_eq!(slot.snapshot().unwrap().direct_peer, Some(peer));
    }

    /// Regression test for the slot-generation token on `RoomCall`.
    ///
    /// Two consecutive room acquisitions would, without a generation token, produce
    /// indistinguishable `(RoomCall, None)` snapshots. A teardown of the older room
    /// holding the earlier snapshot could then release a slot now owned by the newer
    /// room. This test reproduces the failure mode the generation token guards against:
    /// after a release + reacquire, the stale snapshot must not match the new owner.
    #[test]
    fn call_slot_generation_token_distinguishes_room_reacquire() {
        use super::CallSlotSnapshot;
        let slot = CallSlot::default();

        // First room acquires the slot.
        assert!(slot.try_acquire(CallSlotState::RoomCall, None).unwrap());
        let first_room = slot.snapshot().unwrap();
        assert_eq!(first_room.state, CallSlotState::RoomCall);
        assert_eq!(first_room.direct_peer, None);
        let first_generation = first_room.generation;
        assert!(first_generation > 0);

        // Simulate the older room's teardown: it releases the slot, then a newer room
        // acquires the same state with the same (None) peer. The newer acquisition MUST
        // bump the generation.
        slot.release().unwrap();
        assert!(slot.try_acquire(CallSlotState::RoomCall, None).unwrap());
        let second_room = slot.snapshot().unwrap();
        assert_eq!(
            second_room,
            CallSlotSnapshot {
                state: CallSlotState::RoomCall,
                direct_peer: None,
                generation: first_generation + 1,
            }
        );
        assert_ne!(first_room, second_room);

        // The older room's teardown snapshot MUST NOT release the slot now owned by the
        // newer room.
        assert!(!slot.release_if_match(first_room).unwrap());
        assert_eq!(slot.current(), CallSlotState::RoomCall);
        assert_eq!(slot.snapshot().unwrap().generation, first_generation + 1);

        // The newer room's teardown snapshot MUST still release correctly.
        assert!(slot.release_if_match(second_room).unwrap());
        assert_eq!(slot.current(), CallSlotState::Idle);
    }
}
