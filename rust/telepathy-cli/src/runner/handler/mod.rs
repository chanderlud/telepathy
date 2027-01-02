mod audio;
mod calls;
mod profile;
mod rooms;

use super::SharedTelepathy;
use crate::audio::FrameCapture;
use crate::frontend::Hub;
use crate::protocol::{Command, Envelope};
use serde_json::{Value, json};
use telepathy_audio::devices::AudioHost;
use telepathy_core::types::CodecConfig;

pub(super) enum CommandOutcome {
    AckOk,
    AckErr(String),
    Result(Value),
}

impl From<Result<(), String>> for CommandOutcome {
    fn from(result: Result<(), String>) -> Self {
        match result {
            Ok(()) => Self::AckOk,
            Err(message) => Self::AckErr(message),
        }
    }
}

pub(super) async fn handle_command<H>(
    telepathy: &SharedTelepathy<H>,
    audio_frame_indices: Option<&FrameCapture>,
    hub: &Hub,
    envelope: Envelope,
) -> CommandOutcome
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let Envelope {
        id: command_id,
        cmd,
    } = envelope;
    match cmd {
        Command::SetIdentity { key_b64, blocked } => {
            profile::set_identity(telepathy, hub, key_b64, blocked)
                .await
                .into()
        }
        Command::AddContact {
            id,
            nickname,
            peer_id,
        } => profile::add_contact(telepathy, hub, id, nickname, peer_id)
            .await
            .into(),
        Command::RemoveContact { id } => profile::remove_contact(telepathy, hub, id).await.into(),
        Command::BlockPeer { peer_id } => profile::block_peer(telepathy, hub, peer_id).await.into(),
        Command::UnblockPeer { peer_id } => profile::unblock_peer(telepathy, peer_id).into(),
        Command::StartManager => {
            telepathy.start_manager().await;
            CommandOutcome::AckOk
        }
        Command::RestartManager => telepathy
            .restart_manager()
            .await
            .map_err(|error| error.to_string())
            .into(),
        Command::Shutdown | Command::AudioTest => unreachable!("handled in the command loop"),
        Command::StartSession { contact_id } => calls::start_session(telepathy, hub, contact_id)
            .await
            .into(),
        Command::StopSession { contact_id } => {
            calls::stop_session(telepathy, hub, contact_id).await.into()
        }
        Command::StartCall { contact_id } => {
            calls::start_call(telepathy, hub, contact_id).await.into()
        }
        Command::EndCall => {
            telepathy.end_call().await;
            CommandOutcome::AckOk
        }
        Command::AcceptCall { request_id, accept } => {
            calls::accept_call(telepathy, request_id, accept).into()
        }
        Command::JoinRoom {
            members,
            wait: false,
        } => {
            rooms::join_room_detached(telepathy, hub, command_id, members);
            CommandOutcome::AckOk
        }
        Command::JoinRoom {
            members,
            wait: true,
        } => rooms::join_room(telepathy, members).await.into(),
        Command::CancelJoin { request_id } => rooms::cancel_join(hub, request_id).into(),
        Command::SendChat {
            contact_id,
            text,
            attachments,
        } => calls::send_chat(telepathy, hub, contact_id, text, attachments)
            .await
            .into(),
        Command::SetMuted { value } => {
            telepathy.set_muted(value);
            CommandOutcome::AckOk
        }
        Command::SetDeafened { value } => {
            telepathy.set_deafened(value);
            CommandOutcome::AckOk
        }
        Command::SetInputVolumeDb { value } => {
            telepathy.set_input_volume(value);
            CommandOutcome::AckOk
        }
        Command::SetOutputVolumeDb { value } => telepathy
            .set_output_volume(value)
            .map_err(|error| error.to_string())
            .into(),
        Command::SetRmsThresholdDb { value } => {
            telepathy.set_rms_threshold(value);
            CommandOutcome::AckOk
        }
        Command::SetDenoise { value } => {
            telepathy.set_denoise(value);
            CommandOutcome::AckOk
        }
        Command::SetCodecConfig {
            enabled,
            vbr,
            residual_bits,
        } => {
            telepathy.set_codec_config(CodecConfig::new(enabled, vbr, residual_bits));
            CommandOutcome::AckOk
        }
        Command::SetEfficiencyMode { value } => {
            telepathy.set_efficiency_mode(value);
            CommandOutcome::AckOk
        }
        Command::SetPlayCustomRingtones { value } => {
            telepathy.set_play_custom_ringtones(value);
            CommandOutcome::AckOk
        }
        Command::SetCustomRingtone { data_b64 } => {
            audio::set_custom_ringtone(telepathy, data_b64).into()
        }
        Command::SetInputDevice { id } => telepathy
            .set_input_device(id)
            .await
            .map_err(|error| error.to_string())
            .into(),
        Command::SetOutputDevice { id } => telepathy
            .set_output_device(id)
            .await
            .map_err(|error| error.to_string())
            .into(),
        Command::DrainAudioFrameIndices => audio::drain_frame_indices(audio_frame_indices),
        Command::ListDevices => CommandOutcome::Result(json!({
            "supported": false,
            "reason": "the CLI does not report audio devices"
        })),
        Command::StallCallback { .. }
        | Command::ReleaseCallback { .. }
        | Command::CrashAcceptPrompt { .. } => {
            CommandOutcome::AckErr("control commands are handled by the dispatcher".to_string())
        }
    }
}
