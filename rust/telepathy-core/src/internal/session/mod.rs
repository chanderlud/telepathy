mod bootstrap;
mod connect;
mod control_reader;
mod control_writer;
mod idle;
mod negotiation;
mod peer_silence;
mod room_handshake;
mod unexpected_messages;

pub(crate) use control_reader::ControlReader;
pub(crate) use control_writer::{ControlWriter, control_codec};
pub(crate) use idle::SessionIo;
use peer_silence::{Challenge, PeerSilence};
use unexpected_messages::UnexpectedMessages;

use crate::internal::call::DirectCalls;
use crate::internal::call::port::{CallInbox, CallPort};
use crate::internal::call::slot::{CallId, CallSlot};
use crate::internal::directory::{DirectoryHandle, Replacement};
use crate::internal::frontend_events::FrontendEvents;
use crate::internal::media::AudioControls;
use crate::internal::messages::ProtocolMessage;
use crate::internal::room::RoomRegistry;
use crate::internal::runtime::RuntimeIntent;
use crate::internal::runtime::mark_relayed;
use crate::internal::video::VideoSessions;
use crate::internal::{Result, error::ErrorKind};
use crate::types::{Contact, SessionStatus, VideoTerminalReason};
use futures_util::StreamExt;
use iroh::endpoint::{Connection, Path, RecvStream, VarInt, WeakConnectionHandle};
use iroh::{PublicKey, TransportAddr};
use speedy::Readable;
use std::sync::Arc;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize};
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use tokio::select;
use tokio::sync::{Mutex, Notify};
#[cfg(not(target_family = "wasm"))]
use tokio::time::interval;
use tokio_util::codec::{FramedRead, LengthDelimitedCodec};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::interval;

/// What a connection worker needs to run a session. A worker reaches the directory only
/// through the handle of its own iteration, so a late completion cannot reach a later
/// one.
pub(crate) struct Sessions<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(crate) runtime: Arc<RuntimeIntent>,
    pub(crate) call_slot: CallSlot,
    pub(crate) audio: Arc<AudioControls>,
    pub(crate) rooms: Arc<RoomRegistry>,
    pub(crate) events: FrontendEvents,
    calls: DirectCalls<H>,
}

impl<H> Sessions<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(crate) fn new(
        runtime: Arc<RuntimeIntent>,
        call_slot: CallSlot,
        audio: Arc<AudioControls>,
        rooms: Arc<RoomRegistry>,
        events: FrontendEvents,
        calls: DirectCalls<H>,
    ) -> Self {
        Self {
            runtime,
            call_slot,
            audio,
            rooms,
            events,
            calls,
        }
    }

    /// A session keeps the contact it was admitted with. Messages for the user
    /// name the contact as the user has it now, which a rename may have changed.
    fn current_contact(&self, admitted: &Contact) -> Contact {
        self.runtime
            .contact(admitted.peer_id)
            .unwrap_or_else(|| admitted.clone())
    }
}

impl<H> Clone for Sessions<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    fn clone(&self) -> Self {
        Self {
            runtime: Arc::clone(&self.runtime),
            call_slot: self.call_slot.clone(),
            audio: Arc::clone(&self.audio),
            rooms: Arc::clone(&self.rooms),
            events: self.events.clone(),
            calls: self.calls.clone(),
        }
    }
}

/// shared values for a single session
#[derive(Debug)]
pub struct SessionState {
    pub(crate) id: Uuid,

    /// Signals the session to place the call in `started_call`. A permit counts only
    /// while that call still holds the slot, see [`Self::start_call_requested`].
    pub start_call: Notify,

    /// The call the latest start on this session was issued for.
    started_call: AtomicU32,

    pub(crate) reconcile_room_call: Notify,

    pub(crate) stop_session: CancellationToken,

    pub(crate) latency: Arc<AtomicUsize>,

    pub(crate) upload_bandwidth: Arc<AtomicUsize>,

    pub(crate) download_bandwidth: Arc<AtomicUsize>,

    pub(crate) video: Arc<VideoSessions>,
    /// The command port of the direct call running on this session, keyed by
    /// that call's slot owner. Only the call's controller opens and closes it.
    call_port: std::sync::Mutex<Option<CallPort>>,

    finished: CancellationToken,

    /// Set when our own dial replaced this session in a collision. A pending accept
    /// prompt then waits for the replacement instead of being cancelled.
    replaced_by_outbound: AtomicBool,

    /// Set while the frontend has not been told where this session's connection runs. The
    /// directory sets and clears it in its turns.
    status_unreported: AtomicBool,

    /// Set when the last direct call ended with our own `Goodbye` before we read the
    /// peer's, which may still be in flight. See [`Self::observe_peer_message`].
    crossing_goodbye_possible: AtomicBool,

    pub(crate) unexpected_messages: UnexpectedMessages,

    room_admission: AtomicU64,

    reconcile_room_generation: AtomicU64,

    deferred_room_predecessor: Mutex<Option<Arc<SessionState>>>,

    /// The newest connection of the peer that came to wait behind this session.
    newer_connection: std::sync::Mutex<Option<WeakConnectionHandle>>,

    /// Signals that `newer_connection` was set.
    newer_connection_arrived: Notify,
}

impl SessionState {
    pub(crate) fn new(video: VideoSessions) -> Self {
        Self {
            id: Uuid::new_v4(),
            start_call: Notify::new(),
            started_call: AtomicU32::new(0),
            reconcile_room_call: Notify::new(),
            stop_session: Default::default(),
            latency: Default::default(),
            upload_bandwidth: Default::default(),
            download_bandwidth: Default::default(),
            video: Arc::new(video),
            call_port: Default::default(),
            finished: Default::default(),
            replaced_by_outbound: AtomicBool::new(false),
            status_unreported: AtomicBool::new(true),
            crossing_goodbye_possible: AtomicBool::new(false),
            unexpected_messages: Default::default(),
            room_admission: AtomicU64::new(0),
            reconcile_room_generation: AtomicU64::new(0),
            deferred_room_predecessor: Default::default(),
            newer_connection: Default::default(),
            newer_connection_arrived: Notify::new(),
        }
    }

    /// Opens a fresh command port for the direct call that owns `owner`. The
    /// registration is what admits chat and video requests for that call.
    pub(crate) fn open_call_port(&self, owner: CallId) -> CallInbox {
        let (port, inbox) = CallPort::open(owner);
        *self.call_port.lock().expect("call port lock poisoned") = Some(port);
        inbox
    }

    /// The open port of the call that owns `owner` while this session is live.
    pub(crate) fn call_port(&self, owner: CallId) -> Option<CallPort> {
        if self.stop_session.is_cancelled() {
            return None;
        }
        self.call_port
            .lock()
            .expect("call port lock poisoned")
            .as_ref()
            .filter(|port| port.owner() == owner && port.is_open())
            .cloned()
    }

    /// Withdraws the port of the call that owns `owner`. A newer call's port
    /// stays registered.
    pub(crate) fn close_call_port(&self, owner: CallId) {
        let mut port = self.call_port.lock().expect("call port lock poisoned");
        if port.as_ref().is_some_and(|port| port.owner() == owner) {
            *port = None;
        }
    }

    pub(crate) fn mark_finished(&self) {
        self.finished.cancel();
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.finished.is_cancelled()
    }

    pub(crate) async fn finished(&self) {
        self.finished.cancelled().await;
    }

    pub(crate) fn mark_replaced_by_outbound(&self) {
        self.replaced_by_outbound.store(true, Relaxed);
    }

    pub(crate) fn was_replaced_by_outbound(&self) -> bool {
        self.replaced_by_outbound.load(Relaxed)
    }

    /// The frontend has to hear this session's path again, whether or not it changed.
    pub(crate) fn mark_status_unreported(&self) {
        self.status_unreported.store(true, Release);
    }

    pub(crate) fn mark_status_reported(&self) {
        self.status_unreported.store(false, Release);
    }

    pub(crate) fn status_unreported(&self) -> bool {
        self.status_unreported.load(Acquire)
    }

    /// Records that the direct call on this session just ended with our goodbye, so a
    /// goodbye the peer wrote for the same call may cross it and arrive after the call.
    pub(crate) fn expect_crossing_goodbye(&self) {
        self.crossing_goodbye_possible.store(true, Relaxed);
    }

    /// Tracks a message read outside a call and returns whether it is the goodbye for the
    /// previous call that crossed ours. The peer writes that goodbye before anything it
    /// sends after the call, so any later message proves that none is pending. Chat and
    /// video may sit ahead of it, so they change nothing.
    pub(crate) fn observe_peer_message(&self, message: &ProtocolMessage) -> bool {
        match message {
            ProtocolMessage::Chat { .. } | ProtocolMessage::Video { .. } => false,
            ProtocolMessage::Goodbye { .. } => self.crossing_goodbye_possible.swap(false, Relaxed),
            _ => {
                self.crossing_goodbye_possible.store(false, Relaxed);
                false
            }
        }
    }

    pub(crate) fn can_restore_room_predecessor(&self) -> bool {
        !self.stop_session.is_cancelled() && !self.is_finished()
    }

    pub(crate) fn admit_to_room(&self, generation: u64) {
        self.room_admission.store(generation, Relaxed);
    }

    pub(crate) fn is_admitted_to_room(&self, generation: u64) -> bool {
        self.room_admission.load(Relaxed) == generation
    }

    pub(crate) fn leave_room(&self, generation: u64) {
        _ = self
            .room_admission
            .compare_exchange(generation, 0, Relaxed, Relaxed);
    }

    pub(crate) fn notify_room_reconcile(&self, generation: u64) {
        self.reconcile_room_generation.store(generation, Release);
        self.reconcile_room_call.notify_one();
    }

    pub(crate) fn take_room_reconcile_generation(&self) -> Option<u64> {
        match self.reconcile_room_generation.swap(0, Acquire) {
            0 => None,
            generation => Some(generation),
        }
    }

    /// Drops a request to offer the room `ended` that arrived while this session was in it.
    /// The idle loop would otherwise negotiate again with a peer that has moved on, and both
    /// sessions would time out in a loop. Returns whether there was one.
    /// One for a newer room is kept, because the user can join it before this session has
    /// left the last one.
    pub(crate) fn discard_room_reconcile(&self, ended: u64) -> bool {
        self.reconcile_room_generation
            .compare_exchange(ended, 0, Relaxed, Relaxed)
            .is_ok()
    }

    /// Hands the user's own call, just started or re-driven, to this session.
    pub(crate) fn request_start_call(&self, call: CallId) {
        self.started_call.store(call.0, Release);
        self.start_call.notify_one();
    }

    /// Resolves with the user's own call once a start permit names it. A permit that
    /// outlived its call is dropped here, so it cannot place a later one.
    pub(crate) async fn start_call_requested(&self, call_slot: &CallSlot) -> CallId {
        loop {
            self.start_call.notified().await;
            let started = CallId(self.started_call.load(Acquire));
            if call_slot.is_dialing(started) {
                return started;
            }
            debug!(
                event = "stale_start_call_discarded",
                ?started,
                current = ?call_slot.snapshot(),
            );
        }
    }

    pub(crate) async fn defer_room_predecessor(&self, predecessor: Arc<SessionState>) {
        *self.deferred_room_predecessor.lock().await = Some(predecessor);
    }

    pub(crate) async fn take_deferred_room_predecessor(&self) -> Option<Arc<SessionState>> {
        self.deferred_room_predecessor.lock().await.take()
    }

    pub(crate) async fn complete_room_replacement(&self) {
        if let Some(predecessor) = self.take_deferred_room_predecessor().await {
            predecessor.teardown().await;
        }
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    pub(crate) async fn teardown(&self) {
        // stops the session loop and any call or negotiation on it; a local hang-up goes
        // through the call slot, so a call can tell the two apart
        self.stop_session.cancel();
        self.video.stop_all(VideoTerminalReason::Teardown).await;
    }

    /// The connection `newer` of the peer waits behind this session. The session gives way
    /// to it if its own connection turns out to be dead, see [`PeerSilence`].
    pub(crate) fn challenge_for_newer_connection(&self, newer: &Connection) {
        *self
            .newer_connection
            .lock()
            .expect("newer connection lock poisoned") = Some(newer.weak_handle());
        self.newer_connection_arrived.notify_one();
    }

    /// The datagrams received on the connection that waits behind this session, while
    /// something still holds that connection.
    fn newer_connection_received(&self) -> Option<u64> {
        let newer = self
            .newer_connection
            .lock()
            .expect("newer connection lock poisoned")
            .as_ref()?
            .upgrade()?;
        Some(newer.stats().udp_rx.datagrams)
    }

    /// Samples the connection every second, and tells the frontend where it runs when
    /// that changed or the frontend has not heard it. Closes a connection that stays
    /// silent while the peer is heard on a newer one that waits.
    pub(crate) async fn connection_monitor(
        &self,
        connection: &Connection,
        directory: &DirectoryHandle,
        events: &FrontendEvents,
        peer: PublicKey,
    ) {
        let mut interval = interval(Duration::from_secs(1));
        interval.tick().await;
        // The path this monitor last asked the directory to report. The directory refuses
        // while the session is not the peer's current one, and marks it unreported when
        // it becomes current again.
        let mut offered: Option<PrimaryPath> = None;
        let mut silence = PeerSilence::new(connection.stats().udp_rx.datagrams);

        loop {
            select! {
                _ = self.stop_session.cancelled() => break,
                _ = self.newer_connection_arrived.notified() => {
                    if let Some(newer_received) = self.newer_connection_received() {
                        silence.challenge(connection.stats().udp_rx.datagrams, newer_received);
                    }
                }
                _ = interval.tick() => {
                    if connection.close_reason().is_some() {
                        break;
                    }

                    let stats = connection.stats();
                    self.upload_bandwidth.store(stats.udp_tx.bytes as usize, Relaxed);
                    self.download_bandwidth.store(stats.udp_rx.bytes as usize, Relaxed);

                    match silence.observe(stats.udp_rx.datagrams, self.newer_connection_received()) {
                        Some(Challenge::Answered) => {
                            info!(event = "session_heard_beside_newer_connection", peer.id = %peer, session.id = %self.id);
                        }
                        // The session ends as on a connection that timed out, which this
                        // one would have done later.
                        Some(Challenge::Unanswered)
                            if matches!(
                                directory.replacement_for(peer, self.id, false).await,
                                Some(Replacement::Candidate)
                            ) =>
                        {
                            warn!(event = "session_silent_beside_newer_connection", peer.id = %peer, session.id = %self.id);
                            connection.close(VarInt::from_u32(0), b"silent beside a newer connection");
                            break;
                        }
                        _ => {}
                    }

                    match self.sample_primary_path(connection) {
                        Some(path) if self.status_unreported() || offered.as_ref() != Some(&path) => {
                            directory
                                .report_connected(peer, self.id, path.status(), events.clone())
                                .await;
                            offered = Some(path);
                        }
                        Some(_) => {}
                        None => info!(event = "no_primary_connection", peer.id = %peer),
                    }
                }
            }
        }
    }

    /// Records the latency of the connection's primary path and returns what the
    /// frontend shows of it. The path with the most traffic counts as primary.
    fn sample_primary_path(&self, connection: &Connection) -> Option<PrimaryPath> {
        let paths = connection.paths();
        let mut max_data = u64::MIN;
        let mut primary_connection: Option<Path> = None;

        for path in paths.iter() {
            let stats = path.stats();
            // `Path`'s Debug output includes the whole QUIC connection state, so log
            // scalar fields only.
            debug!(
                event = "connection_path",
                path.id = ?path.id(),
                path.remote = ?path.remote_addr(),
                path.selected = path.is_selected(),
                path.rtt_ms = path.rtt().as_millis() as u64,
            );

            let bandwidth = stats.udp_rx.bytes + stats.udp_tx.bytes;
            if path.is_relay() {
                mark_relayed(connection, path.id());
            }
            if bandwidth > max_data {
                max_data = bandwidth;
                primary_connection = Some(path);
            }
        }

        let primary_connection = primary_connection?;
        self.latency
            .store(primary_connection.rtt().as_millis() as usize, Relaxed);
        Some(PrimaryPath {
            relayed: primary_connection.is_relay(),
            remote_address: match primary_connection.remote_addr() {
                TransportAddr::Ip(socket) => socket.ip().to_string(),
                TransportAddr::Relay(relay_url) => relay_identifier(relay_url),
                TransportAddr::Custom(_) => "custom".to_string(),
                _ => "unknown".to_string(),
            },
        })
    }
}

impl Drop for SessionState {
    fn drop(&mut self) {
        self.stop_session.cancel();
    }
}

/// What the frontend shows of a session's connection.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PrimaryPath {
    relayed: bool,
    remote_address: String,
}

impl PrimaryPath {
    fn status(&self) -> SessionStatus {
        SessionStatus::Connected {
            relayed: self.relayed,
            remote_address: self.remote_address.clone(),
        }
    }
}

fn relay_identifier(relay_url: &iroh::RelayUrl) -> String {
    let port = relay_url.port().map(|port| format!(":{port}"));

    match relay_url.host() {
        Some(url::Host::Domain(domain)) => {
            let mut labels = domain.trim_end_matches('.').split('.');
            let first = labels.next().unwrap_or("unknown");
            let identifier = if first.eq_ignore_ascii_case("relay") {
                labels
                    .next()
                    .map(|second| format!("{first}.{second}"))
                    .unwrap_or_else(|| first.to_string())
            } else {
                first.to_string()
            };
            format!("{identifier}{}", port.as_deref().unwrap_or_default())
        }
        Some(url::Host::Ipv4(address)) => {
            format!("{address}{}", port.as_deref().unwrap_or_default())
        }
        Some(url::Host::Ipv6(address)) => match port {
            Some(port) => format!("[{address}]{port}"),
            None => address.to_string(),
        },
        None => "unknown".to_string(),
    }
}

pub(crate) async fn read_message(
    transport: &mut FramedRead<RecvStream, LengthDelimitedCodec>,
) -> Result<ProtocolMessage> {
    if let Some(Ok(buffer)) = transport.next().await {
        let message = ProtocolMessage::read_from_buffer(&buffer[..])?;
        Ok(message)
    } else {
        Err(ErrorKind::TransportRecv.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::call::slot::StartedCall;
    use crate::internal::video::VideoControl;
    use crate::internal::video::call::tests::iroh_pair;
    use crate::types::VideoSessionId;
    use futures_util::{FutureExt, poll};
    use iroh::RelayUrl;
    use iroh::SecretKey;
    use std::pin::pin;
    use tokio::sync::mpsc::unbounded_channel;

    fn session() -> SessionState {
        SessionState::new(crate::internal::video::VideoSessions::new(
            String::new(),
            unbounded_channel().0,
        ))
    }

    /// The goodbye that crossed ours is the first one after it, with only chat and video
    /// of the same call ahead of it.
    #[test]
    fn a_goodbye_crosses_ours_only_once_and_only_right_after_it() {
        let state = session();
        let goodbye = ProtocolMessage::goodbye();
        let chat = ProtocolMessage::Chat {
            text: "Bis später".into(),
            attachments: Vec::new(),
        };
        let video = ProtocolMessage::video(VideoControl::ready(VideoSessionId([0x5c; 16])));
        assert!(!state.observe_peer_message(&goodbye), "none was expected");

        state.expect_crossing_goodbye();
        assert!(!state.observe_peer_message(&chat));
        assert!(!state.observe_peer_message(&video));
        assert!(state.observe_peer_message(&goodbye));
        assert!(!state.observe_peer_message(&goodbye), "one goodbye crosses");

        state.expect_crossing_goodbye();
        assert!(!state.observe_peer_message(&ProtocolMessage::KeepAlive));
        assert!(
            !state.observe_peer_message(&goodbye),
            "the peer wrote something else first, so its goodbye is not the crossing one"
        );
    }

    /// A request reaches a call's port only while that call has it open on a live session.
    #[test]
    fn a_call_port_is_handed_out_for_its_own_call_while_it_is_open() {
        let state = session();
        let (call, later_call) = (CallId(3), CallId(4));
        assert!(state.call_port(call).is_none());

        let mut inbox = state.open_call_port(call);
        assert_eq!(state.call_port(call).map(|port| port.owner()), Some(call));
        assert!(state.call_port(later_call).is_none());
        state.close_call_port(later_call);
        assert!(state.call_port(call).is_some(), "another call's close");

        inbox.chat.close();
        assert!(
            state.call_port(call).is_none(),
            "the controller stopped reading"
        );
        let _inbox = state.open_call_port(call);
        state.close_call_port(call);
        assert!(state.call_port(call).is_none());

        let _inbox = state.open_call_port(later_call);
        state.stop_session.cancel();
        assert!(state.call_port(later_call).is_none(), "the session stopped");
    }

    #[tokio::test]
    async fn a_session_reports_when_it_finished_and_who_replaced_it() {
        let state = session();
        let mut finished = pin!(state.finished());
        assert!(poll!(&mut finished).is_pending());
        assert!(!state.is_finished());
        state.mark_finished();
        assert!(poll!(&mut finished).is_ready());
        assert!(state.is_finished());

        assert!(!state.was_replaced_by_outbound());
        state.mark_replaced_by_outbound();
        assert!(state.was_replaced_by_outbound());
    }

    /// A start permit places only the call it was issued for, and only while that call
    /// still dials.
    #[tokio::test]
    async fn a_start_permit_places_only_its_own_dialing_call() {
        let state = session();
        let slot = CallSlot::default();
        let peer = SecretKey::generate().public();
        let StartedCall::Placed(call) = slot.start(peer) else {
            panic!("an idle slot takes the call");
        };

        state.request_start_call(CallId(call.0 + 1));
        {
            let mut requested = pin!(state.start_call_requested(&slot));
            assert!(poll!(&mut requested).is_pending(), "a permit for no call");
        }
        state.request_start_call(call);
        assert_eq!(state.start_call_requested(&slot).await, call);

        slot.hang_up(call, |_, _| {});
        state.request_start_call(call);
        let mut requested = pin!(state.start_call_requested(&slot));
        assert!(poll!(&mut requested).is_pending(), "the call is over");
    }

    #[tokio::test]
    async fn a_torn_down_or_dropped_session_is_stopped() {
        let state = session();
        assert_eq!(state.id(), state.id);
        let stopped = state.stop_session.clone();
        state.teardown().await;
        assert!(stopped.is_cancelled());

        let state = session();
        let stopped = state.stop_session.clone();
        drop(state);
        assert!(stopped.is_cancelled());
    }

    /// The handshake has gone over the only path of a loopback connection.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_primary_path_of_a_direct_connection_is_its_address() {
        let (_client, _server, connection, _inbound) = iroh_pair().await;
        let state = session();

        let path = state.sample_primary_path(&connection);

        assert_eq!(
            path,
            Some(PrimaryPath {
                relayed: false,
                remote_address: "127.0.0.1".to_string(),
            })
        );
    }

    #[test]
    fn room_admission_and_reconcile_requests_name_their_generation() {
        let state = session();
        assert!(!state.is_admitted_to_room(7));
        state.admit_to_room(7);
        assert!(state.is_admitted_to_room(7));
        assert!(!state.is_admitted_to_room(8));
        state.leave_room(8);
        assert!(state.is_admitted_to_room(7), "leaving another generation");
        state.leave_room(7);
        assert!(!state.is_admitted_to_room(7));

        assert_eq!(state.take_room_reconcile_generation(), None);
        state.notify_room_reconcile(7);
        assert_eq!(state.take_room_reconcile_generation(), Some(7));
        assert_eq!(state.take_room_reconcile_generation(), None);
    }

    #[test]
    fn relay_identifier_uses_short_distinct_part_of_domain() {
        let production: RelayUrl = "https://use1-1.relay.n0.iroh.link."
            .parse()
            .expect("valid production relay URL");
        let custom: RelayUrl = "https://relay.example.com"
            .parse()
            .expect("valid custom relay URL");

        assert_eq!(relay_identifier(&production), "use1-1");
        assert_eq!(relay_identifier(&custom), "relay.example");
    }

    #[test]
    fn relay_identifier_keeps_ip_and_port_for_local_relays() {
        let local: RelayUrl = "https://127.0.0.1:3340"
            .parse()
            .expect("valid local relay URL");

        assert_eq!(relay_identifier(&local), "127.0.0.1:3340");
    }

    #[test]
    fn relay_identifier_puts_an_ipv6_address_in_brackets_only_before_a_port() {
        let with_port: RelayUrl = "https://[2001:db8::7]:3340"
            .parse()
            .expect("valid relay URL with a port");
        let without_port: RelayUrl = "https://[2001:db8::7]"
            .parse()
            .expect("valid relay URL without a port");

        assert_eq!(relay_identifier(&with_port), "[2001:db8::7]:3340");
        assert_eq!(relay_identifier(&without_port), "2001:db8::7");
    }

    #[test]
    fn relay_identifier_of_a_url_without_a_host_is_unknown() {
        let hostless: RelayUrl = "mailto:relay@example.com"
            .parse()
            .expect("a URL that names no host");

        assert_eq!(relay_identifier(&hostless), "unknown");
    }

    #[test]
    fn a_room_that_ends_discards_only_a_request_to_offer_itself() {
        let session = session();
        session.notify_room_reconcile(7);
        assert!(session.discard_room_reconcile(7));
        assert_eq!(session.take_room_reconcile_generation(), None);
        assert!(!session.discard_room_reconcile(7));

        session.notify_room_reconcile(8);
        assert!(!session.discard_room_reconcile(7));
        assert!(
            session
                .reconcile_room_call
                .notified()
                .now_or_never()
                .is_some()
        );
        assert_eq!(session.take_room_reconcile_generation(), Some(8));
    }

    #[tokio::test]
    async fn finished_room_predecessor_cannot_be_restored_after_replacement_aborts() {
        let predecessor = Arc::new(session());
        let replacement = session();

        replacement
            .defer_room_predecessor(Arc::clone(&predecessor))
            .await;
        predecessor.mark_finished();

        let predecessor = replacement.take_deferred_room_predecessor().await.unwrap();
        assert!(!predecessor.can_restore_room_predecessor());
    }
}
