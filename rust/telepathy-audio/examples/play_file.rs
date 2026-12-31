//! Plays a WAV or SEA file.
//!
//! ```sh
//! cargo run --example play_file -- sound.wav
//! ```

use telepathy_audio::player::AudioPlayer;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: play_file <file.wav | file.sea>")?;

    let player = AudioPlayer::new(0.0);
    player.play(std::fs::read(path)?).await?;

    println!("Press Enter to stop.");
    tokio::task::spawn_blocking(|| std::io::stdin().read_line(&mut String::new())).await??;
    Ok(())
}
