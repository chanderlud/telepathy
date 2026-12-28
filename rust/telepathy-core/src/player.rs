#[cfg(not(target_family = "wasm"))]
use crate::internal::media::check_ringtone;
use crate::types::DartError;
#[cfg(not(target_family = "wasm"))]
use std::path::Path;
use std::sync::Arc;
use telepathy_audio::Host;
use telepathy_audio::player::{AudioPlayer, SoundHandle, wav_to_sea};
#[cfg(not(target_family = "wasm"))]
use tokio::fs::File;
#[cfg(not(target_family = "wasm"))]
use tokio::io::AsyncReadExt;

/// Input WAV files may be larger than their encoded ringtone, but must remain bounded.
#[cfg(not(target_family = "wasm"))]
const MAX_RINGTONE_WAV_LENGTH: u64 = 32 * 1024 * 1024;

#[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(opaque))]
pub struct SoundPlayer(AudioPlayer);

impl SoundPlayer {
    /// `output_volume` is in decibels. 0 dB is unity gain.
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn new(output_volume: f32) -> SoundPlayer {
        SoundPlayer(AudioPlayer::new(output_volume))
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn host(&self) -> Arc<Host> {
        self.0.host()
    }

    /// Plays a WAV or SEA file, whichever its header shows.
    pub async fn play(&self, bytes: Vec<u8>) -> Result<FlutterSoundHandle, DartError> {
        let handle = self
            .0
            .play(bytes)
            .await
            .map_err(|e| DartError::from(e.to_string()))?;
        Ok(FlutterSoundHandle(handle))
    }

    /// `volume` is in decibels.
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn update_output_volume(&self, volume: f32) {
        self.0.set_volume(volume);
    }

    /// `None` or an ID that cannot be parsed selects the default device.
    pub async fn update_output_device(&self, device_id: Option<String>) {
        let parsed_id = device_id.and_then(|id| id.parse().ok());
        self.0.set_output_device(parsed_id).await;
    }
}

#[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(opaque))]
pub struct FlutterSoundHandle(SoundHandle);

impl FlutterSoundHandle {
    /// Fades the sound out, which prevents clicks.
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn cancel(&self) {
        self.0.cancel();
    }
}

/// Converts a WAV file to the SEA file that is sent to contacts as a ringtone. The caller
/// stores the returned bytes.
#[cfg(not(target_family = "wasm"))]
pub async fn load_ringtone(path: String) -> Result<Vec<u8>, DartError> {
    let path = Path::new(&path);

    let is_wav = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("wav"));
    if !is_wav {
        return Err("Unsupported file type".to_string().into());
    }

    let file_length = tokio::fs::metadata(path)
        .await
        .map_err(|error| error.to_string())?
        .len();
    if file_length > MAX_RINGTONE_WAV_LENGTH {
        return Err("Ringtone file is too large".to_string().into());
    }

    let input_file = File::open(path).await.map_err(|error| error.to_string())?;
    let mut wav_bytes = Vec::with_capacity(file_length as usize);
    input_file
        .take(MAX_RINGTONE_WAV_LENGTH + 1)
        .read_to_end(&mut wav_bytes)
        .await
        .map_err(|error| error.to_string())?;
    if wav_bytes.len() as u64 > MAX_RINGTONE_WAV_LENGTH {
        return Err("Ringtone file is too large".to_string().into());
    }
    let sea_bytes = wav_to_sea(wav_bytes, 5_f32)
        .await
        .map_err(|error| error.to_string())?;
    // Whatever is returned here is accepted by `set_custom_ringtone`, so the
    // frontend can store it before switching to it.
    check_ringtone(&sea_bytes)?;

    Ok(sea_bytes)
}

/// WASM stub for load_ringtone, which needs a file path to read from.
#[cfg(target_family = "wasm")]
pub async fn load_ringtone(_path: String) -> Result<Vec<u8>, DartError> {
    Err("Custom ringtones are not supported in the browser"
        .to_string()
        .into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use tokio::fs::File;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::sleep;

    fn scratch_file(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("{}-{name}", uuid::Uuid::new_v4()))
    }

    async fn load_error(path: &Path) -> String {
        load_ringtone(path.to_str().unwrap().into())
            .await
            .expect_err("the file holds no audio")
            .message
    }

    /// The Windows file picker offers these files too.
    #[tokio::test]
    async fn a_ringtone_can_have_an_upper_case_extension() {
        for (name, is_wav) in [
            ("KLINGELN.WAV", true),
            ("Klingeln.Wav", true),
            ("klingeln.wav", true),
            ("klingeln.wave", false),
            ("wav", false),
        ] {
            let path = scratch_file(name);
            std::fs::write(&path, b"RIFF").unwrap();
            let error = load_error(&path).await;
            std::fs::remove_file(&path).unwrap();
            assert_eq!(error != "Unsupported file type", is_wav, "{name}: {error}");
        }
    }

    #[tokio::test]
    async fn only_a_file_above_the_limit_is_too_large() {
        let path = scratch_file("silence.wav");
        let file = std::fs::File::create(&path).unwrap();
        for (length, too_large) in [
            (MAX_RINGTONE_WAV_LENGTH, false),
            (MAX_RINGTONE_WAV_LENGTH + 1, true),
        ] {
            file.set_len(length).unwrap();
            let error = load_error(&path).await;
            assert_eq!(error == "Ringtone file is too large", too_large, "{error}");
        }
        std::fs::remove_file(&path).unwrap();
        assert_eq!(MAX_RINGTONE_WAV_LENGTH, 33_554_432);
    }

    /// The size of a pipe is reported as zero, so only the bytes that were read count.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_that_grows_while_it_is_read_is_bounded_too() {
        for (length, too_large) in [
            (MAX_RINGTONE_WAV_LENGTH, false),
            (MAX_RINGTONE_WAV_LENGTH + 2, true),
        ] {
            let path = scratch_file("pipe.wav");
            let made = std::process::Command::new("mkfifo").arg(&path).status();
            assert!(made.unwrap().success());
            let writer = std::thread::spawn({
                let path = path.clone();
                move || {
                    use std::io::Write;
                    let mut pipe = std::fs::File::options().write(true).open(path).unwrap();
                    let _ = pipe.write_all(&vec![0; length as usize]);
                }
            });
            let error = load_error(&path).await;
            writer.join().unwrap();
            std::fs::remove_file(&path).unwrap();
            assert_eq!(error == "Ringtone file is too large", too_large, "{error}");
        }
    }

    #[ignore]
    #[tokio::test]
    async fn test_player() {
        let mut sea_bytes = Vec::new();
        let mut sea_file = File::open("../../assets/sounds/mute.sea").await.unwrap();
        sea_file.read_to_end(&mut sea_bytes).await.unwrap();

        let player = SoundPlayer::new(0.1);
        let handle = player.play(sea_bytes).await.unwrap();
        handle.cancel();

        sleep(std::time::Duration::from_secs(2)).await;
        sleep(std::time::Duration::from_secs(1)).await;
    }

    #[ignore]
    #[tokio::test]
    async fn test_wav_to_sea() {
        let wav_files = vec![
            "../../assets/wav-sounds/call_ended.wav",
            "../../assets/wav-sounds/connected.wav",
            "../../assets/wav-sounds/deafen.wav",
            "../../assets/wav-sounds/disconnected.wav",
            "../../assets/wav-sounds/incoming.wav",
            "../../assets/wav-sounds/mute.wav",
            "../../assets/wav-sounds/outgoing.wav",
            "../../assets/wav-sounds/reconnected.wav",
            "../../assets/wav-sounds/undeafen.wav",
            "../../assets/wav-sounds/unmute.wav",
        ];

        for wav_file_str in wav_files {
            let mut wav_bytes = Vec::new();
            let mut wav_file = File::open(wav_file_str).await.unwrap();
            wav_file.read_to_end(&mut wav_bytes).await.unwrap();

            let now = Instant::now();
            let len = wav_bytes.len();
            let other_data = wav_to_sea(wav_bytes, 5.0).await.unwrap();
            println!("wav to sea took {:?}", now.elapsed());
            println!("{}%", other_data.len() as f32 / len as f32);

            let mut output_file = File::create(wav_file_str.replace(".wav", ".sea"))
                .await
                .unwrap();
            output_file.write_all(&other_data).await.unwrap();
        }
    }
}
