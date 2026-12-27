pub(crate) mod audio;
mod call_audio;
pub(crate) mod connections;
mod controls;
pub(crate) mod statistics;

use crate::internal::messages::{AudioHeader, ProtocolMessage};
use crate::internal::session::SessionState;
use atomic_float::AtomicF32;
pub(crate) use controls::AudioControls;
#[cfg(not(target_family = "wasm"))]
pub(crate) use controls::check_ringtone;
use iroh::PublicKey;
use std::sync::{Arc, atomic::AtomicUsize};
use telepathy_audio::RnnModel;

/// Whether the codec is on, whether it uses a variable bitrate, and its
/// residual bits.
pub(crate) type CodecOptions = (bool, bool, f32);

#[derive(Clone)]
pub(crate) struct StatisticsCollectorState {
    pub(crate) input_rms: Arc<AtomicF32>,
    pub(crate) output_rms: Arc<AtomicF32>,
    pub(crate) latency: Arc<AtomicUsize>,
    pub(crate) upload_bandwidth: Arc<AtomicUsize>,
    pub(crate) download_bandwidth: Arc<AtomicUsize>,
    pub(crate) loss: Arc<AtomicUsize>,
}

impl StatisticsCollectorState {
    pub(crate) fn new(state: Option<&Arc<SessionState>>) -> Self {
        Self {
            input_rms: Arc::new(Default::default()),
            output_rms: Arc::new(Default::default()),
            latency: state.map(|s| s.latency.clone()).unwrap_or_default(),
            upload_bandwidth: state
                .map(|s| s.upload_bandwidth.clone())
                .unwrap_or_default(),
            download_bandwidth: state
                .map(|s| s.download_bandwidth.clone())
                .unwrap_or_default(),
            loss: Arc::new(Default::default()),
        }
    }
}

/// The microphone settings of one call or room, read once. The peer is told the
/// header, and the stream opens from the same values, so a setting changed in
/// between waits for the next call.
pub(crate) struct CapturePlan {
    input_device: Option<String>,
    /// The noise suppression model, or none when it is off.
    denoise: Option<RnnModel>,
    /// Concerns only the local encoder, so it is not part of the header.
    codec_vbr_effort: u8,
    header: AudioHeader,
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
