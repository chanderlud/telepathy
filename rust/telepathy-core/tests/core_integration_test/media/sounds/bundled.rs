//! The sounds in `assets`, by hand. The second test converts them.
use std::time::Instant;
use telepathy_audio::player::wav_to_sea;
use telepathy_core::player::SoundPlayer;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::sleep;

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
