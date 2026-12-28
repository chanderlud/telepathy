use crate::common::{
    FailingAudioOutput, FailingSource, FullAudioOutput, PartialWriteOutput, PartiallyFullOutput,
    PatternAudioInput, QueueSource, RecordingAudioOutput, RecordingFullOutput, SineSource,
    TEST_SAMPLE_RATE, TestAudioInput, TestAudioOutput, bytes_to_i16_samples, make_input_state,
    make_output_state, patterned_samples, raw_frame_from_i16, raw_frame_with_start,
};
use atomic_float::AtomicF32;
use bytes::{Bytes, BytesMut};
use nnnoiseless::DenoiseState;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;
use telepathy_audio::Error;
use telepathy_audio::FRAME_SIZE;
use telepathy_audio::adapters::{MpscSink, MpscSource};
use telepathy_audio::constants::MINIMUM_SILENCE_LENGTH as PRODUCTION_MINIMUM_SILENCE_LENGTH;
use telepathy_audio::internal::processor::{input_processor, output_processor};
use telepathy_audio::internal::state::{InputProcessorState, OutputProcessorState};
use telepathy_audio::internal::traits::AudioInput;
use telepathy_audio::io::AudioDataSink;
use telepathy_audio::io::traits::{AudioDataSource, ClosedOrFailed};
use telepathy_audio::sea::codec::file::SeaFileHeader;
use telepathy_audio::sea::decoder::SeaDecoder;
use telepathy_audio::sea::encoder::{EncoderSettings, SeaEncoder};

const MINIMUM_SILENCE_LENGTH: usize = PRODUCTION_MINIMUM_SILENCE_LENGTH as usize;
const TEST_FRAMES: usize = 100;

/// How long a processor may take to finish input that is already available.
const PROCESSOR_DEADLINE: Duration = Duration::from_secs(20);

/// A microphone that is loud until the user unmutes and silent afterwards, so
/// any loud sample sent after the unmute was captured before it.
struct MutedMicrophone {
    muted: Arc<AtomicBool>,
    /// Reads served while muted before the user unmutes.
    muted_reads_left: usize,
    /// Reads served after the unmute. With none, the stream ends while muted.
    reads_after_unmute: usize,
    unmuted_again: bool,
}

impl AudioInput for MutedMicrophone {
    fn read_into(&mut self, dst: &mut [f32]) -> Result<usize, Error> {
        if self.muted.load(Ordering::Relaxed) {
            if self.muted_reads_left > 0 {
                self.muted_reads_left -= 1;
            } else if self.reads_after_unmute > 0 {
                self.muted.store(false, Ordering::Relaxed);
                self.unmuted_again = true;
            } else {
                return Ok(0);
            }
        }
        if self.unmuted_again {
            if self.reads_after_unmute == 0 {
                return Ok(0);
            }
            self.reads_after_unmute -= 1;
        }
        dst.fill(if self.unmuted_again { 0.0 } else { 0.8 });
        Ok(dst.len())
    }
}

/// Mutes the stream while it delivers one chosen frame, so the mute lands
/// directly before the resampler's next request.
struct MutingSink {
    muted: Arc<AtomicBool>,
    mute_at_frame: usize,
    frames: Arc<std::sync::Mutex<Vec<Vec<i16>>>>,
}

impl AudioDataSink for MutingSink {
    fn send(&self, data: Bytes) -> Result<(), ClosedOrFailed> {
        assert!(
            !self.muted.load(Ordering::Relaxed),
            "no frame is sent while the stream is muted"
        );
        let mut frames = self.frames.lock().unwrap();
        frames.push(bytes_to_i16_samples(data.as_ref()));
        if frames.len() == self.mute_at_frame {
            self.muted.store(true, Ordering::Relaxed);
        }
        Ok(())
    }
}

/// Changes the volume while the stream runs.
struct VolumeSource {
    volume: Arc<AtomicF32>,
    levels: std::sync::Mutex<VecDeque<f32>>,
}

impl AudioDataSource for VolumeSource {
    fn recv(&self) -> Result<Bytes, ClosedOrFailed> {
        let level = self.levels.lock().unwrap().pop_front();
        self.volume
            .store(level.ok_or(ClosedOrFailed::Closed)?, Ordering::Relaxed);
        Ok(raw_frame_from_i16(&[8_192; FRAME_SIZE]))
    }
}

fn flatten_recorded(recorded: &Arc<std::sync::Mutex<Vec<Vec<f32>>>>) -> Vec<f32> {
    recorded.lock().unwrap().iter().flatten().copied().collect()
}

fn assert_i16_content_close(actual: &[f32], expected: &[i16], tolerance: i16) {
    assert_eq!(actual.len(), expected.len());
    let scale = 1.0_f32 / i16::MAX as f32;
    for (idx, (actual, expected)) in actual.iter().zip(expected.iter()).enumerate() {
        let expected = *expected as f32 * scale;
        let diff = (actual - expected).abs();
        let allowed = tolerance as f32 * scale;
        assert!(
            diff <= allowed,
            "sample {idx} mismatch: expected {expected}, got {actual}, diff {diff}"
        );
    }
}

#[test]
fn input_processor_encodes_frames_with_sea() {
    let total_samples = FRAME_SIZE * 10;
    let input = TestAudioInput::new(total_samples);
    let (tx, rx) = mpsc::channel::<Bytes>();
    let encoder = SeaEncoder::new(1, TEST_SAMPLE_RATE as u32, EncoderSettings::default()).unwrap();

    let handle = thread::spawn(move || {
        input_processor(
            input,
            &MpscSink::new(tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            None,
            InputProcessorState::default(),
            Some(encoder),
        )
    });

    let mut encoded_frames = Vec::new();
    for _ in 0..10 {
        let buf = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("expected encoded frame");
        assert!(buf.as_ref().len() < FRAME_SIZE * 2);
        encoded_frames.push(Bytes::copy_from_slice(buf.as_ref()));
    }

    handle.join().unwrap().unwrap();

    let header = SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: encoded_frames[0].len() as u16,
        frames_per_chunk: FRAME_SIZE as u16,
        sample_rate: TEST_SAMPLE_RATE as u32,
    };
    let mut decoder = SeaDecoder::new(header).unwrap();
    let mut decoded = [0_i16; FRAME_SIZE];
    for frame in encoded_frames {
        decoder.decode_frame(&frame, &mut decoded).unwrap();
        assert_eq!(decoded.len(), FRAME_SIZE);
        assert!(decoded.iter().any(|sample| sample.abs() > 1_000));
    }
}

#[test]
fn output_processor_decodes_frames_with_sea() {
    let mut encoder =
        SeaEncoder::new(1, TEST_SAMPLE_RATE as u32, EncoderSettings::default()).unwrap();
    let mut encoded_frames = Vec::new();
    let mut original_frames = Vec::new();
    let mut phase = 0.0_f64;

    for _ in 0..10 {
        let frame = std::array::from_fn(|_| {
            let sample = (phase.sin() * 16_000.0) as i16;
            phase += 2.0 * std::f64::consts::PI * 440.0 / TEST_SAMPLE_RATE as f64;
            sample
        });
        original_frames.extend_from_slice(&frame);
        let mut encoded = BytesMut::new();
        encoder.encode_frame(frame, &mut encoded).unwrap();
        encoded_frames.push(encoded.freeze());
    }

    let header = SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: encoder.chunk_size(),
        frames_per_chunk: FRAME_SIZE as u16,
        sample_rate: TEST_SAMPLE_RATE as u32,
    };
    let decoder = SeaDecoder::new(header).unwrap();
    let source = QueueSource::new(encoded_frames);
    let (output, recorded) = RecordingAudioOutput::new();

    output_processor(
        &source,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        OutputProcessorState::default(),
        Some(decoder),
    )
    .unwrap();

    let samples = flatten_recorded(&recorded);
    assert_eq!(samples.len(), FRAME_SIZE * 10);
    assert_i16_content_close(&samples, &original_frames, 500);
}

/// Plays `frames` and returns what reached the device and the samples lost.
fn play_and_count_loss(frames: Vec<Bytes>, decoder: Option<SeaDecoder>) -> (Vec<f32>, usize) {
    let loss = Arc::new(AtomicUsize::new(0));
    let state = make_output_state(
        &Arc::new(AtomicF32::new(1.0)),
        Arc::new(AtomicF32::new(0.0)),
        &Arc::new(AtomicBool::new(false)),
        loss.clone(),
    );
    let (output, recorded) = RecordingAudioOutput::new();

    output_processor(
        &QueueSource::new(frames),
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        state,
        decoder,
    )
    .expect("a malformed frame must not end the output processor");

    (flatten_recorded(&recorded), loss.load(Ordering::Relaxed))
}

#[test]
fn output_processor_counts_malformed_sea_frame_as_loss_and_continues() {
    let mut encoder =
        SeaEncoder::new(1, TEST_SAMPLE_RATE as u32, EncoderSettings::default()).unwrap();
    let originals: [[i16; FRAME_SIZE]; 2] = std::array::from_fn(|frame| {
        std::array::from_fn(|index| {
            let time = (frame * FRAME_SIZE + index) as f64 / TEST_SAMPLE_RATE as f64;
            ((2.0 * std::f64::consts::PI * 440.0 * time).sin() * 16_000.0) as i16
        })
    });
    let [first, second] = originals.map(|samples| {
        let mut encoded = BytesMut::new();
        encoder.encode_frame(samples, &mut encoded).unwrap();
        encoded.freeze()
    });
    let truncated = first.slice(..first.len() / 2);
    let garbage = Bytes::from_static(&[1, 2, 3, 4, 5]);

    for malformed in [Bytes::new(), garbage, truncated] {
        let decoder = SeaDecoder::new(SeaFileHeader {
            version: 1,
            channels: 1,
            chunk_size: encoder.chunk_size(),
            frames_per_chunk: FRAME_SIZE as u16,
            sample_rate: TEST_SAMPLE_RATE as u32,
        })
        .unwrap();
        let frames = vec![first.clone(), malformed, second.clone()];

        let (played, lost) = play_and_count_loss(frames, Some(decoder));

        assert_i16_content_close(&played, &originals.concat(), 500);
        assert_eq!(lost, FRAME_SIZE);
    }
}

#[test]
fn output_processor_counts_malformed_raw_frame_as_loss_and_continues() {
    let first = [1_000_i16; FRAME_SIZE];
    let second = [-2_000_i16; FRAME_SIZE];
    let frames = vec![
        raw_frame_from_i16(&first),
        raw_frame_from_i16(&first[1..]),
        raw_frame_from_i16(&second),
    ];

    let (played, lost) = play_and_count_loss(frames, None);

    assert_i16_content_close(&played, &[first, second].concat(), 0);
    assert_eq!(lost, FRAME_SIZE);
}

#[test]
fn output_processor_applies_each_volume_change_to_the_next_frame() {
    let levels = [1.0, 0.5, 2.0, 0.0, 100.0];
    let volume = Arc::new(AtomicF32::new(0.0));
    let source = VolumeSource {
        volume: volume.clone(),
        levels: std::sync::Mutex::new(levels.into()),
    };
    let rms = Arc::new(AtomicF32::new(0.0));
    let state = make_output_state(
        &volume,
        rms.clone(),
        &Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    );
    let (output, recorded) = RecordingAudioOutput::new();

    output_processor(
        &source,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        state,
        None,
    )
    .unwrap();

    for (frame, level) in recorded.lock().unwrap().iter().zip(levels) {
        let expected = (0.25 * level).min(1.0);
        assert!(
            frame.iter().all(|sample| (sample - expected).abs() < 1e-4),
            "{} at volume {level}",
            frame[0]
        );
    }
    assert_eq!(recorded.lock().unwrap().len(), levels.len());
    assert_eq!(rms.load(Ordering::Relaxed), 1.0);
}

#[test]
fn output_processor_raw_frame_writes_exact_sample_values() {
    let input_samples = [i16::MIN, -12_000, 0, 12_000, i16::MAX];
    let mut frame_samples = vec![0_i16; FRAME_SIZE];
    frame_samples[..input_samples.len()].copy_from_slice(&input_samples);
    let source = QueueSource::new(vec![raw_frame_from_i16(&frame_samples)]);
    let (output, recorded) = RecordingAudioOutput::new();

    output_processor(
        &source,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        OutputProcessorState::default(),
        None,
    )
    .unwrap();

    let samples = flatten_recorded(&recorded);
    assert_i16_content_close(&samples[..input_samples.len()], &input_samples, 1);
    assert_eq!(samples.len(), FRAME_SIZE);
}

#[test]
fn output_processor_ignores_malformed_raw_frame() {
    let source = QueueSource::new(vec![Bytes::from_static(&[1, 2, 3])]);
    let (output, recorded) = RecordingAudioOutput::new();

    output_processor(
        &source,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        OutputProcessorState::default(),
        None,
    )
    .unwrap();

    assert!(recorded.lock().unwrap().is_empty());
}

#[test]
fn output_processor_source_failures_propagate() {
    let (output, _recorded) = RecordingAudioOutput::new();

    let err = output_processor(
        &FailingSource,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        OutputProcessorState::default(),
        None,
    )
    .unwrap_err();

    assert!(matches!(
        err,
        telepathy_audio::Error::Channel(telepathy_audio::ChannelError::DataSourceFailed(io))
            if io.to_string().contains("intentional source failure")
    ));
}

#[test]
fn output_processor_sink_failures_propagate() {
    let source = QueueSource::new(vec![raw_frame_with_start(0)]);

    let err = output_processor(
        &source,
        FailingAudioOutput,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        OutputProcessorState::default(),
        None,
    )
    .unwrap_err();

    assert!(matches!(
        err,
        telepathy_audio::Error::Channel(telepathy_audio::ChannelError::DataSinkFailed(io))
            if io.to_string().contains("intentional output failure")
    ));
}

fn run_input_and_measure_rms(input_volume: f32) -> f32 {
    let input = TestAudioInput::new(FRAME_SIZE * 20);
    let (tx, rx) = mpsc::channel::<Bytes>();

    let muted = Arc::new(AtomicBool::new(false));
    let input_volume = Arc::new(AtomicF32::new(input_volume));
    let rms_threshold = Arc::new(AtomicF32::new(0.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let state = make_input_state(&input_volume, &rms_threshold, &muted, rms_sender);

    let handle = thread::spawn(move || {
        input_processor(
            input,
            &MpscSink::new(tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            None,
            state,
            None,
        )
    });

    let mut sum_sq = 0.0_f64;
    let mut count = 0_usize;
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(frame) => {
                for chunk in frame.as_ref().chunks_exact(2) {
                    let sample = i16::from_ne_bytes([chunk[0], chunk[1]]);
                    let sample = f64::from(sample);
                    sum_sq += sample * sample;
                    count += 1;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
        }
    }

    handle.join().unwrap().unwrap();
    assert!(count > 0);
    (sum_sq / count as f64).sqrt() as f32
}

fn rms_i16_from_bytes(frame: &[u8]) -> f32 {
    let mut sum_sq = 0.0_f64;
    let mut count = 0_usize;
    for chunk in frame.chunks_exact(2) {
        let sample = i16::from_ne_bytes([chunk[0], chunk[1]]) as f64;
        sum_sq += sample * sample;
        count += 1;
    }
    ((sum_sq / count as f64).sqrt()) as f32
}

#[test]
fn input_processor_volume_halved_halves_rms() {
    let rms_a = run_input_and_measure_rms(1.0);
    let rms_b = run_input_and_measure_rms(0.5);

    assert!(rms_a > 1.0, "expected non-zero baseline RMS, got {rms_a}");
    let ratio = rms_b / rms_a;
    assert!(
        (0.45..=0.55).contains(&ratio),
        "expected ratio near 0.5, got {ratio}"
    );
}

#[test]
fn input_processor_volume_zero_yields_silence() {
    let input = TestAudioInput::new(FRAME_SIZE * 12);
    let (tx, rx) = mpsc::channel::<Bytes>();
    let state = make_input_state(
        &Arc::new(AtomicF32::new(0.0)),
        &Arc::new(AtomicF32::new(0.0)),
        &Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicF32::new(0.0)),
    );

    let handle = thread::spawn(move || {
        input_processor(
            input,
            &MpscSink::new(tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            None,
            state,
            None,
        )
    });

    while let Ok(frame) = rx.recv_timeout(Duration::from_millis(200)) {
        assert!(rms_i16_from_bytes(frame.as_ref()) < 1.0);
    }
    handle.join().unwrap().unwrap();
}

#[test]
fn input_processor_updates_rms_atomic() {
    let input = TestAudioInput::new(FRAME_SIZE * 5);
    let (tx, rx) = mpsc::channel::<Bytes>();

    let muted = Arc::new(AtomicBool::new(false));
    let input_volume = Arc::new(AtomicF32::new(1.0));
    let rms_threshold = Arc::new(AtomicF32::new(0.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let state = make_input_state(&input_volume, &rms_threshold, &muted, rms_sender.clone());

    let handle = thread::spawn(move || {
        input_processor(
            input,
            &MpscSink::new(tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            None,
            state,
            None,
        )
    });

    while rx.recv_timeout(Duration::from_millis(200)).is_ok() {}
    handle.join().unwrap().unwrap();

    let rms = rms_sender.load(Ordering::Relaxed);
    assert!(
        (10_000.0..13_500.0).contains(&rms),
        "expected half-amplitude sine RMS in i16 units, got {rms}"
    );
}

#[test]
fn input_processor_drops_frames_after_silence_threshold() {
    let total_samples = FRAME_SIZE * (MINIMUM_SILENCE_LENGTH + 10);
    let input = TestAudioInput::new(total_samples);
    let (tx, rx) = mpsc::channel::<Bytes>();

    let muted = Arc::new(AtomicBool::new(false));
    let input_volume = Arc::new(AtomicF32::new(1.0));
    let rms_threshold = Arc::new(AtomicF32::new(f32::MAX));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let state = make_input_state(&input_volume, &rms_threshold, &muted, rms_sender);

    let handle = thread::spawn(move || {
        input_processor(
            input,
            &MpscSink::new(tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            None,
            state,
            None,
        )
    });

    for _ in 0..MINIMUM_SILENCE_LENGTH {
        rx.recv_timeout(Duration::from_millis(200))
            .expect("expected frame before silence suppression threshold");
    }

    if rx.recv_timeout(Duration::from_millis(200)).is_ok() {
        panic!("received frame after silence suppression threshold");
    }

    handle.join().unwrap().unwrap();
    assert!(rx.try_recv().is_err());
}

#[test]
fn input_processor_resumes_after_silence_when_signal_returns() {
    let silent_frames = MINIMUM_SILENCE_LENGTH + 10;
    let signal_frames = 8;
    let mut samples = vec![0.0_f32; silent_frames * FRAME_SIZE];
    let mut phase = 0.0_f64;
    for _ in 0..(signal_frames * FRAME_SIZE) {
        samples.push((phase.sin() as f32) * 0.8);
        phase += 2.0 * std::f64::consts::PI * 440.0 / TEST_SAMPLE_RATE as f64;
    }

    let input = PatternAudioInput::new(samples);
    let (tx, rx) = mpsc::channel::<Bytes>();

    let muted = Arc::new(AtomicBool::new(false));
    let input_volume = Arc::new(AtomicF32::new(1.0));
    let rms_threshold = Arc::new(AtomicF32::new(1.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let state = make_input_state(&input_volume, &rms_threshold, &muted, rms_sender.clone());

    let handle = thread::spawn(move || {
        input_processor(
            input,
            &MpscSink::new(tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            None,
            state,
            None,
        )
    });

    let mut frames = Vec::new();
    while let Ok(frame) = rx.recv_timeout(Duration::from_millis(200)) {
        frames.push(frame);
    }
    handle.join().unwrap().unwrap();

    assert!(frames.len() >= MINIMUM_SILENCE_LENGTH + signal_frames);
    for frame in frames.iter().take(MINIMUM_SILENCE_LENGTH) {
        assert!(rms_i16_from_bytes(frame.as_ref()) < 1.0);
    }
    let non_silent = frames
        .iter()
        .skip(MINIMUM_SILENCE_LENGTH)
        .filter(|frame| rms_i16_from_bytes(frame.as_ref()) > 1.0)
        .count();
    assert!(non_silent >= signal_frames);
    assert!(rms_sender.load(Ordering::Relaxed) > 1.0);
}

#[test]
fn input_processor_boundary_silence_length_equals_threshold() {
    let signal_frames = 6;
    let mut samples = vec![0.0_f32; MINIMUM_SILENCE_LENGTH * FRAME_SIZE];
    let mut phase = 0.0_f64;
    for _ in 0..(signal_frames * FRAME_SIZE) {
        samples.push((phase.sin() as f32) * 0.8);
        phase += 2.0 * std::f64::consts::PI * 440.0 / TEST_SAMPLE_RATE as f64;
    }

    let input = PatternAudioInput::new(samples);
    let (tx, rx) = mpsc::channel::<Bytes>();
    let state = make_input_state(
        &Arc::new(AtomicF32::new(1.0)),
        &Arc::new(AtomicF32::new(1.0)),
        &Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicF32::new(0.0)),
    );

    let handle = thread::spawn(move || {
        input_processor(
            input,
            &MpscSink::new(tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            None,
            state,
            None,
        )
    });

    let mut frames = Vec::new();
    while let Ok(frame) = rx.recv_timeout(Duration::from_millis(200)) {
        frames.push(frame);
    }
    handle.join().unwrap().unwrap();

    assert!(frames.len() >= MINIMUM_SILENCE_LENGTH + signal_frames);
    assert!(
        frames
            .iter()
            .take(MINIMUM_SILENCE_LENGTH)
            .all(|frame| rms_i16_from_bytes(frame.as_ref()) < 1.0)
    );
    assert!(
        frames
            .iter()
            .skip(MINIMUM_SILENCE_LENGTH)
            .take(signal_frames)
            .all(|frame| rms_i16_from_bytes(frame.as_ref()) > 1.0)
    );
}

#[test]
fn output_processor_counts_dropped_samples_when_full() {
    let mut frames = Vec::new();
    for _ in 0..10 {
        frames.push(Bytes::from(vec![0u8; FRAME_SIZE * 2]));
    }

    let source = QueueSource::new(frames);
    let output = FullAudioOutput;

    let output_volume = Arc::new(AtomicF32::new(1.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let deafened = Arc::new(AtomicBool::new(false));
    let loss_sender = Arc::new(AtomicUsize::new(0));
    let state = make_output_state(&output_volume, rms_sender, &deafened, loss_sender.clone());

    output_processor(
        &source,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        state,
        None,
    )
    .unwrap();

    assert_eq!(loss_sender.load(Ordering::Relaxed), FRAME_SIZE * 10);
}

#[test]
fn output_processor_skips_write_samples_when_always_full() {
    let source = QueueSource::new(
        (0..3)
            .map(|_| Bytes::from(vec![0u8; FRAME_SIZE * 2]))
            .collect(),
    );
    let (output, recorded) = RecordingFullOutput::new();

    output_processor(
        &source,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        OutputProcessorState::default(),
        None,
    )
    .unwrap();

    assert!(recorded.lock().unwrap().is_empty());
}

#[test]
fn output_processor_partial_full_window_counts_only_dropped() {
    let frame_count = 10;
    let fullness_schedule: VecDeque<bool> = (0..frame_count).map(|idx| idx % 2 == 0).collect();
    let expected_dropped = fullness_schedule.iter().filter(|&&full| full).count();

    let mut frames = Vec::new();
    for _ in 0..frame_count {
        frames.push(Bytes::from(vec![0u8; FRAME_SIZE * 2]));
    }
    let source = QueueSource::new(frames);
    let (output, dropped_frames, written_frames, _recorded) =
        PartiallyFullOutput::new(fullness_schedule);

    let output_volume = Arc::new(AtomicF32::new(1.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let deafened = Arc::new(AtomicBool::new(false));
    let loss_sender = Arc::new(AtomicUsize::new(0));
    let state = make_output_state(&output_volume, rms_sender, &deafened, loss_sender.clone());

    output_processor(
        &source,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        state,
        None,
    )
    .unwrap();

    assert_eq!(dropped_frames.load(Ordering::Relaxed), expected_dropped);
    assert_eq!(
        written_frames.load(Ordering::Relaxed),
        frame_count - expected_dropped
    );
    assert_eq!(
        loss_sender.load(Ordering::Relaxed),
        FRAME_SIZE * expected_dropped
    );
}

#[test]
fn input_processor_passes_all_frames_with_denoiser() {
    let input_rate = 16_000;
    let output_rate = TEST_SAMPLE_RATE;
    let total_samples = FRAME_SIZE * TEST_FRAMES;
    let input = TestAudioInput::new(total_samples);

    let (output_tx, output_rx) = mpsc::channel::<Bytes>();

    let denoiser = Some(DenoiseState::new());
    let state = InputProcessorState::default();

    let handle = thread::spawn(move || {
        input_processor(
            input,
            &MpscSink::new(output_tx),
            input_rate,
            output_rate,
            denoiser,
            state,
            None,
        )
    });

    let expected_frames = total_samples * output_rate / input_rate / FRAME_SIZE;
    let mut frames_received: Vec<Vec<i16>> = Vec::new();
    while frames_received.len() < expected_frames + 2 {
        match output_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(frame) => {
                assert_eq!(frame.as_ref().len(), FRAME_SIZE * 2);
                let decoded = bytes_to_i16_samples(frame.as_ref());
                assert_eq!(decoded.len(), FRAME_SIZE);
                assert!(decoded.iter().all(|s| (*s as i32) >= i16::MIN as i32));
                assert!(decoded.iter().all(|s| (*s as i32) <= i16::MAX as i32));
                frames_received.push(decoded)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("timeout waiting for denoised frames"),
        }
    }

    handle
        .join()
        .expect("Input processor panicked")
        .expect("Input processor failed");

    assert!(frames_received.len().abs_diff(expected_frames) <= 1);
    assert!(
        frames_received
            .iter()
            .flatten()
            .any(|sample| sample.abs() > 100)
    );
}

#[test]
fn output_processor_resampling_delivers_all_frames() {
    let input_frames = TEST_FRAMES;
    let source = SineSource::new(input_frames, TEST_SAMPLE_RATE, 440.0, 0.7);
    let (output, recorded) = RecordingAudioOutput::new();
    let state = OutputProcessorState::default();

    let input_rate = TEST_SAMPLE_RATE;
    let output_rate = 44_100;

    output_processor(&source, output, input_rate, output_rate, state, None).unwrap();

    let samples = flatten_recorded(&recorded);
    let expected_samples = TEST_FRAMES * FRAME_SIZE * output_rate / input_rate;
    assert!(
        samples.len().abs_diff(expected_samples) <= TEST_FRAMES,
        "expected approximately {expected_samples} resampled samples, got {}",
        samples.len()
    );
    let peak = samples.iter().fold(0.0_f32, |acc, s| acc.max(s.abs()));
    let expected_peak = 0.7_f32;
    assert!((peak - expected_peak).abs() <= expected_peak * 0.05);

    let mut crossing_positions = Vec::new();
    for (idx, pair) in samples.windows(2).enumerate() {
        if pair[0] <= 0.0 && pair[1] > 0.0 {
            crossing_positions.push(idx);
        }
    }
    assert!(crossing_positions.len() > 3);
    assert!(crossing_positions.windows(2).all(|w| w[1] > w[0]));
}

#[test]
fn output_processor_resampling_48k_to_96k() {
    let frames: Vec<Bytes> = (0..20)
        .map(|idx| raw_frame_with_start((idx as i16) * 20))
        .collect();
    let source = QueueSource::new(frames);
    let (output, recorded) = RecordingAudioOutput::new();

    output_processor(
        &source,
        output,
        48_000,
        96_000,
        OutputProcessorState::default(),
        None,
    )
    .unwrap();

    let samples = flatten_recorded(&recorded);
    assert!(samples.windows(2).any(|pair| pair[1] > pair[0]));
}

#[test]
fn output_processor_resampling_48k_to_8k() {
    let frames: Vec<Bytes> = (0..20)
        .map(|idx| raw_frame_with_start((idx as i16) * 20))
        .collect();
    let source = QueueSource::new(frames);
    let (output, recorded) = RecordingAudioOutput::new();

    output_processor(
        &source,
        output,
        48_000,
        8_000,
        OutputProcessorState::default(),
        None,
    )
    .unwrap();

    let samples = flatten_recorded(&recorded);
    assert!(samples.windows(2).any(|pair| pair[1] > pair[0]));
}

#[test]
fn input_processor_muted_sends_no_frames() {
    let total_samples = FRAME_SIZE * 50;
    let input = TestAudioInput::new(total_samples);

    let (output_tx, output_rx) = mpsc::channel::<Bytes>();

    let muted = Arc::new(AtomicBool::new(true));
    let input_volume = Arc::new(AtomicF32::new(1.0));
    let rms_threshold = Arc::new(AtomicF32::new(1.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let state = make_input_state(&input_volume, &rms_threshold, &muted, rms_sender.clone());

    let handle = thread::spawn(move || {
        input_processor(
            input,
            &MpscSink::new(output_tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            None,
            state,
            None,
        )
    });

    let mut frames_received = 0;
    loop {
        match output_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(_) => frames_received += 1,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                panic!("Input processor did not terminate after consuming all input");
            }
        }
    }

    handle
        .join()
        .expect("Input processor panicked")
        .expect("Input processor failed");

    assert_eq!(
        frames_received, 0,
        "muted input processor must not emit frames"
    );
    assert_eq!(rms_sender.load(Ordering::Relaxed), 0.0);
}

#[test]
fn input_processor_unmute_resumes_emission() {
    struct ControlledInput {
        reads: mpsc::Sender<()>,
        frames: mpsc::Receiver<f32>,
    }

    impl AudioInput for ControlledInput {
        fn read_into(&mut self, dst: &mut [f32]) -> Result<usize, Error> {
            self.reads.send(()).unwrap();
            let Ok(sample) = self.frames.recv() else {
                return Ok(0);
            };
            dst.fill(sample);
            Ok(dst.len())
        }
    }

    let (read_tx, read_rx) = mpsc::channel();
    let (frame_tx, frame_rx) = mpsc::channel();
    let input = ControlledInput {
        reads: read_tx,
        frames: frame_rx,
    };
    let (output_tx, output_rx) = mpsc::channel::<Bytes>();

    let muted = Arc::new(AtomicBool::new(true));
    let input_volume = Arc::new(AtomicF32::new(1.0));
    let rms_threshold = Arc::new(AtomicF32::new(0.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let state = make_input_state(&input_volume, &rms_threshold, &muted, rms_sender);

    let handle = thread::spawn(move || {
        input_processor(
            input,
            &MpscSink::new(output_tx),
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            None,
            state,
            None,
        )
    });

    read_rx
        .recv_timeout(PROCESSOR_DEADLINE)
        .expect("the processor requests its first frame");
    frame_tx.send(-0.25).unwrap();
    read_rx
        .recv_timeout(PROCESSOR_DEADLINE)
        .expect("the processor consumed the frame while muted");
    assert!(
        matches!(output_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
        "the processor must stay open without emitting the muted frame"
    );

    muted.store(false, Ordering::Relaxed);
    frame_tx.send(0.25).unwrap();
    drop(frame_tx);
    let frame = output_rx
        .recv_timeout(PROCESSOR_DEADLINE)
        .expect("expected frame after unmute");
    let decoded = bytes_to_i16_samples(frame.as_ref());
    let expected = (0.25 * i16::MAX as f32).round() as i16;
    assert_eq!(decoded.len(), FRAME_SIZE);
    assert!(
        decoded
            .iter()
            .all(|sample| (*sample - expected).unsigned_abs() <= 1)
    );

    handle.join().unwrap().unwrap();
}

#[test]
fn output_processor_records_partial_write_loss() {
    let frames: Vec<Bytes> = (0..7).map(|_| raw_frame_with_start(32)).collect();
    let source = QueueSource::new(frames);
    let (output, writes, recorded) = PartialWriteOutput::new(11);

    let output_volume = Arc::new(AtomicF32::new(1.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let deafened = Arc::new(AtomicBool::new(false));
    let loss_sender = Arc::new(AtomicUsize::new(0));
    let state = make_output_state(&output_volume, rms_sender, &deafened, loss_sender.clone());

    output_processor(
        &source,
        output,
        TEST_SAMPLE_RATE,
        TEST_SAMPLE_RATE,
        state,
        None,
    )
    .unwrap();

    assert_eq!(writes.load(Ordering::Relaxed), 7);
    assert!(
        recorded
            .lock()
            .unwrap()
            .iter()
            .all(|frame| frame.len() == FRAME_SIZE),
        "each write should carry a full converted frame"
    );
    assert_eq!(
        loss_sender.load(Ordering::Relaxed),
        writes.load(Ordering::Relaxed) * 11
    );
}

#[test]
fn output_processor_deafened_writes_no_samples() {
    let (input_tx, input_rx) = mpsc::channel::<Bytes>();
    let (output, samples_counter, _frames_counter) = TestAudioOutput::new();

    let deafened = Arc::new(AtomicBool::new(true));
    let output_volume = Arc::new(AtomicF32::new(1.0));
    let rms_sender = Arc::new(AtomicF32::new(0.0));
    let loss_sender = Arc::new(AtomicUsize::new(0));
    let state = make_output_state(&output_volume, rms_sender, &deafened, loss_sender);

    for _ in 0..10 {
        let mut frame = BytesMut::with_capacity(FRAME_SIZE * 2);
        frame.resize(FRAME_SIZE * 2, 0);
        input_tx.send(frame.freeze()).expect("Failed to send frame");
    }
    drop(input_tx);

    let handle = thread::spawn(move || {
        output_processor(
            &MpscSource::new(input_rx),
            output,
            TEST_SAMPLE_RATE,
            TEST_SAMPLE_RATE,
            state,
            None,
        )
    });

    handle
        .join()
        .expect("Output processor panicked")
        .expect("Output processor failed");

    assert_eq!(
        samples_counter.load(Ordering::Relaxed),
        0,
        "deafened output processor must not write any samples"
    );
}

/// Runs an input processor on its own thread and fails the test when it has not
/// returned by the deadline, which is what a processor that spins looks like.
fn run_input_processor(
    input: impl AudioInput + Send + 'static,
    sink: impl AudioDataSink,
    input_rate: usize,
    output_rate: usize,
    denoiser: Option<Box<DenoiseState<'static>>>,
    state: InputProcessorState,
) {
    let (finished, result) = mpsc::channel();
    thread::spawn(move || {
        let _ = finished.send(input_processor(
            input,
            &sink,
            input_rate,
            output_rate,
            denoiser,
            state,
            None,
        ));
    });
    result
        .recv_timeout(PROCESSOR_DEADLINE)
        .expect("the input processor returns instead of spinning or panicking")
        .expect("the input processor ends without an error");
}

/// At these rates the resampler regularly holds a whole output frame already
/// and asks for no input, which must not be taken for the end of the stream.
#[test]
fn input_processor_continues_when_the_resampler_needs_no_input() {
    for (input_rate, output_rate) in [
        (22_050, 48_000),
        (11_025, 48_000),
        (48_000, 44_100),
        (44_100, 96_000),
    ] {
        let (sender, receiver) = mpsc::channel();
        run_input_processor(
            PatternAudioInput::new(patterned_samples(input_rate)),
            MpscSink::new(sender),
            input_rate,
            output_rate,
            None,
            InputProcessorState::default(),
        );

        let frames = receiver.try_iter().count();
        let whole_second = output_rate / FRAME_SIZE;
        assert!(
            (whole_second - 6..=whole_second).contains(&frames),
            "{input_rate} Hz to {output_rate} Hz sent {frames} of {whole_second} frames"
        );
    }
}

/// Mutes a 22.05 kHz stream after each of its first eight frames in turn, so that
/// one mute lands right before a request for no input. Returns the frames sent
/// after each unmute.
fn mute_at_each_frame(reads_after_unmute: usize) -> Vec<Vec<Vec<i16>>> {
    (1..=8)
        .map(|mute_at_frame| {
            let muted = Arc::new(AtomicBool::new(false));
            let frames = Arc::new(std::sync::Mutex::new(Vec::new()));
            run_input_processor(
                MutedMicrophone {
                    muted: muted.clone(),
                    muted_reads_left: 50,
                    reads_after_unmute,
                    unmuted_again: false,
                },
                MutingSink {
                    muted: muted.clone(),
                    mute_at_frame,
                    frames: frames.clone(),
                },
                22_050,
                48_000,
                None,
                make_input_state(
                    &Arc::new(AtomicF32::new(1.0)),
                    &Arc::new(AtomicF32::new(0.0)),
                    &muted,
                    Arc::default(),
                ),
            );
            let sent = frames.lock().unwrap().clone();
            assert!(sent.len() >= mute_at_frame, "the mute was reached");
            sent[mute_at_frame..].to_vec()
        })
        .collect()
}

#[test]
fn input_processor_reads_on_while_muted_and_sends_nothing_captured_before_the_unmute() {
    for (index, after_unmute) in mute_at_each_frame(60).into_iter().enumerate() {
        assert!(
            after_unmute.len() > 50,
            "audio resumes after a mute at frame {}, got {} frames",
            index + 1,
            after_unmute.len()
        );
        assert!(
            after_unmute.iter().flatten().all(|&sample| sample == 0),
            "audio captured before the unmute was sent after a mute at frame {}",
            index + 1
        );
    }
}

#[test]
fn input_processor_ends_when_the_stream_ends_while_muted() {
    for after_mute in mute_at_each_frame(0) {
        assert!(after_mute.is_empty());
    }
}

/// The resampler and RNNoise both panic on NaN, so a bad sample from a device
/// must not reach either of them.
#[test]
fn input_processor_survives_samples_that_are_not_finite() {
    for input_rate in [48_000, 44_100, 22_050] {
        let mut samples = patterned_samples(input_rate);
        for (offset, bad) in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX]
            .into_iter()
            .enumerate()
        {
            samples[input_rate / 4 + offset * FRAME_SIZE] = bad;
        }
        let (sender, receiver) = mpsc::channel();
        run_input_processor(
            PatternAudioInput::new(samples),
            MpscSink::new(sender),
            input_rate,
            TEST_SAMPLE_RATE,
            Some(DenoiseState::new()),
            InputProcessorState::default(),
        );
        let frames = receiver.try_iter().count();
        assert!(frames >= 94, "{input_rate} Hz sent {frames} of 100 frames");
    }
}
