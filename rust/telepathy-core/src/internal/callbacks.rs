use crate::internal::runtime::JoinHandle;
use crate::types::{
    CallState, ChatMessage, Contact, ManagerState, SessionStatus, Statistics, VideoLifecycleEvent,
};
#[cfg(feature = "integration-testing")]
use async_trait::async_trait;
use iroh::PublicKey;
#[cfg(feature = "integration-testing")]
use mockall::automock;
use std::future::Future;
use std::sync::Arc;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

#[cfg_attr(
    feature = "integration-testing",
    automock(type StatisticsCallback = MockCoreStatisticsCallback;)
)]
#[cfg_attr(feature = "integration-testing", async_trait)]
pub trait CoreCallbacks {
    type StatisticsCallback: CoreStatisticsCallback + Send + Sync + 'static;

    fn session_status(
        &self,
        status: SessionStatus,
        peer: PublicKey,
    ) -> impl Future<Output = ()> + Send;

    fn call_state(&self, status: CallState) -> impl Future<Output = ()> + Send;

    fn get_contacts(&self) -> impl Future<Output = Vec<Contact>> + Send;

    fn manager_state(&self, state: ManagerState) -> impl Future<Output = ()> + Send;

    fn video_lifecycle(&self, event: VideoLifecycleEvent) -> impl Future<Output = ()> + Send;

    fn get_contact(&self, peer_id: Vec<u8>) -> impl Future<Output = Option<Contact>> + Send;

    fn get_accept_handle(
        &self,
        contact_id: &str,
        ringtone: Option<Vec<u8>>,
        cancel: &Arc<Notify>,
    ) -> JoinHandle<bool>;

    fn message_received(&self, chat_message: ChatMessage) -> impl Future<Output = ()> + Send;

    fn statistics_callback(&self) -> Self::StatisticsCallback;
}

#[cfg_attr(feature = "integration-testing", automock)]
#[cfg_attr(feature = "integration-testing", async_trait)]
pub trait CoreStatisticsCallback {
    fn post(&self, stats: Statistics) -> impl Future<Output = ()> + Send;
}

/// Races delivery of a frontend observation callback against any teardown
/// signal so a stalled frontend delivery cannot block teardown paths that
/// depend on the controller exiting.
///
/// `stop_signals` carries every cancellation token the controller must
/// honor in addition to `end_call`: direct calls pass `[&state.stop_session]`,
/// room calls pass `[&end_sessions, &operation]`.
///
/// Returns `true` when the callback completed normally. Returns `false`
/// when any teardown signal won; callers must then skip further observation
/// work and proceed straight to authoritative teardown.
pub(crate) async fn deliver_callback_against_teardown<F>(
    end_call: &Notify,
    stop_signals: &[&CancellationToken],
    callback: F,
) -> bool
where
    F: Future<Output = ()> + Send,
{
    deliver_callback_against_teardown_with(end_call.notified(), stop_signals, callback).await
}

/// [`deliver_callback_against_teardown`] with the hang-up signal given as a
/// future, for callers that filter `end_call` permits (direct calls ignore permits
/// raised for an earlier call on the same session).
pub(crate) async fn deliver_callback_against_teardown_with<E, F>(
    end_call: E,
    stop_signals: &[&CancellationToken],
    callback: F,
) -> bool
where
    E: Future<Output = ()> + Send,
    F: Future<Output = ()> + Send,
{
    use std::pin::Pin;
    use std::task::{Context, Poll};

    // Box so a runtime-sized slice can be raced uniformly. The boxed future
    // borrows each token for the lifetime of this call.
    let mut cancelled_futures: Vec<Pin<Box<dyn Future<Output = ()> + Send + '_>>> = stop_signals
        .iter()
        .map(|signal| Box::pin(signal.cancelled()) as Pin<Box<dyn Future<Output = ()> + Send + '_>>)
        .collect();

    // Do not switch back to `std::pin::pin!`: under edition 2024 it
    // expands to `super let`, which `flutter_rust_bridge_codegen`'s
    // bundled `syn` cannot parse, blocking all pub-API codegen cycles.
    let mut end_call_future = Box::pin(end_call);
    let mut callback = Box::pin(callback);

    // Biased: end_call -> each token -> callback. Teardown always wins over
    // a stalled callback; wakers from any branch re-arm this poll_fn.
    std::future::poll_fn(move |cx: &mut Context<'_>| -> Poll<bool> {
        if end_call_future.as_mut().poll(cx).is_ready() {
            return Poll::Ready(false);
        }
        for cancelled in &mut cancelled_futures {
            if cancelled.as_mut().poll(cx).is_ready() {
                return Poll::Ready(false);
            }
        }
        if callback.as_mut().poll(cx).is_ready() {
            return Poll::Ready(true);
        }
        Poll::Pending
    })
    .await
}
