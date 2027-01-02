#[cfg(target_os = "ios")]
use super::headset_watch::HeadsetWatch;
use super::{ANSWER_LIMIT, AudioDevices, device_failure};
use crate::engine::Result;
use crate::engine::error::AudioStreamDirection;
use crate::engine::media::devices::thread::DeviceThread;
use telepathy_audio::devices::AudioHost;

/// A change of the audio session counts as the microphone's, which a call opens next.
const SESSION_DEVICE: AudioStreamDirection = AudioStreamDirection::Input;

/// `AVAudioSessionCategoryOptionAllowBluetoothHFP`, without which a Bluetooth headset cannot
/// carry the call.
#[cfg(target_os = "ios")]
const ALLOW_BLUETOOTH_HFP: u64 = 0x4;

/// `AVAudioSessionCategoryOptionDefaultToSpeaker`, which plays through the speaker where iOS
/// would use the earpiece.
#[cfg(target_os = "ios")]
const DEFAULT_TO_SPEAKER: u64 = 0x8;

impl<H: AudioHost + Clone + Send + 'static> AudioDevices<H> {
    /// Activates the audio session for the streams of a call or room. Take it before they
    /// open, so a failed setup gives it back.
    pub(crate) async fn activate_session(&self) -> Result<AudioSession> {
        let thread = self.thread.clone();
        let activating = self.thread.run(SESSION_DEVICE, ANSWER_LIMIT, move || {
            #[cfg(target_os = "ios")]
            activate_audio_session();
            AudioSession {
                #[cfg(target_os = "ios")]
                _headset: use_earpiece_after_headset(thread.clone()),
                thread,
            }
        });
        activating.await.map_err(device_failure)
    }
}

/// The device's audio session, which is active until this is dropped. Only iOS has one.
/// It changes on the device thread, behind the streams that still open or close there.
pub(crate) struct AudioSession {
    thread: DeviceThread,
    #[cfg(target_os = "ios")]
    _headset: Option<HeadsetWatch>,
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
fn activate_audio_session() {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};

    let _session_change = telepathy_audio::devices::lock_session_change();
    set_category(ALLOW_BLUETOOTH_HFP | DEFAULT_TO_SPEAKER);
    unsafe {
        let av_audio_session: *mut AnyObject = msg_send![class!(AVAudioSession), sharedInstance];

        let mut error: *mut AnyObject = std::ptr::null_mut();
        let success: Bool = msg_send![av_audio_session, setActive: Bool::YES, error: &mut error];

        if success == Bool::NO {
            tracing::error!("Failed to activate AVAudioSession.");
        }
    }
}

/// Keeps what came through a headset from playing out loud once it disconnects.
#[cfg(target_os = "ios")]
fn use_earpiece_after_headset(thread: DeviceThread) -> Option<HeadsetWatch> {
    HeadsetWatch::start(move || {
        thread.queue(SESSION_DEVICE, || {
            tracing::info!("audio_headset_disconnected");
            let _session_change = telepathy_audio::devices::lock_session_change();
            set_category(ALLOW_BLUETOOTH_HFP);
        });
    })
}

/// Hold the session lock while this runs.
#[cfg(target_os = "ios")]
fn set_category(options: u64) {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    use objc2_foundation::ns_string;

    unsafe {
        let av_audio_session: *mut AnyObject = msg_send![class!(AVAudioSession), sharedInstance];

        let category = ns_string!("AVAudioSessionCategoryPlayAndRecord");
        let mode = ns_string!("AVAudioSessionModeDefault");
        let mut error: *mut AnyObject = std::ptr::null_mut();

        let success: Bool = msg_send![av_audio_session, setCategory: category,
            mode: mode,
            options: options,
            error: &mut error];

        if success == Bool::NO {
            tracing::error!("Failed to set AVAudioSession category.");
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
