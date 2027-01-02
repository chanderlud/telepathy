use super::CodecBitrateMode;
use crate::sea::encoder::{EncoderSettings, MAX_VBR_EFFORT};
use nnnoiseless::RnnModel;
use std::sync::Arc;
#[cfg(not(target_family = "wasm"))]
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(target_family = "wasm")]
use wasm_sync::Mutex;

pub(crate) const DENOISE_SAMPLE_RATE: u32 = 48_000;

/// Shares noise suppression and encoder settings with running input streams.
/// The default sends PCM without noise suppression.
#[derive(Default)]
pub struct LiveInput {
    revision: AtomicUsize,
    settings: Mutex<LiveInputSettings>,
}

impl LiveInput {
    /// Uses the given model for noise suppression, or disables suppression with `None`.
    pub fn set_denoise(&self, model: Option<Arc<RnnModel>>) {
        let mut settings = self.settings.lock().unwrap();
        if model.is_some() || settings.model.is_some() {
            settings.model = model;
            self.revision.fetch_add(1, Ordering::Release);
        }
    }

    /// Sets the SEA mode, residual bits from 1 to 8, and VBR effort. `None` switches to PCM.
    pub fn set_codec(&self, codec: Option<(CodecBitrateMode, f32, u8)>) {
        let codec = codec.map(|(mode, bits, effort)| {
            let vbr = mode == CodecBitrateMode::Vbr;
            let bits = bits.clamp(1.0, 8.0).max(1.0);
            EncoderSettings {
                residual_bits: if vbr { bits } else { bits.floor() },
                vbr,
                vbr_residual_beam_width: if vbr { effort.min(MAX_VBR_EFFORT) } else { 0 },
                ..Default::default()
            }
        });
        let mut settings = self.settings.lock().unwrap();
        if settings.codec != codec {
            settings.codec = codec;
            self.revision.fetch_add(1, Ordering::Release);
        }
    }

    pub(crate) fn read_changed(&self, revision: &mut usize) -> Option<LiveInputSettings> {
        if self.revision.load(Ordering::Acquire) == *revision {
            return None;
        }

        let settings = self.settings.lock().unwrap();
        *revision = self.revision.load(Ordering::Relaxed);
        Some(settings.clone())
    }
}

#[derive(Clone, Default)]
pub(crate) struct LiveInputSettings {
    pub(crate) model: Option<Arc<RnnModel>>,
    pub(crate) codec: Option<EncoderSettings>,
}
