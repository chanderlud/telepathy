mod bootstrap;
mod connect;
mod control;
mod idle;
pub(crate) mod messages;
mod negotiation;
mod room_handshake;
mod state;

pub(crate) use control::{ControlReader, ControlWriter, control_codec, read_message};
pub(crate) use idle::SessionIo;
pub use state::SessionState;

use crate::engine::call::DirectCalls;
use crate::engine::call::slot::CallSlot;
use crate::engine::frontend_events::FrontendEvents;
use crate::engine::media::AudioControls;
use crate::engine::room::RoomRegistry;
use crate::engine::runtime::RuntimeIntent;
use crate::types::Contact;
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;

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
