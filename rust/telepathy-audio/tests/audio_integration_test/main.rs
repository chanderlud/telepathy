//! Integration tests for `telepathy-audio`: the SEA codec, the input and output
//! processors, and the builders and custom sources and sinks that drive them.
#![cfg(not(target_family = "wasm"))]

mod codec_settings;
mod common;
mod custom_io;
mod processors;
mod sea_codec;
