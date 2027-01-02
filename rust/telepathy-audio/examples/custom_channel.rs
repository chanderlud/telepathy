//! Connects an input to an output with encoded frames and a bounded crossbeam channel,
//! which drops frames instead of falling behind. Use headphones.
//!
//! ```sh
//! cargo run --example custom_channel
//! ```

use crossbeam::channel::{Receiver, Sender, TrySendError, bounded};
use telepathy_audio::Bytes;
use telepathy_audio::devices::CpalAudioHost;
use telepathy_audio::io::{
    AudioDataSink, AudioDataSource, AudioInputBuilder, AudioOutputBuilder, ClosedOrFailed,
    CodecBitrateMode,
};

const SAMPLE_RATE: u32 = 48_000;

/// Frames that can wait for the output, 100 ms at 48 kHz.
const MAX_QUEUED_FRAMES: usize = 10;

struct CrossbeamSink(Sender<Bytes>);

impl AudioDataSink for CrossbeamSink {
    fn send(&self, frame: Bytes) -> Result<(), ClosedOrFailed> {
        match self.0.try_send(frame) {
            Ok(()) | Err(TrySendError::Full(_)) => Ok(()),
            Err(TrySendError::Disconnected(_)) => Err(ClosedOrFailed::Closed),
        }
    }
}

struct CrossbeamSource(Receiver<Bytes>);

impl AudioDataSource for CrossbeamSource {
    fn recv(&self) -> Result<Bytes, ClosedOrFailed> {
        self.0.recv().map_err(|_| ClosedOrFailed::Closed)
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let host = CpalAudioHost::new();
    let (sender, receiver) = bounded(MAX_QUEUED_FRAMES);

    // Both ends must agree on the sample rate.
    let _input = AudioInputBuilder::new()
        .output_sample_rate(SAMPLE_RATE)
        .codec(CodecBitrateMode::Vbr, 5.0)
        .sink(CrossbeamSink(sender))
        .build(&host)?;

    let _output = AudioOutputBuilder::new()
        .sample_rate(SAMPLE_RATE)
        .codec(true)
        .source(CrossbeamSource(receiver))
        .build(&host)?;

    println!("Press Enter to stop.");
    std::io::stdin().read_line(&mut String::new())?;
    Ok(())
}
