//! Sounds of the app on real ALSA streams. The sound cards are pipes that ALSA's own plugins
//! write to, so the tests hear what a user would.
//!
//! ALSA reads its configuration once per process, so the tests rely on nextest running each
//! one in its own.

use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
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

/// What a card has played since the test last looked.
#[derive(Clone, Default)]
struct Heard(Arc<Mutex<Vec<f32>>>);

impl Heard {
    /// Listens on a new pipe for as long as the process runs. The pipe is also open for
    /// writing here, so a closed stream does not end it.
    fn on(pipe: PathBuf) -> Self {
        let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
        assert!(made.success());
        let mut pipe = fs::File::options()
            .read(true)
            .write(true)
            .open(pipe)
            .unwrap();
        let heard = Self::default();
        let samples = Arc::clone(&heard.0);
        std::thread::spawn(move || {
            let mut period = [0; PERIOD_BYTES];
            while pipe.read_exact(&mut period).is_ok() {
                let period = period.as_chunks::<4>().0.iter();
                let mut samples = samples.lock().unwrap();
                samples.extend(period.map(|sample| f32::from_ne_bytes(*sample)));
                drop(samples);
                // Five times as fast as a real card, which would let a test run for longer.
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        heard
    }

    fn wait_until(&self, condition: impl Fn(&[f32]) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !condition(&self.0.lock().unwrap()) {
            assert!(Instant::now() < deadline, "the card did not play this");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Waits for the silence that follows a sound and returns the sound's loudest sample.
    fn next_sound(&self) -> f32 {
        self.wait_until(|samples| {
            samples.iter().any(|&sample| sample != 0.0) && samples.ends_with(&[0.0; 4_800])
        });
        self.loudest()
    }

    fn loudest(&self) -> f32 {
        let mut samples = self.0.lock().unwrap();
        samples
            .drain(..)
            .fold(0.0, |peak, sample| sample.abs().max(peak))
    }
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
    let speakers = Heard::on(speakers_pipe);
    let headphones = Heard::on(headphones_pipe);
    let is_close = |heard: f32, level: f32| (heard / level - 1.0).abs() < 0.05;

    let runtime = Runtime::new().unwrap();
    let player = SoundPlayer::new(0.0);
    let play = |milliseconds| {
        let playing = runtime.block_on(player.play(sound(milliseconds)));
        playing.unwrap_or_else(|error| panic!("{}", error.message))
    };
    for (selected, volume, level) in [
        (None, 0.0, 0.5),
        (Some("alsa:headphones"), -20.0, 0.05),
        (Some("alsa:unplugged"), -20.0, 0.05),
        (Some("alsa:headphones"), 0.0, 0.5),
        (Some("Kopfhörer"), 0.0, 0.5),
        (None, -20.0, 0.05),
    ] {
        runtime.block_on(player.update_output_device(selected.map(String::from)));
        player.update_output_volume(volume);
        let _handle = play(100);

        let (used, unused) = if selected == Some("alsa:headphones") {
            (&headphones, &speakers)
        } else {
            (&speakers, &headphones)
        };
        let peak = used.next_sound();
        assert!(is_close(peak, level), "{selected:?} at {volume} dB: {peak}");
        assert_eq!(unused.loudest(), 0.0, "{selected:?} plays on both");
    }

    // The whole sound would take longer than the deadline.
    let handle = play(150 * 1_000);
    speakers.wait_until(|samples| samples.iter().any(|&sample| sample != 0.0));
    handle.cancel();
    speakers.next_sound();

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
