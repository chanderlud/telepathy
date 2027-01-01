//! Frontend stalls for system tests, described in docs/CLI.md. An armed stall parks
//! every matching callback or audio host call until it is released.

use crate::protocol::Event;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use telepathy_core::types::Contact;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StallKind {
    ManagerStopped,
    SessionConnecting,
    AudioInputSampleRate,
    AudioInputOpen,
    /// The terminal `CallEnded` only. A call still connects while this is armed.
    CallEnded,
    Statistics,
    MessageReceived,
}

impl StallKind {
    pub fn accepts_contact(self) -> bool {
        matches!(self, Self::SessionConnecting)
    }
}

pub enum StallTarget<'a> {
    Any,
    PeerId(&'a str),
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

    /// Consumes an armed prompt crash matching contact_id and announces it. The caller
    /// must then fail the event.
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

    pub async fn hold(&self, kind: StallKind, target: StallTarget<'_>) {
        if let Some(gate) = self.parked_gate(kind, &target) {
            gate.wait().await;
        }
    }

    /// Parks a synchronous audio host call while kind is armed. The core makes these calls
    /// on its device thread, so no runtime worker waits here.
    pub fn hold_blocking(&self, kind: StallKind) {
        if let Some(gate) = self.parked_gate(kind, &StallTarget::Any) {
            gate.wait_blocking();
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

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests;
