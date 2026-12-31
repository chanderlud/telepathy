//! The user's own call that nobody has answered, and the offer that places it.

use super::current::Phase;
use super::{CallId, CallSlot, EndNotice};
use iroh::PublicKey;
use std::time::Duration;
#[cfg(not(target_family = "wasm"))]
use tokio::time::Instant;
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;

/// The user's own offer to a peer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OwnOffer {
    pub(crate) id: u64,
    /// Whether a session has sent it, so that the peer may know of it.
    pub(crate) sent: bool,
    /// Fixed when its first `Hello` is written. Sending it again on another session keeps it.
    pub(crate) deadline: Option<Instant>,
}

impl OwnOffer {
    pub(crate) fn new() -> Self {
        Self {
            id: Uuid::new_v4().as_u64_pair().0,
            sent: false,
            deadline: None,
        }
    }
}

/// What the user's start of a call did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum StartedCall {
    Placed(CallId),
    /// The peer was calling, so this accepted its offer.
    Answered(CallId),
    /// The user already placed or accepted a call with this peer.
    InProgress(CallId),
    Busy,
}

impl CallSlot {
    /// The user's own call to `peer` that nobody has answered.
    pub(crate) fn own_call(&self, peer: PublicKey) -> Option<CallId> {
        self.lock()
            .direct_with(peer)
            .filter(|(_, direct)| matches!(direct.phase, Phase::Dialing { .. }))
            .map(|(id, _)| id)
    }

    /// Whether `id` is the user's own call that nobody has answered.
    pub(crate) fn is_dialing(&self, id: CallId) -> bool {
        self.lock()
            .direct_call(id)
            .is_some_and(|direct| matches!(direct.phase, Phase::Dialing { .. }))
    }

    /// Starts the user's own call to `peer`, or accepts the offer of `peer` that rings.
    pub(crate) fn start(&self, peer: PublicKey) -> StartedCall {
        let mut current = self.lock();
        if current.call.is_none() {
            let dialing = Phase::Dialing { offer: None };
            return StartedCall::Placed(current.begin_direct(peer, dialing));
        }
        match current.direct_with(peer) {
            Some((id, direct)) => match direct.phase {
                Phase::Ringing(_) => {
                    self.events.incoming_call_closed(id);
                    self.accept_prompt(id, current);
                    StartedCall::Answered(id)
                }
                Phase::Dialing { .. } | Phase::Accepted(_) => StartedCall::InProgress(id),
                Phase::Active { .. } | Phase::Held { .. } => StartedCall::Busy,
            },
            None => StartedCall::Busy,
        }
    }

    /// The offer that places the user's call `id`. Every session that places it sends the
    /// same one. Returns `None` once the call is over.
    pub(crate) fn own_offer(&self, id: CallId) -> Option<OwnOffer> {
        match &mut self.lock().direct_call(id)?.phase {
            Phase::Dialing { offer, .. } => Some(*offer.get_or_insert_with(OwnOffer::new)),
            _ => None,
        }
    }

    /// A session is about to send the offer of the call `id`. From here on a hang-up withdraws
    /// it. Returns `false` when the call is over, and then nothing may be sent.
    pub(crate) fn sending_own_offer(&self, id: CallId) -> bool {
        let mut current = self.lock();
        match current.direct_call(id).map(|direct| &mut direct.phase) {
            Some(Phase::Dialing { offer: Some(offer) }) => {
                offer.sent = true;
                true
            }
            _ => false,
        }
    }

    /// When the offer of the call `id` expires: `window` after its first `Hello` was written,
    /// which is now unless another session wrote it before.
    pub(crate) fn own_offer_deadline(&self, id: CallId, window: Duration) -> Instant {
        let deadline = Instant::now() + window;
        match self.lock().direct_call(id).map(|direct| &mut direct.phase) {
            Some(Phase::Dialing {
                offer: Some(offer), ..
            }) => *offer.deadline.get_or_insert(deadline),
            _ => deadline,
        }
    }

    /// Ends the user's own call to `peer` that nobody has answered.
    pub(crate) fn end_own_call(&self, peer: PublicKey, notice: EndNotice) {
        if let Some(id) = self.own_call(peer) {
            self.end(id, Some(notice));
        }
    }
}
