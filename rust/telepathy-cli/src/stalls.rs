//! Frontend stalls for system tests.
//!
//! A real frontend can be slow to answer a core callback (a frozen UI thread, a
//! paused Dart isolate) and an audio device can take seconds to open. The CLI
//! models both on request: a stall parks every matching callback or audio host
//! call until it is released, and announces each parked call with a
//! callback_stalled event so a scenario can synchronize on it. Nothing is
//! stalled unless a scenario arms a stall, so default behavior is unchanged.

use crate::events::Event;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use telepathy_audio::devices::{AudioDeviceInfo, AudioDeviceList, AudioHost, DeviceError};
#[cfg(not(target_family = "wasm"))]
use telepathy_audio::internal::traits::AudioInput;
use telepathy_audio::internal::traits::AudioOutput;
use telepathy_audio::io::StreamErrorCallback;
use telepathy_core::types::Contact;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::watch;

/// The frontend calls a scenario can stall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StallKind {
    /// The manager_active(Stopped) callback.
    ManagerStopped,
    /// The session_status(Connecting) callback, optionally for one contact.
    SessionConnecting,
    /// The get_contact lookup, optionally for one contact. The lookup result
    /// is taken when the call arrives, so a parked lookup answers with what
    /// the frontend knew at that time.
    GetContact,
    /// The audio host's input_sample_rate query (call and room setup).
    AudioInputSampleRate,
    /// The audio host's open_input (call and room controller setup).
    AudioInputOpen,
    /// The terminal `call_state(CallEnded)` delivery. Every other call state
    /// is delivered at once, so a call still connects while this is armed.
    CallEnded,
    /// The statistics `post`.
    Statistics,
    /// The chat `message_received` delivery.
    MessageReceived,
}

impl StallKind {
    pub fn accepts_contact(self) -> bool {
        matches!(self, Self::SessionConnecting | Self::GetContact)
    }
}

/// Which peer a stalled call is about.
pub enum StallTarget<'a> {
    Any,
    PeerId(&'a str),
    PeerBytes(&'a [u8]),
}

struct Gate {
    contact: Option<Contact>,
    released: Mutex<bool>,
    condvar: Condvar,
    released_tx: watch::Sender<bool>,
}

impl Gate {
    fn new(contact: Option<Contact>) -> Self {
        Self {
            contact,
            released: Mutex::new(false),
            condvar: Condvar::new(),
            released_tx: watch::channel(false).0,
        }
    }

    fn matches(&self, target: &StallTarget<'_>) -> bool {
        let Some(contact) = self.contact.as_ref() else {
            return true;
        };
        match target {
            StallTarget::Any => true,
            StallTarget::PeerId(peer) => contact.peer_id() == *peer,
            StallTarget::PeerBytes(peer) => contact.id_eq(peer.to_vec()),
        }
    }

    fn release(&self) {
        *lock(&self.released) = true;
        self.condvar.notify_all();
        self.released_tx.send_replace(true);
    }

    async fn wait(&self) {
        let mut released = self.released_tx.subscribe();
        let _ = released.wait_for(|released| *released).await;
    }

    fn wait_blocking(&self) {
        let mut released = lock(&self.released);
        while !*released {
            released = self
                .condvar
                .wait(released)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Armed stalls, shared by the callbacks, the audio host and the command loop.
#[derive(Clone)]
pub struct Stalls {
    gates: Arc<Mutex<HashMap<StallKind, Arc<Gate>>>>,
    prompt_crashes: Arc<Mutex<Vec<Option<String>>>>,
    events: UnboundedSender<Event>,
}

impl Stalls {
    pub fn new(events: UnboundedSender<Event>) -> Self {
        Self {
            gates: Arc::default(),
            prompt_crashes: Arc::default(),
            events,
        }
    }

    /// Arms a one-shot crash of the next accept prompt for contact_id (any
    /// contact when None).
    pub fn arm_prompt_crash(&self, contact_id: Option<String>) {
        lock(&self.prompt_crashes).push(contact_id);
    }

    /// Consumes an armed prompt crash matching contact_id and announces it.
    /// The caller then panics inside the prompt callback.
    pub fn take_prompt_crash(&self, contact_id: &str) -> bool {
        let mut crashes = lock(&self.prompt_crashes);
        let Some(position) = crashes
            .iter()
            .position(|armed| armed.as_deref().is_none_or(|armed| armed == contact_id))
        else {
            return false;
        };
        crashes.remove(position);
        let _ = self.events.send(Event::CallbackCrashed {
            callback: "accept_call".to_string(),
            contact_id: contact_id.to_string(),
        });
        true
    }

    /// Arms a stall; re-arming a kind releases calls parked on the old stall.
    pub fn arm(&self, kind: StallKind, contact: Option<Contact>) {
        let previous = lock(&self.gates).insert(kind, Arc::new(Gate::new(contact)));
        if let Some(previous) = previous {
            previous.release();
        }
    }

    /// Disarms a stall and releases every call parked on it. Returns false if
    /// the kind was not armed.
    pub fn release(&self, kind: StallKind) -> bool {
        let gate = lock(&self.gates).remove(&kind);
        gate.map(|gate| gate.release()).is_some()
    }

    pub fn release_all(&self) {
        let gates: Vec<_> = lock(&self.gates).drain().map(|(_, gate)| gate).collect();
        for gate in gates {
            gate.release();
        }
    }

    /// Parks an async callback while kind is armed for target.
    pub async fn hold(&self, kind: StallKind, target: StallTarget<'_>) {
        if let Some(gate) = self.parked_gate(kind, &target) {
            gate.wait().await;
        }
    }

    /// Parks a synchronous audio host call while kind is armed.
    ///
    /// The audio host is called on a runtime worker. Blocking that worker
    /// outright would strand the tasks it already queued (tokio's LIFO slot
    /// cannot be stolen), including the event forwarder woken by the
    /// callback_stalled event, and with a one-worker runtime it would stop
    /// the runtime altogether, so the wait hands the worker off first. The
    /// replacement worker comes from the blocking pool, which main sizes for it.
    pub fn hold_blocking(&self, kind: StallKind) {
        if let Some(gate) = self.parked_gate(kind, &StallTarget::Any) {
            match tokio::runtime::Handle::try_current() {
                Ok(handle)
                    if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread =>
                {
                    tokio::task::block_in_place(|| gate.wait_blocking());
                }
                _ => gate.wait_blocking(),
            }
        }
    }

    fn parked_gate(&self, kind: StallKind, target: &StallTarget<'_>) -> Option<Arc<Gate>> {
        let gate = lock(&self.gates).get(&kind).cloned()?;
        if !gate.matches(target) {
            return None;
        }
        let _ = self.events.send(Event::CallbackStalled {
            callback: kind,
            contact_id: gate.contact.as_ref().map(Contact::id),
        });
        Some(gate)
    }
}

/// Audio host wrapper that lets scenarios stall input setup, modelling an
/// input device that takes a long time to report its format or to open.
#[derive(Clone)]
pub struct StallingAudioHost<H> {
    inner: H,
    stalls: Stalls,
}

impl<H> StallingAudioHost<H> {
    pub fn new(inner: H, stalls: Stalls) -> Self {
        Self { inner, stalls }
    }
}

impl<H: AudioHost> AudioHost for StallingAudioHost<H> {
    type InputStream = H::InputStream;
    type OutputStream = H::OutputStream;

    fn list_input_devices(&self) -> Result<Vec<AudioDeviceInfo>, DeviceError> {
        self.inner.list_input_devices()
    }

    fn list_output_devices(&self) -> Result<Vec<AudioDeviceInfo>, DeviceError> {
        self.inner.list_output_devices()
    }

    fn list_all_devices(&self) -> Result<AudioDeviceList, DeviceError> {
        self.inner.list_all_devices()
    }

    fn input_sample_rate(&self, device_id: Option<&str>) -> Result<u32, DeviceError> {
        self.stalls.hold_blocking(StallKind::AudioInputSampleRate);
        self.inner.input_sample_rate(device_id)
    }

    fn output_sample_rate(&self, device_id: Option<&str>) -> Result<u32, DeviceError> {
        self.inner.output_sample_rate(device_id)
    }

    #[cfg(not(target_family = "wasm"))]
    fn open_input(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioInput + Send + 'static, u32, Self::InputStream), DeviceError> {
        self.stalls.hold_blocking(StallKind::AudioInputOpen);
        self.inner.open_input(device_id, error_callback)
    }

    fn open_output(
        &self,
        device_id: Option<&str>,
        error_callback: Option<StreamErrorCallback>,
    ) -> Result<(impl AudioOutput + Send + 'static, u32, Self::OutputStream), DeviceError> {
        self.inner.open_output(device_id, error_callback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
    use tokio::time::timeout;

    // Real iroh peer ids captured from system-test transcripts.
    const BOB_PEER: &str = "5a1f11ff1b2d254f0da4a8902b93356f5cea041fdd89c662adb9ccdb3e66e01b";
    const CAROL_PEER: &str = "d51fd0c05f26fa8c107bd70ca8c530a20bf549350a4c214776e8cc941d194fba";

    fn contact(id: &str, peer: &str) -> Contact {
        Contact::from_parts(id.to_string(), format!("{id} 🎧"), peer.to_string(), 0.0)
            .expect("valid contact")
    }

    fn peer_bytes(peer: &str) -> Vec<u8> {
        (0..peer.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&peer[index..index + 2], 16).expect("hex"))
            .collect()
    }

    fn stalls() -> (Stalls, UnboundedReceiver<Event>) {
        let (tx, rx) = unbounded_channel();
        (Stalls::new(tx), rx)
    }

    fn stalled(event: Event) -> (StallKind, Option<String>) {
        match event {
            Event::CallbackStalled {
                callback,
                contact_id,
            } => (callback, contact_id),
            other => panic!("expected callback_stalled, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn unarmed_calls_pass_without_events() {
        let (stalls, mut events) = stalls();

        timeout(
            Duration::from_secs(1),
            stalls.hold(StallKind::ManagerStopped, StallTarget::Any),
        )
        .await
        .expect("no stall armed");
        stalls.hold_blocking(StallKind::AudioInputOpen);

        assert!(events.try_recv().is_err());
        assert!(!stalls.release(StallKind::ManagerStopped));
    }

    #[tokio::test]
    async fn contact_stall_parks_only_that_contact_until_released() {
        let (stalls, mut events) = stalls();
        stalls.arm(StallKind::GetContact, Some(contact("bob", BOB_PEER)));

        let carol = peer_bytes(CAROL_PEER);
        timeout(
            Duration::from_secs(1),
            stalls.hold(StallKind::GetContact, StallTarget::PeerBytes(&carol)),
        )
        .await
        .expect("another contact's lookup must not park");
        assert!(events.try_recv().is_err());

        let parked = {
            let stalls = stalls.clone();
            tokio::spawn(async move {
                let bob = peer_bytes(BOB_PEER);
                stalls
                    .hold(StallKind::GetContact, StallTarget::PeerBytes(&bob))
                    .await;
            })
        };
        let event = timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("parked call is announced")
            .expect("event channel open");
        assert_eq!(
            stalled(event),
            (StallKind::GetContact, Some("bob".to_string()))
        );
        assert!(!parked.is_finished());

        assert!(stalls.release(StallKind::GetContact));
        timeout(Duration::from_secs(1), parked)
            .await
            .expect("release unparks the lookup")
            .expect("task ran");
    }

    #[tokio::test]
    async fn session_stall_matches_peer_id_strings() {
        let (stalls, mut events) = stalls();
        stalls.arm(StallKind::SessionConnecting, Some(contact("bob", BOB_PEER)));

        timeout(
            Duration::from_secs(1),
            stalls.hold(
                StallKind::SessionConnecting,
                StallTarget::PeerId(CAROL_PEER),
            ),
        )
        .await
        .expect("carol's status must not park");

        let parked = {
            let stalls = stalls.clone();
            tokio::spawn(async move {
                stalls
                    .hold(StallKind::SessionConnecting, StallTarget::PeerId(BOB_PEER))
                    .await;
            })
        };
        let event = events.recv().await.expect("announced");
        assert_eq!(stalled(event).0, StallKind::SessionConnecting);
        stalls.release_all();
        timeout(Duration::from_secs(1), parked)
            .await
            .expect("release_all unparks")
            .expect("task ran");
    }

    #[tokio::test]
    async fn blocking_stall_parks_the_thread_until_released() {
        let (stalls, mut events) = stalls();
        stalls.arm(StallKind::AudioInputOpen, None);

        let parked = {
            let stalls = stalls.clone();
            std::thread::spawn(move || stalls.hold_blocking(StallKind::AudioInputOpen))
        };
        let event = events.recv().await.expect("announced");
        assert_eq!(stalled(event), (StallKind::AudioInputOpen, None));
        assert!(!parked.is_finished());

        // Re-arming releases the calls parked on the previous stall.
        stalls.arm(StallKind::AudioInputOpen, None);
        parked.join().expect("thread released");
        assert!(stalls.release(StallKind::AudioInputOpen));
    }

    #[test]
    fn prompt_crash_is_one_shot_and_contact_scoped() {
        let (stalls, mut events) = stalls();
        assert!(!stalls.take_prompt_crash("alice"), "nothing armed");

        stalls.arm_prompt_crash(Some("alice".to_string()));
        assert!(!stalls.take_prompt_crash("zoë"), "another contact's prompt");
        assert!(stalls.take_prompt_crash("alice"));
        assert!(
            !stalls.take_prompt_crash("alice"),
            "consumed by the first prompt"
        );

        match events.try_recv().expect("crash announced") {
            Event::CallbackCrashed {
                callback,
                contact_id,
            } => assert_eq!(
                (callback.as_str(), contact_id.as_str()),
                ("accept_call", "alice")
            ),
            other => panic!("unexpected {other:?}"),
        }
        assert!(
            events.try_recv().is_err(),
            "only the consumed crash is announced"
        );
    }
}
