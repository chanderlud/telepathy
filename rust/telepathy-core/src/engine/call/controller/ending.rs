//! How a call ends, and what the peer and the frontend hear about it.

use crate::engine::Result;
use crate::engine::directory::{DirectoryHandle, SessionRelation};
use crate::engine::error::{CallEndMessage, Error, ErrorKind};
use crate::engine::session::messages::{GoodbyeReason, ProtocolMessage};
use crate::engine::session::{SessionIo, SessionState};
use iroh::PublicKey;
use tracing::{error, info};

pub(super) enum CallControllerOutcome {
    Silent,
    Notify {
        message: String,
        remote: bool,
    },
    /// The peer's session went away under the call.
    PeerLostSession {
        message: String,
    },
    /// A collision winner replaced this session.
    Replaced,
}

impl CallControllerOutcome {
    pub(super) fn remote_hang_up() -> Self {
        let message = CallEndMessage::from_goodbye_reason(GoodbyeReason::None);
        Self::Notify {
            message: message.into_string(),
            remote: true,
        }
    }

    pub(super) fn ending(self) -> CallEnding {
        match self {
            Self::Notify { message, remote } => {
                info!(event = "call_controller_result", remote, message = %message);
                CallEnding::notify(message, remote, CallClose::Ended)
            }
            Self::PeerLostSession { message } => {
                info!(event = "call_controller_peer_lost_session", message = %message);
                CallEnding::notify(message, true, CallClose::SessionLost)
            }
            Self::Silent => CallEnding::silent(CallClose::Ended),
            Self::Replaced => {
                let (message, remote) = session_stopped_notice();
                CallEnding::notify(message, remote, CallClose::SessionLost)
            }
        }
    }
}

/// Why a direct call is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallClose {
    /// A side ended the call, or it failed.
    Ended,
    /// The session under the call went away. The caller may re-drive the call on
    /// a replacement.
    SessionLost,
    /// It never started, see `Activation::OfferWithdrawn`.
    OfferWithdrawn,
}

/// How a call ended and what the frontend hears about it.
pub(super) struct CallEnding {
    /// The end message and whether the remote side caused it. A silent ending
    /// has none.
    pub(super) notice: Option<(String, bool)>,
    pub(super) close: CallClose,
}

impl CallEnding {
    fn notify(message: String, remote: bool, close: CallClose) -> Self {
        Self {
            notice: Some((message, remote)),
            close,
        }
    }

    pub(super) fn failed(error: &Error) -> Self {
        let message = CallEndMessage::from_error(error).into_string();
        let close = if error.is_session_critical() {
            CallClose::SessionLost
        } else {
            CallClose::Ended
        };
        Self::notify(message, false, close)
    }

    pub(super) fn remote_hang_up() -> Self {
        let message = CallEndMessage::from_goodbye_reason(GoodbyeReason::None);
        Self::notify(message.into_string(), true, CallClose::Ended)
    }

    fn silent(close: CallClose) -> Self {
        Self {
            notice: None,
            close,
        }
    }
}

/// How a call ends whose control stream gave `outcome`.
pub(super) fn controlled_ending(
    io: &mut SessionIo<'_>,
    outcome: Result<CallControllerOutcome>,
) -> CallEnding {
    match outcome {
        Ok(outcome) => outcome.ending(),
        Err(error) => {
            error!(event = "call_controller_error", error = %error);
            // The session outlives a message it cannot read, so only a goodbye tells
            // the peer that this side has left the call.
            if !error.is_session_critical() {
                _ = io.send.enqueue(&ProtocolMessage::error_goodbye(&error));
                io.state.expect_crossing_goodbye();
            }
            CallEnding::failed(&error)
        }
    }
}

/// Tells the peer that this side leaves a call that the frontend has not seen connected,
/// and returns what the frontend hears of it.
pub(super) async fn leave_unconnected(
    io: &mut SessionIo<'_>,
    peer: PublicKey,
) -> CallControllerOutcome {
    _ = io.send.enqueue(&ProtocolMessage::goodbye());
    io.state.expect_crossing_goodbye();
    session_teardown_outcome(io.directory, peer, io.state).await
}

/// How a call ends when a teardown signal won over the controller. The frontend hears of
/// a session that the backend removed, but not of its own hang-up. A replaced session
/// reports only a call that the caller cannot re-drive on the replacement.
pub(super) async fn session_teardown_outcome(
    directory: &DirectoryHandle,
    peer: PublicKey,
    state: &SessionState,
) -> CallControllerOutcome {
    if !state.stop_session.is_cancelled() {
        CallControllerOutcome::Silent
    } else if directory.relation(peer, state.id).await == SessionRelation::Replaced {
        CallControllerOutcome::Replaced
    } else {
        let (message, remote) = session_stopped_notice();
        CallControllerOutcome::Notify { message, remote }
    }
}

/// What the frontend hears when a session went away under its call.
pub(crate) fn session_stopped_notice() -> (String, bool) {
    let message = CallEndMessage::from_error(&ErrorKind::SessionStopped.into());
    (message.into_string(), false)
}
