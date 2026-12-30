mod endpoint;
mod intent;
mod manager;
mod peer_crypto;
pub(crate) mod retry;
pub(crate) mod room_dials;

/// Tasks for the browser build. flutter_rust_bridge's web `spawn` panics when a task
/// finishes after its handle was dropped, and a panic aborts the wasm build. A task
/// spawned here outlives its handle, as a tokio task does.
#[cfg(all(feature = "flutter", target_family = "wasm"))]
mod web_task {
    use flutter_rust_bridge::for_generated::futures::channel::oneshot;
    use flutter_rust_bridge::for_generated::{BaseAsyncRuntime, SimpleAsyncRuntime};
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    /// Resolves to the task's output, or `Canceled` if the task was dropped
    /// before finishing. Dropping the handle detaches the task.
    // `pub` like flutter_rust_bridge's handle: the public callback traits name it.
    pub struct JoinHandle<T>(oneshot::Receiver<T>);

    impl<T> JoinHandle<T> {
        /// The browser's receiver cannot cancel its spawned future. Dropping the
        /// handle detaches that future, so abort is deliberately a no-op on wasm.
        pub fn abort(&self) {}
    }

    impl<T> Future for JoinHandle<T> {
        type Output = Result<T, oneshot::Canceled>;

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            Pin::new(&mut self.0).poll(cx)
        }
    }

    /// Runs `future` on the current thread's event loop; it need not be `Send`.
    pub fn spawn_local_task<F>(future: F) -> JoinHandle<F::Output>
    where
        F: Future + 'static,
        F::Output: 'static,
    {
        let (sender, receiver) = oneshot::channel();
        SimpleAsyncRuntime.spawn(async move {
            let _ = sender.send(future.await);
        });
        JoinHandle(receiver)
    }
}

pub(crate) use endpoint::{SoundBacklog, mark_relayed};
pub use intent::PreparedIdentitySwitch;
pub(crate) use intent::{
    DialQueue, PeerScope, ReadyRuntime, RuntimeIntent, RuntimeReadiness, RuntimeSnapshot,
};
pub(crate) use manager::ManagerHandle;
pub use manager::ManagerRestart;

#[cfg(all(feature = "flutter", not(target_family = "wasm")))]
pub(crate) use flutter_rust_bridge::JoinHandle;
use std::future::Future;
#[cfg(all(feature = "native", not(feature = "flutter")))]
pub(crate) use tokio::task::JoinHandle;
#[cfg(all(feature = "flutter", target_family = "wasm"))]
pub(crate) use web_task::{JoinHandle, spawn_local_task};

pub(crate) fn spawn_task<F, T>(future: F) -> JoinHandle<T>
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    #[cfg(all(feature = "flutter", not(target_family = "wasm")))]
    {
        flutter_rust_bridge::spawn(future)
    }

    #[cfg(all(feature = "flutter", target_family = "wasm"))]
    {
        spawn_local_task(future)
    }

    #[cfg(all(feature = "native", not(feature = "flutter")))]
    {
        tokio::spawn(future)
    }
}
