//! What a session and the controller of a room tell each other inside this process.

use super::GoodbyeReason;
use crate::engine::media::EarlyCallState;
use crate::engine::media::statistics::ConnectionStatistics;
use iroh::PublicKey;
use iroh::endpoint::Connection;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;
use uuid::Uuid;

pub(crate) enum RoomMessage {
    Join {
        connection: Connection,

        state: EarlyCallState,

        session_id: Uuid,

        /// What the session measures of `connection`.
        statistics: ConnectionStatistics,

        terminal_sender: UnboundedSender<RoomControl>,

        admission_sender: oneshot::Sender<RoomJoinAdmission>,
    },
    Leave {
        peer: PublicKey,
        /// [`Connection::stable_id`] for the transport being torn down.
        connection_id: usize,
    },
}

pub(crate) enum RoomControl {
    Goodbye(GoodbyeReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RoomJoinAdmission {
    Admitted,
    Aborted,
}
