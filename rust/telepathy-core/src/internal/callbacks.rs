use crate::internal::runtime::JoinHandle;
use crate::types::{
    CallState, ChatMessage, ManagerState, SessionStatus, Statistics, VideoLifecycleEvent,
};
use iroh::PublicKey;
use std::future::Future;
use std::sync::Arc;
use tokio::sync::Notify;

pub trait CoreCallbacks {
    type StatisticsCallback: CoreStatisticsCallback + Send + Sync + 'static;

    fn session_status(
        &self,
        status: SessionStatus,
        peer: PublicKey,
    ) -> impl Future<Output = ()> + Send;

    fn call_state(&self, status: CallState) -> impl Future<Output = ()> + Send;

    fn manager_state(&self, state: ManagerState) -> impl Future<Output = ()> + Send;

    fn video_lifecycle(&self, event: VideoLifecycleEvent) -> impl Future<Output = ()> + Send;

    fn get_accept_handle(
        &self,
        contact_id: &str,
        ringtone: Option<Vec<u8>>,
        cancel: &Arc<Notify>,
    ) -> JoinHandle<bool>;

    fn message_received(&self, chat_message: ChatMessage) -> impl Future<Output = ()> + Send;

    fn statistics_callback(&self) -> Self::StatisticsCallback;
}

pub trait CoreStatisticsCallback {
    fn post(&self, stats: Statistics) -> impl Future<Output = ()> + Send;
}
