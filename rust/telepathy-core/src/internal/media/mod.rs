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

/// state used early in the call before it starts
#[derive(Clone)]
pub(crate) struct EarlyCallState {
    pub(crate) peer: PublicKey,
    pub(crate) local_configuration: AudioHeader,
    pub(crate) remote_configuration: AudioHeader,
}

impl EarlyCallState {
    /// The answer that accepts the peer's `offer_id` for this call.
    pub(crate) fn hello_ack(&self, offer_id: u64) -> ProtocolMessage {
        ProtocolMessage::HelloAck {
            audio_header: self.local_configuration.clone(),
            offer_id,
        }
    }

    pub(crate) fn codec_config(&self) -> (bool, bool, f32) {
        let codec_enabled =
            self.remote_configuration.codec_enabled || self.local_configuration.codec_enabled;
        let vbr = self.remote_configuration.vbr || self.local_configuration.vbr;
        let residual_bits = (self.remote_configuration.residual_bits as f32)
            .min(self.local_configuration.residual_bits as f32);
        (codec_enabled, vbr, residual_bits)
    }
}
