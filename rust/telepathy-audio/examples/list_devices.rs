//! Prints the audio devices with the IDs that select them.
//!
//! ```sh
//! cargo run --example list_devices
//! ```

use telepathy_audio::devices::{AudioHost, CpalAudioHost};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let devices = CpalAudioHost::new().list_all_devices()?;

    println!("Input devices:");
    for device in devices.input_devices {
        println!("  {} ({})", device.name, device.id);
    }

    println!("Output devices:");
    for device in devices.output_devices {
        println!("  {} ({})", device.name, device.id);
    }

    Ok(())
}
