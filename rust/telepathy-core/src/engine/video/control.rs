use super::{VIDEO_PROTOCOL_REVISION, VideoMediaDescriptor, VideoSessionId, VideoTerminalReason};
use speedy::{Readable, Writable};
use std::fmt;

pub(crate) const VIDEO_CONTROL_MAX_LENGTH: usize = 512;

#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoRejectReason {
    UnsupportedSource,
    UnsupportedCodec,
    InvalidDescriptor,
    SessionUnavailable,
    /// The receiver could not read the offer's body revision.
    UnsupportedRevision,
}

/// The body of one video control, carried inside a [VideoEnvelope].
#[derive(Readable, Writable, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoMessage {
    Offer(VideoMediaDescriptor),
    Ready,
    Reject(VideoRejectReason),
    Stop(VideoTerminalReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VideoControl {
    session_id: VideoSessionId,
    message: VideoMessage,
}

impl VideoControl {
    pub(crate) const fn offer(
        session_id: VideoSessionId,
        descriptor: VideoMediaDescriptor,
    ) -> Self {
        Self {
            session_id,
            message: VideoMessage::Offer(descriptor),
        }
    }

    pub(crate) const fn ready(session_id: VideoSessionId) -> Self {
        Self {
            session_id,
            message: VideoMessage::Ready,
        }
    }

    pub(crate) const fn reject(session_id: VideoSessionId, reason: VideoRejectReason) -> Self {
        Self {
            session_id,
            message: VideoMessage::Reject(reason),
        }
    }

    pub(crate) const fn stop(session_id: VideoSessionId, reason: VideoTerminalReason) -> Self {
        Self {
            session_id,
            message: VideoMessage::Stop(reason),
        }
    }

    pub(crate) const fn session_id(self) -> VideoSessionId {
        self.session_id
    }

    pub(crate) const fn message(self) -> VideoMessage {
        self.message
    }
}

/// The wire frame for video controls. Never change these fields. Evolve [VideoMessage]
/// and bump [VIDEO_PROTOCOL_REVISION] instead, so that a peer that cannot read a body can
/// still reject that offer or end that session without ending the call.
#[derive(Readable, Writable, Clone, PartialEq, Eq)]
pub(crate) struct VideoEnvelope {
    session_id: VideoSessionId,
    revision: u8,
    opens_session: bool,
    body: Vec<u8>,
}

impl VideoEnvelope {
    pub(crate) fn seal(control: VideoControl) -> Self {
        Self {
            session_id: control.session_id,
            revision: VIDEO_PROTOCOL_REVISION,
            opens_session: matches!(control.message, VideoMessage::Offer(_)),
            body: control
                .message
                .write_to_vec()
                .expect("video control bodies always encode"),
        }
    }

    pub(crate) fn open(&self) -> Result<VideoControl, UnreadableVideoControl> {
        let unreadable = UnreadableVideoControl {
            session_id: self.session_id,
            opens_session: self.opens_session,
        };
        if self.revision != VIDEO_PROTOCOL_REVISION || self.body.len() > VIDEO_CONTROL_MAX_LENGTH {
            return Err(unreadable);
        }
        match VideoMessage::read_with_length_from_buffer(&self.body) {
            (Ok(message), consumed) if consumed == self.body.len() => Ok(VideoControl {
                session_id: self.session_id,
                message,
            }),
            _ => Err(unreadable),
        }
    }
}

impl fmt::Debug for VideoEnvelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            session_id,
            revision,
            opens_session,
            body,
        } = self;
        f.debug_struct("VideoEnvelope")
            .field("session_id", session_id)
            .field("revision", revision)
            .field("opens_session", opens_session)
            .field("body_bytes", &body.len())
            .finish()
    }
}

/// A control this build cannot read, scoped to the session it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UnreadableVideoControl {
    session_id: VideoSessionId,
    opens_session: bool,
}

impl UnreadableVideoControl {
    pub(crate) const fn session_id(self) -> VideoSessionId {
        self.session_id
    }

    pub(crate) const fn opens_session(self) -> bool {
        self.opens_session
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::video::call::tests::display;

    #[test]
    fn envelopes_round_trip_every_control() {
        let session_id = VideoSessionId::new();
        for control in [
            VideoControl::offer(session_id, display(3840, 2160)),
            VideoControl::ready(session_id),
            VideoControl::reject(session_id, VideoRejectReason::UnsupportedCodec),
            VideoControl::stop(session_id, VideoTerminalReason::Stopped),
        ] {
            let envelope = VideoEnvelope::seal(control);
            let decoded = speedy::Readable::read_from_buffer(&envelope.write_to_vec().unwrap())
                .map(|envelope: VideoEnvelope| envelope.open());
            assert_eq!(decoded.unwrap(), Ok(control));
        }
    }

    #[test]
    fn unreadable_bodies_stay_scoped_to_their_session() {
        let session_id = VideoSessionId::new();
        let offer = VideoEnvelope::seal(VideoControl::offer(session_id, display(1280, 720)));
        let ready = VideoEnvelope::seal(VideoControl::ready(session_id));

        let newer_offer = VideoEnvelope {
            revision: VIDEO_PROTOCOL_REVISION + 1,
            ..offer.clone()
        };
        let mut future_source = offer.clone();
        future_source.body[4..8].copy_from_slice(&7_u32.to_le_bytes());
        let mut padded_ready = ready.clone();
        padded_ready.body.push(0);
        let oversized_ready = VideoEnvelope {
            body: vec![1; VIDEO_CONTROL_MAX_LENGTH + 1],
            ..ready.clone()
        };

        for (envelope, opens_session) in [
            (newer_offer, true),
            (future_source, true),
            (padded_ready, false),
            (oversized_ready, false),
        ] {
            let unreadable = envelope.open().expect_err("body cannot be read");
            assert_eq!(unreadable.session_id(), session_id);
            assert_eq!(unreadable.opens_session(), opens_session);
        }
    }

    #[test]
    fn a_logged_envelope_shows_the_size_of_its_body_and_not_the_body() {
        let envelope = VideoEnvelope {
            session_id: VideoSessionId([0; 16]),
            revision: 9,
            opens_session: false,
            body: vec![0xAB; 300],
        };
        let logged = format!("{envelope:?}");
        assert!(logged.contains("body_bytes: 300"), "{logged}");
        assert!(logged.contains("revision: 9"), "{logged}");
        assert!(!logged.contains("171"), "{logged}");
    }
}
