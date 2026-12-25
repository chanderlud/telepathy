# telepathy-audio design audit

Area AUDIO. Source: `/home/coder/workspaces/telepathy-worktrees/backend-design-audit` at `614213e1`. Every file under `rust/telepathy-audio/` was read in full (coverage table at the end). Callers were traced with `rg` and codegraph across `telepathy-core`, `telepathy-cli`, the web build (`web/build_web.sh`: `+atomics +bulk-memory +simd128`, nightly `build-std`), the FRB bindings and `lib/`. One measurement was taken outside the worktree in `../simd_probe/` (results in `../simd_probe_results.txt`).

## How the subsystem works now

The crate is 17,129 lines: 9,144 in `src/` (of which about 2,300 are `#[cfg(test)]`), 2,344 in `tests/`, 1,216 in `benches/`, 323 in `examples/`, plus `Cargo.toml` and `README.md`. It exports four public modules (`devices`, `io`, `player`, `error`), one convenience module (`adapters`) and three `#[doc(hidden)] pub mod`s (`internal`, `sea`, `constants`) that exist so the crate's own integration tests and benches can reach private code. `telepathy-core` uses five items from them: `internal::traits::{AudioInput, AudioOutput}`, `internal::buffer_pool::{BufferPool, PooledBuffer, PooledBytes}`, `internal::NETWORK_FRAME`, `internal::utils::db_to_multiplier`, plus `sea::encoder::{MAX_VBR_EFFORT, RECOMMENDED_VBR_EFFORT}`. The CLI uses `internal::traits` for its loopback host.

**Pieces of mutable state and their owners**

| State | Owner | Written by | Read by |
|---|---|---|---|
| cpal input `Stream` (native) | `AudioInputHandle._stream` (`io/input.rs:630`) | cpal | cpal |
| `WebAudioWrapper` (wasm): `AudioContext`, mic tracks, worklet node, JS closure holding the rtrb producer | `AudioInputHandle._web_audio` (`io/input.rs:632`) | main thread | JS worklet |
| Input ring `RingBuffer<f32>(2400)` + `Condvar` | producer in `RingBufferSender` inside the cpal/JS callback (`io/input.rs:694`), consumer in `RingBufferInput` on the processor thread (`internal/traits.rs:86`) | audio callback | processor thread |
| Output ring `RingBuffer<f32>(9600)` | producer `RingBufferOutput` on the processor thread (`internal/traits.rs:162`), consumer in the cpal output callback (`devices/cpal_host.rs:574`) | processor thread | audio callback |
| Player ring `RingBuffer<f32>(9600)` + `Condvar` + `AtomicBool` cancel | producer `BlockingRingBufferOutput` on the player's CPU task (`player.rs:542`), consumer in the player's own cpal callback (`player.rs:821`) | CPU task | audio callback |
| Volume, RMS threshold, mute, deafen, RMS level, loss | `Arc<Atomic*>` created by core's `AudioControls` / `StatisticsCollectorState` and lent to the builders through `*_shared()`; wrapped once more in `InputProcessorState` / `OutputProcessorState` (`internal/state.rs`) | core (controls), processor thread (RMS, loss) | processor thread |
| Output fade state (`last_sample`, `was_underrun`, `was_missing`) | captured by the cpal output closure (`devices/cpal_host.rs:569-571`) | audio callback | audio callback |
| Player fade state (`last_samples`, `i`, `processor_canceled`, `processor_finished`) | captured by the player's closure / shared with the CPU task (`player.rs:790-811`) | audio callback and CPU task | both |
| SEA encoder/decoder state, denoiser, resampler, scratch buffers | processor thread (owned by `input_processor` / `output_processor` locals) | processor thread | processor thread |
| Buffer pool (128 x 960 B per input stream) | `InputProcessorState.buffer_pool` (`internal/state.rs:60`), plus two 8-buffer packet pools per connection in core (`connections.rs:104,152`) | processor thread / core | same |
| Player output device preference | `AudioPlayer.output_device: Arc<tokio::Mutex<Option<DeviceId>>>` (`player.rs:356`), separate from core's `AudioControls.output_device` | Dart via `SoundPlayer::update_output_device` | player |

**Tasks spawned**

- One OS thread per input stream and per output stream (`thread::safe_spawn`, `io/input.rs:491`, `io/output.rs:273`); a Web Worker each on wasm (`wasm_thread`). Each runs `input_processor` / `output_processor` and exits when its input ends (ring abandoned, or source `Closed`).
- One playback task per sound: `tokio::spawn` (native) or `spawn_local` (wasm) for `play_sound_with_device`, and inside it one `spawn_blocking` / worker for the CPU-side `processor` (`player.rs:430-463, 880-891, 1218-1239`).
- The cpal audio callbacks run on the host's real-time thread (native) or the browser's audio render thread (wasm).

**Channels and locks**

- Device → processor: rtrb lock-free ring; the processor parks on a `Condvar` (dummy `Mutex<()>`) with a 50 ms bound (`internal/traits.rs:45,126-128`); the producer notifies after every write and on drop (abandon first, then notify, `io/input.rs:723-729`).
- Processor → device (output): rtrb ring, no condvar; the writer drops what does not fit and reports the count as loss (`internal/traits.rs:183-197`).
- Player CPU task → device: rtrb ring plus a `Condvar`; the callback notifies after every device frame it drains (`player.rs:850`), the writer parks in an unbounded wait with a double-check of the `canceled` flag (`player.rs:591-604`).
- Core → output processor: kanal `Receiver<Bytes>` behind `AudioDataSource::recv`; input processor → core: kanal `Sender<PooledBuffer>` behind `AudioDataSink::send`. Device errors go through a `Box<dyn FnMut(cpal::Error)>` (`io/mod.rs:46`) into core's tokio mpsc `stream_error`.
- Processor thread exit: the `JoinHandle` is stored in the handle and **dropped, never joined**; a fatal error inside the thread is written with `error!` and nothing else (`io/input.rs:501`, `io/output.rs:282`).

**Teardown paths**

- Call (`CallAudio::stop`, `call_audio.rs:150-181`): cancel the token → await the two network tasks (the output task's exit drops the kanal `Sender`, so the output processor sees `Closed`) → await statistics → the `_input` / `_output` bindings drop at function end. Dropping an input handle drops the cpal stream first (field order), which abandons the ring and wakes the processor; nothing waits for it. On wasm the wrapper's `Drop` (`platform/web_audio.rs:324-340`) detaches the port, drops the closure (abandon), notifies, then stops the mic and closes the context through the RAII guards.
- Audio test: `loopback` (`audio.rs:413-454`) forwards each `PooledBuffer` as a cloned `Bytes` to the output until `end_call`, then the same `stop`.
- Sound: cancel or natural end → the callback fades 60 frames and notifies `output_finished` → the task sleeps 1 s, drops the stream, joins the CPU task (`player.rs:927-961`).
- Web microphone: opened by core on the main thread, staged in `CallSlot`, taken by `setup_input`, owned by the handle once built; any earlier drop closes it (`OpenMicrophone`/`OpenAudioContext`/`ObjectUrl` guards).

**Native vs web input.** Native input goes through `AudioHost::open_input` → cpal stream in one of ten sample formats (`devices/cpal_host.rs:143-256`). Web input does not use cpal: core creates `WebAudioWrapper` (getUserMedia + inline AudioWorklet + `MessagePort`), the `wasm` `build` ignores the host and takes the wrapper's ring consumer (`io/input.rs:591-621`). Output uses cpal's WebAudio host on wasm and WASAPI/ALSA/CoreAudio/AAudio natively through the same `open_output`. The `AudioHost` trait therefore has no `open_input` on wasm (`devices/mod.rs:58`), and `MockAudioHost::open_input` is compiled out there too (`devices/mock_host.rs:74`).

**The player** (`player.rs`) builds its own f32-only cpal output stream with its own device lookup (fallback to default when the saved id is gone, `player.rs:756-768`, where `CpalAudioHost::get_device` is strict by contract, `cpal_host.rs:385-395`), its own error callback, its own second `cpal::default_host()` (`player.rs:381`), and its own linear cancel fade; the call path uses the Hann ramps in `cpal_host.rs`. Volume is read once per sound (`player.rs:1035`), so `AudioPlayer::set_volume` does not affect a sound that is already playing.

---

### AUDIO-01: A processor thread that dies takes the call's audio with it and reports nothing; the handles never join the threads they own

- Kind: bug class, API shape
- Evidence:
  - `io/input.rs:491-504` and `io/output.rs:273-285`: the thread body is `if let Err(e) = input_processor(..) { error!(..) }`; the result is dropped.
  - `io/input.rs:629-637`, `io/output.rs:308-314`: `_processor_handle: Option<JoinHandle<()>>` is always `Some` and is never joined (no `Drop` impl for either handle; `rg '\.join\(' src` finds joins only in tests). `io/output.rs:306-307` documents "Dropping the handle tears down the stream and joins the processor thread", which is false.
  - `internal/processor.rs:95-96, 262-263`: the resampler is constructed inside the thread with `?`, so a rubato rejection for a device rate ends the thread before the first frame. `io/input.rs:501` is the only trace.
  - `internal/thread.rs:45-56`: `safe_spawn` catches panics around `spawn()` only; a panic in the thread body is visible through the panic hook alone.
  - Core relies on ordering instead: `call_audio.rs:150-181` joins the network tasks (which closes the source) before the handles drop, so today a dead thread looks like silence until the call ends.
- Cost today: any processor-side failure (resampler construction, sink `Failed`, a codec bug, a panic) becomes "the other side hears nothing" with a log line. The same failure in a device stream is routed to the call controller through `on_error` and ends the call (`audio.rs:117-128`). Two error paths for one stream, and the one that is wired up is the one that cannot carry the thread's result.
- Proposal: one handle per stream that owns the stream and the processor's outcome.
  - `AudioInputHandle<S> { device: Option<S>, processor: ProcessorExit, controls: InputControls }` where `ProcessorExit` is `JoinHandle<Result<(), Error>>` on native and `Arc<Mutex<Option<Result<(), Error>>>> + Notify` on wasm (the thread writes it before it returns).
  - `impl Drop`: `drop(self.device.take())` first (that is what signals end-of-stream), then on native `let _ = self.processor.join()` (bounded in practice by `READ_WAIT_BOUND` = 50 ms for input, by source closure for output); on wasm leave the thread detached but keep the exit slot readable.
  - Replace `on_error(Box<dyn FnMut(cpal::Error)>)` with a `mpsc::UnboundedSender<StreamEvent>` the builder takes, `enum StreamEvent { Device(cpal::Error), Processor(Error), Exited }`. The processor thread closure sends `Processor(e)` on failure and `Exited` on success. Core's `setup_input`/`setup_output` already hold exactly such a sender (`audio.rs:101,121-128`); they stop wrapping their own closure and match on the event instead of `CpalErrorKind`.
  - Delete the `Option` wrappers that are always `Some`, and fix the two doc comments.
- Invariants to keep: the stream must be dropped before the processor is joined, or the join blocks on `read_into` for up to one bound; enforced by the `Drop` order. A late device error must not end the next call (ruled out in the 2026-12-18 audit through `end_call_generation`); unchanged, since the event channel is per call.
- Bug classes closed: silent death of a processor thread; thread leaks after a failed build; handle docs that promise a join that does not happen.
- Size: crate +40 to +60 (one enum, two `Drop` impls, exit slot on wasm, minus the two `Option` fields and `on_error` plumbing in both builders, about -40), core -20 (closure wrappers). Files: `io/input.rs`, `io/output.rs`, `io/mod.rs`, `internal/thread.rs`, `error.rs`, core `media/audio.rs`, `media/call_audio.rs`.
- Risk: medium. No wire change. The builder signature changes (`on_error` → `events`), which touches core in two places and the CLI not at all (it uses `AudioHost` only). FRB unaffected.
- Verification: new crate test: a sink that returns `Failed` makes the handle's event channel carry `Processor(_)` within the bound; a device error on the mock host arrives as `Device(_)`. Core's `audio_streams.rs` and `device_failures.rs` already drive both device failures through the public handle and keep passing once they match on `StreamEvent`. Gap: no test today exercises a failing resampler; add one with a device rate rubato rejects.
- Confidence: high. Raised further by a failing-first test that a `Failed` sink is observed by the handle before `Drop` returns.

### AUDIO-02: Three ring-buffer/condvar disciplines and two fade implementations; the audio-1 lost wake-up was fixed in one, the player's copy of the same wait is recorded as "self-heals by accident"

- Kind: redundancy, bug class
- Evidence:
  - Blocking reader with a 50 ms bound and abandon check: `internal/traits.rs:116-139`. Producer that abandons before notifying: `io/input.rs:710-729`, `platform/web_audio.rs:324-340`.
  - Non-blocking writer that drops on full and turns abandonment into "all samples lost": `internal/traits.rs:183-197` (`Err(_) => Ok(samples.len())`). The output processor therefore never learns that the device is gone; it keeps decoding until the source closes (`internal/processor.rs:334-337`).
  - Blocking writer with an unbounded wait, a cancel flag and a re-check after locking: `player.rs:576-610`; its consumer notifies once per device frame (`player.rs:850`), so the audio thread wakes the CPU task about 48 000 times per second.
  - Two underrun/cancel fades: Hann over `TRANSITION_LENGTH = 48` samples with three state variables (`cpal_host.rs:569-661`, `internal/utils.rs:111-123`), and linear over `FADE_FRAMES = 60` frames with `fade_gain` (`player.rs:73-82, 822-862`), the latter written after audio-3 found the previous ramp was a hard cut.
  - The 2026-12-18 audio findings list the player's `write_samples_blocking` lost wake-up as the same shape as audio-1, "backed by the stream callback's notify_one() on every drained buffer ... so a missed wake-up self-heals there".
- Cost today: every teardown fix has to be found and applied three times (the fix plan's C20 covered the reader and `WebAudioWrapper::drop`; the writer in the player was left with a different protocol). The output writer's swallowed abandonment is a latent hole that core's teardown order happens to cover.
- Proposal: one `pub(crate) mod ring` with a shared core and two policies.
  - `struct FrameRing { producer, consumer, notify: Arc<(Mutex<()>, Condvar)>, closed: Arc<AtomicBool> }` and `FrameRing::new(capacity) -> (Reader, Writer)`. Both halves: check the ring, then `is_abandoned()`, then `closed`, then `wait_timeout(50 ms)`; both `Drop`s set `closed` first, then abandon the rtrb end, then `notify_one()`.
  - `Reader::read_exact(&mut [f32]) -> Result<usize, Closed>` (today's `RingBufferInput::read_into` body, which `impl AudioInput` calls).
  - `Writer::write_all(&[f32], cancel: &AtomicBool) -> Result<(), WriteError>` (the player's policy, with a bounded wait) and `Writer::write_best_effort(&[f32]) -> Result<usize, Closed>` (the call policy; `Err(Closed)` when abandoned instead of `Ok(len)`). `impl AudioOutput for Writer` keeps `is_full` / `write_samples` for the processor.
  - `RingBufferSender`, `BlockingRingBufferOutput`, `RingBufferInput`, `RingBufferOutput` and the JS closure's producer all become `FrameRing` halves; the JS closure keeps a `Writer`.
  - One `struct Fade { last: Vec<f32>, remaining: usize }` with `fn begin(&mut self, last: &[f32])`, `fn next_gain(&mut self) -> Option<f32>`, parameterised by length (48 for underrun, 60 for cancel), Hann or linear chosen once. Both callbacks call it.
- Invariants to keep: abandon-then-notify order (audio-1, `RingBufferSender::drop`); the reader never depends on a notification (bounded wait); the producer's thread takes no lock (the `Condvar` mutex is only taken by the waiting side); a canceled player write never blocks forever (cancel flag checked before and after the lock). Each is enforced once in `FrameRing`, with the two existing audio-1 tests retargeted at it.
- Bug classes closed: the lost-wakeup family across all three sites; output processors that outlive their device; click classes from divergent fade code.
- Size: removed 260 to 300 (`traits.rs` 86-198, `input.rs` 688-730, `player.rs` 529-611, fade state in both callbacks); added 150 to 180 (`ring.rs`, `fade.rs`). Net -110 to -140. Files: `internal/traits.rs`, `io/input.rs`, `player.rs`, `devices/cpal_host.rs`, `platform/web_audio.rs`, `internal/utils.rs`.
- Risk: low. No wire, storage or FRB change. Behavior change: the output processor returns `Err(Channel(ConsumerAbandoned))` when the device vanishes, which AUDIO-01 then reports.
- Verification: `ring_buffer_input_reader_woken_before_abandon_still_reaches_eof`, `dropping_the_input_sender_wakes_a_parked_reader_at_end_of_stream`, the six `RingBufferOutput` tests, `cancel_fade_ramps_monotonically_to_silence_within_fade_frames`, `processor_plays_every_channel_at_the_rate_limits`. Add: writer abandoned → `write_best_effort` returns `Closed` and `output_processor` exits before the source closes; player `write_all` returns within one bound after cancel. Gap: no test drives the cpal output callback's fade; it is only reachable with a device.
- Confidence: high.

### AUDIO-03: `internal`, `sea` and `constants` are public so the crate's own tests and benches can reach them; that is how a safe public wrapper over an unchecked kernel became SEC-029

- Kind: API shape, bug class
- Evidence:
  - `lib.rs:240-246`: `#[doc(hidden)] pub mod {constants, internal, sea}`. `internal::processing` exposes seven `pub unsafe fn` (`processing.rs:225,246,275,322,350,387,432`) and three scalar `pub fn` that production never calls (`processing.rs:214,265,311`); their only callers are the crate's unit tests and `benches/x86_processing.rs`.
  - SEC-029: `wide_i16_to_f32` was a safe `pub fn` whose AVX2 path ignored `out.len()`; reachable from any dependent crate without `unsafe`. The fix (`c4c7f19d`) bounded the loop; the module stayed public.
  - Core's real use is five items (`internal/traits`, `buffer_pool`, `NETWORK_FRAME`, `utils::db_to_multiplier`, `sea::encoder` consts, plus `SeaEncoder`/`SeaDecoder`/`EncoderSettings`/`SeaFileHeader` through `sea`); the integration tests (`tests/audio_integration_test/*.rs`, 2,344 lines) use `internal::processor`, `state`, `processing`, `utils::resampler_factory`, `sea::codec::bits`, `constants::MINIMUM_SILENCE_LENGTH`.
  - `Cargo.toml:17` declares `test-internals = []`; nothing enables it and the only item it gates (`lib.rs:258-259`, the `MINIMUM_SILENCE_LENGTH` re-export) is unused because the test imports `telepathy_audio::constants::MINIMUM_SILENCE_LENGTH` directly.
  - The `AudioHost` trait returns `impl AudioInput` from `open_input` (`devices/mod.rs:63`), so every `AudioHost` implementor already needs `internal::traits::AudioInput` to be nameable; the CLI's `stalls.rs` and `test_audio.rs` and four core test hosts import it.
- Cost today: 922 lines of SIMD code with a public unsafe surface, a feature that does nothing, and a `doc(hidden)` boundary that reads as "internal" but is a dependency of three crates.
- Proposal:
  - `pub use` the five items core needs at the crate root or in `devices` (`pub devices::AudioInput`, `pub devices::AudioOutput`, `pub FRAME_SIZE`, `pub NETWORK_FRAME`, `pub fn db_to_multiplier`). Make `internal` and `constants` `pub(crate)`.
  - Make `sea` a real, documented public API limited to `SeaEncoder`, `SeaDecoder`, `EncoderSettings`, `SeaFileHeader`, `SeaError` (core already depends on `sea::encoder` constants and the README advertises the codec); `codec` becomes `pub(crate)`.
  - Move the integration tests into `#[cfg(test)] mod tests` in the modules they cover (they are already split that way: `processors.rs` → `processor.rs`, `processing.rs` → `processing.rs`, `custom_io.rs`/`codec_settings.rs` → `io/`, `sea_codec.rs` → `sea/`), or, if they must stay a separate crate, enable `test-internals` from `[[test]] required-features` and add it to the test command in `docs/CI.md`. Delete the feature either way if the tests move.
  - Point `benches/throughput_bench.rs` and `wasm_operations.rs` at the public builders with `MockAudioHost` (which is what a caller does, and it times the thread spawn too); drop the `BitPacker` bench or make it a unit bench behind `cfg(bench)`.
- Invariants to keep: none depend on the visibility. The equality tests that pin the SIMD wrappers to scalar stay where they are (unit tests).
- Bug classes closed: safe wrappers over unsafe kernels reachable by dependents (SEC-029's class).
- Size: visibility change 0 lines; tests moved ~2,300 lines (no net change); benches -120 to -160 lines if the two SIMD benches go with AUDIO-07. Files: `lib.rs`, `internal/mod.rs`, `sea/mod.rs`, `sea/codec/mod.rs`, `Cargo.toml`, `tests/`, `benches/`, core `media/audio.rs` and `connections.rs` imports, CLI `stalls.rs`/`test_audio.rs` imports, core tests `common.rs`/`join_races.rs` imports.
- Risk: low. Import paths change in three crates; no behavior.
- Verification: `cargo clippy -p telepathy_audio -p telepathy_core -p telepathy_cli` plus the existing suites. Gap: none.
- Confidence: high.

### AUDIO-04: The buffer pool saves one 960-byte allocation per 10 ms, leaks `PooledBuffer` through `AudioDataSink` into core, and core's own packet pools never recycle because `Bytes` is cloned before sending

- Kind: over-engineering, API shape
- Evidence:
  - `internal/buffer_pool.rs` (455 lines, 159 of them tests): 128 pre-allocated 960 B buffers per input stream (`state.rs:60`), a lock-free `crossbeam::queue::ArrayQueue`, `PooledBuffer`/`PooledBytes` wrappers whose `Drop` returns a buffer only when `Bytes::try_into_mut` succeeds (refcount 1).
  - `io/traits.rs:14-17`: `AudioDataSink::send(&self, data: PooledBuffer)`. Every sink (`adapters::MpscSink`, core `KanalSink`, the bench's `KanalSink`, the examples' `CrossbeamSink`, the test callback) is written in terms of the pool type, while `AudioDataSource::recv` deals in plain `Bytes`.
  - `internal/processor.rs:186-195`: one `acquire` and one `unsafe { slice::from_raw_parts }` per frame to copy the i16 frame in.
  - Core `connections.rs:102-105` and `170-171`: `send_datagram((*pooled_bytes).clone())` bumps the refcount, so when `pooled_bytes` drops the recovery fails and the buffer is freed; the eight-buffer packet pools never return a buffer. The 2026-12-18 audit recorded this as "performance only".
  - Core `audio.rs:440`: `loopback` does `message.clone_inner().freeze()`, which allocates a fresh `BytesMut` per frame precisely because the pooled buffer has to go back; the pool causes an allocation on the audio-test path.
  - `crossbeam` is a dependency of the crate for `ArrayQueue` alone.
- Cost today: 455 lines plus a trait-shaped constraint on every sink, an `unsafe` block, a `crossbeam` dependency, and ~123 KB pre-allocated per call for a saving of about one 1 KB allocation per 10 ms.
- Proposal: `AudioDataSink::send(&self, data: Bytes)`. `input_processor` keeps one `BytesMut` and calls `.clone().freeze()` (zero-copy) or `split_to`/`freeze` per frame; the raw path writes `to_ne_bytes` through `BufMut`. Delete `buffer_pool.rs`, `InputProcessorState::buffer_pool` and its `pool_size` parameter. Core: `KanalSink(Sender<Bytes>)`, `InputHelper<AsyncReceiver<Bytes>>`, `loopback` forwards the frame, `connections.rs` drops `packet_buffers` and `PooledBytes` and sends `Bytes::from(std::vec::Vec::with_capacity(964))` built per packet. `adapters::MpscSink` carries `Bytes`. Remove `crossbeam` from `[dependencies]` (the `custom_channel` example moves it to `[dev-dependencies]`).
- Invariants to keep: the processor never blocks on the sink (kanal unbounded, unchanged); a frame handed to core is immutable and cheap to clone (`Bytes` is both).
- Bug classes closed: use-after-free-class bugs in `inner_mut`/`freeze` ("buffer already consumed" panics, `buffer_pool.rs:172,185,203,214`) disappear with the type; the `unsafe` byte copy disappears.
- Size: crate -480 to -500 (`buffer_pool.rs` 455, `state.rs` ~12, `processor.rs` ~12 → 6, `io/traits.rs` and `adapters.rs` signatures, `tests/common.rs` helper), core -30 to -40. Files: `internal/buffer_pool.rs`, `internal/state.rs`, `internal/processor.rs`, `io/traits.rs`, `adapters.rs`, `lib.rs`, `Cargo.toml`, `examples/custom_channel.rs`, `benches/throughput_bench.rs`, core `media/audio.rs`, `media/connections.rs`, core tests.
- Risk: low. No wire change. `AudioDataSink` is public; core is its only production implementor.
- Verification: `callback_sink_receives_frames`, `sink_errors_propagate`, `input_processor_encodes_frames_with_sea`, core `audio_streams.rs` loopback tests. The ten `buffer_pool` tests go with the module. Gap: none.
- Confidence: high.

### AUDIO-05: The player rebuilds the output path (f32-only stream, own device policy, own error callback, own second host, volume read once) and the FRB surface carries a `SoundPlayer` plus an `ArcHost` whose only job is to hand a `cpal::Host` back to `Telepathy`

- Kind: API shape, redundancy
- Evidence:
  - `player.rs:818-875`: `output_device.build_output_stream::<f32>` with no sample-format dispatch, where `cpal_host.rs:559-678` handles ten formats for calls. A device whose backend refuses an F32 stream at its default config plays calls but no sounds (cannot be confirmed without such a device; cpal passes `T::FORMAT` to `build_output_stream_raw`, `cpal-0.18.2/src/traits.rs:330-332`).
  - `player.rs:756-768` falls back to the default device when the saved id is gone; `cpal_host.rs:385-395` documents the strict lookup as the contract ("callers ... must prune the selection upstream"). Two policies for one saved preference.
  - `player.rs:381` creates a second `cpal::default_host()` next to the one in `Telepathy`; `player.rs:1035` reads the volume once per sound (recorded in the 2026-12-18 audio findings); `player.rs:850` notifies a condvar per device frame.
  - Core `player.rs:44-50` `SoundPlayer::host() -> Arc<Host>`; `flutter.rs:55-79` `Telepathy::new(host: Arc<Host>, ..)`; `native.rs:24` builds its own `CpalAudioHost`. Dart `lib/main.dart:105-112` constructs a `SoundPlayer`, sets its device and volume, extracts `host = soundPlayer.host()` and passes it into `Telepathy`; `updateOutputDevice` and `set_output_device` are two Dart calls for one settings change. `lib/core/rust/player.dart:26` exports `ArcHost` as an opaque FRB type with no methods.
  - `AudioPlayer.output_device` (`player.rs:356`) and `AudioControls.output_device` (`controls.rs:33`) are two sources of truth for the output device.
- Cost today: ~200 lines of duplicated stream plumbing in the player, a device-format hole, a doc/behavior mismatch on stale device ids, and three FRB opaque types (`SoundPlayer`, `FlutterSoundHandle`, `ArcHost`) where one would do.
- Proposal:
  - Reuse the host: add `AudioHost::open_output_ring(device_id, error_cb) -> (FrameRing::Writer, u32, Self::OutputStream)` (from AUDIO-02) and make `open_output` wrap that writer in the best-effort policy. The player takes the writer with the blocking policy; the format dispatch, fade code and device lookup live in one place. The player's fallback becomes `if host.output_sample_rate(Some(id)).is_err() { None } else { Some(id) }`, which also gives the dead `output_sample_rate` trait method a caller.
  - `AudioPlayer::new(host: CpalAudioHost, output_volume: Arc<AtomicF32>)`; drop `set_output_device`, `host()` and the private `Arc<Mutex<Option<DeviceId>>>`; the player reads the device from the `AudioControls.output_device` snapshot the caller passes per play (`play(bytes, device: Option<&str>)`), so Dart calls `telepathy.set_output_device` once.
  - FRB: fold `SoundPlayer` into `Telepathy` (`telepathy.play_sound(bytes) -> FlutterSoundHandle`, `telepathy.set_sound_volume(db)`). `Telepathy::new` creates its own `CpalAudioHost` like `NativeTelepathy` does; `ArcHost` leaves the generated Dart. `SoundPlayer` and `updateOutputDevice` leave `lib/core/rust/player.dart`, `lib/main.dart` loses the host shuttle and one call.
- Invariants to keep: a canceled sound fades before the stream drops (unchanged, AUDIO-02's `Fade`); a sound on a vanished device plays on the default (kept, now expressed through the host); a sound's volume is independent of call volumes (kept: the player's own atomic).
- Bug classes closed: sounds silent on devices that need a non-F32 stream; device preference drift between the player and calls.
- Size: crate -180 to -220 (`player.rs` stream build, `BlockingRingBufferOutput`, callback fade state, device lookup, `set_output_device`, `host()`), +20 (host method); core -40 (`SoundPlayer` wrapper methods); Dart -1 opaque type, -1 constructor call, -1 method. Files: `player.rs`, `devices/mod.rs`, `devices/cpal_host.rs`, core `player.rs`, `flutter.rs`, `internal.rs`, `native.rs`, `frb_generated.rs` (regenerated), `lib/core/rust/player.dart`, `lib/main.dart`, `lib/core/utils/sound_effects.dart`, `lib/core/testing/mock_backend.dart`.
- Risk: medium. FRB API change (`SoundPlayer`, `ArcHost` removed; `Telepathy` gains two methods); needs `frb-bindings`. No wire change.
- Verification: player tests (`open_frame_source_*`, `test_processor_preserves_interleaved_stereo_frames`, `processor_plays_every_channel_at_the_rate_limits`, the two `wav_to_sea` tests) and the ignored `test_player`; Dart `mock_backend.dart` and the sound-effect widget tests (`mute_deafen_sounds_test.dart`). Gap: no automated test plays through a real device; the device-format claim needs one manual check on an I16-default device.
- Confidence: medium-high on the duplication and the FRB shape; medium on the F32-device failure (reasoned from cpal's API, not observed).

### AUDIO-06: Sample rate is validated by three different rules in three places, the input's output rate is computed twice from the same inputs, and the one builder knob that would make the promise hold (`output_sample_rate`) has no caller

- Kind: bug class, API shape
- Evidence:
  - Files: `AudioFormat::new` requires 1–8 channels and 8–192 kHz (`format.rs:6-7,22-39`). Wire: `AudioHeader::is_valid` requires 8 kHz < rate < 128 kHz (`core/messages.rs:206-211`). Live decoder: `SeaFileHeader::validate` requires rate ≠ 0 (`codec/file.rs:24-39`), with the file range applied only in `from_frame` (`file.rs:65-68`).
  - The rule "denoise → 48 kHz, else the device's rate" is implemented in core `audio.rs:227-238` for the header it sends, and again in the crate `io/input.rs:470-474` for the encoder. The crate's rule also honours `output_sample_rate` (`input.rs:342-347`), which nothing sets: no caller in core, CLI, tests, benches or examples.
  - The 2026-12-18 audio audit: "The advertised rate (setup_call) and the opened device (setup_input) can diverge if set_input_device lands between them, but the harness host reports one rate for every device and the value has no public observable." The peer then decodes at the advertised rate while the encoder ran at the device rate: a pitch shift for the whole call.
  - `AudioOutputBuilder::sample_rate(u32)` (`io/output.rs:133`) and the hand-built `SeaFileHeader { channels: 1, .., sample_rate }` (`io/output.rs:261-267`) take the wire number unchecked.
- Cost today: three ranges to keep in mind, one duplicated rule, and a reachable rate mismatch that the test harness cannot show.
- Proposal:
  - Make `AudioFormat` public with two constructors: `AudioFormat::new(channels, rate)` (non-zero, for devices and live streams) and `AudioFormat::for_file(channels, rate)` (the 8–192 kHz / 1–8 ch range). `SeaFileHeader` stores an `AudioFormat`; `from_frame` uses `for_file`, `SeaDecoder::new` accepts any. `AudioOutputBuilder::source_format(AudioFormat)`.
  - Core replaces the rate half of `AudioHeader::is_valid` with `AudioFormat::new(1, rate)` at negotiation and passes the value down instead of the bare `u32`.
  - Core `setup_input` sets `.output_sample_rate(local_configuration.sample_rate)`; when the device rate differs and denoise is off, the input processor resamples to the promised rate through the existing `resampler_factory` path. The advertised and encoded rates then agree by construction, and `setup_call`'s copy of the rule remains only as the default for the header.
- Invariants to keep: files stay range-checked at parse (SEC-011/SEC-012); a 384 kHz device keeps working for the audio test (`live_stream_round_trips_above_the_file_rate_range`), which is why the range must not move into `SeaDecoder::new`.
- Bug classes closed: advertised/encoded rate divergence; unvalidated wire rate reaching the decoder.
- Size: crate +25 to +35 (`format.rs`, `file.rs`, `io/output.rs`, `io/input.rs` docs), core +6 (`messages.rs`, `audio.rs`). Files: `format.rs`, `sea/codec/file.rs`, `io/output.rs`, `io/input.rs`, `lib.rs`, core `messages.rs`, `media/audio.rs`.
- Risk: low. Wire-compatible. Behavior change: input is resampled to the promised rate when the device changes under a call (today it is sent at the wrong rate).
- Verification: `file_header_rejects_formats_outside_the_playback_range`, `live_stream_round_trips_above_the_file_rate_range`, `input_processor_passes_all_frames_with_denoiser` (16 kHz → 48 kHz), core `offer_protocol.rs`. Add: a mock host whose `input_sample_rate` differs from the advertised rate produces frames at the advertised rate. Gap: exactly the divergence the harness cannot show today; the new mock-host test closes it.
- Confidence: high on the duplication and the dead knob; high that the knob closes the divergence (it is the documented purpose of `output_sample_rate`, `README.md:173-186`).

### AUDIO-07: Nine hand-written SIMD kernels plus runtime dispatch for five sample conversions that together cost about 1 µs per 10 ms frame; the benches that would justify them measure 4096 samples and gate nothing

- Kind: over-engineering
- Evidence:
  - `internal/processing.rs`: 619 non-test lines, of which about 420 are x86 intrinsics and runtime dispatch (`is_x86_feature_detected!` per call, `processing.rs:80,84,116,152,156,183,469`) and 124 are wasm v128. Five operations: multiply-clamp, i16→f32, scale-truncate-clamp, f32→i16, RMS. 303 lines of tests assert every backend equals scalar bit for bit.
  - Production calls: 480 samples, 100 per second, per stream (`processor.rs:154,167,183,316,318`, `player.rs:1046`).
  - Measurement (`../simd_probe/`, kernels copied verbatim, baseline x86-64 build like the crate, Ryzen 9 5900XT, three runs; the machine is shared so numbers vary by about 2x between runs): at 480 samples the AVX2 kernels save roughly 27 ns (mul), 40 ns (i16→f32), 0.65–0.9 µs (scale), 0.28–0.36 µs (f32→i16) and 25–120 ns (RMS) per frame, about 1.0–1.5 µs per 10 ms frame in total, 0.01–0.015 % of one core. The two big scalar gaps come from `f32::trunc` compiling to a libm call and from the saturating `as i16` sequence on the baseline target, not from missing vector width; writing the scalar scaler as `((*x * scale) as i32 as f32).clamp(..)` halved it in the probe. For scale: the codec's optional beam search alone is documented at "roughly 110 µs per 10 ms frame" (`sea/encoder.rs:12-16`), and RNNoise runs on every denoised frame.
  - `benches/x86_processing.rs` benchmarks 4096-sample frames and is not run in CI (`docs/CI.md` has no bench job); SEC-029 was found in this module by audit, not by a bench or a test.
- Cost today: ~900 lines (code, tests, two benches) whose entire benefit is below the noise of a shared machine, with a history of one security finding and one correctness fix.
- Proposal: keep the five `wide_*`/`calculate_rms` functions as the only entry points, implemented as the scalar bodies with the two rewrites above (`as i32 as f32` for truncation, `f as i32` clamped then `as i16` for narrowing). Delete the x86 intrinsics, `PREFETCH_DISTANCE` and the `is_x86_feature_detected!` dispatch. Keep the wasm v128 paths for `float_scaler` and `f32_to_i16` only until the scalar rewrites are timed in a browser (wasm32 emits `i32.trunc_sat_f32_s` for `as i32`, so the scalar form should also be fast there); delete `benches/x86_processing.rs`, keep `wasm_processing.rs` if the wasm paths stay. Make the module `pub(crate)` (AUDIO-03).
- Invariants to keep: scalar remains the reference; `wide_conversions_match_scalar_at_every_length` and `wide_i16_to_f32_stays_inside_the_shorter_slice` stay. The AVX `TOWARD_ZERO` rounding and the `as i32` cast agree by definition (both truncate toward zero and saturate), which the existing equality tests confirm once the kernels are gone.
- Bug classes closed: backend disagreement on length or rounding (SEC-029's class) by construction.
- Size: removed 550 to 750 (`processing.rs` non-test 619 → about 150; tests 303 → about 120; `benches/x86_processing.rs` 225), added 0. Files: `internal/processing.rs`, `benches/x86_processing.rs`, `Cargo.toml` bench entries, `lib.rs` doc.
- Risk: low. 0.01–0.015 % of a core on this machine; at most 0.15 % on a device ten times slower.
- Verification: the equality tests above, plus the throughput benches before and after at the real frame size. Gap: no wasm timing available here; the wasm kernels are the only part whose removal should wait for a browser measurement.
- Confidence: high for x86 (measured); medium for wasm (reasoned from codegen, not measured).

### AUDIO-08: Public API with no caller: two config DTOs, three `AudioHost` methods, one builder knob, every handle control method, `try_recv`, half of `BitPacker`, four `SeaError` variants, the `test-internals` feature, and an unreachable partial-read path

- Kind: redundancy
- Evidence (`rg` over `rust/` and `lib/`, excluding definitions):
  - `AudioInputConfig` / `AudioOutputConfig` (`io/input.rs:90-132`, `io/output.rs:47-71`): public structs with public fields, never named outside `io/`; the builders own them privately.
  - `AudioHost::list_input_devices`, `list_output_devices`, `output_sample_rate` (`devices/mod.rs:37,40,51`): core calls only `list_all_devices` (`audio.rs:88`) and `input_sample_rate` (`audio.rs:235`). Four other implementations (`mock_host.rs`, CLI `stalls.rs:233-252`, core tests `common.rs:741-795`, `join_races.rs`) carry the three methods for nothing (AUDIO-05 gives `output_sample_rate` a caller).
  - `AudioInputBuilder::output_sample_rate` (`io/input.rs:342`): no caller (AUDIO-06 gives it one).
  - `AudioInputHandle::{mute, unmute, is_muted, set_volume, volume, set_rms_threshold, rms_threshold}` (`io/input.rs:643-675`) and `AudioOutputHandle::{deafen, undeafen, is_deafened, set_volume, volume, loss_receiver}` (`io/output.rs:321-348`): no caller in core, CLI or their tests; core controls every stream through the shared atomics it lends to the builders (`audio.rs:113-116,187-190`). The handles are lifetime tokens.
  - `AudioDataSource::try_recv` (`io/traits.rs:35`): `output_processor` calls only `recv` (`processor.rs:279`). Implemented in `adapters.rs`, core `audio.rs:407`, two benches, one example and three test doubles; the test `SineSource::recv` calls its own `try_recv`.
  - `BitPacker::{push, finish, reset, drain_into}` (`codec/bits.rs:133-143,145-168,195-204,215-224`): production uses `push_into`/`finish_into`/`reset_writer` (`chunk.rs:109-149`); `drain_into` has no caller at all. Two APIs over one accumulator.
  - `SeaError::{ReadError, EncoderClosed, TooManyFrames, MetadataTooLarge}` (`codec/common.rs:61,65,67,68`): never constructed (leftovers of the file API the vendoring removed).
  - `test-internals` (`Cargo.toml:17`, `lib.rs:258`): see AUDIO-03.
  - `_stream: Option<S>`, `_processor_handle: Option<_>`, `_web_audio: Option<_>`: always `Some`.
  - `input_processor`'s `position` (`processor.rs:104-133`): `read_into` returns either 0 or exactly `in_len` (`read_chunk(target)` is all-or-error, `traits.rs:131`), so `pre_buf[position..in_len]` is always the full buffer and the `position < in_len` branch is unreachable; the `len != FRAME_SIZE` guard at `processor.rs:146-151` ("TODO may no longer be needed") is the same shape.
  - `InputProcessorState::default()` sets `rms_threshold` to 1.0 (`state.rs:94`) while `AudioInputConfig::default()` sets 0.0 (`input.rs:123`); only tests use the former.
- Cost today: about 300 lines to read, document and keep in sync, and four host implementations in other crates that are longer than they need to be.
- Proposal: delete each item; `AudioDataSink::send(Bytes)` from AUDIO-04 and the handle shape from AUDIO-01 absorb the rest. Implement `TryFrom<u8> for SeaResidualSize` and replace the panicking `from` (`common.rs:22-36`) at its four call sites.
- Invariants to keep: none are load-bearing.
- Bug classes closed: none; removes places where a future caller could take the dead path (for example calling `handle.set_volume` after lending the atomic to core, which would work only until the next control write).
- Size: removed 300 to 340 in the crate (DTOs 45, handle methods 55, `try_recv` 25 plus ~40 across other crates, `BitPacker` 40, `SeaError` 12, feature 3, `position` 10, mock methods 15), and about 60 across the four host implementations in core and the CLI. Files: `io/input.rs`, `io/output.rs`, `io/traits.rs`, `devices/mod.rs`, `devices/mock_host.rs`, `adapters.rs`, `sea/codec/bits.rs`, `sea/codec/common.rs`, `internal/processor.rs`, `lib.rs`, `Cargo.toml`, `examples/custom_channel.rs`, `benches/throughput_bench.rs`, core `media/audio.rs`, core tests, CLI `stalls.rs`.
- Risk: low. Public API removals; core and the CLI are the only consumers.
- Verification: `cargo clippy` on the three crates and the existing suites; the `BitPacker` unit and integration round-trip tests rewrite to the `*_into` API.
- Confidence: high (each item traced).

### AUDIO-09: `AudioHost` has a different method set on wasm, which pushes `cfg` into the trait, the mock, the CLI's stall host and two core test hosts

- Kind: API shape
- Evidence: `devices/mod.rs:58` `#[cfg(not(target_family = "wasm"))]` on `open_input`; `devices/mock_host.rs:74`; `io/input.rs:530,591` two `build` functions; core `audio.rs:59,77,94,213` four `#[cfg_attr(not(target_family = "wasm"), expect(unused_variables))]`; CLI `stalls.rs:254`; core tests `common.rs:797`. The wasm `build` already shares `build_common` (`input.rs:441-512`).
- Cost today: a trait whose shape depends on the target, two build functions, and five `cfg` attributes that exist only because of the trait.
- Proposal: declare `open_input` on every target. `CpalAudioHost::open_input` on wasm returns `DeviceError::UnsupportedOnPlatform { direction: Input }` (new variant); `MockAudioHost::open_input` loses its `cfg`; the `cfg` leaves the trait, the CLI and the two core test hosts. Keep the wasm `build` (the wrapper is the host there), but have it call `self.sink`/`web_audio_wrapper` checks through `build_common` exactly as native does, which it already does. Make `WebAudioWrapper.sample_rate` private with `fn sample_rate(&self) -> u32` (it is a public `f32` field on a type with `unsafe impl Send + Sync`, `web_audio.rs:101,342-344`; core reads it once at `audio.rs:270`).
- Invariants to keep: on wasm the microphone is opened only through `CallSlot` (unchanged; this is about the trait's shape).
- Bug classes closed: none directly; removes a target-dependent trait that `cfg` attributes in other crates silently paper over.
- Size: crate +10 (one error variant, mock method on wasm, accessor), -5 (`cfg`s); core and CLI -6 `cfg` lines. Files: `devices/mod.rs`, `devices/cpal_host.rs`, `devices/mock_host.rs`, `devices/error.rs`, `platform/web_audio.rs`, core `media/audio.rs`, core tests `common.rs`, CLI `stalls.rs`.
- Risk: low. `cargo check -p telepathy_audio --target wasm32-unknown-unknown` with the web build's flags is the check (not run here).
- Verification: the wasm check above; native suites unchanged. Gap: wasm build not exercised in this audit.
- Confidence: medium-high; the wasm side is reasoned from the source.

### AUDIO-10: Documentation that describes a different crate

- Kind: redundancy
- Evidence: `README.md:257` "Output uses shared `Arc<Mutex<Vec<f32>>>` instead of cpal stream" describes cpal's internal WebAudio host, not this crate (the crate builds a cpal stream on wasm through the same `open_output`); `devices/cpal_host.rs:31-33` "On WASM: Attempts to use `cpal::HostId::AudioWorklet` ... falls back" while the code calls `cpal::default_host()` and the `audioworklet` feature is not enabled (`Cargo.toml:25`); `lib.rs:13-15` "for 16-element aligned frames" while every kernel uses unaligned `loadu`/`storeu`; `io/output.rs:306-307` "joins the processor thread" (false, AUDIO-01); `player.rs:514-516` "_handle: Task handle (kept alive to ensure playback continues)" while dropping a tokio `JoinHandle` detaches rather than cancels, so the field does nothing; `io/input.rs:85` "Prefer `AudioInputBuilder`" on a struct nothing reads.
- Proposal: fix in place as part of AUDIO-01/05/07/08.
- Size: about 20 lines changed. Risk: none. Verification: doc build. Confidence: high.

---

## Considered and rejected

- **Replace `AudioHost` with concrete `CpalAudioHost` everywhere.** Rejected: the CLI's stall harness (`stalls.rs:229`), the CLI's loopback host and four core test hosts implement it; the trait earns its keep. Only its dead methods go (AUDIO-08).
- **Replace rtrb plus condvar with a crossbeam or kanal channel for the device rings.** Rejected: the producer side runs on the real-time callback and must stay lock-free and allocation-free; the condvar only parks the non-real-time side. The problem is three copies, not the primitive (AUDIO-02).
- **Run the processors as tokio blocking tasks instead of threads.** Rejected: each processor lives for a whole call at a steady pace, and on wasm it must be a Web Worker anyway (`wasm_thread`). A dedicated thread is the right unit; what changes is who owns its exit (AUDIO-01).
- **Make `AudioInputHandle` an async `Stream` of frames.** Rejected: core already adapts through kanal and selects against cancellation tokens; an async interface adds a waker on the audio path for no gain.
- **Keep `PooledBuffer` and forbid cloning `PooledBytes`.** Rejected: core must hand the same bytes to quinn; without the clone the pool cannot serve the send path, and with it the pool never recycles (AUDIO-04).
- **Delete the wasm v128 kernels together with the x86 ones.** Deferred rather than rejected: `f32::trunc` is a libm call on wasm32 without `simd128`, and the v128 saturating truncate is the only hardware path; the scalar `as i32` rewrite should match it but has not been timed in a browser (AUDIO-07).
- **Merge `AudioInputBuilder` and `AudioOutputBuilder` into one `AudioStream` builder.** Rejected: the two directions have different sources, sinks and lifetimes; a merged builder would be all options.
- **One `AudioDataPort` trait for both sink and source.** Half adopted (both carry `Bytes`, AUDIO-04); a single trait rejected because push and pull need different methods and the output side must be able to block.
- **Replace `SeaError` with the crate `Error` inside the codec.** Rejected: the codec needs a small `Copy` error for its hot paths; only the four dead variants go.
- **A `dyn AudioInput` box instead of `impl AudioInput` return position.** Rejected: no allocation on the open path is worth the generics; nothing is gained by boxing.

## Cross-subsystem observations

- Core's `AudioControls` (`controls.rs:22-81`) and the handles' own setters are two control surfaces for the same atomics; core uses only its own (AUDIO-08). After AUDIO-01/08 the handle is a lifetime plus an event receiver, and `AudioControls` is the only control surface.
- `CallAudio::stop` stops the processors by dropping the kanal sender/receiver first and the handles last, and relies on that order; it never observes the processor's exit status (AUDIO-01).
- `ConstConnection::send` and `DynamicConnection::send` clone the pooled `Bytes`, so their `BufferPool` never returns a buffer; the audit called this performance-only. It goes away with AUDIO-04.
- `setup_call` (`audio.rs:227-238`) duplicates the crate's output-rate rule; the crate's unused `output_sample_rate` knob is the fix (AUDIO-06).
- `SoundPlayer::host()` → `ArcHost` → `Telepathy::new(host)` is a Dart round trip for an object Dart cannot use; `NativeTelepathy` shows the simpler construction (AUDIO-05).
- `AudioPlayer.output_device` and `AudioControls.output_device` are two sources of truth for one preference (AUDIO-05).
- The web microphone ownership in `CallSlot` (`return_to_idle` closes an input no audio took) is the right shape; AUDIO-09 does not touch it.

## Good designs worth copying elsewhere

- `OpenMicrophone`, `OpenAudioContext`, `ObjectUrl` (`platform/web_audio.rs:114-143`): wrap every browser resource in a releasing type at the moment it is returned, so a fallible constructor has no cleanup path to forget. Applicable to every JS/FFI handle in the web build.
- `SeaFileHeader::from_frame` builds a validated `AudioFormat` and both file parsers require it (`codec/file.rs:41-73`, `format.rs`): the type is the check. AUDIO-06 extends the same idea to the wire header.
- The codec's golden-hash tests (`fast_mode_matches_master_output_byte_for_byte`, `fast_mode_matches_master_across_chunks`, `beam_effort_changes_output_and_matches_golden`, `encoder_vbr.rs:637-661,806-836,920-943`) pin the wire format across refactors; any wire-touching module should have one.
- `calculate_residuals<const GUARD: bool>` (`encoder_base.rs:61-121`): one body, a compile-time switch that keeps the overflow checks out of the hot loops while the beam path keeps them.
- `safe_spawn` (`internal/thread.rs:45-56`) turns a wasm spawn panic into a typed, classifiable error instead of trapping the page.
- `DeviceError` carries `DeviceDirection` and the strict-lookup contract is written on `get_device` (`cpal_host.rs:385-395`); the stale-device pruning decision is explicit and testable (`get_*_device_rejects_unparseable_id`).
- The two audio-1 regression tests encode the exact interleaving they guard (`traits.rs:302-408`) and are named after the finding.

## Coverage

All paths relative to `/home/coder/workspaces/telepathy-worktrees/backend-design-audit/rust/telepathy-audio/`.

| File | Lines | Fully read |
|---|---|---|
| `Cargo.toml` | 90 | yes |
| `README.md` | 302 | yes |
| `benches/common.rs` | 150 | yes |
| `benches/sea_codec.rs` | 211 | yes |
| `benches/throughput_bench.rs` | 365 | yes |
| `benches/wasm_operations.rs` | 168 | yes |
| `benches/wasm_processing.rs` | 97 | yes |
| `benches/x86_processing.rs` | 225 | yes |
| `examples/callback_only.rs` | 18 | yes |
| `examples/custom_channel.rs` | 60 | yes |
| `examples/mpsc_channel.rs` | 38 | yes |
| `examples/sea_decode.rs` | 103 | yes |
| `examples/sea_encode.rs` | 104 | yes |
| `src/adapters.rs` | 87 | yes |
| `src/constants.rs` | 45 | yes |
| `src/devices/cpal_host.rs` | 753 | yes |
| `src/devices/direction.rs` | 21 | yes |
| `src/devices/error.rs` | 166 | yes |
| `src/devices/mock_host.rs` | 174 | yes |
| `src/devices/mod.rs` | 110 | yes |
| `src/error.rs` | 598 | yes |
| `src/format.rs` | 48 | yes |
| `src/internal/buffer_pool.rs` | 455 | yes |
| `src/internal/mod.rs` | 26 | yes |
| `src/internal/processing.rs` | 922 | yes |
| `src/internal/processor.rs` | 345 | yes |
| `src/internal/state.rs` | 354 | yes |
| `src/internal/thread.rs` | 56 | yes |
| `src/internal/traits.rs` | 409 | yes |
| `src/internal/utils.rs` | 231 | yes |
| `src/io/input.rs` | 730 | yes |
| `src/io/mod.rs` | 59 | yes |
| `src/io/output.rs` | 349 | yes |
| `src/io/traits.rs` | 51 | yes |
| `src/lib.rs` | 266 | yes |
| `src/platform/mod.rs` | 13 | yes |
| `src/platform/web_audio.rs` | 344 | yes |
| `src/player.rs` | 2038 | yes |
| `src/sea/codec/bits.rs` | 259 | yes |
| `src/sea/codec/chunk.rs` | 489 | yes |
| `src/sea/codec/common.rs` | 96 | yes |
| `src/sea/codec/decoder.rs` | 287 | yes |
| `src/sea/codec/dqt.rs` | 180 | yes |
| `src/sea/codec/encoder_base.rs` | 378 | yes |
| `src/sea/codec/encoder_cbr.rs` | 154 | yes |
| `src/sea/codec/encoder_vbr.rs` | 944 | yes |
| `src/sea/codec/encoder_vbr_beam.rs` | 426 | yes |
| `src/sea/codec/file.rs` | 324 | yes |
| `src/sea/codec/lms.rs` | 144 | yes |
| `src/sea/codec/mod.rs` | 12 | yes |
| `src/sea/codec/qt.rs` | 100 | yes |
| `src/sea/decoder.rs` | 160 | yes |
| `src/sea/encoder.rs` | 160 | yes |
| `src/sea/mod.rs` | 85 | yes |
| `tests/audio_integration_test/codec_settings.rs` | 171 | yes |
| `tests/audio_integration_test/common.rs` | 429 | yes |
| `tests/audio_integration_test/custom_io.rs` | 108 | yes |
| `tests/audio_integration_test/main.rs` | 11 | yes |
| `tests/audio_integration_test/processing.rs` | 42 | yes |
| `tests/audio_integration_test/processors.rs` | 983 | yes |
| `tests/audio_integration_test/sea_codec.rs` | 606 | yes |

Total 60 files, 17,129 lines, all read in full. Read outside the area for callers: core `internal/media/{audio,call_audio,connections,controls}.rs`, `call/slot.rs` (grep), `messages.rs` (AudioHeader), `player.rs`, `flutter.rs`, `native.rs`, `runtime/mod.rs`, `types.rs` (grep), core tests `common.rs` and `join_races.rs` (AudioHost impls), CLI `runner.rs`, `stalls.rs`, `test_audio.rs`; `lib/main.dart`, `lib/core/utils/sound_effects.dart`, `lib/core/rust/player.dart`; `web/build_web.sh`; `cpal-0.18.2` `src/lib.rs`, `src/platform/mod.rs`, `src/traits.rs` for the wasm host and `build_output_stream` semantics.
