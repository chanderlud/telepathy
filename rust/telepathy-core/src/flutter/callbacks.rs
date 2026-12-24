use crate::flutter::{
    CallState, ChatMessage, FlutterCallbacks, FlutterStatisticsCallback, FrontendNotify,
    SessionStatus, Statistics, VideoLifecycleEvent, notify,
};
use crate::internal::callbacks::{CoreCallbacks, CoreStatisticsCallback};
use crate::internal::{JoinHandle, spawn_task};
use crate::types::ManagerState;
use iroh::PublicKey;
use std::sync::Arc;
use tokio::sync::Notify;
use tracing::error;

impl CoreCallbacks for FlutterCallbacks {
    type StatisticsCallback = FlutterStatisticsCallback;

    fn session_status(
        &self,
        status: SessionStatus,
        peer: PublicKey,
    ) -> impl Future<Output = ()> + Send {
        notify(&self.session_status, (peer.to_string(), status))
    }

    fn call_state(&self, status: CallState) -> impl Future<Output = ()> + Send {
        notify(&self.call_state, status)
    }

    fn manager_state(&self, state: ManagerState) -> impl Future<Output = ()> + Send {
        notify(&self.manager_active, state)
    }

    fn video_lifecycle(&self, event: VideoLifecycleEvent) -> impl Future<Output = ()> + Send {
        notify(&self.video_lifecycle, event)
    }

    fn get_accept_handle(
        &self,
        contact_id: &str,
        ringtone: Option<Vec<u8>>,
        cancel: &Arc<Notify>,
    ) -> JoinHandle<bool> {
        let accept_call = self.accept_call.clone();
        let contact_id = contact_id.to_owned();
        let dart_cancel = FrontendNotify::new(cancel);
        spawn_task(async move {
            let answer = (accept_call.lock().await)((contact_id, ringtone, dart_cancel)).await;
            // The user cannot answer a prompt that failed to open.
            answer.unwrap_or_else(|error| {
                error!(event = "accept_prompt_failed", %error);
                false
            })
        })
    }

    fn message_received(&self, chat_message: ChatMessage) -> impl Future<Output = ()> + Send {
        notify(&self.message_received, chat_message)
    }

    fn statistics_callback(&self) -> FlutterStatisticsCallback {
        FlutterStatisticsCallback {
            inner: Arc::clone(&self.statistics),
        }
    }
}

impl CoreStatisticsCallback for FlutterStatisticsCallback {
    fn post(&self, stats: Statistics) -> impl Future<Output = ()> + Send {
        notify(&self.inner, stats)
    }
}
