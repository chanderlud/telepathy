use super::*;
use crate::engine::TelepathyHandle;
use crate::engine::call::slot::StartedCall;
use crate::engine::directory::DirectoryHandle;
use crate::engine::messages::{GoodbyeReason, ProtocolMessage};
use crate::engine::session::ControlReader;
use crate::engine::session::ControlWriter;
use crate::engine::session::SessionState;
use crate::engine::session::negotiation::VoidOffers;
use crate::engine::video::VideoSessions;
use crate::engine::video::call::tests::iroh_pair;
use crate::overlay::Overlay;
use crate::types::{CodecConfig, NetworkConfig, ScreenshareConfig};
use std::sync::Arc;
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use tokio::sync::mpsc::unbounded_channel;
use tokio::time::interval;

#[test]
fn only_a_negotiation_that_found_its_session_stopped_ends_the_session() {
    use OutgoingNegotiationOutcome::{CallEnded, HandshakeComplete, SessionStopped};
    assert_eq!(SessionStopped.to_step(), SessionStep::Stop);
    assert_eq!(CallEnded.to_step(), SessionStep::LegFinished);
    assert_eq!(HandshakeComplete.to_step(), SessionStep::LegFinished);
}

/// The app's dial replaces the session, and the user hangs up before the session has
/// told the callee. No session offers that call again.
#[tokio::test]
async fn a_replaced_session_withdraws_its_offer_once_the_call_is_over() {
    const OFFER: u64 = 0x1d5e_90b7_c3a4_6f28;
    let (_client, _server, connection, callee) = iroh_pair().await;
    let handle = TelepathyHandle::new(
        MockAudioHost::new(MockAudioInput::default(), 48_000, MockAudioOutput, 48_000),
        &NetworkConfig::default(),
        &ScreenshareConfig::default(),
        &Overlay::default(),
        &CodecConfig::new(false, false, 5.0),
        Arc::new(|_| Box::pin(async { Ok(()) })),
    );
    let sessions = &handle.sessions;
    let (directory, task) = DirectoryHandle::new(sessions.call_slot.clone(), Default::default());
    tokio::spawn(task.run());
    let state = Arc::new(SessionState::new(VideoSessions::new(
        String::new(),
        unbounded_channel().0,
    )));
    state.mark_replaced_by_outbound();
    let (send, recv) = connection.open_bi().await.unwrap();
    let mut io = SessionIo {
        send: &mut ControlWriter::new(connection.clone(), send),
        recv: &mut ControlReader::new(recv),
        connection: &connection,
        state: &state,
        keep_alive: &mut interval(Duration::from_secs(1)),
        buffered_offer_deadline: None,
        void_offers: VoidOffers::default(),
        directory: &directory,
    };
    let peer = connection.remote_id();
    let StartedCall::Placed(call) = sessions.call_slot.start(peer) else {
        panic!("an idle slot takes the call");
    };

    sessions
        .leave_offer(&mut io, peer, OFFER, Some(call))
        .unwrap();
    sessions.call_slot.end(call, None);
    sessions
        .leave_offer(&mut io, peer, OFFER, Some(call))
        .unwrap();

    let (_send, recv) = callee.accept_bi().await.unwrap();
    let mut heard = ControlReader::new(recv);
    assert!(matches!(
        heard.next().await,
        Ok(ProtocolMessage::Goodbye {
            reason: GoodbyeReason::SessionReplaced
        })
    ));
    assert!(matches!(
        heard.next().await,
        Ok(ProtocolMessage::Withdraw { offer_id: OFFER })
    ));
}
