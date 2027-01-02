use super::{NETWORK_FRAME, PCM_TAG, SEA_TAG};
use crate::dsp::{f32_to_i16, to_i16};
use crate::error::Error;
use crate::io::{LiveInput, LiveInputSettings};
use crate::sea::encoder::SeaEncoder;
use bytes::Bytes;
use nnnoiseless::{DenoiseState, FRAME_SIZE};
use std::sync::Arc;

#[derive(Default)]
pub struct InputEffects<'model> {
    pub(super) denoiser: Option<Box<DenoiseState<'model>>>,
    encoder: Option<SeaEncoder>,
    live: Option<LiveCapture>,
}

impl<'model> InputEffects<'model> {
    pub fn fixed(denoiser: Option<Box<DenoiseState<'model>>>, encoder: Option<SeaEncoder>) -> Self {
        Self {
            denoiser,
            encoder,
            live: None,
        }
    }

    pub fn live(control: Arc<LiveInput>) -> Self {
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

    pub(super) fn update(&mut self, output_rate: usize) -> Result<ModelChange, Error> {
        let Some(live) = &mut self.live else {
            return Ok(ModelChange::Unchanged);
        };
        let Some(settings) = live.control.read_changed(&mut live.revision) else {
            return Ok(ModelChange::Unchanged);
        };
        if settings.codec != live.settings.codec {
            self.encoder = settings
                .codec
                .as_ref()
                .map(|codec| SeaEncoder::new(1, output_rate as u32, codec.clone()))
                .transpose()?;
        }
        let change = match (&settings.model, &live.settings.model) {
            (Some(model), Some(previous)) if Arc::ptr_eq(model, previous) => ModelChange::Unchanged,
            (None, None) => ModelChange::Unchanged,
            _ => ModelChange::Replace(settings.model.clone()),
        };
        live.settings = settings;
        Ok(change)
    }

    pub(super) fn encode(&mut self, samples: &[f32], header_size: usize) -> Result<Bytes, Error> {
        let tagged = self.live.is_some();
        let offset = header_size + usize::from(tagged);
        let mut packet = if let Some(encoder) = &mut self.encoder {
            let mut frame = [0; FRAME_SIZE];
            f32_to_i16(samples, &mut frame);
            encoder.encode_packet(&frame, offset)?
        } else {
            let mut packet = vec![0; offset + NETWORK_FRAME];
            let payload = packet[offset..].as_chunks_mut::<2>().0;
            for (dst, &src) in payload.iter_mut().zip(samples) {
                let sample = to_i16(src);
                *dst = if tagged {
                    sample.to_le_bytes()
                } else {
                    sample.to_ne_bytes()
                };
            }
            packet
        };
        if tagged {
            packet[header_size] = if self.encoder.is_some() {
                SEA_TAG
            } else {
                PCM_TAG
            };
        }
        Ok(packet.into())
    }
}

struct LiveCapture {
    control: Arc<LiveInput>,
    revision: usize,
    settings: LiveInputSettings,
}

pub(super) enum ModelChange {
    Unchanged,
    Replace(Option<Arc<nnnoiseless::RnnModel>>),
}
