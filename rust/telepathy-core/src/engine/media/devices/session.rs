use super::{ANSWER_LIMIT, AudioDevices, device_failure};
use crate::engine::Result;
use crate::engine::error::AudioStreamDirection;
use crate::engine::media::devices::thread::DeviceThread;
use telepathy_audio::devices::AudioHost;

/// A change of the audio session counts as the microphone's, which a call opens next.
const SESSION_DEVICE: AudioStreamDirection = AudioStreamDirection::Input;

impl<H: AudioHost + Clone + Send + 'static> AudioDevices<H> {
    /// Activates the audio session for the streams of a call or room. Take it before they
    /// open, so a failed setup gives it back.
    pub(crate) async fn activate_session(&self) -> Result<AudioSession> {
        let thread = self.thread.clone();
        let activating = self.thread.run(SESSION_DEVICE, ANSWER_LIMIT, move || {
            #[cfg(target_os = "ios")]
            configure_audio_session();
            AudioSession { thread }
        });
        activating.await.map_err(device_failure)
    }
}

/// The device's audio session, which is active until this is dropped. Only iOS has one.
/// It changes on the device thread, behind the streams that still open or close there.
pub(crate) struct AudioSession {
    thread: DeviceThread,
}

impl Drop for AudioSession {
    fn drop(&mut self) {
        self.thread.post(SESSION_DEVICE, || {
            #[cfg(target_os = "ios")]
            deactivate_audio_session();
        });
    }
}

#[cfg(target_os = "ios")]
fn configure_audio_session() {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    use objc2_foundation::ns_string;

    /// `AVAudioSessionCategoryOptionAllowBluetoothHFP`, without which a Bluetooth
    /// headset cannot carry the call.
    const ALLOW_BLUETOOTH_HFP: u64 = 0x4;
    /// `AVAudioSessionCategoryOptionDefaultToSpeaker`, which plays through the speaker
    /// where iOS would use the earpiece.
    const DEFAULT_TO_SPEAKER: u64 = 0x8;

    let _session_change = telepathy_audio::devices::lock_session_change();
    unsafe {
        let av_audio_session: *mut AnyObject = msg_send![class!(AVAudioSession), sharedInstance];

        let category = ns_string!("AVAudioSessionCategoryPlayAndRecord");
        let mode = ns_string!("AVAudioSessionModeDefault");
        let mut error: *mut AnyObject = std::ptr::null_mut();

        let success: Bool = msg_send![av_audio_session, setCategory: category,
            mode: mode,
            options: ALLOW_BLUETOOTH_HFP | DEFAULT_TO_SPEAKER,
            error: &mut error];

        if success == Bool::NO {
            tracing::error!("Failed to set AVAudioSession category.");
        }

        let success: Bool = msg_send![av_audio_session, setActive: Bool::YES, error: &mut error];

        if success == Bool::NO {
            tracing::error!("Failed to activate AVAudioSession.");
        }
    }
}

#[cfg(target_os = "ios")]
fn deactivate_audio_session() {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};

    let _session_change = telepathy_audio::devices::lock_session_change();
    unsafe {
        let av_audio_session: *mut AnyObject = msg_send![class!(AVAudioSession), sharedInstance];

        let mut error: *mut AnyObject = std::ptr::null_mut();
        let success: Bool = msg_send![av_audio_session, setActive: Bool::NO, error: &mut error];

        if success == Bool::NO {
            tracing::error!("Failed to deactivate AVAudioSession.");
        }
    }
}
