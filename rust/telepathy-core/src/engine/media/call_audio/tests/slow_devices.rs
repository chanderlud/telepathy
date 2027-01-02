use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{
    AudioDeviceList, AudioHost, DeviceError, MockAudioInput, MockAudioOutput,
};
use telepathy_audio::io::StreamErrorCallback;
use telepathy_audio::processor::{AudioInput, AudioOutput};

/// A call into the driver that returns when the test lets it.
#[derive(Clone, Default)]
pub(super) struct Gate(Arc<(Mutex<(bool, usize)>, Condvar)>);

impl Gate {
    pub(super) fn hold(&self) {
        self.0.0.lock().unwrap().0 = true;
    }

    pub(super) fn release(&self) {
        self.0.0.lock().unwrap().0 = false;
        self.0.1.notify_all();
    }

    /// The driver's side. Counts the calls that came here.
    pub(super) fn pass(&self) {
        let (state, changed) = &*self.0;
        let mut state = state.lock().unwrap();
        state.1 += 1;
        while state.0 {
            state = changed.wait(state).unwrap();
        }
    }

    pub(super) fn entered(&self) -> bool {
        self.0.0.lock().unwrap().1 > 0
    }
}

/// Devices that answer when the test lets them, and know which of their streams are
/// open.
#[derive(Clone, Default)]
pub(super) struct SlowDevices {
    pub(super) query: Gate,
    pub(super) microphone: Gate,
    pub(super) speaker: Gate,
    pub(super) speaker_is_missing: Arc<AtomicBool>,
    pub(super) invalidate_on_open: Arc<AtomicBool>,
    pub(super) fail_next_speaker: Arc<AtomicBool>,
    pub(super) opened: Arc<AtomicUsize>,
    pub(super) open: Arc<AtomicUsize>,
    /// The thread that closed each stream.
    pub(super) closed_on: Arc<Mutex<Vec<Option<String>>>>,
    /// The error callbacks of the microphones, the oldest first.
    pub(super) microphone_errors: Arc<Mutex<Vec<StreamErrorCallback>>>,
    /// The error callbacks of the speakers, the oldest first.
    pub(super) speaker_errors: Arc<Mutex<Vec<StreamErrorCallback>>>,
}

impl SlowDevices {
    pub(super) fn stream(&self) -> OpenStream {
        self.opened.fetch_add(1, Relaxed);
        self.open.fetch_add(1, Relaxed);
        OpenStream(self.clone())
    }

    /// Waits, off the clock of the test, until `opened` streams were opened and all
    /// but `open` are closed again.
    pub(super) fn settles_at(&self, opened: usize, open: usize) {
        let patience = std::time::Instant::now() + Duration::from_secs(5);
        let counts = || (self.opened.load(Relaxed), self.open.load(Relaxed));
        while counts() != (opened, open) {
            assert!(
                std::time::Instant::now() < patience,
                "streams: {:?}",
                counts()
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl AudioHost for SlowDevices {
    type InputStream = OpenStream;
    type OutputStream = OpenStream;

    fn list_all_devices(&self) -> std::result::Result<AudioDeviceList, DeviceError> {
        Err(DeviceError::NoOutputDevice)
    }

    fn input_sample_rate(&self, _: Option<&str>) -> std::result::Result<u32, DeviceError> {
        self.query.pass();
        Ok(48_000)
    }

    fn open_input(
        &self,
        _: Option<&str>,
        on_error: Option<StreamErrorCallback>,
    ) -> std::result::Result<(impl AudioInput + Send + 'static, u32, OpenStream), DeviceError> {
        self.microphone.pass();
        self.microphone_errors.lock().unwrap().extend(on_error);
        Ok((MockAudioInput::default(), 48_000, self.stream()))
    }

    fn open_output(
        &self,
        _: Option<&str>,
        on_error: Option<StreamErrorCallback>,
    ) -> std::result::Result<(impl AudioOutput + Send + 'static, u32, OpenStream), DeviceError>
    {
        self.speaker.pass();
        if self.speaker_is_missing.load(Relaxed) {
            return Err(DeviceError::NoOutputDevice);
        }
        let mut on_error = on_error;
        let fail = self.fail_next_speaker.swap(false, Relaxed);
        if fail || self.invalidate_on_open.load(Relaxed) {
            on_error.as_mut().unwrap()(telepathy_audio::CpalError::with_message(
                telepathy_audio::CpalErrorKind::StreamInvalidated,
                "speaker disconnected",
            ));
        }
        self.speaker_errors.lock().unwrap().extend(on_error);
        if fail {
            return Err(DeviceError::NoOutputDevice);
        }
        Ok((MockAudioOutput, 48_000, self.stream()))
    }
}

pub(super) struct OpenStream(SlowDevices);

impl Drop for OpenStream {
    fn drop(&mut self) {
        let thread = std::thread::current().name().map(str::to_string);
        self.0.closed_on.lock().unwrap().push(thread);
        self.0.open.fetch_sub(1, Relaxed);
    }
}
