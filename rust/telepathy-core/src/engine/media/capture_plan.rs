use crate::engine::session::messages::{AudioHeader, ProtocolMessage};
use iroh::PublicKey;
use std::sync::Arc;

/// Whether the codec is on, whether it uses a variable bitrate, and its
/// residual bits.
pub(crate) type CodecOptions = (bool, bool, f32);

/// The initial wire format announced in the offer or answer.
pub(crate) struct CapturePlan {
    header: AudioHeader,
}

impl CapturePlan {
    pub(crate) fn new(header: AudioHeader) -> Self {
        Self { header }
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
        negotiate(self.capture.codec_options(), self.remote_options())
    }

    pub(crate) fn remote_options(&self) -> CodecOptions {
        let remote = &self.remote_configuration;
        (
            remote.codec_enabled,
            remote.vbr,
            remote.residual_bits as f32,
        )
    }
}

pub(super) fn negotiate(local: CodecOptions, remote: CodecOptions) -> CodecOptions {
    (
        local.0 || remote.0,
        local.1 || remote.1,
        local.2.min(remote.2),
    )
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
        let capture = Arc::new(CapturePlan::new(header(local)));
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
