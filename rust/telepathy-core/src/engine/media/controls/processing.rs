use super::AudioControls;
use crate::engine::call::slot::CallId;
use crate::engine::media::CodecOptions;
use crate::engine::media::capture_plan::negotiate;
use crate::types::CodecConfig;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, MutexGuard, Weak};
use telepathy_audio::RnnModel;
use telepathy_audio::io::{CodecBitrateMode, LiveInput};
use tokio::sync::watch;

#[derive(Default)]
pub(super) struct Processing {
    codec: CodecConfig,
    model: Arc<RnnModel>,
    active: Option<(CallId, Weak<LiveInput>, Encoding)>,
}

impl Processing {
    pub(super) fn new(codec: CodecConfig) -> Self {
        Self {
            codec: codec.within_limits(),
            ..Self::default()
        }
    }

    fn apply_codec(&self) {
        let Some((_, input, encoding)) = &self.active else {
            return;
        };
        let Some(input) = input.upgrade() else { return };
        let local = (self.codec.enabled, self.codec.vbr, self.codec.residual_bits);
        let (enabled, vbr, bits) = match *encoding {
            Encoding::Direct(peer) => negotiate(local, peer),
            Encoding::Room(options) => options,
            Encoding::Loopback => local,
        };
        let mode = if vbr {
            CodecBitrateMode::Vbr
        } else {
            CodecBitrateMode::Cbr
        };
        input.set_codec(enabled.then_some((mode, bits, self.codec.vbr_effort)));
    }

    fn apply_denoise(&self, enabled: bool) {
        if let Some((_, input, _)) = &self.active
            && let Some(input) = input.upgrade()
        {
            input.set_denoise(enabled.then(|| self.model.clone()));
        }
    }
}

pub(crate) enum Encoding {
    Direct(CodecOptions),
    Room(CodecOptions),
    Loopback,
}

impl AudioControls {
    fn processing(&self) -> MutexGuard<'_, Processing> {
        self.processing.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn begin_input(&self, owner: CallId, encoding: Encoding) -> Arc<LiveInput> {
        let input = Arc::new(LiveInput::default());
        let mut processing = self.processing();
        processing.active = Some((owner, Arc::downgrade(&input), encoding));
        processing.apply_codec();
        processing.apply_denoise(self.denoise.load(Relaxed));
        input
    }

    pub(crate) fn set_denoise(&self, enabled: bool) {
        let processing = self.processing();
        if self.denoise.swap(enabled, Relaxed) != enabled {
            processing.apply_denoise(enabled);
        }
    }

    pub(crate) fn set_model(&self, model: RnnModel) {
        let mut processing = self.processing();
        processing.model = Arc::new(model);
        if self.denoise.load(Relaxed) {
            processing.apply_denoise(true);
        }
    }

    pub(crate) fn codec_config(&self) -> CodecConfig {
        self.processing().codec
    }

    pub(crate) fn set_codec_config(&self, config: CodecConfig) {
        let mut processing = self.processing();
        let config = config.within_limits();
        let previous = processing.codec;
        if previous == config {
            return;
        }
        processing.codec = config;
        processing.apply_codec();
        if previous.enabled != config.enabled
            || previous.vbr != config.vbr
            || previous.residual_bits != config.residual_bits
        {
            self.codec_changes.send_replace(());
        }
    }

    pub(crate) fn codec_changes(&self) -> watch::Receiver<()> {
        let mut changes = self.codec_changes.subscribe();
        // Reconcile changes made while the offer was ringing or devices were opening.
        changes.mark_changed();
        changes
    }

    pub(crate) fn peer_codec(&self, owner: CallId, options: CodecOptions) {
        let mut processing = self.processing();
        if let Some((current, _, Encoding::Direct(peer))) = &mut processing.active
            && *current == owner
            && *peer != options
        {
            *peer = options;
            processing.apply_codec();
        }
    }
}
