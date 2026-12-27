use crate::events::Event;
use crate::stalls::{StallKind, StallTarget, Stalls};
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use telepathy_core::internal::callbacks::{EventAnswer, EventHandler};
use telepathy_core::types::{
    CallState, Contact, CoreEvent, ManagerState, ReceivedChat, SessionStatus,
};
use tokio::sync::{RwLock, Semaphore};
use tokio::task::AbortHandle;

#[derive(Clone)]
pub struct Hub {
    pub event_tx: tokio::sync::mpsc::UnboundedSender<Event>,
    pub contacts: Arc<RwLock<HashMap<String, Contact>>>,
    /// join_room commands dispatched with wait: false, keyed by command id.
    pub detached_joins: Arc<StdMutex<HashMap<String, AbortHandle>>>,
    /// Admits one chat message at a time to the output. The others wait in
    /// their handler, where the core still counts them against the call.
    chat_output: Arc<Semaphore>,
    stalls: Stalls,
}

impl Hub {
    pub fn new(event_tx: tokio::sync::mpsc::UnboundedSender<Event>) -> Self {
        Self {
            stalls: Stalls::new(event_tx.clone()),
            event_tx,
            contacts: Arc::new(RwLock::new(HashMap::new())),
            detached_joins: Arc::default(),
            chat_output: Arc::new(Semaphore::new(1)),
        }
    }

    pub fn stalls(&self) -> &Stalls {
        &self.stalls
    }

    /// The core's event handler: one ordered stream of CLI events, parking on
    /// an armed stall before the event is printed.
    pub fn event_handler(&self) -> EventHandler {
        let contacts = Arc::clone(&self.contacts);
        let tx = self.event_tx.clone();
        let chat_output = Arc::clone(&self.chat_output);
        let stalls = self.stalls.clone();
        Arc::new(move |event| {
            let (contacts, tx, chat_output, stalls) = (
                contacts.clone(),
                tx.clone(),
                chat_output.clone(),
                stalls.clone(),
            );
            Box::pin(async move {
                match event {
                    CoreEvent::IncomingCall(call) => {
                        // The prompt's request_id is the core's prompt id, so
                        // accept_call answers it without a map.
                        let contact_id = contacts
                            .read()
                            .await
                            .values()
                            .find(|contact| contact.peer_id() == call.peer_id)
                            .map(Contact::id)
                            .unwrap_or_else(|| call.peer_id.clone());
                        // A frontend that cannot show the prompt fails the
                        // handler, and the core declines the offer at once.
                        if stalls.take_prompt_crash(&contact_id) {
                            return Err("the accept prompt crashed (crash_accept_prompt)".into());
                        }
                        let _ = tx.send(Event::AcceptCallPrompt {
                            request_id: call.prompt_id.to_string(),
                            contact_id,
                            has_ringtone: call.ringtone.is_some(),
                        });
                    }
                    CoreEvent::IncomingCallClosed { prompt_id } => {
                        let _ = tx.send(Event::AcceptCallCanceled {
                            request_id: prompt_id.to_string(),
                        });
                    }
                    CoreEvent::Call { call_id, state } => {
                        if matches!(state, CallState::CallEnded(..)) {
                            stalls.hold(StallKind::CallEnded, StallTarget::Any).await;
                        }
                        let _ = tx.send(Event::CallState { call_id, state });
                    }
                    CoreEvent::Session { peer_id, status } => {
                        if matches!(status, SessionStatus::Connecting) {
                            stalls
                                .hold(StallKind::SessionConnecting, StallTarget::PeerId(&peer_id))
                                .await;
                        }
                        let _ = tx.send(Event::SessionStatus {
                            peer: peer_id,
                            status,
                        });
                    }
                    CoreEvent::Statistics(stats) => {
                        stalls.hold(StallKind::Statistics, StallTarget::Any).await;
                        let _ = tx.send(Event::from(stats));
                    }
                    CoreEvent::Chat(message) => {
                        stalls
                            .hold(StallKind::MessageReceived, StallTarget::Any)
                            .await;
                        // Nothing closes the semaphore.
                        if let Ok(permit) = chat_output.acquire_owned().await {
                            let ReceivedChat {
                                call_id,
                                peer_id,
                                text,
                                time,
                                attachments,
                            } = message;
                            let _ = tx.send(Event::MessageReceived {
                                call_id,
                                text,
                                peer: peer_id,
                                time,
                                attachments,
                                output_turn: Arc::new(permit),
                            });
                        }
                    }
                    CoreEvent::Manager(state) => {
                        if matches!(state, ManagerState::Stopped) {
                            stalls
                                .hold(StallKind::ManagerStopped, StallTarget::Any)
                                .await;
                        }
                        let _ = tx.send(Event::ManagerActive(state));
                    }
                    CoreEvent::Video(event) => {
                        let _ = tx.send(Event::VideoLifecycle { event });
                    }
                }
                Ok(())
            }) as EventAnswer
        })
    }
}
