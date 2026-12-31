//! Passes each captured frame to a callback.
//!
//! ```sh
//! cargo run --example callback_only
//! ```

use telepathy_audio::devices::CpalAudioHost;
use telepathy_audio::io::AudioInputBuilder;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let host = CpalAudioHost::new();

    let _input = AudioInputBuilder::new()
        .callback(|frame| println!("Received {} bytes", frame.len()))
        .build(&host)?;

    println!("Press Enter to stop.");
    std::io::stdin().read_line(&mut String::new())?;
    Ok(())
}
