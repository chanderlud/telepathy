//! What becomes of a call whose session stopped carrying it.

use super::current::{Acceptance, Phase};
use super::{CallId, CallSlot, EndNotice};
use crate::engine::call::session_stopped_notice;
use crate::engine::runtime::spawn_task;
#[cfg(not(target_family = "wasm"))]
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;
use tracing::info;
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::std::Instant;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::sleep_until;

impl CallSlot {
    /// Settles the call `id` after `session` stopped carrying it. An accepted call that
    /// lost its session is held until the acceptance expires, because over a relay the
    /// caller can take seconds to send the offer again. The user's own call that lost its
    /// session stays for a replacement to place. Any other call ends with `notice`.
    pub(crate) fn settle(&self, id: CallId, session: Uuid, session_lost: bool, notice: EndNotice) {
        let mut current = self.lock();
        let Some(direct) = current.direct_call(id) else {
            return;
        };
        let acceptance = match &direct.phase {
            Phase::Dialing { .. } if session_lost => return,
            Phase::Dialing { .. } => None,
            Phase::Accepted(acceptance) if acceptance.session == Some(session) => Some(*acceptance),
            Phase::Active {
                session: running,
                acceptance,
                hung_up,
            } if *running == session => {
                acceptance.filter(|given| given.session == Some(session) && !hung_up)
            }
            _ => return,
        };
        let holdable = acceptance.filter(|_| session_lost);
        match holdable.and_then(|acceptance| Some((acceptance, acceptance.live_until()?))) {
            Some((acceptance, until)) => {
                info!(event = "accepted_call_held", peer.id = %direct.peer);
                direct.phase = self.held(id, acceptance, until, notice);
                // A held call has no audio. The session that takes it on opens the microphone again.
                #[cfg(target_family = "wasm")]
                let input = current.web_input.take();
                // Closing the input calls into the browser, so the lock goes first.
                drop(current);
                #[cfg(target_family = "wasm")]
                drop(input);
                self.changed.notify_waiters();
            }
            None => self.finish(current, Some(notice)),
        }
    }

    /// The phase of the call `id` while it waits for the caller, with the timer that ends it.
    pub(super) fn held(
        &self,
        id: CallId,
        acceptance: Acceptance,
        until: Instant,
        notice: EndNotice,
    ) -> Phase {
        let timer = CancellationToken::new();
        let resolved = timer.clone();
        let slot = self.clone();
        spawn_task(async move {
            tokio::select! {
                _ = resolved.cancelled() => {}
                _ = sleep_until(until) => slot.end_held(id),
            }
        });
        Phase::Held {
            acceptance,
            notice,
            _timer: timer.drop_guard(),
        }
    }

    /// Ends the call `id` if it is held, because the caller never sent its offer again.
    fn end_held(&self, id: CallId) {
        let mut current = self.lock();
        let held = current
            .direct_call(id)
            .is_some_and(|direct| matches!(direct.phase, Phase::Held { .. }));
        if held {
            self.finish(current, Some(session_stopped_notice()));
        }
    }
}
