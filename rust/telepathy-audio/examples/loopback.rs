//! Plays the microphone on the speakers, with noise suppression. Use headphones, or the
//! microphone picks up the speakers.
//!
//! ```sh
//! cargo run --example loopback
//! ```

use std::sync::mpsc;
use telepathy_audio::RnnModel;
use telepathy_audio::adapters::{MpscSink, MpscSource};
use telepathy_audio::devices::CpalAudioHost;
use telepathy_audio::io::{AudioInputBuilder, AudioOutputBuilder};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let host = CpalAudioHost::new();
    let (sender, receiver) = mpsc::channel();

    let _input = AudioInputBuilder::new()
        .denoise(RnnModel::default())
        .sink(MpscSink::new(sender))
        .build(&host)?;

    let _output = AudioOutputBuilder::new()
        .source(MpscSource::new(receiver))
        .build(&host)?;

    println!("Press Enter to stop.");
    std::io::stdin().read_line(&mut String::new())?;
    Ok(())
}
