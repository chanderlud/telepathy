//! The synchronous transitions of the directory's state, without its task.
mod calls;
mod retirement;
mod sessions;
mod starts;

use super::{OFFER, session};
use crate::engine::HELLO_TIMEOUT;
use crate::engine::call::slot::{CallId, CallSlot, IncomingClaim, PromptOffer};
use crate::engine::directory::sessions::candidates::PendingSessionCandidateLease;
use crate::engine::directory::{Admission, CallStart, DirectoryState, IncomingReservation};
use crate::engine::frontend_events::FrontendEvents;
use crate::engine::media::AudioControls;
use crate::engine::media::devices::StagedCallInput;
use crate::engine::session::SessionState;
use iroh::PublicKey;
use std::future::Future;
use std::sync::Arc;
use tokio::time::Instant;
use uuid::Uuid;

fn directory() -> (DirectoryState, CallSlot) {
    directory_heard_by(FrontendEvents::default())
}

fn directory_heard_by(events: FrontendEvents) -> (DirectoryState, CallSlot) {
    let slot = CallSlot::new(events);
    let state = DirectoryState::new(slot.clone(), Arc::new(AudioControls::default()));
    (state, slot)
}

fn publish(directory: &mut DirectoryState, peer: PublicKey) -> Arc<SessionState> {
    let session = session();
    assert!(matches!(
        directory.admit(peer, &session, true, false),
        Admission::Published { .. }
    ));
    session
}

fn defer(
    directory: &mut DirectoryState,
    peer: PublicKey,
) -> (Arc<SessionState>, PendingSessionCandidateLease) {
    let session = session();
    match directory.admit(peer, &session, false, false) {
        Admission::Deferred { candidate, .. } => (session, candidate),
        _ => panic!("a losing connection must wait behind the live predecessor"),
    }
}

/// Offers `offer_id` on `session`, with a prompt nobody answers.
fn offer(
    directory: &DirectoryState,
    peer: PublicKey,
    session: Uuid,
    offer_id: u64,
) -> IncomingReservation {
    let offer = PromptOffer {
        offer_id,
        deadline: Instant::now() + HELLO_TIMEOUT,
    };
    directory.reserve_incoming(peer, session, offer, None)
}

fn incoming(directory: &DirectoryState, peer: PublicKey, session: Uuid) -> CallId {
    match offer(directory, peer, session, OFFER) {
        IncomingReservation::Claimed(IncomingClaim::Prompting { call, .. }) => call,
        _ => panic!("the current session must ask the user"),
    }
}

/// Starts a call and claims it as the session's negotiation does.
fn outgoing(directory: &mut DirectoryState, peer: PublicKey, session: Uuid) -> CallId {
    assert!(matches!(start(directory, peer), CallStart::Started(_)));
    let call = directory.call_slot.snapshot().id();
    assert!(directory.may_place(peer, session, call));
    call
}

fn start(directory: &mut DirectoryState, peer: PublicKey) -> CallStart {
    directory.start_call(peer, false, &StagedCallInput::default())
}

/// Whether `session` holds a start permit it would act on.
/// A stale permit is consumed and discarded by the check.
fn permit_ready(session: &SessionState, slot: &CallSlot) -> bool {
    let mut requested = std::pin::pin!(session.start_call_requested(slot));
    requested
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        .is_ready()
}
