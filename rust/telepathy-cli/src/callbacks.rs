use crate::events::Event;
use crate::stalls::{StallKind, StallTarget, Stalls};
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use telepathy_core::native::NativeCallbacks;
use telepathy_core::types::{CallState, Contact, ManagerState, SessionStatus};
use tokio::sync::{Mutex, RwLock, Semaphore, oneshot, watch};
use tokio::task::AbortHandle;
use uuid::Uuid;

type PromptSlot = (oneshot::Sender<bool>, watch::Sender<bool>);

#[derive(Clone)]
pub struct Hub {
    pub event_tx: tokio::sync::mpsc::UnboundedSender<Event>,
    pub contacts: Arc<RwLock<HashMap<String, Contact>>>,
    pub pending_prompts: Arc<Mutex<HashMap<String, PromptSlot>>>,
    /// join_room commands dispatched with wait: false, keyed by command id.
    pub detached_joins: Arc<StdMutex<HashMap<String, AbortHandle>>>,
    /// Admits one chat message at a time to the output. The others wait in
    /// their callbacks, where the core still counts them against the call.
    chat_output: Arc<Semaphore>,
    stalls: Stalls,
}

impl Hub {
    pub fn new(event_tx: tokio::sync::mpsc::UnboundedSender<Event>) -> Self {
        Self {
            stalls: Stalls::new(event_tx.clone()),
            event_tx,
            contacts: Arc::new(RwLock::new(HashMap::new())),
            pending_prompts: Arc::new(Mutex::new(HashMap::new())),
            detached_joins: Arc::default(),
            chat_output: Arc::new(Semaphore::new(1)),
        }
    }

    pub fn stalls(&self) -> &Stalls {
        &self.stalls
    }

    pub fn build_callbacks(&self) -> NativeCallbacks {
        let contacts_for_get_contact = Arc::clone(&self.contacts);
        let contacts_for_get_contacts = Arc::clone(&self.contacts);
        let prompts_for_accept = Arc::clone(&self.pending_prompts);
        let tx_for_accept = self.event_tx.clone();
        let tx_for_call_state = self.event_tx.clone();
        let tx_for_session_status = self.event_tx.clone();
        let tx_for_statistics = self.event_tx.clone();
        let tx_for_message = self.event_tx.clone();
        let tx_for_manager = self.event_tx.clone();
        let tx_for_video = self.event_tx.clone();
        let stalls_for_get_contact = self.stalls.clone();
        let stalls_for_session_status = self.stalls.clone();
        let stalls_for_call_state = self.stalls.clone();
        let stalls_for_statistics = self.stalls.clone();
        let stalls_for_message = self.stalls.clone();
        let chat_output = Arc::clone(&self.chat_output);
        let stalls_for_manager = self.stalls.clone();
        let stalls_for_accept = self.stalls.clone();

        NativeCallbacks::new(
            move |contact_id, ringtone, response_tx, mut cancel_rx| {
                // Runs inside the core's prompt task, so this panic models a
                // crashed platform prompt: the core sees Err(JoinError).
                if stalls_for_accept.take_prompt_crash(&contact_id) {
                    panic!("accept prompt for {contact_id} crashed (crash_accept_prompt)");
                }
                let request_id = Uuid::new_v4().to_string();
                let request_id_for_cancel = request_id.clone();
                let prompts = Arc::clone(&prompts_for_accept);
                let tx = tx_for_accept.clone();

                tokio::spawn(async move {
                    let (cancel_tx, _) = watch::channel(false);
                    {
                        let mut guard = prompts.lock().await;
                        guard.insert(request_id.clone(), (response_tx, cancel_tx));
                    }

                    let _ = tx.send(Event::AcceptCallPrompt {
                        request_id,
                        contact_id,
                        has_ringtone: ringtone.is_some(),
                    });

                    loop {
                        if cancel_rx.changed().await.is_err() {
                            break;
                        }
                        if *cancel_rx.borrow() {
                            let removed = {
                                let mut guard = prompts.lock().await;
                                guard.remove(&request_id_for_cancel)
                            };
                            if removed.is_some() {
                                let _ = tx.send(Event::AcceptCallCanceled {
                                    request_id: request_id_for_cancel.clone(),
                                });
                            }
                            break;
                        }
                    }
                });
            },
            move |peer_id| {
                let contacts = Arc::clone(&contacts_for_get_contact);
                let stalls = stalls_for_get_contact.clone();
                Box::pin(async move {
                    let found = {
                        let guard = contacts.read().await;
                        guard.values().find(|c| c.id_eq(peer_id.clone())).cloned()
                    };
                    stalls
                        .hold(StallKind::GetContact, StallTarget::PeerBytes(&peer_id))
                        .await;
                    found
                })
            },
            move |state| {
                let tx = tx_for_call_state.clone();
                let stalls = stalls_for_call_state.clone();
                Box::pin(async move {
                    if matches!(state, CallState::CallEnded(..)) {
                        stalls.hold(StallKind::CallEnded, StallTarget::Any).await;
                    }
                    let _ = tx.send(Event::CallState { state });
                })
            },
            move |(peer, status)| {
                let tx = tx_for_session_status.clone();
                let stalls = stalls_for_session_status.clone();
                Box::pin(async move {
                    if matches!(status, SessionStatus::Connecting) {
                        stalls
                            .hold(StallKind::SessionConnecting, StallTarget::PeerId(&peer))
                            .await;
                    }
                    let _ = tx.send(Event::SessionStatus { peer, status });
                })
            },
            move |_| {
                let contacts = Arc::clone(&contacts_for_get_contacts);
                Box::pin(async move {
                    let guard = contacts.read().await;
                    guard.values().cloned().collect()
                })
            },
            move |stats| {
                let tx = tx_for_statistics.clone();
                let stalls = stalls_for_statistics.clone();
                Box::pin(async move {
                    stalls.hold(StallKind::Statistics, StallTarget::Any).await;
                    let _ = tx.send(Event::from(stats));
                })
            },
            move |message| {
                let tx = tx_for_message.clone();
                let stalls = stalls_for_message.clone();
                let chat_output = Arc::clone(&chat_output);
                Box::pin(async move {
                    stalls
                        .hold(StallKind::MessageReceived, StallTarget::Any)
                        .await;
                    // Nothing closes the semaphore.
                    if let Ok(permit) = chat_output.acquire_owned().await {
                        let _ = tx.send(Event::MessageReceived {
                            message,
                            output_turn: Arc::new(permit),
                        });
                    }
                })
            },
            move |state| {
                let tx = tx_for_manager.clone();
                let stalls = stalls_for_manager.clone();
                Box::pin(async move {
                    if matches!(state, ManagerState::Stopped) {
                        stalls
                            .hold(StallKind::ManagerStopped, StallTarget::Any)
                            .await;
                    }
                    let _ = tx.send(Event::ManagerActive(state));
                })
            },
            move |event| {
                let tx = tx_for_video.clone();
                Box::pin(async move {
                    let _ = tx.send(Event::VideoLifecycle { event });
                })
            },
        )
    }
}
