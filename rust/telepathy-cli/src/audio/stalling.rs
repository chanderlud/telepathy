use crate::frontend::{StallKind, Stalls};
use telepathy_audio::devices::{AudioDeviceList, AudioHost, DeviceError};
#[cfg(not(target_family = "wasm"))]
use telepathy_audio::internal::traits::AudioInput;
use telepathy_audio::internal::traits::AudioOutput;
use telepathy_audio::io::StreamErrorCallback;

#[derive(Clone)]
pub struct StallingAudioHost<H> {
    inner: H,
    stalls: Stalls,
}

impl<H> StallingAudioHost<H> {
    pub fn new(inner: H, stalls: Stalls) -> Self {
        Self { inner, stalls }
    }
}

impl<H: AudioHost> AudioHost for StallingAudioHost<H> {
    type InputStream = H::InputStream;
    type OutputStream = H::OutputStream;

    fn list_all_devices(&self) -> Result<AudioDeviceList, DeviceError> {
        self.inner.list_all_devices()
    }

    fn input_sample_rate(&self, device_id: Option<&str>) -> Result<u32, DeviceError> {
        self.stalls.hold_blocking(StallKind::AudioInputSampleRate);
        self.inner.input_sample_rate(device_id)
    }

    #[cfg(not(target_family = "wasm"))]
    fn open_input(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioInput + Send + 'static, u32, Self::InputStream), DeviceError> {
        self.stalls.hold_blocking(StallKind::AudioInputOpen);
        self.inner.open_input(device_id, error_callback)
    }

    fn open_output(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioOutput + Send + 'static, u32, Self::OutputStream), DeviceError> {
        self.inner.open_output(device_id, error_callback)
    }
}

#[cfg(test)]
mod tests {
    use super::StallingAudioHost;
    use crate::frontend::Stalls;
    use telepathy_audio::devices::{AudioHost, MockAudioHost, MockAudioInput, MockAudioOutput};
    use tokio::sync::mpsc::unbounded_channel;

    #[test]
    fn stalling_host_passes_on_what_the_host_it_wraps_reports() {
        let (event_tx, mut events) = unbounded_channel();
        let host = StallingAudioHost::new(
            MockAudioHost::new(MockAudioInput::default(), 44_100, MockAudioOutput, 96_000),
            Stalls::new(event_tx),
        );

        assert_eq!(host.input_sample_rate(None).expect("a rate"), 44_100);
        let (_, input_rate, ()) = host.open_input(None, None).expect("an input");
        assert_eq!(input_rate, 44_100);
        let (_, output_rate, ()) = host.open_output(None, None).expect("an output");
        assert_eq!(output_rate, 96_000);
        let devices = host.list_all_devices().expect("devices");
        assert_eq!(
            (devices.input_devices.len(), devices.output_devices.len()),
            (1, 1)
        );
        assert!(events.try_recv().is_err(), "nothing parks without a stall");
    }
}
