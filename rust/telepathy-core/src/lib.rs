// Rust 1.99 overflows the default limit of 128 while computing the layout of
// the deeply nested call and session futures.
#![recursion_limit = "256"]

#[cfg(target_os = "android")]
mod android;
#[cfg(feature = "flutter")]
pub mod flutter;
#[cfg(feature = "flutter")]
// The generated decoder of the accept callback spells out its whole type, and the
// generator chooses the order of its items.
#[allow(clippy::type_complexity, clippy::arbitrary_source_item_ordering)]
mod frb_generated;
/// flutter_rust_bridge:ignore
pub mod internal;
pub mod overlay;
pub mod player;
pub mod types;

use telepathy_audio::devices::AudioDeviceInfo;

pub struct AudioDevice {
    pub name: String,
    pub id: String,
}

impl From<AudioDeviceInfo> for AudioDevice {
    fn from(value: AudioDeviceInfo) -> Self {
        Self {
            name: value.name,
            id: value.id,
        }
    }
}
