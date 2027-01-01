use super::{ReceivedChat, VideoLifecycleEvent};
use serde::Serialize;

#[derive(Debug, Serialize, Clone)]
pub enum CallState {
    Connected,
    Waiting,
    RoomJoin(String),
    RoomLeave(String),
    CallEnded(String, bool),
}

/// An offer the user may still accept, which the frontend answers with
/// `answer_call(prompt_id, accept)`. One that ends first is reported as closed.
#[derive(Debug, Clone)]
pub struct IncomingCall {
    /// Identifies this prompt. The call has the same id once the user accepts it.
    pub prompt_id: u32,
    pub peer_id: String,
    /// The caller's custom ringtone, if it sent one.
    pub ringtone: Option<Vec<u8>>,
}

/// One event for the frontend. All of them arrive in emission order through one handler.
#[derive(Debug, Clone)]
pub enum CoreEvent {
    Manager(ManagerState),
    Session {
        peer_id: String,
        status: SessionStatus,
    },
    /// `call_id` names the call, room or audio test the state is about. A later one has a
    /// higher id.
    Call {
        call_id: u32,
        state: CallState,
    },
    IncomingCall(IncomingCall),
    /// The offer behind a prompt ended before the user answered it.
    IncomingCallClosed {
        prompt_id: u32,
    },
    Chat(ReceivedChat),
    Video(VideoLifecycleEvent),
    Statistics(Statistics),
}

#[derive(Debug, Serialize, Clone)]
pub enum SessionStatus {
    Connecting,
    Connected {
        relayed: bool,
        remote_address: String,
    },
    Inactive,
    Unknown,
}

/// processed statistics for the frontend
// TODO add packet loss & other connection stats
#[derive(Clone, Default, Debug, Serialize)]
pub struct Statistics {
    /// a percentage of the max input volume in the window
    pub input_level: f32,

    /// a percentage of the max output volume in the window
    pub output_level: f32,

    /// the current call latency, which in a room is the highest of its members
    pub latency: usize,

    /// the approximate upload bandwidth used by the current call
    pub upload_bandwidth: usize,

    /// the approximate download bandwidth used by the current call
    pub download_bandwidth: usize,

    /// the number of output samples that were lost in the interval
    pub loss: usize,

    /// the connected members of a room, and empty in a direct call
    pub members: Vec<MemberStatistics>,
}

/// The connection to one member of a room.
#[derive(Clone, Debug, Serialize)]
pub struct MemberStatistics {
    pub peer_id: String,

    /// in milliseconds, and `None` until it was measured
    pub latency: Option<usize>,

    /// bytes sent to the member since this client joined the room
    pub upload_bandwidth: usize,

    /// bytes received from the member since this client joined the room
    pub download_bandwidth: usize,
}

/// Lifecycle state of the session manager. Leaving `Active` ends every session.
#[derive(Debug, Clone, Serialize)]
pub enum ManagerState {
    Stopped,
    Starting,
    Active,
    Failed,
}
