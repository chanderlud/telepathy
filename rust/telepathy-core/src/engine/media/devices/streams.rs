use super::live_queue::{KanalSink, KanalSource, live_queue_frames};
use super::stream_reporter::{StreamReporter, StreamRetirement};
#[cfg(target_family = "wasm")]
use super::web_input::web_input_missing;
use super::{ANSWER_LIMIT, AudioDevices, device_failure};
use crate::engine::Result;
use crate::engine::call::slot::CallId;
use crate::engine::error::{AudioStreamDirection, AudioStreamError};
use crate::engine::media::devices::thread::DeviceStream;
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
        let audio = &self.controls;
        let (codec_enabled, vbr, residual_bits) = codec_options;
        let (sender, receiver) = kanal::bounded_async(live_queue_frames(plan.header.sample_rate));
        let reporter = StreamReporter::new(
            AudioStreamDirection::Input,
            stream_error,
            Arc::clone(end_call),
        );
        let exit_reporter = reporter.clone();
        let retirement = reporter.retirement();

        let mut builder = AudioInputBuilder::new()
            .device(plan.input_device.clone())
            // The device can open at another rate than it reported, when the
            // system default changed since. The peer plays the announced rate.
            .output_sample_rate(plan.header.sample_rate)
            .input_volume_shared(audio.get_input_volume())
            .rms_threshold_shared(audio.get_rms_threshold())
            .muted_shared(&audio.muted)
            .rms_shared(&statistics_state.input_rms)
            .on_error(move |error| reporter.device_error(&error))
            .on_exit(move |exit| exit_reporter.processor_exit(exit))
            .sink(KanalSink::new(sender));

        if codec_enabled {
            builder = builder
                .codec(
                    if vbr {
                        CodecBitrateMode::Vbr
                    } else {
                        CodecBitrateMode::Cbr
                    },
                    residual_bits,
                )
                // encoder-only, so the local preference applies even when the
                // peer is the one that asked for VBR
                .codec_vbr_effort(plan.codec_vbr_effort);
        }

        if let Some(model) = &plan.denoise {
            builder = builder.denoise(model.clone());
        }

        #[cfg(target_family = "wasm")]
        {
            // `plan_capture` has opened the input. If it is missing, end the call with an
            // error, because a panic would take down the app.
            let wrapper = self
                .call_slot
                .take_web_input(owner)
                .ok_or_else(web_input_missing)?;

            builder = builder.web_audio_wrapper(wrapper);
        }

        let (host, thread) = (self.host.clone(), self.thread.clone());
        let device = AudioStreamDirection::Input;
        let opening = self
            .thread
            .run(device, self.microphone_open_limit, move || {
                let handle = builder.build(&host)?;
                Ok::<_, telepathy_audio::Error>(DeviceStream::new(handle, device, thread))
            });
        let stream = opening.await.map_err(device_failure)??;
        Ok(InputHelper::new(retirement, stream, receiver))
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
        let audio = &self.controls;
        let device_id = audio.output_device.lock().await.clone();
        let (sender, receiver) = kanal::bounded(live_queue_frames(remote_sample_rate as u32));
        let output_volume = audio.output_volume_for_peer(peer)?;
        let reporter = StreamReporter::new(AudioStreamDirection::Output, stream_error, end_call);
        let exit_reporter = reporter.clone();
        let retirement = reporter.retirement();
        let builder = AudioOutputBuilder::new()
            .source(KanalSource::new(receiver))
            .device(device_id)
            .sample_rate(remote_sample_rate as u32)
            .output_volume_shared(&output_volume)
            .deafened_shared(&audio.deafened)
            .rms_shared(&statistics_state.output_rms)
            .loss_shared(&statistics_state.loss)
            .codec(codec_enabled)
            .on_error(move |error| reporter.device_error(&error))
            .on_exit(move |exit| exit_reporter.processor_exit(exit));

        let (host, thread) = (self.host.clone(), self.thread.clone());
        let device = AudioStreamDirection::Output;
        let opening = self.thread.run(device, ANSWER_LIMIT, move || {
            let handle = builder.build(&host)?;
            Ok::<_, telepathy_audio::Error>(DeviceStream::new(handle, device, thread))
        });
        let stream = opening.await.map_err(device_failure)??;
        Ok(OutputHelper::new(retirement, stream, sender))
    }
}

pub(crate) struct OutputHelper<O: Send + 'static> {
    /// Declared first, so the stream is retired before its device closes.
    _retirement: StreamRetirement,
    _stream: DeviceStream<AudioOutputHandle<O>>,
    sender: Option<kanal::Sender<Bytes>>,
}

impl<O: Send + 'static> OutputHelper<O> {
    fn new(
        retirement: StreamRetirement,
        stream: DeviceStream<AudioOutputHandle<O>>,
        sender: kanal::Sender<Bytes>,
    ) -> Self {
        Self {
            _retirement: retirement,
            _stream: stream,
            sender: Some(sender),
        }
    }

    pub(crate) fn sender(&mut self) -> kanal::Sender<Bytes> {
        self.sender.take().expect("sender already taken")
    }
}

pub(crate) struct InputHelper<I: Send + 'static> {
    /// Declared first, so the stream is retired before its device closes.
    _retirement: StreamRetirement,
    _stream: DeviceStream<AudioInputHandle<I>>,
    receiver: Option<kanal::AsyncReceiver<Bytes>>,
}

impl<I: Send + 'static> InputHelper<I> {
    fn new(
        retirement: StreamRetirement,
        stream: DeviceStream<AudioInputHandle<I>>,
        receiver: kanal::AsyncReceiver<Bytes>,
    ) -> Self {
        Self {
            _retirement: retirement,
            _stream: stream,
            receiver: Some(receiver),
        }
    }

    pub(crate) fn receiver(&mut self) -> kanal::AsyncReceiver<Bytes> {
        self.receiver.take().expect("receiver already taken")
    }
}
