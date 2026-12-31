use crate::engine::call::slot::CallId;
use crate::engine::frontend_events::dispatcher::{Dispatch, Message};
use crate::engine::frontend_events::{FrontendEvents, Inner, Observation};
use crate::types::CallState;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::sync::oneshot;

/// Everything the frontend would hear, in order, for tests that need no dispatcher.
pub(crate) struct Heard {
    receiver: UnboundedReceiver<Dispatch>,
    states: Vec<CallState>,
    shown: HashMap<CallId, Option<oneshot::Sender<()>>>,
    closed: Vec<CallId>,
}

impl Heard {
    fn collect(&mut self) {
        while let Ok(dispatch) = self.receiver.try_recv() {
            let Dispatch::Deliver(Message {
                observation,
                failed,
                ..
            }) = dispatch
            else {
                continue;
            };
            match observation {
                Observation::Call(_, state) => self.states.push(state),
                Observation::IncomingCall(call) => {
                    self.shown.insert(CallId(call.prompt_id), failed);
                }
                Observation::IncomingCallClosed(call) => self.closed.push(call),
                _ => {}
            }
        }
    }

    /// The call states emitted since the last look.
    pub(crate) fn call_states(&mut self) -> Vec<CallState> {
        self.collect();
        std::mem::take(&mut self.states)
    }

    /// How many prompts the frontend was asked to show.
    pub(crate) fn prompts_shown(&mut self) -> usize {
        self.collect();
        self.shown.len()
    }

    /// Whether the frontend was told to close the prompt of `call`.
    pub(crate) fn is_closed(&mut self, call: CallId) -> bool {
        self.collect();
        self.closed.contains(&call)
    }

    /// The frontend fails to show the prompt of `call`.
    pub(crate) fn fail_prompt(&mut self, call: CallId) {
        self.collect();
        let failed = self.shown.get_mut(&call).and_then(Option::take);
        let _ = failed.expect("the prompt is shown").send(());
    }
}

impl FrontendEvents {
    pub(crate) fn recorded() -> (Self, Heard) {
        let (sender, receiver) = unbounded_channel();
        let inner = Arc::new(Inner {
            sender,
            unstarted: Mutex::new(None),
            waiting_video_events: Arc::default(),
        });
        let heard = Heard {
            receiver,
            states: Vec::new(),
            shown: HashMap::new(),
            closed: Vec::new(),
        };
        (Self { inner }, heard)
    }
}

impl Default for FrontendEvents {
    /// Observations nobody hears.
    fn default() -> Self {
        Self::recorded().0
    }
}
