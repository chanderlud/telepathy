use crate::frontend::StallKind;
use serde::Serialize;
use std::sync::Arc;
use telepathy_core::types::{
    CallState, ChatFile, ManagerState, MemberStatistics, SessionStatus, Statistics,
    VideoLifecycleEvent,
};
use tokio::sync::OwnedSemaphorePermit;

/// Held until the event's line is written. The next event of its kind waits for that, or
/// the answer to the core does.
pub type OutputTurn = Arc<OwnedSemaphorePermit>;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Ready {
        version: String,
    },
    ManagerActive(ManagerState),
    SessionStatus {
        peer: String,
        status: SessionStatus,
        #[serde(skip)]
        output_turn: OutputTurn,
    },
    CallState {
        /// The call or room the state belongs to.
        call_id: u32,
        state: CallState,
        #[serde(skip)]
        output_turn: OutputTurn,
    },
    Statistics {
        input_level: f32,
        output_level: f32,
        latency: usize,
        upload_bandwidth: usize,
        download_bandwidth: usize,
        loss: usize,
        members: Vec<MemberStatistics>,
        #[serde(skip)]
        output_turn: OutputTurn,
    },
    MessageReceived {
        call_id: u32,
        text: String,
        peer: String,
        time: String,
        attachments: Vec<ChatFile>,
        #[serde(skip)]
        output_turn: OutputTurn,
    },
    VideoLifecycle {
        event: VideoLifecycleEvent,
        #[serde(skip)]
        output_turn: OutputTurn,
    },
    AcceptCallPrompt {
        request_id: String,
        contact_id: String,
        has_ringtone: bool,
        #[serde(skip)]
        output_turn: OutputTurn,
    },
    AcceptCallCanceled {
        request_id: String,
    },
    CallbackStalled {
        callback: StallKind,
        contact_id: Option<String>,
    },
    CallbackCrashed {
        callback: String,
        contact_id: String,
    },
    /// Outcome of a join_room dispatched with wait: false.
    JoinRoomResult {
        request_id: String,
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    AudioTestResult {
        request_id: String,
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Error {
        id: Option<String>,
        message: String,
    },
}

impl Event {
    pub fn statistics(value: Statistics, output_turn: OutputTurn) -> Self {
        Self::Statistics {
            input_level: value.input_level,
            output_level: value.output_level,
            latency: value.latency,
            upload_bandwidth: value.upload_bandwidth,
            download_bandwidth: value.download_bandwidth,
            loss: value.loss,
            members: value.members,
            output_turn,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Event;
    use crate::protocol::OutputLine;
    use serde_json::json;
    use std::sync::Arc;
    use telepathy_core::types::{
        VideoLifecycleEvent, VideoPhase, VideoRole, VideoSessionId, VideoSessionIdentity,
        VideoSource, VideoTerminalReason,
    };
    use tokio::sync::Semaphore;

    #[test]
    fn video_lifecycle_events_serialize_to_the_cli_wire_format() {
        let identity = VideoSessionIdentity {
            peer_id: "d8f8e38461a0f93fa52ea93ad61734b64b8c7b94348d3044162f63c48a8c1d11".into(),
            session_id: VideoSessionId([
                15, 12, 98, 46, 92, 187, 72, 6, 157, 99, 114, 113, 212, 7, 129, 50,
            ]),
        };
        for (phase, reason, wire_phase, wire_reason) in [
            (VideoPhase::Active, None, "Active", json!(null)),
            (
                VideoPhase::Terminal,
                Some(VideoTerminalReason::Stopped),
                "Terminal",
                json!("Stopped"),
            ),
        ] {
            let line = OutputLine::Event {
                event: Event::VideoLifecycle {
                    event: VideoLifecycleEvent {
                        identity: identity.clone(),
                        role: VideoRole::Sender,
                        source: VideoSource::Display,
                        phase,
                        terminal_reason: reason,
                    },
                    output_turn: Arc::new(
                        Arc::new(Semaphore::new(1))
                            .try_acquire_owned()
                            .expect("a free permit"),
                    ),
                },
            };
            assert_eq!(
                serde_json::to_value(line).expect("CLI event serializes"),
                json!({
                    "kind": "event",
                    "type": "video_lifecycle",
                    "event": {
                        "identity": {
                            "peer_id": "d8f8e38461a0f93fa52ea93ad61734b64b8c7b94348d3044162f63c48a8c1d11",
                            "session_id": [
                                15, 12, 98, 46, 92, 187, 72, 6, 157, 99, 114, 113, 212, 7, 129, 50
                            ],
                        },
                        "role": "Sender",
                        "source": "Display",
                        "phase": wire_phase,
                        "terminal_reason": wire_reason,
                    },
                })
            );
        }
    }
}
