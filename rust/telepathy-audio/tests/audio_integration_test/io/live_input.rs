use crate::doubles::{PatternAudioInput, QueueSource, RecordingAudioOutput};
use bytes::{BufMut, Bytes, BytesMut};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_audio::io::{
    AudioInputBuilder, AudioInputHandle, AudioOutputBuilder, CodecBitrateMode, LiveInput,
    ProcessorEnd,
};
use telepathy_audio::sea::codec::file::SeaFileHeader;
use telepathy_audio::sea::{EncoderSettings, SeaDecoder, SeaEncoder};
use telepathy_audio::{FRAME_SIZE, RnnModel};

const TIMEOUT: Duration = Duration::from_secs(10);
const SAMPLE_RATE: u32 = 48_000;

#[test]
fn capture_switches_pcm_and_sea_on_the_next_frame() {
    let capture = Arc::new(LiveInput::default());
    let (_stream, advance, frames) = start_capture(&capture, 4);

    let pcm = frames.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(pcm[0], 0);
    assert_eq!(pcm.len(), 1 + FRAME_SIZE * 2);
    let samples = std::array::from_fn(|i| i16::from_le_bytes([pcm[1 + i * 2], pcm[2 + i * 2]]));

    for (mode, bits, effort) in [
        (CodecBitrateMode::Cbr, 2.0, 0),
        (CodecBitrateMode::Vbr, 5.5, 1),
    ] {
        capture.set_codec(Some((mode, bits, effort)));
        advance.send(()).unwrap();
        let encoded = sea_frame(
            samples,
            EncoderSettings {
                vbr: mode == CodecBitrateMode::Vbr,
                residual_bits: bits,
                vbr_residual_beam_width: effort,
                ..Default::default()
            },
        );
        assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), encoded);
    }

    capture.set_codec(None);
    advance.send(()).unwrap();
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), pcm);
    advance.send(()).unwrap();
    assert!(matches!(
        frames.recv_timeout(TIMEOUT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
}

#[test]
fn capture_can_enable_replace_and_disable_the_denoiser() {
    let capture = Arc::new(LiveInput::default());
    let (_stream, advance, frames) = start_capture(&capture, 10);

    let raw = frames.recv_timeout(TIMEOUT).unwrap();
    capture.set_denoise(Some(Arc::new(RnnModel::default())));
    advance.send(()).unwrap();
    let first_filtered = frames.recv_timeout(TIMEOUT).unwrap();
    assert_ne!(first_filtered, raw);

    let mut settled = first_filtered.clone();
    for _ in 0..6 {
        advance.send(()).unwrap();
        settled = frames.recv_timeout(TIMEOUT).unwrap();
    }
    assert_ne!(settled, first_filtered);

    capture.set_denoise(Some(Arc::new(RnnModel::default())));
    advance.send(()).unwrap();
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), first_filtered);

    capture.set_denoise(None);
    advance.send(()).unwrap();
    assert_eq!(frames.recv_timeout(TIMEOUT).unwrap(), raw);
    advance.send(()).unwrap();
}

#[test]
fn noise_suppression_preserves_the_negotiated_frame_rate() {
    for rate in [16_000, 24_000, 44_100, 96_000] {
        let capture = Arc::new(LiveInput::default());
        capture.set_denoise(Some(Arc::new(RnnModel::default())));
        let input = (0..SAMPLE_RATE * 2)
            .map(|i| (std::f32::consts::TAU * i as f32 / 80.0).sin() * 0.25)
            .collect();
        let host = MockAudioHost::new(
            PatternAudioInput::new(input),
            SAMPLE_RATE,
            MockAudioOutput,
            rate,
        );
        let (sent, frames) = mpsc::channel();
        let (finished, exit) = mpsc::channel();
        let _stream = AudioInputBuilder::new()
            .live(&capture)
            .output_sample_rate(rate)
            .callback(move |frame| sent.send(frame).unwrap())
            .on_exit(move |result| finished.send(result).unwrap())
            .build(&host)
            .unwrap();
        assert_eq!(
            exit.recv_timeout(TIMEOUT).unwrap().unwrap(),
            ProcessorEnd::DeviceEnded
        );
        let frames: Vec<_> = frames.try_iter().collect();
        assert_eq!(frames.len(), rate as usize * 2 / FRAME_SIZE, "{rate} Hz");
        assert!(
            frames
                .iter()
                .all(|frame| frame.len() == 1 + 2 * FRAME_SIZE && frame[0] == 0)
        );
        assert!(
            frames
                .iter()
                .any(|frame| frame[1..].iter().any(|byte| *byte != 0))
        );
    }
}

#[test]
fn tagged_playback_accepts_mixed_frames_and_counts_malformed_frames_as_loss() {
    let samples = std::array::from_fn(|i| (i as i16 - 240) * 60);
    let mut pcm = BytesMut::with_capacity(1 + FRAME_SIZE * 2);
    pcm.put_u8(0);
    for sample in samples {
        pcm.extend_from_slice(&sample.to_le_bytes());
    }
    let pcm = pcm.freeze();
    let sea = sea_frame(samples, EncoderSettings::default());
    let vbr = sea_frame(
        samples,
        EncoderSettings {
            residual_bits: 4.5,
            vbr: true,
            ..Default::default()
        },
    );
    let wrong_scale_factors = sea_frame(
        samples,
        EncoderSettings {
            scale_factor_bits: 3,
            ..Default::default()
        },
    );
    let mut trailing_data = BytesMut::from(sea.as_ref());
    trailing_data.put_u8(0);
    let invalid = [
        Bytes::new(),
        Bytes::from_static(&[2, 0]),
        pcm.slice(..pcm.len() - 1),
        sea.slice(..sea.len() - 1),
        trailing_data.freeze(),
        wrong_scale_factors,
    ];
    let expected_loss = invalid.len() * FRAME_SIZE;
    let source = QueueSource::new(
        invalid
            .into_iter()
            .chain([pcm.clone(), sea.clone(), vbr.clone(), pcm])
            .collect(),
    );
    let (output, played) = RecordingAudioOutput::new();
    let host = MockAudioHost::new(MockAudioInput::default(), SAMPLE_RATE, output, SAMPLE_RATE);
    let loss = Arc::new(AtomicUsize::new(0));
    let (finished, exit) = mpsc::channel();
    let _stream = AudioOutputBuilder::new()
        .tagged()
        .source(source)
        .loss_shared(&loss)
        .on_exit(move |result| finished.send(result).unwrap())
        .build(&host)
        .unwrap();

    assert_eq!(
        exit.recv_timeout(TIMEOUT).unwrap().unwrap(),
        ProcessorEnd::ChannelClosed
    );
    assert_eq!(loss.load(Ordering::Relaxed), expected_loss);
    let played = played.lock().unwrap();
    assert_eq!(played.len(), 4);
    assert_eq!(played[0], to_playback_samples(&samples));
    assert_eq!(played[1], to_playback_samples(&decode_sea(&sea)));
    assert_eq!(played[2], to_playback_samples(&decode_sea(&vbr)));
    assert_eq!(played[3], played[0]);
}

fn start_capture(
    control: &Arc<LiveInput>,
    frame_count: usize,
) -> (AudioInputHandle<()>, Sender<()>, Receiver<Bytes>) {
    let tone: Vec<f32> = (0..FRAME_SIZE)
        .map(|i| (std::f32::consts::TAU * i as f32 / 80.0).sin() * 0.25)
        .collect();
    let host = MockAudioHost::new(
        PatternAudioInput::new(tone.repeat(frame_count)),
        SAMPLE_RATE,
        MockAudioOutput,
        SAMPLE_RATE,
    );
    let (sent, frames) = mpsc::channel();
    let (advance, wait) = mpsc::channel();
    let stream = AudioInputBuilder::new()
        .live(control)
        .callback(move |frame| {
            if sent.send(frame).is_ok() {
                let _ = wait.recv();
            }
        })
        .build(&host)
        .unwrap();
    (stream, advance, frames)
}

fn sea_frame(samples: [i16; FRAME_SIZE], settings: EncoderSettings) -> Bytes {
    let mut encoder = SeaEncoder::new(1, SAMPLE_RATE, settings).unwrap();
    let mut encoded = BytesMut::new();
    encoder.encode_frame(samples, &mut encoded).unwrap();
    let mut tagged = BytesMut::with_capacity(encoded.len() + 1);
    tagged.put_u8(1);
    tagged.extend_from_slice(&encoded);
    tagged.freeze()
}

fn decode_sea(frame: &[u8]) -> [i16; FRAME_SIZE] {
    let mut decoder = SeaDecoder::new(SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: (frame.len() - 1) as u16,
        frames_per_chunk: FRAME_SIZE as u16,
        sample_rate: SAMPLE_RATE,
    })
    .unwrap();
    let mut samples = [0; FRAME_SIZE];
    decoder.decode_frame(&frame[1..], &mut samples).unwrap();
    samples
}

fn to_playback_samples(samples: &[i16; FRAME_SIZE]) -> Vec<f32> {
    let scale = 1.0 / i16::MAX as f32;
    samples
        .iter()
        .map(|sample| *sample as f32 * scale)
        .collect()
}
