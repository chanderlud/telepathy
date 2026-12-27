use serde::Deserialize;
use serde_json::{Map, Value};

use crate::stalls::StallKind;

#[derive(Debug, Clone, Deserialize)]
pub struct ChatAttachment {
    pub name: String,
    pub data_b64: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "cmd", content = "args", rename_all = "snake_case")]
pub enum Command {
    SetIdentity {
        key_b64: String,
    },
    AddContact {
        id: String,
        nickname: String,
        peer_id: String,
    },
    /// Deletes the contact as the app does, which also ends its session.
    RemoveContact {
        id: String,
    },
    StartManager,
    RestartManager,
    Shutdown,
    StartSession {
        contact_id: String,
    },
    StopSession {
        contact_id: String,
    },
    StartCall {
        contact_id: String,
    },
    EndCall,
    AcceptCall {
        request_id: String,
        accept: bool,
    },
    JoinRoom {
        members: Vec<String>,
        /// When false the join is dispatched and acked at once; its outcome
        /// arrives later as a join_room_result event.
        #[serde(default = "wait_for_completion")]
        wait: bool,
    },
    SendChat {
        contact_id: String,
        text: String,
        attachments: Vec<ChatAttachment>,
    },
    AudioTest,
    SetMuted {
        value: bool,
    },
    SetDeafened {
        value: bool,
    },
    SetInputVolumeDb {
        value: f32,
    },
    SetOutputVolumeDb {
        value: f32,
    },
    SetRmsThresholdDb {
        value: f32,
    },
    SetDenoise {
        value: bool,
    },
    SetEfficiencyMode {
        value: bool,
    },
    SetPlayCustomRingtones {
        value: bool,
    },
    SetInputDevice {
        id: Option<String>,
    },
    SetOutputDevice {
        id: Option<String>,
    },
    DrainAudioFrameIndices,
    ListDevices,
    StallCallback {
        kind: StallKind,
        #[serde(default)]
        contact_id: Option<String>,
    },
    ReleaseCallback {
        kind: StallKind,
    },
    /// Makes the next accept prompt for contact_id (any contact if omitted) fail.
    CrashAcceptPrompt {
        #[serde(default)]
        contact_id: Option<String>,
    },
    /// Aborts the in-flight join_room dispatched with wait: false whose
    /// command id is request_id (every in-flight one if omitted).
    CancelJoin {
        #[serde(default)]
        request_id: Option<String>,
    },
}

impl Command {
    /// Control commands only touch the CLI's own frontend state, so they are
    /// answered immediately instead of queueing behind a running command.
    pub fn is_control(&self) -> bool {
        matches!(
            self,
            Self::StallCallback { .. }
                | Self::ReleaseCallback { .. }
                | Self::CrashAcceptPrompt { .. }
        )
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Envelope {
    pub id: String,
    #[serde(flatten)]
    pub cmd: Command,
}

impl Envelope {
    pub fn from_json(mut line: Value) -> serde_json::Result<Self> {
        let has_empty_args = line
            .get("args")
            .and_then(Value::as_object)
            .is_some_and(Map::is_empty);
        if !has_empty_args {
            return serde_json::from_value(line);
        }
        // docs/CLI.md lets a command without arguments carry `"args": {}`. Serde
        // reads such a command as a unit variant, which accepts no arguments object.
        let as_written = serde_json::from_value(line.clone());
        if as_written.is_ok() {
            return as_written;
        }
        if let Some(fields) = line.as_object_mut() {
            fields.remove("args");
        }
        serde_json::from_value(line).or(as_written)
    }
}

fn wait_for_completion() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::{Command, Envelope};
    use crate::stalls::StallKind;

    fn parse(line: &str) -> Command {
        serde_json::from_str::<Envelope>(line)
            .expect("command parses")
            .cmd
    }

    #[test]
    fn existing_command_shapes_keep_their_defaults() {
        match parse(r#"{"id":"1","cmd":"join_room","args":{"members":["a","b"]}}"#) {
            Command::JoinRoom { members, wait } => {
                assert_eq!(members, ["a", "b"]);
                assert!(wait, "join_room waits for completion unless asked not to");
            }
            other => panic!("unexpected {other:?}"),
        }
        match parse(r#"{"id":"2","cmd":"remove_contact","args":{"id":"zoë"}}"#) {
            Command::RemoveContact { id } => assert_eq!(id, "zoë"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn stall_commands_parse_and_are_control_commands() {
        let stall = parse(
            r#"{"id":"3","cmd":"stall_callback","args":{"kind":"session_connecting","contact_id":"bob"}}"#,
        );
        assert!(stall.is_control());
        assert!(matches!(
            stall,
            Command::StallCallback { kind: StallKind::SessionConnecting, contact_id: Some(ref id) } if id == "bob"
        ));

        let release =
            parse(r#"{"id":"4","cmd":"release_callback","args":{"kind":"audio_input_open"}}"#);
        assert!(release.is_control());
        assert!(!parse(r#"{"id":"5","cmd":"shutdown"}"#).is_control());

        assert!(
            serde_json::from_str::<Envelope>(
                r#"{"id":"6","cmd":"stall_callback","args":{"kind":"call_state"}}"#
            )
            .is_err(),
            "unknown stall kinds are rejected"
        );
    }
}
