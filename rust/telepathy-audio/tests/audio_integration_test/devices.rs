//! The platform's audio host, mostly on a scripted device.

use crate::scripted_device::{Failure, ScriptedDevice};
use atomic_float::AtomicF32;
use bytes::Bytes;
use cpal::{FromSample, SampleFormat, SizedSample, Stream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use telepathy_audio::adapters::{MpscSink, MpscSource};
use telepathy_audio::devices::{AudioHost, CpalAudioHost, DeviceDirection, DeviceError};
use telepathy_audio::io::{
    AudioDataSource, AudioInputBuilder, AudioOutputBuilder, AudioOutputHandle, CodecBitrateMode,
};
use telepathy_audio::{ConfigError, Error, FRAME_SIZE, ProcessingError};

/// Samples in the fade around an underrun, 1 ms at 48 kHz.
const TRANSITION_LENGTH: usize = 48;

#[test]
fn a_text_that_is_no_device_id_is_refused_in_both_directions() {
    const NO_ID: &str = "this-is-not-a-cpal-device-id";
    let host = CpalAudioHost::new();

    for (wanted, error) in [
        (
            DeviceDirection::Input,
            host.input_sample_rate(Some(NO_ID)).err(),
        ),
        (
            DeviceDirection::Input,
            host.open_input(Some(NO_ID), None).err(),
        ),
        (
            DeviceDirection::Output,
            host.open_output(Some(NO_ID), None).err(),
        ),
    ] {
        match error {
            Some(DeviceError::InvalidDeviceId { direction, id, .. }) => {
                assert_eq!((direction, id.as_str()), (wanted, NO_ID));
            }
            other => panic!("{wanted}: expected InvalidDeviceId, got {other:?}"),
        }
    }
}

#[test]
fn the_id_of_a_missing_device_is_reported_in_both_directions() {
    // The prefix must be that of the platform's host, so that the ID is valid and only the
    // device is missing.
    let missing = format!(
        "{}:00000000-0000-0000-0000-000000000000",
        cpal::default_host().id()
    );
    let host = CpalAudioHost::new();

    for (wanted, error) in [
        (
            DeviceDirection::Input,
            host.input_sample_rate(Some(&missing)).err(),
        ),
        (
            DeviceDirection::Input,
            host.open_input(Some(&missing), None).err(),
        ),
        (
            DeviceDirection::Output,
            host.open_output(Some(&missing), None).err(),
        ),
    ] {
        match error {
            Some(DeviceError::DeviceNotFound { direction, id }) => {
                assert_eq!((direction, &id), (wanted, &missing));
            }
            other => panic!("{wanted}: expected DeviceNotFound, got {other:?}"),
        }
    }
}

/// Waits for a processor thread to catch up with what the test did.
fn wait_until(mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        if Instant::now() > deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(1));
    }
    true
}

/// Drivers choose how much audio one callback delivers. A resampler asks for as many
/// samples as 10 ms take at the device's rate.
#[test]
fn capture_delivers_all_audio_for_every_device_rate_and_callback_size() {
    let mut failures = Vec::new();
    for (device_rate, callback_frames) in [
        (48_000, 128),
        (48_000, 4_096),
        (48_000, 8_192),
        (44_100, 4_410),
        (192_000, 1_400),
        (192_000, 8_192),
        (384_000, 480),
    ] {
        let device = ScriptedDevice::new(2, device_rate, SampleFormat::F32);
        let (sender, receiver) = mpsc::channel();
        let input = AudioInputBuilder::new()
            .output_sample_rate(48_000)
            .sink(MpscSink::new(sender))
            .build(&CpalAudioHost::from(device.host()))
            .unwrap();

        let mut captured = 0;
        let mut frames = 0;
        let mut last_frame = Bytes::new();
        let mut kept_up = true;
        while kept_up && captured < device_rate as usize {
            // The first channel is captured, and the second must not leak into it.
            device.capture::<f32>(&mut [0.25, -0.5].repeat(callback_frames));
            captured += callback_frames;
            // The resampler holds back at most two of its frames.
            let expected = (captured * 100 / device_rate as usize).saturating_sub(2);
            kept_up = wait_until(|| {
                for frame in receiver.try_iter() {
                    frames += 1;
                    last_frame = frame;
                }
                frames >= expected
            });
        }
        drop(input);

        let level = last_frame
            .as_chunks::<2>()
            .0
            .iter()
            .map(|sample| i16::from_ne_bytes(*sample) as f32 / i16::MAX as f32)
            .fold(0.0, f32::max);
        if !kept_up || (level - 0.25).abs() > 0.01 {
            failures.push((device_rate, callback_frames, frames, level));
        }
    }
    assert!(
        failures.is_empty(),
        "audio was lost at (rate, callback size, frames sent, level): {failures:?}"
    );
}

/// The output ring has to absorb the same burst at every device rate.
#[test]
fn playback_absorbs_a_burst_of_frames_at_every_device_rate() {
    for device_rate in [44_100, 48_000, 96_000, 192_000, 384_000] {
        let device = ScriptedDevice::new(2, device_rate, SampleFormat::F32);
        let loss = Arc::new(AtomicUsize::new(0));
        let (sender, receiver) = mpsc::channel();
        let (ended, processor_end) = mpsc::channel();
        let output = AudioOutputBuilder::new()
            .source(MpscSource::new(receiver))
            .sample_rate(16_000)
            .loss_shared(&loss)
            .on_exit(move |end| ended.send(end.is_ok()).unwrap())
            .build(&CpalAudioHost::from(device.host()))
            .unwrap();
        // Four frames are 120 ms at 16 kHz.
        for _ in 0..4 {
            sender.send(Bytes::from(vec![0; FRAME_SIZE * 2])).unwrap();
        }
        drop(sender);
        assert!(processor_end.recv_timeout(Duration::from_secs(5)).unwrap());

        assert_eq!(loss.load(Relaxed), 0, "samples lost at {device_rate} Hz");
        drop(output);
    }
}

/// Plays `samples` through a stereo device until the source closes, so all of them
/// are in the ring when this returns.
fn open_playback(device: &ScriptedDevice, samples: &[i16]) -> AudioOutputHandle<Stream> {
    let (sender, receiver) = mpsc::channel();
    let (ended, processor_end) = mpsc::channel();
    let output = AudioOutputBuilder::new()
        .source(MpscSource::new(receiver))
        .on_exit(move |end| ended.send(end.is_ok()).unwrap())
        .build(&CpalAudioHost::from(device.host()))
        .unwrap();
    for frame in samples.as_chunks::<FRAME_SIZE>().0 {
        let bytes: Vec<u8> = frame
            .iter()
            .flat_map(|sample| sample.to_ne_bytes())
            .collect();
        sender.send(Bytes::from(bytes)).unwrap();
    }
    drop(sender);
    assert!(processor_end.recv_timeout(Duration::from_secs(5)).unwrap());
    output
}

#[test]
fn playback_fades_in_and_out_around_an_underrun() {
    const LEVEL: f32 = 0.5;
    let device = ScriptedDevice::new(2, 48_000, SampleFormat::F32);
    let samples = [(LEVEL * i16::MAX as f32).round() as i16; FRAME_SIZE];
    let _output = open_playback(&device, &samples);

    // Half a cosine period, from 0 to 1 over the fade.
    let rise = |step: usize, steps: usize| {
        let phase = step as f32 / steps as f32 * std::f32::consts::PI;
        0.5 - 0.5 * phase.cos()
    };
    let fade = TRANSITION_LENGTH;
    let expected: Vec<f32> = (1..=fade)
        .map(|step| LEVEL * rise(step, fade))
        .chain(std::iter::repeat_n(LEVEL, FRAME_SIZE - fade))
        .chain((1..=fade).map(|step| LEVEL * (1.0 - rise(step, fade))))
        .chain(std::iter::repeat_n(0.0, 100))
        .collect();

    // The first callback ends inside the steady part, and the second one runs dry.
    let mut played = device.play::<f32>(300);
    played.extend(device.play::<f32>(expected.len() - 300));
    for (index, (frame, expected)) in played.as_chunks::<2>().0.iter().zip(expected).enumerate() {
        assert!(
            (frame[0] - expected).abs() < 1e-3,
            "frame {index}: {frame:?}, not {expected}"
        );
        assert_eq!(
            frame[0], frame[1],
            "frame {index} differs between the channels"
        );
    }
    assert!(device.play::<f32>(100).iter().all(|&sample| sample == 0.0));
}

#[test]
fn playback_recovers_after_silence_and_plays_a_boxed_source() {
    let device = ScriptedDevice::new(1, 48_000, SampleFormat::F32);
    let (sender, receiver) = mpsc::channel();
    let source: Box<dyn AudioDataSource> = Box::new(MpscSource::new(receiver));
    let _output = AudioOutputBuilder::new()
        .source(source)
        .build(&CpalAudioHost::from(device.host()))
        .unwrap();
    let frame: Bytes = 16_384_i16.to_ne_bytes().repeat(FRAME_SIZE).into();

    for talkspurt in 0..3 {
        sender.send(frame.clone()).unwrap();
        let mut heard = 0;
        let ended = wait_until(|| {
            let played = device.play::<f32>(FRAME_SIZE);
            heard += played.iter().filter(|&&sample| sample > 0.49).count();
            heard > 0 && played.iter().all(|&sample| sample == 0.0)
        });
        assert!(ended, "talkspurt {talkspurt} was not heard to its end");
        // The rest of the frame is the fade in.
        assert!(heard >= FRAME_SIZE - TRANSITION_LENGTH, "{heard} samples");
    }
}

/// A callback shorter than the fade must still reach the full level or silence.
#[test]
fn playback_shortens_a_fade_to_what_the_callback_has_room_for() {
    let device = ScriptedDevice::new(1, 48_000, SampleFormat::F32);
    let _output = open_playback(&device, &[16_384; FRAME_SIZE]);

    let start = device.play::<f32>(10);
    assert!(
        start[0] < 0.05 && (start[9] - 0.5).abs() < 1e-3,
        "{start:?}"
    );
    assert!(
        device
            .play::<f32>(FRAME_SIZE - 10)
            .iter()
            .all(|sample| (sample - 0.5).abs() < 1e-3)
    );
    let end = device.play::<f32>(10);
    assert!(end[0] > 0.45 && end[9].abs() < 1e-3, "{end:?}");
}

#[test]
fn every_sample_format_plays_and_captures_at_the_same_level() {
    fn check<T>()
    where
        T: SizedSample + FromSample<f32> + PartialEq + std::fmt::Debug,
    {
        let half = i16::MAX / 2 + 1;
        let device = ScriptedDevice::new(2, 48_000, T::FORMAT);
        let output = open_playback(&device, &[half; FRAME_SIZE]);
        let played = device.play::<T>(FRAME_SIZE + 200);
        let expected = T::from_sample(half as f32 / i16::MAX as f32);
        assert_eq!(played[FRAME_SIZE], expected, "{:?}", T::FORMAT);
        assert_eq!(*played.last().unwrap(), T::EQUILIBRIUM, "{:?}", T::FORMAT);
        drop(output);

        let (sender, receiver) = mpsc::channel();
        let (failed, errors) = mpsc::channel();
        let input = AudioInputBuilder::new()
            .sink(MpscSink::new(sender))
            .on_error(move |error| failed.send(error.kind()).unwrap())
            .build(&CpalAudioHost::from(device.host()))
            .unwrap();
        let frame = [T::from_sample(0.5), T::from_sample(-0.25)];
        device.capture(&mut frame.repeat(FRAME_SIZE));
        let captured = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
        for sample in captured.as_chunks::<2>().0 {
            let sample = i16::from_ne_bytes(*sample);
            assert!((sample - half).abs() <= 1, "{:?}: {sample}", T::FORMAT);
        }
        device.report(cpal::ErrorKind::DeviceNotAvailable);
        assert_eq!(errors.try_recv(), Ok(cpal::ErrorKind::DeviceNotAvailable));
        drop(input);
    }
    check::<i8>();
    check::<i16>();
    check::<i32>();
    check::<i64>();
    check::<u8>();
    check::<u16>();
    check::<u32>();
    check::<u64>();
    check::<f32>();
    check::<f64>();
}

#[test]
fn a_sample_format_without_a_conversion_is_refused() {
    let device = ScriptedDevice::new(2, 48_000, SampleFormat::I24);
    let host = CpalAudioHost::from(device.host());

    for (direction, error) in [
        (DeviceDirection::Input, host.open_input(None, None).err()),
        (DeviceDirection::Output, host.open_output(None, None).err()),
    ] {
        assert!(
            matches!(
                error,
                Some(DeviceError::UnsupportedSampleFormat {
                    direction: refused,
                    sample_format: SampleFormat::I24,
                }) if refused == direction
            ),
            "{direction}: {error:?}"
        );
    }
    assert!(!device.is_open());
}

#[test]
fn a_listed_device_can_be_opened_by_its_id() {
    let device = ScriptedDevice::new(2, 44_100, SampleFormat::F32);
    let host = CpalAudioHost::from(device.host());

    let listed = host.list_all_devices().unwrap();
    assert_eq!(listed.input_devices, listed.output_devices);
    let [info] = &listed.input_devices[..] else {
        panic!("one device: {listed:?}");
    };
    assert_eq!(info.name, "Scripted device");
    assert_eq!(host.input_sample_rate(Some(&info.id)).unwrap(), 44_100);

    let (_, rate, stream) = host.open_output(Some(&info.id), None).unwrap();
    assert_eq!(rate, 44_100);
    assert!(device.is_open());
    drop(stream);
    assert!(!device.is_open());
}

/// Opens a stream like the app does and returns why it could not.
fn open_error(host: &CpalAudioHost, direction: DeviceDirection) -> Option<DeviceError> {
    let error = match direction {
        DeviceDirection::Input => AudioInputBuilder::new().callback(|_| ()).build(host).err(),
        DeviceDirection::Output => AudioOutputBuilder::new()
            .source(MpscSource::new(mpsc::channel().1))
            .build(host)
            .err(),
    };
    error.map(|error| match error {
        Error::Device(error) => error,
        other => panic!("{direction}: {other}"),
    })
}

#[test]
fn a_device_that_refuses_a_stream_is_closed_and_the_error_names_the_refused_call() {
    for sample_format in [
        SampleFormat::I8,
        SampleFormat::I16,
        SampleFormat::I32,
        SampleFormat::I64,
        SampleFormat::U8,
        SampleFormat::U16,
        SampleFormat::U32,
        SampleFormat::U64,
        SampleFormat::F32,
        SampleFormat::F64,
    ] {
        let device = ScriptedDevice::new(2, 44_100, sample_format);
        let host = CpalAudioHost::from(device.host());
        for (refused, is_input) in [Failure::ReadConfig, Failure::Build, Failure::Start]
            .into_iter()
            .flat_map(|refused| [(refused, true), (refused, false)])
        {
            let direction = if is_input {
                DeviceDirection::Input
            } else {
                DeviceDirection::Output
            };
            device.set_failure(Some(refused));
            let error = open_error(&host, direction).expect("the device refuses");

            let (named, reason) = match &error {
                DeviceError::DefaultConfig {
                    direction: named,
                    source,
                } if *named == direction => (Failure::ReadConfig, source),
                DeviceError::BuildInputStream { config, source } if is_input => {
                    assert_eq!(config.unwrap().sample_rate, 44_100);
                    (Failure::Build, source)
                }
                DeviceError::BuildOutputStream { config, source } if !is_input => {
                    assert_eq!(config.unwrap().sample_rate, 44_100);
                    (Failure::Build, source)
                }
                DeviceError::StreamPlay {
                    direction: named,
                    source,
                } if *named == direction => (Failure::Start, source),
                other => panic!("{sample_format} {direction} {refused:?}: {other:?}"),
            };
            assert_eq!(named, refused, "{sample_format} {direction}");
            assert_eq!(reason.kind(), cpal::ErrorKind::DeviceBusy);
            assert!(!device.is_open(), "{sample_format} {direction} {refused:?}");

            device.set_failure(None);
            assert!(open_error(&host, direction).is_none(), "the next try works");
        }
    }
}

#[test]
fn a_failed_question_to_the_system_names_what_was_asked() {
    let device = ScriptedDevice::new(2, 48_000, SampleFormat::F32);
    let host = CpalAudioHost::from(device.host());

    device.set_failure(Some(Failure::List(0)));
    let error = host.list_all_devices().unwrap_err();
    assert!(matches!(error, DeviceError::EnumerateInput(_)), "{error}");
    device.set_failure(Some(Failure::List(1)));
    let error = host.list_all_devices().unwrap_err();
    assert!(matches!(error, DeviceError::EnumerateOutput(_)), "{error}");
    device.set_failure(Some(Failure::ReadConfig));
    let error = host.input_sample_rate(None).unwrap_err();
    assert!(
        matches!(
            error,
            DeviceError::DefaultConfig {
                direction: DeviceDirection::Input,
                ..
            }
        ),
        "{error}"
    );

    let host = CpalAudioHost::from(device.host_without_default());
    for wanted in [DeviceDirection::Input, DeviceDirection::Output] {
        let error = open_error(&host, wanted);
        assert!(
            matches!(error, Some(DeviceError::NoDefaultDevice { direction }) if direction == wanted),
            "{wanted}: {error:?}"
        );
    }
}

#[test]
fn a_stream_with_a_missing_or_impossible_setting_leaves_the_device_alone() {
    let device = ScriptedDevice::new(2, 48_000, SampleFormat::F32);
    let host = CpalAudioHost::from(device.host());

    // A device that was asked would answer with its own error.
    device.set_failure(Some(Failure::Build));
    let error = AudioInputBuilder::default().build(&host).err();
    assert!(
        matches!(error, Some(Error::Config(ConfigError::MissingDataSink))),
        "{error:?}"
    );
    let error = AudioOutputBuilder::default().build(&host).err();
    assert!(
        matches!(error, Some(Error::Config(ConfigError::MissingDataSource))),
        "{error:?}"
    );
    device.set_failure(None);

    let error = AudioInputBuilder::new()
        .callback(|_| ())
        .codec(CodecBitrateMode::Cbr, 9.0)
        .build(&host)
        .err();
    assert!(
        matches!(error, Some(Error::Processing(ProcessingError::Codec(_)))),
        "{error:?}"
    );
    assert!(!device.is_open());
}

#[test]
fn a_stream_uses_the_volume_and_threshold_it_was_built_with() {
    const FRAMES: usize = 60;
    let device = ScriptedDevice::new(1, 48_000, SampleFormat::F32);
    let host = CpalAudioHost::from(device.host());
    // The level of 0.25 is 8,192, and silence is cut after 40 frames.
    for (volume, threshold, level, sent) in [
        (1.0, 0.0, 8_192, FRAMES),
        (0.5, 0.0, 4_096, FRAMES),
        (1.0, 8_000.0, 8_192, FRAMES),
        (1.0, 8_400.0, 8_192, 40),
        (2.0, 8_400.0, 16_384, FRAMES),
    ] {
        let (sender, receiver) = mpsc::channel();
        let heard = Arc::new(AtomicF32::new(0.0));
        let input = AudioInputBuilder::new()
            .volume(volume)
            .rms_threshold(threshold)
            .rms_shared(&heard)
            .sink(MpscSink::new(sender))
            .build(&host)
            .unwrap();
        for _ in 0..FRAMES {
            device.capture(&mut [0.25_f32; FRAME_SIZE]);
            assert!(wait_until(|| heard.swap(0.0, Relaxed) > 0.0));
        }
        drop(input);
        let frames: Vec<Bytes> = receiver.iter().collect();

        assert_eq!(frames.len(), sent, "volume {volume}, threshold {threshold}");
        let sample = i16::from_ne_bytes([frames[0][0], frames[0][1]]);
        assert!((sample - level).abs() <= 1, "volume {volume}: {sample}");
    }

    let (sender, receiver) = mpsc::channel();
    let (ended, processor_end) = mpsc::channel();
    let (failed, errors) = mpsc::channel();
    let _output = AudioOutputBuilder::new()
        .volume(0.5)
        .source(MpscSource::new(receiver))
        .on_error(move |error| failed.send(error.kind()).unwrap())
        .on_exit(move |end| ended.send(end.is_ok()).unwrap())
        .build(&host)
        .unwrap();
    let frame = 16_384_i16.to_ne_bytes().repeat(FRAME_SIZE);
    sender.send(Bytes::from(frame)).unwrap();
    drop(sender);
    assert!(processor_end.recv_timeout(Duration::from_secs(5)).unwrap());
    let played = device.play::<f32>(FRAME_SIZE);
    assert!((played[FRAME_SIZE - 1] - 0.25).abs() < 1e-3);
    device.report(cpal::ErrorKind::DeviceNotAvailable);
    assert_eq!(errors.try_recv(), Ok(cpal::ErrorKind::DeviceNotAvailable));
}
