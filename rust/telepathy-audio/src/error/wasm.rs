//! Failures that only a web build has.

/// Failures of the browser's audio, microphone or threads.
#[derive(Debug)]
#[non_exhaustive]
pub enum WasmError {
    /// A JS-side error bubbled up via `wasm_bindgen`.
    JavaScript(String),
    /// The user or the browser refused access to the microphone.
    MicrophoneRefused,
    /// `thread::spawn` panicked (typically because `SharedArrayBuffer` is unavailable).
    ThreadSpawnPanic {
        /// The likely cause.
        reason: SpawnFailureReason,
        /// The panic message, if it had one.
        message: Option<String>,
    },
}

impl std::fmt::Display for WasmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WasmError::JavaScript(value) => write!(f, "JavaScript error: {:?}", value),
            WasmError::MicrophoneRefused => write!(f, "microphone access was refused"),
            WasmError::ThreadSpawnPanic { reason, message } => {
                if let Some(msg) = message {
                    write!(f, "wasm thread spawn panicked ({}): {}", reason, msg)
                } else {
                    write!(f, "wasm thread spawn panicked: {}", reason)
                }
            }
        }
    }
}

impl std::error::Error for WasmError {}

/// Classifies why a `thread::spawn` call panicked on WASM.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpawnFailureReason {
    /// No COOP/COEP headers; `SharedArrayBuffer` is unavailable.
    SharedArrayBufferUnavailable,
    /// `spawn` panicked for some other reason.
    Other,
}

impl std::fmt::Display for SpawnFailureReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpawnFailureReason::SharedArrayBufferUnavailable => write!(
                f,
                "threading unavailable (missing SharedArrayBuffer / COOP-COEP headers)"
            ),
            SpawnFailureReason::Other => write!(f, "spawn panicked for an unknown reason"),
        }
    }
}

/// Tells a missing `SharedArrayBuffer` from other spawn panics by the panic
/// message.
pub(crate) fn classify_panic_payload(panic_info: Box<dyn std::any::Any + Send>) -> WasmError {
    if let Some(s) = panic_info.downcast_ref::<&'static str>() {
        if s.contains("SharedArrayBuffer") || s.contains("COOP") || s.contains("COEP") {
            return WasmError::ThreadSpawnPanic {
                reason: SpawnFailureReason::SharedArrayBufferUnavailable,
                message: Some((*s).to_string()),
            };
        }
        return WasmError::ThreadSpawnPanic {
            reason: SpawnFailureReason::Other,
            message: Some((*s).to_string()),
        };
    }
    if let Some(s) = panic_info.downcast_ref::<String>() {
        if s.contains("SharedArrayBuffer") || s.contains("COOP") || s.contains("COEP") {
            return WasmError::ThreadSpawnPanic {
                reason: SpawnFailureReason::SharedArrayBufferUnavailable,
                message: Some(s.clone()),
            };
        }
        return WasmError::ThreadSpawnPanic {
            reason: SpawnFailureReason::Other,
            message: Some(s.clone()),
        };
    }
    WasmError::ThreadSpawnPanic {
        reason: SpawnFailureReason::Other,
        message: None,
    }
}
