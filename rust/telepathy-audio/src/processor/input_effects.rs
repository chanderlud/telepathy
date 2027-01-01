use super::{PCM_TAG, SEA_TAG};
use crate::error::Error;
use crate::io::{LIVE_SAMPLE_RATE, LiveInput, LiveInputSettings};
use crate::sea::encoder::SeaEncoder;
use bytes::{BufMut, Bytes, BytesMut};
use nnnoiseless::{DenoiseState, FRAME_SIZE};
use std::sync::Arc;

pub(crate) struct InputEffects<'model> {
    denoiser: Option<Box<DenoiseState<'model>>>,
    encoder: Option<SeaEncoder>,
    live: Option<LiveCapture>,
}

impl<'model> InputEffects<'model> {
    pub(crate) fn fixed(
        denoiser: Option<Box<DenoiseState<'model>>>,
        encoder: Option<SeaEncoder>,
    ) -> Self {
        Self {
            denoiser,
            encoder,
            live: None,
        }
    }

    pub(crate) fn live(control: LiveInput) -> Self {
        Self {
            denoiser: None,
            encoder: None,
            live: Some(LiveCapture {
                control,
                revision: 0,
                settings: LiveInputSettings::default(),
            }),
        }
    }

    pub(super) fn update(&mut self) -> Result<(), Error> {
        let Some(live) = &mut self.live else {
            return Ok(());
        };
        let Some(settings) = live.control.read_changed(&mut live.revision) else {
            return Ok(());
        };

        match (&settings.model, &live.settings.model) {
            (Some(model), Some(previous)) if Arc::ptr_eq(model, previous) => {}
            (Some(model), _) => self.denoiser = Some(DenoiseState::from_model((**model).clone())),
            (None, _) => self.denoiser = None,
        }
        if settings.codec != live.settings.codec {
            self.encoder = settings
                .codec
                .as_ref()
                .map(|codec| SeaEncoder::new(1, LIVE_SAMPLE_RATE, codec.clone()))
                .transpose()?;
        }
        live.settings = settings;
        Ok(())
    }

    pub(super) fn denoise<'frame>(
        &mut self,
        frame: &'frame [f32],
        filtered: &'frame mut [f32; FRAME_SIZE],
    ) -> &'frame [f32] {
        if let Some(denoiser) = &mut self.denoiser {
            denoiser.process_frame(filtered, frame);
            filtered
        } else {
            frame
        }
    }

    pub(super) fn encode(&mut self, frame: &[i16; FRAME_SIZE]) -> Result<Bytes, Error> {
        let (tag, payload) = if let Some(encoder) = &mut self.encoder {
            (SEA_TAG, encoder.encode_chunk(frame)?)
        } else {
            // i16 has no padding, and the bytes are read only while `frame` is borrowed.
            let pcm =
                unsafe { std::slice::from_raw_parts(frame.as_ptr().cast(), size_of_val(frame)) };
            (PCM_TAG, pcm)
        };
        if self.live.is_none() {
            return Ok(Bytes::copy_from_slice(payload));
        }
        let mut encoded = BytesMut::with_capacity(payload.len() + 1);
        encoded.put_u8(tag);
        encoded.extend_from_slice(payload);
        Ok(encoded.freeze())
    }
}

struct LiveCapture {
    control: LiveInput,
    revision: usize,
    settings: LiveInputSettings,
}
