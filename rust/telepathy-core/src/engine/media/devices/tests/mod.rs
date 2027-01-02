mod loopback;

use super::AudioDevices;
use super::live_queue::{KanalSink, live_queue_frames};
use crate::engine::call::slot::{CallId, CallSlot};
use crate::engine::media::{AudioControls, StatisticsCollectorState};
use bytes::Bytes;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput};
use telepathy_audio::io::AudioDataSink;
use telepathy_audio::processor::AudioOutput;
use tokio::sync::Notify;
use tokio::sync::mpsc::unbounded_channel;

/// A speaker whose write blocks until the test ends it.
#[derive(Clone)]
struct BlockedSpeaker {
    release: kanal::Receiver<()>,
    entered: Arc<AtomicBool>,
}

impl AudioOutput for BlockedSpeaker {
    fn is_full(&self) -> bool {
        false
    }

    fn write_samples(
        &mut self,
        samples: &[f32],
    ) -> std::result::Result<usize, telepathy_audio::Error> {
        self.entered.store(true, Relaxed);
        let _ = self.release.recv();
        Ok(samples.len())
    }
}

/// A microphone whose device is gone.
#[derive(Clone)]
struct EndedMicrophone;

impl telepathy_audio::processor::AudioInput for EndedMicrophone {
    fn read_into(&mut self, _: &mut [f32]) -> std::result::Result<usize, telepathy_audio::Error> {
        Ok(0)
    }
}

/// MEDIAX-03: a minute of audio arrives while the output processor is stalled.
#[tokio::test(flavor = "multi_thread")]
async fn a_stalled_speaker_holds_at_most_a_second_of_audio() {
    for (sample_rate, frames) in [(16_000, 33), (48_000, 100), (96_000, 200)] {
        let (release, blocked) = kanal::unbounded();
        let entered = Arc::new(AtomicBool::new(false));
        let speaker = BlockedSpeaker {
            release: blocked,
            entered: entered.clone(),
        };
        let host = MockAudioHost::new(MockAudioInput::default(), 48_000, speaker, 48_000);
        let controls = AudioControls::new(&crate::types::CodecConfig::new(false, false, 5.0));
        let devices = AudioDevices::new(host, Arc::new(controls), &CallSlot::default());
        let output = devices
            .setup_output(
                iroh::SecretKey::generate().public(),
                sample_rate as f64,
                &StatisticsCollectorState::new(None),
                Arc::default(),
                unbounded_channel().0,
            )
            .await
            .unwrap();
        let sender = output.sender();
        let send = || {
            sender
                .borrow()
                .try_send(Bytes::from_static(&[0; 961]))
                .expect("a full queue must not look like a closed one")
        };

        while !entered.load(Relaxed) {
            send();
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        for _ in 0..6_000 {
            send();
        }

        assert_eq!(sender.borrow().len(), frames, "at {sample_rate} Hz");
        let old = sender.borrow().clone();
        devices
            .switch_output(Some("mock".to_owned()))
            .await
            .unwrap();
        assert!(old.is_closed());
        assert!(old.is_empty());
        assert!(send());
        drop(release);
    }
}

#[test]
fn a_microphone_nobody_reads_drops_new_frames_and_keeps_running() {
    let limit = live_queue_frames(48_000);
    let (sender, receiver) = kanal::bounded_async(limit);
    let sink = KanalSink::new(sender, 0, Arc::default());
    for frame in 0..=limit {
        let frame = Bytes::from(frame.to_be_bytes().to_vec());
        assert!(sink.send(frame).is_ok(), "a full queue is not an error");
    }

    assert_eq!(receiver.len(), limit);
    let receiver = receiver.to_sync();
    let first = receiver.recv().unwrap();
    assert_eq!(first, 0_usize.to_be_bytes().as_slice(), "the order is kept");
    drop(receiver);
    assert!(sink.send(Bytes::new()).is_err());
}

#[tokio::test]
async fn peers_accept_the_header_whatever_bits_the_frontend_sets() {
    let controls = Arc::new(AudioControls::new(&crate::types::CodecConfig::default()));
    let speaker = BlockedSpeaker {
        release: kanal::unbounded().1,
        entered: Arc::default(),
    };
    let host = MockAudioHost::new(MockAudioInput::default(), 48_000, speaker, 48_000);
    let devices = AudioDevices::new(host, Arc::clone(&controls), &CallSlot::default());

    let mut announced = Vec::new();
    for bits in [
        f32::NAN,
        f32::NEG_INFINITY,
        0.0,
        1.9,
        2.0,
        6.5,
        8.0,
        8.1,
        f32::INFINITY,
    ] {
        controls.set_codec_config(crate::types::CodecConfig::new(true, true, bits));
        let plan = devices.plan_call_capture(None).await.unwrap();
        assert!(plan.header().is_valid(), "{bits} bits: {:?}", plan.header());
        announced.push(plan.header().residual_bits);
    }
    assert_eq!(announced, [2.0, 2.0, 2.0, 2.0, 2.0, 6.5, 8.0, 8.0, 8.0]);
}

#[tokio::test]
async fn a_stream_that_fails_when_nobody_reads_errors_ends_the_call() {
    let speaker = telepathy_audio::devices::MockAudioOutput;
    let host = MockAudioHost::new(EndedMicrophone, 48_000, speaker, 48_000);
    let controls = Arc::new(AudioControls::new(&crate::types::CodecConfig::default()));
    let devices = AudioDevices::new(host, controls, &CallSlot::default());
    let end_call = Arc::new(Notify::new());
    // The reader has to be gone before the microphone opens, which is when it fails.
    let (errors, nobody_reads) = unbounded_channel();
    drop(nobody_reads);

    let _input = devices
        .setup_input(
            CallId(1),
            crate::engine::media::Encoding::Loopback,
            48_000,
            &StatisticsCollectorState::new(None),
            &end_call,
            errors,
        )
        .await
        .unwrap();

    tokio::time::timeout(Duration::from_secs(5), end_call.notified())
        .await
        .expect("the call ends");
}

#[test]
fn a_speaker_queue_can_close_before_its_replacement_is_ready() {
    use super::{Playback, play};
    let (old, speaker) = kanal::bounded(1);
    let (route, output) = tokio::sync::watch::channel(old);
    drop(speaker);
    assert!(matches!(play(&output, Bytes::new()), Playback::Dropped));

    let (new, speaker) = kanal::bounded(1);
    route.send_replace(new);
    let frame = Bytes::from_static(b"played on the new speaker");
    assert!(matches!(play(&output, frame.clone()), Playback::Queued));
    assert_eq!(speaker.try_recv().unwrap(), Some(frame));
}

#[test]
fn a_departed_members_speaker_failure_does_not_veto_the_switch() {
    use super::stream_reporter::{Staging, StreamReporter};
    use crate::engine::error::AudioStreamDirection;
    use telepathy_audio::io::ProcessorEnd;
    let staging = Staging::new();
    let (errors, mut call) = unbounded_channel();
    let speaker = || {
        StreamReporter::new(
            AudioStreamDirection::Output,
            Arc::default(),
            errors.clone(),
            Arc::default(),
            Some(staging.clone()),
            #[cfg(not(target_family = "wasm"))]
            Arc::new(|| {}),
        )
    };
    let leaving = speaker();
    let staying = speaker();
    leaving.processor_exit(Ok(ProcessorEnd::DeviceEnded));
    leaving.retired().store(true, Relaxed);
    staging.commit().unwrap();
    assert!(call.try_recv().is_err());
    staying.processor_exit(Ok(ProcessorEnd::DeviceEnded));
    assert!(!call.try_recv().unwrap().is_retired());
}
