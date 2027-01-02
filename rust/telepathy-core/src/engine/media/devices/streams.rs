use super::live_queue::{InputRoute, KanalSink, KanalSource, OutputRoute, live_queue_frames};
use super::stream_reporter::{Staging, StreamReporter, StreamRetirement};
use super::thread::DeviceStream;
#[cfg(target_family = "wasm")]
use super::web_input::web_input_missing;
use super::{ANSWER_LIMIT, AudioDevices, device_failure};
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

impl Reporting {
    fn reporter(
        &self,
        direction: AudioStreamDirection,
        staging: Option<Staging>,
    ) -> StreamReporter {
        StreamReporter::new(
            direction,
            self.errors.clone(),
            self.end_call.clone(),
            staging,
        )
    }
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

struct Stream<S: Send + 'static> {
    // Retire the callbacks before the driver closes the stream.
    retirement: StreamRetirement,
    _stream: DeviceStream<S>,
}

/// Only the call or room leg owns this. A switch holds a weak reference across
/// the driver wait, so a hang-up can still release everything immediately.
pub(super) struct Active<C, S: Send + 'static, Q> {
    config: C,
    stream: Mutex<Stream<S>>,
    route: watch::Sender<Q>,
    closed: CancellationToken,
}

impl<C, S: Send + 'static, Q> Active<C, S, Q> {
    fn new(config: C, (stream, queue): (Stream<S>, Q)) -> Arc<Self> {
        Arc::new(Self {
            config,
            stream: Mutex::new(stream),
            route: watch::Sender::new(queue),
            closed: CancellationToken::new(),
        })
    }

    fn replace(&self, (stream, queue): (Stream<S>, Q)) -> Q {
        let mut current = self.stream.lock().unwrap();
        current.retirement.retire();
        let old = self.route.send_replace(queue);
        *current = stream;
        old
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
        Stream<AudioInputHandle<H::InputStream>>,
        kanal::AsyncReceiver<Bytes>,
    )> {
        let audio = &self.controls;
        let (sender, receiver) = kanal::bounded_async(live_queue_frames(input.rate));
        let device = AudioStreamDirection::Input;
        let reporter = input.reporting.reporter(device, staging);
        let exit_reporter = reporter.clone();
        let retirement = reporter.retirement();

        let builder = AudioInputBuilder::new()
            .device(device_id)
            .live(&input.processing)
            .output_sample_rate(input.rate)
            .input_volume_shared(audio.get_input_volume())
            .rms_threshold_shared(audio.get_rms_threshold())
            .muted_shared(&audio.muted)
            .rms_shared(&input.reporting.statistics.input_rms)
            .on_error(move |error| reporter.device_error(&error))
            .on_exit(move |exit| exit_reporter.processor_exit(exit))
            .sink(KanalSink::new(sender, input.header_size));

        #[cfg(target_family = "wasm")]
        let builder = builder.web_audio_wrapper(
            self.call_slot
                .take_web_input(input.owner)
                .ok_or_else(web_input_missing)?,
        );

        let (host, thread) = (self.host.clone(), self.thread.clone());
        let opening = self
            .thread
            .run(device, self.microphone_open_limit, move || {
                let handle = builder.build(&host)?;
                Ok::<_, telepathy_audio::Error>(DeviceStream::new(handle, device, thread))
            });
        let stream = opening.await.map_err(device_failure)??;
        Ok((
            Stream {
                retirement,
                _stream: stream,
            },
            receiver,
        ))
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
        Stream<AudioOutputHandle<H::OutputStream>>,
        kanal::Sender<Bytes>,
    )> {
        let (sender, receiver) = kanal::bounded(live_queue_frames(output.rate));
        let device = AudioStreamDirection::Output;
        let reporter = output.reporting.reporter(device, staging);
        let exit_reporter = reporter.clone();
        let retirement = reporter.retirement();
        let builder = AudioOutputBuilder::new()
            .source(KanalSource::new(receiver))
            .device(device_id)
            .sample_rate(output.rate)
            .output_volume_shared(&output.volume)
            .deafened_shared(&self.controls.deafened)
            .rms_shared(&output.reporting.statistics.output_rms)
            .loss_shared(&output.reporting.statistics.loss)
            .tagged()
            .on_error(move |error| reporter.device_error(&error))
            .on_exit(move |exit| exit_reporter.processor_exit(exit));

        let (host, thread) = (self.host.clone(), self.thread.clone());
        let opening = self.thread.run(device, ANSWER_LIMIT, move || {
            let handle = builder.build(&host)?;
            Ok::<_, telepathy_audio::Error>(DeviceStream::new(handle, device, thread))
        });
        let stream = opening.await.map_err(device_failure)??;
        Ok((
            Stream {
                retirement,
                _stream: stream,
            },
            sender,
        ))
    }
}
