//! Sounds of the app on real ALSA streams. The sound cards are pipes that ALSA's own plugins
//! write to, so the tests hear what a user would.
//!
//! ALSA reads its configuration once per process, so the tests rely on nextest running each
//! one in its own.

use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;
use telepathy_core::player::SoundPlayer;
use tokio::runtime::Runtime;

/// The 10 ms of 48 kHz stereo in 32-bit float that cpal picks for a card that takes anything.
const PERIOD_BYTES: usize = 480 * 2 * 4;

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("sound-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).expect("scratch directory");
        Self(dir)
    }

    /// Makes ALSA use only the cards of this configuration.
    fn use_cards(&self, configuration: &str) {
        let path = self.0.join("alsa.conf");
        fs::write(&path, configuration).unwrap();
        // SAFETY: no other thread of this process has started yet.
        unsafe { std::env::set_var("ALSA_CONFIG_PATH", path) };
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Reads what a card plays from a new pipe, for as long as the process runs. The receiver
/// gets the samples of a sound once its stream is closed.
fn card_on(pipe: PathBuf) -> mpsc::Receiver<Vec<f32>> {
    let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    let (sender, sounds) = mpsc::channel();
    std::thread::spawn(move || {
        let mut pipe = fs::File::open(pipe).unwrap();
        let mut sound = Vec::new();
        let mut period = [0; PERIOD_BYTES];
        loop {
            // Five times as fast as a real card.
            std::thread::sleep(Duration::from_millis(2));
            let length = pipe.read(&mut period).unwrap();
            sound.extend_from_slice(&period[..length]);
            // cpal also opens a card to ask for its formats, which plays nothing.
            if length == 0 && !sound.is_empty() {
                let samples = sound.as_chunks::<4>().0.iter();
                let samples = samples.map(|sample| f32::from_ne_bytes(*sample));
                if sender.send(samples.collect()).is_err() {
                    return;
                }
                sound.clear();
            }
        }
    });
    sounds
}

/// A mono 16-bit 44.1 kHz WAV at half of the full level.
fn sound(milliseconds: usize) -> Vec<u8> {
    let samples = 16_384_i16.to_le_bytes().repeat(441 * milliseconds / 10);
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&44_100u32.to_le_bytes());
    wav.extend_from_slice(&88_200u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples.len() as u32).to_le_bytes());
    wav.extend_from_slice(&samples);
    wav
}

#[test]
fn a_sound_plays_on_the_selected_card_at_the_selected_volume() {
    let scratch = ScratchDir::new();
    let card = |name: &str| {
        let pipe = scratch.0.join(name);
        let card = format!(
            "pcm.!{name} {{
                type file
                slave.pcm {{ type null }}
                file \"{}\"
                format raw
                hint {{ show on description \"{name}\" }}
            }}\n",
            pipe.display()
        );
        (card, pipe)
    };
    let (speakers, speakers_pipe) = card("default");
    let (headphones, headphones_pipe) = card("headphones");
    scratch.use_cards(&format!("{speakers}{headphones}"));
    let speakers = card_on(speakers_pipe);
    let headphones = card_on(headphones_pipe);
    let deadline = Duration::from_secs(20);

    let runtime = Runtime::new().unwrap();
    let player = SoundPlayer::new(0.0);
    let play = |milliseconds| {
        let playing = runtime.block_on(player.play(sound(milliseconds)));
        playing.unwrap_or_else(|error| panic!("{}", error.message))
    };
    for (selected, volume, level) in [
        (None, 0.0, 0.5),
        (Some("alsa:headphones"), -20.0, 0.05),
        (Some("Kopfhörer"), 0.0, 0.5),
    ] {
        runtime.block_on(player.update_output_device(selected.map(String::from)));
        player.update_output_volume(volume);
        let _handle = play(100);

        let (used, unused) = if selected == Some("alsa:headphones") {
            (&headphones, &speakers)
        } else {
            (&speakers, &headphones)
        };
        let played = used.recv_timeout(deadline).expect("the card plays it");
        let loudest = played.iter().copied().fold(0.0, f32::max);
        assert!(
            (loudest / level - 1.0).abs() < 0.05,
            "{selected:?} at {volume} dB: {loudest}"
        );
        assert!(unused.try_recv().is_err(), "{selected:?} plays on both");
    }

    // The whole sound would take longer than the deadline.
    play(150 * 1_000).cancel();
    speakers.recv_timeout(deadline).expect("the sound ends");

    let error = runtime.block_on(player.play(b"RIFF".to_vec())).err();
    let message = error.expect("the file holds no sound").message;
    assert!(message.contains("too short"), "{message}");
}

#[test]
fn a_computer_without_a_sound_card_says_so() {
    let scratch = ScratchDir::new();
    scratch.use_cards("");
    let player = SoundPlayer::new(0.0);

    let played = Runtime::new().unwrap().block_on(player.play(sound(100)));

    let message = played.err().expect("no card can play it").message;
    assert!(message.contains("device error"), "{message}");
}
