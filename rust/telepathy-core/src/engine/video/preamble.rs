//! The first bytes of a media stream, which name the session it belongs to.

use super::{VIDEO_PROTOCOL_REVISION, VideoMediaDescriptor, VideoSessionId};
use speedy::{Readable, Writable};

pub(crate) const VIDEO_PREAMBLE_MAX_LENGTH: usize = 512;

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VideoPreamble {
    revision: u8,
    session_id: VideoSessionId,
    descriptor: VideoMediaDescriptor,
}

impl VideoPreamble {
    pub(crate) const fn new(session_id: VideoSessionId, descriptor: VideoMediaDescriptor) -> Self {
        Self {
            revision: VIDEO_PROTOCOL_REVISION,
            session_id,
            descriptor,
        }
    }

    pub(crate) const fn session_id(self) -> VideoSessionId {
        self.session_id
    }

    const fn validate(self) -> Result<(), VideoProtocolError> {
        if self.revision != VIDEO_PROTOCOL_REVISION {
            return Err(VideoProtocolError::UnsupportedRevision(self.revision));
        }
        if !self.descriptor.is_valid() {
            return Err(VideoProtocolError::InvalidDimensions);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoProtocolError {
    FrameTooLarge,
    Malformed,
    UnsupportedRevision(u8),
    InvalidDimensions,
}

pub(crate) fn encode_preamble(preamble: &VideoPreamble) -> Result<Vec<u8>, VideoProtocolError> {
    preamble.validate()?;
    let encoded = preamble
        .write_to_vec()
        .map_err(|_| VideoProtocolError::Malformed)?;
    if encoded.len() > VIDEO_PREAMBLE_MAX_LENGTH {
        return Err(VideoProtocolError::FrameTooLarge);
    }
    Ok(encoded)
}

pub(crate) fn decode_preamble(bytes: &[u8]) -> Result<VideoPreamble, VideoProtocolError> {
    if bytes.len() > VIDEO_PREAMBLE_MAX_LENGTH {
        return Err(VideoProtocolError::FrameTooLarge);
    }
    let preamble =
        VideoPreamble::read_from_buffer(bytes).map_err(|_| VideoProtocolError::Malformed)?;
    preamble.validate()?;
    Ok(preamble)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::video::call::tests::display;

    #[test]
    fn preamble_round_trip_preserves_identity_and_descriptor() {
        let preamble = VideoPreamble::new(VideoSessionId::new(), display(1920, 1080));
        let encoded = encode_preamble(&preamble).expect("valid preamble encodes");
        assert_eq!(decode_preamble(&encoded), Ok(preamble));
    }

    #[test]
    fn preamble_rejects_unknown_revision_codec_dimensions_and_oversize() {
        let preamble = VideoPreamble::new(VideoSessionId::new(), display(1920, 1080));
        let mut future_revision = preamble.write_to_vec().unwrap();
        future_revision[0] = VIDEO_PROTOCOL_REVISION + 1;
        assert_eq!(
            decode_preamble(&future_revision),
            Err(VideoProtocolError::UnsupportedRevision(
                VIDEO_PROTOCOL_REVISION + 1
            ))
        );
        let mut unknown_codec = encode_preamble(&preamble).unwrap();
        // Revision, session id, source tag, and format tag precede the codec tag.
        unknown_codec[25..29].copy_from_slice(&99_u32.to_le_bytes());
        assert_eq!(
            decode_preamble(&unknown_codec),
            Err(VideoProtocolError::Malformed)
        );
        let zero_width = VideoPreamble::new(VideoSessionId::new(), display(0, 1080));
        assert_eq!(
            decode_preamble(&zero_width.write_to_vec().unwrap()),
            Err(VideoProtocolError::InvalidDimensions)
        );
        let mut longest = encode_preamble(&preamble).unwrap();
        longest.resize(VIDEO_PREAMBLE_MAX_LENGTH, 0);
        assert_eq!(decode_preamble(&longest), Ok(preamble));
        assert_eq!(
            decode_preamble(&vec![0; VIDEO_PREAMBLE_MAX_LENGTH + 1]),
            Err(VideoProtocolError::FrameTooLarge)
        );
    }
}
