mod reopened_streams;
mod slow_devices;

use super::*;
use crate::engine::call::slot::CallSlot;
use crate::engine::error::CallEndMessage;
use crate::engine::media::AudioControls;
use crate::engine::media::devices::thread::Limit;
use crate::engine::session::messages::GoodbyeReason;
use crate::engine::tests::iroh_pair;
use crate::engine::video::VideoSessions;
use crate::overlay::CONNECTED;
use crate::types::CodecConfig;
use futures_util::FutureExt;
use slow_devices::{Gate, SlowDevices};
use std::pin::{Pin, pin};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_audio::sea::codec::file::SeaFileHeader;
use telepathy_audio::sea::decoder::SeaDecoder;
use telepathy_audio::{CpalError, CpalErrorKind, FRAME_SIZE};
use tokio::time::timeout;

const TWELVE_SECONDS: Duration = Duration::from_secs(12);

/// The limit where the system opens the microphone without asking the user.
const UNTIL_IT_OPENS: Limit = Limit::Return(TWELVE_SECONDS);

/// The limit where the system asks the user while the microphone opens.
const UNTIL_IT_STARTS: Limit = Limit::Start(TWELVE_SECONDS);

/// A call that is about to open its devices.
struct Opening {
    host: SlowDevices,
    devices: AudioDevices<SlowDevices>,
    call_state: EarlyCallState,
    end_call: Arc<Notify>,
}

impl Opening {
    async fn new() -> Self {
        let host = SlowDevices::default();
        let controls = Arc::new(AudioControls::new(&CodecConfig::new(false, false, 5.0)));
        let devices = AudioDevices::new(host.clone(), controls, &CallSlot::default());
        let capture = devices.plan_call_capture(None).await.unwrap();
        let peer = iroh::SecretKey::generate().public();
        let mut call_state = EarlyCallState::new(peer, Arc::clone(&capture));
        call_state.remote_configuration = capture.header().clone();
        Self {
            host,
            devices,
            call_state,
            end_call: Arc::default(),
        }
    }

    async fn start(&self) -> Result<CallAudio<SlowDevices>> {
        let events = FrontendEvents::new(Arc::new(|_| Box::pin(async { Ok(()) })));
        self.devices
            .start_call_audio(CallId(1), &self.call_state, None, &self.end_call, events)
            .await
    }

    /// Polls `starting` until the driver has the call that `gate` holds up.
    async fn reaches<T>(&self, starting: &mut Pin<&mut impl Future<Output = T>>, gate: &Gate) {
        while !gate.entered() {
            assert!(futures_util::poll!(starting.as_mut()).is_pending());
            tokio::task::yield_now().await;
        }
    }
}

fn on_the_device_thread(streams: usize) -> Vec<Option<String>> {
    vec![Some("audio-devices".to_string()); streams]
}

/// Times the setup from the moment the driver has the call, with the clock stopped.
async fn a_device_that_does_not_open_ends_the_setup(
    gate: impl Fn(&SlowDevices) -> &Gate,
) -> (Opening, Error) {
    let mut opening = Opening::new().await;
    opening.devices.microphone_open_limit = UNTIL_IT_OPENS;
    gate(&opening.host).hold();
    let error = {
        let mut starting = pin!(opening.start());
        opening.reaches(&mut starting, gate(&opening.host)).await;
        tokio::time::pause();
        let waited = timeout(Duration::from_secs(11), &mut starting).await;
        assert!(waited.is_err(), "the setup gave up early");
        let ended = timeout(Duration::from_secs(1), starting).await;
        ended.expect("the setup waits for the driver").err()
    };
    (opening, error.expect("the device opened"))
}

/// The driver still hangs in the open of a call that is over. The next call waits
/// behind it for as long as it would for its own device, and after that it is refused
/// at once.
async fn the_next_call_behind_a_device_that_hangs(
    gate: impl Fn(&SlowDevices) -> &Gate,
) -> (Opening, Error) {
    let opening = Opening::new().await;
    gate(&opening.host).hold();
    {
        let mut starting = pin!(opening.start());
        opening.reaches(&mut starting, gate(&opening.host)).await;
        tokio::time::pause();
    }

    tokio::time::advance(Duration::from_secs(11)).await;
    assert!(opening.start().now_or_never().is_none());
    tokio::time::advance(Duration::from_secs(1)).await;
    let refused = opening.start().now_or_never().expect("the call waits");

    let error = refused.err().expect("the device opened");
    (opening, error)
}

fn direct_session() -> Arc<SessionState> {
    Arc::new(SessionState::new(VideoSessions::new(
        String::new(),
        unbounded_channel().0,
    )))
}

/// The next call reuses the overlay and the sequence number, so nothing of this one may
/// still run once it has stopped.
#[tokio::test]
async fn a_stopped_call_has_no_worker_left() {
    let (_client, _server, connection, peer) = iroh_pair().await;
    let controls = Arc::new(AudioControls::new(&CodecConfig::new(true, true, 5.0)));
    let host = MockAudioHost::<MockAudioInput, MockAudioOutput>::default();
    let devices = AudioDevices::new(host, Arc::clone(&controls), &CallSlot::default());
    let capture = devices.plan_call_capture(None).await.unwrap();
    let mut call_state = EarlyCallState::new(peer.remote_id(), Arc::clone(&capture));
    call_state.remote_configuration = capture.header().clone();
    let mut audio = devices
        .start_call_audio(
            CallId(1),
            &call_state,
            Some(&direct_session()),
            &Arc::default(),
            FrontendEvents::new(Arc::new(|_| Box::pin(async { Ok(()) }))),
        )
        .await
        .unwrap();
    audio.connect(&connection);
    peer.read_datagram().await.expect("the call sends audio");
    assert!(CONNECTED.load(Relaxed));

    audio.stop().await.unwrap();

    assert!(!CONNECTED.load(Relaxed), "the statistics still run");
    let sequence_holders = Arc::strong_count(&controls.audio_sequence);
    assert_eq!(sequence_holders, 1, "the uplink still runs");
}

/// The peer decodes both bitrate modes alike, so only the first byte of a SEA chunk
/// shows which one the user got.
#[tokio::test]
async fn the_peer_hears_the_microphone_in_the_selected_encoding() {
    for (codec, chunk_type) in [
        (CodecConfig::new(false, true, 5.0), None),
        (CodecConfig::new(true, false, 5.0), Some(1)),
        (CodecConfig::new(true, true, 5.0), Some(2)),
    ] {
        let (_client, _server, connection, peer) = iroh_pair().await;
        let host = MockAudioHost::<MockAudioInput, MockAudioOutput>::default();
        let controls = Arc::new(AudioControls::new(&codec));
        let devices = AudioDevices::new(host, controls, &CallSlot::default());
        let capture = devices.plan_call_capture(None).await.unwrap();
        let mut call_state = EarlyCallState::new(peer.remote_id(), Arc::clone(&capture));
        call_state.remote_configuration = capture.header().clone();
        let mut audio = devices
            .start_call_audio(
                CallId(1),
                &call_state,
                Some(&direct_session()),
                &Arc::default(),
                FrontendEvents::new(Arc::new(|_| Box::pin(async { Ok(()) }))),
            )
            .await
            .unwrap();
        audio.connect(&connection);

        let packet = tokio::time::timeout(Duration::from_secs(10), peer.read_datagram())
            .await
            .expect("the call sends audio")
            .unwrap();
        audio.stop().await.unwrap();

        assert_eq!(packet[4], u8::from(chunk_type.is_some()));
        let frame = &packet[5..];
        let samples = if let Some(chunk_type) = chunk_type {
            assert_eq!(frame[0], chunk_type, "{codec:?}");
            let mut decoder = SeaDecoder::new(SeaFileHeader {
                version: 1,
                channels: 1,
                chunk_size: frame.len() as u16,
                frames_per_chunk: FRAME_SIZE as u16,
                sample_rate: 48_000,
            })
            .unwrap();
            let mut samples = [0; FRAME_SIZE];
            decoder.decode_frame(frame, &mut samples).unwrap();
            samples.to_vec()
        } else {
            assert_eq!(frame.len(), 2 * FRAME_SIZE);
            let samples = frame.as_chunks::<2>().0.iter();
            samples.map(|sample| i16::from_le_bytes(*sample)).collect()
        };
        // The test microphone repeats a ramp from -0.25 to 0.25.
        let peak = samples.iter().max().unwrap();
        assert!((7_000..9_500).contains(peak), "{codec:?}: {peak}");
    }
}

#[tokio::test]
async fn a_microphone_that_does_not_open_ends_the_setup_after_twelve_seconds() {
    let (opening, error) =
        a_device_that_does_not_open_ends_the_setup(|host| &host.microphone).await;

    let message = CallEndMessage::from_error(&error).into_string();
    assert_eq!(message, "The microphone did not respond");
    assert_eq!(error.to_string(), message);
    assert_eq!(GoodbyeReason::from(&error), GoodbyeReason::AudioDeviceError);
    assert_eq!(opening.host.opened.load(Relaxed), 0);
    opening.host.microphone.release();
    opening.host.settles_at(1, 0);
}

#[tokio::test]
async fn a_microphone_that_asks_the_user_while_it_opens_is_waited_for() {
    let mut opening = Opening::new().await;
    opening.devices.microphone_open_limit = UNTIL_IT_STARTS;
    opening.host.microphone.hold();
    let mut starting = pin!(opening.start());
    opening
        .reaches(&mut starting, &opening.host.microphone)
        .await;
    tokio::time::pause();

    let waited = timeout(Duration::from_secs(600), &mut starting).await;
    assert!(waited.is_err(), "the setup gave up");
    tokio::time::resume();
    opening.host.microphone.release();

    let audio = starting.await.expect("the microphone opens");
    assert_eq!(opening.host.open.load(Relaxed), 2);
    audio.stop().await.unwrap();
}

#[tokio::test]
async fn a_speaker_that_does_not_open_ends_the_setup_after_twelve_seconds() {
    let (opening, error) = a_device_that_does_not_open_ends_the_setup(|host| &host.speaker).await;

    let message = CallEndMessage::from_error(&error).into_string();
    assert_eq!(message, "The speaker did not respond");
    assert_eq!(error.to_string(), message);
    assert_eq!(GoodbyeReason::from(&error), GoodbyeReason::AudioDeviceError);
    opening.host.speaker.release();
    opening.host.settles_at(2, 0);
    assert_eq!(
        *opening.host.closed_on.lock().unwrap(),
        on_the_device_thread(2)
    );
}

/// Asking for the rate shows the user nothing, so it has the limit also where the open
/// has none. The clock stops once the driver has the query.
#[tokio::test]
async fn a_microphone_that_does_not_tell_its_rate_ends_the_plan_after_twelve_seconds() {
    let host = SlowDevices::default();
    let controls = Arc::new(AudioControls::new(&CodecConfig::new(false, false, 5.0)));
    let mut devices = AudioDevices::new(host.clone(), controls, &CallSlot::default());
    devices.microphone_open_limit = UNTIL_IT_STARTS;
    host.query.hold();
    let mut planning = pin!(devices.plan_call_capture(None));
    while !host.query.entered() {
        assert!(futures_util::poll!(planning.as_mut()).is_pending());
        tokio::task::yield_now().await;
    }
    tokio::time::pause();

    let waited = timeout(Duration::from_secs(11), &mut planning).await;
    assert!(waited.is_err(), "the plan gave up early");
    let ended = timeout(Duration::from_secs(1), planning).await;
    let planned = ended.expect("the plan waits for the microphone");
    let error = planned.err().expect("the microphone told its rate");

    assert_eq!(error.to_string(), "The microphone did not respond");
    host.query.release();
}

#[tokio::test]
async fn a_setup_that_fails_at_the_speaker_has_closed_its_microphone() {
    let opening = Opening::new().await;
    opening.host.speaker_is_missing.store(true, Relaxed);

    let error = opening.start().await.err().expect("the speaker opened");

    assert_eq!(opening.host.open.load(Relaxed), 0, "the microphone is open");
    assert_eq!(opening.host.opened.load(Relaxed), 1);
    let message = CallEndMessage::from_error(&error).into_string();
    assert_eq!(message, "Audio device error");
}

/// The call ended while its microphone opened. What opens afterwards is closed on the
/// device thread, and what it still reports reaches nobody.
#[tokio::test]
async fn a_microphone_that_opens_after_its_call_has_ended_is_closed_at_once() {
    let opening = Opening::new().await;
    opening.host.microphone.hold();
    {
        let mut starting = pin!(opening.start());
        opening
            .reaches(&mut starting, &opening.host.microphone)
            .await;
    }
    assert_eq!(opening.host.opened.load(Relaxed), 0);

    opening.host.microphone.release();

    opening.host.settles_at(1, 0);
    assert_eq!(
        *opening.host.closed_on.lock().unwrap(),
        on_the_device_thread(1)
    );
    let unplugged = CpalError::with_message(CpalErrorKind::DeviceNotAvailable, "unplugged");
    opening.host.microphone_errors.lock().unwrap()[0](unplugged);
    let ends_a_call = opening.end_call.notified().now_or_never();
    assert!(ends_a_call.is_none(), "the late microphone ended a call");
}

#[tokio::test]
async fn the_next_call_is_told_at_once_that_a_microphone_which_hangs_does_not_respond() {
    let (opening, error) = the_next_call_behind_a_device_that_hangs(|host| &host.microphone).await;

    assert_eq!(error.to_string(), "The microphone did not respond");
    opening.host.microphone.release();
    opening.host.settles_at(1, 0);
}

#[tokio::test]
async fn the_next_call_is_told_at_once_that_a_speaker_which_hangs_does_not_respond() {
    let (opening, error) = the_next_call_behind_a_device_that_hangs(|host| &host.speaker).await;

    assert_eq!(error.to_string(), "The speaker did not respond");
    opening.host.speaker.release();
    opening.host.settles_at(2, 0);
}

#[tokio::test]
async fn the_next_call_opens_its_devices_once_the_late_microphone_has_closed() {
    let opening = Opening::new().await;
    opening.host.microphone.hold();
    {
        let mut starting = pin!(opening.start());
        opening
            .reaches(&mut starting, &opening.host.microphone)
            .await;
    }
    let mut next = pin!(opening.start());
    assert!(futures_util::poll!(next.as_mut()).is_pending());

    opening.host.microphone.release();
    let audio = timeout(Duration::from_secs(5), next).await;

    let audio = audio.expect("the next call opens its devices").unwrap();
    assert_eq!(opening.host.opened.load(Relaxed), 3);
    assert_eq!(opening.host.open.load(Relaxed), 2);
    audio.stop().await.unwrap();
    assert_eq!(opening.host.open.load(Relaxed), 0, "stop returned first");
    assert_eq!(
        *opening.host.closed_on.lock().unwrap(),
        on_the_device_thread(3)
    );
}
