use super::TelepathyHandle;
use crate::engine::Result;
use crate::engine::call::slot::{CallId, CallSlotLease, Exclusive};
use crate::engine::error::ErrorKind;
use crate::engine::frontend_events::FrontendEvents;
use crate::engine::media::EarlyCallState;
use crate::engine::media::devices::AudioDevices;
use futures_util::FutureExt;
use iroh::PublicKey;
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;
use tokio::sync::Notify;
use tracing::{Instrument, info_span};

impl<H> TelepathyHandle<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Runs an audio test until `end_call` ends it. The test is registered before the
    /// returned future first runs, so `end_call` also stops one that has not been polled.
    pub fn audio_test(&self) -> impl Future<Output = Result<()>> + use<H> {
        let registration = self.audio.register_audio_test();
        let runtime = Arc::clone(&self.runtime);
        let call_slot = self.call_slot.clone();
        let devices = self.devices.clone();
        let events = self.events.clone();
        async move {
            let Some(registration) = registration else {
                return Err(ErrorKind::CallAlreadyActive.into());
            };
            let end_call = Arc::clone(registration.end());
            let peer_id = registration.peer();
            // A test ended before it takes the slot never opens a device.
            tokio::select! {
                biased;
                _ = end_call.notified() => return Ok(()),
                ready = runtime.await_runtime_applied(None, None) => {
                    ready?;
                }
            }
            let Some(lease) = CallSlotLease::acquire(&call_slot, Exclusive::AudioTest) else {
                return Err(ErrorKind::CallAlreadyActive.into());
            };
            let call = lease.id();
            // Dropped in this order however the test ends, also when its caller drops it: a
            // test requested once the slot is free must not find this one registered.
            let _running = (registration, lease);
            if end_call.notified().now_or_never().is_some() {
                return Ok(());
            }

            Self::run_audio_test(&devices, &events, call, peer_id, &end_call).await
        }
    }

    async fn run_audio_test(
        devices: &AudioDevices<H>,
        events: &FrontendEvents,
        call: CallId,
        peer_id: PublicKey,
        end_call: &Arc<Notify>,
    ) -> Result<()> {
        // The user can end the test while a browser still asks for the microphone.
        let capture = tokio::select! {
            biased;
            _ = end_call.notified() => return Ok(()),
            capture = devices.plan_call_capture(Some(call)) => capture,
        };
        match capture {
            Ok(capture) => {
                let mut audio_config = EarlyCallState::new(peer_id, capture);
                audio_config.remote_configuration = audio_config.capture.header().clone();
                let call_span = info_span!(
                    "call.run",
                    call.kind = "audio_test",
                    peer.id = %audio_config.peer,
                    codec.enabled = audio_config.codec_config().0,
                    sample_rate = audio_config.remote_configuration.sample_rate
                );
                async {
                    let opening = devices.start_call_audio(
                        call,
                        &audio_config,
                        None,
                        end_call,
                        events.clone(),
                    );
                    // The user can end the test while a device still opens.
                    let mut audio = tokio::select! {
                        biased;
                        audio = opening => audio?,
                        _ = end_call.notified() => return Ok(()),
                    };
                    let result = audio.loopback(end_call).await;
                    audio.stop().await?;
                    result
                }
                .instrument(call_span)
                .await
            }
            Err(error) => Err(error),
        }
    }
}
