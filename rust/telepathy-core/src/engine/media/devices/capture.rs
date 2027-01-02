use super::AudioDevices;
#[cfg(not(target_family = "wasm"))]
use super::{ANSWER_LIMIT, device_failure};
use crate::engine::Result;
use crate::engine::call::slot::CallId;
#[cfg(not(target_family = "wasm"))]
use crate::engine::error::AudioStreamDirection;
use crate::engine::media::{CapturePlan, CodecOptions};
use crate::engine::session::messages::AudioHeader;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use telepathy_audio::devices::AudioHost;

/// The codec options of every room stream, whatever the user selected for
/// direct calls.
const ROOM_CODEC: CodecOptions = (true, true, 5_f32);

const STANDARD_SAMPLE_RATE: u32 = 48_000;

impl<H: AudioHost + Clone + Send + 'static> AudioDevices<H> {
    /// Reads the microphone settings for a direct call or audio test.
    /// `owner` is the call slot the setup is for, if the caller knows it.
    pub(crate) async fn plan_call_capture(
        &self,
        owner: Option<CallId>,
    ) -> Result<Arc<CapturePlan>> {
        let codec = self.controls.codec_config();
        let codec_options = (codec.enabled, codec.vbr, codec.residual_bits);
        self.plan_capture(owner, codec_options).await
    }

    /// Reads the microphone settings for a room. Every member's leg announces
    /// this plan, because the room opens one input for all of them.
    pub(crate) async fn plan_room_capture(&self, owner: CallId) -> Result<Arc<CapturePlan>> {
        self.plan_capture(Some(owner), ROOM_CODEC).await
    }

    #[cfg_attr(not(target_family = "wasm"), expect(unused_variables))]
    async fn plan_capture(
        &self,
        owner: Option<CallId>,
        (codec_enabled, vbr, residual_bits): CodecOptions,
    ) -> Result<Arc<CapturePlan>> {
        // The web build opens the microphone here, except for an outgoing start, which
        // has installed it already.
        #[cfg(target_family = "wasm")]
        let device_rate = self.ensure_web_input(owner).await?;

        // Keep this rate for the entire call. Changing the packet duration
        // would also change the playout deadlines of frames already in flight.
        let sample_rate = if self.controls.denoise.load(Relaxed) {
            STANDARD_SAMPLE_RATE
        } else {
            #[cfg(not(target_family = "wasm"))]
            let device_rate = {
                let selected = self.controls.input_device.lock().await;
                let (host, device) = (self.host.clone(), selected.clone());
                self.thread
                    .run(AudioStreamDirection::Input, ANSWER_LIMIT, move || {
                        host.input_sample_rate(device.as_deref())
                    })
                    .await
                    .map_err(device_failure)??
            };
            if AudioHeader::accepts_sample_rate(device_rate) {
                device_rate
            } else {
                STANDARD_SAMPLE_RATE
            }
        };

        Ok(Arc::new(CapturePlan::new(AudioHeader {
            sample_rate,
            codec_enabled,
            vbr,
            residual_bits: residual_bits as f64,
        })))
    }
}
