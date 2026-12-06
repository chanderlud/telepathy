use crate::AudioDevice;
use crate::internal::TelepathyHandle;
use crate::internal::callbacks::{CoreCallbacks, CoreStatisticsCallback};
use crate::internal::{JoinHandle, spawn_task};
use crate::types::{
    CallState, ChatMessage, CodecConfig, ConnectionDetails, Contact, EncryptionPolicy,
    IDENTITY_KEY_LENGTH_MESSAGE, ManagerState, NetworkConfig, ScreenshareConfig, SessionStatus,
    Statistics, VideoCapabilities, VideoLifecycleEvent, VideoSessionIdentity, VideoSource,
    VideoStartOutcome, VideoStopOutcome,
};
use iroh::PublicKey;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use telepathy_audio::devices::AudioHost;
#[cfg(not(feature = "integration-testing"))]
use telepathy_audio::devices::CpalAudioHost;
#[cfg(feature = "integration-testing")]
use telepathy_audio::devices::MockAudioHost;
use tokio::sync::{Notify, oneshot, watch};

type NativeFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;
type NativeVoid<A> = Arc<dyn Fn(A) -> NativeFuture<()> + Send + Sync + 'static>;
type NativeMethod<A, R> = Arc<dyn Fn(A) -> NativeFuture<R> + Send + Sync + 'static>;
type NativeAcceptCall = Arc<
    dyn Fn(String, Option<Vec<u8>>, oneshot::Sender<bool>, watch::Receiver<bool>) + Send + Sync,
>;

#[cfg(not(feature = "integration-testing"))]
type DefaultNativeHost = CpalAudioHost;
#[cfg(feature = "integration-testing")]
type DefaultNativeHost = MockAudioHost<
    telepathy_audio::devices::MockAudioInput,
    telepathy_audio::devices::MockAudioOutput,
>;

/// Rust-native runtime client for `telepathy-core`.
///
/// This mirrors the Flutter-facing API but accepts [`NativeCallbacks`] and does
/// not depend on FRB runtime semantics.
pub struct NativeTelepathy<H = DefaultNativeHost>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    handle: TelepathyHandle<NativeCallbacks, H>,
}

impl NativeTelepathy<DefaultNativeHost> {
    pub fn new(
        network_config: &NetworkConfig,
        video_config: &ScreenshareConfig,
        codec_config: &CodecConfig,
        callbacks: NativeCallbacks,
    ) -> Self {
        Self::with_host(
            Default::default(),
            network_config,
            video_config,
            codec_config,
            callbacks,
        )
    }
}

impl<H> NativeTelepathy<H>
where
    H: AudioHost + Send + Sync + Clone + 'static,
{
    /// Builds a client around a caller-provided audio host (e.g. a mock host for headless tests).
    pub fn with_host(
        audio_host: H,
        network_config: &NetworkConfig,
        video_config: &ScreenshareConfig,
        codec_config: &CodecConfig,
        callbacks: NativeCallbacks,
    ) -> Self {
        Self {
            handle: TelepathyHandle::new(
                audio_host,
                network_config,
                video_config,
                &Default::default(),
                codec_config,
                callbacks,
            ),
        }
    }

    /// Non-blocking: spawns the manager task and returns. Callers track
    /// `ManagerState::Active` via the callbacks.
    pub async fn start_manager(&mut self) {
        self.handle.start_manager().await;
    }

    pub async fn start_session(&self, contact: &Contact) -> Result<(), String> {
        self.handle
            .try_start_session(contact)
            .await
            .map_err(|error| error.to_string())
    }

    pub async fn start_call(&self, contact: &Contact) -> Result<(), String> {
        self.handle
            .start_call(contact)
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn end_call(&self) {
        self.handle.end_call().await;
    }

    pub async fn join_room(&self, member_strings: Vec<String>) -> Result<(), String> {
        self.handle
            .join_room(member_strings)
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn restart_manager(&self) -> Result<(), String> {
        self.handle
            .restart_manager()
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn shutdown(&self) {
        self.handle.shutdown().await;
    }

    pub async fn set_identity(&self, key: Vec<u8>) -> Result<(), String> {
        self.handle
            .set_identity(
                &(key
                    .try_into()
                    .map_err(|_| IDENTITY_KEY_LENGTH_MESSAGE.to_string())?),
            )
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn stop_session(&self, contact: &Contact) {
        self.handle.stop_session(contact).await;
    }

    pub async fn audio_test(&self) -> Result<(), String> {
        self.handle.audio_test().await.map_err(|e| e.to_string())
    }

    pub fn build_chat(
        &self,
        contact: &Contact,
        text: String,
        attachments: Vec<(String, Vec<u8>)>,
    ) -> ChatMessage {
        self.handle.build_chat(contact, text, attachments)
    }

    pub async fn send_chat(&self, message: &mut ChatMessage) -> Result<(), String> {
        self.handle
            .send_chat(message)
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn request_video_source(
        &self,
        contact: &Contact,
        source: VideoSource,
    ) -> VideoStartOutcome {
        self.handle.request_video_source(contact, source).await
    }

    pub async fn stop_video_source(&self, identity: VideoSessionIdentity) -> VideoStopOutcome {
        self.handle.stop_video_source(identity).await
    }

    pub async fn video_capabilities(&self) -> VideoCapabilities {
        self.handle.video_capabilities().await
    }

    pub fn set_rms_threshold(&self, decimal: f32) {
        self.handle.set_rms_threshold(decimal);
    }

    pub fn set_input_volume(&self, decibel: f32) {
        self.handle.set_input_volume(decibel);
    }

    pub fn set_output_volume(&self, decibel: f32) -> Result<(), String> {
        self.handle
            .set_output_volume(decibel)
            .map_err(|e| e.to_string())
    }

    pub fn set_contact_output_volume(&self, contact: &Contact) -> Result<(), String> {
        self.handle
            .set_contact_output_volume(contact)
            .map_err(|e| e.to_string())
    }

    pub fn set_deafened(&self, deafened: bool) {
        self.handle.set_deafened(deafened);
    }

    pub fn set_muted(&self, muted: bool) {
        self.handle.set_muted(muted);
    }

    pub fn set_denoise(&self, denoise: bool) {
        self.handle.set_denoise(denoise);
    }

    pub fn set_play_custom_ringtones(&self, play: bool) {
        self.handle.set_play_custom_ringtones(play);
    }

    pub fn set_send_custom_ringtone(&self, send: bool) {
        self.handle.set_send_custom_ringtone(send);
    }

    pub fn set_efficiency_mode(&self, enabled: bool) {
        self.handle.set_efficiency_mode(enabled);
    }

    /// New sessions follow the policy immediately; live sessions that it rejects are
    /// closed within a second by their connection monitor.
    pub fn set_encryption_policy(&self, policy: EncryptionPolicy) {
        self.handle.set_encryption_policy(policy);
    }

    /// Latest connection snapshot of every live session.
    pub async fn connection_details(&self) -> Vec<ConnectionDetails> {
        self.handle.connection_details().await
    }

    pub fn pause_statistics(&self) {
        self.handle.pause_statistics();
    }

    pub fn resume_statistics(&self) {
        self.handle.resume_statistics();
    }

    pub async fn set_input_device(&self, device_id: Option<String>) {
        self.handle.set_input_device(device_id).await;
    }

    pub async fn set_output_device(&self, device_id: Option<String>) {
        self.handle.set_output_device(device_id).await;
    }

    pub fn list_devices(&self) -> Result<(Vec<AudioDevice>, Vec<AudioDevice>), String> {
        self.handle.list_devices().map_err(|e| e.to_string())
    }

    pub async fn set_model(&self, model: Option<Vec<u8>>) -> Result<(), String> {
        self.handle
            .set_model(model)
            .await
            .map_err(|e| e.to_string())
    }
}

/// Statistics callback adapter for non-FRB clients.
#[derive(Clone)]
pub struct NativeStatisticsCallback {
    inner: NativeVoid<Statistics>,
}

impl CoreStatisticsCallback for NativeStatisticsCallback {
    async fn post(&self, stats: Statistics) {
        (self.inner)(stats).await
    }
}

/// Rust-native callback surface for `telepathy-core`.
///
/// This mirrors `FlutterCallbacks` but replaces FRB function wrappers with plain
/// Rust closures/futures so native consumers can depend on `telepathy-core` without
/// FRB runtime semantics.
pub struct NativeCallbacks {
    /// Prompts the user to accept a call.
    ///
    /// - `response_tx`: send `true` to accept or `false` to reject
    /// - `cancel_rx`: core toggles this to `true` to dismiss the pending prompt
    accept_call: NativeAcceptCall,
    get_contact: NativeMethod<Vec<u8>, Option<Contact>>,
    call_state: NativeVoid<CallState>,
    session_status: NativeVoid<(String, SessionStatus)>,
    get_contacts: NativeMethod<(), Vec<Contact>>,
    statistics: NativeVoid<Statistics>,
    message_received: NativeVoid<ChatMessage>,
    manager_active: NativeVoid<ManagerState>,
    video_lifecycle: NativeVoid<VideoLifecycleEvent>,
}

impl NativeCallbacks {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        accept_call: impl Fn(String, Option<Vec<u8>>, oneshot::Sender<bool>, watch::Receiver<bool>)
        + Send
        + Sync
        + 'static,
        get_contact: impl Fn(Vec<u8>) -> NativeFuture<Option<Contact>> + Send + Sync + 'static,
        call_state: impl Fn(CallState) -> NativeFuture<()> + Send + Sync + 'static,
        session_status: impl Fn((String, SessionStatus)) -> NativeFuture<()> + Send + Sync + 'static,
        get_contacts: impl Fn(()) -> NativeFuture<Vec<Contact>> + Send + Sync + 'static,
        statistics: impl Fn(Statistics) -> NativeFuture<()> + Send + Sync + 'static,
        message_received: impl Fn(ChatMessage) -> NativeFuture<()> + Send + Sync + 'static,
        manager_active: impl Fn(ManagerState) -> NativeFuture<()> + Send + Sync + 'static,
        video_lifecycle: impl Fn(VideoLifecycleEvent) -> NativeFuture<()> + Send + Sync + 'static,
    ) -> Self {
        Self {
            accept_call: Arc::new(accept_call),
            get_contact: Arc::new(get_contact),
            call_state: Arc::new(call_state),
            session_status: Arc::new(session_status),
            get_contacts: Arc::new(get_contacts),
            statistics: Arc::new(statistics),
            message_received: Arc::new(message_received),
            manager_active: Arc::new(manager_active),
            video_lifecycle: Arc::new(video_lifecycle),
        }
    }
}

impl CoreCallbacks for NativeCallbacks {
    type StatisticsCallback = NativeStatisticsCallback;

    async fn session_status(&self, status: SessionStatus, peer: PublicKey) {
        (self.session_status)((peer.to_string(), status)).await
    }

    async fn call_state(&self, status: CallState) {
        (self.call_state)(status).await
    }

    async fn get_contacts(&self) -> Vec<Contact> {
        (self.get_contacts)(()).await
    }

    async fn manager_state(&self, state: ManagerState) {
        (self.manager_active)(state).await
    }

    async fn video_lifecycle(&self, event: VideoLifecycleEvent) {
        (self.video_lifecycle)(event).await
    }

    async fn get_contact(&self, peer_id: Vec<u8>) -> Option<Contact> {
        (self.get_contact)(peer_id).await
    }

    fn get_accept_handle(
        &self,
        contact_id: &str,
        ringtone: Option<Vec<u8>>,
        cancel: &Arc<Notify>,
    ) -> JoinHandle<bool> {
        let accept_call = Arc::clone(&self.accept_call);
        let contact_id = contact_id.to_string();
        let cancel_signal = Arc::clone(cancel);
        spawn_task(async move {
            let (response_tx, response_rx) = oneshot::channel();
            let (cancel_tx, cancel_rx) = watch::channel(false);

            accept_call(contact_id, ringtone, response_tx, cancel_rx);

            tokio::select! {
                _ = cancel_signal.notified() => {
                    let _ = cancel_tx.send(true);
                    false
                }
                response = response_rx => response.unwrap_or(false),
            }
        })
    }

    async fn message_received(&self, chat_message: ChatMessage) {
        (self.message_received)(chat_message).await
    }

    fn statistics_callback(&self) -> NativeStatisticsCallback {
        NativeStatisticsCallback {
            inner: Arc::clone(&self.statistics),
        }
    }
}
