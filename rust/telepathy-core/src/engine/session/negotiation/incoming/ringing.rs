use super::{IncomingCallArgs, IncomingNegotiationOutcome};
use crate::engine::Result;
use crate::engine::call::slot::{CallId, PendingAnswer, PromptOutcome};
use crate::engine::session::Sessions;
use crate::engine::session::idle::SessionIo;
use crate::engine::session::messages::{GoodbyeReason, ProtocolMessage, RejectReason};
use crate::engine::session::negotiation::session_stopped_goodbye;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tracing::{info, warn};

impl<H> Sessions<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Waits until the open prompt of `call` is settled and answers the caller unless the user
    /// accepted. Returns how the negotiation goes on in that case.
    pub(super) async fn await_answer(
        &self,
        io: &mut SessionIo<'_>,
        args: &IncomingCallArgs<'_>,
        call: CallId,
        mut outcome: PendingAnswer,
    ) -> Result<Option<IncomingNegotiationOutcome>> {
        let peer = args.contact.peer_id;
        let offer_id = args.offer_id;
        let reject = |reason| ProtocolMessage::Reject { offer_id, reason };
        // The select runs again after every message, so that a caller that keeps writing
        // does not keep the user's answer or a stop from being seen.
        let settled = loop {
            select! {
                biased;
                settled = &mut outcome => break settled,
                _ = io.state.stop_session.cancelled() => {
                    info!(event = "session_stopped_during_accept_prompt");
                    // The prompt stays open for a replacement session. It has to be free for that
                    // before the caller hears of the replacement and sends its offer there.
                    outcome.leave(true);
                    _ = io.send.enqueue(&session_stopped_goodbye(io.state));
                    return Ok(Some(IncomingNegotiationOutcome::SessionStopped));
                }
                message = io.recv.next() => {
                    if let Ok(message) = &message && names_another_offer(message, offer_id) {
                        continue;
                    }
                    match &message {
                        // The caller's session was replaced by its own collision winner, on which
                        // it sends this offer again. The prompt waits for that.
                        Ok(ProtocolMessage::Goodbye {
                            reason: GoodbyeReason::SessionStopped | GoodbyeReason::SessionReplaced,
                        }) => {
                            info!(event = "accept_prompt_parked_for_caller_replacement", peer.id = %peer);
                        }
                        Ok(ProtocolMessage::Withdraw { .. }) => {
                            info!(event = "accept_prompt_offer_withdrawn", peer.id = %peer, offer.id = offer_id);
                            io.directory.withdraw_incoming(peer, offer_id);
                        }
                        // The caller hung up, also if this session has been replaced meanwhile.
                        Ok(ProtocolMessage::Goodbye { reason: GoodbyeReason::None }) => {
                            self.call_slot.caller_left(peer, offer_id);
                        }
                        // Anything else is out of protocol or a transport that failed.
                        _ => io.directory.end_ringing(peer, io.state.id, call).await,
                    }
                    let session_lost = match &message {
                        Ok(message) => matches!(message, ProtocolMessage::Goodbye { .. }),
                        Err(error) => error.is_session_critical(),
                    };
                    outcome.leave(session_lost);
                    // The caller still waits for its answer, unless it left or moved on.
                    let caller_moved_on = matches!(
                        &message,
                        Ok(ProtocolMessage::Withdraw { .. } | ProtocolMessage::Hello { .. })
                    );
                    if !session_lost && !caller_moved_on {
                        _ = io.send.enqueue(&reject(RejectReason::Declined));
                    }
                    let message = message?;
                    // The caller moved on to another offer without withdrawing this one. The
                    // session negotiates that offer next.
                    if matches!(message, ProtocolMessage::Hello { .. }) {
                        io.recv.put_back(message);
                        return Ok(Some(IncomingNegotiationOutcome::ContinueSession));
                    }
                    if !matches!(message, ProtocolMessage::Withdraw { .. })
                        && io.state.unexpected_messages.may_log()
                    {
                        warn!(event = "accept_prompt_interrupted_by_message", ?message);
                    }
                    return Ok(Some(IncomingNegotiationOutcome::ContinueSession));
                }
            }
        };
        match settled {
            Ok(PromptOutcome::Accepted) => return Ok(None),
            Ok(PromptOutcome::Declined) => {
                info!(event = "accept_prompt_declined", peer.id = %peer);
                io.send.enqueue(&reject(RejectReason::Declined))?;
            }
            // The callee decides expiry and tells the caller, whose own window is longer.
            Ok(PromptOutcome::Unanswered) => {
                info!(event = "accept_prompt_offer_expired", peer.id = %peer, offer.id = offer_id);
                _ = io.send.enqueue(&reject(RejectReason::Unanswered));
            }
            Ok(PromptOutcome::NotShown) => {
                warn!(event = "accept_prompt_not_shown", peer.id = %peer);
                _ = io.send.enqueue(&reject(RejectReason::Declined));
            }
            // The offer went on to another session, or the call is over and the caller knows
            // or will hear it from the end of this session.
            Err(_) => {}
        }
        Ok(Some(IncomingNegotiationOutcome::ContinueSession))
    }
}

/// Whether `message` is a withdrawal or an answer that names another offer than the one
/// that rings, which leaves the prompt open.
fn names_another_offer(message: &ProtocolMessage, offer_id: u64) -> bool {
    match message {
        ProtocolMessage::Withdraw {
            offer_id: withdrawn,
        } if *withdrawn != offer_id => {
            info!(
                event = "stale_offer_withdrawal_ignored",
                offer.id = withdrawn
            );
            true
        }
        message if message.answered_offer().is_some() => {
            info!(
                event = "stale_offer_answer_ignored",
                offer.id = message.answered_offer()
            );
            true
        }
        _ => false,
    }
}
