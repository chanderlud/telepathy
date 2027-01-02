use super::live_queue::{InputRoute, KanalSink, KanalSource, OutputRoute, live_queue_frames};
use super::live_stream::LiveStream;
use super::stream_reporter::{Staging, StreamReporter};
#[cfg(target_family = "wasm")]
use super::web_input::web_input_missing;
use super::{ANSWER_LIMIT, AudioDevices};
use crate::engine::Result;
use crate::engine::call::slot::CallId;
use crate::engine::error::{AudioStreamDirection, AudioStreamError};
use crate::engine::media::connections::HEADER_SIZE;
use crate::engine::media::{Encoding, StatisticsCollectorState};
use atomic_float::AtomicF32;
use bytes::Bytes;
use iroh::PublicKey;
use std::sync::{Arc, Mutex};
use telepathy_audio::devices::AudioHost;
use telepathy_audio::io::{
    AudioInputBuilder, AudioInputHandle, AudioOutputBuilder, AudioOutputHandle, LiveInput,
};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;

pub(super) type ActiveInput<I> = Active<Input, AudioInputHandle<I>, kanal::AsyncReceiver<Bytes>>;
pub(super) type ActiveOutput<O> = Active<Output, AudioOutputHandle<O>, kanal::Sender<Bytes>>;

#[derive(Clone)]
struct Reporting {
    errors: UnboundedSender<AudioStreamError>,
    end_call: Arc<Notify>,
    statistics: StatisticsCollectorState,
}

#[derive(Clone)]
pub(super) struct Input {
    reporting: Reporting,
    processing: Arc<LiveInput>,
    header_size: usize,
    rate: u32,
    #[cfg(target_family = "wasm")]
    owner: CallId,
}

#[derive(Clone)]
pub(super) struct Output {
    reporting: Reporting,
    volume: Arc<AtomicF32>,
    rate: u32,
}

/// Only the call or room leg owns this. A switch holds a weak reference across
/// the driver wait, so a hang-up can still release everything immediately.
pub(super) struct Active<C, S: Send + 'static, Q> {
    config: C,
    stream: Mutex<LiveStream<S>>,
    route: watch::Sender<Q>,
    closed: CancellationToken,
}

impl<C, S: Send + 'static, Q> Active<C, S, Q> {
    fn new(config: C, (stream, queue): (LiveStream<S>, Q)) -> Arc<Self> {
        Arc::new(Self {
            config,
            stream: Mutex::new(stream),
            route: watch::Sender::new(queue),
            closed: CancellationToken::new(),
        })
    }

    fn replace(&self, (stream, queue): (LiveStream<S>, Q)) -> Q {
        let mut current = self.stream.lock().unwrap();
        *current = stream;
        self.route.send_replace(queue)
    }
}

impl<C, S: Send + 'static, Q> Drop for Active<C, S, Q> {
    fn drop(&mut self) {
        self.closed.cancel();
    }
}

pub(crate) struct InputHelper<I: Send + 'static>(Arc<ActiveInput<I>>);

impl<I: Send + 'static> InputHelper<I> {
    pub(crate) fn receiver(&self) -> InputRoute {
        InputRoute::new(self.0.route.subscribe())
    }
}

pub(crate) struct OutputHelper<O: Send + 'static>(Arc<ActiveOutput<O>>);

impl<O: Send + 'static> OutputHelper<O> {
    pub(crate) fn sender(&self) -> OutputRoute {
        self.0.route.subscribe()
    }
}

impl<H: AudioHost + Clone + Send + 'static> AudioDevices<H> {
    pub(crate) async fn setup_input(
        &self,
        owner: CallId,
        encoding: Encoding,
        rate: u32,
        statistics: &StatisticsCollectorState,
        end_call: &Arc<Notify>,
        errors: UnboundedSender<AudioStreamError>,
    ) -> Result<InputHelper<H::InputStream>> {
        let selected = self.controls.input_device.lock().await;
        let input = Input {
            reporting: Reporting {
                errors,
                end_call: end_call.clone(),
                statistics: statistics.clone(),
            },
            rate,
            header_size: if matches!(encoding, Encoding::Loopback) {
                0
            } else {
                HEADER_SIZE
            },
            processing: self.controls.begin_input(owner, encoding),
            #[cfg(target_family = "wasm")]
            owner,
        };
        let stream = self.open_input(&input, selected.clone(), None).await?;
        let active = Active::new(input, stream);
        *self.routes.input.lock().unwrap() = Arc::downgrade(&active);
        Ok(InputHelper(active))
    }

    pub(crate) async fn switch_input(&self, device: Option<String>) -> Result<()> {
        let mut selected = self.controls.input_device.lock().await;
        if *selected == device {
            return Ok(());
        }
        let current = self.routes.input.lock().unwrap().clone();
        if let Some((config, closed)) = current
            .upgrade()
            .map(|s| (s.config.clone(), s.closed.clone()))
        {
            let staging = Staging::new();
            let opening = self.open_input(&config, device.clone(), Some(staging.clone()));
            tokio::select! {
                biased;
                _ = closed.cancelled() => {}
                result = opening => {
                    if let Some(input) = current.upgrade() {
                        let replacement = result?;
                        staging.commit()?;
                        _ = input.replace(replacement).close();
                    }
                }
            }
        }
        *selected = device;
        Ok(())
    }

    async fn open_input(
        &self,
        input: &Input,
        device_id: Option<String>,
        staging: Option<Staging>,
    ) -> Result<(
        LiveStream<AudioInputHandle<H::InputStream>>,
        kanal::AsyncReceiver<Bytes>,
    )> {
        let (sender, receiver) = kanal::bounded_async(live_queue_frames(input.rate));
        #[cfg(target_family = "wasm")]
        let mut web_input = Some(
            self.call_slot
                .take_web_input(input.owner)
                .ok_or_else(web_input_missing)?,
        );
        let host = self.host.clone();
        let controls = self.controls.clone();
        let processing = input.processing.clone();
        let rms = input.reporting.statistics.input_rms.clone();
        let rate = input.rate;
        let header_size = input.header_size;
        let open = move |reporter: StreamReporter| {
            let sink = KanalSink::new(sender.clone(), header_size, reporter.retired());
            let exit_reporter = reporter.clone();
            let builder = AudioInputBuilder::new()
                .device(device_id.clone())
                .live(&processing)
                .output_sample_rate(rate)
                .input_volume_shared(controls.get_input_volume())
                .rms_threshold_shared(controls.get_rms_threshold())
                .muted_shared(&controls.muted)
                .rms_shared(&rms)
                .on_error(move |error| reporter.device_error(&error))
                .on_exit(move |exit| exit_reporter.processor_exit(exit))
                .sink(sink);
            #[cfg(target_family = "wasm")]
            let builder = match web_input.take() {
                Some(input) => builder.web_audio_wrapper(input),
                None => builder,
            };
            builder.build(&host)
        };
        let stream = LiveStream::new(
            AudioStreamDirection::Input,
            self.thread.clone(),
            input.reporting.errors.clone(),
            input.reporting.end_call.clone(),
            staging,
            Box::new(open),
        );
        stream.open(self.microphone_open_limit).await?;
        Ok((stream, receiver))
    }

    pub(crate) async fn setup_output(
        &self,
        peer: PublicKey,
        remote_sample_rate: f64,
        statistics: &StatisticsCollectorState,
        end_call: Arc<Notify>,
        errors: UnboundedSender<AudioStreamError>,
    ) -> Result<OutputHelper<H::OutputStream>> {
        let selected = self.controls.output_device.lock().await;
        let output = Output {
            reporting: Reporting {
                errors,
                end_call,
                statistics: statistics.clone(),
            },
            volume: self.controls.output_volume_for_peer(peer)?,
            rate: remote_sample_rate as u32,
        };
        let stream = self.open_output(&output, selected.clone(), None).await?;
        let active = Active::new(output, stream);
        let mut outputs = self.routes.outputs.lock().unwrap();
        outputs.retain(|leg| leg.strong_count() > 0);
        outputs.push(Arc::downgrade(&active));
        Ok(OutputHelper(active))
    }

    pub(crate) async fn switch_output(&self, device: Option<String>) -> Result<()> {
        let mut selected = self.controls.output_device.lock().await;
        if *selected == device {
            return Ok(());
        }
        let outputs = {
            let mut outputs = self.routes.outputs.lock().unwrap();
            outputs.retain(|leg| leg.strong_count() > 0);
            if outputs.is_empty() {
                *selected = device;
                return Ok(());
            }
            outputs.clone()
        };
        let staging = Staging::new();
        let mut replacements = Vec::with_capacity(outputs.len());
        for current in outputs {
            let Some((config, closed)) = current
                .upgrade()
                .map(|s| (s.config.clone(), s.closed.clone()))
            else {
                continue;
            };
            let opening = self.open_output(&config, device.clone(), Some(staging.clone()));
            tokio::select! {
                biased;
                _ = closed.cancelled() => continue,
                result = opening => replacements.push((current, result?)),
            }
        }
        // Dropping a departed member's replacement retires its pending errors.
        let remaining: Vec<_> = replacements
            .into_iter()
            .filter_map(|(current, replacement)| Some((current.upgrade()?, replacement)))
            .collect();
        staging.commit()?;
        for (output, replacement) in remaining {
            _ = output.replace(replacement).close();
        }
        *selected = device;
        Ok(())
    }

    async fn open_output(
        &self,
        output: &Output,
        device_id: Option<String>,
        staging: Option<Staging>,
    ) -> Result<(
        LiveStream<AudioOutputHandle<H::OutputStream>>,
        kanal::Sender<Bytes>,
    )> {
        let (sender, receiver) = kanal::bounded(live_queue_frames(output.rate));
        let host = self.host.clone();
        let rate = output.rate;
        let volume = output.volume.clone();
        let deafened = self.controls.deafened.clone();
        let rms = output.reporting.statistics.output_rms.clone();
        let loss = output.reporting.statistics.loss.clone();
        let open = move |reporter: StreamReporter| {
            let exit_reporter = reporter.clone();
            AudioOutputBuilder::new()
                .source(KanalSource::new(receiver.clone(), reporter.retired()))
                .device(device_id.clone())
                .sample_rate(rate)
                .output_volume_shared(&volume)
                .deafened_shared(&deafened)
                .rms_shared(&rms)
                .loss_shared(&loss)
                .tagged()
                .on_error(move |error| reporter.device_error(&error))
                .on_exit(move |exit| exit_reporter.processor_exit(exit))
                .build(&host)
        };
        let stream = LiveStream::new(
            AudioStreamDirection::Output,
            self.thread.clone(),
            output.reporting.errors.clone(),
            output.reporting.end_call.clone(),
            staging,
            Box::new(open),
        );
        stream.open(ANSWER_LIMIT).await?;
        Ok((stream, sender))
    }
}
