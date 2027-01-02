//! Carries the audio of calls and rooms over their connections.

mod downlink;
mod jitter_buffer;
mod packet;
mod room_uplink;
mod uplink;

pub(crate) use downlink::audio_output;
pub(crate) use packet::HEADER_SIZE;
pub(crate) use room_uplink::{DynamicConnection, SharedConnections};
#[cfg(test)]
pub(crate) use uplink::TelepathyConnection;
pub(crate) use uplink::{ConstConnection, audio_input};

#[cfg(test)]
mod tests;
