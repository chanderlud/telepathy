---
title: Network race audit — audio findings
date: 2026-12-18
module: telepathy-audio
tags: [race-condition, audio, ring-buffer, stream-teardown, overlay, player]
problem_type: race-condition
---

# Network race audit: audio

Scope: `rust/telepathy-audio/src` (`internal/{buffer_pool,processing,processor,state,thread,traits,utils}.rs`,
`io/{input,output}.rs`, `player.rs`, `devices/{cpal_host,error}.rs`, `sea/{decoder,encoder}.rs`)
and the core code that drives it (`internal/media/{audio,call_audio,controls,statistics}.rs`,
`player.rs`), audited on `master` @ `cbbe3e6e` after the first wave. No earlier
scope audited the audio crate.

| ID | Status | Where | Mechanism | Test |
|---|---|---|---|---|
| audio-1 | Confirmed (crate-local) | `internal/traits.rs` `RingBufferInput::read_into` × `io/input.rs` `Drop for RingBufferSender` | the input stream's drop notifies the parked processor *before* its producer is abandoned, so a reader that re-checks in between parks again and is never woken: one leaked processor thread (with its denoise state and buffer pool) per affected call teardown | `internal::traits::tests::ring_buffer_input_reader_woken_before_abandon_still_reaches_eof` |
| audio-2 | Withdrawn on review | `overlay/windows.rs` + `internal/call/controller/mod.rs` | the overlay's `CONNECTED` flag is set only by the direct call controller, so a room call shows "Disconnected" next to live latency and loss for its whole duration | — (Windows-only surface, `pub(crate)` static) |
| audio-3 | Suspected | `player.rs` `play_sound_with_device` cancel fade | the fade-out multiplies the last samples by `1 - i / sample_rate` over `FADE_FRAMES` (60) frames, i.e. by 0.99875 at the last step, then fills zeros: a hard cut, so every ringtone stop (connect, hang-up, prompt answered) produces the click the fade exists to prevent | — (closure inside `build_output_stream`, no host seam) |

The reproduction for audio-1 is a crate-local `#[cfg(test)]` test: the race is
between the cpal stream's drop and the processor thread inside
`telepathy-audio` and has no core observable (the leaked thread keeps the
kanal sink open, which `audio_input` treats as silence). There is therefore no
`race_audit_audio.rs` core integration module for this scope.

## Resolution

Phase 7 of the [fix plan](../../plans/2026-12-18-002-fix-network-race-audit-findings-plan.md)
resolves audio-1 and audio-3. See
[the solution note](../../solutions/runtime-errors/input-reader-lost-wakeup-at-stream-drop-2026-12-18.md).

- **audio-1.** `RingBufferInput::read_into` waits at most 50 ms
  (`READ_WAIT_BOUND`) and re-checks the ring and `is_abandoned()` after every
  wake, in the native and `wasm_sync` builds. `RingBufferSender` and
  `WebAudioWrapper` now drop the producer before they notify. The reproduction
  above passes unchanged, and
  `internal::traits::tests::dropping_the_input_sender_wakes_a_parked_reader_at_end_of_stream`
  guards the drop path with a reader that has no bound. The wasm build was checked
  with `cargo check -p telepathy-audio --target wasm32-unknown-unknown` on nightly
  with `-Z build-std` and the atomics target features.
- **audio-3.** The cancel fade divides by `FADE_FRAMES` and reaches silence on the
  last faded frame (`fade_gain` in `player.rs`), with the ramp applied to the
  saved last frame instead of compounding on it.
  `player::tests::cancel_fade_ramps_monotonically_to_silence_within_fade_frames`
  fails against the old ramp (first gain 1, last gain about 0.96) and passes with
  the fix.

## audio-1: a lost wake-up at input stream drop leaks the input processor thread

**Status: Confirmed** (crate-local test; the production window is the few
instructions between `notify_one()` and the producer's `Drop`).

### Where

`rust/telepathy-audio/src/internal/traits.rs`, `RingBufferInput::read_into`:
`slots()` → `is_abandoned()` → `mutex.lock()` → `notify.wait(guard)`, with no
re-check after the wait and no bound on the wait. The producer side is
`io/input.rs` `RingBufferSender { producer, notify }` with `Drop` calling
`self.notify.notify_one()`. Rust runs `Drop::drop` first and drops the fields
afterwards, so the order at stream teardown is **notify, then abandon**.

### Mechanism

At every call teardown `CallAudio::stop` drops the `AudioInputHandle`; its
`cpal::Stream` drops the callback's `RingBufferSender`. The processor thread is
parked in `wait()` more than 99 % of the time (it consumes 10 ms of audio in
well under a millisecond). It is woken by the drop's `notify_one()`, loops,
sees `slots() < target`, and if the dropping thread has not yet dropped the
`producer` field it sees `is_abandoned() == false`, locks the mutex and parks
again. The producer is then abandoned with no further notification and the
thread never runs again: one parked OS thread per affected teardown holding
its `DenoiseState`, `SeaEncoder`, `InputProcessorState` (128 pooled buffers)
and the kanal sink. On the dropping thread the gap between `notify_one()` and
the field drop is a few instructions, so the interleaving needs the dropping
thread to be descheduled there; the wake-up latency of the reader makes the
race rare per call but it exists on every teardown. The same window exists
between the reader's own `is_abandoned()` check and its `wait()`.

### Trigger

1. A call (or audio test) is active; the input processor is parked waiting for
   device samples.
2. The call ends and `CallAudio::stop` drops the input handle; the cpal
   stream drops `RingBufferSender`.
3. `Drop::drop` notifies; the woken reader re-checks before the `producer`
   field is dropped and parks again; the producer is abandoned silently.

### Symptom

No user-visible event per occurrence; one thread and a few hundred kilobytes
leak, and the kanal sink stays open so `audio_input` would keep reading silence
had it not been cancelled. Over a long session with many calls the process
accumulates parked threads.

### Reproduction

`internal::traits::tests::ring_buffer_input_reader_woken_before_abandon_still_reaches_eof`
(in `rust/telepathy-audio/src/internal/traits.rs`, nextest default profile,
`retries = 4`). It parks a reader on an empty ring, delivers the drop's two
steps with the gap widened — `notify_one()`, 100 ms for the reader to re-park,
then `drop(producer)` with no notification, the order `Drop for
RingBufferSender` produces — and requires `read_into` to return `Ok(0)` within
3 s. Fails on

```
audio-1: the input reader must observe EOF once its producer is abandoned; expected
read_into to return Ok(0) after the wake-up that precedes the abandon, observed the
reader still parked 3 s later (lost wake-up: the drop notifies before abandoning)
```

Attempts failed: 25/25 over five separate runs (`TRY 5 FAIL [3.22s]` each time). The 100 ms sleeps only sequence the two steps of the drop; the
assertion itself is a bounded poll (`is_finished` with a 3 s deadline), and the
outcome does not depend on whether the reader is already parked when the
first notify fires.

### Fix direction

Make the reader self-reliant: wait with a bound (`wait_timeout`, 50–200 ms)
and re-check `is_abandoned()` on every wake, so a missed notification costs
one poll instead of the thread. Optionally also abandon the producer before
notifying in `RingBufferSender::drop` (keep `producer` in an `Option`, `take`
and drop it, then `notify_one()`), which closes the production window at the
source. Either way the reader must not depend on a notification that the drop
protocol delivers before the flag it guards.

**Validated against a candidate fix:** replacing `notify.wait(guard)` with
`notify.wait_timeout(guard, 100 ms)` in `read_into` turns the test green
(`1 passed` in 0.228 s with `--retries 0`); reverted, and `git diff` shows
only the added test in `traits.rs`.

### Test runs

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy-audio --lib \
  -E 'test(ring_buffer_input_reader_woken_before_abandon)' --no-fail-fast
```

| Run | Result |
|---|---|
| 1 | `TRY 5 FAIL [ 3.220s]` — 5/5 |
| 2 | `TRY 5 FAIL [ 3.219s]` — 5/5 |
| 3 | `TRY 5 FAIL [ 3.219s]` — 5/5 |
| 4 | `TRY 5 FAIL [ 3.219s]` — 5/5 |
| 5 (after the clippy cleanup of the closure) | `TRY 5 FAIL [ 3.224s]` — 5/5 |
| with the candidate fix (`--retries 0`) | `PASS [ 0.228s]` |

## audio-2 (withdrawn): the overlay reports "Disconnected" for every room call

**Status: withdrawn on review.** The claim below that the room controller never
sets `CONNECTED` is wrong: `room/controller.rs` stores it `true` once
every member leg is up (`if connections.is_empty() { CONNECTED.store(true, ..) }`),
so an ordinary room call does show as connected. What remains is narrower and
not worth a finding on its own: the flag flips only when the last member leg is
established, so a room with a member who never connects keeps showing
`Disconnected` beside live latency and loss.


**Where.** `overlay.rs` `CONNECTED` is stored `true` only in
`internal/call/controller/mod.rs` `call_controller` (direct calls) and `false`
at the end of every `statistics_collector`. `overlay/windows.rs` draws
"Disconnected" whenever `CONNECTED` is false. The room controller
(`room/controller.rs`) starts a statistics collector that keeps `LATENCY`
and `LOSS` current but never sets `CONNECTED`.

**Mechanism.** Join a room: the overlay updates latency and loss every tick
and shows "Disconnected" beside them until the room ends. The direct-call
flag is also a process-wide static, so the overlay cannot represent a room
and a direct call differently.

**Why no test.** The drawing is `#[cfg(windows)]` and `CONNECTED` is
`pub(crate)`; the integration crate can observe neither. A crate-local room
join needs a scripted room server, out of the time box.

**Fix direction.** Set `CONNECTED` from wherever the collector is started
(`start_call_audio` and the room controller's collector launch) or drop the
flag in favour of "a collector is running".

## audio-3 (suspected): the ringtone cancel fade is a hard cut

**Where.** `player.rs` `play_sound_with_device`, the cancel branch of the
output callback: `*sample *= (1.0 - i as f32 / f32_sample_rate).max(0.0)` for
`i in 0..FADE_FRAMES` (60), then `frame.fill(0.0)`. With `f32_sample_rate`
= 48 000 the last faded frame is at 99.9 % amplitude.

**Mechanism.** `SoundHandle::cancel()` (ringback on `Connected`, ringtone when
the prompt closes, chime on the next mute) ramps the signal down by a tenth
of a percent and then switches to silence: the discontinuity the fade is
written to avoid. The intent was clearly `1.0 - i / FADE_FRAMES`.

**Why no test.** The arithmetic lives inside the closure passed to
`cpal::Device::build_output_stream`; the player has no `AudioHost` seam.

**Fix direction.** Divide by `FADE_FRAMES as f32` (and keep a sample-rate
independent ramp). Related, same file: `processor` loads `output_volume`
once, so `AudioPlayer::set_volume` / `SoundPlayer::update_output_volume`
never affects a sound that is already playing.

## Investigated and ruled out

- **`StreamErrorCallback` after stop** (`media/audio.rs` `report_stream_error`):
  once `CallAudio::stop` has dropped the receiver the fallback
  `end_call.notify_one()` stores a permit on the session's `Notify`, but
  `end_call_requested` discards permits whose `end_call_generation` differs
  from the live slot generation and `CallSlot` generations are monotonic, so
  a late device error can never end the next call. The audio test and the
  room own a `Notify` per test / per room generation that dies with it.
- **Join on cancel** (`call_audio.rs` `stop`, `connections.rs` `audio_input` /
  `audio_output`): every wait races `cancel.cancelled()`; the unbiased
  selects may forward one more packet after cancel and then exit. Only
  `statistics.await` can pin teardown (call-video-1, already reported).
- **Packets in flight at call end**: the jitter buffer and the kanal queues
  are dropped with their owners; `audio_output` builds a fresh
  `AudioJitterBuffer` per call, so nothing replays into the next call.
- **Sample-rate renegotiation mid-call**: no protocol exists; the rate is fixed
  in `EarlyCallState` and a device change applies to the next call. The
  advertised rate (`setup_call`) and the opened device (`setup_input`) can
  diverge if `set_input_device` lands between them, but the harness host
  reports one rate for every device and the value has no public observable.
- **Output processor dying on a decode error** (`processor.rs`
  `decode_frame(..)?`, logged only): reachable only from a malformed packet;
  the sole sender is the authenticated peer's encoder, whose frames never
  exceed the decoder's 960-byte `chunk_size`, and the keep-alive tag cannot
  collide with a sequence number below `0xFF00_0000`.
- **Statistics and overlay across two calls**: the collector is joined inside
  `stop()` before the slot is released, so call N+1's `CONNECTED = true`
  always follows call N's `CONNECTED = false`; `LATENCY`/`LOSS` are zeroed at
  the collector's end and `loss` is a per-call `Arc`.
- **Buffer pool returns**: `PooledBuffer` returns on every path (`freeze` →
  `PooledBytes::drop`, encoder error, closed sink, dropped stream).
  `ConstConnection::send` clones the inner `Bytes` into quinn so its packet
  pool never recycles (performance only: eight 964-byte buffers, then the
  allocator); not user-visible.
- **Controls read on the audio thread**: mute, deafen, both volumes and the
  RMS threshold are atomics read per frame; `set_output_volume` and
  `set_peer_output_volume` serialize on `output_lock` with no await; the
  denoise model is cloned under the tokio `RwLock` on the control side, never
  on the audio thread. `efficiency_mode` is read once at call start (next-call
  semantics, like `set_denoise`).
- **Audio-test `end_call` between `try_acquire` and storing
  `end_audio_test`**: the window is one uncontended `lock().await`; no public
  gate exists on `end_audio_test`, so it was not forced. A hang-up there logs
  "end_call failed to end anything" and the test then runs until the next
  `end_call`.
- **Player `write_samples_blocking` lost wake-up**: same shape as audio-1,
  but the cancel path is backed by the stream callback's `notify_one()` on
  every drained buffer throughout the fade and the 1 s grace sleep before
  the processor join, so a missed wake-up self-heals there.
- **Input ring overrun**: `input_stream_helper` drops a whole device chunk
  when the 50 ms ring is full and counts nothing; no user-visible counter
  exists for input drops.
