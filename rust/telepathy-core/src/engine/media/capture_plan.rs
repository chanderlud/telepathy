use crate::engine::session::messages::{AudioHeader, ProtocolMessage};
use iroh::PublicKey;
use std::sync::Arc;
use telepathy_audio::RnnModel;

/// Whether the codec is on, whether it uses a variable bitrate, and its
/// residual bits.
pub(crate) type CodecOptions = (bool, bool, f32);

/// The microphone settings of one call or room, read once, so that the stream opens with
/// the values the peer was told.
pub(crate) struct CapturePlan {
    pub(super) input_device: Option<String>,
    /// The noise suppression model, or none when it is off.
    pub(super) denoise: Option<RnnModel>,
    /// Concerns only the local encoder, so it is not part of the header.
    pub(super) codec_vbr_effort: u8,
    pub(super) header: AudioHeader,
}

impl CapturePlan {
    pub(crate) fn new(
        input_device: Option<String>,
        denoise: Option<RnnModel>,
        codec_vbr_effort: u8,
        header: AudioHeader,
    ) -> Self {
        Self {
            input_device,
            denoise,
            codec_vbr_effort,
            header,
        }
    }

    pub(crate) fn header(&self) -> &AudioHeader {
        &self.header
    }

    /// The codec options this side asked for.
    pub(crate) fn codec_options(&self) -> CodecOptions {
        (
            self.header.codec_enabled,
            self.header.vbr,
            self.header.residual_bits as f32,
        )
    }
}

/// state used early in the call before it starts
#[derive(Clone)]
pub(crate) struct EarlyCallState {
    pub(crate) peer: PublicKey,
    pub(crate) capture: Arc<CapturePlan>,
    pub(crate) remote_configuration: AudioHeader,
}

impl EarlyCallState {
    pub(crate) fn new(peer: PublicKey, capture: Arc<CapturePlan>) -> Self {
        Self {
            peer,
            capture,
            remote_configuration: AudioHeader::default(),
        }
    }

    /// The answer that accepts the peer's `offer_id` for this call.
    pub(crate) fn hello_ack(&self, offer_id: u64) -> ProtocolMessage {
        ProtocolMessage::HelloAck {
            audio_header: self.capture.header().clone(),
            offer_id,
        }
    }

    /// The codec options both sides of a direct call agree on.
    pub(crate) fn codec_config(&self) -> CodecOptions {
        let (codec_enabled, vbr, residual_bits) = self.capture.codec_options();
        (
            self.remote_configuration.codec_enabled || codec_enabled,
            self.remote_configuration.vbr || vbr,
            (self.remote_configuration.residual_bits as f32).min(residual_bits),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::SecretKey;

    fn header((codec_enabled, vbr, residual_bits): CodecOptions) -> AudioHeader {
        AudioHeader {
            sample_rate: 48_000,
            codec_enabled,
            vbr,
            residual_bits: residual_bits.into(),
        }
    }

    /// What a side that asked for `local` uses with a peer that asked for `remote`.
    fn agreed(local: CodecOptions, remote: CodecOptions) -> CodecOptions {
        let capture = Arc::new(CapturePlan::new(None, None, 0, header(local)));
        let mut state = EarlyCallState::new(SecretKey::generate().public(), capture);
        state.remote_configuration = header(remote);
        state.codec_config()
    }

    #[test]
    fn both_sides_agree_on_what_either_asked_for_at_the_lower_bits() {
        for (one, other, expected) in [
            (
                (false, false, 5.0),
                (false, false, 5.0),
                (false, false, 5.0),
            ),
            ((true, false, 6.5), (false, false, 3.0), (true, false, 3.0)),
            ((false, true, 2.0), (true, false, 8.0), (true, true, 2.0)),
            ((true, true, 8.0), (true, true, 8.0), (true, true, 8.0)),
        ] {
            assert_eq!(agreed(one, other), expected, "{one:?} and {other:?}");
            assert_eq!(agreed(other, one), expected, "{other:?} and {one:?}");
        }
    }
}
