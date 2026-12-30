pub mod call;
mod directory;
pub mod error;
pub mod frontend_events;
mod handle;
pub(crate) mod media;
pub(crate) mod room;
pub mod runtime;
pub mod session;
pub(crate) mod video;

pub(crate) use call::messages;
pub use handle::TelepathyHandle;
pub(crate) use runtime::spawn_task;

use crate::engine::error::Error;
use std::time::Duration;

/// How long a callee keeps an offer open, from when it first receives the
/// `Hello`. The callee decides expiry and tells the caller.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// How much longer than the callee a caller waits, from its first `Hello` write. It
/// covers the transit both ways, so that the callee normally decides expiry.
const OFFER_ANSWER_MARGIN: Duration = Duration::from_secs(2);

/// How often to keep-alive iroh session streams
const KEEP_ALIVE: Duration = Duration::from_secs(10);
const ALPN: &[u8] = b"telepathy/session/3";

/// Maximum allowed size for a single length-delimited control/message frame on the session stream.
/// Attachments larger than this require a separately bounded or streamed transport.
pub(crate) const SESSION_MAX_FRAME_LENGTH: usize = 8 * 1024 * 1024;

/// Maximum encoded custom ringtone size sent to or accepted from a peer.
pub(crate) const MAX_RINGTONE_LENGTH: usize = 4 * 1024 * 1024;

type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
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
}
