use crate::engine::error::{Error, ErrorKind};
use crate::engine::session::messages::{GoodbyeReason, ProtocolMessage};

/// Only these two reasons let a callee hold its call for the caller's next session.
#[test]
fn a_goodbye_reports_a_lost_session_only_for_a_stopped_or_replaced_one() {
    let cases = [
        (GoodbyeReason::SessionStopped, true),
        (GoodbyeReason::SessionReplaced, true),
        (GoodbyeReason::None, false),
        (GoodbyeReason::Error, false),
        (GoodbyeReason::AudioDeviceError, false),
        (GoodbyeReason::FrontendUnresponsive, false),
    ];
    for (reason, session_loss) in cases {
        assert_eq!(reason.is_session_loss(), session_loss, "{reason}");
    }
    assert_eq!(
        GoodbyeReason::SessionReplaced.to_string(),
        "SessionReplaced"
    );
}

#[test]
fn an_error_goodbye_names_the_kind_of_failure() {
    let cases = [
        (ErrorKind::SessionStopped, GoodbyeReason::SessionStopped),
        (
            ErrorKind::AudioOutputStream("device unplugged".to_string()),
            GoodbyeReason::AudioDeviceError,
        ),
        (
            ErrorKind::FrontendUnresponsive,
            GoodbyeReason::FrontendUnresponsive,
        ),
        (ErrorKind::TransportRecv, GoodbyeReason::Error),
    ];
    for (kind, expected) in cases {
        let error = Error::from(kind);
        let ProtocolMessage::Goodbye { reason } = ProtocolMessage::error_goodbye(&error) else {
            panic!("an error goodbye is a goodbye");
        };
        assert_eq!(reason, expected, "{error:?}");
    }
    assert!(matches!(
        ProtocolMessage::goodbye(),
        ProtocolMessage::Goodbye {
            reason: GoodbyeReason::None
        }
    ));
}
