//! AUDIO-01: an audio processor thread that dies during a call ends the call
//! with an error, and one that ends because its stream was closed does not.
use crate::common::*;
use iroh::SecretKey;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{AudioDeviceList, AudioHost, DeviceError};
use telepathy_audio::internal::traits::{AudioInput, AudioOutput};
use telepathy_audio::io::StreamErrorCallback;
use telepathy_audio::{ChannelError, Error};
use telepathy_core::types::{CallState, CodecConfig, Contact};

/// How a device misbehaves once its test says so.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Fault {
    #[default]
    None,
    Error,
    Panic,
    /// The microphone reports the end of its stream while it is still open.
    EndOfStream,
}

/// A device whose processor can be made to fail. Its microphone ends when its
/// stream handle drops, as a cpal stream does.
#[derive(Clone, Default)]
struct FaultyHost {
    microphone: Arc<Mutex<Fault>>,
    speaker: Arc<Mutex<Fault>>,
    speaker_writes: Arc<AtomicUsize>,
    microphone_reads: Arc<AtomicUsize>,
    microphones_ended: Arc<AtomicUsize>,
    parked_speaker: Arc<ParkedSpeaker>,
}

/// Holds the first write after `park` until `release`, and then fails it.
#[derive(Default)]
struct ParkedSpeaker {
    state: Mutex<ParkedWrite>,
    changed: Condvar,
}

#[derive(Default, PartialEq)]
enum ParkedWrite {
    #[default]
    Off,
    Armed,
    Parked,
    Released,
}

impl ParkedSpeaker {
    fn set(&self, state: ParkedWrite) {
        *self.state.lock().unwrap() = state;
        self.changed.notify_all();
    }

    fn wait_for(&self, expected: ParkedWrite) {
        let (_state, timeout) = self
            .changed
            .wait_timeout_while(
                self.state.lock().unwrap(),
                Duration::from_secs(30),
                |state| *state != expected,
            )
            .unwrap();
        assert!(!timeout.timed_out(), "the parked write never got there");
    }
}

struct Microphone {
    inner: SequencedInput,
    fault: Arc<Mutex<Fault>>,
    closed: Arc<AtomicBool>,
    reads: Arc<AtomicUsize>,
    ended: Arc<AtomicUsize>,
}

impl AudioInput for Microphone {
    fn read_into(&mut self, dst: &mut [f32]) -> Result<usize, Error> {
        self.reads.fetch_add(1, Relaxed);
        if self.closed.load(Relaxed) {
            self.ended.fetch_add(1, Relaxed);
            return Ok(0);
        }
        let fault = *self.fault.lock().unwrap();
        match fault {
            Fault::None => self.inner.read_into(dst),
            Fault::Error => Err(Error::Channel(ChannelError::ConsumerAbandoned)),
            Fault::Panic => panic!("simulated microphone panic"),
            Fault::EndOfStream => Ok(0),
        }
    }
}

struct MicrophoneStream(Arc<AtomicBool>);

impl Drop for MicrophoneStream {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

struct Speaker {
    fault: Arc<Mutex<Fault>>,
    writes: Arc<AtomicUsize>,
    parked: Arc<ParkedSpeaker>,
}

impl AudioOutput for Speaker {
    fn is_full(&self) -> bool {
        false
    }

    fn write_samples(&mut self, _: &[f32]) -> Result<usize, Error> {
        self.writes.fetch_add(1, Relaxed);
        let armed = *self.parked.state.lock().unwrap() == ParkedWrite::Armed;
        if armed {
            self.parked.set(ParkedWrite::Parked);
            self.parked.wait_for(ParkedWrite::Released);
            return Err(Error::Channel(ChannelError::ConsumerAbandoned));
        }
        let fault = *self.fault.lock().unwrap();
        match fault {
            Fault::None | Fault::EndOfStream => Ok(0),
            Fault::Error => Err(Error::Channel(ChannelError::ConsumerAbandoned)),
            Fault::Panic => panic!("simulated speaker panic"),
        }
    }
}

impl AudioHost for FaultyHost {
    type InputStream = MicrophoneStream;
    type OutputStream = ();

    fn list_all_devices(&self) -> Result<AudioDeviceList, DeviceError> {
        Ok(AudioDeviceList {
            input_devices: Vec::new(),
            output_devices: Vec::new(),
        })
    }

    fn input_sample_rate(&self, _: Option<&str>) -> Result<u32, DeviceError> {
        Ok(DEFAULT_SAMPLE_RATE)
    }

    fn open_input(
        &self,
        _: Option<&str>,
        _: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioInput + Send + 'static, u32, MicrophoneStream), DeviceError> {
        let closed = Arc::new(AtomicBool::new(false));
        let microphone = Microphone {
            inner: SequencedInput::new(DEFAULT_SAMPLE_RATE),
            fault: self.microphone.clone(),
            closed: closed.clone(),
            reads: self.microphone_reads.clone(),
            ended: self.microphones_ended.clone(),
        };
        Ok((microphone, DEFAULT_SAMPLE_RATE, MicrophoneStream(closed)))
    }

    fn open_output(
        &self,
        _: Option<&str>,
        _: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioOutput + Send + 'static, u32, ()), DeviceError> {
        let speaker = Speaker {
            fault: self.speaker.clone(),
            writes: self.speaker_writes.clone(),
            parked: self.parked_speaker.clone(),
        };
        Ok((speaker, DEFAULT_SAMPLE_RATE, ()))
    }
}

type States = Arc<Mutex<Vec<CallState>>>;

struct Pair {
    alice: ClientHarness<FaultyHost>,
    bob: ClientHarness<FaultyHost>,
    alice_contact: Contact,
    bob_contact: Contact,
    alice_host: FaultyHost,
    alice_states: States,
    bob_states: States,
    bob_prompt: PendingAcceptProbe,
}

impl Pair {
    async fn new() -> Self {
        init_test_tracing();
        let relay_map = shared_relay_map();
        let codec = CodecConfig::new(true, true, 5.0);
        let (alice_key, bob_key) = (SecretKey::generate(), SecretKey::generate());
        let alice_contact =
            Contact::new("Amélie Dubois".into(), alice_key.public().to_string()).unwrap();
        let bob_contact =
            Contact::new("Björn Åström".into(), bob_key.public().to_string()).unwrap();
        let (alice_host, bob_host) = (FaultyHost::default(), FaultyHost::default());
        let (alice_states, bob_states) = (States::default(), States::default());
        let bob_prompt = PendingAcceptProbe::default();
        let alice = build_client(
            relay_map,
            alice_key,
            vec![bob_contact.clone()],
            &codec,
            alice_host.clone(),
            alice_states.clone(),
        )
        .await;
        let bob = build_client_with_accept_probe(
            relay_map,
            bob_key,
            vec![alice_contact.clone()],
            &codec,
            bob_host,
            bob_states.clone(),
            bob_prompt.clone(),
        )
        .await;
        alice.telepathy.start_session(&bob_contact).await;
        wait_for_initial_sessions(&alice, &bob_contact, &bob, &alice_contact).await;
        Self {
            alice,
            bob,
            alice_contact,
            bob_contact,
            alice_host,
            alice_states,
            bob_states,
            bob_prompt,
        }
    }

    /// Connects a call and waits until Alice hears Bob.
    async fn call(&self) {
        self.alice
            .telepathy
            .start_call(&self.bob_contact)
            .await
            .unwrap();
        self.bob_prompt.wait_opened().await;
        self.bob_prompt.accept();
        wait_for_connected(&self.alice_states, "Alice").await;
        wait_for_connected(&self.bob_states, "Bob").await;
        self.alice_hears_bob().await;
    }

    async fn alice_hears_bob(&self) {
        let heard = self.alice_host.speaker_writes.load(Relaxed);
        eventually("Alice hears Bob", || {
            self.alice_host.speaker_writes.load(Relaxed) > heard + 5
        })
        .await;
    }

    async fn shutdown(self) {
        self.alice.telepathy.shutdown().await;
        self.bob.telepathy.shutdown().await;
    }
}

async fn eventually(what: &str, mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting until {what}"));
}

fn ended_calls(states: &States) -> Vec<CallState> {
    call_state_snapshot(states)
        .into_iter()
        .filter(|state| matches!(state, CallState::CallEnded(..)))
        .collect()
}

async fn direct_call_ends_when_the_microphone_fails(fault: Fault) {
    let pair = Pair::new().await;
    pair.call().await;
    *pair.alice_host.microphone.lock().unwrap() = fault;
    wait_for_call_ended_contains(&pair.alice_states, "Microphone error", false, "Alice").await;
    wait_for_call_ended_contains(&pair.bob_states, "Audio device error", true, "Bob").await;
    assert_eq!(ended_calls(&pair.alice_states).len(), 1);
    pair.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_01_direct_call_ends_when_the_input_processor_returns_an_error() {
    direct_call_ends_when_the_microphone_fails(Fault::Error).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_01_direct_call_ends_when_the_input_processor_panics() {
    direct_call_ends_when_the_microphone_fails(Fault::Panic).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_01_direct_call_ends_when_the_microphone_stops_on_its_own() {
    direct_call_ends_when_the_microphone_fails(Fault::EndOfStream).await;
}

async fn direct_call_ends_when_the_speaker_fails(fault: Fault) {
    let pair = Pair::new().await;
    pair.call().await;
    *pair.alice_host.speaker.lock().unwrap() = fault;
    wait_for_call_ended_contains(&pair.alice_states, "Speaker error", false, "Alice").await;
    wait_for_call_ended_contains(&pair.bob_states, "Audio device error", true, "Bob").await;
    pair.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_01_direct_call_ends_when_the_output_processor_returns_an_error() {
    direct_call_ends_when_the_speaker_fails(Fault::Error).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_01_direct_call_ends_when_the_output_processor_panics() {
    direct_call_ends_when_the_speaker_fails(Fault::Panic).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_01_audio_test_fails_when_a_processor_fails() {
    let pair = Pair::new().await;
    for (microphone, speaker) in [(Fault::Error, Fault::None), (Fault::None, Fault::Error)] {
        *pair.alice_host.microphone.lock().unwrap() = microphone;
        *pair.alice_host.speaker.lock().unwrap() = speaker;
        let result =
            tokio::time::timeout(Duration::from_secs(20), pair.alice.telepathy.audio_test())
                .await
                .expect("the audio test ends");
        assert!(
            result.is_err(),
            "microphone {microphone:?}, speaker {speaker:?}"
        );
    }
    pair.shutdown().await;
}

/// The streams of both sides end on a hang-up, and neither side may take that
/// for a device failure. Alice is muted, so her processor never reaches the sink
/// and ends because her microphone closed.
#[tokio::test(flavor = "multi_thread")]
async fn audio_01_hanging_up_reports_no_device_failure() {
    let pair = Pair::new().await;
    pair.call().await;
    pair.alice.telepathy.set_muted(true);
    // A frame read before the mute can still reach the sink, so wait for a later one.
    let reads = &pair.alice_host.microphone_reads;
    let muted_at = reads.load(Relaxed);
    eventually("Alice's input processor noticed the mute", || {
        reads.load(Relaxed) >= muted_at + 2
    })
    .await;
    pair.alice.telepathy.end_call().await;
    wait_for_slot_idle(&pair.alice, &pair.bob_contact.get_peer_id().to_string()).await;
    wait_for_slot_idle(&pair.bob, &pair.alice_contact.get_peer_id().to_string()).await;
    eventually("Alice's input processor saw its stream end", || {
        pair.alice_host.microphones_ended.load(Relaxed) > 0
    })
    .await;
    wait_for_call_ended_contains(&pair.bob_states, "", true, "Bob").await;
    assert!(ended_calls(&pair.alice_states).is_empty());
    let ended = ended_calls(&pair.bob_states);
    assert!(
        matches!(&ended[..], [CallState::CallEnded(message, true)] if message.is_empty()),
        "Bob is told of a hang-up only: {ended:?}"
    );
    pair.shutdown().await;
}

async fn room() -> Pair {
    let pair = Pair::new().await;
    let members = sorted_room_members(&pair.alice_contact, &pair.bob_contact);
    pair.alice
        .telepathy
        .join_room(members.clone())
        .await
        .unwrap();
    pair.bob.telepathy.join_room(members).await.unwrap();
    let bob = pair.bob_contact.get_peer_id().to_string();
    wait_for_room_join_count(&pair.alice_states, &bob, 1).await;
    pair.alice_hears_bob().await;
    pair
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_01_room_ends_when_a_processor_fails() {
    for (microphone, speaker, message) in [
        (Fault::Error, Fault::None, "Microphone error"),
        (Fault::None, Fault::Panic, "Speaker error"),
    ] {
        let pair = room().await;
        *pair.alice_host.microphone.lock().unwrap() = microphone;
        *pair.alice_host.speaker.lock().unwrap() = speaker;
        wait_for_call_ended_contains(&pair.alice_states, message, false, "Alice").await;
        let alice = pair.alice_contact.get_peer_id().to_string();
        wait_for_room_leave_count(&pair.bob_states, &alice, 1).await;
        assert!(ended_calls(&pair.bob_states).is_empty());
        pair.shutdown().await;
    }
}

/// Bob leaves while Alice's processor for him is inside a device write that then
/// fails. His leg is over, so the failure must not end Alice's room.
#[tokio::test(flavor = "multi_thread")]
async fn audio_01_room_survives_a_processor_that_fails_after_its_member_left() {
    let pair = room().await;
    let parked = pair.alice_host.parked_speaker.clone();
    parked.set(ParkedWrite::Armed);
    tokio::task::spawn_blocking({
        let parked = parked.clone();
        move || parked.wait_for(ParkedWrite::Parked)
    })
    .await
    .unwrap();

    pair.bob.telepathy.end_call().await;
    let bob = pair.bob_contact.get_peer_id().to_string();
    wait_for_room_leave_count(&pair.alice_states, &bob, 1).await;
    wait_for_slot_idle(&pair.bob, &bob).await;
    parked.set(ParkedWrite::Released);

    let members = sorted_room_members(&pair.alice_contact, &pair.bob_contact);
    pair.bob.telepathy.join_room(members).await.unwrap();
    wait_for_room_join_count(&pair.alice_states, &bob, 2).await;
    pair.alice_hears_bob().await;
    assert!(ended_calls(&pair.alice_states).is_empty());
    pair.shutdown().await;
}
