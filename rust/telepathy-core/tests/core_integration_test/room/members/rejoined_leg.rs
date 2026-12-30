use crate::harness::{
    DEFAULT_SAMPLE_RATE, OutputOpenGate, RecordingOutput, SequencedInput, build_client,
    init_test_tracing, shared_relay_map, wait_for_room_join_count, wait_for_room_leave_count,
    wait_for_sessions,
};
use crate::room::call_slot::wait_for_slot_idle;
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{
    AudioDeviceList, AudioHost, DeviceError, MockAudioHost, MockAudioInput, MockAudioOutput,
};
use telepathy_audio::io::StreamErrorCallback;
use telepathy_audio::processor::{AudioInput, AudioOutput};
use telepathy_core::types::{CodecConfig, Contact};

/// A listener's host: every leg plays into one recording, and `open_output` parks on
/// a gate once the test installs one.
#[derive(Clone)]
struct ListenerHost {
    inner: MockAudioHost<MockAudioInput, RecordingOutput>,
    output_gate: Arc<Mutex<Option<OutputOpenGate>>>,
}

impl AudioHost for ListenerHost {
    type InputStream = <MockAudioHost<MockAudioInput, RecordingOutput> as AudioHost>::InputStream;
    type OutputStream = <MockAudioHost<MockAudioInput, RecordingOutput> as AudioHost>::OutputStream;

    fn list_all_devices(&self) -> Result<AudioDeviceList, DeviceError> {
        self.inner.list_all_devices()
    }

    fn input_sample_rate(&self, device_id: Option<&str>) -> Result<u32, DeviceError> {
        self.inner.input_sample_rate(device_id)
    }

    #[cfg(not(target_family = "wasm"))]
    fn open_input(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioInput + Send + 'static, u32, Self::InputStream), DeviceError> {
        self.inner.open_input(device_id, error_callback)
    }

    fn open_output(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioOutput + Send + 'static, u32, Self::OutputStream), DeviceError> {
        let gate = self.output_gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.wait();
        }
        self.inner.open_output(device_id, error_callback)
    }
}

/// The leg that the member left reports its end once the room has taken it out, and that
/// must not end the new leg on the same connection. Opening a speaker for a third member
/// keeps the room busy until the rejoin waits.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_rejoins_on_its_session_is_heard_again() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    // Without the codec the listener records the frame numbers the speaker sent.
    let codec = CodecConfig::new(false, false, 5.0);
    let (key_a, key_b, key_c) = (
        SecretKey::generate(),
        SecretKey::generate(),
        SecretKey::generate(),
    );
    let contact_a = Contact::new("Amara Osei".into(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Søren Ødegård".into(), key_b.public().to_string()).unwrap();
    let contact_c = Contact::new("Lin Mei 林美".into(), key_c.public().to_string()).unwrap();
    let peer_a = contact_a.get_peer_id().to_string();
    let peer_b = contact_b.get_peer_id().to_string();
    let peer_c = contact_c.get_peer_id().to_string();
    let mut room = vec![peer_a.clone(), peer_b.clone(), peer_c.clone()];
    room.sort();
    let playback = RecordingOutput::default();
    let output_gate = Arc::new(Mutex::new(None));
    let listener_states = Arc::new(Mutex::new(Vec::new()));
    let speaker_states = Arc::new(Mutex::new(Vec::new()));
    let listener = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone(), contact_c.clone()],
        &codec,
        ListenerHost {
            inner: MockAudioHost::new(
                MockAudioInput::default(),
                DEFAULT_SAMPLE_RATE,
                playback.clone(),
                DEFAULT_SAMPLE_RATE,
            ),
            output_gate: output_gate.clone(),
        },
        listener_states.clone(),
    )
    .await;
    let speaker = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone(), contact_c.clone()],
        &codec,
        MockAudioHost::new(
            SequencedInput::new(DEFAULT_SAMPLE_RATE),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        speaker_states.clone(),
    )
    .await;
    let third = build_client(
        relay_map,
        key_c,
        vec![contact_a.clone(), contact_b.clone()],
        &codec,
        MockAudioHost::<MockAudioInput, MockAudioOutput>::default(),
        Default::default(),
    )
    .await;
    third.telepathy.set_muted(true);
    listener.telepathy.start_session(&contact_b).await;
    listener.telepathy.start_session(&contact_c).await;
    speaker.telepathy.start_session(&contact_c).await;
    wait_for_sessions(&listener, &contact_b, &speaker, &contact_a).await;
    wait_for_sessions(&listener, &contact_c, &third, &contact_a).await;
    wait_for_sessions(&speaker, &contact_c, &third, &contact_b).await;

    listener.telepathy.join_room(room.clone()).await.unwrap();
    speaker.telepathy.join_room(room.clone()).await.unwrap();
    wait_for_room_join_count(&listener_states, &peer_b, 1).await;

    // The listener's room parks while it opens a speaker for the third member.
    let gate = OutputOpenGate::default();
    *output_gate.lock().unwrap() = Some(gate.clone());
    third.telepathy.join_room(room.clone()).await.unwrap();
    let parked = gate.clone();
    tokio::task::spawn_blocking(move || parked.wait_until_entered())
        .await
        .unwrap();

    // The listener's session answers a rejoin before it hands the rejoin to the room.
    // Once the speaker hears that answer, its leave and its rejoin both wait there.
    speaker.telepathy.end_call().await;
    wait_for_slot_idle(&speaker, Duration::from_secs(30))
        .await
        .expect("the speaker leaves the room");
    speaker.telepathy.join_room(room).await.unwrap();
    wait_for_room_join_count(&speaker_states, &peer_a, 2).await;
    gate.release();
    wait_for_room_join_count(&listener_states, &peer_b, 2).await;

    // Once the third member has left, only the speaker's leg plays.
    third.telepathy.end_call().await;
    wait_for_room_leave_count(&listener_states, &peer_c, 1).await;
    let heard = playback.frames().len();
    playback.wait_for_frames(heard + 50).await;

    third.telepathy.shutdown().await;
    speaker.telepathy.shutdown().await;
    listener.telepathy.shutdown().await;
}
