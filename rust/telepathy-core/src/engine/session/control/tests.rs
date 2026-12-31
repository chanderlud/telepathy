use crate::engine::session::control_codec;
use bytes::BytesMut;
use tokio_util::codec::Decoder;

/// The largest frame that released apps send.
const LARGEST_FRAME: usize = 8_388_608;

#[test]
fn session_codec_takes_the_largest_frame_and_refuses_a_longer_one_at_its_length() {
    let frame = |length: usize| BytesMut::from(&(length as u64).to_be_bytes()[..]);
    let mut largest = frame(LARGEST_FRAME);
    largest.resize(size_of::<u64>() + LARGEST_FRAME, 7);
    let decoded = control_codec().decode(&mut largest).unwrap().unwrap();
    assert_eq!(decoded.len(), LARGEST_FRAME);

    let mut longer = frame(LARGEST_FRAME + 1);
    assert!(control_codec().decode(&mut longer).is_err());
}
