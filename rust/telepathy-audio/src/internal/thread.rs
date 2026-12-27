//! `std::thread` on native targets, and Web Workers through `wasm_thread` on the
//! web.

#[cfg(not(target_family = "wasm"))]
pub(crate) use std::thread::*;

#[cfg(target_family = "wasm")]
pub(crate) use wasm_thread::*;

#[cfg(target_family = "wasm")]
use crate::error::classify_panic_payload;
use crate::error::{Error, ProcessingError};
use crate::io::{ProcessorEnd, ProcessorExitCallback};
use std::panic::{AssertUnwindSafe, catch_unwind};
use tracing::{debug, error};

/// Runs an audio processor on its own thread and tells `on_exit` how it ended.
///
/// `channel` stays open until `on_exit` has returned, so whoever holds the other
/// end learns of a failure before it sees the channel close.
pub(crate) fn spawn_processor<C: Send + 'static>(
    name: &'static str,
    channel: C,
    on_exit: Option<ProcessorExitCallback>,
    run: impl FnOnce(&C) -> std::result::Result<ProcessorEnd, Error> + Send + 'static,
) -> std::result::Result<JoinHandle<()>, Error> {
    safe_spawn(move || {
        let exit = catch_unwind(AssertUnwindSafe(|| run(&channel))).unwrap_or_else(|panic| {
            let message = panic_message(&*panic);
            Err(Error::Processing(ProcessingError::Panicked(message)))
        });
        match &exit {
            Ok(end) => debug!(name, ?end, "audio_processor_ended"),
            Err(error) => error!(name, %error, "audio_processor_failed"),
        }
        if let Some(on_exit) = on_exit {
            on_exit(exit);
        }
        drop(channel);
    })
}

fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&'static str>()
        .map(|message| message.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_string())
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn safe_spawn<F>(f: F) -> std::result::Result<JoinHandle<()>, Error>
where
    F: FnOnce() + Send + 'static,
{
    Ok(spawn(f))
}

/// Spawning panics when `SharedArrayBuffer` is missing. That becomes an error
/// only in a build that unwinds, and the web app is built with `panic=abort`.
#[cfg(target_family = "wasm")]
pub(crate) fn safe_spawn<F>(f: F) -> std::result::Result<JoinHandle<()>, Error>
where
    F: FnOnce() + Send + 'static,
{
    match catch_unwind(AssertUnwindSafe(|| spawn(f))) {
        Ok(handle) => Ok(handle),
        Err(panic_info) => Err(classify_panic_payload(panic_info).into()),
    }
}
