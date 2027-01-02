//! The datagrams that carry audio frames and keepalives.

use bytes::{Bytes, BytesMut};

/// 4 bytes for sequence number
pub(crate) const HEADER_SIZE: usize = 4;

pub(super) const KEEP_ALIVE_TAG: u8 = 1;

pub(super) const KEEP_ALIVE_PACKET_SIZE: usize = HEADER_SIZE + 1;

/// Capture reserves the sequence header. Moving the unique buffer through
/// the queue lets us fill it in without copying the encoded frame.
pub(super) fn prepare_packet(payload: Bytes, sequence_number: u32, is_keep_alive: bool) -> Bytes {
    if is_keep_alive {
        // A keepalive carries the next sequence number as a floor for stale packets.
        let mut packet = [KEEP_ALIVE_TAG; KEEP_ALIVE_PACKET_SIZE];
        packet[1..].copy_from_slice(&sequence_number.to_be_bytes());
        return Bytes::copy_from_slice(&packet);
    }
    let mut packet = BytesMut::from(payload);
    packet[..HEADER_SIZE].copy_from_slice(&sequence_number.to_be_bytes());
    packet.freeze()
}

pub(super) fn is_keep_alive_payload(payload: &[u8]) -> bool {
    payload == [KEEP_ALIVE_TAG]
}
