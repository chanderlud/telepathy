//! The session manager and the network settings it runs with.

use super::TelepathyHandle;
use crate::engine::Result;
use crate::engine::error::ErrorKind;
use crate::engine::runtime::ManagerRestart;
use crate::types::{
    AppliedNetworkSettings, NetworkSettings, NetworkSettingsError, ParsedNetworkSettings,
};
use telepathy_audio::devices::AudioHost;
use tracing::info;

impl<H> TelepathyHandle<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub async fn start_manager(&self) {
        self.manager.start(&self.sessions, &self.directories).await;
    }

    /// Starts the manager if needed and waits until the runtime revision is applied.
    pub async fn start_manager_and_wait(&self) -> Result<()> {
        self.manager
            .start_and_wait(&self.sessions, &self.directories)
            .await
    }

    pub async fn restart_manager(&self) -> Result<()> {
        self.begin_manager_restart()?.applied().await
    }

    /// Starts a restart of the session manager. An error means that it was refused and
    /// nothing changed.
    pub fn begin_manager_restart(&self) -> Result<ManagerRestart> {
        ManagerRestart::begin(&self.runtime, &self.call_slot)
    }

    /// Validates `settings`, takes them over and restarts the session manager with them. An
    /// error means that nothing has changed.
    pub async fn apply_network_settings(
        &self,
        settings: NetworkSettings,
    ) -> std::result::Result<AppliedNetworkSettings, NetworkSettingsError> {
        let settings = ParsedNetworkSettings::try_from(settings)?;
        let restart = self
            .runtime
            .network_config
            .replace_if_admitted(settings, || self.begin_manager_restart())
            .map_err(NetworkSettingsError::refused)?;
        let connection_error = match restart.applied().await {
            Ok(()) => None,
            // A later change restarts the manager again, with these settings in place. It
            // reports how that goes.
            Err(error) if matches!(error.kind, ErrorKind::RuntimeSuperseded) => None,
            Err(error) => Some(error.to_string()),
        };
        Ok(AppliedNetworkSettings {
            // Those of a later save, if one replaced this.
            settings: self.network_settings(),
            connection_error,
        })
    }

    /// The settings in use.
    pub fn network_settings(&self) -> NetworkSettings {
        self.runtime.network_config.settings()
    }

    /// Wait for endpoint and session teardown, independently of room controllers.
    pub async fn wait_for_manager_exit(&self) {
        self.manager.join().await;
    }

    pub async fn shutdown(&self) {
        // Seal room registration before draining the controllers. The manager
        // owns the session drain and must signal Stopped before starting it.
        self.runtime.stop_manager.cancel();
        self.rooms.cancel_unpublished();
        self.wait_for_manager_exit().await;
        // A room published after the last iteration drained has not been told to end.
        self.rooms.reset_active().await;
        self.room_joins.join_controllers().await;
        // Room controllers emit their terminal state after cleanup, so this runs last.
        self.events.flush_invocations().await;
        info!("shutdown complete");
    }
}
