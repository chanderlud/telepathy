//! Web Audio API integration for WASM targets.
//!
//! This module provides audio input support for web browsers using the
//! Web Audio API and AudioWorklet. It enables microphone capture in web
//! applications with low latency.
//!
//! ## Architecture
//!
//! ```text
//! ┌───────────────┐    ┌──────────────────┐    ┌──────────────────┐
//! │ Microphone    │───▶│ AudioWorklet     │───▶│ WebAudioWrapper  │
//! │ (getUserMedia)│    │ (JS processor)   │    │ (Rust)           │
//! └───────────────┘    └──────────────────┘    └──────────────────┘
//!                              │
//!                              │ postMessage (Float32Array)
//!                              ▼
//!                      ┌──────────────────┐    ┌──────────────────┐
//!                      │ Shared Buffer    │───▶│ WebAudioInput    │
//!                      │ (Mutex<Vec<f32>>)│    │ (AudioInput impl)│
//!                      └──────────────────┘    └──────────────────┘
//! ```
//!
//! ## Browser Compatibility
//!
//! - **Chrome 66+**: Full AudioWorklet support
//! - **Firefox 76+**: Full AudioWorklet support
//! - **Safari 14.1+**: Full AudioWorklet support
//! - **Edge 79+**: Full AudioWorklet support (Chromium-based)
//!
//! Older browsers without AudioWorklet support will fail during initialization.
//!
//! ## Async Initialization Requirement
//!
//! Web Audio API requires async initialization because:
//! 1. `getUserMedia()` requires user permission (async prompt)
//! 2. `audioWorklet.addModule()` loads JavaScript module asynchronously
//! 3. Audio context may start suspended and require user gesture to resume
//!
//! ## Implementation Notes
//!
//! Based on the workaround from [cpal issue #813](https://github.com/RustAudio/cpal/issues/813#issuecomment-2413007276).
//! The AudioWorklet processor is embedded as inline JavaScript and loaded via Blob URL.
//!
//! ## Usage
//!
//! Create a [`WebAudioWrapper`] via [`WebAudioWrapper::new()`] (async, must be called on the
//! main thread during a user interaction), then pass it to
//! [`AudioInputBuilder::web_audio_wrapper()`](crate::AudioInputBuilder::web_audio_wrapper)
//! before calling [`AudioInputBuilder::build()`](crate::AudioInputBuilder::build).

#![cfg(target_family = "wasm")]

use crate::internal::traits::{CHANNEL_SIZE, RingBufferInput};
use crate::{Error, WasmError};
use rtrb::RingBuffer;
use std::sync::Arc;
use tracing::{error, warn};
use wasm_bindgen::{JsCast, JsValue, prelude::Closure};
use wasm_bindgen_futures::JsFuture;
use wasm_sync::Condvar;
use web_sys::BlobPropertyBag;

/// Wrapper for Web Audio API input handling.
///
/// This struct manages the audio context, media stream, and AudioWorklet
/// for capturing audio input in a web browser. It handles all the JavaScript
/// interop required for low-latency microphone capture.
///
/// ## Lifecycle
///
/// 1. **Creation** ([`new`](Self::new)): Async initialization
///    - Creates AudioContext
///    - Requests microphone permission via `getUserMedia`
///    - Registers inline AudioWorklet processor
///    - Connects audio graph
///
/// 2. **Running**: Audio flows through worklet to shared buffer
///    - AudioWorklet receives audio in real-time
///    - Posts Float32Array samples via `postMessage`
///    - Rust closure pushes to shared buffer
///    - [`WebAudioInput`] reads from buffer
///
/// 3. **Cleanup** ([`Drop`]): Disconnects and releases resources
///    - Clears message handler
///    - Disconnects audio graph
///    - Stops microphone tracks
///    - Closes AudioContext
///
/// ## Thread Safety
///
/// Implements `Send` and `Sync` despite containing JS objects. The JavaScript
/// objects are only accessed from the browser's main thread through
/// wasm-bindgen's safety guarantees.
///
/// ## Implementation Notes
///
/// Based on the workaround from [cpal issue #813](https://github.com/RustAudio/cpal/issues/813#issuecomment-2413007276).
pub struct WebAudioWrapper {
    consumer: Option<rtrb::Consumer<f32>>,
    notify: Arc<Condvar>,
    sample_rate: f32,
    _source: web_sys::MediaStreamAudioSourceNode,
    _media_devices: web_sys::MediaDevices,
    /// Owns the ring's producer; dropped in `Drop` before the reader is
    /// notified, so the reader observes end-of-stream when it wakes.
    js_closure: Option<Closure<dyn FnMut(JsValue)>>,
    _worklet_node: web_sys::AudioWorkletNode,
    _microphone: OpenMicrophone,
    audio_ctx: OpenAudioContext,
}

/// A microphone stream that stops when dropped. The browser keeps recording
/// until every track is stopped, even once nothing refers to the stream.
struct OpenMicrophone(web_sys::MediaStream);

impl Drop for OpenMicrophone {
    fn drop(&mut self) {
        let tracks = self.0.get_tracks();
        for i in 0..tracks.length() {
            if let Ok(track) = tracks.get(i).dyn_into::<web_sys::MediaStreamTrack>() {
                track.stop();
            }
        }
    }
}

/// An audio context that closes when dropped.
struct OpenAudioContext(web_sys::AudioContext);

impl Drop for OpenAudioContext {
    fn drop(&mut self) {
        let _ = self.0.close();
    }
}

/// The URL of a blob, which the page keeps in memory until it is revoked.
struct ObjectUrl(String);

impl Drop for ObjectUrl {
    fn drop(&mut self) {
        _ = web_sys::Url::revoke_object_url(&self.0);
    }
}

/// Tells a refused microphone from the other reasons `getUserMedia` fails.
fn microphone_error(error: JsValue) -> Error {
    let refused = error
        .dyn_ref::<js_sys::Error>()
        .is_some_and(|error| error.name() == "NotAllowedError");
    if refused {
        WasmError::MicrophoneRefused.into()
    } else {
        error.into()
    }
}

impl WebAudioWrapper {
    /// The rate the browser captures at.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate as u32
    }

    /// Creates a new WebAudioWrapper and initializes the audio input.
    ///
    /// This async method performs the complete audio initialization sequence:
    ///
    /// 1. Requests microphone access via `navigator.mediaDevices.getUserMedia`
    /// 2. Creates an AudioContext at 48 kHz, or at the browser's default sample rate
    /// 3. Creates inline AudioWorklet processor (embedded JavaScript)
    /// 4. Registers processor via Blob URL
    /// 5. Connects: MediaStreamSource -> AudioWorkletNode
    /// 6. Sets up message handler for receiving audio data
    ///
    /// # Errors
    ///
    /// Returns `JsValue` error if:
    /// - Window or navigator not available
    /// - Microphone permission denied by user
    /// - AudioWorklet registration fails
    /// - Audio graph connection fails
    ///
    /// # Browser Behavior
    ///
    /// - Will show browser permission prompt for microphone access
    /// - AudioContext starts in suspended state in some browsers
    /// - Call [`resume`](Self::resume) after user interaction if needed
    pub async fn new() -> Result<Self, Error> {
        // The microphone comes first: a prompt nobody answers keeps this waiting, and an
        // audio context opened before it would stay open too.
        let media_devices = web_sys::window()
            .ok_or(JsValue::from_str("unable to get window"))?
            .navigator()
            .media_devices()?;

        let constraints = web_sys::MediaStreamConstraints::new();
        let track_constraints = web_sys::MediaTrackConstraints::new();
        track_constraints.set_echo_cancellation(&JsValue::FALSE);
        track_constraints.set_noise_suppression(&JsValue::FALSE);
        track_constraints.set_auto_gain_control(&JsValue::FALSE);
        constraints.set_audio(&track_constraints.unchecked_into::<JsValue>());

        let stream_promise = media_devices.get_user_media_with_constraints(&constraints)?;
        let stream_value = JsFuture::from(stream_promise)
            .await
            .map_err(microphone_error)?;
        let microphone = OpenMicrophone(stream_value.dyn_into::<web_sys::MediaStream>()?);

        let context_options = web_sys::AudioContextOptions::new();
        context_options.set_sample_rate(48_000_f32);
        let mut used_fallback_audio_context = false;
        let mut audio_ctx = match web_sys::AudioContext::new_with_context_options(&context_options)
        {
            Ok(audio_ctx) => OpenAudioContext(audio_ctx),
            Err(error) => {
                warn!(
                    "failed to create 48 kHz AudioContext, falling back to browser default sample rate: {:?}",
                    error
                );
                used_fallback_audio_context = true;
                OpenAudioContext(web_sys::AudioContext::new()?)
            }
        };
        let source = match audio_ctx.0.create_media_stream_source(&microphone.0) {
            Ok(source) => source,
            Err(error) if !used_fallback_audio_context => {
                warn!(
                    "failed to attach media stream to 48 kHz AudioContext, retrying with browser default sample rate: {:?}",
                    error
                );
                drop(audio_ctx);
                audio_ctx = OpenAudioContext(web_sys::AudioContext::new()?);
                audio_ctx.0.create_media_stream_source(&microphone.0)?
            }
            Err(error) => return Err(error.into()),
        };
        let sample_rate = audio_ctx.0.sample_rate();

        // Return about Float32Array
        // return first input's first channel's samples
        // https://developer.mozilla.org/ja/docs/Web/API/AudioWorkletProcessor/process
        let processor_js_code = r#"
            class TelepathyProcessor extends AudioWorkletProcessor {
                process(inputs, outputs, parameters) {
                    const frame = inputs[0][0];
                    if (frame != undefined) {
                        const buf = frame.buffer.slice(frame.byteOffset, frame.byteOffset + frame.byteLength);
                        this.port.postMessage(buf, [buf]);
                    }
                    return true;
                }
            }

            registerProcessor('telepathy-processor', TelepathyProcessor);
        "#;

        let blob_parts = js_sys::Array::new();
        blob_parts.push(&JsValue::from_str(processor_js_code));

        let type_: BlobPropertyBag = BlobPropertyBag::new();
        type_.set_type("application/javascript");

        let blob = web_sys::Blob::new_with_str_sequence_and_options(&blob_parts, &type_)?;

        let url = ObjectUrl(web_sys::Url::create_object_url_with_blob(&blob)?);
        let processor = audio_ctx.0.audio_worklet()?.add_module(&url.0)?;
        JsFuture::from(processor).await?;
        drop(url);

        let worklet_node = web_sys::AudioWorkletNode::new(&audio_ctx.0, "telepathy-processor")?;

        source.connect_with_audio_node(&worklet_node)?;

        let (mut input_producer, input_consumer) = RingBuffer::<f32>::new(CHANNEL_SIZE);
        let notify = Arc::new(Condvar::new());
        let notify_clone = notify.clone();

        // Transferable ArrayBuffer
        let js_closure = Closure::wrap(Box::new(move |msg: JsValue| {
            let message_event = match msg.dyn_into::<web_sys::MessageEvent>() {
                Ok(message_event) => message_event,
                Err(error) => {
                    error!("failed to handle worker message event: {:?}", error);
                    return;
                }
            };
            let array_buffer = match message_event.data().dyn_into::<js_sys::ArrayBuffer>() {
                Ok(array_buffer) => array_buffer,
                Err(error) => {
                    error!("failed to decode worker message data: {:?}", error);
                    return;
                }
            };
            let float32_array = js_sys::Float32Array::new(&array_buffer);
            let sample_len = float32_array.length() as usize;
            if sample_len == 0 {
                return;
            }
            if sample_len > 128 {
                error!(
                    "received oversized audio frame from worklet: {} samples",
                    sample_len
                );
                return;
            }
            let mut scratch = [0.0_f32; 128];
            float32_array.copy_to(&mut scratch[..sample_len]);

            let Ok(chunk) = input_producer.write_chunk_uninit(sample_len) else {
                return;
            };
            chunk.fill_from_iter(scratch.into_iter().take(sample_len));
            notify_clone.notify_one();
        }) as Box<dyn FnMut(JsValue)>);

        let js_func = js_closure.as_ref().unchecked_ref();

        worklet_node.port()?.set_onmessage(Some(js_func));

        Ok(WebAudioWrapper {
            consumer: Some(input_consumer),
            notify,
            sample_rate,
            _source: source,
            _media_devices: media_devices,
            js_closure: Some(js_closure),
            _worklet_node: worklet_node,
            _microphone: microphone,
            audio_ctx,
        })
    }

    /// Resumes the audio context if it was suspended.
    pub fn resume(&self) {
        _ = self.audio_ctx.0.resume();
    }

    pub fn get_input(&mut self) -> RingBufferInput {
        RingBufferInput::new(
            self.consumer.take().expect("consumer already consumed"),
            self.notify.clone(),
        )
    }
}

impl Drop for WebAudioWrapper {
    fn drop(&mut self) {
        // stop JS from ever calling the Rust closure again
        if let Ok(port) = self._worklet_node.port() {
            port.set_onmessage(None);
            port.close();
        }
        // disconnect the audio graph
        let _ = self._source.disconnect();
        let _ = self._worklet_node.disconnect();
        // Abandon the producer (owned by the closure, which JS can no longer
        // call), then wake the reader so it observes end-of-stream (audio-1).
        // The microphone and the context close as their fields drop.
        drop(self.js_closure.take());
        self.notify.notify_one();
    }
}

unsafe impl Send for WebAudioWrapper {}

unsafe impl Sync for WebAudioWrapper {}
