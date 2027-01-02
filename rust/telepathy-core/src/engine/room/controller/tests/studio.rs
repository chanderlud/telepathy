use std::sync::atomic::Ordering::Relaxed;
use telepathy_audio::devices::AudioHost;

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize},
};
use telepathy_audio::devices::{AudioDeviceList, DeviceError, MockAudioInput, MockAudioOutput};
use telepathy_audio::io::StreamErrorCallback;
use telepathy_audio::processor::{AudioInput, AudioOutput};
use telepathy_audio::{CpalError, CpalErrorKind};

/// Devices whose failures the test decides.
#[derive(Clone, Default)]
pub(in crate::engine::room) struct Studio {
    pub(super) microphone_panics: Arc<AtomicBool>,
    pub(in crate::engine::room) microphones_opened: Arc<AtomicUsize>,
    pub(in crate::engine::room) microphones_in_use: Arc<AtomicUsize>,
    pub(super) unplug_on_open: Arc<Mutex<Option<usize>>>,
    pub(super) speaker_missing: Arc<AtomicBool>,
    pub(super) speaker_panics: Arc<AtomicBool>,
    /// The error callbacks of all speakers, the oldest first.
    pub(super) speakers: Arc<Mutex<Vec<StreamErrorCallback>>>,
    pub(super) speakers_in_use: Arc<AtomicUsize>,
}

impl Studio {
    /// How many speakers were opened, and how many of them are open.
    pub(super) fn speakers_open(&self) -> (usize, usize) {
        let opened = self.speakers.lock().unwrap().len();
        (opened, self.speakers_in_use.load(Relaxed))
    }

    pub(super) fn unplug_speaker(&self, index: usize) {
        let error = CpalError::with_message(CpalErrorKind::DeviceNotAvailable, "unplugged");
        self.speakers.lock().unwrap()[index](error);
    }
}

impl AudioHost for Studio {
    type InputStream = InUse;
    type OutputStream = InUse;

    fn list_all_devices(&self) -> std::result::Result<AudioDeviceList, DeviceError> {
        Err(DeviceError::NoOutputDevice)
    }

    fn input_sample_rate(&self, _: Option<&str>) -> std::result::Result<u32, DeviceError> {
        Ok(48_000)
    }

    fn open_input(
        &self,
        _: Option<&str>,
        _: Option<StreamErrorCallback>,
    ) -> std::result::Result<(impl AudioInput + Send + 'static, u32, InUse), DeviceError> {
        assert!(!self.microphone_panics.load(Relaxed), "the driver failed");
        self.microphones_opened.fetch_add(1, Relaxed);
        let stream = InUse::new(&self.microphones_in_use);
        Ok((MockAudioInput::default(), 48_000, stream))
    }

    fn open_output(
        &self,
        _: Option<&str>,
        on_error: Option<StreamErrorCallback>,
    ) -> std::result::Result<(impl AudioOutput + Send + 'static, u32, InUse), DeviceError> {
        assert!(!self.speaker_panics.load(Relaxed), "the driver failed");
        if self.speaker_missing.load(Relaxed) {
            return Err(DeviceError::NoOutputDevice);
        }
        let index = {
            let mut speakers = self.speakers.lock().unwrap();
            let index = speakers.len();
            speakers.extend(on_error);
            index
        };
        if *self.unplug_on_open.lock().unwrap() == Some(index) {
            self.unplug_speaker(index);
        }
        let stream = InUse::new(&self.speakers_in_use);
        Ok((MockAudioOutput, 48_000, stream))
    }
}

/// Counts the open streams of one kind.
pub(in crate::engine::room) struct InUse(Arc<AtomicUsize>);

impl InUse {
    fn new(streams: &Arc<AtomicUsize>) -> Self {
        streams.fetch_add(1, Relaxed);
        Self(Arc::clone(streams))
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Relaxed);
    }
}
