use super::CommandOutcome;
use crate::audio::FrameCapture;
use crate::runner::SharedTelepathy;
use base64::Engine;
use serde_json::json;
use telepathy_audio::devices::AudioHost;

pub(super) fn set_custom_ringtone<H>(
    telepathy: &SharedTelepathy<H>,
    data_b64: Option<String>,
) -> Result<(), String>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let ringtone = data_b64
        .map(|data| base64::engine::general_purpose::STANDARD.decode(data))
        .transpose()
        .map_err(|err| format!("invalid base64 ringtone: {err}"))?;
    telepathy
        .set_custom_ringtone(ringtone)
        .map_err(|error| error.to_string())
}

pub(super) fn drain_frame_indices(capture: Option<&FrameCapture>) -> CommandOutcome {
    match capture {
        Some(capture) => CommandOutcome::Result(json!({ "indices": capture.drain() })),
        None => CommandOutcome::AckErr(
            "drain_audio_frame_indices requires --capture-audio-frame-indices".to_string(),
        ),
    }
}
