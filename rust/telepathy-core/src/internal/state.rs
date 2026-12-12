use crate::internal::call::slot::{CallSlot, CallSlotSnapshot, CallSlotState};
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::media::{AudioControls, EarlyCallState};
use crate::internal::messages::{ProtocolMessage, RoomMessage};
use crate::internal::runtime::RuntimeIntent;
use crate::internal::video::{VideoMediaDescriptor, VideoSessions};
use crate::types::{
    CodecConfig, NetworkConfig, RecordingConfig, ScreenshareConfig, SessionStatus, VideoSessionId,
    VideoStartOutcome, VideoStopOutcome, VideoTerminalReason,
};
use iroh::endpoint::{Connection, Path};
use iroh::{PublicKey, TransportAddr};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};
use std::time::Duration;
use tokio::select;
use tokio::sync::mpsc::Sender;
use tokio::sync::{Mutex, Notify, RwLock};
#[cfg(not(target_family = "wasm"))]
use tokio::time::interval;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info};
use uuid::Uuid;
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::interval;

#[derive(Clone, Default)]
pub struct CoreState {
    pub(crate) runtime: Arc<RuntimeIntent>,
    pub(crate) audio: Arc<AudioControls>,

    /// Authoritative global call-slot guard covering negotiation and active calls.
    pub call_slot: CallSlot,

    /// Monotonic room-generation counter. Bumped on every `join_room`
    /// acquisition, before the new `RoomState` is published. This is the room
    /// analog of `CallSlot::generation` and is captured into `RoomState` so
    /// `room_handshake` and `room_controller` can validate against the
    /// currently installed room.
    pub(crate) next_room_generation: Arc<AtomicU64>,

    /// Configuration for the screenshare functionality
    #[allow(dead_code)]
    pub(crate) screenshare_config: ScreenshareConfig,
}

impl CoreState {
    pub(crate) fn new(
        network_config: &NetworkConfig,
        screenshare_config: &ScreenshareConfig,
        codec_config: &CodecConfig,
    ) -> Self {
        Self {
            runtime: Arc::new(RuntimeIntent::new(network_config)),
            audio: Arc::new(AudioControls::new(codec_config)),
            screenshare_config: screenshare_config.clone(),
            ..Self::default()
        }
    }
}

pub(crate) fn room_hash_for_peers(peers: &[PublicKey]) -> u64 {
    peers.iter().fold(0u64, |acc, peer| {
        let mut hasher = DefaultHasher::new();
        peer.hash(&mut hasher);
        acc ^ hasher.finish()
    })
}

pub(crate) struct RoomState {
    pub(crate) peers: Vec<PublicKey>,

    pub(crate) sender: Sender<RoomMessage>,

    pub(crate) cancel: CancellationToken,

    pub(crate) end_call: Arc<Notify>,

    pub(crate) early_state: EarlyCallState,

    /// Monotonic ownership token bumped every time a new room is established.
    pub(crate) generation: u64,
}

impl RoomState {
    /// Computes the room hash from the current member list
    pub(crate) fn room_hash(&self) -> u64 {
        room_hash_for_peers(&self.peers)
    }
}

#[derive(Debug)]
pub(crate) enum VideoCommand {
    Start {
        config: RecordingConfig,
        descriptor: VideoMediaDescriptor,
        result: tokio::sync::oneshot::Sender<VideoStartOutcome>,
    },
    Stop {
        session_id: VideoSessionId,
        result: tokio::sync::oneshot::Sender<VideoStopOutcome>,
    },
}

/// shared values for a single session
#[derive(Debug)]
pub struct SessionState {
    /// identifies a unique session state
    pub(crate) id: Uuid,

    /// signals the session to initiate a call
    pub start_call: Notify,

    pub(crate) reconcile_room_call: Notify,

    /// notifies during shutdown & manager restarts
    pub(crate) stop_session: CancellationToken,

    /// a reusable sender for messages while a call is active
    pub(crate) message_sender: Sender<ProtocolMessage>,

    /// a shared latency value for the session from iroh rtt
    pub(crate) latency: Arc<AtomicUsize>,

    /// a shared upload bandwidth value for the session
    pub(crate) upload_bandwidth: Arc<AtomicUsize>,

    /// a shared download bandwidth value for the session
    pub(crate) download_bandwidth: Arc<AtomicUsize>,

    pub(crate) end_call: Arc<Notify>,

    /// Call-slot generation targeted by the latest local hang-up on this session.
    /// `end_call` permits outlive the call they were raised for, so consumers only
    /// honor a permit whose generation still owns the slot (see [`Self::end_call_requested`]).
    end_call_generation: AtomicU64,

    pub(crate) video: Arc<VideoSessions>,
    video_commands: RwLock<Option<(CallSlotSnapshot, Sender<VideoCommand>)>>,

    finished: CancellationToken,

    /// Set when this session was replaced by an outbound collision winner (our own
    /// dial completing against a live session); a pending accept prompt then parks
    /// for adoption by the replacement instead of being cancelled.
    replaced_by_outbound: AtomicBool,

    /// Set when the last direct call on this session ended with our own `Goodbye` (local
    /// hang-up or stream error) before we read the peer's. If the peer hung up at the same
    /// time, its goodbye for that finished call is still in flight. See
    /// [`Self::observe_peer_message`].
    crossing_goodbye_possible: AtomicBool,

    room_admission: AtomicU64,

    reconcile_room_generation: AtomicU64,

    deferred_room_predecessor: Mutex<Option<Arc<SessionState>>>,
}

impl SessionState {
    pub(crate) fn new(message_sender: &Sender<ProtocolMessage>, video: VideoSessions) -> Self {
        Self {
            id: Uuid::new_v4(),
            start_call: Notify::new(),
            reconcile_room_call: Notify::new(),
            stop_session: Default::default(),
            message_sender: message_sender.clone(),
            latency: Default::default(),
            upload_bandwidth: Default::default(),
            download_bandwidth: Default::default(),
            end_call: Default::default(),
            end_call_generation: AtomicU64::new(0),
            video: Arc::new(video),
            video_commands: RwLock::new(None),
            finished: Default::default(),
            replaced_by_outbound: AtomicBool::new(false),
            crossing_goodbye_possible: AtomicBool::new(false),
            room_admission: AtomicU64::new(0),
            reconcile_room_generation: AtomicU64::new(0),
            deferred_room_predecessor: Default::default(),
        }
    }

    pub(crate) async fn open_video_commands(
        &self,
        owner: CallSlotSnapshot,
    ) -> tokio::sync::mpsc::Receiver<VideoCommand> {
        let (sender, receiver) = tokio::sync::mpsc::channel(8);
        *self.video_commands.write().await = Some((owner, sender));
        receiver
    }

    pub(crate) async fn video_commands(
        &self,
        owner: CallSlotSnapshot,
    ) -> Option<Sender<VideoCommand>> {
        self.video_commands
            .read()
            .await
            .as_ref()
            .filter(|(registered, sender)| {
                *registered == owner && !sender.is_closed() && !self.stop_session.is_cancelled()
            })
            .map(|(_, sender)| sender.clone())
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

    /// Records that the direct call on this session just ended with our goodbye, so a
    /// goodbye the peer wrote for the same call may cross it and arrive after the call.
    pub(crate) fn expect_crossing_goodbye(&self) {
        self.crossing_goodbye_possible.store(true, Relaxed);
    }

    /// Tracks a message read from the peer outside a call and returns whether it is the
    /// goodbye for the previous call that crossed ours (see [`Self::expect_crossing_goodbye`]).
    ///
    /// The peer writes that goodbye from inside the previous call, so it reaches us ahead of
    /// everything the peer sends after that call: keep-alives, a `Hello`, or an answer to
    /// our next `Hello`. Any such message therefore proves no crossing goodbye is still
    /// pending. Chat and video were written during the previous call and may sit ahead of
    /// the goodbye, so they leave the record untouched.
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

    /// Asks the direct call that owns `owner` on this session to hang up.
    pub(crate) fn request_end_call(&self, owner: CallSlotSnapshot) {
        self.end_call_generation.store(owner.generation, Release);
        self.end_call.notify_one();
    }

    /// Resolves once a local hang-up targets the call that currently owns `call_slot`.
    ///
    /// A hang-up that lands after its call stopped polling (between the controller exiting
    /// and the slot release), or a stream error reported after the controller is gone,
    /// leaves an `end_call` permit behind. Such permits name an older generation and are
    /// consumed and dropped here so they cannot end a later call on the same session.
    /// Session teardown is signalled through `stop_session`, which every consumer polls.
    pub(crate) async fn end_call_requested(&self, call_slot: &CallSlot) {
        loop {
            self.end_call.notified().await;
            let target = self.end_call_generation.load(Acquire);
            match call_slot.snapshot() {
                Ok(current)
                    if current.state == CallSlotState::Idle || current.generation != target =>
                {
                    debug!(
                        event = "stale_end_call_discarded",
                        target_generation = target,
                        current = ?current,
                    );
                }
                _ => return,
            }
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

    /// Test-only constructor that creates a fresh `SessionState` with a
    /// unique `id` and a dummy `message_sender`. Used by integration tests
    /// to simulate a "fresh replacement session" entry in `session_states`
    /// without actually dialing a new connection. The dummy sender has no
    /// attached receiver and is never written to in test scenarios, so the
    /// dropped-on-drop sender is sufficient.
    #[cfg(feature = "integration-testing")]
    pub fn new_for_test() -> Self {
        let (tx, _rx) = tokio::sync::mpsc::channel::<ProtocolMessage>(1);
        Self::new(
            &tx,
            VideoSessions::new(String::new(), tokio::sync::mpsc::unbounded_channel().0),
        )
    }

    /// Returns the unique identifier for this session state.
    pub fn id(&self) -> Uuid {
        self.id
    }

    pub(crate) async fn teardown(&self) {
        // stops the session loop and any call or negotiation on it; `end_call` is reserved
        // for local hang-ups so a call can tell the two apart
        self.stop_session.cancel();
        self.video.stop_all(VideoTerminalReason::Teardown).await;
    }

    /// monitors the session connection to update bandwidth, latency, and push session statuses
    pub(crate) async fn connection_monitor<C>(
        &self,
        connection: Connection,
        callbacks: Arc<C>,
        peer: PublicKey,
    ) where
        C: CoreCallbacks + Send + Sync + 'static,
    {
        let mut interval = interval(Duration::from_secs(1));
        interval.tick().await;

        loop {
            select! {
                _ = self.stop_session.cancelled() => break,
                _ = interval.tick() => {
                    if connection.close_reason().is_some() {
                        break;
                    }

                    // track overall bandwidth across all connections
                    self.upload_bandwidth.store(connection.stats().udp_tx.bytes as usize, Relaxed);
                    self.download_bandwidth.store(connection.stats().udp_rx.bytes as usize, Relaxed);

                    let paths = connection.paths();
                    let mut max_data = u64::MIN;
                    let mut primary_connection: Option<Path> = None;

                    for path in paths.iter() {
                        let stats = path.stats();
                        // Log scalar fields only: `Path`'s Debug output includes the whole
                        // QUIC connection state, which is costly to format every second for
                        // every path of every session.
                        debug!(
                            event = "connection_path",
                            path.id = ?path.id(),
                            path.remote = ?path.remote_addr(),
                            path.selected = path.is_selected(),
                            path.rtt_ms = path.rtt().as_millis() as u64,
                        );

                        // the connection with the most bandwidth should be considered primary
                        let bandwidth = stats.udp_rx.bytes + stats.udp_tx.bytes;
                        if bandwidth > max_data {
                            max_data = bandwidth;
                            primary_connection = Some(path);
                        }
                    }

                    if let Some(primary_connection) = primary_connection {
                        self.latency.store(primary_connection.rtt().as_millis() as usize, Relaxed);

                        callbacks
                            .session_status(
                                SessionStatus::Connected {
                                    relayed: primary_connection.is_relay(),
                                    remote_address: match primary_connection.remote_addr() {
                                        TransportAddr::Ip(socket) => socket.ip().to_string(),
                                        TransportAddr::Relay(relay_url) => relay_identifier(relay_url),
                                        TransportAddr::Custom(_) => "custom".to_string(),
                                        _ => "unknown".to_string(),
                                    },
                                },
                                peer,
                            )
                            .await;
                    } else {
                        info!(event = "no_primary_connection", peer.id = %peer)
                    }
                }
            }
        }
    }
}

impl Drop for SessionState {
    fn drop(&mut self) {
        self.stop_session.cancel();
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

#[cfg(test)]
mod relay_tests {
    use super::relay_identifier;
    use iroh::RelayUrl;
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
}
