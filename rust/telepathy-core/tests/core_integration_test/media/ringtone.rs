//! Converting a WAV file into the ringtone sent to a contact.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use telepathy_audio::FRAME_SIZE;
use telepathy_core::player::load_ringtone;

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("ringtone-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).expect("scratch directory");
        Self(dir)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A mono 16-bit 16 kHz WAV holding `length` samples of silence.
fn silent_wav(length: usize) -> Vec<u8> {
    let samples = vec![0u8; 2 * length];
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&16_000u32.to_le_bytes());
    wav.extend_from_slice(&32_000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples.len() as u32).to_le_bytes());
    wav.extend_from_slice(&samples);
    wav
}

/// Another user can prepare the directory the app is started from, for example
/// with a link named like a file the app would write there.
#[tokio::test]
async fn converting_a_ringtone_leaves_the_working_directory_alone() {
    let scratch = ScratchDir::new();
    let input = scratch.0.join("Morgendämmerung.wav");
    fs::write(&input, silent_wav(1_600)).unwrap();
    let linked = scratch.0.join("notes.txt");
    fs::write(&linked, "keep me").unwrap();
    let working = scratch.0.join("working");
    fs::create_dir(&working).unwrap();
    symlink(&linked, working.join("ringtone.sea")).unwrap();

    // The working directory belongs to the whole process. nextest runs each
    // test in its own.
    let original = std::env::current_dir().unwrap();
    std::env::set_current_dir(&working).unwrap();
    let converted = load_ringtone(input.to_str().unwrap().to_string()).await;
    std::env::set_current_dir(original).unwrap();

    let ringtone = converted.expect("the file converts");
    assert!(ringtone.starts_with(b"seac"), "the result is a SEA file");
    assert!(
        fs::read(&linked).unwrap() == b"keep me",
        "the conversion wrote through a link in the working directory"
    );
    let entries: Vec<_> = fs::read_dir(&working)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(
        entries,
        ["ringtone.sea"],
        "the conversion added a file to the working directory"
    );
}

/// The chunks the player accepts (`MAX_DECODED_SEA_FRAMES` in `player.rs`). A chunk of a
/// mono file holds `FRAME_SIZE` samples.
const LONGEST_PLAYABLE: usize = 6_000;

/// A contact that cannot play the ringtone rings with the default sound, and the user who
/// chose it would never know.
#[tokio::test]
async fn a_ringtone_too_long_to_play_is_refused_when_it_is_chosen() {
    let scratch = ScratchDir::new();
    let input = scratch.0.join("Ganze Sinfonie.wav");
    let path = input.to_str().unwrap().to_string();

    fs::write(&input, silent_wav(LONGEST_PLAYABLE * FRAME_SIZE)).unwrap();
    load_ringtone(path.clone())
        .await
        .expect("the longest ringtone that plays");

    fs::write(&input, silent_wav(LONGEST_PLAYABLE * FRAME_SIZE + 1)).unwrap();
    // `expect_err` would print the file.
    let Err(error) = load_ringtone(path).await else {
        panic!("one more chunk does not play");
    };
    assert!(
        error.message.contains("too long"),
        "the user learns why: {}",
        error.message
    );
}
