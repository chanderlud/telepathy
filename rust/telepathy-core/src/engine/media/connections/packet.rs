//! The datagrams that carry audio frames and keepalives.

use bytes::Bytes;
use tokio_util::bytes::BufMut;

/// 4 bytes for sequence number
pub(super) const HEADER_SIZE: usize = 4;

pub(super) const KEEP_ALIVE_TAG: u8 = 1;

pub(super) const KEEP_ALIVE_PACKET_SIZE: usize = HEADER_SIZE + 1;

/// Builds the datagram for an audio frame or a keepalive. The buffer has the
/// exact size, because `Bytes` allocates again for a vector with spare capacity.
pub(super) fn prepare_packet(payload: &[u8], sequence_number: u32, is_keep_alive: bool) -> Bytes {
    let total_size = if is_keep_alive {
        KEEP_ALIVE_PACKET_SIZE
    } else {
        HEADER_SIZE + payload.len()
    };

    let mut buf = Vec::with_capacity(total_size);
    if is_keep_alive {
        // A keepalive consumes no sequence number. It carries the next one as a floor, so
        // that the receiver drops stale packets of the previous talkspurt.
        buf.put_u8(KEEP_ALIVE_TAG);
        buf.put_u32(sequence_number);
    } else {
        // Write sequence number. bytes::BufMut::put_u32 uses big-endian/network order.
        buf.put_u32(sequence_number);
        buf.extend_from_slice(payload);
    }

    Bytes::from(buf)
}

pub(super) fn is_keep_alive_payload(payload: &[u8]) -> bool {
    payload == [KEEP_ALIVE_TAG]
}
