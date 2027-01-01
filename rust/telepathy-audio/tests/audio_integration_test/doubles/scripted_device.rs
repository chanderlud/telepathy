//! A cpal device for tests. It has no thread of its own: the test runs the stream
//! callbacks, so it decides when the device plays, captures or fails.

use cpal::platform::CustomHost;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    Data, DeviceDescription, DeviceDescriptionBuilder, DeviceId, Error, ErrorKind, FrameCount,
    InputCallbackInfo, InputStreamTimestamp, OutputCallbackInfo, OutputStreamTimestamp,
    SampleFormat, SizedSample, StreamConfig, StreamInstant, SupportedBufferSize,
    SupportedStreamConfig, SupportedStreamConfigRange,
};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type OutputCallback = Box<dyn FnMut(&mut Data, &OutputCallbackInfo) + Send>;
type InputCallback = Box<dyn FnMut(&Data, &InputCallbackInfo) + Send>;
type ErrorCallback = Box<dyn FnMut(Error) + Send>;

enum OpenStream {
    Output(OutputCallback, ErrorCallback),
    Input(InputCallback, ErrorCallback),
}

/// The call that a device refuses, as if another app used it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    /// Listing the devices, once it has worked this many times.
    List(usize),
    ReadConfig,
    Build,
    Start,
    /// The backend panics while it builds a stream.
    Crash,
}

struct DeviceState {
    config: SupportedStreamConfig,
    failure: Mutex<Option<Failure>>,
    stream: Mutex<Option<OpenStream>>,
}

/// The only device of its host, used for both directions. It has at most one
/// open stream.
#[derive(Clone)]
pub(crate) struct ScriptedDevice(Arc<DeviceState>);

impl ScriptedDevice {
    pub(crate) fn new(channels: u16, sample_rate: u32, sample_format: SampleFormat) -> Self {
        Self(Arc::new(DeviceState {
            config: SupportedStreamConfig::new(
                channels,
                sample_rate,
                SupportedBufferSize::Unknown,
                sample_format,
            ),
            failure: Mutex::new(None),
            stream: Mutex::new(None),
        }))
    }

    pub(crate) fn host(&self) -> Arc<cpal::Host> {
        self.host_with_default(true)
    }

    /// A host that only offers the device by its ID.
    pub(crate) fn host_without_default(&self) -> Arc<cpal::Host> {
        self.host_with_default(false)
    }

    fn host_with_default(&self, is_default: bool) -> Arc<cpal::Host> {
        let host = ScriptedHost {
            device: self.clone(),
            is_default,
        };
        Arc::new(CustomHost::from_host(host).into())
    }

    /// The device works again after `None`.
    pub(crate) fn set_failure(&self, failure: Option<Failure>) {
        *self.0.failure.lock().unwrap() = failure;
    }

    fn check(&self, call: Failure) -> Result<(), Error> {
        if *self.0.failure.lock().unwrap() == Some(call) {
            return Err(Error::with_message(
                ErrorKind::DeviceBusy,
                "used by another app",
            ));
        }
        Ok(())
    }

    /// False once the stream was dropped, or before one was opened.
    pub(crate) fn is_open(&self) -> bool {
        self.0.stream.lock().unwrap().is_some()
    }

    /// Asks the open output stream for `frames` frames.
    pub(crate) fn play<T: SizedSample>(&self, frames: usize) -> Vec<T> {
        let mut samples = vec![T::EQUILIBRIUM; frames * self.0.config.channels() as usize];
        let instant = StreamInstant::new(0, 0);
        let info = OutputCallbackInfo::new(OutputStreamTimestamp {
            callback: instant,
            playback: instant,
        });
        // SAFETY: the pointer, length and format all describe `samples`, which
        // outlives `data`.
        let mut data =
            unsafe { Data::from_parts(samples.as_mut_ptr().cast(), samples.len(), T::FORMAT) };
        match self.0.stream.lock().unwrap().as_mut() {
            Some(OpenStream::Output(callback, _)) => callback(&mut data, &info),
            _ => panic!("no output stream is open"),
        }
        samples
    }

    /// Hands captured interleaved samples to the open input stream.
    pub(crate) fn capture<T: SizedSample>(&self, samples: &mut [T]) {
        let instant = StreamInstant::new(0, 0);
        let info = InputCallbackInfo::new(InputStreamTimestamp {
            callback: instant,
            capture: instant,
        });
        // SAFETY: the pointer, length and format all describe `samples`, which
        // outlives `data`.
        let data =
            unsafe { Data::from_parts(samples.as_mut_ptr().cast(), samples.len(), T::FORMAT) };
        match self.0.stream.lock().unwrap().as_mut() {
            Some(OpenStream::Input(callback, _)) => callback(&data, &info),
            _ => panic!("no input stream is open"),
        }
    }

    pub(crate) fn report(&self, kind: ErrorKind) {
        match self.0.stream.lock().unwrap().as_mut() {
            Some(OpenStream::Output(_, callback) | OpenStream::Input(_, callback)) => {
                callback(kind.into())
            }
            None => panic!("no stream is open"),
        }
    }

    fn open(&self, stream: OpenStream) -> Result<ScriptedStream, Error> {
        self.check(Failure::Build)?;
        assert!(self.check(Failure::Crash).is_ok(), "the backend crashes");
        *self.0.stream.lock().unwrap() = Some(stream);
        Ok(ScriptedStream(self.clone()))
    }
}

impl PartialEq for ScriptedDevice {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ScriptedDevice {}

impl Hash for ScriptedDevice {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

impl fmt::Debug for ScriptedDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ScriptedDevice")
    }
}

impl fmt::Display for ScriptedDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Scripted device")
    }
}

impl DeviceTrait for ScriptedDevice {
    type SupportedInputConfigs = std::iter::Once<SupportedStreamConfigRange>;
    type SupportedOutputConfigs = std::iter::Once<SupportedStreamConfigRange>;
    type Stream = ScriptedStream;

    fn description(&self) -> Result<DeviceDescription, Error> {
        Ok(DeviceDescriptionBuilder::new("Scripted device").build())
    }

    fn id(&self) -> Result<DeviceId, Error> {
        Ok(DeviceId::new(cpal::HostId::Custom, "scripted"))
    }

    fn supported_input_configs(&self) -> Result<Self::SupportedInputConfigs, Error> {
        let config = self.0.config;
        Ok(std::iter::once(SupportedStreamConfigRange::new(
            config.channels(),
            config.sample_rate(),
            config.sample_rate(),
            *config.buffer_size(),
            config.sample_format(),
        )))
    }

    fn supported_output_configs(&self) -> Result<Self::SupportedOutputConfigs, Error> {
        self.supported_input_configs()
    }

    fn default_input_config(&self) -> Result<SupportedStreamConfig, Error> {
        self.check(Failure::ReadConfig)?;
        Ok(self.0.config)
    }

    fn default_output_config(&self) -> Result<SupportedStreamConfig, Error> {
        self.default_input_config()
    }

    fn build_input_stream_raw<D, E>(
        &self,
        _: StreamConfig,
        _: SampleFormat,
        data_callback: D,
        error_callback: E,
        _: Option<Duration>,
    ) -> Result<Self::Stream, Error>
    where
        D: FnMut(&Data, &InputCallbackInfo) + Send + 'static,
        E: FnMut(Error) + Send + 'static,
    {
        self.open(OpenStream::Input(
            Box::new(data_callback),
            Box::new(error_callback),
        ))
    }

    fn build_output_stream_raw<D, E>(
        &self,
        _: StreamConfig,
        _: SampleFormat,
        data_callback: D,
        error_callback: E,
        _: Option<Duration>,
    ) -> Result<Self::Stream, Error>
    where
        D: FnMut(&mut Data, &OutputCallbackInfo) + Send + 'static,
        E: FnMut(Error) + Send + 'static,
    {
        self.open(OpenStream::Output(
            Box::new(data_callback),
            Box::new(error_callback),
        ))
    }
}

pub(crate) struct ScriptedStream(ScriptedDevice);

impl StreamTrait for ScriptedStream {
    fn play(&self) -> Result<(), Error> {
        self.0.check(Failure::Start)
    }

    fn pause(&self) -> Result<(), Error> {
        Ok(())
    }

    fn now(&self) -> StreamInstant {
        StreamInstant::new(0, 0)
    }

    fn buffer_size(&self) -> Result<FrameCount, Error> {
        Err(ErrorKind::UnsupportedOperation.into())
    }
}

impl Drop for ScriptedStream {
    fn drop(&mut self) {
        let stream = self.0.0.stream.lock().unwrap().take();
        drop(stream);
    }
}

struct ScriptedHost {
    device: ScriptedDevice,
    is_default: bool,
}

impl HostTrait for ScriptedHost {
    type Device = ScriptedDevice;
    type Devices = std::iter::Once<ScriptedDevice>;

    fn is_available() -> bool {
        true
    }

    fn devices(&self) -> Result<Self::Devices, Error> {
        self.device.check(Failure::List(0))?;
        if let Some(Failure::List(left)) = &mut *self.device.0.failure.lock().unwrap() {
            *left -= 1;
        }
        Ok(std::iter::once(self.device.clone()))
    }

    fn default_input_device(&self) -> Option<Self::Device> {
        self.is_default.then(|| self.device.clone())
    }

    fn default_output_device(&self) -> Option<Self::Device> {
        self.is_default.then(|| self.device.clone())
    }
}
