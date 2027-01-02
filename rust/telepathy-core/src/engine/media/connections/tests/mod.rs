mod downlink;
mod jitter_buffer;
mod uplink;

use bytes::Bytes;

fn reserved(payload: &[u8]) -> Bytes {
    let mut frame = vec![0; super::HEADER_SIZE + payload.len()];
    frame[super::HEADER_SIZE..].copy_from_slice(payload);
    frame.into()
}

fn audio(seq: u32) -> Bytes {
    Bytes::copy_from_slice(&seq.to_be_bytes())
}
