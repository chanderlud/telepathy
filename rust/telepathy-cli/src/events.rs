use serde::Serialize;
use telepathy_core::types::{
    CallState, ChatMessage, ManagerState, SessionStatus, Statistics, VideoLifecycleEvent,
};

use crate::stalls::StallKind;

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
    },
    CallState {
        state: CallState,
    },
    Statistics {
        input_level: f32,
        output_level: f32,
        latency: usize,
        upload_bandwidth: usize,
        download_bandwidth: usize,
        loss: usize,
    },
    MessageReceived {
        #[serde(flatten)]
        message: ChatMessage,
    },
    VideoLifecycle {
        event: VideoLifecycleEvent,
    },
    AcceptCallPrompt {
        request_id: String,
        contact_id: String,
        has_ringtone: bool,
    },
    AcceptCallCanceled {
        request_id: String,
    },
    /// A frontend callback or audio host call parked on an armed stall.
    CallbackStalled {
        callback: StallKind,
        contact_id: Option<String>,
    },
    /// A frontend callback crashed on request (crash_accept_prompt).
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

impl From<Statistics> for Event {
    fn from(value: Statistics) -> Self {
        Self::Statistics {
            input_level: value.input_level,
            output_level: value.output_level,
            latency: value.latency,
            upload_bandwidth: value.upload_bandwidth,
            download_bandwidth: value.download_bandwidth,
            loss: value.loss,
        }
    }
}

impl From<ChatMessage> for Event {
    fn from(value: ChatMessage) -> Self {
        Self::MessageReceived { message: value }
    }
}

#[cfg(test)]
mod tests {
    use super::Event;
    use crate::output::OutputLine;
    use serde_json::Value;
    use telepathy_core::types::{
        VideoLifecycleEvent, VideoPhase, VideoRole, VideoSessionId, VideoSessionIdentity,
        VideoSource, VideoTerminalReason,
    };

    #[test]
    fn documented_video_lifecycle_events_match_cli_output() {
        let examples: Vec<Value> = include_str!("../../../docs/CLI.md")
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|line| line["type"] == "video_lifecycle")
            .collect();
        let identity = VideoSessionIdentity {
            peer_id: "d8f8e38461a0f93fa52ea93ad61734b64b8c7b94348d3044162f63c48a8c1d11".into(),
            session_id: VideoSessionId([
                15, 12, 98, 46, 92, 187, 72, 6, 157, 99, 114, 113, 212, 7, 129, 50,
            ]),
        };
        for (phase, reason) in [
            (VideoPhase::Active, None),
            (VideoPhase::Terminal, Some(VideoTerminalReason::Stopped)),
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
                },
            };
            let serialized = serde_json::to_value(line).expect("CLI event serializes");
            assert!(
                examples.contains(&serialized),
                "missing documented example for {serialized}"
            );
        }
    }
}
