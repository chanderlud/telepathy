//! The directory task: mailbox saturation, closure, drain and late completions.
mod answers;
mod closing;
mod current;
mod mailbox;

use super::{OFFER, session};
use crate::engine::call::slot::{CallId, CallSlot, IncomingClaim, PromptOffer};
use crate::engine::directory::{Admission, CallStart, DirectoryHandle, IncomingReservation};
use crate::engine::media::devices::StagedCallInput;
use crate::engine::session::SessionState;
use iroh::PublicKey;
use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

fn spawn_directory(slot: &CallSlot) -> DirectoryHandle {
    let (directory, task) = DirectoryHandle::new(slot.clone(), Default::default());
    tokio::spawn(task.run());
    directory
}

async fn incoming(directory: &DirectoryHandle, peer: PublicKey, session: Uuid) -> CallId {
    let offer = PromptOffer {
        offer_id: OFFER,
        deadline: tokio::time::Instant::now() + crate::engine::HELLO_TIMEOUT,
    };
    match directory.reserve_incoming(peer, session, offer, None).await {
        IncomingReservation::Claimed(IncomingClaim::Prompting { call, .. }) => call,
        _ => panic!("the current session must ask the user"),
    }
}

async fn publish(directory: &DirectoryHandle, peer: PublicKey) -> Arc<SessionState> {
    let session = session();
    assert!(matches!(
        directory
            .admit(peer, Arc::clone(&session), true, Default::default())
            .await,
        Admission::Published { .. }
    ));
    session
}

fn poll_once<F: Future>(future: std::pin::Pin<&mut F>) -> bool {
    let waker = std::task::Waker::noop();
    future
        .poll(&mut std::task::Context::from_waker(waker))
        .is_pending()
}

/// A public start on `peer` that is not cancelled.
async fn start(directory: &DirectoryHandle, peer: PublicKey) -> CallStart {
    directory
        .start_call(peer, CancellationToken::new(), StagedCallInput::default())
        .await
}

/// Whether `session` holds a start permit the idle loop would act on. A stale
/// permit is consumed and discarded by the check.
fn dial_permit_ready(session: &SessionState, slot: &CallSlot) -> bool {
    let mut requested = pin!(session.start_call_requested(slot));
    requested
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        .is_ready()
}
