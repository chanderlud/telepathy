mod connection_monitor;
mod peer_silence;
mod room;
mod unexpected_messages;

use unexpected_messages::UnexpectedMessages;

use crate::engine::call::port::{CallInbox, CallPort};
use crate::engine::call::slot::{CallId, CallSlot};
use crate::engine::session::messages::ProtocolMessage;
use crate::engine::video::VideoSessions;
use crate::types::VideoTerminalReason;
use iroh::endpoint::WeakConnectionHandle;
use std::sync::Arc;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize};
use tokio::sync::{Mutex, Notify};
use tokio_util::sync::CancellationToken;
use tracing::debug;
use uuid::Uuid;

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

    pub fn id(&self) -> Uuid {
        self.id
    }

    pub(crate) async fn teardown(&self) {
        // stops the session loop and any call or negotiation on it; a local hang-up goes
        // through the call slot, so a call can tell the two apart
        self.stop_session.cancel();
        self.video.stop_all(VideoTerminalReason::Teardown).await;
    }
}

impl Drop for SessionState {
    fn drop(&mut self) {
        self.stop_session.cancel();
    }
}

#[cfg(test)]
mod tests;
