//! Sounds on a scripted device, from the start of the stream to its end.

use crate::scripted_device::{Failure, ScriptedDevice};
use cpal::{DeviceId, SampleFormat};
use std::sync::Arc;
use std::time::Duration;
use telepathy_audio::Error;
use telepathy_audio::devices::{CpalAudioHost, DeviceDirection, DeviceError};
use telepathy_audio::error::{StreamDirection, StreamError, TaskError};
use telepathy_audio::player::AudioPlayer;

fn scripted_player(device: &ScriptedDevice) -> AudioPlayer {
    AudioPlayer::with_host(0.0, CpalAudioHost::from(device.host()))
}

/// A WAV file of interleaved 16-bit samples.
fn i16_wav(channels: u16, sample_rate: u32, samples: &[i16]) -> Vec<u8> {
    let block_align = channels * 2;
    let data_len = samples.len() as u32 * 2;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + data_len).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(channels.to_le_bytes());
    wav.extend(sample_rate.to_le_bytes());
    wav.extend((sample_rate * u32::from(block_align)).to_le_bytes());
    wav.extend(block_align.to_le_bytes());
    wav.extend(16_u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(data_len.to_le_bytes());
    wav.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
    wav
}

async fn wait_until(mut condition: impl FnMut() -> bool) -> bool {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .is_ok()
}

#[tokio::test]
async fn a_sound_plays_on_the_selected_device_or_else_on_the_default() {
    let selected: DeviceId = "custom:scripted".parse().unwrap();
    let gone: DeviceId = "custom:unplugged".parse().unwrap();
    let sound = i16_wav(1, 48_000, &[16_000; 480]);
    for (has_default, device_id, plays) in [
        (false, Some(selected), true),
        (false, Some(gone.clone()), false),
        (false, None, false),
        (true, Some(gone), true),
        (true, None, true),
    ] {
        let device = ScriptedDevice::new(2, 48_000, SampleFormat::F32);
        let host = if has_default {
            device.host()
        } else {
            device.host_without_default()
        };
        let player = AudioPlayer::with_host(0.0, CpalAudioHost::from(host.clone()));
        player.set_output_device(device_id.clone()).await;
        assert!(Arc::ptr_eq(&player.host(), &host));

        let started = player.play(sound.clone()).await;

        assert_eq!(
            device.is_open(),
            plays,
            "{device_id:?}, default: {has_default}"
        );
        match started {
            Ok(handle) => {
                // Lets the playback task end before the runtime does.
                handle.cancel();
                device.report(cpal::ErrorKind::DeviceNotAvailable);
            }
            Err(error) => assert!(
                matches!(error, Error::Device(DeviceError::NoOutputDevice)),
                "{error}"
            ),
        }
    }
}

#[tokio::test]
async fn a_device_that_refuses_a_sound_is_closed_and_the_caller_hears_why() {
    let device = ScriptedDevice::new(2, 48_000, SampleFormat::F32);
    let player = scripted_player(&device);
    let sound = i16_wav(1, 48_000, &[16_000; 96_000]);
    for refused in [
        Failure::ReadConfig,
        Failure::Build,
        Failure::Start,
        Failure::Crash,
    ] {
        device.set_failure(Some(refused));
        let error = player.play(sound.clone()).await.err().unwrap();
        let named = match &error {
            Error::Device(DeviceError::DefaultConfig {
                direction: DeviceDirection::Output,
                ..
            }) => Failure::ReadConfig,
            Error::Stream(StreamError::BuildOutputStream {
                config: Some(config),
                ..
            }) if config.sample_rate() == 48_000 => Failure::Build,
            Error::Stream(StreamError::Play {
                direction: StreamDirection::Output,
                ..
            }) => Failure::Start,
            Error::Task(TaskError::PlaybackInitChannelClosed) => Failure::Crash,
            other => panic!("{refused:?}: {other:?}"),
        };
        assert_eq!(named, refused);
        assert_eq!(
            error.to_string().ends_with("used by another app"),
            refused != Failure::Crash,
            "{error}"
        );
        assert!(!device.is_open(), "{refused:?}");
    }

    device.set_failure(None);
    let handle = player.play(sound).await.unwrap();
    assert!(wait_until(|| device.play::<f32>(480)[959] > 0.4).await);
    handle.cancel();
    device.report(cpal::ErrorKind::DeviceNotAvailable);
}

/// The app can close during a sound. Its runtime then waits for the thread that reads the
/// sound, which itself waits for a device that is closed.
#[test]
fn a_runtime_can_end_during_a_sound() {
    let device = ScriptedDevice::new(2, 48_000, SampleFormat::F32);
    let sound = i16_wav(1, 48_000, &[16_000; 96_000]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        scripted_player(&device).play(sound).await.unwrap();
        assert!(wait_until(|| device.play::<f32>(480)[959] > 0.4).await);
    });

    let (ended, runtime_end) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drop(runtime);
        ended.send(()).unwrap();
    });

    assert!(runtime_end.recv_timeout(Duration::from_secs(10)).is_ok());
    assert!(!device.is_open());
}

/// A device that is gone never runs the callback again, so nothing else can end
/// the fade or make room in the ring.
#[tokio::test]
async fn a_lost_device_ends_the_sound_and_closes_its_stream() {
    for cancel_first in [false, true] {
        let device = ScriptedDevice::new(2, 48_000, SampleFormat::F32);
        let sound = i16_wav(1, 48_000, &[16_000; 96_000]);
        let handle = scripted_player(&device).play(sound).await.unwrap();
        assert!(wait_until(|| device.play::<f32>(480)[959] > 0.4).await);

        if cancel_first {
            handle.cancel();
        }
        device.report(cpal::ErrorKind::DeviceNotAvailable);
        let closed = wait_until(|| !device.is_open()).await;
        // Otherwise a writer that still waits for room keeps the runtime alive.
        handle.cancel();

        assert!(
            closed,
            "the stream of a lost device stays open, canceled first: {cancel_first}"
        );
    }
}

#[tokio::test]
async fn a_report_from_a_running_device_keeps_the_sound_playing() {
    let device = ScriptedDevice::new(2, 48_000, SampleFormat::F32);
    let sound = i16_wav(1, 48_000, &[16_000; 96_000]);
    let handle = scripted_player(&device).play(sound).await.unwrap();
    assert!(wait_until(|| device.play::<f32>(480)[959] > 0.4).await);

    for kind in [
        cpal::ErrorKind::Xrun,
        cpal::ErrorKind::RealtimeDenied,
        cpal::ErrorKind::DeviceChanged,
    ] {
        device.report(kind);
        // Longer than the cancel fade.
        assert!(
            device.play::<f32>(480)[959] > 0.4,
            "{kind:?} ended the sound"
        );
    }

    handle.cancel();
    assert!(wait_until(|| device.play::<f32>(480)[959] == 0.0).await);
    assert!(wait_until(|| !device.is_open()).await);
}

/// Reads frames one at a time until the first one at full level, so what follows is
/// steady.
async fn play_until(device: &ScriptedDevice, level: f32) {
    let reached = wait_until(|| (0..480).any(|_| (device.play::<f32>(1)[0] - level).abs() < 1e-3));
    assert!(reached.await, "the sound never reached {level}");
}

/// The fade of audio-3 as the device gets it, over 60 frames whatever the callback
/// size is.
#[tokio::test]
async fn a_canceled_sound_ramps_down_from_its_last_frame_to_silence() {
    for callback_frames in [1, 7, 480] {
        let device = ScriptedDevice::new(2, 48_000, SampleFormat::F32);
        // Left and right differ, so a fade that mixes them up shows.
        let samples = [16_384, -8_192].repeat(96_000);
        let sound = i16_wav(2, 48_000, &samples);
        let handle = scripted_player(&device).play(sound).await.unwrap();
        play_until(&device, 0.5).await;

        handle.cancel();
        let mut faded = Vec::new();
        let silent = wait_until(|| {
            faded.extend(device.play::<f32>(callback_frames));
            faded.ends_with(&[0.0, 0.0])
        });
        assert!(silent.await);

        let frames = faded.as_chunks::<2>().0;
        let start = frames.iter().position(|frame| frame[0] < 0.4999).unwrap();
        for (step, frame) in frames[start..].iter().enumerate() {
            let gain = (1.0 - (step + 1) as f32 / 60.0).max(0.0);
            assert!(
                (frame[0] - 0.5 * gain).abs() < 1e-3 && (frame[1] + 0.25 * gain).abs() < 1e-3,
                "step {step} in callbacks of {callback_frames}: {frame:?}, gain {gain}"
            );
        }
        assert!(wait_until(|| !device.is_open()).await);
    }
}

#[tokio::test]
async fn a_sound_keeps_the_volume_it_started_with_and_ends_by_itself() {
    const FRAMES: usize = 24_000;
    let device = ScriptedDevice::new(3, 48_000, SampleFormat::F32);
    let player = scripted_player(&device);
    player.set_volume(-20.0);
    for refused in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        player.set_volume(refused);
    }
    let sound = i16_wav(2, 48_000, &[16_384, -8_192].repeat(FRAMES));
    let _handle = player.play(sound).await.unwrap();

    let mut played: Vec<[f32; 3]> = Vec::new();
    let ended = wait_until(|| {
        if device.is_open() {
            played.extend(device.play::<f32>(480).as_chunks::<3>().0);
        }
        if played.last().is_some_and(|frame| frame[0] > 0.0) {
            player.set_volume(0.0);
        }
        !device.is_open()
    });
    assert!(
        ended.await,
        "the stream stays open after the end of the sound"
    );

    // A third output channel repeats the first one.
    let steady = [0.05, -0.025, 0.05];
    let is_steady = |frame: &&[f32; 3]| {
        frame
            .iter()
            .zip(steady)
            .all(|(sample, level)| (sample - level).abs() < 1e-4)
    };
    // The first and last hundredth of a sound fade. A frame repeats while the ring is
    // empty, so only the steps between frames are known.
    let fade = FRAMES / 100;
    let steady_frames = played.iter().filter(is_steady).count();
    assert!(
        steady_frames >= FRAMES - 2 * fade,
        "{steady_frames} frames at full level"
    );
    let largest_step = played
        .windows(2)
        .map(|pair| (pair[1][0] - pair[0][0]).abs())
        .fold(0.0, f32::max);
    assert!(
        largest_step <= 1.01 * steady[0] / fade as f32,
        "a step of {largest_step} clicks"
    );
    assert_eq!(played.last().unwrap(), &[0.0; 3]);
}
