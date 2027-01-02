use crate::frontend::StallKind;
use serde::de::Error;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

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
        /// Peer IDs the profile has blocked, as the app loads them with it.
        #[serde(default)]
        blocked: Vec<String>,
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
    /// Blocks the peer as the app does, which also deletes its contact.
    BlockPeer {
        peer_id: String,
    },
    UnblockPeer {
        peer_id: String,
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
        #[serde(deserialize_with = "finite_f32")]
        value: f32,
    },
    SetOutputVolumeDb {
        #[serde(deserialize_with = "finite_f32")]
        value: f32,
    },
    SetRmsThresholdDb {
        #[serde(deserialize_with = "finite_f32")]
        value: f32,
    },
    SetDenoise {
        value: bool,
    },
    SetCodecConfig {
        enabled: bool,
        vbr: bool,
        #[serde(deserialize_with = "finite_f32")]
        residual_bits: f32,
    },
    SetEfficiencyMode {
        value: bool,
    },
    SetPlayCustomRingtones {
        value: bool,
    },
    /// The SEA file sent to a contact with each call, or none.
    SetCustomRingtone {
        data_b64: Option<String>,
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

/// Serde reads a JSON number beyond the range of f32 as infinity.
fn finite_f32<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f32, D::Error> {
    let value = f32::deserialize(deserializer)?;
    if value.is_finite() {
        Ok(value)
    } else {
        Err(D::Error::custom("number out of range for a 32-bit float"))
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Envelope};
    use crate::frontend::StallKind;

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

    #[test]
    fn a_level_beyond_f32_is_refused_instead_of_read_as_infinity() {
        for cmd in [
            "set_input_volume_db",
            "set_output_volume_db",
            "set_rms_threshold_db",
        ] {
            let line =
                |value: &str| format!(r#"{{"id":"7","cmd":"{cmd}","args":{{"value":{value}}}}}"#);
            for value in ["1e39", "-1e39", "3.5e38"] {
                let parsed = serde_json::from_str::<Envelope>(&line(value));
                assert!(parsed.is_err(), "{cmd} took {value}: {parsed:?}");
            }
            for value in ["-96.5", "0", "12", "3.4e38", "-3.4e38", "1e-50"] {
                let parsed = serde_json::from_str::<Envelope>(&line(value));
                assert!(parsed.is_ok(), "{cmd} refused {value}: {parsed:?}");
            }
        }
        match parse(r#"{"id":"8","cmd":"set_input_volume_db","args":{"value":-6.5}}"#) {
            Command::SetInputVolumeDb { value } => assert_eq!(value, -6.5),
            other => panic!("unexpected {other:?}"),
        }
    }
}
