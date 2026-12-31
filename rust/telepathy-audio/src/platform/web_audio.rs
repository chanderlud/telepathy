//! Microphone capture through an AudioWorklet, which works around
//! <https://github.com/RustAudio/cpal/issues/813#issuecomment-2413007276>.

#![cfg(target_family = "wasm")]

use crate::processor::{RingBufferInput, ring_frames};
use crate::{Error, WasmError};
use rtrb::RingBuffer;
use std::sync::Arc;
use tracing::{error, warn};
use wasm_bindgen::{JsCast, JsValue, prelude::Closure};
use wasm_bindgen_futures::JsFuture;
use wasm_sync::Condvar;
use web_sys::BlobPropertyBag;

/// An open microphone, which closes when dropped.
///
/// This is `Send` and `Sync`, but the JavaScript objects in it may be used only
/// on the main thread.
pub struct WebAudioWrapper {
    consumer: Option<rtrb::Consumer<f32>>,
    notify: Arc<Condvar>,
    sample_rate: f32,
    _source: web_sys::MediaStreamAudioSourceNode,
    _media_devices: web_sys::MediaDevices,
    /// Owns the ring's producer.
    js_closure: Option<Closure<dyn FnMut(JsValue)>>,
    _worklet_node: web_sys::AudioWorkletNode,
    _microphone: OpenMicrophone,
    audio_ctx: OpenAudioContext,
}

impl WebAudioWrapper {
    /// The rate the browser captures at.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate as u32
    }

    /// Opens the microphone, which shows the browser's permission prompt.
    ///
    /// Call this on the main thread during a user interaction. Some browsers
    /// start the audio context suspended, and [`resume`](Self::resume) starts it.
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

        let (mut input_producer, input_consumer) =
            RingBuffer::<f32>::new(ring_frames(sample_rate as u32));
        let notify = Arc::new(Condvar::new());
        let notify_clone = notify.clone();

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

    /// Starts capture in a browser that opened the audio context suspended.
    /// [`AudioInputBuilder::build`](crate::io::AudioInputBuilder::build) calls this.
    pub fn resume(&self) {
        _ = self.audio_ctx.0.resume();
    }

    pub(crate) fn get_input(&mut self) -> RingBufferInput {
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
        let _ = self._source.disconnect();
        let _ = self._worklet_node.disconnect();
        // Drop the producer, which the closure owns, before waking the reader, so
        // that it sees the end of the stream (audio-1).
        drop(self.js_closure.take());
        self.notify.notify_one();
    }
}

unsafe impl Send for WebAudioWrapper {}

unsafe impl Sync for WebAudioWrapper {}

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
