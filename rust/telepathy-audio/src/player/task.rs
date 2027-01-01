use crate::error::Error;
#[cfg(target_family = "wasm")]
use crate::platform::thread::safe_spawn;
#[cfg(target_family = "wasm")]
use tokio::sync::oneshot;

/// Runs `f` off the async thread. The web has no blocking pool, so `f` gets its
/// own thread there.
#[cfg(not(target_family = "wasm"))]
pub(super) async fn spawn_cpu_task<F, R>(f: F) -> Result<R, Error>
where
    F: FnOnce() -> Result<R, Error> + Send + 'static,
    R: Send + 'static,
{
    tokio::task::spawn_blocking(f).await.map_err(Error::from)?
}

#[cfg(target_family = "wasm")]
pub(super) async fn spawn_cpu_task<F, R>(f: F) -> Result<R, Error>
where
    F: FnOnce() -> Result<R, Error> + Send + 'static,
    R: Send + 'static,
{
    let (tx, rx) = oneshot::channel();
    safe_spawn(move || {
        let result = f();
        let _ = tx.send(result);
    })?;
    rx.await?
}
