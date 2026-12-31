use super::{DialQueue, ReadyRuntime};
use super::{KnownContact, RuntimeIntent};
use crate::engine::Result;
use crate::engine::error::ErrorKind;
use crate::types::Contact;
use iroh::PublicKey;
use std::sync::Arc;
use tokio::select;
use tokio_util::sync::CancellationToken;

impl RuntimeIntent {
    pub(in crate::engine::runtime) async fn record_start(
        self: &Arc<Self>,
        contact: &Contact,
    ) -> Result<RecordedStart> {
        // A request that waits behind a prepared switch must not add the old identity's
        // contact to the replacement. The peer's scope is held from before the wait, so
        // that a removal of the contact supersedes the start instead of the start adding
        // it back.
        let (expected, superseded, original_queue, peer_scope) = {
            let mut runtime = self.desired()?;
            if runtime.blocked.contains(&contact.peer_id) {
                return Err(ErrorKind::PeerBlocked(contact.peer_id).into());
            }
            let peer_scope = self.hold_peer_scope(&mut runtime, contact.peer_id);
            (
                runtime.snapshot.revision,
                runtime.snapshot.cancellation.clone(),
                runtime.ready().cloned(),
                peer_scope,
            )
        };
        let _gate = select! {
            biased;
            _ = superseded.cancelled() => return Err(ErrorKind::RuntimeSuperseded.into()),
            _ = self.stop_manager.cancelled() => return Err(ErrorKind::RuntimeNotReady.into()),
            _ = peer_scope.cancelled() => return Err(ErrorKind::RuntimeSuperseded.into()),
            gate = self.identity_session_gate.lock() => gate,
        };
        let mut runtime = self.desired()?;
        if runtime.snapshot.revision != expected {
            return Err(ErrorKind::RuntimeSuperseded.into());
        }
        let peer_token = peer_scope.token.clone();
        if !runtime.has_peer_token(contact.peer_id, &peer_token) {
            return Err(ErrorKind::RuntimeSuperseded.into());
        }
        if let Some(original) = original_queue.as_ref() {
            runtime.check_queue(&original.queue)?;
        }
        // The caller's copy may be older than what the user saved since, so a known
        // contact keeps its name.
        runtime
            .snapshot
            .contacts
            .entry(contact.peer_id)
            .or_insert_with(|| KnownContact {
                contact: contact.clone(),
                dial: true,
            })
            .dial = true;
        let recorded = RecordedStart {
            revision: expected,
            peer_token,
            superseded,
            ready: runtime.ready().cloned(),
        };
        // The scope's release takes this lock.
        drop(runtime);
        drop(peer_scope);
        Ok(recorded)
    }

    /// Keep the revision lock through attempt registration and permit use.
    /// A concurrent stop, contact removal or retry cannot drain between them.
    pub(crate) fn submit_if_current(
        &self,
        revision: u64,
        peer: PublicKey,
        peer_token: &CancellationToken,
        queue: &DialQueue,
        submit: impl FnOnce(),
    ) -> Result<()> {
        let runtime = self.desired()?;
        if runtime.snapshot.revision != revision {
            return Err(ErrorKind::RuntimeSuperseded.into());
        }
        // A removal of this contact after the start recorded it supersedes the start.
        if !runtime.has_peer_token(peer, peer_token) {
            return Err(ErrorKind::RuntimeSuperseded.into());
        }
        if self.stop_manager.is_cancelled() {
            return Err(ErrorKind::RuntimeNotReady.into());
        }
        runtime.check_queue(queue)?;
        submit();
        Ok(())
    }
}

/// What a public start captured when it recorded its contact.
pub(crate) struct RecordedStart {
    pub(crate) revision: u64,
    pub(crate) peer_token: CancellationToken,
    pub(crate) superseded: CancellationToken,
    pub(crate) ready: Option<ReadyRuntime>,
}
