mod downlink;
mod jitter_buffer;
mod uplink;

use bytes::Bytes;

fn audio(seq: u32) -> Bytes {
    Bytes::copy_from_slice(&seq.to_be_bytes())
}
