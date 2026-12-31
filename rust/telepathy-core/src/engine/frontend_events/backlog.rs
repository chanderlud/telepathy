//! What waits for a frontend that has not answered.

use super::Observation;
use super::dispatcher::{Dispatch, Message};
use crate::engine::call::slot::CallId;
use crate::types::{CallState, ManagerState};
use iroh::PublicKey;
use std::collections::{HashMap, VecDeque};

/// Prompts the frontend may have before it answers one. Each can carry a ringtone of
/// [`MAX_RINGTONE_LENGTH`](crate::engine::MAX_RINGTONE_LENGTH), and a caller can withdraw its
/// offer and call again.
const MAX_UNANSWERED_PROMPTS: usize = 3;

/// Decides when the frontend gets what a peer can repeat without end.
#[derive(Default)]
pub(super) struct Backlog {
    /// What the frontend gets next.
    pub(super) ready: VecDeque<Dispatch>,
    states: HashMap<Subject, SubjectStates>,
    unanswered_prompts: usize,
    waiting_prompt: Option<Message>,
}

impl Backlog {
    pub(super) fn receive(&mut self, dispatch: Dispatch) {
        let Dispatch::Deliver(mut message) = dispatch else {
            return self.ready.push_back(dispatch);
        };
        if message.answered.is_some()
            && let Some(subject) = message.subject.take()
        {
            // Whoever waits for this answer repeats nothing before it comes.
            if let Some(states) = self.states.get_mut(&subject) {
                states.latest = None;
            }
        }
        if let Some(subject) = &message.subject {
            match self.states.get_mut(subject) {
                Some(states) => states.latest = Some(message),
                None => self.hand_over(message),
            }
            return;
        }
        match &message.observation {
            Observation::IncomingCall(_) if self.unanswered_prompts >= MAX_UNANSWERED_PROMPTS => {
                self.waiting_prompt = Some(message);
                return;
            }
            // The user never saw this prompt.
            Observation::IncomingCallClosed(call) if self.waits_with_prompt(*call) => {
                self.waiting_prompt = None;
                return;
            }
            Observation::IncomingCall(_)
            | Observation::IncomingCallClosed(_)
            | Observation::Call(..) => self.hand_over_session_statuses(),
            // The frontend forgets every status now.
            Observation::Manager(ManagerState::Stopped) => {
                for (subject, states) in &mut self.states {
                    if matches!(subject, Subject::Session(_)) {
                        states.latest = None;
                    }
                }
            }
            _ => {}
        }
        self.hand_over(message);
    }

    fn hand_over(&mut self, message: Message) {
        if let Some(subject) = &message.subject {
            self.states.entry(subject.clone()).or_default().unanswered += 1;
        } else if matches!(message.observation, Observation::IncomingCall(_)) {
            self.unanswered_prompts += 1;
        }
        self.ready.push_back(Dispatch::Deliver(message));
    }

    /// Keeps the order of a status towards the calls and prompts emitted after it.
    fn hand_over_session_statuses(&mut self) {
        let waiting: Vec<_> = self
            .states
            .iter_mut()
            .filter(|(subject, _)| matches!(subject, Subject::Session(_)))
            .filter_map(|(_, states)| states.latest.take())
            .collect();
        for status in waiting {
            self.hand_over(status);
        }
    }

    fn waits_with_prompt(&self, call: CallId) -> bool {
        self.waiting_prompt.as_ref().is_some_and(|message| {
            matches!(&message.observation, Observation::IncomingCall(prompt) if prompt.prompt_id == call.0)
        })
    }

    /// The frontend has answered a delivery with `place`, or it was abandoned.
    pub(super) fn answered(&mut self, place: Option<Place>) {
        match place {
            Some(Place::State(subject)) => {
                let Some(states) = self.states.get_mut(&subject) else {
                    return;
                };
                states.unanswered -= 1;
                if states.unanswered > 0 {
                    return;
                }
                let latest = states.latest.take();
                self.states.remove(&subject);
                if let Some(latest) = latest {
                    self.hand_over(latest);
                }
            }
            Some(Place::Prompt) => {
                self.unanswered_prompts -= 1;
                if let Some(prompt) = self.waiting_prompt.take() {
                    self.hand_over_session_statuses();
                    self.hand_over(prompt);
                }
            }
            None => {}
        }
    }
}

/// What a state is about. While the frontend has not answered one state of a subject, only
/// the latest later one is kept.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Subject {
    Session(PublicKey),
    RoomConnection(CallId),
    RoomMember(CallId, String),
}

impl Subject {
    /// A room emits every other state once.
    pub(super) fn of_room(call: CallId, state: &CallState) -> Option<Self> {
        match state {
            CallState::Connected => Some(Self::RoomConnection(call)),
            CallState::RoomJoin(peer) | CallState::RoomLeave(peer) => {
                Some(Self::RoomMember(call, peer.clone()))
            }
            _ => None,
        }
    }
}

#[derive(Default)]
struct SubjectStates {
    unanswered: usize,
    /// The latest state, which waits for the answers.
    latest: Option<Message>,
}

/// What an unanswered delivery counts against.
pub(super) enum Place {
    State(Subject),
    Prompt,
}
