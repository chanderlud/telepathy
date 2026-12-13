//! Temporary home for the shared core until stage 6 removes it.
//!
//! `TelepathyCore` now holds only the services that the session, call, room and
//! media owners still share. Session bootstrap, idle dispatch and negotiation live
//! in [`session`](crate::internal::session) and the direct call controller lives in
//! [`call`](crate::internal::call).

use super::RuntimeIntent;
use crate::internal::call::slot::CallSlot;
use crate::internal::callbacks::CoreCallbacks;
use crate::internal::directory::CurrentDirectory;
use crate::internal::media::AudioControls;
use crate::internal::media::audio::AudioDevices;
use crate::internal::room::RoomRegistry;
use crate::overlay::Overlay;
use crate::types::{CodecConfig, NetworkConfig, ScreenshareConfig};
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;

#[derive(Clone, Default)]
pub struct CoreState {
    pub(crate) runtime: Arc<RuntimeIntent>,
    pub(crate) audio: Arc<AudioControls>,

    /// Authoritative global call-slot guard covering negotiation and active calls.
    pub call_slot: CallSlot,

    /// Configuration for the screenshare functionality
    #[allow(dead_code)]
    pub(crate) screenshare_config: ScreenshareConfig,
}

impl CoreState {
    pub(crate) fn new(
        network_config: &NetworkConfig,
        screenshare_config: &ScreenshareConfig,
        codec_config: &CodecConfig,
    ) -> Self {
        Self {
            runtime: Arc::new(RuntimeIntent::new(network_config)),
            audio: Arc::new(AudioControls::new(codec_config)),
            screenshare_config: screenshare_config.clone(),
            ..Self::default()
        }
    }
}

pub struct TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(crate) devices: AudioDevices<H>,

    /// Core state for telepathy
    pub core_state: CoreState,

    pub(crate) rooms: Arc<RoomRegistry>,

    /// The live iteration's directory, for public operations. Session work
    /// carries its own iteration's handle instead.
    pub(crate) directories: Arc<CurrentDirectory>,

    /// A reference to the object that controls the call overlay
    pub(crate) overlay: Overlay,

    /// callback methods provided by the flutter frontend
    pub(crate) callbacks: Arc<C>,
}

impl<C, H> TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub fn new(
        host: H,
        network_config: &NetworkConfig,
        screenshare_config: &ScreenshareConfig,
        overlay: &Overlay,
        codec_config: &CodecConfig,
        callbacks: C,
    ) -> TelepathyCore<C, H> {
        let core_state = CoreState::new(network_config, screenshare_config, codec_config);
        Self {
            devices: AudioDevices::new(host, Arc::clone(&core_state.audio)),
            rooms: Arc::new(RoomRegistry::new(&core_state.call_slot)),
            directories: Default::default(),
            core_state,
            overlay: overlay.clone(),
            callbacks: Arc::new(callbacks),
        }
    }
}

impl<C, H> Clone for TelepathyCore<C, H>
where
    C: CoreCallbacks + Send + Sync + 'static,
    H: AudioHost + Send + Sync + Clone + 'static,
{
    fn clone(&self) -> Self {
        Self {
            devices: self.devices.clone(),
            core_state: self.core_state.clone(),
            rooms: Arc::clone(&self.rooms),
            directories: Arc::clone(&self.directories),
            overlay: self.overlay.clone(),
            callbacks: Arc::clone(&self.callbacks),
        }
    }
}
