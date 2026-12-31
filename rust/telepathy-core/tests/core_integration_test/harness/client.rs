use crate::harness::audio_hosts::DEFAULT_SAMPLE_RATE;
use crate::harness::network::in_process_network_config;
use crate::harness::recording_frontend::{
    CallbackSpec, ExactManagerLifecycle, PendingAcceptProbe, RecordingEvents, SessionStatusProbe,
    recording_callbacks,
};
use iroh::{RelayMap, SecretKey};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use telepathy_audio::devices::{AudioHost, MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::engine::TelepathyHandle;
use telepathy_core::overlay::Overlay;
use telepathy_core::types::{CallState, CodecConfig, Contact, NetworkConfig, ScreenshareConfig};

/// Setting up an endpoint lists the host's network interfaces, which is slow while other
/// tests create and remove network namespaces.
pub(crate) const MANAGER_BOUND: Duration = Duration::from_secs(30);

pub(crate) type RecordingTelepathyHandle<H> = TelepathyHandle<H>;

pub(crate) struct ClientHarness<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Behind an `Arc` so the recorder can answer prompts through it.
    pub(crate) telepathy: Arc<RecordingTelepathyHandle<H>>,
    pub(crate) is_active: Arc<AtomicBool>,
    pub(crate) session_status_probe: SessionStatusProbe,
    lifecycle: Option<Arc<ExactManagerLifecycle>>,
}

impl<H> ClientHarness<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    pub(crate) async fn remove_contact(&self, contact: &Contact) {
        self.telepathy.stop_session(contact).await;
    }
}

/// The test drops its harness on its own thread. The recorder can outlive the test
/// on a task of the core, where a panic would not show that the test had failed.
impl<H> Drop for ClientHarness<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    fn drop(&mut self) {
        if !thread::panicking()
            && let Some(lifecycle) = &self.lifecycle
        {
            lifecycle.verify();
        }
    }
}

/// Shuts both clients down when a test fails before its own shutdown calls.
pub(crate) struct TwoClientShutdownGuard<
    'a,
    HA: AudioHost + Send + Sync + Clone + 'static,
    HB: AudioHost + Send + Sync + Clone + 'static,
> {
    pub(crate) a: &'a ClientHarness<HA>,
    pub(crate) b: &'a ClientHarness<HB>,
    pub(crate) dropped: AtomicBool,
}

impl<HA, HB> TwoClientShutdownGuard<'_, HA, HB>
where
    HA: AudioHost + Send + Sync + Clone + 'static,
    HB: AudioHost + Send + Sync + Clone + 'static,
{
    /// Call this before the explicit shutdowns, which would otherwise run twice.
    pub(crate) fn disarm(&self) {
        self.dropped.store(true, Relaxed);
    }
}

impl<HA, HB> Drop for TwoClientShutdownGuard<'_, HA, HB>
where
    HA: AudioHost + Send + Sync + Clone + 'static,
    HB: AudioHost + Send + Sync + Clone + 'static,
{
    fn drop(&mut self) {
        if self.dropped.swap(true, Relaxed) {
            return;
        }
        let a = self.a;
        let b = self.b;
        let shutdown_both = || async move {
            a.telepathy.shutdown().await;
            b.telepathy.shutdown().await;
        };
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(shutdown_both());
        });
    }
}

pub(crate) async fn start_ready_manager<H>(
    handle: &mut RecordingTelepathyHandle<H>,
    identity: &SecretKey,
    contacts: &[Contact],
) where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    handle
        .set_identity(&identity.to_bytes(), Vec::new(), Vec::new())
        .await
        .expect("configure client identity");
    // Contacts passed with the identity would be dialed at once. The tests
    // decide who dials whom.
    for contact in contacts {
        handle.update_contact(contact);
    }
    handle
        .start_manager_and_wait()
        .await
        .expect("apply initial runtime");
}

pub(crate) async fn started_handle<H>(
    network_config: &NetworkConfig,
    codec_config: &CodecConfig,
    host: H,
    callbacks: RecordingEvents,
    identity: &SecretKey,
    contacts: &[Contact],
) -> Arc<RecordingTelepathyHandle<H>>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let prompts = callbacks.prompts.clone();
    let mut telepathy: RecordingTelepathyHandle<H> = TelepathyHandle::new(
        host,
        network_config,
        &ScreenshareConfig::default(),
        &Overlay::default(),
        codec_config,
        callbacks.handler(),
    );
    start_ready_manager(&mut telepathy, identity, contacts).await;
    let telepathy = Arc::new(telepathy);
    prompts.bind(&telepathy);
    telepathy
}

pub(crate) async fn build_client<H>(
    relay_map: &RelayMap,
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    host: H,
    call_states: Arc<Mutex<Vec<CallState>>>,
) -> ClientHarness<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    build_client_with(
        relay_map,
        identity,
        contacts,
        codec_config,
        host,
        call_states,
        CallbackSpec::default(),
    )
    .await
}

pub(crate) async fn build_client_with_accept_probe<H>(
    relay_map: &RelayMap,
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    host: H,
    call_states: Arc<Mutex<Vec<CallState>>>,
    accept_probe: PendingAcceptProbe,
) -> ClientHarness<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    build_client_with(
        relay_map,
        identity,
        contacts,
        codec_config,
        host,
        call_states,
        CallbackSpec {
            accept_probe: Some(accept_probe),
            ..Default::default()
        },
    )
    .await
}

pub(crate) async fn build_client_with<H>(
    relay_map: &RelayMap,
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    host: H,
    call_states: Arc<Mutex<Vec<CallState>>>,
    spec: CallbackSpec,
) -> ClientHarness<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    build_client_on(
        &in_process_network_config(0, relay_map),
        identity,
        contacts,
        codec_config,
        host,
        call_states,
        spec,
    )
    .await
}

pub(crate) async fn build_client_on<H>(
    network_config: &NetworkConfig,
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    host: H,
    call_states: Arc<Mutex<Vec<CallState>>>,
    spec: CallbackSpec,
) -> ClientHarness<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    let is_active = Arc::new(AtomicBool::new(false));
    let session_status_probe = SessionStatusProbe::default();
    let callbacks = recording_callbacks(
        spec,
        is_active.clone(),
        call_states,
        session_status_probe.clone(),
    );
    let lifecycle = callbacks.exact_lifecycle.clone();
    let telepathy = started_handle(
        network_config,
        codec_config,
        host,
        callbacks,
        &identity,
        &contacts,
    )
    .await;

    ClientHarness {
        telepathy,
        is_active,
        session_status_probe,
        lifecycle,
    }
}

pub(crate) fn unstarted_handle(
    network_config: &NetworkConfig,
    spec: CallbackSpec,
    session_status_probe: SessionStatusProbe,
) -> RecordingTelepathyHandle<MockAudioHost<MockAudioInput, MockAudioOutput>> {
    let callbacks = recording_callbacks(spec, Arc::default(), Arc::default(), session_status_probe);
    TelepathyHandle::new(
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        network_config,
        &ScreenshareConfig::default(),
        &Overlay::default(),
        &CodecConfig::new(true, true, 5.0),
        callbacks.handler(),
    )
}
