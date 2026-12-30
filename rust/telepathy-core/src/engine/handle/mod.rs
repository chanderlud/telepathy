mod audio_settings;
mod audio_test;
mod calls;
mod contacts;
mod identity;
mod manager;
mod rooms;
mod video;

use crate::engine::call::slot::CallSlot;
use crate::engine::call::{CallPorts, DirectCalls};
use crate::engine::directory::{CurrentDirectory, RoomSessions};
use crate::engine::frontend_events::{EventHandler, FrontendEvents};
use crate::engine::media::AudioControls;
use crate::engine::media::devices::AudioDevices;
use crate::engine::room::{RoomJoins, RoomRegistry};
use crate::engine::runtime::{ManagerHandle, RuntimeIntent};
use crate::engine::session::{SessionState, Sessions};
use crate::overlay::Overlay;
use crate::types::{CodecConfig, NetworkConfig, ScreenshareConfig};
use iroh::PublicKey;
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;
use uuid::Uuid;

/// The public facade. It composes the owners of each lifecycle and forwards
/// operations to them; none of those owners receives the facade.
pub struct TelepathyHandle<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(crate) runtime: Arc<RuntimeIntent>,
    /// Authoritative global call-slot guard covering negotiation and active calls.
    pub(super) call_slot: CallSlot,
    pub(crate) audio: Arc<AudioControls>,
    pub(super) devices: AudioDevices<H>,
    pub(super) rooms: Arc<RoomRegistry>,
    pub(super) room_joins: RoomJoins<H>,
    /// The live iteration's directory, for public operations. Session work
    /// carries its own iteration's handle instead.
    pub(super) directories: Arc<CurrentDirectory>,
    pub(super) call_ports: CallPorts,
    pub(super) sessions: Sessions<H>,
    pub(super) screenshare_config: ScreenshareConfig,
    /// Delivers every frontend event through one handler, so no resource owner
    /// awaits the frontend and every kind keeps one order.
    pub(super) events: FrontendEvents,
    manager: ManagerHandle,
}

impl<H> TelepathyHandle<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Builds the handle around `on_event`, which the core calls with every
    /// event for the frontend, in emission order.
    pub fn new(
        host: H,
        network_config: &NetworkConfig,
        screenshare_config: &ScreenshareConfig,
        overlay: &Overlay,
        codec_config: &CodecConfig,
        on_event: EventHandler,
    ) -> Self {
        let runtime = Arc::new(RuntimeIntent::new(network_config));
        let events = FrontendEvents::new(on_event);
        let call_slot = CallSlot::new(events.clone());
        let audio = Arc::new(AudioControls::new(codec_config));
        let devices = AudioDevices::new(host, Arc::clone(&audio), &call_slot);
        let rooms = Arc::new(RoomRegistry::new(&call_slot));
        let directories = Arc::new(CurrentDirectory::default());
        let direct_calls = DirectCalls::new(
            call_slot.clone(),
            Arc::clone(&runtime),
            events.clone(),
            devices.clone(),
            overlay.clone(),
            screenshare_config.clone(),
        );
        Self {
            room_joins: RoomJoins::new(
                Arc::clone(&rooms),
                RoomSessions::new(Arc::clone(&directories)),
                devices.clone(),
                events.clone(),
                Arc::clone(&runtime),
            ),
            call_ports: CallPorts::new(call_slot.clone(), Arc::clone(&directories)),
            sessions: Sessions::new(
                Arc::clone(&runtime),
                call_slot.clone(),
                Arc::clone(&audio),
                Arc::clone(&rooms),
                events.clone(),
                direct_calls,
            ),
            runtime,
            call_slot,
            audio,
            devices,
            rooms,
            directories,
            screenshare_config: screenshare_config.clone(),
            events,
            manager: Default::default(),
        }
    }

    /// The call slot, for observing which call owns it.
    pub fn call_slot(&self) -> &CallSlot {
        &self.call_slot
    }

    /// The UUID of the current session with `peer` in the live iteration.
    pub async fn session_id(&self, peer: &PublicKey) -> Option<Uuid> {
        self.session(peer).await.map(|session| session.id())
    }

    /// The current session with `peer` in the live iteration. The handle
    /// observes that session; it never authorizes a change to the directory.
    pub async fn session(&self, peer: &PublicKey) -> Option<Arc<SessionState>> {
        self.directories.session(peer).await
    }

    /// The generation of the published room, if one is live.
    pub async fn current_room_generation(&self) -> Option<u64> {
        self.rooms.current_generation().await
    }
}
