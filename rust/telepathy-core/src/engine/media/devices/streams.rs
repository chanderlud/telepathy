use super::live_queue::{KanalSink, KanalSource, live_queue_frames};
use super::live_stream::LiveStream;
use super::stream_reporter::StreamReporter;
#[cfg(target_family = "wasm")]
use super::web_input::web_input_missing;
use super::{ANSWER_LIMIT, AudioDevices};
use crate::engine::Result;
use crate::engine::call::slot::CallId;
use crate::engine::error::{AudioStreamDirection, AudioStreamError};
use crate::engine::media::{CapturePlan, CodecOptions, StatisticsCollectorState};
use bytes::Bytes;
use iroh::PublicKey;
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;
use telepathy_audio::io::{
    AudioInputBuilder, AudioInputHandle, AudioOutputBuilder, AudioOutputHandle, CodecBitrateMode,
};
use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedSender;

impl<H: AudioHost + Clone + Send + 'static> AudioDevices<H> {
    /// Opens the microphone on the device thread. When the caller stops waiting, a
    /// microphone that opens later is closed there, and what it reports reaches nobody.
    #[cfg_attr(not(target_family = "wasm"), expect(unused_variables))]
    pub(crate) async fn setup_input(
        &self,
        owner: CallId,
        plan: &CapturePlan,
        codec_options: CodecOptions,
        statistics_state: &StatisticsCollectorState,
        end_call: &Arc<Notify>,
        stream_error: UnboundedSender<AudioStreamError>,
    ) -> Result<InputHelper<H::InputStream>> {
        let controls = Arc::clone(&self.controls);
        let (codec_enabled, vbr, residual_bits) = codec_options;
        let bitrate_mode = if vbr {
            CodecBitrateMode::Vbr
        } else {
            CodecBitrateMode::Cbr
        };
        let sample_rate = plan.header.sample_rate;
        // encoder-only, so the local preference applies even when the
        // peer is the one that asked for VBR
        let vbr_effort = plan.codec_vbr_effort;
        let (device_id, denoise) = (plan.input_device.clone(), plan.denoise.clone());
        let rms = Arc::clone(&statistics_state.input_rms);
        let (sender, receiver) = kanal::bounded_async(live_queue_frames(sample_rate));

        // `plan_capture` has opened the input. If it is missing, end the call with an
        // error, because a panic would take down the app.
        #[cfg(target_family = "wasm")]
        let mut web_input = Some(
            self.call_slot
                .take_web_input(owner)
                .ok_or_else(web_input_missing)?,
        );

        let host = self.host.clone();
        let open = move |reporter: StreamReporter| {
            let sink = KanalSink::new(sender.clone(), reporter.retired());
            let exit_reporter = reporter.clone();
            let mut builder = AudioInputBuilder::new()
                .device(device_id.clone())
                // The device can open at another rate than it reported, when the
                // system default changed since. The peer plays the announced rate.
                .output_sample_rate(sample_rate)
                .input_volume_shared(controls.get_input_volume())
                .rms_threshold_shared(controls.get_rms_threshold())
                .muted_shared(&controls.muted)
                .rms_shared(&rms)
                .on_error(move |error| reporter.device_error(&error))
                .on_exit(move |exit| exit_reporter.processor_exit(exit))
                .sink(sink);
            if codec_enabled {
                builder = builder
                    .codec(bitrate_mode, residual_bits)
                    .codec_vbr_effort(vbr_effort);
            }
            if let Some(model) = &denoise {
                builder = builder.denoise(model.clone());
            }
            #[cfg(target_family = "wasm")]
            if let Some(input) = web_input.take() {
                builder = builder.web_audio_wrapper(input);
            }
            builder.build(&host)
        };
        let stream = LiveStream::new(
            AudioStreamDirection::Input,
            self.thread.clone(),
            stream_error,
            Arc::clone(end_call),
            Box::new(open),
        );
        stream.open(self.microphone_open_limit).await?;
        Ok(InputHelper::new(stream, receiver))
    }

    /// Like [`Self::setup_input`], for the speaker.
    pub(crate) async fn setup_output(
        &self,
        peer: PublicKey,
        remote_sample_rate: f64,
        codec_enabled: bool,
        statistics_state: &StatisticsCollectorState,
        end_call: Arc<Notify>,
        stream_error: UnboundedSender<AudioStreamError>,
    ) -> Result<OutputHelper<H::OutputStream>> {
        let controls = Arc::clone(&self.controls);
        let device_id = controls.output_device.lock().await.clone();
        let output_volume = controls.output_volume_for_peer(peer)?;
        let sample_rate = remote_sample_rate as u32;
        let rms = Arc::clone(&statistics_state.output_rms);
        let loss = Arc::clone(&statistics_state.loss);
        let (sender, receiver) = kanal::bounded(live_queue_frames(sample_rate));

        let host = self.host.clone();
        let open = move |reporter: StreamReporter| {
            let exit_reporter = reporter.clone();
            AudioOutputBuilder::new()
                .source(KanalSource::new(receiver.clone(), reporter.retired()))
                .device(device_id.clone())
                .sample_rate(sample_rate)
                .output_volume_shared(&output_volume)
                .deafened_shared(&controls.deafened)
                .rms_shared(&rms)
                .loss_shared(&loss)
                .codec(codec_enabled)
                .on_error(move |error| reporter.device_error(&error))
                .on_exit(move |exit| exit_reporter.processor_exit(exit))
                .build(&host)
        };
        let stream = LiveStream::new(
            AudioStreamDirection::Output,
            self.thread.clone(),
            stream_error,
            end_call,
            Box::new(open),
        );
        stream.open(ANSWER_LIMIT).await?;
        Ok(OutputHelper::new(stream, sender))
    }
}

pub(crate) struct OutputHelper<O: Send + 'static> {
    _stream: LiveStream<AudioOutputHandle<O>>,
    sender: Option<kanal::Sender<Bytes>>,
}

impl<O: Send + 'static> OutputHelper<O> {
    fn new(stream: LiveStream<AudioOutputHandle<O>>, sender: kanal::Sender<Bytes>) -> Self {
        Self {
            _stream: stream,
            sender: Some(sender),
        }
    }

    pub(crate) fn sender(&mut self) -> kanal::Sender<Bytes> {
        self.sender.take().expect("sender already taken")
    }
}

pub(crate) struct InputHelper<I: Send + 'static> {
    _stream: LiveStream<AudioInputHandle<I>>,
    receiver: Option<kanal::AsyncReceiver<Bytes>>,
}

impl<I: Send + 'static> InputHelper<I> {
    fn new(stream: LiveStream<AudioInputHandle<I>>, receiver: kanal::AsyncReceiver<Bytes>) -> Self {
        Self {
            _stream: stream,
            receiver: Some(receiver),
        }
    }

    pub(crate) fn receiver(&mut self) -> kanal::AsyncReceiver<Bytes> {
        self.receiver.take().expect("receiver already taken")
    }
}
