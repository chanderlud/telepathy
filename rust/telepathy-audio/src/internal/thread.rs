//! Thread abstraction for cross-platform compatibility.
//!
//! This module provides a unified threading API that works across both native
//! and WASM targets:
//!
//! - **Native**: Re-exports `std::thread` (OS threads)
//! - **WASM**: Re-exports `wasm_thread` (Web Workers)
//!
//! The `wasm_thread` crate provides a near-identical API to `std::thread`,
//! allowing the rest of the codebase to use `crate::internal::thread::spawn`
//! and `crate::internal::thread::JoinHandle` without conditional compilation
//! at each call site.
//!
//! ## Safe Spawning on WASM
//!
//! [`safe_spawn`] wraps `thread::spawn` with `std::panic::catch_unwind` on
//! WASM targets. If threading is unavailable (e.g., missing COOP/COEP headers
//! for `SharedArrayBuffer`), the spawn panics; `safe_spawn` catches this and
//! returns `Err(AudioError::WasmThreading(...))` instead of crashing. That needs a
//! build that unwinds. The web app is built with `panic=abort`, where the panic
//! ends the program.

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
/// `channel` is the sink or source the processor works with. It stays open until
/// `on_exit` has returned, so whoever holds the other end learns of a failure
/// before it sees the channel close.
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

/// Spawns a thread, catching panics on WASM when threading is unavailable.
///
/// On native targets this is a simple wrapper around `std::thread::spawn`.
/// On WASM targets the call is wrapped with `std::panic::catch_unwind` so
/// that a missing `SharedArrayBuffer` (or any other spawn-time panic) is
/// converted into `AudioError::WasmThreading`, in a build that unwinds.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn safe_spawn<F>(f: F) -> std::result::Result<JoinHandle<()>, Error>
where
    F: FnOnce() + Send + 'static,
{
    Ok(spawn(f))
}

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
