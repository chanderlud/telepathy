use super::stalls::{StallKind, StallTarget, Stalls};
use crate::protocol::{Event, OutputTurn};
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use telepathy_core::engine::frontend_events::{EventAnswer, EventHandler};
use telepathy_core::types::{
    CallState, Contact, CoreEvent, ManagerState, ReceivedChat, SessionStatus,
};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{RwLock, Semaphore};
use tokio::task::AbortHandle;

#[derive(Clone)]
pub struct Hub {
    pub event_tx: UnboundedSender<Event>,
    pub contacts: Arc<RwLock<HashMap<String, Contact>>>,
    /// join_room commands dispatched with wait: false, keyed by command id.
    pub detached_joins: Arc<StdMutex<HashMap<String, AbortHandle>>>,
    /// Each of these admits one line of its kind at a time to the output. The others
    /// wait in their handler, where the core still holds them back.
    chat_output: Arc<Semaphore>,
    statistics_output: Arc<Semaphore>,
    video_output: Arc<Semaphore>,
    stalls: Stalls,
}

impl Hub {
    pub fn new(event_tx: UnboundedSender<Event>) -> Self {
        Self {
            stalls: Stalls::new(event_tx.clone()),
            event_tx,
            contacts: Arc::new(RwLock::new(HashMap::new())),
            detached_joins: Arc::default(),
            chat_output: Arc::new(Semaphore::new(1)),
            statistics_output: Arc::new(Semaphore::new(1)),
            video_output: Arc::new(Semaphore::new(1)),
        }
    }

    pub async fn contact_by_id(&self, contact_id: &str) -> Result<Contact, String> {
        let contacts = self.contacts.read().await;
        contacts
            .get(contact_id)
            .cloned()
            .ok_or_else(|| format!("unknown contact_id: {contact_id}"))
    }

    pub fn stalls(&self) -> &Stalls {
        &self.stalls
    }

    pub fn event_handler(&self) -> EventHandler {
        let contacts = Arc::clone(&self.contacts);
        let tx = self.event_tx.clone();
        let chat_output = Arc::clone(&self.chat_output);
        let statistics_output = Arc::clone(&self.statistics_output);
        let video_output = Arc::clone(&self.video_output);
        let stalls = self.stalls.clone();
        Arc::new(move |event| {
            let (contacts, tx, chat_output, statistics_output, video_output, stalls) = (
                contacts.clone(),
                tx.clone(),
                chat_output.clone(),
                statistics_output.clone(),
                video_output.clone(),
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
                        send_and_wait(&tx, |output_turn| Event::AcceptCallPrompt {
                            request_id: call.prompt_id.to_string(),
                            contact_id,
                            has_ringtone: call.ringtone.is_some(),
                            output_turn,
                        })
                        .await;
                    }
                    // The core gives at most one of these for each prompt.
                    CoreEvent::IncomingCallClosed { prompt_id } => {
                        let _ = tx.send(Event::AcceptCallCanceled {
                            request_id: prompt_id.to_string(),
                        });
                    }
                    CoreEvent::Call { call_id, state } => {
                        if matches!(state, CallState::CallEnded(..)) {
                            stalls.hold(StallKind::CallEnded, StallTarget::Any).await;
                        }
                        send_and_wait(&tx, |output_turn| Event::CallState {
                            call_id,
                            state,
                            output_turn,
                        })
                        .await;
                    }
                    CoreEvent::Session { peer_id, status } => {
                        if matches!(status, SessionStatus::Connecting) {
                            stalls
                                .hold(StallKind::SessionConnecting, StallTarget::PeerId(&peer_id))
                                .await;
                        }
                        send_and_wait(&tx, |output_turn| Event::SessionStatus {
                            peer: peer_id,
                            status,
                            output_turn,
                        })
                        .await;
                    }
                    CoreEvent::Statistics(stats) => {
                        stalls.hold(StallKind::Statistics, StallTarget::Any).await;
                        if let Some(output_turn) = output_turn(statistics_output).await {
                            let _ = tx.send(Event::statistics(stats, output_turn));
                        }
                    }
                    CoreEvent::Chat(message) => {
                        stalls
                            .hold(StallKind::MessageReceived, StallTarget::Any)
                            .await;
                        if let Some(output_turn) = output_turn(chat_output).await {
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
                                output_turn,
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
                        if let Some(output_turn) = output_turn(video_output).await {
                            let _ = tx.send(Event::VideoLifecycle { event, output_turn });
                        }
                    }
                }
                Ok(())
            }) as EventAnswer
        })
    }
}

/// Waits until the previous line of this kind is written.
async fn output_turn(lines: Arc<Semaphore>) -> Option<OutputTurn> {
    // Nothing closes the semaphore.
    lines.acquire_owned().await.ok().map(Arc::new)
}

/// Queues the event at once, which keeps the order of the events, and answers only when
/// its line is written. Until then the core counts the event as unanswered.
async fn send_and_wait(events: &UnboundedSender<Event>, event: impl FnOnce(OutputTurn) -> Event) {
    let line = Arc::new(Semaphore::new(1));
    if let Ok(turn) = Arc::clone(&line).try_acquire_owned() {
        let _ = events.send(event(Arc::new(turn)));
    }
    // The writer drops the line and its turn with it.
    let _ = line.acquire().await;
}

#[cfg(test)]
mod tests {
    use super::Hub;
    use crate::protocol::Event;
    use telepathy_core::types::{Contact, CoreEvent, IncomingCall};
    use tokio::sync::mpsc::unbounded_channel;

    // Real iroh peer ids captured from system-test transcripts.
    const BOB_PEER: &str = "5a1f11ff1b2d254f0da4a8902b93356f5cea041fdd89c662adb9ccdb3e66e01b";

    const CAROL_PEER: &str = "d51fd0c05f26fa8c107bd70ca8c530a20bf549350a4c214776e8cc941d194fba";

    #[tokio::test]
    async fn accept_prompt_names_the_contact_of_the_calling_peer() {
        const STRANGER: &str = "00dc1af0458067c2620394851aaf0f196153809a1577ab45600b131254928943";
        let (event_tx, mut events) = unbounded_channel();
        let hub = Hub::new(event_tx);
        for (id, peer) in [("carol", CAROL_PEER), ("bob", BOB_PEER)] {
            let contact =
                Contact::from_parts(id.to_string(), format!("{id} 🎧"), peer.to_string(), 0.0)
                    .expect("valid contact");
            hub.contacts.write().await.insert(id.to_string(), contact);
        }
        let on_event = hub.event_handler();

        let mut prompts = Vec::new();
        for (prompt_id, peer, ringtone) in [(7, BOB_PEER, Some(vec![1, 2, 3])), (8, STRANGER, None)]
        {
            let shown = tokio::spawn(on_event(CoreEvent::IncomingCall(IncomingCall {
                prompt_id,
                peer_id: peer.to_string(),
                ringtone,
            })));
            match events.recv().await {
                Some(Event::AcceptCallPrompt {
                    request_id,
                    contact_id,
                    has_ringtone,
                    ..
                }) => prompts.push((request_id, contact_id, has_ringtone)),
                other => panic!("unexpected {other:?}"),
            }
            shown.await.unwrap().unwrap();
        }

        assert_eq!(
            prompts,
            [
                ("7".to_string(), "bob".to_string(), true),
                // A caller that is no contact is named by its peer id.
                ("8".to_string(), STRANGER.to_string(), false)
            ]
        );
    }
}
