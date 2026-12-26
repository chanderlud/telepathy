//! MEDIA-03: the input settings change while a call is being set up or a room is
//! open. The remote side hears a 440 Hz tone at the wrong pitch when the
//! announced rate is not the rate the frames were made at.
use crate::common::*;
use iroh::SecretKey;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{AudioDeviceInfo, AudioDeviceList, AudioHost, DeviceError};
use telepathy_audio::internal::traits::{AudioInput, AudioOutput};
use telepathy_audio::io::StreamErrorCallback;
use telepathy_core::types::{CodecConfig, Contact};

const HEADSET: &str = "bluetooth-headset";
const HEADSET_RATE: u32 = 16_000;
const TONE_HZ: f64 = 440.0;

#[derive(Default)]
struct QueryGate {
    entered: bool,
    released: bool,
}

/// The device each request named and the rate it got.
type DeviceLog = Arc<Mutex<Vec<(Option<String>, u32)>>>;

/// Two microphones with different rates. Both capture the same 440 Hz tone.
#[derive(Clone)]
struct TwoMicrophones {
    headset_rate: u32,
    /// Makes the headset the system default, which no Telepathy setting shows.
    headset_is_default: Arc<AtomicBool>,
    queries: DeviceLog,
    opened: DeviceLog,
    gate: Option<Arc<(Mutex<QueryGate>, Condvar)>>,
    playback: Playback,
}

impl Default for TwoMicrophones {
    fn default() -> Self {
        Self {
            headset_rate: HEADSET_RATE,
            headset_is_default: Default::default(),
            queries: Default::default(),
            opened: Default::default(),
            gate: None,
            playback: Playback::default(),
        }
    }
}

impl TwoMicrophones {
    fn rate_of(&self, device: Option<&str>) -> u32 {
        if device == Some(HEADSET) || self.headset_is_default.load(Relaxed) {
            self.headset_rate
        } else {
            DEFAULT_SAMPLE_RATE
        }
    }
}

struct Tone {
    rate: u32,
    index: u64,
}

impl AudioInput for Tone {
    fn read_into(&mut self, dst: &mut [f32]) -> Result<usize, telepathy_audio::Error> {
        std::thread::sleep(Duration::from_secs_f64(dst.len() as f64 / self.rate as f64));
        for sample in dst.iter_mut() {
            let seconds = self.index as f64 / self.rate as f64;
            *sample = (0.4 * (std::f64::consts::TAU * TONE_HZ * seconds).sin()) as f32;
            self.index += 1;
        }
        Ok(dst.len())
    }
}

/// Keeps the most recent chunks written to the 48 kHz speaker.
#[derive(Clone, Default)]
struct Playback {
    chunks: Arc<Mutex<VecDeque<Vec<f32>>>>,
}

impl AudioOutput for Playback {
    fn is_full(&self) -> bool {
        false
    }

    fn write_samples(&mut self, samples: &[f32]) -> Result<usize, telepathy_audio::Error> {
        let mut chunks = self.chunks.lock().unwrap();
        chunks.push_back(samples.to_vec());
        Ok(0)
    }
}

impl Playback {
    /// The pitch heard over 60 chunks, skipping the first 20 of the stream.
    async fn pitch(&self) -> f64 {
        tokio::time::timeout(Duration::from_secs(40), async {
            while self.chunks.lock().unwrap().len() < 80 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("audio is played");
        let chunks = self.chunks.lock().unwrap();
        let (mut crossings, mut samples) = (0_usize, 0_usize);
        for chunk in chunks.iter().skip(20) {
            crossings += chunk
                .windows(2)
                .filter(|pair| (pair[0] < 0.0) != (pair[1] < 0.0))
                .count();
            samples += chunk.len();
        }
        crossings as f64 / 2.0 / (samples as f64 / DEFAULT_SAMPLE_RATE as f64)
    }
}

impl AudioHost for TwoMicrophones {
    type InputStream = ();
    type OutputStream = ();

    fn list_input_devices(&self) -> Result<Vec<AudioDeviceInfo>, DeviceError> {
        Ok(vec![AudioDeviceInfo {
            name: "Headset".into(),
            id: HEADSET.into(),
        }])
    }

    fn list_output_devices(&self) -> Result<Vec<AudioDeviceInfo>, DeviceError> {
        Ok(vec![AudioDeviceInfo {
            name: "Speakers".into(),
            id: "speakers".into(),
        }])
    }

    fn list_all_devices(&self) -> Result<AudioDeviceList, DeviceError> {
        Ok(AudioDeviceList {
            input_devices: self.list_input_devices()?,
            output_devices: self.list_output_devices()?,
        })
    }

    fn input_sample_rate(&self, device: Option<&str>) -> Result<u32, DeviceError> {
        if let Some(gate) = &self.gate {
            let (state, wake) = &**gate;
            let mut state = state.lock().unwrap();
            state.entered = true;
            wake.notify_all();
            while !state.released {
                state = wake.wait(state).unwrap();
            }
        }
        let rate = self.rate_of(device);
        self.queries
            .lock()
            .unwrap()
            .push((device.map(str::to_owned), rate));
        Ok(rate)
    }

    fn output_sample_rate(&self, _: Option<&str>) -> Result<u32, DeviceError> {
        Ok(DEFAULT_SAMPLE_RATE)
    }

    fn open_input(
        &self,
        device: Option<&str>,
        _: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioInput + Send + 'static, u32, ()), DeviceError> {
        let rate = self.rate_of(device);
        self.opened
            .lock()
            .unwrap()
            .push((device.map(str::to_owned), rate));
        Ok((Tone { rate, index: 0 }, rate, ()))
    }

    fn open_output(
        &self,
        _: Option<&str>,
        _: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioOutput + Send + 'static, u32, ()), DeviceError> {
        Ok((self.playback.clone(), DEFAULT_SAMPLE_RATE, ()))
    }
}

/// What the caller changes while the callee's phone rings.
#[derive(Clone, Copy, PartialEq)]
enum Change {
    None,
    HeadsetBeforeCall,
    HeadsetWhileRinging,
    DenoiseOffWhileRinging,
    SystemDefaultWhileRinging,
}

async fn direct_call_pitch(change: Change) -> f64 {
    direct_call_pitch_with(change, HEADSET_RATE).await
}

async fn direct_call_pitch_with(change: Change, headset_rate: u32) -> f64 {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec = CodecConfig::new(false, false, 5.0);
    let (key_a, key_b) = (SecretKey::generate(), SecretKey::generate());
    let contact_a = Contact::new("Amara Osei".into(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Søren Ødegård".into(), key_b.public().to_string()).unwrap();
    let microphones = TwoMicrophones {
        headset_rate,
        ..Default::default()
    };
    let listener = TwoMicrophones::default();
    let accept = PendingAcceptProbe::default();
    let caller = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec,
        microphones.clone(),
        Default::default(),
    )
    .await;
    let callee = build_client_with_accept_probe(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec,
        listener.clone(),
        Default::default(),
        accept.clone(),
    )
    .await;
    let headset = Some(HEADSET.to_string());
    if change == Change::HeadsetBeforeCall {
        caller.telepathy.set_input_device(headset.clone()).await;
    }
    if change == Change::DenoiseOffWhileRinging {
        caller.telepathy.set_input_device(headset.clone()).await;
        caller.telepathy.set_denoise(true);
    } else {
        caller.telepathy.set_denoise(false);
    }
    caller.telepathy.start_session(&contact_b).await;
    wait_for_initial_sessions(&caller, &contact_b, &callee, &contact_a).await;
    caller.telepathy.start_call(&contact_b).await.unwrap();
    accept.wait_opened().await;
    match change {
        Change::HeadsetWhileRinging => caller.telepathy.set_input_device(headset).await,
        Change::DenoiseOffWhileRinging => caller.telepathy.set_denoise(false),
        Change::SystemDefaultWhileRinging => microphones.headset_is_default.store(true, Relaxed),
        _ => {}
    }
    accept.accept();
    let pitch = listener.playback.pitch().await;
    println!(
        "caller rate queries {:?}, caller opened {:?}, callee hears {pitch:.0} Hz",
        microphones.queries.lock().unwrap(),
        microphones.opened.lock().unwrap()
    );
    caller.telepathy.shutdown().await;
    callee.telepathy.shutdown().await;
    pitch
}

fn assert_tone(pitch: f64) {
    assert!(
        (pitch - TONE_HZ).abs() < 45.0,
        "MEDIA-03: a 440 Hz tone is heard at {pitch:.0} Hz"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_control_direct_call_without_a_change() {
    assert_tone(direct_call_pitch(Change::None).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_control_headset_selected_before_a_direct_call() {
    assert_tone(direct_call_pitch(Change::HeadsetBeforeCall).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_direct_call_headset_selected_while_ringing() {
    assert_tone(direct_call_pitch(Change::HeadsetWhileRinging).await);
}

/// AUDIOX-03: a peer refuses to play these rates, so they are not announced.
#[tokio::test(flavor = "multi_thread")]
async fn audiox_03_microphone_rates_that_a_peer_refuses_are_resampled() {
    for headset_rate in [8_000, 176_400, 192_000] {
        assert_tone(direct_call_pitch_with(Change::HeadsetBeforeCall, headset_rate).await);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_direct_call_noise_suppression_turned_off_while_ringing() {
    assert_tone(direct_call_pitch(Change::DenoiseOffWhileRinging).await);
}

/// INJECTED PAUSE when `change` is set: the mock host parks the sample-rate
/// query of the room join, as a device that is slow to answer does.
async fn room_pitch(change: bool) -> f64 {
    room_pitch_with(change, false).await
}

/// With `denoise` the headset is selected before the join, and noise suppression
/// is turned on during it (`change`) or before it.
async fn room_pitch_with(change: bool, denoise: bool) -> f64 {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec = CodecConfig::new(true, true, 5.0);
    let (key_a, key_b) = (SecretKey::generate(), SecretKey::generate());
    let contact_a = Contact::new("Amara Osei".into(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Søren Ødegård".into(), key_b.public().to_string()).unwrap();
    let room = sorted_room_members(&contact_a, &contact_b);
    let gate = Arc::new((Mutex::new(QueryGate::default()), Condvar::new()));
    let microphones = TwoMicrophones {
        gate: Some(gate.clone()),
        ..Default::default()
    };
    let listener = TwoMicrophones::default();
    let speaker = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec,
        microphones.clone(),
        Default::default(),
    )
    .await;
    let member = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec,
        listener.clone(),
        Default::default(),
    )
    .await;
    speaker.telepathy.set_denoise(false);
    if denoise {
        speaker
            .telepathy
            .set_input_device(Some(HEADSET.to_string()))
            .await;
    }
    speaker.telepathy.start_session(&contact_b).await;
    wait_for_initial_sessions(&speaker, &contact_b, &member, &contact_a).await;

    let speaker = Arc::new(speaker);
    let joining = {
        let (speaker, room) = (Arc::clone(&speaker), room.clone());
        tokio::spawn(async move { speaker.telepathy.join_room(room).await })
    };
    let entered = gate.clone();
    tokio::task::spawn_blocking(move || {
        let (state, wake) = &*entered;
        let (state, _) = wake
            .wait_timeout_while(state.lock().unwrap(), Duration::from_secs(30), |state| {
                !state.entered
            })
            .unwrap();
        assert!(state.entered, "the join queries the device");
    })
    .await
    .unwrap();
    // The selection queues for the device lock that the query holds.
    let mut selecting = Box::pin(
        speaker
            .telepathy
            .set_input_device(Some(HEADSET.to_string())),
    );
    if change && denoise {
        speaker.telepathy.set_denoise(true);
    } else if change {
        assert!(futures_util::poll!(&mut selecting).is_pending());
    }
    gate.0.lock().unwrap().released = true;
    gate.1.notify_all();
    if change && !denoise {
        selecting.await;
    } else {
        drop(selecting);
    }
    joining.await.unwrap().unwrap();
    member.telepathy.join_room(room).await.unwrap();
    let pitch = listener.playback.pitch().await;
    println!(
        "speaker rate queries {:?}, speaker opened {:?}, member hears {pitch:.0} Hz",
        microphones.queries.lock().unwrap(),
        microphones.opened.lock().unwrap()
    );
    speaker.telepathy.shutdown().await;
    member.telepathy.shutdown().await;
    pitch
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_direct_call_system_default_switched_while_ringing() {
    assert_tone(direct_call_pitch(Change::SystemDefaultWhileRinging).await);
}

/// A room keeps one input for every member. A member who joins after the
/// settings changed must be told what that input captures, and the next room
/// uses the new settings.
#[tokio::test(flavor = "multi_thread")]
async fn media_03_room_member_joins_after_the_settings_changed() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec = CodecConfig::new(false, false, 5.0);
    let (key_a, key_b) = (SecretKey::generate(), SecretKey::generate());
    let contact_a = Contact::new("Amara Osei".into(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Søren Ødegård".into(), key_b.public().to_string()).unwrap();
    let room = sorted_room_members(&contact_a, &contact_b);
    let microphones = TwoMicrophones::default();
    let listener = TwoMicrophones::default();
    let speaker = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec,
        microphones.clone(),
        Default::default(),
    )
    .await;
    let member = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec,
        listener.clone(),
        Default::default(),
    )
    .await;
    speaker.telepathy.set_denoise(false);
    speaker.telepathy.start_session(&contact_b).await;
    wait_for_initial_sessions(&speaker, &contact_b, &member, &contact_a).await;

    speaker.telepathy.join_room(room.clone()).await.unwrap();
    let headset = Some(HEADSET.to_string());
    speaker.telepathy.set_input_device(headset.clone()).await;
    member.telepathy.join_room(room.clone()).await.unwrap();
    assert_tone(listener.playback.pitch().await);
    assert_eq!(
        *microphones.opened.lock().unwrap(),
        [(None, DEFAULT_SAMPLE_RATE)]
    );

    speaker.telepathy.end_call().await;
    wait_for_slot_idle(&speaker, &contact_a.get_peer_id().to_string()).await;
    listener.playback.chunks.lock().unwrap().clear();
    speaker.telepathy.join_room(room).await.unwrap();
    assert_tone(listener.playback.pitch().await);
    assert_eq!(
        *microphones.opened.lock().unwrap(),
        [(None, DEFAULT_SAMPLE_RATE), (headset, HEADSET_RATE)]
    );
    speaker.telepathy.shutdown().await;
    member.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_control_room_without_a_change() {
    assert_tone(room_pitch(false).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_room_headset_selected_during_the_join() {
    assert_tone(room_pitch(true).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_control_room_headset_selected_before_the_join() {
    assert_tone(room_pitch_with(false, true).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_room_noise_suppression_turned_on_during_the_join() {
    assert_tone(room_pitch_with(true, true).await);
}
