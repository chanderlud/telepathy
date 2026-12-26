//! The frontend boundary: one handler for every event.
use crate::types::CoreEvent;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// Why a frontend handler failed. It costs the one event it was called for.
pub type EventError = Box<dyn std::error::Error + Send + Sync>;

/// The frontend's answer to one event: the future completes once the event
/// was handled. A prompt the frontend could not show is declined by the core.
pub type EventAnswer = Pin<Box<dyn Future<Output = Result<(), EventError>> + Send>>;

/// Delivers one event to the frontend. Called in emission order from one task.
pub type EventHandler = Arc<dyn Fn(CoreEvent) -> EventAnswer + Send + Sync>;
